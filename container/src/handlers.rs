// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! HTTP endpoint handlers for the SmallAIOS container runtime.
//!
//! Provides inference, model registry, health, readiness, and metrics endpoints.
//! All handlers are standalone functions that accept an [`HttpRequest`] and
//! optional [`ModelManager`] reference, returning an [`HttpResponse`].

use crate::chat_api::{run_chat, stream_chat, ChatError, ChatRegistry, WireFormat};
use crate::json::JsonValue;
use crate::model_manager::ModelManager;
use crate::server::{HttpRequest, HttpResponse};
use smallaios_onnx_rt::session::{InferenceInput, Session, SessionError};
use smallaios_onnx_rt::tensor::{DataType, Tensor, TensorShape};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// POST /v1/inference — run inference on a named model.
///
/// Parses the JSON body to extract the `"model"` field, looks it up in the
/// manager, and returns model metadata. Full inference execution is pending
/// the protobuf parser implementation (`Session::load_model()` currently
/// returns `NotImplemented`).
pub fn handle_inference(req: &HttpRequest, manager: &ModelManager) -> HttpResponse {
    if req.method != "POST" {
        return HttpResponse::json(405, r#"{"error":"method not allowed, use POST"}"#);
    }

    let body_str = core::str::from_utf8(&req.body).unwrap_or("");
    let json = match JsonValue::parse(body_str) {
        Ok(j) => j,
        Err(e) => {
            return HttpResponse::json(400, &format!(r#"{{"error":"invalid JSON: {}"}}"#, e));
        }
    };

    let model_name = match json.get("model").and_then(|v| v.as_str()) {
        Some(n) => n,
        None => {
            return HttpResponse::json(400, r#"{"error":"missing 'model' field"}"#);
        }
    };

    let start = std::time::Instant::now();

    match manager.get_model(model_name) {
        Some(info) => {
            crate::audit_hook::note_model(&info.name);
            let elapsed_us = start.elapsed().as_micros();
            HttpResponse::json(
                200,
                &format!(
                    r#"{{"model":"{}","file_size":{},"status":"inference endpoint ready, model execution pending protobuf parser","latency_us":{}}}"#,
                    info.name, info.file_size, elapsed_us
                ),
            )
        }
        None => HttpResponse::json(
            404,
            &format!(r#"{{"error":"model '{}' not found"}}"#, model_name),
        ),
    }
}

/// POST /v1/chat/completions — OpenAI Chat Completions.
///
/// Translates the request into the internal chat form, generates with
/// the named model, and answers in the OpenAI response schema — as one
/// JSON body, or as `chat.completion.chunk` server-sent events when the
/// request sets `"stream": true`. Errors use the OpenAI error envelope:
/// 400 for a malformed request, 404 for an unknown model, 500 when
/// generation fails.
pub fn handle_chat_completions(req: &HttpRequest, registry: &Arc<ChatRegistry>) -> HttpResponse {
    handle_chat(req, registry, WireFormat::OpenAi)
}

/// POST /v1/messages — Anthropic Messages.
///
/// Same generation path as [`handle_chat_completions`], with the
/// Anthropic request, response, streaming-event and error schemas.
pub fn handle_messages(req: &HttpRequest, registry: &Arc<ChatRegistry>) -> HttpResponse {
    handle_chat(req, registry, WireFormat::Anthropic)
}

/// Serves a chat request in either wire format.
fn handle_chat(
    req: &HttpRequest,
    registry: &Arc<ChatRegistry>,
    format: WireFormat,
) -> HttpResponse {
    let error = |e: ChatError| HttpResponse::json(e.status, &format.error_json(&e));
    let request = match chat_body(req).and_then(|body| format.parse_request(body)) {
        Ok(request) => request,
        Err(e) => return error(e),
    };
    crate::audit_hook::note_model(&request.model);
    if request.stream {
        return match stream_chat(request, registry, format) {
            Ok(body) => HttpResponse::event_stream(body),
            Err(e) => error(e),
        };
    }
    match run_chat(&request, registry) {
        Ok(response) => HttpResponse::json(200, &format.response_json(&response)),
        Err(e) => error(e),
    }
}

/// Checks the method and decodes the body of a chat request.
fn chat_body(req: &HttpRequest) -> Result<&str, ChatError> {
    if req.method != "POST" {
        return Err(ChatError {
            status: 405,
            message: "method not allowed, use POST".to_string(),
        });
    }
    core::str::from_utf8(&req.body).map_err(|_| ChatError {
        status: 400,
        message: "request body is not valid UTF-8".to_string(),
    })
}

/// POST /v1/inference — execute inference against a pre-initialised session.
///
/// Parses the JSON body into a model name and a set of named input
/// tensors, looks up the pre-loaded [`Session`] in `sessions`, runs
/// [`Session::run`], and serialises the resulting output tensors back
/// into the wire format documented in `docs/inference-bus.md`:
///
/// ```json
/// {"outputs":{"y":{"shape":[3,4,5],"dtype":"float32","data":[...]}},
///  "timing_us":12}
/// ```
///
/// Returns 400 on bad JSON / shape mismatches, 404 on unknown model,
/// and 500 on executor failure.
pub fn handle_inference_exec(
    req: &HttpRequest,
    sessions: &BTreeMap<String, Session>,
) -> HttpResponse {
    if req.method != "POST" {
        return HttpResponse::json(405, r#"{"error":"method not allowed, use POST"}"#);
    }

    let body_str = core::str::from_utf8(&req.body).unwrap_or("");
    let json = match JsonValue::parse(body_str) {
        Ok(j) => j,
        Err(e) => {
            return HttpResponse::json(400, &format!(r#"{{"error":"invalid JSON: {}"}}"#, e));
        }
    };

    let model_name = match json.get("model").and_then(|v| v.as_str()) {
        Some(n) => n,
        None => return HttpResponse::json(400, r#"{"error":"missing 'model' field"}"#),
    };

    crate::audit_hook::note_model(model_name);

    let session = match sessions.get(model_name) {
        Some(s) => s,
        None => {
            return HttpResponse::json(
                404,
                &format!(r#"{{"error":"model '{}' not found"}}"#, model_name),
            );
        }
    };

    let inputs_json = match json.get("inputs") {
        Some(v) => v,
        None => return HttpResponse::json(400, r#"{"error":"missing 'inputs' field"}"#),
    };
    let input_entries = match inputs_json.as_object() {
        Some(o) => o,
        None => return HttpResponse::json(400, r#"{"error":"'inputs' must be an object"}"#),
    };

    // Build typed InferenceInput list from the JSON object.
    let mut inference_inputs: Vec<InferenceInput> = Vec::with_capacity(input_entries.len());
    for (name, val) in input_entries {
        let tensor = match json_to_tensor(name, val) {
            Ok(t) => t,
            Err(e) => {
                return HttpResponse::json(
                    400,
                    &format!(r#"{{"error":"invalid input '{}': {}"}}"#, name, e),
                );
            }
        };
        inference_inputs.push(InferenceInput {
            name: name.clone(),
            tensor,
        });
    }

    let start = std::time::Instant::now();
    let outputs = match session.run(&inference_inputs) {
        Ok(o) => o,
        Err(e) => {
            // Invalid-input errors from the executor should surface as 400,
            // everything else as 500.
            let msg = format!("{}", e);
            let lower = msg.to_lowercase();
            let status = if matches!(e, SessionError::Refused(_) | SessionError::Stopped(_)) {
                503
            } else if lower.contains("invalid")
                || lower.contains("shape")
                || lower.contains("mismatch")
            {
                400
            } else {
                500
            };
            return HttpResponse::json(
                status,
                &format!(
                    r#"{{"error":"inference failed: {}"}}"#,
                    msg.replace('"', "\\\"")
                ),
            );
        }
    };
    let elapsed_us = start.elapsed().as_micros();

    HttpResponse::json(200, &serialize_outputs(&outputs, elapsed_us))
}

/// Convert a JSON `{"shape":[..],"dtype":"float32","data":[..]}` object
/// into a typed `Tensor`. Only `float32` is supported for now — add
/// more dtypes as the runtime grows.
fn json_to_tensor(name: &str, val: &JsonValue) -> Result<Tensor, String> {
    let shape_json = val
        .get("shape")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing or non-array 'shape'".to_string())?;
    let dtype = val
        .get("dtype")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing 'dtype'".to_string())?;
    let data_json = val
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing or non-array 'data'".to_string())?;

    if dtype != "float32" {
        return Err(format!(
            "unsupported dtype '{}': only float32 is wired",
            dtype
        ));
    }

    let dims: Vec<i64> = shape_json
        .iter()
        .map(|d| {
            d.as_f64()
                .map(|f| f as i64)
                .ok_or_else(|| "shape entries must be numbers".to_string())
        })
        .collect::<Result<_, _>>()?;

    let shape = TensorShape::new(dims);
    let expected_elems = shape.total_elements();
    if data_json.len() != expected_elems {
        return Err(format!(
            "data length {} does not match shape element count {}",
            data_json.len(),
            expected_elems
        ));
    }

    let mut raw_data = Vec::with_capacity(expected_elems * 4);
    for v in data_json {
        let f = v
            .as_f64()
            .ok_or_else(|| "data entries must be numbers".to_string())? as f32;
        raw_data.extend_from_slice(&f.to_le_bytes());
    }

    let mut tensor = Tensor::new(DataType::Float, shape, name.to_string());
    tensor.raw_data = raw_data;
    Ok(tensor)
}

/// Append a tensor's shape dims as a comma-separated JSON array body
/// (without the surrounding brackets).
fn append_shape_dims(dims: &[i64], buf: &mut String) {
    for (j, d) in dims.iter().enumerate() {
        if j > 0 {
            buf.push(',');
        }
        buf.push_str(&d.to_string());
    }
}

/// Append a float32 tensor's raw little-endian bytes as a
/// comma-separated JSON array body (without the surrounding brackets).
/// Non-float tensors append nothing — callers only wire float32 today.
fn append_float_tensor_data(tensor: &Tensor, buf: &mut String) {
    if tensor.data_type != DataType::Float {
        return;
    }
    let n = tensor.raw_data.len() / 4;
    for k in 0..n {
        if k > 0 {
            buf.push(',');
        }
        let bytes = [
            tensor.raw_data[k * 4],
            tensor.raw_data[k * 4 + 1],
            tensor.raw_data[k * 4 + 2],
            tensor.raw_data[k * 4 + 3],
        ];
        let v = f32::from_le_bytes(bytes);
        buf.push_str(&format!("{}", v));
    }
}

/// Serialise a single `InferenceOutput` as a JSON object entry
/// (key+value, without leading comma).
fn append_output_entry(out: &smallaios_onnx_rt::session::InferenceOutput, buf: &mut String) {
    buf.push('"');
    buf.push_str(&out.name);
    buf.push_str("\":{\"shape\":[");
    append_shape_dims(&out.tensor.shape.dims, buf);
    buf.push_str("],\"dtype\":\"");
    buf.push_str(out.tensor.data_type.name());
    buf.push_str("\",\"data\":[");
    append_float_tensor_data(&out.tensor, buf);
    buf.push_str("]}");
}

/// Serialise a slice of `InferenceOutput` (all assumed float32) into
/// the JSON wire format.
fn serialize_outputs(
    outputs: &[smallaios_onnx_rt::session::InferenceOutput],
    elapsed_us: u128,
) -> String {
    let mut buf = String::from("{\"outputs\":{");
    for (i, out) in outputs.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        append_output_entry(out, &mut buf);
    }
    buf.push_str("},\"timing_us\":");
    buf.push_str(&elapsed_us.to_string());
    buf.push('}');
    buf
}

/// GET /v1/models — list all loaded models.
pub fn handle_list_models(manager: &ModelManager) -> HttpResponse {
    let models = manager.list_models();
    let entries: Vec<String> = models
        .iter()
        .map(|m| {
            format!(
                r#"{{"name":"{}","file_size":{},"loaded":{}}}"#,
                m.name, m.file_size, m.loaded
            )
        })
        .collect();
    HttpResponse::json(200, &format!("[{}]", entries.join(",")))
}

/// GET /v1/models/{name} — get info for a specific model.
pub fn handle_get_model(req: &HttpRequest, manager: &ModelManager) -> HttpResponse {
    let name = req.path.strip_prefix("/v1/models/").unwrap_or("");
    if name.is_empty() {
        return HttpResponse::json(400, r#"{"error":"missing model name in path"}"#);
    }
    match manager.get_model(name) {
        Some(info) => HttpResponse::json(
            200,
            &format!(
                r#"{{"name":"{}","file_size":{},"loaded":{},"file_path":"{}"}}"#,
                info.name, info.file_size, info.loaded, info.file_path
            ),
        ),
        None => HttpResponse::json(404, &format!(r#"{{"error":"model '{}' not found"}}"#, name)),
    }
}

/// GET /healthz — liveness probe.
pub fn handle_health() -> HttpResponse {
    HttpResponse::json(200, r#"{"status":"healthy"}"#)
}

/// GET /readyz — readiness probe (ready when at least one model is loaded).
pub fn handle_ready(manager: &ModelManager) -> HttpResponse {
    if manager.model_count() > 0 {
        HttpResponse::json(200, r#"{"status":"ready"}"#)
    } else {
        HttpResponse::json(503, r#"{"status":"not_ready","reason":"no models loaded"}"#)
    }
}

/// What `/metrics` reports. Both values are counted by the running
/// server; nothing here is a fixed number.
#[derive(Debug)]
pub struct ServiceMetrics {
    models_loaded: usize,
    inference_requests: AtomicU64,
}

impl ServiceMetrics {
    /// `models_loaded` is the number of models that can answer a
    /// request. It is fixed at start: models are loaded once.
    pub fn new(models_loaded: usize) -> Self {
        Self {
            models_loaded,
            inference_requests: AtomicU64::new(0),
        }
    }

    /// Counts one request handed to the handler of an inference endpoint.
    pub fn count_inference_request(&self) {
        self.inference_requests.fetch_add(1, Ordering::Relaxed);
    }

    /// Requests counted so far.
    pub fn inference_requests(&self) -> u64 {
        self.inference_requests.load(Ordering::Relaxed)
    }
}

/// GET /metrics — the counted values in Prometheus text format.
pub fn handle_metrics(metrics: &ServiceMetrics) -> HttpResponse {
    HttpResponse::text(
        200,
        &format!(
            "# HELP models_loaded Models that can answer a request\n\
             # TYPE models_loaded gauge\n\
             models_loaded {}\n\
             # HELP inference_requests_total Requests handed to the handlers of \
             /v1/inference, /v1/chat/completions and /v1/messages, whatever the answer. \
             A path is matched by its beginning. A request refused before that, \
             as too large or malformed, is not counted\n\
             # TYPE inference_requests_total counter\n\
             inference_requests_total {}\n",
            metrics.models_loaded,
            metrics.inference_requests()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an [`HttpRequest`] with the given method, path, and body.
    fn make_request(method: &str, path: &str, body: &[u8]) -> HttpRequest {
        HttpRequest {
            method: method.to_string(),
            path: path.to_string(),
            headers: vec![],
            body: body.to_vec(),
        }
    }

    /// Create a [`ModelManager`] with no models (empty temp directory).
    fn empty_manager() -> (ModelManager, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        mgr.load_directory();
        (mgr, dir)
    }

    /// Create a [`ModelManager`] with one valid model.
    fn manager_with_model() -> (ModelManager, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("create temp dir");
        // Valid ONNX header: starts with 0x08 and >= 8 bytes.
        let data: Vec<u8> = vec![0x08, 0x07, 0x12, 0x04, b't', b'e', b's', b't'];
        std::fs::write(dir.path().join("resnet.onnx"), &data).unwrap();
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        mgr.load_directory();
        (mgr, dir)
    }

    // --- Inference ---

    #[test]
    fn test_handle_inference_missing_model_field() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("POST", "/v1/inference", br#"{"data":"test"}"#);
        let resp = handle_inference(&req, &mgr);
        assert_eq!(resp.status, 400);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("missing 'model' field"));
    }

    #[test]
    fn test_handle_inference_invalid_json() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("POST", "/v1/inference", b"not json");
        let resp = handle_inference(&req, &mgr);
        assert_eq!(resp.status, 400);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("invalid JSON"));
    }

    #[test]
    fn test_handle_inference_model_not_found() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("POST", "/v1/inference", br#"{"model":"nonexistent"}"#);
        let resp = handle_inference(&req, &mgr);
        assert_eq!(resp.status, 404);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("not found"));
    }

    #[test]
    fn test_handle_inference_valid_request() {
        let (mgr, _dir) = manager_with_model();
        let req = make_request("POST", "/v1/inference", br#"{"model":"resnet"}"#);
        let resp = handle_inference(&req, &mgr);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("resnet"));
        assert!(body.contains("inference endpoint ready"));
    }

    #[test]
    fn test_handle_inference_wrong_method() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("GET", "/v1/inference", b"");
        let resp = handle_inference(&req, &mgr);
        assert_eq!(resp.status, 405);
    }

    // --- Model listing ---

    #[test]
    fn test_handle_list_models_empty() {
        let (mgr, _dir) = empty_manager();
        let resp = handle_list_models(&mgr);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert_eq!(body, "[]");
    }

    #[test]
    fn test_handle_list_models_with_model() {
        let (mgr, _dir) = manager_with_model();
        let resp = handle_list_models(&mgr);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("resnet"));
        assert!(body.contains("file_size"));
    }

    // --- Get model ---

    #[test]
    fn test_handle_get_model_found() {
        let (mgr, _dir) = manager_with_model();
        let req = make_request("GET", "/v1/models/resnet", b"");
        let resp = handle_get_model(&req, &mgr);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("resnet"));
        assert!(body.contains("file_path"));
    }

    #[test]
    fn test_handle_get_model_not_found() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("GET", "/v1/models/nonexistent", b"");
        let resp = handle_get_model(&req, &mgr);
        assert_eq!(resp.status, 404);
    }

    #[test]
    fn test_handle_get_model_missing_name() {
        let (mgr, _dir) = empty_manager();
        let req = make_request("GET", "/v1/models/", b"");
        let resp = handle_get_model(&req, &mgr);
        assert_eq!(resp.status, 400);
    }

    // --- Health ---

    #[test]
    fn test_handle_health() {
        let resp = handle_health();
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("healthy"));
    }

    // --- Ready ---

    #[test]
    fn test_handle_ready_no_models() {
        let (mgr, _dir) = empty_manager();
        let resp = handle_ready(&mgr);
        assert_eq!(resp.status, 503);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("not_ready"));
    }

    #[test]
    fn test_handle_ready_with_models() {
        let (mgr, _dir) = manager_with_model();
        let resp = handle_ready(&mgr);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("ready"));
    }

    // --- Metrics ---

    #[test]
    fn test_handle_metrics() {
        let metrics = ServiceMetrics::new(3);
        metrics.count_inference_request();
        metrics.count_inference_request();
        let resp = handle_metrics(&metrics);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "text/plain");
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("\nmodels_loaded 3\n"), "{body}");
        assert!(body.contains("\ninference_requests_total 2\n"), "{body}");
        assert!(body.contains("# HELP"));
        assert!(body.contains("# TYPE"));
        // Each line is a comment or a counted value.
        let values: Vec<&str> = body.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(values, ["models_loaded 3", "inference_requests_total 2"]);
    }

    #[test]
    fn test_metrics_start_at_zero() {
        let resp = handle_metrics(&ServiceMetrics::new(0));
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("\nmodels_loaded 0\n"), "{body}");
        assert!(body.contains("\ninference_requests_total 0\n"), "{body}");
    }

    // --- Chat endpoints ---

    use crate::chat_api::test_support;

    fn chat_json(resp: &HttpResponse) -> JsonValue {
        assert_eq!(resp.content_type, "application/json");
        JsonValue::parse(core::str::from_utf8(&resp.body).unwrap()).unwrap()
    }

    #[test]
    fn chat_completions_returns_the_openai_schema() {
        let registry = test_support::registry();
        let req = make_request(
            "POST",
            "/v1/chat/completions",
            br#"{"model":"tiny","temperature":0,"max_tokens":8,
                "messages":[{"role":"user","content":"a"}]}"#,
        );
        let resp = handle_chat_completions(&req, &registry);
        assert_eq!(resp.status, 200);
        let json = chat_json(&resp);
        assert_eq!(
            json.get("object").unwrap().as_str(),
            Some("chat.completion")
        );
        assert_eq!(json.get("model").unwrap().as_str(), Some("tiny"));
        assert!(json
            .get("id")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("chatcmpl-"));
        let choices = json.get("choices").unwrap().as_array().unwrap();
        assert_eq!(choices.len(), 1);
        let message = choices[0].get("message").unwrap();
        assert_eq!(message.get("role").unwrap().as_str(), Some("assistant"));
        assert_eq!(message.get("content").unwrap().as_str(), Some("bcd"));
        assert_eq!(
            choices[0].get("finish_reason").unwrap().as_str(),
            Some("stop")
        );
        let usage = json.get("usage").unwrap();
        assert_eq!(usage.get("prompt_tokens").unwrap().as_f64(), Some(1.0));
        assert_eq!(usage.get("completion_tokens").unwrap().as_f64(), Some(4.0));
        assert_eq!(usage.get("total_tokens").unwrap().as_f64(), Some(5.0));
    }

    #[test]
    fn chat_completions_reports_length_when_cut_off() {
        let registry = test_support::registry();
        let req = make_request(
            "POST",
            "/v1/chat/completions",
            br#"{"model":"tiny","temperature":0,"max_tokens":1,
                "messages":[{"role":"user","content":"a"}]}"#,
        );
        let json = chat_json(&handle_chat_completions(&req, &registry));
        let choice = &json.get("choices").unwrap().as_array().unwrap()[0];
        assert_eq!(
            choice.get("finish_reason").unwrap().as_str(),
            Some("length")
        );
        assert_eq!(
            choice
                .get("message")
                .unwrap()
                .get("content")
                .unwrap()
                .as_str(),
            Some("b")
        );
    }

    #[test]
    fn chat_completions_errors_use_the_openai_envelope() {
        let registry = test_support::registry();
        let cases: [(&str, &[u8], u16, &str); 4] = [
            (
                "POST",
                br#"{"model":"nope","messages":[{"role":"user","content":"a"}]}"#,
                404,
                "not_found_error",
            ),
            ("POST", b"not json", 400, "invalid_request_error"),
            ("POST", &[0xff, 0xfe], 400, "invalid_request_error"),
            ("GET", b"", 405, "invalid_request_error"),
        ];
        for (method, body, status, kind) in cases {
            let resp = handle_chat_completions(
                &make_request(method, "/v1/chat/completions", body),
                &registry,
            );
            assert_eq!(resp.status, status);
            let error = chat_json(&resp);
            let error = error.get("error").unwrap();
            assert_eq!(error.get("type").unwrap().as_str(), Some(kind));
            assert!(!error.get("message").unwrap().as_str().unwrap().is_empty());
        }
    }

    #[test]
    fn messages_returns_the_anthropic_schema() {
        let registry = test_support::registry();
        let req = make_request(
            "POST",
            "/v1/messages",
            br#"{"model":"tiny","temperature":0,"max_tokens":8,
                "messages":[{"role":"user","content":"a"}]}"#,
        );
        let resp = handle_messages(&req, &registry);
        assert_eq!(resp.status, 200);
        let json = chat_json(&resp);
        assert_eq!(json.get("type").unwrap().as_str(), Some("message"));
        assert_eq!(json.get("role").unwrap().as_str(), Some("assistant"));
        assert!(json
            .get("id")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("msg_"));
        let content = json.get("content").unwrap().as_array().unwrap();
        assert_eq!(content[0].get("type").unwrap().as_str(), Some("text"));
        assert_eq!(content[0].get("text").unwrap().as_str(), Some("bcd"));
        assert_eq!(json.get("stop_reason").unwrap().as_str(), Some("end_turn"));
        assert_eq!(json.get("stop_sequence"), Some(&JsonValue::Null));
        let usage = json.get("usage").unwrap();
        assert_eq!(usage.get("input_tokens").unwrap().as_f64(), Some(1.0));
        assert_eq!(usage.get("output_tokens").unwrap().as_f64(), Some(4.0));
    }

    #[test]
    fn messages_applies_the_system_prompt_and_stop_sequences() {
        let registry = test_support::registry();
        // The system prompt "d" is rendered first, so the prompt is "da"
        // and the continuation still follows the last token, "a".
        let req = make_request(
            "POST",
            "/v1/messages",
            br#"{"model":"tiny","system":"d","temperature":0,"max_tokens":8,
                "stop_sequences":["d"],"messages":[{"role":"user","content":"a"}]}"#,
        );
        let json = chat_json(&handle_messages(&req, &registry));
        let content = json.get("content").unwrap().as_array().unwrap();
        assert_eq!(content[0].get("text").unwrap().as_str(), Some("bc"));
        assert_eq!(
            json.get("stop_reason").unwrap().as_str(),
            Some("stop_sequence")
        );
        assert_eq!(json.get("stop_sequence").unwrap().as_str(), Some("d"));
        assert_eq!(
            json.get("usage")
                .unwrap()
                .get("input_tokens")
                .unwrap()
                .as_f64(),
            Some(2.0)
        );
    }

    #[test]
    fn messages_errors_use_the_anthropic_envelope() {
        let registry = test_support::registry();
        let resp = handle_messages(
            &make_request(
                "POST",
                "/v1/messages",
                br#"{"model":"nope","max_tokens":1,"messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        );
        assert_eq!(resp.status, 404);
        let json = chat_json(&resp);
        assert_eq!(json.get("type").unwrap().as_str(), Some("error"));
        assert_eq!(
            json.get("error").unwrap().get("type").unwrap().as_str(),
            Some("not_found_error")
        );

        // max_tokens is mandatory in the Anthropic API.
        let resp = handle_messages(
            &make_request(
                "POST",
                "/v1/messages",
                br#"{"model":"tiny","messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        );
        assert_eq!(resp.status, 400);
    }

    /// Sends one request to a real server and returns (status line + headers, body).
    fn http_post(addr: std::net::SocketAddr, path: &str, body: &str) -> (String, String) {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        write!(
            stream,
            "POST {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            path,
            body.len(),
            body
        )
        .unwrap();
        stream.shutdown(std::net::Shutdown::Write).ok();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.to_string(), body.to_string())
    }

    /// Streaming over a real socket: both endpoints answer a
    /// `"stream": true` request with chunked server-sent events whose
    /// text equals the non-streamed answer, and plain requests on the
    /// same server are unaffected.
    #[test]
    fn chat_endpoints_stream_server_sent_events_over_http() {
        use crate::server::HttpServer;
        use crate::sse::decode_chunked;
        use std::sync::atomic::{AtomicBool, Ordering};

        let registry = test_support::registry();
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut server = HttpServer::bind("127.0.0.1:0", Arc::clone(&shutdown)).unwrap();
        let chat = Arc::clone(&registry);
        server.route_fn("POST", "/v1/chat/completions", move |req| {
            handle_chat_completions(req, &chat)
        });
        let chat = Arc::clone(&registry);
        server.route_fn("POST", "/v1/messages", move |req| {
            handle_messages(req, &chat)
        });
        let addr = server.local_addr().unwrap();
        let worker = std::thread::spawn(move || server.run());

        let body = r#"{"model":"tiny","temperature":0,"max_tokens":8,"stream":true,"messages":[{"role":"user","content":"a"}]}"#;
        let events = |path: &str| {
            let (head, payload) = http_post(addr, path, body);
            assert!(head.starts_with("HTTP/1.1 200"), "{}", head);
            assert!(head.contains("Content-Type: text/event-stream"), "{}", head);
            assert!(head.contains("Transfer-Encoding: chunked"), "{}", head);
            assert!(!head.contains("Content-Length"), "{}", head);
            let text = String::from_utf8(decode_chunked(payload.as_bytes()).unwrap()).unwrap();
            test_support::parse_sse(&text)
        };

        let openai = events("/v1/chat/completions");
        let text: String = openai
            .iter()
            .filter_map(|(_, e)| {
                e.get("choices")?.as_array()?[0]
                    .get("delta")?
                    .get("content")?
                    .as_str()
            })
            .collect();
        assert_eq!(text, "bcd");
        assert_eq!(openai.last().unwrap().1, JsonValue::String("[DONE]".into()));

        let anthropic = events("/v1/messages");
        let text: String = anthropic
            .iter()
            .filter(|(name, _)| name.as_deref() == Some("content_block_delta"))
            .map(|(_, e)| {
                e.get("delta")
                    .unwrap()
                    .get("text")
                    .unwrap()
                    .as_str()
                    .unwrap()
            })
            .collect();
        assert_eq!(text, "bcd");
        assert_eq!(anthropic.last().unwrap().0.as_deref(), Some("message_stop"));

        // An error found before generation starts is a plain JSON error,
        // and a non-streamed request still gets one JSON body.
        let (head, payload) = http_post(
            addr,
            "/v1/chat/completions",
            r#"{"model":"absent","stream":true,"messages":[{"role":"user","content":"a"}]}"#,
        );
        assert!(head.starts_with("HTTP/1.1 404"), "{}", head);
        assert!(head.contains("Content-Type: application/json"));
        assert!(JsonValue::parse(&payload).unwrap().get("error").is_some());

        let (head, payload) = http_post(
            addr,
            "/v1/messages",
            r#"{"model":"tiny","temperature":0,"max_tokens":8,"messages":[{"role":"user","content":"a"}]}"#,
        );
        assert!(head.contains("Content-Type: application/json"), "{}", head);
        let json = JsonValue::parse(&payload).unwrap();
        assert_eq!(
            json.get("content").unwrap().as_array().unwrap()[0]
                .get("text")
                .unwrap()
                .as_str(),
            Some("bcd")
        );

        shutdown.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }

    #[test]
    fn chat_endpoints_coexist_with_inference_over_http() {
        use crate::server::HttpServer;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let registry = test_support::registry();
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut server = HttpServer::bind("127.0.0.1:0", Arc::clone(&shutdown)).unwrap();
        let (mgr, _dir) = empty_manager();
        server.route_fn("POST", "/v1/inference", move |req| {
            handle_inference(req, &mgr)
        });
        let chat = Arc::clone(&registry);
        server.route_fn("POST", "/v1/chat/completions", move |req| {
            handle_chat_completions(req, &chat)
        });
        let chat = Arc::clone(&registry);
        server.route_fn("POST", "/v1/messages", move |req| {
            handle_messages(req, &chat)
        });
        let addr = server.local_addr().unwrap();
        let worker = std::thread::spawn(move || server.run());

        let body = r#"{"model":"tiny","temperature":0,"max_tokens":8,"messages":[{"role":"user","content":"a"}]}"#;

        let (head, payload) = http_post(addr, "/v1/chat/completions", body);
        assert!(head.starts_with("HTTP/1.1 200"), "{}", head);
        assert!(head.contains("Content-Type: application/json"));
        let json = JsonValue::parse(&payload).unwrap();
        let choice = &json.get("choices").unwrap().as_array().unwrap()[0];
        assert_eq!(
            choice
                .get("message")
                .unwrap()
                .get("content")
                .unwrap()
                .as_str(),
            Some("bcd")
        );

        let (head, payload) = http_post(addr, "/v1/messages", body);
        assert!(head.starts_with("HTTP/1.1 200"), "{}", head);
        let json = JsonValue::parse(&payload).unwrap();
        assert_eq!(json.get("stop_reason").unwrap().as_str(), Some("end_turn"));

        // The tensor endpoint still answers exactly as before.
        let (head, payload) = http_post(addr, "/v1/inference", r#"{"model":"absent"}"#);
        assert!(head.starts_with("HTTP/1.1 404"), "{}", head);
        assert_eq!(payload, r#"{"error":"model 'absent' not found"}"#);

        shutdown.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }
}
