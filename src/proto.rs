use std::collections::HashMap;

use base64::Engine;
use prost::Message;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const QUESTION_TYPE_UNSPECIFIED: i32 = 0;
pub const QUESTION_TYPE_NOUL: i32 = 1;
pub const QUESTION_TYPE_CHOICE: i32 = 2;
pub const QUESTION_TYPE_SCORE: i32 = 3;
pub const QUESTION_TYPE_BOX: i32 = 4;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

mod serde_question_type {
    use super::*;

    pub fn serialize<S: Serializer>(v: &i32, s: S) -> Result<S::Ok, S::Error> {
        let name = match *v {
            QUESTION_TYPE_NOUL => "SYSTEM_ONE_QUESTION_TYPE_NOUL",
            QUESTION_TYPE_CHOICE => "SYSTEM_ONE_QUESTION_TYPE_CHOICE",
            QUESTION_TYPE_SCORE => "SYSTEM_ONE_QUESTION_TYPE_SCORE",
            QUESTION_TYPE_BOX => "SYSTEM_ONE_QUESTION_TYPE_BOX",
            _ => "SYSTEM_ONE_QUESTION_TYPE_UNSPECIFIED",
        };
        s.serialize_str(name)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
        let val = serde_json::Value::deserialize(d)?;
        match val {
            serde_json::Value::Number(n) => Ok(n.as_i64().unwrap_or(0) as i32),
            serde_json::Value::String(s) => match s.trim() {
                "SYSTEM_ONE_QUESTION_TYPE_NOUL" | "noul" | "NOUL" | "1" => Ok(QUESTION_TYPE_NOUL),
                "SYSTEM_ONE_QUESTION_TYPE_CHOICE" | "choice" | "CHOICE" | "2" => {
                    Ok(QUESTION_TYPE_CHOICE)
                }
                "SYSTEM_ONE_QUESTION_TYPE_SCORE" | "score" | "SCORE" | "3" => {
                    Ok(QUESTION_TYPE_SCORE)
                }
                "SYSTEM_ONE_QUESTION_TYPE_BOX" | "box" | "BOX" | "4" => Ok(QUESTION_TYPE_BOX),
                _ => Ok(QUESTION_TYPE_UNSPECIFIED),
            },
            _ => Ok(QUESTION_TYPE_UNSPECIFIED),
        }
    }
}

mod serde_bytes_b64 {
    use super::*;

    pub fn serialize<S: Serializer>(v: &Vec<u8>, s: S) -> Result<S::Ok, S::Error> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(v);
        s.serialize_str(&encoded)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let opt = Option::<String>::deserialize(d)?;
        let Some(raw) = opt else {
            return Ok(Vec::new());
        };
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        base64::engine::general_purpose::STANDARD
            .decode(raw.trim())
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(raw.trim()))
            .map_err(serde::de::Error::custom)
    }
}

