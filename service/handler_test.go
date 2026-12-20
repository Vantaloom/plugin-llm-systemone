package service_test

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"mime"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"

	"connectrpc.com/connect"

	"vantaloom.dev/plugins/llm-systemone/service"
	mgv1 "vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1"
	"vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1/model_gatewayv1connect"
	"vantaloom.dev/sdk/go/llmwire"
)

func newSystemOneClient(t *testing.T) (model_gatewayv1connect.LlmDialectServiceClient, func()) {
	t.Helper()
	svc := service.NewHandler(nil)
	mux := http.NewServeMux()
	path, h := model_gatewayv1connect.NewLlmDialectServiceHandler(svc)
	mux.Handle(path, h)
	srv := httptest.NewServer(mux)
	cl := model_gatewayv1connect.NewLlmDialectServiceClient(srv.Client(), srv.URL)
	return cl, srv.Close
}

func TestSystemOneFourPrimitivesMultipartImagesZstdAndKeyRotation(t *testing.T) {
	cl, cleanup := newSystemOneClient(t)
	defer cleanup()

	// Verify `IsDecisionEngine == true` and chat `StreamUpstream` rejection
	info, err := cl.GetDialectInfo(context.Background(), connect.NewRequest(&mgv1.GetDialectInfoRequest{}))
	if err != nil || len(info.Msg.GetDialects()) != 1 || !info.Msg.GetDialects()[0].GetIsDecisionEngine() {
		t.Fatalf("expected IsDecisionEngine=true on typesafe-systemone: %+v err=%v", info, err)
	}
	chatSt, err := cl.StreamUpstream(context.Background(), connect.NewRequest(&mgv1.StreamUpstreamRequest{}))
	if err == nil {
		for chatSt.Receive() {
		}
		if chatSt.Err() == nil {
			t.Fatalf("expected StreamUpstream chat rejection on decision engine")
		}
	}

	var calls atomic.Int32
	pngBytes := append([]byte{0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n'}, bytes.Repeat([]byte{0x42}, 1500)...)

	jevSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/models" {
			// Sibling `/models` fallback discovery when `/v1/models` returns 404!
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{"models":[{"name":"jev-1.14-custom","description":"Self-hosted Jev 1.14","release_date":"2026-11-01"}]}`))
			return
		}
		if r.URL.Path != "/v1/systemone" {
			http.NotFound(w, r)
			return
		}

		callNum := calls.Add(1)
		// First key is rate-limited (429) -> client must rotate to backup key `ts_backup_ok`!
		if r.Header.Get("Authorization") == "Bearer ts_rate_limited" {
			w.Header().Set("Retry-After-Ms", "200")
			w.WriteHeader(http.StatusTooManyRequests)
			_, _ = w.Write([]byte(`{"detail":"rate limited"}`))
			return
		}
		if r.Header.Get("Authorization") != "Bearer ts_backup_ok" {
			t.Errorf("expected rotated backup key, got %q", r.Header.Get("Authorization"))
		}
		if r.Header.Get("TypeSafe-Danger-Zone-Images") != "true" {
			t.Errorf("missing TypeSafe-Danger-Zone-Images header")
		}
		if r.Header.Get("TypeSafe-Danger-Zone-Long-Context") != "true" {
			t.Errorf("missing TypeSafe-Danger-Zone-Long-Context header")
		}
		if r.Header.Get("Content-Encoding") != "zstd" {
			t.Errorf("expected Content-Encoding: zstd on >=1KiB request, got %q", r.Header.Get("Content-Encoding"))
		}

		compressed, _ := io.ReadAll(r.Body)
		rawBody, dErr := llmwire.DecompressZstd(compressed, 16<<20)
		if dErr != nil {
			t.Fatalf("server zstd decompress failed: %v", dErr)
		}

		mt, params, _ := mime.ParseMediaType(r.Header.Get("Content-Type"))
		if mt != "multipart/form-data" {
			t.Fatalf("expected multipart/form-data, got %q", mt)
		}
		mr := multipart.NewReader(bytes.NewReader(rawBody), params["boundary"])
		var reqJSON map[string]any
		var gotAssetBytes []byte
		for {
			p, pErr := mr.NextPart()
			if pErr == io.EOF {
				break
			}
			if pErr != nil {
				t.Fatalf("NextPart: %v", pErr)
			}
			b, _ := io.ReadAll(p)
			if p.FormName() == "request" {
				_ = json.Unmarshal(b, &reqJSON)
			} else if p.FormName() == "asset-0" {
				gotAssetBytes = b
			}
		}
		// Self-hosted URL with unset `model` must OMIT `"model"` key!
		if _, hasModel := reqJSON["model"]; hasModel {
			t.Errorf("self-hosted SystemOne request with empty model should omit 'model' key: %+v", reqJSON)
		}
		if !bytes.Equal(gotAssetBytes, pngBytes) {
			t.Errorf("multipart binary PNG asset corrupted (got %d bytes, want %d)", len(gotAssetBytes), len(pngBytes))
		}
		_ = callNum

		respPayload := `{
			"model": "jev-1.14-custom",
			"answers": {
				"safe": { "type": "noul", "noul": 0.991 },
				"route": {
					"type": "choice",
					"choice": "deep",
					"confidence": 0.88,
					"probabilities": { "fast": 0.05, "deep": 0.95 }
				},
				"quality": {
					"type": "score",
					"score": 1.85,
					"confidence": 0.91,
					"legend": { "0": "bad", "1": "ok", "2": "great" },
					"probabilities": { "0": 0.02, "1": 0.11, "2": 0.87 }
				},
				"submit_btn": {
					"type": "box",
					"confidence": 0.96,
					"box": { "top": 0.80, "bottom": 0.88, "left": 0.70, "right": 0.92 }
				}
			},
			"usage": { "input_tokens": 1240, "output_tokens": 28 }
		}`
		compResp, _ := llmwire.CompressZstd([]byte(respPayload))
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Content-Encoding", "zstd")
		_, _ = w.Write(compResp)
	}))
	defer jevSrv.Close()

	res, err := cl.EvaluateUpstreamSystemOne(context.Background(), connect.NewRequest(&mgv1.EvaluateUpstreamSystemOneRequest{
		Target: &mgv1.DialectUpstreamTarget{
			DialectId:     service.DialectTypeSafeSystemOne,
			BaseUrl:       jevSrv.URL,
			ApiKey:        "ts_rate_limited",
			BackupApiKeys: []string{"ts_backup_ok"},
		},
		Payload: &mgv1.SystemOneEvalPayload{
			StateJson:       `{"screen":{"type":"asset","ref":"ui_shot"},"diff":"+db.Query(ctx, sql, id)"}`,
			LongContext:     true,
			PreferMultipart: true,
			CompressZstd:    true,
			Assets: map[string]*mgv1.SystemOneAsset{
				"ui_shot": {Type: "image", Format: "png", Data: pngBytes},
			},
			Questions: map[string]*mgv1.SystemOneQuestion{
				"safe":       {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL, InstructionsJson: `"No SQLi?"`, CriteriaJson: `{"true":"parameterized","false":"interpolated"}`},
				"route":      {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_CHOICE, CriteriaJson: `{"fast":"simple","deep":"complex"}`},
				"quality":    {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_SCORE, CriteriaJson: `["bad","ok","great"]`},
				"submit_btn": {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_BOX, InstructionsJson: `"Locate Submit"`},
			},
		},
	}))
	if err != nil {
		t.Fatalf("EvaluateUpstreamSystemOne failed: %v", err)
	}
	if res.Msg.GetUpstreamError() != nil {
		t.Fatalf("unexpected upstream error: %+v", res.Msg.GetUpstreamError())
	}
	if calls.Load() != 2 {
		t.Fatalf("expected 2 calls (429 rotation -> 200), got %d", calls.Load())
	}
	ans := res.Msg.GetAnswers()
	if ans["safe"].GetNoul() != 0.991 || ans["route"].GetChoice() != "deep" || ans["quality"].GetScore() != 1.85 || ans["submit_btn"].GetBox().GetRight() != 0.92 {
		t.Fatalf("answers mismatch: %+v", ans)
	}

	// Verify `/models` sibling fallback discovery!
	modelsRes, err := cl.ListDialectModels(context.Background(), connect.NewRequest(&mgv1.ListDialectModelsRequest{
		Target: &mgv1.DialectUpstreamTarget{DialectId: service.DialectTypeSafeSystemOne, BaseUrl: jevSrv.URL, ApiKey: "ts_backup_ok"},
	}))
	if err != nil || !modelsRes.Msg.GetDiscovered() || modelsRes.Msg.GetModels()[0].GetId() != "jev-1.14-custom" {
		t.Fatalf("ListDialectModels sibling fallback failed: %+v err=%v", modelsRes, err)
	}

	// Verify HTTP 200 empty-answers guard (`missing_answers`) & 422 FastAPI error formatting!
	badSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.Contains(r.Header.Get("Authorization"), "422") {
			w.WriteHeader(http.StatusUnprocessableEntity)
			_, _ = w.Write([]byte(`{"detail":[{"loc":["body","questions","q1"],"msg":"field required"}]}`))
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"hello":"not systemone"}`))
	}))
	defer badSrv.Close()

	bad200, err := cl.EvaluateUpstreamSystemOne(context.Background(), connect.NewRequest(&mgv1.EvaluateUpstreamSystemOneRequest{
		Target: &mgv1.DialectUpstreamTarget{DialectId: service.DialectTypeSafeSystemOne, BaseUrl: badSrv.URL, ApiKey: "ts_200"},
		Payload: &mgv1.SystemOneEvalPayload{
			StateJson: `"x"`,
			Questions: map[string]*mgv1.SystemOneQuestion{"q1": {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL}},
		},
	}))
	if err != nil || bad200.Msg.GetUpstreamError().GetCode() != "missing_answers" {
		t.Fatalf("expected missing_answers guard on 200 without answers, got %+v err=%v", bad200, err)
	}

	bad422, err := cl.EvaluateUpstreamSystemOne(context.Background(), connect.NewRequest(&mgv1.EvaluateUpstreamSystemOneRequest{
		Target: &mgv1.DialectUpstreamTarget{DialectId: service.DialectTypeSafeSystemOne, BaseUrl: badSrv.URL, ApiKey: "ts_422"},
		Payload: &mgv1.SystemOneEvalPayload{
			StateJson: `"x"`,
			Questions: map[string]*mgv1.SystemOneQuestion{"q1": {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL}},
		},
	}))
	if err != nil || !strings.Contains(bad422.Msg.GetUpstreamError().GetMessage(), "body.questions.q1: field required") {
		t.Fatalf("expected formatted 422 loc error, got %+v err=%v", bad422, err)
	}

	// Verify ListDialectModels NEVER falls back to hardcoded default models when upstream /models returns 401/500!
	authFailSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
		_, _ = w.Write([]byte(`{"detail":"invalid api key"}`))
	}))
	defer authFailSrv.Close()

	if _, err := cl.ListDialectModels(context.Background(), connect.NewRequest(&mgv1.ListDialectModelsRequest{
		Target: &mgv1.DialectUpstreamTarget{DialectId: service.DialectTypeSafeSystemOne, BaseUrl: authFailSrv.URL, ApiKey: "bad"},
	})); err == nil {
		t.Fatalf("expected ListDialectModels to fail fast on HTTP 401 instead of falling back to hardcoded BuiltinJevModels")
	}
}
