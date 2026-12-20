use std::collections::{HashMap, HashSet};
use std::io::Read;

use base64::Engine;
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::proto::*;

pub const DIALECT_TYPESAFE_SYSTEMONE: &str = "typesafe-systemone";
pub const PLUGIN_ID: &str = "builtin.llm-systemone";
pub const DEFAULT_BASE_URL: &str = "https://api.typesafe.ai/v1";
pub const DEFAULT_OFFICIAL_MODEL: &str = "jev-latest";
pub const ZSTD_MIN_COMPRESS_BYTES: usize = 1024;

pub fn is_official_typesafe_host(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let Ok(u) = Url::parse(trimmed) else {
        return false;
    };
    u.host_str()
        .map(|h| h.to_ascii_lowercase().ends_with("typesafe.ai"))
        .unwrap_or(false)
}

pub fn resolve_systemone_url(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    if b.is_empty() {
        return format!("{DEFAULT_BASE_URL}/systemone");
    }
    if b.ends_with("/systemone") {
        return b.to_string();
    }
    if b.ends_with("/v1") {
        return format!("{b}/systemone");
    }
    if is_official_typesafe_host(b) {
        return format!("{b}/v1/systemone");
    }
    if let Ok(u) = Url::parse(b) {
        if u.path().trim_matches('/').is_empty() {
            return format!("{b}/v1/systemone");
        }
    }
    format!("{b}/systemone")
}

pub fn resolve_systemone_models_candidates(base_url: &str) -> Vec<String> {
    let b = base_url.trim().trim_end_matches('/');
    if b.is_empty() {
        return vec![format!("{DEFAULT_BASE_URL}/models")];
    }
    if let Some(prefix) = b.strip_suffix("/systemone") {
        let mut cands = vec![format!("{prefix}/models")];
        if let Some(root) = prefix.strip_suffix("/v1") {
            cands.push(format!("{root}/models"));
        }
        return cands;
    }
    if let Some(root) = b.strip_suffix("/v1") {
        return vec![format!("{b}/models"), format!("{root}/models")];
    }
    vec![format!("{b}/v1/models"), format!("{b}/models")]
}

