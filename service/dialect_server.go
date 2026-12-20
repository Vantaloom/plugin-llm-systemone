// Package service implements `LlmDialectService` for TypeSafe SystemOne (`POST /v1/systemone` & `GET /v1/models`).
package service

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"

	"connectrpc.com/connect"

	mgv1 "vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1"
	"vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1/model_gatewayv1connect"
	"vantaloom.dev/sdk/go/llmwire"
)

const (
	DialectTypeSafeSystemOne = "typesafe-systemone"
	PluginID                 = "builtin.llm-systemone"
	DefaultBaseURL           = "https://api.typesafe.ai/v1"
	DefaultOfficialModel     = "jev-latest"
	zstdMinCompressBytes     = 1024
)

type Handler struct {
	model_gatewayv1connect.UnimplementedLlmDialectServiceHandler
	httpClient *http.Client
}

func NewHandler(hc *http.Client) *Handler {
	if hc == nil {
		hc = llmwire.NewUpstreamHTTPClient()
	}
	return &Handler{httpClient: hc}
}

func (h *Handler) clientFor(target *mgv1.DialectUpstreamTarget) *http.Client {
	if target != nil {
		if p := strings.TrimSpace(target.GetOutboundProxyUrl()); p != "" {
			return llmwire.UpstreamHTTPClientForProxy(p)
		}
	}
	return h.httpClient
}

func (h *Handler) GetDialectInfo(_ context.Context, _ *connect.Request[mgv1.GetDialectInfoRequest]) (*connect.Response[mgv1.GetDialectInfoResponse], error) {
	return connect.NewResponse(&mgv1.GetDialectInfoResponse{
		Dialects: []*mgv1.DialectDescriptor{
			{
				DialectId:            DialectTypeSafeSystemOne,
				DisplayName:          "TypeSafe SystemOne",
				ProtocolVersion:      "1.14",
				PluginId:             PluginID,
				InboundHttpPaths:     []string{"/v1/systemone", "/systemone"},
				SupportsStreaming:    false,
				SupportsTools:        false,
				SupportsVision:       true,
				SupportsThinking:     false,
				SupportsPromptCache:  false,
				SupportsInboundProxy: true,
				IsDecisionEngine:     true,
			},
		},
	}), nil
}

func (h *Handler) StreamUpstream(
	_ context.Context,
	_ *connect.Request[mgv1.StreamUpstreamRequest],
	_ *connect.ServerStream[mgv1.StreamUpstreamResponse],
) error {
	return connect.NewError(
		connect.CodeInvalidArgument,
		errors.New("typesafe-systemone is a calibrated probabilistic decision engine (POST /v1/systemone), not a generative chat LLM; use EvaluateSystemOne"),
	)
}

func (h *Handler) PipeInboundStream(
	_ context.Context,
	_ *connect.BidiStream[mgv1.PipeInboundStreamRequest, mgv1.PipeInboundStreamResponse],
) error {
	return connect.NewError(
		connect.CodeInvalidArgument,
		errors.New("typesafe-systemone does not emit conversational SSE streams; use POST /v1/systemone"),
	)
}

