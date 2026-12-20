// Binary `vantaloom-plugin-llm-systemone` is an independent, hot-replaceable protocol plugin
// providing `llm.dialect.typesafe-systemone` (`POST /v1/systemone` & `GET /v1/models`).
package main

import (
	"net/http"

	"vantaloom.dev/plugins/llm-systemone/service"
	"vantaloom.dev/proto/gen/vantaloom/plugins/model_gateway/v1/model_gatewayv1connect"
	"vantaloom.dev/sdk/go/plugin"
	"vantaloom.dev/sdk/go/transport"
)

func main() {
	plugin.Run("builtin.llm-systemone", func(_ plugin.RuntimeEnv, _ *plugin.Scope, mux *http.ServeMux) error {
		svc := service.NewHandler(nil)
		path, h := model_gatewayv1connect.NewLlmDialectServiceHandler(svc, transport.DefaultHandlerOptions()...)
		mux.Handle(path, h)
		return nil
	})
}