pub fn collect_keys(target: &DialectUpstreamTarget) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |k: &str| {
        let t = k.trim().to_string();
        if seen.insert(t.clone()) {
            out.push(t);
        }
    };
    add(&target.api_key);
    for bk in &target.backup_api_keys {
        if !bk.trim().is_empty() {
            add(bk);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn build_headers(
    target: &DialectUpstreamTarget,
    api_key: &str,
    need_images: bool,
    long_context: bool,
) -> Vec<(String, String)> {
    let mut hdrs: Vec<(String, String)> = vec![
        ("Accept".to_string(), "application/json".to_string()),
        ("Accept-Encoding".to_string(), "zstd, gzip".to_string()),
    ];
    for (k, v) in &target.extra_headers {
        hdrs.push((k.clone(), v.clone()));
    }
    if need_images {
        hdrs.push(("TypeSafe-Danger-Zone-Images".to_string(), "true".to_string()));
    }
    if long_context {
        hdrs.push((
            "TypeSafe-Danger-Zone-Long-Context".to_string(),
            "true".to_string(),
        ));
    }
    let key = api_key.trim();
    if !key.is_empty() {
        let hdr = if target.auth_header.trim().is_empty() {
            "Authorization".to_string()
        } else {
            target.auth_header.trim().to_string()
        };
        let prefix = if target.auth_prefix.is_empty() && hdr.eq_ignore_ascii_case("Authorization") {
            "Bearer ".to_string()
        } else {
            target.auth_prefix.clone()
        };
        hdrs.push((hdr, format!("{prefix}{key}")));
    }
    hdrs
}

pub fn question_type_to_wire(t: i32) -> Result<&'static str, String> {
    match t {
        QUESTION_TYPE_NOUL => Ok("noul"),
        QUESTION_TYPE_CHOICE => Ok("choice"),
        QUESTION_TYPE_SCORE => Ok("score"),
        QUESTION_TYPE_BOX => Ok("box"),
        _ => Err("unsupported SystemOne question type".to_string()),
    }
}

pub fn wire_to_question_type(s: &str) -> Option<i32> {
    match s.trim().to_ascii_lowercase().as_str() {
        "noul" => Some(QUESTION_TYPE_NOUL),
        "choice" => Some(QUESTION_TYPE_CHOICE),
        "score" => Some(QUESTION_TYPE_SCORE),
        "box" => Some(QUESTION_TYPE_BOX),
        _ => None,
    }
}

pub struct WireBody {
    pub raw_body: Vec<u8>,
    pub content_type: String,
    pub used_zstd: bool,
    pub need_images: bool,
}

pub fn build_systemone_wire_body(
    target: &DialectUpstreamTarget,
    payload: &SystemOneEvalPayload,
) -> Result<WireBody, String> {
    if payload.questions.is_empty() {
        return Err("SystemOne payload requires at least one question".to_string());
    }

    let state_val: Value = {
        let s = payload.state_json.trim();
        if s.is_empty() {
            Value::String(String::new())
        } else if let Ok(v) = serde_json::from_str::<Value>(s) {
            v
        } else {
            Value::String(payload.state_json.clone())
        }
    };

    let mut need_images = payload.allow_images || !payload.assets.is_empty();
    let mut questions_map = Map::new();

    for (q_key, q) in &payload.questions {
        if q_key.trim().is_empty() {
            return Err("SystemOne question key cannot be empty".to_string());
        }
        let t_wire =
            question_type_to_wire(q.r#type).map_err(|e| format!("question {q_key:?}: {e}"))?;
        if q.r#type == QUESTION_TYPE_BOX {
            need_images = true;
        }

        let mut q_obj = Map::new();
        q_obj.insert("type".to_string(), Value::String(t_wire.to_string()));

        let inst = q.instructions_json.trim();
        if !inst.is_empty() {
            let v = serde_json::from_str::<Value>(inst)
                .unwrap_or_else(|_| Value::String(q.instructions_json.clone()));
            q_obj.insert("instructions".to_string(), v);
        }

        let crit_str = q.criteria_json.trim();
        match q.r#type {
            QUESTION_TYPE_NOUL => {
                if !crit_str.is_empty() && crit_str != "null" {
                    let parsed: Value = serde_json::from_str(crit_str).map_err(|_| {
                        format!(
                            "noul question {q_key:?} criteria must be JSON object with 'true'/'false' keys"
                        )
                    })?;
                    let Some(obj) = parsed.as_object() else {
                        return Err(format!(
                            "noul question {q_key:?} criteria must be JSON object with 'true'/'false' keys"
                        ));
                    };
                    for ck in obj.keys() {
                        if ck != "true" && ck != "false" {
                            return Err(format!(
                                "noul question {q_key:?} criteria contains invalid key {ck:?} (only 'true'/'false' allowed)"
                            ));
                        }
                    }
                    q_obj.insert("criteria".to_string(), parsed);
                }
            }
            QUESTION_TYPE_CHOICE => {
                let parsed: Value = serde_json::from_str(crit_str).map_err(|_| {
                    format!("choice question {q_key:?} requires criteria object with 1..255 keys")
                })?;
                let Some(obj) = parsed.as_object() else {
                    return Err(format!(
                        "choice question {q_key:?} requires criteria object with 1..255 keys"
                    ));
                };
                if obj.is_empty() || obj.len() > 255 {
                    return Err(format!(
                        "choice question {q_key:?} requires criteria object with 1..255 keys"
                    ));
                }
                for ck in obj.keys() {
                    if ck.trim().is_empty() {
                        return Err(format!("choice question {q_key:?} has empty option key"));
                    }
                }
                q_obj.insert("criteria".to_string(), parsed);
            }
            QUESTION_TYPE_SCORE => {
                let parsed: Value = serde_json::from_str(crit_str).map_err(|_| {
                    format!("score question {q_key:?} requires criteria array with 2..10 levels")
                })?;
                let Some(arr) = parsed.as_array() else {
                    return Err(format!(
                        "score question {q_key:?} requires criteria array with 2..10 levels"
                    ));
                };
                if arr.len() < 2 || arr.len() > 10 {
                    return Err(format!(
                        "score question {q_key:?} requires criteria array with 2..10 levels"
                    ));
                }
                q_obj.insert("criteria".to_string(), parsed);
            }
            _ => {}
        }
        questions_map.insert(q_key.clone(), Value::Object(q_obj));
    }

    let mut req_map = Map::new();
    req_map.insert("state".to_string(), state_val);
    req_map.insert("questions".to_string(), Value::Object(questions_map));

    let mut model = target.upstream_model.trim().to_string();
    if model.is_empty() {
        model = payload.model.trim().to_string();
    }
    if model.is_empty() && is_official_typesafe_host(&target.base_url) {
        model = DEFAULT_OFFICIAL_MODEL.to_string();
    }
    if !model.is_empty() {
        req_map.insert("model".to_string(), Value::String(model));
    }

    let mut asset_keys: Vec<String> = payload.assets.keys().cloned().collect();
    asset_keys.sort();
    let has_binary_asset = payload.assets.values().any(|a| !a.data.is_empty());

    let use_multipart = payload.prefer_multipart && !asset_keys.is_empty() && has_binary_asset;
    let (raw_body, content_type) = if use_multipart {
        let mut assets_wire = Map::new();
        struct BinPart {
            part_name: String,
            filename: String,
            mime_type: &'static str,
            data: Vec<u8>,
        }
        let mut parts: Vec<BinPart> = Vec::with_capacity(asset_keys.len());
        for (idx, ak) in asset_keys.iter().enumerate() {
            let a = &payload.assets[ak];
            let raw_bytes = if !a.data.is_empty() {
                a.data.clone()
            } else if !a.data_base64.is_empty() {
                base64::engine::general_purpose::STANDARD
                    .decode(strip_data_uri_prefix(&a.data_base64))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let part_name = format!("asset-{idx}");
            let ext = normalize_img_format(&a.format);
            let mime_type = if ext == "jpeg" {
                "image/jpeg"
            } else {
                "image/png"
            };
            let mut aw = Map::new();
            aw.insert("type".to_string(), Value::String("image".to_string()));
            aw.insert("part".to_string(), Value::String(part_name.clone()));
            assets_wire.insert(ak.clone(), Value::Object(aw));
            parts.push(BinPart {
                filename: format!("{part_name}.{ext}"),
                part_name,
                mime_type,
                data: raw_bytes,
            });
        }
        req_map.insert("assets".to_string(), Value::Object(assets_wire));
        let req_json =
            serde_json::to_vec(&Value::Object(req_map)).map_err(|e| e.to_string())?;

        let boundary = "----VantaloomSystemOneBoundary7f9c2e1b";
        let mut buf: Vec<u8> = Vec::with_capacity(req_json.len() + 256);
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(b"Content-Disposition: form-data; name=\"request\"\r\n");
        buf.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
        buf.extend_from_slice(&req_json);
        buf.extend_from_slice(b"\r\n");
        for bp in parts {
            buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            buf.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n",
                    bp.part_name, bp.filename
                )
                .as_bytes(),
            );
            buf.extend_from_slice(format!("Content-Type: {}\r\n\r\n", bp.mime_type).as_bytes());
            buf.extend_from_slice(&bp.data);
            buf.extend_from_slice(b"\r\n");
        }
        buf.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        (buf, format!("multipart/form-data; boundary={boundary}"))
    } else {
        if !asset_keys.is_empty() {
            let mut assets_wire = Map::new();
            for ak in &asset_keys {
                let a = &payload.assets[ak];
                let mut b64 = strip_data_uri_prefix(&a.data_base64).to_string();
                if b64.is_empty() && !a.data.is_empty() {
                    b64 = base64::engine::general_purpose::STANDARD.encode(&a.data);
                }
                let mut aw = Map::new();
                aw.insert("type".to_string(), Value::String("image".to_string()));
                aw.insert(
                    "format".to_string(),
                    Value::String(normalize_img_format(&a.format).to_string()),
                );
                aw.insert("data_base64".to_string(), Value::String(b64));
                assets_wire.insert(ak.clone(), Value::Object(aw));
            }
            req_map.insert("assets".to_string(), Value::Object(assets_wire));
        }
        let body = serde_json::to_vec(&Value::Object(req_map)).map_err(|e| e.to_string())?;
        (body, "application/json".to_string())
    };

    if payload.compress_zstd && raw_body.len() >= ZSTD_MIN_COMPRESS_BYTES {
        if let Ok(comp) = zstd::stream::encode_all(raw_body.as_slice(), 3) {
            return Ok(WireBody {
                raw_body: comp,
                content_type,
                used_zstd: true,
                need_images,
            });
        }
    }

    Ok(WireBody {
        raw_body,
        content_type,
        used_zstd: false,
        need_images,
    })
}