// EvaluateUpstreamSystemOne executes `POST /v1/systemone` with multi-key rotation, `zstd`, Danger-Zone headers,
// and strict finite/shape validation across all 4 primitives (`noul`, `choice`, `score`, `box`).
func (h *Handler) EvaluateUpstreamSystemOne(
	ctx context.Context,
	req *connect.Request[mgv1.EvaluateUpstreamSystemOneRequest],
) (*connect.Response[mgv1.EvaluateUpstreamSystemOneResponse], error) {
	target := req.Msg.GetTarget()
	payload := req.Msg.GetPayload()
	if target == nil || payload == nil {
		return nil, connect.NewError(connect.CodeInvalidArgument, errors.New("missing target or payload"))
	}

	rawBody, contentType, usedZstd, needImages, err := buildSystemOneWireBody(target, payload)
	if err != nil {
		return nil, connect.NewError(connect.CodeInvalidArgument, err)
	}

	endpoint := resolveSystemOneURL(target.GetBaseUrl())
	keys := collectKeys(target)

	var respBytes []byte

	for idx, apiKey := range keys {
		httpReq, rErr := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(rawBody))
		if rErr != nil {
			return nil, connect.NewError(connect.CodeInternal, rErr)
		}
		httpReq.Header.Set("Content-Type", contentType)
		if usedZstd {
			httpReq.Header.Set("Content-Encoding", "zstd")
		}
		applySystemOneHeaders(httpReq.Header, target, apiKey, needImages, payload.GetLongContext())

		r, doErr := h.clientFor(target).Do(httpReq)
		if doErr != nil {
			return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
				UpstreamError: &mgv1.DialectUpstreamError{
					Code:      "transport_error",
					Message:   doErr.Error(),
					Retryable: ctx.Err() == nil,
				},
			}), nil
		}

		b, bErr := llmwire.ReadHTTPBodyBounded(r, 16<<20)
		_ = r.Body.Close()
		if bErr != nil {
			return nil, connect.NewError(connect.CodeInternal, bErr)
		}

		if r.StatusCode >= 200 && r.StatusCode < 300 {
			respBytes = b
			break
		}

		if (r.StatusCode == 401 || r.StatusCode == 403 || r.StatusCode == 429) && idx+1 < len(keys) {
			continue
		}

		return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
			UpstreamError: &mgv1.DialectUpstreamError{
				HttpStatus:   uint32(r.StatusCode),
				Code:         fmt.Sprintf("http_%d", r.StatusCode),
				Message:      formatSystemOneHTTPError(r.StatusCode, b),
				Retryable:    llmwire.IsRetryableHTTPStatus(r.StatusCode),
				RetryAfterMs: llmwire.ParseRetryAfterMs(r.Header),
			},
		}), nil
	}

	var wireResp struct {
		Model   string                     `json:"model"`
		Answers map[string]json.RawMessage `json:"answers"`
		Usage   *struct {
			InputTokens  uint64 `json:"input_tokens"`
			OutputTokens uint64 `json:"output_tokens"`
		} `json:"usage"`
	}
	if err := json.Unmarshal(respBytes, &wireResp); err != nil {
		return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
			UpstreamError: &mgv1.DialectUpstreamError{
				HttpStatus: 502,
				Code:       "invalid_json",
				Message:    "SystemOne upstream returned non-JSON body: " + formatSystemOneHTTPError(200, respBytes),
				Retryable:  false,
			},
		}), nil
	}
	if len(wireResp.Answers) == 0 {
		return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
			UpstreamError: &mgv1.DialectUpstreamError{
				HttpStatus: 502,
				Code:       "missing_answers",
				Message:    "SystemOne upstream returned HTTP 200 without 'answers' object (verify BaseURL points to TypeSafe Jev)",
				Retryable:  false,
			},
		}), nil
	}

	outAnswers := make(map[string]*mgv1.SystemOneAnswer, len(payload.GetQuestions()))
	for qKey, q := range payload.GetQuestions() {
		rawAns, ok := wireResp.Answers[qKey]
		if !ok {
			return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
				UpstreamError: &mgv1.DialectUpstreamError{
					HttpStatus: 502,
					Code:       "incomplete_answers",
					Message:    fmt.Sprintf("SystemOne upstream omitted answer for question %q", qKey),
				},
			}), nil
		}

		protoAns, ansErr, upErr := parseAndValidateSystemOneAnswer(qKey, q.GetType(), rawAns)
		if upErr != nil {
			return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{UpstreamError: upErr}), nil
		}
		if ansErr != nil {
			return nil, connect.NewError(connect.CodeInternal, ansErr)
		}
		outAnswers[qKey] = protoAns
	}

	var usage mgv1.CanonicalUsage
	if wireResp.Usage != nil {
		usage.InputTokens = wireResp.Usage.InputTokens
		usage.OutputTokens = wireResp.Usage.OutputTokens
	}
	return connect.NewResponse(&mgv1.EvaluateUpstreamSystemOneResponse{
		Model:   wireResp.Model,
		Answers: outAnswers,
		Usage:   &usage,
	}), nil
}