mod serde_u64_protojson {
    use super::*;

    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let val = serde_json::Value::deserialize(d)?;
        match val {
            serde_json::Value::Number(n) => Ok(n.as_u64().unwrap_or(0)),
            serde_json::Value::String(s) => Ok(s.trim().parse::<u64>().unwrap_or(0)),
            _ => Ok(0),
        }
    }
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CanonicalUsage {
    #[prost(uint64, tag = "1")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub input_tokens: u64,
    #[prost(uint64, tag = "2")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub output_tokens: u64,
    #[prost(uint64, tag = "3")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub cache_read_tokens: u64,
    #[prost(uint64, tag = "4")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub cache_write_tokens: u64,
    #[prost(uint64, tag = "5")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub reasoning_tokens: u64,
    #[prost(uint64, tag = "6")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub cache_write_5m_tokens: u64,
    #[prost(uint64, tag = "7")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub cache_write_1h_tokens: u64,
    #[prost(uint64, tag = "8")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub audio_input_tokens: u64,
    #[prost(uint64, tag = "9")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub audio_output_tokens: u64,
    #[prost(uint64, tag = "10")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub web_search_requests: u64,
    #[prost(uint64, tag = "11")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub web_fetch_requests: u64,
    #[prost(uint64, tag = "12")]
    #[serde(with = "serde_u64_protojson", skip_serializing_if = "is_zero_u64")]
    pub prompt_tokens: u64,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemOneQuestion {
    #[prost(int32, tag = "1")]
    #[serde(with = "serde_question_type", skip_serializing_if = "is_zero_i32")]
    pub r#type: i32,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instructions_json: String,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub criteria_json: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemOneAsset {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub r#type: String,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub format: String,
    #[prost(bytes = "vec", tag = "3")]
    #[serde(with = "serde_bytes_b64", skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<u8>,
    #[prost(string, tag = "4")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub data_base64: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemOneBox {
    #[prost(double, tag = "1")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub top: f64,
    #[prost(double, tag = "2")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub bottom: f64,
    #[prost(double, tag = "3")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub left: f64,
    #[prost(double, tag = "4")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub right: f64,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemOneAnswer {
    #[prost(int32, tag = "1")]
    #[serde(with = "serde_question_type", skip_serializing_if = "is_zero_i32")]
    pub r#type: i32,
    #[prost(double, tag = "2")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub noul: f64,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub choice: String,
    #[prost(double, tag = "4")]
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub score: f64,
    #[prost(double, optional, tag = "5")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[prost(map = "string, double", tag = "6")]
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub probabilities: HashMap<String, f64>,
    #[prost(string, tag = "7")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub legend_json: String,
    #[prost(message, optional, tag = "8")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#box: Option<SystemOneBox>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemOneEvalPayload {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state_json: String,
    #[prost(map = "string, message", tag = "3")]
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub questions: HashMap<String, SystemOneQuestion>,
    #[prost(map = "string, message", tag = "4")]
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub assets: HashMap<String, SystemOneAsset>,
    #[prost(bool, tag = "5")]
    #[serde(skip_serializing_if = "is_false")]
    pub long_context: bool,
    #[prost(bool, tag = "6")]
    #[serde(skip_serializing_if = "is_false")]
    pub allow_images: bool,
    #[prost(bool, tag = "7")]
    #[serde(skip_serializing_if = "is_false")]
    pub prefer_multipart: bool,
    #[prost(bool, tag = "8")]
    #[serde(skip_serializing_if = "is_false")]
    pub compress_zstd: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpstreamModelDescriptor {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[prost(string, tag = "4")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub release_date: String,
    #[prost(string, tag = "5")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub owned_by: String,
    #[prost(string, tag = "6")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub capabilities_json: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DialectDescriptor {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dialect_id: String,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub protocol_version: String,
    #[prost(string, tag = "4")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plugin_id: String,
    #[prost(string, repeated, tag = "5")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inbound_http_paths: Vec<String>,
    #[prost(bool, tag = "6")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_streaming: bool,
    #[prost(bool, tag = "7")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_tools: bool,
    #[prost(bool, tag = "8")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_vision: bool,
    #[prost(bool, tag = "9")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_thinking: bool,
    #[prost(bool, tag = "10")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_prompt_cache: bool,
    #[prost(bool, tag = "11")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_inbound_proxy: bool,
    #[prost(bool, tag = "12")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_websocket: bool,
    #[prost(bool, tag = "13")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_token_count: bool,
    #[prost(bool, tag = "14")]
    #[serde(skip_serializing_if = "is_false")]
    pub supports_compaction: bool,
    #[prost(bool, tag = "15")]
    #[serde(skip_serializing_if = "is_false")]
    pub is_decision_engine: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DialectUpstreamTarget {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dialect_id: String,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub upstream_model: String,
    #[prost(string, tag = "4")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    #[prost(string, tag = "5")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_header: String,
    #[prost(string, tag = "6")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_prefix: String,
    #[prost(map = "string, string", tag = "7")]
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub extra_headers: HashMap<String, String>,
    #[prost(uint32, tag = "8")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub connect_timeout_ms: u32,
    #[prost(string, repeated, tag = "12")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backup_api_keys: Vec<String>,
    #[prost(string, tag = "15")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub outbound_proxy_url: String,
    #[prost(bool, tag = "16")]
    #[serde(skip_serializing_if = "is_false")]
    pub exact_endpoint: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DialectUpstreamError {
    #[prost(uint32, tag = "1")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub http_status: u32,
    #[prost(string, tag = "2")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[prost(string, tag = "3")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[prost(bool, tag = "4")]
    #[serde(skip_serializing_if = "is_false")]
    pub retryable: bool,
    #[prost(uint32, tag = "5")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub retry_after_ms: u32,
    #[prost(bool, tag = "6")]
    #[serde(skip_serializing_if = "is_false")]
    pub in_body: bool,
    #[prost(uint32, tag = "7")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub upstream_http_status: u32,
    #[prost(string, tag = "8")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_type: String,
    #[prost(string, tag = "9")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_code: String,
    #[prost(string, tag = "10")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub upstream_message: String,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GetDialectInfoRequest {}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GetDialectInfoResponse {
    #[prost(message, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dialects: Vec<DialectDescriptor>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EvaluateUpstreamSystemOneRequest {
    #[prost(message, optional, tag = "1")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DialectUpstreamTarget>,
    #[prost(message, optional, tag = "2")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<SystemOneEvalPayload>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EvaluateUpstreamSystemOneResponse {
    #[prost(string, tag = "1")]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[prost(map = "string, message", tag = "2")]
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub answers: HashMap<String, SystemOneAnswer>,
    #[prost(message, optional, tag = "3")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<CanonicalUsage>,
    #[prost(message, optional, tag = "4")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_error: Option<DialectUpstreamError>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ListDialectModelsRequest {
    #[prost(message, optional, tag = "1")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DialectUpstreamTarget>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ListDialectModelsResponse {
    #[prost(message, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<UpstreamModelDescriptor>,
    #[prost(bool, tag = "2")]
    #[serde(skip_serializing_if = "is_false")]
    pub discovered: bool,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WarmUpstreamConnectionRequest {
    #[prost(message, optional, tag = "1")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DialectUpstreamTarget>,
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WarmUpstreamConnectionResponse {
    #[prost(uint32, tag = "1")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub http_status: u32,
    #[prost(uint32, tag = "2")]
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub latency_ms: u32,
}
