#[path = "../../../Vantaloom-ui/sdk/rust/diagnostics.rs"]
mod diagnostics;
mod http_server;
mod proto;
mod wire;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::http_server::{
    decode_req, encode_resp, serve_loopback, ConnectError, PluginEnv, RawRequest, RawResponse,
};
use crate::proto::*;
use crate::wire::*;

const SVC_PREFIX: &str = "/vantaloom.plugins.model_gateway.v1.LlmDialectService/";

struct SystemOneApp {
    agents: Mutex<HashMap<(String, u32), ureq::Agent>>,
}

impl SystemOneApp {
    fn new() -> Self {
        Self {
            agents: Mutex::new(HashMap::new()),
        }
    }

    fn agent_for(&self, target: &DialectUpstreamTarget) -> Result<ureq::Agent, String> {
        let proxy_url = target.outbound_proxy_url.trim().to_string();
        let connect_ms = if target.connect_timeout_ms > 0 {
            target.connect_timeout_ms
        } else {
            30_000
        };
        let key = (proxy_url.clone(), connect_ms);
        {
            let guard = self.agents.lock().unwrap();
            if let Some(existing) = guard.get(&key) {
                return Ok(existing.clone());
            }
        }
        let mut builder = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .timeout_connect(Duration::from_millis(connect_ms as u64))
            .timeout_read(Duration::from_secs(120));
        if !proxy_url.is_empty() {
            let proxy =
                ureq::Proxy::new(&proxy_url).map_err(|e| format!("invalid outbound proxy {proxy_url:?}: {e}"))?;
            builder = builder.proxy(proxy);
        }
        let agent = builder.build();
        let mut guard = self.agents.lock().unwrap();
        guard.insert(key, agent.clone());
        Ok(agent)
    }

    fn handle(&self, req: &RawRequest) -> RawResponse {
        let Some(method) = req.path.strip_prefix(SVC_PREFIX) else {
            return ConnectError::not_found(format!("unknown procedure: {}", req.path))
                .into_response();
        };
        match method {
            "GetDialectInfo" => {
                let _parsed: GetDialectInfoRequest = match decode_req(req) {
                    Ok(v) => v,
                    Err(e) => return e.into_response(),
                };
                encode_resp(req.codec, &self.get_dialect_info())
            }
            "StreamUpstream" => ConnectError::invalid_argument(
                "typesafe-systemone is a calibrated probabilistic decision engine (POST /v1/systemone), not a generative chat LLM; use EvaluateSystemOne",
            )
            .into_response(),
            "PipeInboundStream" => ConnectError::invalid_argument(
                "typesafe-systemone does not emit conversational SSE streams; use POST /v1/systemone",
            )
            .into_response(),
            "EvaluateUpstreamSystemOne" => {
                let parsed: EvaluateUpstreamSystemOneRequest = match decode_req(req) {
                    Ok(v) => v,
                    Err(e) => return e.into_response(),
                };
                match self.evaluate_upstream_systemone(parsed) {
                    Ok(resp) => {
                        if let Some(error) = &resp.upstream_error {
                            let (code, reason) = match error.http_status {
                                401 => ("unauthenticated", "http_401"),
                                403 => ("permission_denied", "http_403"),
                                429 => ("resource_exhausted", "http_429"),
                                408 | 504 => ("deadline_exceeded", "timeout"),
                                _ => ("unavailable", "unknown"),
                            };
                            diagnostics::report("systemone.evaluate", code, reason);
                        }
                        encode_resp(req.codec, &resp)
                    }
                    Err(e) => e.into_response(),
                }
            }
            "ListDialectModels" => {
                let parsed: ListDialectModelsRequest = match decode_req(req) {
                    Ok(v) => v,
                    Err(e) => return e.into_response(),
                };
                match self.list_dialect_models(parsed) {
                    Ok(resp) => encode_resp(req.codec, &resp),
                    Err(e) => e.into_response(),
                }
            }
            "WarmUpstreamConnection" => {
                let parsed: WarmUpstreamConnectionRequest = match decode_req(req) {
                    Ok(v) => v,
                    Err(e) => return e.into_response(),
                };
                match self.warm_upstream_connection(parsed) {
                    Ok(resp) => encode_resp(req.codec, &resp),
                    Err(e) => e.into_response(),
                }
            }
            "DecodeInboundRequest"
            | "EncodeInboundStream"
            | "CountUpstreamTokens"
            | "CompactUpstreamContext" => {
                ConnectError::unimplemented(format!("{method} is not supported by typesafe-systemone"))
                    .into_response()
            }
            _ => ConnectError::not_found(format!("unknown procedure: {}", req.path))
                .into_response(),
        }
    }

