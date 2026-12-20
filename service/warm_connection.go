package service

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"time"

	"connectrpc.com/connect"

	mgv1 "vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1"
)

// WarmUpstreamConnection opens (or refreshes) the connection to the JEV endpoint (L75): one authenticated GET of the
// channel's models list — free, on the same host as POST /v1/systemone and on the very client (connection pool, proxy)
// the evaluations use, so the next evaluation reuses the warm TLS connection. Any HTTP answer means the connection is
// up; the status is reported, not judged (a 404 on a mount without /models warms just as well). The body is drained so
// the connection goes back to the pool.
func (h *Handler) WarmUpstreamConnection(ctx context.Context, req *connect.Request[mgv1.WarmUpstreamConnectionRequest]) (*connect.Response[mgv1.WarmUpstreamConnectionResponse], error) {
	target := req.Msg.GetTarget()
	if target == nil {
		return nil, connect.NewError(connect.CodeInvalidArgument, errors.New("missing target"))
	}
	url := resolveSystemOneModelsCandidates(target.GetBaseUrl())[0]
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return nil, connect.NewError(connect.CodeInvalidArgument, err)
	}
	applySystemOneHeaders(httpReq.Header, target, target.GetApiKey(), false, false)
	started := time.Now()
	resp, err := h.clientFor(target).Do(httpReq)
	if err != nil {
		return nil, connect.NewError(connect.CodeUnavailable, fmt.Errorf("warm the SystemOne connection: %w", err))
	}
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 2<<20))
	_ = resp.Body.Close()
	return connect.NewResponse(&mgv1.WarmUpstreamConnectionResponse{
		HttpStatus: uint32(resp.StatusCode),
		LatencyMs:  uint32(time.Since(started).Milliseconds()),
	}), nil
}
