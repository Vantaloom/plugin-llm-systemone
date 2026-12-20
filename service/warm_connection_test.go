package service_test

import (
	"context"
	"crypto/tls"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"connectrpc.com/connect"

	"vantaloom.dev/plugins/llm-systemone/service"
	mgv1 "vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1"
)

// slowTLSJev is a fake JEV endpoint whose TLS handshake takes handshakeDelay (the cold cost measured on the real kernel
// was ≈ 2.9 s against ≈ 0.35 s warm; the shape, not the size, is what this pins).
func slowTLSJev(t *testing.T, handshakeDelay time.Duration) (*httptest.Server, *atomic.Int32) {
	t.Helper()
	var handshakes atomic.Int32
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch {
		case strings.HasSuffix(r.URL.Path, "/models"):
			_, _ = w.Write([]byte(`{"models":[{"name":"jev-latest"}]}`))
		case strings.HasSuffix(r.URL.Path, "/systemone"):
			_, _ = w.Write([]byte(`{"model":"jev-latest","answers":{"dangerous_operation":{"type":"noul","noul":0.07}}}`))
		default:
			http.NotFound(w, r)
		}
	}))
	srv.TLS = &tls.Config{GetConfigForClient: func(*tls.ClientHelloInfo) (*tls.Config, error) {
		handshakes.Add(1)
		time.Sleep(handshakeDelay)
		return nil, nil
	}}
	srv.StartTLS()
	t.Cleanup(srv.Close)
	return srv, &handshakes
}

func evaluateOnce(t *testing.T, h *service.Handler, baseURL string) time.Duration {
	t.Helper()
	started := time.Now()
	res, err := h.EvaluateUpstreamSystemOne(context.Background(), connect.NewRequest(&mgv1.EvaluateUpstreamSystemOneRequest{
		Target: &mgv1.DialectUpstreamTarget{BaseUrl: baseURL, ApiKey: "k"},
		Payload: &mgv1.SystemOneEvalPayload{StateJson: `{"command":"git push --force"}`, Questions: map[string]*mgv1.SystemOneQuestion{
			"dangerous_operation": {Type: mgv1.SystemOneQuestionType_SYSTEM_ONE_QUESTION_TYPE_NOUL, InstructionsJson: `"Is this dangerous?"`},
		}},
	}))
	if err != nil || res.Msg.GetUpstreamError() != nil {
		t.Fatalf("evaluate: %+v %v", res, err)
	}
	return time.Since(started)
}

// Before: the first evaluation pays the TLS handshake. After: a warm-up on the same client opens the connection and the
// evaluation that follows reuses it (no second handshake, latency without the handshake).
func TestWarmUpstreamConnectionTakesTheHandshakeOffTheFirstEvaluation(t *testing.T) {
	const delay = 300 * time.Millisecond

	coldSrv, coldHandshakes := slowTLSJev(t, delay)
	cold := evaluateOnce(t, service.NewHandler(coldSrv.Client()), coldSrv.URL+"/v1")
	if cold < delay || coldHandshakes.Load() != 1 {
		t.Fatalf("cold evaluation %v with %d handshakes", cold, coldHandshakes.Load())
	}

	warmSrv, warmHandshakes := slowTLSJev(t, delay)
	h := service.NewHandler(warmSrv.Client())
	wres, err := h.WarmUpstreamConnection(context.Background(), connect.NewRequest(&mgv1.WarmUpstreamConnectionRequest{
		Target: &mgv1.DialectUpstreamTarget{BaseUrl: warmSrv.URL + "/v1", ApiKey: "k"},
	}))
	if err != nil || wres.Msg.GetHttpStatus() != http.StatusOK {
		t.Fatalf("warm: %+v %v", wres, err)
	}
	warm := evaluateOnce(t, h, warmSrv.URL+"/v1")
	if warmHandshakes.Load() != 1 {
		t.Fatalf("the evaluation did not reuse the warmed connection: %d handshakes", warmHandshakes.Load())
	}
	if warm >= delay/2 {
		t.Fatalf("evaluation after warm-up took %v (cold %v)", warm, cold)
	}
	t.Logf("first evaluation: cold %v, after warm-up %v (handshake %v)", cold, warm, delay)
}

func TestWarmUpstreamConnectionReportsTransportFailures(t *testing.T) {
	srv, _ := slowTLSJev(t, 0)
	url := srv.URL
	srv.Close()
	_, err := service.NewHandler(nil).WarmUpstreamConnection(context.Background(), connect.NewRequest(&mgv1.WarmUpstreamConnectionRequest{
		Target: &mgv1.DialectUpstreamTarget{BaseUrl: url + "/v1", ApiKey: "k"},
	}))
	if connect.CodeOf(err) != connect.CodeUnavailable {
		t.Fatalf("closed endpoint: %v", err)
	}
}