pub fn read_body_bounded(resp: ureq::Response, max_bytes: usize) -> Result<Vec<u8>, String> {
    let is_zstd = resp
        .header("Content-Encoding")
        .map(|h| h.eq_ignore_ascii_case("zstd"))
        .unwrap_or(false);
    let mut raw = Vec::new();
    resp.into_reader()
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| format!("read response body: {e}"))?;
    if raw.len() > max_bytes {
        return Err(format!("response body exceeds limit ({max_bytes} bytes)"));
    }
    if is_zstd {
        let mut decoder =
            zstd::stream::read::Decoder::new(raw.as_slice()).map_err(|e| format!("zstd init: {e}"))?;
        let mut out = Vec::new();
        decoder
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut out)
            .map_err(|e| format!("zstd decode: {e}"))?;
        if out.len() > max_bytes {
            return Err(format!(
                "decompressed zstd body exceeds limit ({max_bytes} bytes)"
            ));
        }
        return Ok(out);
    }
    Ok(raw)
}

#[derive(Deserialize)]
struct WireBox {
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
}

#[derive(Deserialize)]
struct WireAnswer {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    noul: Option<f64>,
    #[serde(default)]
    choice: String,
    #[serde(default)]
    score: Option<f64>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    probabilities: HashMap<String, f64>,
    #[serde(default)]
    legend: Option<Value>,
    #[serde(rename = "box", default)]
    b: Option<WireBox>,
}

