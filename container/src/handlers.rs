// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! HTTP endpoint handlers for the SmallAIOS container runtime.
//!
//! Provides inference, model registry, health, readiness, and metrics endpoints.
//! All handlers are standalone functions that accept an [`HttpRequest`] and
//! optional [`ModelManager`] reference, returning an [`HttpResponse`].

use crate::json::JsonValue;
use crate::model_manager::ModelManager;
use crate::server::{HttpRequest, HttpResponse};
use smallaios_onnx_rt::session::{InferenceInput, Session};
use smallaios_onnx_rt::tensor::{DataType, Tensor, TensorShape};
use std::collections::BTreeMap;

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
            let status = if lower.contains("invalid")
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

/// GET /metrics — Prometheus-format metrics (stub).
pub fn handle_metrics() -> HttpResponse {
    HttpResponse::text(
        200,
        "# HELP models_loaded Number of loaded models\n\
         # TYPE models_loaded gauge\n\
         models_loaded 0\n\
         # HELP inference_requests_total Total inference requests\n\
         # TYPE inference_requests_total counter\n\
         inference_requests_total 0\n",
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
        let resp = handle_metrics();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "text/plain");
        let body = String::from_utf8_lossy(&resp.body);
        assert!(body.contains("models_loaded"));
        assert!(body.contains("inference_requests_total"));
        assert!(body.contains("# HELP"));
        assert!(body.contains("# TYPE"));
    }
}