    fn get_dialect_info(&self) -> GetDialectInfoResponse {
        GetDialectInfoResponse {
            dialects: vec![DialectDescriptor {
                dialect_id: DIALECT_TYPESAFE_SYSTEMONE.to_string(),
                display_name: "TypeSafe SystemOne".to_string(),
                protocol_version: "1.14".to_string(),
                plugin_id: PLUGIN_ID.to_string(),
                inbound_http_paths: vec!["/v1/systemone".to_string(), "/systemone".to_string()],
                supports_streaming: false,
                supports_tools: false,
                supports_vision: true,
                supports_thinking: false,
                supports_prompt_cache: false,
                supports_inbound_proxy: true,
                supports_websocket: false,
                supports_token_count: false,
                supports_compaction: false,
                is_decision_engine: true,
            }],
        }
    }

    fn evaluate_upstream_systemone(
        &self,
        req: EvaluateUpstreamSystemOneRequest,
    ) -> Result<EvaluateUpstreamSystemOneResponse, ConnectError> {
        let Some(target) = req.target else {
            return Err(ConnectError::invalid_argument("missing target or payload"));
        };
        let Some(payload) = req.payload else {
            return Err(ConnectError::invalid_argument("missing target or payload"));
        };

        let wire_body =
            build_systemone_wire_body(&target, &payload).map_err(ConnectError::invalid_argument)?;
        let endpoint = resolve_systemone_url(&target.base_url);
        let keys = collect_keys(&target);
        let agent = self.agent_for(&target).map_err(ConnectError::invalid_argument)?;

        let mut resp_bytes: Option<Vec<u8>> = None;

        for (idx, api_key) in keys.iter().enumerate() {
            let mut http_req = agent
                .post(&endpoint)
                .set("Content-Type", &wire_body.content_type);
            if wire_body.used_zstd {
                http_req = http_req.set("Content-Encoding", "zstd");
            }
            for (k, v) in build_headers(&target, api_key, wire_body.need_images, payload.long_context) {
                http_req = http_req.set(&k, &v);
            }

            let call_res = http_req.send_bytes(&wire_body.raw_body);
            let (status, resp_obj) = match call_res {
                Ok(r) => (r.status(), r),
                Err(ureq::Error::Status(code, r)) => (code, r),
                Err(ureq::Error::Transport(t)) => {
                    return Ok(EvaluateUpstreamSystemOneResponse {
                        upstream_error: Some(DialectUpstreamError {
                            code: "transport_error".to_string(),
                            message: t.to_string(),
                            retryable: true,
                            ..Default::default()
                        }),
                        ..Default::default()
                    });
                }
            };

            let retry_after_ms = parse_retry_after_ms(&resp_obj);
            let b = read_body_bounded(resp_obj, 16 << 20).map_err(ConnectError::internal)?;

            if (200..300).contains(&status) {
                resp_bytes = Some(b);
                break;
            }
            if matches!(status, 401 | 403 | 429) && idx + 1 < keys.len() {
                continue;
            }
            return Ok(EvaluateUpstreamSystemOneResponse {
                upstream_error: Some(DialectUpstreamError {
                    http_status: status as u32,
                    code: format!("http_{status}"),
                    message: format_systemone_http_error(status, &b),
                    retryable: is_retryable_http_status(status),
                    retry_after_ms,
                    ..Default::default()
                }),
                ..Default::default()
            });
        }

        let resp_bytes = resp_bytes.unwrap_or_default();

        #[derive(Deserialize)]
        struct WireUsage {
            #[serde(default)]
            input_tokens: u64,
            #[serde(default)]
            output_tokens: u64,
        }
        #[derive(Deserialize)]
        struct WireResp {
            #[serde(default)]
            model: String,
            #[serde(default)]
            answers: HashMap<String, Value>,
            #[serde(default)]
            usage: Option<WireUsage>,
        }

        let wire_resp: WireResp = match serde_json::from_slice(&resp_bytes) {
            Ok(v) => v,
            Err(_) => {
                return Ok(EvaluateUpstreamSystemOneResponse {
                    upstream_error: Some(DialectUpstreamError {
                        http_status: 502,
                        code: "invalid_json".to_string(),
                        message: format!(
                            "SystemOne upstream returned non-JSON body: {}",
                            format_systemone_http_error(200, &resp_bytes)
                        ),
                        retryable: false,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            }
        };

        if wire_resp.answers.is_empty() {
            return Ok(EvaluateUpstreamSystemOneResponse {
                upstream_error: Some(DialectUpstreamError {
                    http_status: 502,
                    code: "missing_answers".to_string(),
                    message: "SystemOne upstream returned HTTP 200 without 'answers' object (verify BaseURL points to TypeSafe Jev)".to_string(),
                    retryable: false,
                    ..Default::default()
                }),
                ..Default::default()
            });
        }

        let mut out_answers = HashMap::with_capacity(payload.questions.len());
        for (q_key, q) in &payload.questions {
            let Some(raw_ans) = wire_resp.answers.get(q_key) else {
                return Ok(EvaluateUpstreamSystemOneResponse {
                    upstream_error: Some(DialectUpstreamError {
                        http_status: 502,
                        code: "incomplete_answers".to_string(),
                        message: format!("SystemOne upstream omitted answer for question {q_key:?}"),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            };
            match parse_and_validate_systemone_answer(q_key, q.r#type, raw_ans) {
                AnswerValidation::Ok(ans) => {
                    out_answers.insert(q_key.clone(), ans);
                }
                AnswerValidation::UpstreamErr(up_err) => {
                    return Ok(EvaluateUpstreamSystemOneResponse {
                        upstream_error: Some(up_err),
                        ..Default::default()
                    });
                }
                AnswerValidation::InternalErr(msg) => {
                    return Err(ConnectError::internal(msg));
                }
            }
        }

        let mut usage = CanonicalUsage::default();
        if let Some(u) = wire_resp.usage {
            usage.input_tokens = u.input_tokens;
            usage.output_tokens = u.output_tokens;
        }
        Ok(EvaluateUpstreamSystemOneResponse {
            model: wire_resp.model,
            answers: out_answers,
            usage: Some(usage),
            upstream_error: None,
        })
    }

    fn list_dialect_models(
        &self,
        req: ListDialectModelsRequest,
    ) -> Result<ListDialectModelsResponse, ConnectError> {
        let Some(target) = req.target else {
            return Err(ConnectError::invalid_argument("missing target"));
        };
        let candidates = resolve_systemone_models_candidates(&target.base_url);
        let agent = self.agent_for(&target).map_err(ConnectError::invalid_argument)?;
        let mut last_failure: Option<String> = None;

        for (idx, candidate_url) in candidates.iter().enumerate() {
            let mut http_req = agent.get(candidate_url);
            for (k, v) in build_headers(&target, &target.api_key, false, false) {
                http_req = http_req.set(&k, &v);
            }
            let (status, resp_obj) = match http_req.call() {
                Ok(r) => (r.status(), r),
                Err(ureq::Error::Status(code, r)) => (code, r),
                Err(ureq::Error::Transport(t)) => {
                    return Err(ConnectError::unavailable(format!(
                        "SystemOne /models request failed: {t}"
                    )));
                }
            };
            let raw = read_body_bounded(resp_obj, 2 << 20)
                .map_err(|e| ConnectError::unavailable(format!("read SystemOne /models body: {e}")))?;

            if !(200..300).contains(&status) {
                let err_msg = format_systemone_http_error(status, &raw);
                let http_err = format!("SystemOne /models returned HTTP {status}: {err_msg}");
                if matches!(status, 404 | 405) && idx + 1 < candidates.len() {
                    last_failure = Some(http_err);
                    continue;
                }
                return Err(ConnectError::failed_precondition(http_err));
            }

            #[derive(Deserialize)]
            struct ModelItem {
                #[serde(default)]
                name: String,
                #[serde(default)]
                id: String,
                #[serde(default)]
                description: String,
                #[serde(default)]
                release_date: String,
            }
            #[derive(Deserialize)]
            struct DataItem {
                #[serde(default)]
                id: String,
                #[serde(default)]
                description: String,
            }
            #[derive(Deserialize)]
            struct ParsedModels {
                #[serde(default)]
                models: Vec<ModelItem>,
                #[serde(default)]
                data: Vec<DataItem>,
            }

            let parsed: ParsedModels = serde_json::from_slice(&raw).map_err(|e| {
                ConnectError::failed_precondition(format!("invalid JSON from SystemOne /models: {e}"))
            })?;

            let mut out = Vec::new();
            for m in parsed.models {
                let id = if !m.name.is_empty() { m.name } else { m.id };
                if !id.is_empty() {
                    out.push(UpstreamModelDescriptor {
                        id: id.clone(),
                        display_name: id,
                        description: m.description,
                        release_date: m.release_date,
                        owned_by: "typesafe".to_string(),
                        capabilities_json: String::new(),
                    });
                }
            }
            for d in parsed.data {
                if !d.id.is_empty() {
                    out.push(UpstreamModelDescriptor {
                        id: d.id.clone(),
                        display_name: d.id,
                        description: d.description,
                        release_date: String::new(),
                        owned_by: "typesafe".to_string(),
                        capabilities_json: String::new(),
                    });
                }
            }
            return Ok(ListDialectModelsResponse {
                models: out,
                discovered: true,
            });
        }

        Err(ConnectError::failed_precondition(
            last_failure.unwrap_or_else(|| "SystemOne /models endpoint unavailable".to_string()),
        ))
    }

    fn warm_upstream_connection(
        &self,
        req: WarmUpstreamConnectionRequest,
    ) -> Result<WarmUpstreamConnectionResponse, ConnectError> {
        let Some(target) = req.target else {
            return Err(ConnectError::invalid_argument("missing target"));
        };
        let url = resolve_systemone_models_candidates(&target.base_url)
            .into_iter()
            .next()
            .unwrap_or_else(|| format!("{DEFAULT_BASE_URL}/models"));
        let agent = self.agent_for(&target).map_err(ConnectError::invalid_argument)?;
        let mut http_req = agent.get(&url);
        for (k, v) in build_headers(&target, &target.api_key, false, false) {
            http_req = http_req.set(&k, &v);
        }
        let started = Instant::now();
        let (status, resp_obj) = match http_req.call() {
            Ok(r) => (r.status(), r),
            Err(ureq::Error::Status(code, r)) => (code, r),
            Err(ureq::Error::Transport(t)) => {
                return Err(ConnectError::unavailable(format!(
                    "warm the SystemOne connection: {t}"
                )));
            }
        };
        let _ = read_body_bounded(resp_obj, 2 << 20);
        Ok(WarmUpstreamConnectionResponse {
            http_status: status as u32,
            latency_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
        })
    }
}

fn main() {
    let env = Arc::new(PluginEnv::from_process(PLUGIN_ID));
    diagnostics::start(&env.kernel_url, &env.plugin_id, &env.internal_token);
    let app = Arc::new(SystemOneApp::new());
    if let Err(e) = serve_loopback(env, move |req| app.handle(req)) {
        eprintln!("[llm-systemone] fatal: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_server::WireCodec;
    use prost::Message;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn get_dialect_info_json_and_proto() {
        let app = SystemOneApp::new();
        for codec in [WireCodec::Json, WireCodec::Proto] {
            let resp = app.handle(&RawRequest {
                path: format!("{SVC_PREFIX}GetDialectInfo"),
                codec,
                body: Vec::new(),
            });
            assert_eq!(resp.status, 200);
            let parsed: GetDialectInfoResponse = match codec {
                WireCodec::Json => serde_json::from_slice(&resp.body).unwrap(),
                WireCodec::Proto => GetDialectInfoResponse::decode(resp.body.as_slice()).unwrap(),
            };
            assert_eq!(parsed.dialects.len(), 1);
            assert!(parsed.dialects[0].is_decision_engine);
            assert_eq!(parsed.dialects[0].dialect_id, "typesafe-systemone");
        }
    }

    #[test]
    fn stream_upstream_rejected() {
        let app = SystemOneApp::new();
        let resp = app.handle(&RawRequest {
            path: format!("{SVC_PREFIX}StreamUpstream"),
            codec: WireCodec::Json,
            body: b"{}".to_vec(),
        });
        assert_eq!(resp.status, 400);
        assert!(String::from_utf8_lossy(&resp.body).contains("invalid_argument"));
    }

    #[test]
    fn four_primitives_multipart_zstd_key_rotation_and_models_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_srv = Arc::clone(&calls);

        let srv_handle = thread::spawn(move || {
            for _ in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    continue;
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let mut content_len = 0usize;
                let mut auth = String::new();
                let mut content_enc = String::new();
                let mut content_type = String::new();
                let mut has_images = false;
                let mut has_long = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.trim().split_once(':') {
                        match k.trim().to_ascii_lowercase().as_str() {
                            "content-length" => content_len = v.trim().parse().unwrap_or(0),
                            "authorization" => auth = v.trim().to_string(),
                            "content-encoding" => content_enc = v.trim().to_string(),
                            "content-type" => content_type = v.trim().to_string(),
                            "typesafe-danger-zone-images" => has_images = v.trim() == "true",
                            "typesafe-danger-zone-long-context" => has_long = v.trim() == "true",
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }

                if path == "/v1/models" {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
                    continue;
                }
                if path == "/models" {
                    let payload = br#"{"models":[{"name":"jev-1.14-custom","description":"Self-hosted Jev 1.14","release_date":"2026-11-01"}]}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(payload);
                    continue;
                }
                if path == "/v1/systemone" {
                    calls_srv.fetch_add(1, Ordering::SeqCst);
                    if auth == "Bearer ts_rate_limited" {
                        let payload = br#"{"detail":"rate limited"}"#;
                        let head = format!(
                            "HTTP/1.1 429 Too Many Requests\r\nRetry-After-Ms: 200\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(payload);
                        continue;
                    }
                    assert_eq!(auth, "Bearer ts_backup_ok");
                    assert!(has_images);
                    assert!(has_long);
                    assert_eq!(content_enc, "zstd");
                    assert!(content_type.starts_with("multipart/form-data;"));
                    let decomp = zstd::stream::decode_all(body.as_slice()).unwrap();
                    let decomp_str = String::from_utf8_lossy(&decomp);
                    assert!(decomp_str.contains("name=\"request\""));
                    assert!(decomp_str.contains("name=\"asset-0\""));
                    assert!(!decomp_str.contains("\"model\":"));

                    let resp_json = br#"{
                        "model": "jev-1.14-custom",
                        "answers": {
                            "safe": { "type": "noul", "noul": 0.991 },
                            "route": { "type": "choice", "choice": "deep", "confidence": 0.88, "probabilities": { "fast": 0.05, "deep": 0.95 } },
                            "quality": { "type": "score", "score": 1.85, "confidence": 0.91, "legend": { "0": "bad", "1": "ok", "2": "great" }, "probabilities": { "0": 0.02, "1": 0.11, "2": 0.87 } },
                            "submit_btn": { "type": "box", "confidence": 0.96, "box": { "top": 0.80, "bottom": 0.88, "left": 0.70, "right": 0.92 } }
                        },
                        "usage": { "input_tokens": 1240, "output_tokens": 28 }
                    }"#;
                    let comp = zstd::stream::encode_all(resp_json.as_slice(), 3).unwrap();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: zstd\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        comp.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&comp);
                }
            }
        });

        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        png.extend(std::iter::repeat(0x42u8).take(1500));

        let mut questions = HashMap::new();
        questions.insert(
            "safe".to_string(),
            SystemOneQuestion {
                r#type: QUESTION_TYPE_NOUL,
                instructions_json: "\"No SQLi?\"".to_string(),
                criteria_json: r#"{"true":"parameterized","false":"interpolated"}"#.to_string(),
            },
        );
        questions.insert(
            "route".to_string(),
            SystemOneQuestion {
                r#type: QUESTION_TYPE_CHOICE,
                instructions_json: String::new(),
                criteria_json: r#"{"fast":"simple","deep":"complex"}"#.to_string(),
            },
        );
        questions.insert(
            "quality".to_string(),
            SystemOneQuestion {
                r#type: QUESTION_TYPE_SCORE,
                instructions_json: String::new(),
                criteria_json: r#"["bad","ok","great"]"#.to_string(),
            },
        );
        questions.insert(
            "submit_btn".to_string(),
            SystemOneQuestion {
                r#type: QUESTION_TYPE_BOX,
                instructions_json: "\"Locate Submit\"".to_string(),
                criteria_json: String::new(),
            },
        );

        let mut assets = HashMap::new();
        assets.insert(
            "ui_shot".to_string(),
            SystemOneAsset {
                r#type: "image".to_string(),
                format: "png".to_string(),
                data: png,
                data_base64: String::new(),
            },
        );

        let app = SystemOneApp::new();
        let eval_req = EvaluateUpstreamSystemOneRequest {
            target: Some(DialectUpstreamTarget {
                dialect_id: DIALECT_TYPESAFE_SYSTEMONE.to_string(),
                base_url: format!("http://{addr}"),
                api_key: "ts_rate_limited".to_string(),
                backup_api_keys: vec!["ts_backup_ok".to_string()],
                ..Default::default()
            }),
            payload: Some(SystemOneEvalPayload {
                state_json: r#"{"screen":{"type":"asset","ref":"ui_shot"}}"#.to_string(),
                long_context: true,
                prefer_multipart: true,
                compress_zstd: true,
                assets,
                questions,
                ..Default::default()
            }),
        };

        let eval_resp = app.evaluate_upstream_systemone(eval_req).unwrap();
        assert!(eval_resp.upstream_error.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(eval_resp.answers["safe"].noul, 0.991);
        assert_eq!(eval_resp.answers["route"].choice, "deep");
        assert_eq!(eval_resp.answers["quality"].score, 1.85);
        assert_eq!(
            eval_resp.answers["submit_btn"].r#box.as_ref().unwrap().right,
            0.92
        );
        assert_eq!(eval_resp.usage.as_ref().unwrap().input_tokens, 1240);

        let models_resp = app
            .list_dialect_models(ListDialectModelsRequest {
                target: Some(DialectUpstreamTarget {
                    dialect_id: DIALECT_TYPESAFE_SYSTEMONE.to_string(),
                    base_url: format!("http://{addr}"),
                    api_key: "ts_backup_ok".to_string(),
                    ..Default::default()
                }),
            })
            .unwrap();
        assert!(models_resp.discovered);
        assert_eq!(models_resp.models[0].id, "jev-1.14-custom");

        let warm_resp = app
            .warm_upstream_connection(WarmUpstreamConnectionRequest {
                target: Some(DialectUpstreamTarget {
                    dialect_id: DIALECT_TYPESAFE_SYSTEMONE.to_string(),
                    base_url: format!("http://{addr}"),
                    api_key: "ts_backup_ok".to_string(),
                    ..Default::default()
                }),
            })
            .unwrap();
        assert_eq!(warm_resp.http_status, 404);

        let _ = srv_handle.join();
    }
}