pub enum AnswerValidation {
    Ok(SystemOneAnswer),
    UpstreamErr(DialectUpstreamError),
    InternalErr(String),
}

pub fn parse_and_validate_systemone_answer(
    q_key: &str,
    expected_type: i32,
    raw_ans: &Value,
) -> AnswerValidation {
    let a: WireAnswer = match serde_json::from_value(raw_ans.clone()) {
        Ok(v) => v,
        Err(e) => return AnswerValidation::InternalErr(format!("invalid answer {q_key:?}: {e}")),
    };
    let Some(ans_type) = wire_to_question_type(&a.kind) else {
        return AnswerValidation::UpstreamErr(DialectUpstreamError {
            http_status: 502,
            code: "answer_type_mismatch".to_string(),
            message: format!(
                "question {q_key:?} expected type {expected_type}, got {:?}",
                a.kind
            ),
            ..Default::default()
        });
    };
    if ans_type != expected_type {
        return AnswerValidation::UpstreamErr(DialectUpstreamError {
            http_status: 502,
            code: "answer_type_mismatch".to_string(),
            message: format!(
                "question {q_key:?} expected type {expected_type}, got {:?}",
                a.kind
            ),
            ..Default::default()
        });
    }
    if let Some(conf) = a.confidence {
        if !conf.is_finite() || conf < -1e-6 || conf > 1.000001 {
            return AnswerValidation::InternalErr(format!(
                "non-finite/out-of-bounds confidence for {q_key:?}"
            ));
        }
    }
    for (pk, pv) in &a.probabilities {
        if !pv.is_finite() || *pv < -1e-6 || *pv > 1.000001 {
            return AnswerValidation::InternalErr(format!(
                "invalid probability {pk}={pv} for {q_key:?}"
            ));
        }
    }

    let mut proto_ans = SystemOneAnswer {
        r#type: ans_type,
        confidence: a.confidence,
        probabilities: a.probabilities,
        ..Default::default()
    };

    match ans_type {
        QUESTION_TYPE_NOUL => {
            let Some(v) = a.noul else {
                return AnswerValidation::InternalErr(format!("invalid noul value for {q_key:?}"));
            };
            if !v.is_finite() || v < -1e-6 || v > 1.000001 {
                return AnswerValidation::InternalErr(format!("invalid noul value for {q_key:?}"));
            }
            proto_ans.noul = v;
        }
        QUESTION_TYPE_CHOICE => {
            if a.choice.is_empty() {
                return AnswerValidation::InternalErr(format!(
                    "empty choice answer for {q_key:?}"
                ));
            }
            proto_ans.choice = a.choice;
        }
        QUESTION_TYPE_SCORE => {
            let Some(v) = a.score else {
                return AnswerValidation::InternalErr(format!("invalid score value for {q_key:?}"));
            };
            if !v.is_finite() {
                return AnswerValidation::InternalErr(format!("invalid score value for {q_key:?}"));
            }
            proto_ans.score = v;
            if let Some(leg) = a.legend {
                if !leg.is_null() {
                    proto_ans.legend_json = leg.to_string();
                }
            }
        }
        QUESTION_TYPE_BOX => {
            let Some(b) = a.b else {
                return AnswerValidation::InternalErr(format!(
                    "invalid box coordinates for {q_key:?}"
                ));
            };
            if !b.top.is_finite()
                || !b.bottom.is_finite()
                || !b.left.is_finite()
                || !b.right.is_finite()
            {
                return AnswerValidation::InternalErr(format!(
                    "invalid box coordinates for {q_key:?}"
                ));
            }
            proto_ans.r#box = Some(SystemOneBox {
                top: b.top,
                bottom: b.bottom,
                left: b.left,
                right: b.right,
            });
        }
        _ => {}
    }

    AnswerValidation::Ok(proto_ans)
}