// ListDialectModels queries `GET /v1/models` (with sibling `/models` 404 fallback probing).
// FAIL-FAST CONTRACT: Never falls back to hardcoded default model lists on HTTP 401/403/5xx/4xx or network error!
func (h *Handler) ListDialectModels(
	ctx context.Context,
	req *connect.Request[mgv1.ListDialectModelsRequest],
) (*connect.Response[mgv1.ListDialectModelsResponse], error) {
	target := req.Msg.GetTarget()
	if target == nil {
		return nil, connect.NewError(connect.CodeInvalidArgument, errors.New("missing target"))
	}

	candidates := resolveSystemOneModelsCandidates(target.GetBaseUrl())
	var lastFailure error

	for i, candidateURL := range candidates {
		httpReq, err := http.NewRequestWithContext(ctx, http.MethodGet, candidateURL, nil)
		if err != nil {
			return nil, connect.NewError(connect.CodeInvalidArgument, err)
		}
		applySystemOneHeaders(httpReq.Header, target, target.GetApiKey(), false, false)
		resp, err := h.clientFor(target).Do(httpReq)
		if err != nil {
			return nil, connect.NewError(connect.CodeUnavailable, fmt.Errorf("SystemOne /models request failed: %w", err))
		}
		raw, rErr := llmwire.ReadHTTPBodyBounded(resp, 2<<20)
		_ = resp.Body.Close()
		if rErr != nil {
			return nil, connect.NewError(connect.CodeUnavailable, fmt.Errorf("read SystemOne /models body: %w", rErr))
		}

		if resp.StatusCode < 200 || resp.StatusCode >= 300 {
			errMsg := formatSystemOneHTTPError(resp.StatusCode, raw)
			httpErr := fmt.Errorf("SystemOne /models returned HTTP %d: %s", resp.StatusCode, errMsg)
			// Only try sibling `/models` mount if `/v1/models` returned 404/405; fail immediately on 401/403/429/5xx!
			if (resp.StatusCode == http.StatusNotFound || resp.StatusCode == http.StatusMethodNotAllowed) && i+1 < len(candidates) {
				lastFailure = httpErr
				continue
			}
			return nil, connect.NewError(connect.CodeFailedPrecondition, httpErr)
		}

		var parsed struct {
			Models []struct {
				Name        string `json:"name"`
				ID          string `json:"id"`
				Description string `json:"description"`
				ReleaseDate string `json:"release_date"`
			} `json:"models"`
			Data []struct {
				ID          string `json:"id"`
				Description string `json:"description"`
			} `json:"data"`
		}
		if uErr := json.Unmarshal(raw, &parsed); uErr != nil {
			return nil, connect.NewError(connect.CodeFailedPrecondition, fmt.Errorf("invalid JSON from SystemOne /models: %w", uErr))
		}
		var out []*mgv1.UpstreamModelDescriptor
		for _, m := range parsed.Models {
			id := m.Name
			if id == "" {
				id = m.ID
			}
			if id != "" {
				out = append(out, &mgv1.UpstreamModelDescriptor{
					Id: id, DisplayName: id, Description: m.Description, ReleaseDate: m.ReleaseDate, OwnedBy: "typesafe",
				})
			}
		}
		for _, d := range parsed.Data {
			if d.ID != "" {
				out = append(out, &mgv1.UpstreamModelDescriptor{
					Id: d.ID, DisplayName: d.ID, Description: d.Description, OwnedBy: "typesafe",
				})
			}
		}
		return connect.NewResponse(&mgv1.ListDialectModelsResponse{
			Models:     out,
			Discovered: true,
		}), nil
	}

	if lastFailure == nil {
		lastFailure = errors.New("SystemOne /models endpoint unavailable")
	}
	return nil, connect.NewError(connect.CodeFailedPrecondition, lastFailure)
}

// ParseInboundSystemOneHTTP delegates to the canonical `llmwire.ParseInboundSystemOneHTTP` parser.
func ParseInboundSystemOneHTTP(contentType string, contentEncoding string, headers map[string]string, rawBody []byte) (*mgv1.SystemOneEvalPayload, error) {
	return llmwire.ParseInboundSystemOneHTTP(contentType, contentEncoding, headers, rawBody)
}