pub fn normalize_img_format(f: &str) -> &'static str {
    match f.trim().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "image/jpeg" => "jpeg",
        _ => "png",
    }
}

pub fn strip_data_uri_prefix(s: &str) -> &str {
    let t = s.trim();
    if let Some(idx) = t.find(";base64,") {
        &t[idx + ";base64,".len()..]
    } else {
        t
    }
}

pub fn format_systemone_http_error(status: u16, raw: &[u8]) -> String {
    if status == 422 {
        #[derive(Deserialize)]
        struct ValItem {
            #[serde(default)]
            loc: Vec<Value>,
            #[serde(default)]
            msg: String,
        }
        #[derive(Deserialize)]
        struct ValErr {
            #[serde(default)]
            detail: Vec<ValItem>,
        }
        if let Ok(ve) = serde_json::from_slice::<ValErr>(raw) {
            if !ve.detail.is_empty() {
                let parts: Vec<String> = ve
                    .detail
                    .into_iter()
                    .map(|d| {
                        let loc = d
                            .loc
                            .into_iter()
                            .map(|v| match v {
                                Value::String(s) => s,
                                other => other.to_string(),
                            })
                            .collect::<Vec<_>>()
                            .join(".");
                        format!("{loc}: {}", d.msg)
                    })
                    .collect();
                return parts.join("; ");
            }
        }
    }
    if let Ok(v) = serde_json::from_slice::<Value>(raw) {
        if let Some(d) = v.get("detail").and_then(|x| x.as_str()) {
            if !d.is_empty() {
                return d.to_string();
            }
        }
        if let Some(m) = v
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|x| x.as_str())
        {
            if !m.is_empty() {
                return m.to_string();
            }
        }
    }
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.len() > 1024 {
        let mut end = 1024;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...(truncated)", &trimmed[..end])
    } else {
        trimmed.to_string()
    }
}

pub fn is_retryable_http_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 520..=524)
}

pub fn parse_retry_after_ms(resp: &ureq::Response) -> u32 {
    if let Some(ms_str) = resp.header("Retry-After-Ms") {
        if let Ok(ms) = ms_str.trim().parse::<u32>() {
            return ms;
        }
    }
    if let Some(sec_str) = resp.header("Retry-After") {
        if let Ok(sec) = sec_str.trim().parse::<f64>() {
            if sec.is_finite() && sec > 0.0 {
                return (sec * 1000.0).min(u32::MAX as f64) as u32;
            }
        }
    }
    0
}
