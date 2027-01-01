// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS container binary entry point.
//!
//! This is the Linux userspace binary that runs when SmallAIOS is deployed
//! as a container (Docker/K8s). It bootstraps the unikernel subsystems
//! using the host kernel's syscall interface via musl libc.

#[cfg(feature = "audit-export")]
#[allow(dead_code)]
mod audit_export_runtime;
mod audit_hook;
#[allow(dead_code)]
mod chat_api;
#[allow(dead_code)]
mod handlers;
#[allow(dead_code)]
mod json;
#[cfg(feature = "audit-export")]
mod management_console;
mod memory;
#[allow(dead_code)]
mod model_manager;
#[allow(dead_code)]
mod server;
mod sse;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use smallaios_bus::can::controller::{CanController, CanMode, MockCanController};
use smallaios_bus::can::inference_adapter::{AdapterConfig, CanInferenceAdapter};
use smallaios_ipc::dataflow_runner::{DataflowRunner, DataflowRunnerConfig};
use smallaios_onnx_rt::model_verify::{self, ModelVerifyResult};
use smallaios_onnx_rt::session::{self, Session, SessionConfig};

fn main() {
    // Explicit standalone mode: no HTTP listener or inference workers start.
    if std::env::args().any(|a| a == "--management-console") {
        #[cfg(feature = "audit-export")]
        {
            if let Err(error) = audit_export_runtime::run_management_console() {
                eprintln!("management console: {error}");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(feature = "audit-export"))]
        {
            eprintln!("management console requires the audit-export build feature");
            std::process::exit(2);
        }
    }
    // Health check mode: ask the running server, then exit. Nothing
    // else is started, so the check works beside the server it asks.
    if std::env::args().any(|a| a == "--health-check") {
        let port = std::env::var("SMALLAIOS_PORT").unwrap_or_else(|_| "8080".to_string());
        match health_check(&port) {
            Ok(()) => {
                println!("ok");
                return;
            }
            Err(reason) => {
                eprintln!("health check failed: {reason}");
                std::process::exit(1);
            }
        }
    }

    // Approved D22: absent from feature-off builds, and inactive after one
    // bounded read of missing/disabled configuration. Unsafe local startup
    // configuration or audit storage refuses service before HTTP binds.
    #[cfg(feature = "audit-export")]
    let audit_runtime = match audit_export_runtime::start_configured() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("audit-export startup: {error}");
            std::process::exit(1);
        }
    };

    println!("SmallAIOS {}", env!("CARGO_PKG_VERSION"));
    println!("Container mode: running as Linux userspace process");

    // Read configuration from environment variables.
    let model_dir = std::env::var("SMALLAIOS_MODEL_DIR").unwrap_or_else(|_| "/models".to_string());
    let port = std::env::var("SMALLAIOS_PORT").unwrap_or_else(|_| "8080".to_string());
    let gpu_backend = std::env::var("SMALLAIOS_GPU_BACKEND").unwrap_or_else(|_| "cpu".to_string());
    let bus_backend = std::env::var("SMALLAIOS_BUS_BACKEND").unwrap_or_else(|_| "none".to_string());

    println!(
        "Config: model_dir={}, port={}, gpu={}, bus_backend={}",
        model_dir, port, gpu_backend, bus_backend
    );

    // HTTP service audit events (D26): inert unless export is enabled. An
    // unrecordable container_start refuses service before HTTP binds.
    #[cfg(feature = "audit-export")]
    let audit = audit_export_runtime::http_audit_for(audit_runtime.as_ref())
        .map(audit_hook::AuditHandle::new)
        .unwrap_or_else(|error| audit_hook::refuse_startup(&error));
    #[cfg(not(feature = "audit-export"))]
    let audit = audit_hook::AuditHandle;
    if let Err(error) = audit.container_start(&gpu_backend, &bus_backend) {
        audit_hook::refuse_startup(&error);
    }

    // Initialize CUDA runtime if requested.
    #[cfg(feature = "cuda")]
    let cuda_runtime = if gpu_backend == "cuda" {
        let precision_str =
            std::env::var("SMALLAIOS_GPU_PRECISION").unwrap_or_else(|_| "tf32".to_string());
        let precision = smallaios_onnx_rt::cuda::GpuPrecision::from_str(&precision_str);
        println!("GPU precision mode: {:?}", precision);
        match smallaios_onnx_rt::cuda::CudaRuntime::init_with_precision(precision) {
            Ok(rt) => {
                println!(
                    "CUDA initialized: {} (compute {}.{}, {} MB VRAM, CUDA {})",
                    rt.device.name,
                    rt.device.compute_major,
                    rt.device.compute_minor,
                    rt.device.total_mem_bytes / (1024 * 1024),
                    rt.cuda_version / 1000,
                );
                Some(std::sync::Arc::new(rt))
            }
            Err(e) => {
                eprintln!(
                    "WARNING: GPU backend=cuda requested but CUDA init failed: {}",
                    e
                );
                eprintln!("  Falling back to CPU inference");
                None
            }
        }
    } else {
        None
    };

    // Boot phase: discover and validate models.
    println!("Loading models from '{}'...", model_dir);
    let mut manager = model_manager::ModelManager::new(&model_dir);
    let budget = memory_budget_from_env(std::env::var("SMALLAIOS_MAX_MODEL_MB").ok().as_deref());
    let available_ram = memory::available_ram_bytes().unwrap_or(0);
    println!("{}", memory_budget_summary(&budget, available_ram));
    manager.set_memory_budget(budget, available_ram);
    let count = manager.load_directory();
    println!("Found {} model(s)", count);

    // Setup graceful shutdown via atomic flag.
    let shutdown = Arc::new(AtomicBool::new(false));
    setup_signal_handler(Arc::clone(&shutdown));

    // Wrap manager in Arc for sharing with route closures.
    let manager = Arc::new(manager);

    // Build the inference session map for the HTTP handler. This
    // parses each .onnx file once at startup so request handling is
    // pure dispatch. Failures are logged by `load_sessions` itself.
    let http_sessions: Arc<BTreeMap<String, Session>> = Arc::new(load_sessions(
        &manager,
        #[cfg(feature = "cuda")]
        &cuda_runtime,
    ));
    println!("HTTP inference sessions ready: {}", http_sessions.len());

    // Bus/dataflow runner startup (zenoh/dds/can/none).
    let runner_handles =
        enable_dataflow_runner(&bus_backend, Arc::clone(&manager), Arc::clone(&shutdown));

    // Build HTTP server and register routes.
    let addr = format!("0.0.0.0:{}", port);
    let mut http = match server::HttpServer::bind(&addr, Arc::clone(&shutdown)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ERROR: failed to bind {}: {}", addr, e);
            let errno = e.raw_os_error().unwrap_or(libc::EIO);
            audit.shutdown(audit_hook::StopReason::BindFailed(-errno));
            // exit() runs no destructors: stop the exporter explicitly.
            #[cfg(feature = "audit-export")]
            drop(audit_runtime);
            std::process::exit(1);
        }
    };

    // Chat-capable models, and the values that `/metrics` reports.
    let chat_registry = Arc::new(load_chat_registry(&manager, &http_sessions));
    println!("Chat-capable models: {}", chat_registry.len());
    let metrics = Arc::new(handlers::ServiceMetrics::new(answering_models(
        &http_sessions,
        &chat_registry,
    )));

    // Inference. A model without a session gets a 404.
    let counter = Arc::clone(&metrics);
    let sessions = Arc::clone(&http_sessions);
    http.route_fn("POST", "/v1/inference", move |req| {
        counter.count_inference_request();
        handlers::handle_inference_exec(req, &sessions)
    });

    // Chat endpoints — OpenAI and Anthropic formats over the same
    // generation path. Registered even with no chat-capable model so
    // clients get a structured 404 rather than a bare "not found".
    let chat = Arc::clone(&chat_registry);
    let counter = Arc::clone(&metrics);
    http.route_fn("POST", "/v1/chat/completions", move |req| {
        counter.count_inference_request();
        handlers::handle_chat_completions(req, &chat)
    });
    let chat = Arc::clone(&chat_registry);
    let counter = Arc::clone(&metrics);
    http.route_fn("POST", "/v1/messages", move |req| {
        counter.count_inference_request();
        handlers::handle_messages(req, &chat)
    });

    // Model registry — specific model must be registered before the list
    // route so the longer prefix matches first.
    let mgr = Arc::clone(&manager);
    http.route_fn("GET", "/v1/models/", move |req| {
        handlers::handle_get_model(req, &mgr)
    });
    let mgr = Arc::clone(&manager);
    http.route_fn("GET", "/v1/models", move |_req| {
        handlers::handle_list_models(&mgr)
    });

    // Health / readiness / metrics
    http.route("GET", "/healthz", |_req| handlers::handle_health());
    let mgr = Arc::clone(&manager);
    http.route_fn("GET", "/readyz", move |_req| handlers::handle_ready(&mgr));
    http.route_fn("GET", "/metrics", move |_req| {
        handlers::handle_metrics(&metrics)
    });

    if let Err(error) = audit.begin_service(
        &mut http,
        manager.discovered(),
        |name| http_sessions.contains_key(name) || chat_registry.contains_key(name),
        &port,
    ) {
        audit_hook::refuse_startup(&error);
    }

    println!("Ready. Listening on {}", addr);
    http.run();
    println!("Shutting down...");

    // Ensure the shutdown flag is set so runner threads can observe it
    // (the HTTP server loop already sets it on SIGTERM, but be defensive
    // in case we fall out of `run()` via some other code path).
    shutdown.store(true, Ordering::Relaxed);
    for handle in runner_handles {
        let _ = handle.join();
    }
    audit.shutdown(audit_hook::StopReason::Signal);
}

/// How long `--health-check` waits for the server, from connecting to
/// the end of the answer. The compose file gives the check 5 seconds.
///
/// The server answers one request at a time (`server.rs`), so a check
/// that arrives during a long answer fails here although the server
/// works. `docs/getting-started.rst` and the compose file say so.
const HEALTH_CHECK_BUDGET: Duration = Duration::from_secs(3);

/// Asks the server on this machine's `port` for `/healthz`.
///
/// `Ok` only for status 200 with the body that [`handlers::handle_health`]
/// sends. No server, another service on the port, an answer that is not
/// "healthy" and a server that does not answer in time are all errors.
fn health_check(port: &str) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    let port: u16 = port
        .parse()
        .map_err(|_| format!("SMALLAIOS_PORT={port:?} is not a port number"))?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let deadline = std::time::Instant::now() + HEALTH_CHECK_BUDGET;
    let remaining = || {
        deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| format!("no full answer from {addr} in {HEALTH_CHECK_BUDGET:?}"))
    };

    let mut stream = TcpStream::connect_timeout(&addr, remaining()?)
        .map_err(|e| format!("no server at {addr}: {e}"))?;
    stream
        .set_write_timeout(Some(remaining()?))
        .map_err(|e| format!("set_write_timeout: {e}"))?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(|e| format!("request to {addr} failed: {e}"))?;

    // The answer is short. Read until the server closes, the answer is
    // too long to be ours, or the time is over.
    let mut answer = Vec::new();
    let mut chunk = [0u8; 512];
    while answer.len() < 4096 {
        stream
            .set_read_timeout(Some(remaining()?))
            .map_err(|e| format!("set_read_timeout: {e}"))?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                remaining()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("answer from {addr} broke off: {e}")),
        }
    }
    health_answer_is_good(&String::from_utf8_lossy(&answer))
        .map_err(|reason| format!("{addr} {reason}"))
}

/// Whether a raw HTTP answer is the one a healthy server gives to
/// `/healthz`.
fn health_answer_is_good(answer: &str) -> Result<(), String> {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| String::from("gave no HTTP answer"))?;
    let status_line = head.lines().next().unwrap_or("");
    let mut parts = status_line.split(' ');
    let is_http = parts.next().is_some_and(|v| v.starts_with("HTTP/1."));
    if !is_http || parts.next() != Some("200") {
        return Err(format!("answered {status_line:?}"));
    }
    if body.trim() != r#"{"status":"healthy"}"# {
        return Err(String::from("answered 200 without the healthy status"));
    }
    Ok(())
}

/// Number of models that can answer a request: those with a session
/// for `/v1/inference` and those that only serve the chat endpoints.
/// A file that was found but could not be loaded is not counted.
fn answering_models(
    sessions: &BTreeMap<String, Session>,
    chat_registry: &chat_api::ChatRegistry,
) -> usize {
    sessions.len()
        + chat_registry
            .keys()
            .filter(|name| !sessions.contains_key(*name))
            .count()
}

/// Load every `ModelInfo` tracked by the manager into an initialised
/// ONNX `Session`, keyed by model name.
///
/// Models that fail to read, parse, or initialise are logged and
/// skipped; the runner can still start with the remaining sessions.
fn load_sessions(
    manager: &model_manager::ModelManager,
    #[cfg(feature = "cuda")] cuda_runtime: &Option<
        std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>,
    >,
) -> BTreeMap<String, Session> {
    let mut sessions = BTreeMap::new();
    for info in manager.list_models() {
        if !info.loaded {
            continue;
        }

        match info.kind {
            model_manager::ModelKind::Onnx => {
                if let Some(sess) = load_onnx_session(
                    info,
                    #[cfg(feature = "cuda")]
                    cuda_runtime,
                ) {
                    info.record_outcome(Ok(()));
                    sessions.insert(info.name.clone(), sess);
                }
            }
            model_manager::ModelKind::Safetensors => {
                // Safetensors sessions REQUIRE a live CudaRuntime. If
                // the container was built without `cuda` or failed to
                // init, we fail fast on this model but keep loading
                // the rest (§11.5).
                #[cfg(all(feature = "cuda", feature = "safetensors"))]
                {
                    if let Some(rt) = cuda_runtime.as_ref() {
                        match Session::from_safetensors(
                            std::path::Path::new(&info.file_path),
                            rt.clone(),
                        ) {
                            Ok(sess) => {
                                println!(
                                    "  Session ready: {} [GPU/safetensors] ({})",
                                    info.name,
                                    info.verification()
                                );
                                info.record_outcome(Ok(()));
                                sessions.insert(info.name.clone(), sess);
                            }
                            Err(e) => {
                                eprintln!(
                                    "  load_sessions: failed safetensors load for '{}': {}",
                                    info.name, e
                                );
                            }
                        }
                    } else {
                        eprintln!(
                            "  load_sessions: model '{}' is safetensors but no \
                             CudaRuntime is available — skipping (requires \
                             SMALLAIOS_GPU_BACKEND=cuda and a working GPU).",
                            info.name
                        );
                    }
                }
                #[cfg(not(all(feature = "cuda", feature = "safetensors")))]
                {
                    // No tensor-level session without CUDA. With the
                    // `safetensors` feature the chat registry loads the
                    // directory on the CPU instead (`load_chat_registry`).
                    eprintln!(
                        "  load_sessions: model '{}' is safetensors: no \
                         /v1/inference session without the `cuda,safetensors` \
                         features; chat endpoints use the CPU decoder when \
                         built with `safetensors`.",
                        info.name
                    );
                }
            }
        }
    }
    sessions
}

/// The model memory budget, from the value of `SMALLAIOS_MAX_MODEL_MB`
/// (megabytes). Unset, empty or `0` keeps the default: 80% of available
/// memory. A value that is not a number is reported and ignored.
fn memory_budget_from_env(value: Option<&str>) -> smallaios_container::config::MemoryBudget {
    let budget = smallaios_container::config::MemoryBudget::default();
    match value.map(str::trim) {
        None | Some("") => budget,
        Some(text) => match text.parse::<u64>() {
            Ok(mb) => budget.with_max_model_mb(mb),
            Err(_) => {
                eprintln!(
                    "WARNING: ignoring SMALLAIOS_MAX_MODEL_MB='{}': not a number of megabytes",
                    text
                );
                budget
            }
        },
    }
}

/// The start-up line describing the model memory budget, given
/// `available_ram` bytes of memory (`0` when unknown).
///
/// Decided from the inputs, not from the size of the resulting limit:
/// a very large explicit limit is still a limit, and is shown as one.
fn memory_budget_summary(
    budget: &smallaios_container::config::MemoryBudget,
    available_ram: u64,
) -> String {
    if available_ram == 0 {
        if budget.max_model_bytes == 0 {
            return "Model memory budget: none (available memory unknown)".to_string();
        }
        return format!(
            "Model memory budget: {} MiB (available memory unknown)",
            budget.model_budget(available_ram) >> 20
        );
    }
    format!(
        "Model memory budget: {} MiB ({} MiB available)",
        budget.model_budget(available_ram) >> 20,
        available_ram >> 20
    )
}

/// Build the chat registry: every loaded session that also has a
/// `tokenizer.json` (see [`chat_api::load_text_side`] for where it is
/// looked up). Models without one stay tensor-only; text-side files
/// that fail to parse are logged and the model is skipped.
fn load_chat_registry(
    manager: &model_manager::ModelManager,
    sessions: &Arc<BTreeMap<String, Session>>,
) -> chat_api::ChatRegistry {
    let mut registry = chat_api::ChatRegistry::new();
    for info in manager.list_models() {
        if !sessions.contains_key(&info.name) {
            // No tensor-level session. A safetensors directory can
            // still serve chat through the CPU decoder.
            if info.kind == model_manager::ModelKind::Safetensors {
                load_cpu_chat_model(info, &mut registry);
            }
            continue;
        }
        match chat_api::load_text_side(std::path::Path::new(&info.file_path), &info.name, None) {
            Ok(Some((tokenizer, template))) => {
                println!(
                    "  Chat ready: {} [{:?} template, {} tokens] ({})",
                    info.name,
                    template.kind,
                    tokenizer.vocab_size(),
                    info.verification()
                );
                let mut backend = chat_api::OnnxChatBackend::new(Arc::clone(sessions), &info.name);
                // Without a limit an over-long prompt fails inside the
                // model instead of being refused as a client error.
                match chat_api::load_context_length(
                    std::path::Path::new(&info.file_path),
                    &info.name,
                ) {
                    Ok(Some(max_context)) => {
                        println!("    context window: {} tokens", max_context);
                        backend = backend.with_max_context(max_context);
                    }
                    Ok(None) => println!(
                        "    context window: unknown (no config.json naming one); \
                         prompts are not length-checked"
                    ),
                    Err(e) => {
                        eprintln!("  load_chat_registry: skipping '{}': {}", info.name, e);
                        continue;
                    }
                }
                registry.insert(
                    info.name.clone(),
                    chat_api::ChatModel::new(tokenizer, template, Box::new(backend)),
                );
            }
            Ok(None) => {}
            Err(e) => eprintln!("  load_chat_registry: skipping '{}': {}", info.name, e),
        }
    }
    registry
}

/// Load a safetensors directory on the CPU and register it for chat.
/// A directory that cannot be loaded is logged and skipped.
fn load_cpu_chat_model(info: &model_manager::ModelInfo, registry: &mut chat_api::ChatRegistry) {
    #[cfg(feature = "safetensors")]
    match chat_api::load_cpu_chat_model(std::path::Path::new(&info.file_path), &info.name) {
        Ok(model) => {
            println!(
                "  Chat ready: {} [CPU/safetensors, {:?} template, {} tokens] ({})",
                info.name,
                model.template.kind,
                model.tokenizer.vocab_size(),
                info.verification()
            );
            info.record_outcome(Ok(()));
            registry.insert(info.name.clone(), model);
        }
        Err(reason) => {
            eprintln!(
                "  load_chat_registry: skipping safetensors model '{}': {}",
                info.name, reason
            );
            info.record_outcome(Err(reason.to_string()));
        }
    }
    #[cfg(not(feature = "safetensors"))]
    {
        let _ = registry;
        eprintln!(
            "  load_chat_registry: model '{}' is safetensors but this container \
             build lacks the `safetensors` feature — skipping.",
            info.name
        );
        info.record_outcome(Err("this build cannot load safetensors models".into()));
    }
}

/// Load a single ONNX session from a `ModelInfo` of kind `Onnx`.
fn load_onnx_session(
    info: &model_manager::ModelInfo,
    #[cfg(feature = "cuda")] cuda_runtime: &Option<
        std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>,
    >,
) -> Option<Session> {
    let bytes = match std::fs::read(&info.file_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("  load_sessions: failed to read {}: {}", info.file_path, e);
            info.record_outcome(Err(format!("failed to read the file: {e}")));
            return None;
        }
    };
    let model = match session::load_model(&bytes) {
        Ok(loaded) => {
            info.record_verification(loaded.verification);
            loaded.model
        }
        Err(e) => {
            eprintln!("  load_sessions: failed to load {}: {}", info.name, e);
            if model_verify::has_signature_trailer(&bytes) {
                info.record_verification(ModelVerifyResult::Uncheckable);
            }
            info.record_outcome(Err(e.to_string()));
            return None;
        }
    };
    // SessionConfig::default() is SingleStream, which always validates.
    let mut s =
        Session::new(SessionConfig::default()).expect("SessionConfig::default() is always valid");
    #[cfg(feature = "cuda")]
    {
        s.cuda_runtime = cuda_runtime.clone();
    }
    match s.initialize(&model) {
        Ok(()) => {
            #[cfg(feature = "cuda")]
            let gpu_tag = if cuda_runtime.is_some() { " [GPU]" } else { "" };
            #[cfg(not(feature = "cuda"))]
            let gpu_tag = "";
            println!(
                "  Session ready: {}{} ({})",
                info.name,
                gpu_tag,
                info.verification()
            );
            Some(s)
        }
        Err(e) => {
            eprintln!("  load_sessions: failed to initialize {}: {}", info.name, e);
            info.record_outcome(Err(e.to_string()));
            None
        }
    }
}

/// Build a [`DataflowRunner`] populated with sessions from the manager.
///
/// Returns `None` if no sessions could be loaded — callers use this as
/// a signal to skip spawning the runner thread entirely.
fn build_runner(manager: &model_manager::ModelManager) -> Option<DataflowRunner> {
    let sessions = load_sessions(
        manager,
        #[cfg(feature = "cuda")]
        &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
    );
    if sessions.is_empty() {
        eprintln!("  no models loaded — runner will not start");
        return None;
    }
    let mut runner = DataflowRunner::new(DataflowRunnerConfig::default());
    for (name, sess) in sessions {
        runner.register_session(name, sess);
    }
    Some(runner)
}

/// Spawn a background thread that owns a Zenoh-backed
/// [`DataflowRunner`]. The runner currently runs in-process only: the
/// external Zenoh wire protocol wire-up is deferred to a follow-up
/// change. Until then the thread simply holds onto the runner and
/// polls the shutdown flag, proving that the container can bring the
/// runner up alongside the HTTP server without crashing.
fn start_zenoh_dataflow_runner(
    manager: Arc<model_manager::ModelManager>,
    shutdown: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let runner = build_runner(&manager)?;
    let models = runner.model_names();
    println!(
        "  Zenoh runner ready: {} model(s) registered: {:?}",
        models.len(),
        models
    );
    Some(std::thread::spawn(move || {
        // The runner is held by this thread for its lifetime. External
        // pub/sub wiring (Zenoh TCP transport) is a follow-up change;
        // here we just keep the sessions resident until shutdown fires.
        let _runner = runner;
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("  Zenoh runner thread exiting");
    }))
}

/// Spawn a background thread for the DDS backend. For the initial
/// wire-up the DDS path mirrors the Zenoh path — both sit on the same
/// in-process runner. The real DDS RTPS wire protocol is a follow-up
/// change and, once it lands, this function will bridge it via
/// `bus::dds::DdsZenohAdapter`.
fn start_dds_dataflow_runner(
    manager: Arc<model_manager::ModelManager>,
    shutdown: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let runner = build_runner(&manager)?;
    let models = runner.model_names();
    println!(
        "  DDS runner ready: {} model(s) registered: {:?}",
        models.len(),
        models
    );
    println!("  NOTE: DDS RTPS wire protocol is not active; runs in-process");
    Some(std::thread::spawn(move || {
        let _runner = runner;
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("  DDS runner thread exiting");
    }))
}

/// Log a warning when a non-loopback CAN device spec falls back to the
/// in-process mock controller. Loopback is silent because it is the
/// only spec that maps cleanly to the mock today.
fn warn_unwired_can_device(device: &CanDeviceSpec) {
    match device {
        CanDeviceSpec::Loopback => {}
        CanDeviceSpec::Mcp2515(path) => {
            eprintln!(
                "  WARNING: MCP2515 driver ({}) not wired; using in-process mock",
                path
            );
        }
        CanDeviceSpec::AxiCan(addr) => {
            eprintln!(
                "  WARNING: AXI CAN driver (0x{:x}) not wired; using in-process mock",
                addr
            );
        }
    }
}

/// Construct and initialise a [`MockCanController`] in loopback mode.
/// Returns `None` and logs the error if init or set_mode fails.
fn init_mock_can_controller() -> Option<MockCanController> {
    let mut controller = MockCanController::new();
    if let Err(e) = controller.init() {
        eprintln!("  CAN controller init failed: {:?}", e);
        return None;
    }
    if let Err(e) = controller.set_mode(CanMode::Loopback) {
        eprintln!("  CAN controller set_mode failed: {:?}", e);
        return None;
    }
    Some(controller)
}

/// Run inference on a single decoded CAN topic+payload and transmit
/// any resulting frames back through the controller.
fn handle_can_inference(
    runner: &DataflowRunner,
    adapter: &mut CanInferenceAdapter,
    controller: &mut MockCanController,
    topic: &str,
    payload: &[u8],
) {
    let Ok(output_bytes) = runner.process_message(topic, payload) else {
        return;
    };
    let output_topic = runner.output_topic(topic);
    for frame in adapter.on_inference_output(&output_topic, &output_bytes) {
        let _ = controller.transmit(&frame);
    }
}

/// Outcome of a single controller receive: continue draining, stop
/// draining, or terminate the runner loop entirely.
enum CanReceiveOutcome {
    Continue,
    StopDrain,
}

/// Process a single frame from the controller, dispatching to the
/// inference path when the adapter accepts it. Returns whether the
/// drain loop should continue.
fn process_can_receive(
    runner: &DataflowRunner,
    adapter: &mut CanInferenceAdapter,
    controller: &mut MockCanController,
    timestamp_us: &mut u64,
) -> CanReceiveOutcome {
    match controller.receive() {
        Ok(Some(frame)) => {
            if let Some((topic, payload)) = adapter.process_frame(&frame, *timestamp_us) {
                handle_can_inference(runner, adapter, controller, &topic, &payload);
            }
            *timestamp_us = timestamp_us.wrapping_add(100);
            CanReceiveOutcome::Continue
        }
        Ok(None) => CanReceiveOutcome::StopDrain,
        Err(e) => {
            eprintln!("  CAN receive error: {:?}", e);
            CanReceiveOutcome::StopDrain
        }
    }
}

/// Spawn a background thread for the CAN backend. Uses a
/// [`MockCanController`] for loopback; for MCP2515 and AXI specs we
/// also fall back to the mock for now, logging a clear warning. Real
/// hardware bring-up is a separate change (see
/// `can-inference-bridge-v1` deferred tasks).
fn start_can_dataflow_runner(
    manager: Arc<model_manager::ModelManager>,
    shutdown: Arc<AtomicBool>,
    device: CanDeviceSpec,
) -> Option<JoinHandle<()>> {
    let runner = build_runner(&manager)?;
    let models = runner.model_names();
    println!(
        "  CAN runner ready: {} model(s) registered: {:?}",
        models.len(),
        models
    );

    // Always use MockCanController until real drivers are wired in.
    warn_unwired_can_device(&device);

    let mut controller = init_mock_can_controller()?;

    // Hard-coded empty routing table — real routing-file loading is a
    // follow-up (see task group 4.2 notes; `can_routing_warning` says so
    // in the log). With no routes, incoming
    // frames are counted under `unrouted_frames_total` and no batches
    // are ever flushed, which is fine for the initial wire-up: the
    // goal is to prove the thread starts cleanly and observes shutdown.
    let mut adapter = CanInferenceAdapter::new(AdapterConfig::default());

    Some(std::thread::spawn(move || {
        let mut timestamp_us: u64 = 0;
        while !shutdown.load(Ordering::Relaxed) {
            // Drain anything the controller has for us.
            while let CanReceiveOutcome::Continue =
                process_can_receive(&runner, &mut adapter, &mut controller, &mut timestamp_us)
            {
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        println!("  CAN runner thread exiting");
    }))
}

/// Start the pub/sub dataflow runner(s) for the configured bus
/// backend. Returns the set of thread handles the caller must join
/// before exiting.
///
/// Recognised values for `SMALLAIOS_BUS_BACKEND`:
/// - `none`  — HTTP only (default)
/// - `zenoh` — Zenoh-style pub/sub runner
/// - `dds`   — DDS runner (mirrors zenoh in-process for now)
/// - `can`   — CAN dataflow bridge on top of a [`MockCanController`]
fn enable_dataflow_runner(
    bus_backend: &str,
    manager: Arc<model_manager::ModelManager>,
    shutdown: Arc<AtomicBool>,
) -> Vec<JoinHandle<()>> {
    let mut handles = Vec::new();
    match bus_backend {
        "none" => {}
        "zenoh" => {
            println!("Bus: starting Zenoh dataflow runner");
            println!("  Topics: smallaios/inference/<model>/{{input,output,error}}");
            if let Some(h) = start_zenoh_dataflow_runner(manager, shutdown) {
                handles.push(h);
            }
        }
        "dds" => {
            println!("Bus: starting DDS dataflow runner");
            println!(
                "  Topics: bridged via bus::dds::DdsZenohAdapter → smallaios/inference/<model>/..."
            );
            if let Some(h) = start_dds_dataflow_runner(manager, shutdown) {
                handles.push(h);
            }
        }
        "can" => {
            let device =
                std::env::var("SMALLAIOS_CAN_DEVICE").unwrap_or_else(|_| String::from("loopback"));
            let routing = std::env::var("SMALLAIOS_CAN_ROUTING").unwrap_or_default();
            println!("Bus: starting CAN dataflow runner: device={}", device);
            eprintln!("  {}", can_routing_warning(&routing));
            match parse_can_device(&device) {
                Ok(spec) => {
                    println!("  CAN device parsed: {:?}", spec);
                    if let Some(h) = start_can_dataflow_runner(manager, shutdown, spec) {
                        handles.push(h);
                    }
                }
                Err(e) => {
                    eprintln!("ERROR: invalid SMALLAIOS_CAN_DEVICE: {}", e);
                }
            }
        }
        other => {
            eprintln!(
                "WARNING: unknown SMALLAIOS_BUS_BACKEND='{}', falling back to HTTP-only",
                other
            );
        }
    }
    handles
}

/// Register a signal handler that sets the shutdown flag on SIGTERM / SIGINT.
///
/// Uses raw `libc::signal` on Unix to avoid pulling in external crates.
/// On non-Unix platforms this is a no-op (the main loop can still be stopped
/// by other means).
fn setup_signal_handler(shutdown: Arc<AtomicBool>) {
    #[cfg(unix)]
    {
        // Store the Arc in a global so the C-style handler can reach it.
        // SAFETY: we only write once before any signal can fire, and reads
        // inside the handler use Relaxed ordering on the AtomicBool.
        use std::sync::OnceLock;
        static SHUTDOWN_FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
        SHUTDOWN_FLAG.get_or_init(|| shutdown);

        extern "C" fn handler(_sig: libc::c_int) {
            if let Some(flag) = SHUTDOWN_FLAG.get() {
                flag.store(true, Ordering::Relaxed);
            }
        }

        unsafe {
            libc::signal(libc::SIGTERM, handler as *const () as libc::sighandler_t);
            libc::signal(libc::SIGINT, handler as *const () as libc::sighandler_t);
        }
    }

    #[cfg(not(unix))]
    {
        let _ = shutdown; // suppress unused-variable warning
    }
}

/// What the log says about CAN routing. The routing table is always
/// empty today (see [`start_can_dataflow_runner`]), so the path in
/// `SMALLAIOS_CAN_ROUTING` must not look as if it were in use.
fn can_routing_warning(routing: &str) -> String {
    if routing.is_empty() {
        String::from("WARNING: no routing table, no CAN message reaches a model")
    } else {
        format!(
            "WARNING: SMALLAIOS_CAN_ROUTING={routing}: routing file is not read yet, \
             no CAN message reaches a model"
        )
    }
}

/// Parsed form of `SMALLAIOS_CAN_DEVICE`.
#[derive(Debug, PartialEq, Eq)]
enum CanDeviceSpec {
    /// In-process loopback for testing / CI.
    Loopback,
    /// MCP2515 SPI controller; inner is the SPI device path.
    Mcp2515(String),
    /// Xilinx AXI CAN IP; inner is the MMIO base address.
    AxiCan(u64),
}

/// Parse `SMALLAIOS_CAN_DEVICE` into a [`CanDeviceSpec`].
///
/// Accepted forms:
/// - `loopback`
/// - `mcp2515:<spi-path>`  e.g. `mcp2515:/dev/spidev0.0`
/// - `axi:<hex-addr>`      e.g. `axi:0x40000000`
fn parse_can_device(spec: &str) -> Result<CanDeviceSpec, String> {
    if spec == "loopback" {
        return Ok(CanDeviceSpec::Loopback);
    }
    if let Some(path) = spec.strip_prefix("mcp2515:") {
        if path.is_empty() {
            return Err("mcp2515: requires an SPI device path".to_string());
        }
        return Ok(CanDeviceSpec::Mcp2515(path.to_string()));
    }
    if let Some(addr) = spec.strip_prefix("axi:") {
        let addr_clean = addr.trim_start_matches("0x").trim_start_matches("0X");
        let parsed = u64::from_str_radix(addr_clean, 16)
            .map_err(|e| format!("invalid hex address '{}': {}", addr, e))?;
        return Ok(CanDeviceSpec::AxiCan(parsed));
    }
    Err(format!("unknown device spec: '{}'", spec))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Instant;
    use tempfile::TempDir;

    /// Minimal valid ONNX Relu model — copied from
    /// `onnx-rt/tests/test_real_model.rs`. Parses cleanly and
    /// initialises a `Session` without hitting real hardware.
    fn minimal_relu_onnx_bytes() -> &'static [u8] {
        &[
            0x08, 0x07, 0x12, 0x0c, 0x62, 0x61, 0x63, 0x6b, 0x65, 0x6e, 0x64, 0x2d, 0x74, 0x65,
            0x73, 0x74, 0x3a, 0x4b, 0x0a, 0x0c, 0x0a, 0x01, 0x78, 0x12, 0x01, 0x79, 0x22, 0x04,
            0x52, 0x65, 0x6c, 0x75, 0x12, 0x09, 0x74, 0x65, 0x73, 0x74, 0x5f, 0x72, 0x65, 0x6c,
            0x75, 0x5a, 0x17, 0x0a, 0x01, 0x78, 0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12, 0x0c,
            0x0a, 0x02, 0x08, 0x03, 0x0a, 0x02, 0x08, 0x04, 0x0a, 0x02, 0x08, 0x05, 0x62, 0x17,
            0x0a, 0x01, 0x79, 0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12, 0x0c, 0x0a, 0x02, 0x08,
            0x03, 0x0a, 0x02, 0x08, 0x04, 0x0a, 0x02, 0x08, 0x05, 0x42, 0x04, 0x0a, 0x00, 0x10,
            0x09,
        ]
    }

    /// Helper: build a `ModelManager` rooted at a fresh temp directory
    /// containing a single `relu.onnx` file with a parseable ONNX
    /// Relu model. Returns the manager along with the `TempDir` guard
    /// the caller must keep alive for the duration of the test.
    fn make_temp_model_manager() -> (model_manager::ModelManager, TempDir) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let path = dir.path().join("relu.onnx");
        let mut f = std::fs::File::create(&path).expect("create .onnx");
        f.write_all(minimal_relu_onnx_bytes()).expect("write bytes");
        drop(f);
        let mut mgr = model_manager::ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1, "relu model should load");
        (mgr, dir)
    }

    /// Join a runner thread, failing the test if it doesn't exit
    /// within the given wall-clock budget. The runner loops at 5ms /
    /// 50ms sleep intervals so 2s is plenty.
    fn join_with_timeout(handle: JoinHandle<()>, budget: Duration) {
        let start = Instant::now();
        // Poll `is_finished` cheaply so we don't block the test on a
        // misbehaving thread.
        while !handle.is_finished() {
            if start.elapsed() > budget {
                panic!("runner thread did not exit within {:?}", budget);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        handle.join().expect("runner thread panicked");
    }

    #[test]
    fn load_sessions_empty_manager_returns_empty_map() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = model_manager::ModelManager::new(dir.path().to_str().unwrap());
        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        assert!(sessions.is_empty());
    }

    #[test]
    fn load_sessions_nonexistent_dir_returns_empty_map() {
        // `ModelManager::new` does not touch the filesystem, and with
        // no `load_directory` call `list_models` is empty, so
        // `load_sessions` should return empty without panicking even
        // if the path doesn't exist.
        let mgr = model_manager::ModelManager::new("/nonexistent/smallaios/path/xyz");
        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        assert!(sessions.is_empty());
    }

    #[test]
    fn load_sessions_with_real_relu_bytes_populates_map() {
        let (mgr, _guard) = make_temp_model_manager();
        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        assert_eq!(sessions.len(), 1, "expected exactly one loaded session");
        assert!(
            sessions.contains_key("relu"),
            "session map should contain 'relu'"
        );
    }

    #[test]
    fn load_sessions_refuses_a_signature_nobody_can_check() {
        let (_, dir) = make_temp_model_manager();
        let mut signed = minimal_relu_onnx_bytes().to_vec();
        signed.extend_from_slice(b"SAIOSMDL");
        std::fs::write(dir.path().join("signed.onnx"), &signed).unwrap();
        let mut mgr = model_manager::ModelManager::new(dir.path().to_str().unwrap());
        mgr.load_directory();

        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        assert_eq!(sessions.keys().collect::<Vec<_>>(), ["relu"]);
        for name in ["relu", "signed"] {
            let info = mgr.get_model(name).unwrap();
            assert!(!info.verification().is_verified());
            assert_eq!(info.outcome().is_ok(), name == "relu");
        }
    }

    #[test]
    fn a_directory_with_only_a_signed_model_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        let mut signed = minimal_relu_onnx_bytes().to_vec();
        signed.extend_from_slice(b"SAIOSMDL");
        std::fs::write(dir.path().join("signed.onnx"), &signed).unwrap();
        let mut mgr = model_manager::ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);
        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        load_chat_registry(&mgr, &Arc::new(sessions));

        assert_eq!(handlers::handle_ready(&mgr).status, 503);
        let listed = handlers::handle_list_models(&mgr).body;
        let listed = json::JsonValue::parse(std::str::from_utf8(&listed).unwrap()).unwrap();
        let model = &listed.as_array().unwrap()[0];
        assert_eq!(model.get("loaded").unwrap().as_bool(), Some(false));
        assert_eq!(model.get("verified").unwrap().as_bool(), Some(false));
        for field in ["error", "verification"] {
            let text = model.get(field).unwrap().as_str().unwrap();
            assert!(text.contains("signature"), "{field}: {text}");
        }
    }

    /// §11 integration: when the model_dir contains a safetensors
    /// directory but the container was built without the `cuda`
    /// feature (or CUDA init failed), that model must be skipped with
    /// a clear log line. Other models in the same directory should
    /// still load. Runs under default and `safetensors` features.
    #[test]
    fn load_sessions_skips_safetensors_without_cuda() {
        let root = tempfile::tempdir().expect("tempdir");

        // ONNX file that should load.
        std::fs::write(root.path().join("relu.onnx"), minimal_relu_onnx_bytes())
            .expect("write relu");

        // Safetensors directory that should be detected but skipped
        // because the test binary (even with `safetensors`) either
        // lacks `cuda` or has no GPU.
        let st = root.path().join("gemma-fake");
        std::fs::create_dir_all(&st).expect("mkdir");
        std::fs::write(st.join("config.json"), b"{}").expect("config");
        std::fs::write(st.join("model.safetensors"), b"hello").expect("weights");

        let mut mgr = model_manager::ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 2, "both models should be discovered");

        let sessions = load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        );
        // Only the ONNX session loads; the safetensors one is skipped
        // (no CUDA runtime or no `cuda,safetensors` feature combo).
        assert!(
            sessions.contains_key("relu"),
            "relu ONNX session should load"
        );
        assert!(
            !sessions.contains_key("gemma-fake"),
            "safetensors model must be skipped without a CudaRuntime"
        );
    }

    /// A Granite safetensors directory gets no tensor-level session
    /// without CUDA, but with the `safetensors` feature it is loaded on
    #[test]
    fn memory_budget_env_values() {
        use smallaios_container::config::MemoryBudget;
        assert_eq!(memory_budget_from_env(None), MemoryBudget::default());
        assert_eq!(memory_budget_from_env(Some("")), MemoryBudget::default());
        assert_eq!(memory_budget_from_env(Some("0")), MemoryBudget::default());
        assert_eq!(
            memory_budget_from_env(Some("lots")),
            MemoryBudget::default()
        );
        assert_eq!(
            memory_budget_from_env(Some(" 4096 ")).max_model_bytes as u64,
            4 << 30
        );
    }

    #[test]
    fn memory_budget_summary_names_the_real_cause() {
        use smallaios_container::config::MemoryBudget;
        const GIB: u64 = 1 << 30;
        let default = MemoryBudget::default();
        assert_eq!(
            memory_budget_summary(&default, 10 * GIB),
            "Model memory budget: 8192 MiB (10240 MiB available)"
        );
        assert_eq!(
            memory_budget_summary(&default, 0),
            "Model memory budget: none (available memory unknown)"
        );
        // An explicit limit is reported whether or not memory is known.
        assert_eq!(
            memory_budget_summary(&default.with_max_model_mb(64), 0),
            "Model memory budget: 64 MiB (available memory unknown)"
        );
        // A limit so large that it saturates is not "memory unknown".
        let saturated = memory_budget_from_env(Some("17592186044416"));
        let line = memory_budget_summary(&saturated, 16 * GIB);
        assert!(!line.contains("unknown"), "{}", line);
        assert!(line.contains("(16384 MiB available)"), "{}", line);
    }

    /// the CPU and registered for chat. A directory that cannot be
    /// loaded is skipped, and the other models still load.
    #[test]
    fn safetensors_directories_serve_chat_on_cpu() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(root.path().join("relu.onnx"), minimal_relu_onnx_bytes())
            .expect("write relu");

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../onnx-rt/tests/fixtures/starry-night");
        let granite = root.path().join("starry-night");
        std::fs::create_dir_all(&granite).expect("mkdir");
        for file in ["config.json", "model.safetensors", "tokenizer.json"] {
            std::fs::copy(fixture.join(file), granite.join(file)).expect("copy fixture");
        }

        let broken = root.path().join("gemma-fake");
        std::fs::create_dir_all(&broken).expect("mkdir");
        std::fs::write(broken.join("config.json"), b"{}").expect("config");
        std::fs::write(broken.join("model.safetensors"), b"hello").expect("weights");

        let mut mgr = model_manager::ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 3, "all three models are discovered");

        let sessions = Arc::new(load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        ));
        assert_eq!(sessions.keys().collect::<Vec<_>>(), ["relu"]);

        let registry = Arc::new(load_chat_registry(&mgr, &sessions));
        // relu has no tokenizer and gemma-fake cannot be loaded.
        assert!(!registry.contains_key("relu"));
        assert!(!registry.contains_key("gemma-fake"));

        // The unsigned directory loads, and nothing is listed as verified.
        let listing = handlers::handle_list_models(&mgr);
        let listing = String::from_utf8(listing.body).unwrap();
        assert_eq!(listing.matches(r#""verified":false"#).count(), 3);
        assert_eq!(
            listing.matches(r#""verification":"not verified: "#).count(),
            3
        );
        #[cfg(feature = "safetensors")]
        {
            assert_eq!(registry.keys().collect::<Vec<_>>(), ["starry-night"]);
            let req = server::HttpRequest {
                method: "POST".into(),
                path: "/v1/chat/completions".into(),
                headers: vec![],
                body: br#"{"model":"starry-night","temperature":0,"max_tokens":8,
                    "messages":[{"role":"system","content":"be brief."},
                                {"role":"user","content":"hi there"}]}"#
                    .to_vec(),
            };
            let resp = handlers::handle_chat_completions(&req, &registry);
            assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
            let body = json::JsonValue::parse(core::str::from_utf8(&resp.body).unwrap()).unwrap();
            let reference = json::JsonValue::parse(
                &std::fs::read_to_string(fixture.join("reference.json")).unwrap(),
            )
            .unwrap();
            let choice = &body.get("choices").unwrap().as_array().unwrap()[0];
            assert_eq!(
                choice
                    .get("message")
                    .unwrap()
                    .get("content")
                    .unwrap()
                    .as_str(),
                reference
                    .get("chat")
                    .unwrap()
                    .get("generated_text")
                    .unwrap()
                    .as_str()
            );
            assert_eq!(
                choice.get("finish_reason").unwrap().as_str(),
                Some("length")
            );
        }
        #[cfg(not(feature = "safetensors"))]
        assert!(registry.is_empty());
    }

    /// An ONNX chat model takes its context window from `config.json`,
    /// so an over-long prompt is a client error and never reaches the
    /// model.
    #[test]
    fn onnx_chat_models_take_their_context_window_from_config() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(root.path().join("relu.onnx"), minimal_relu_onnx_bytes())
            .expect("write relu");
        std::fs::write(
            root.path().join("relu.tokenizer.json"),
            chat_api::test_support::TOKENIZER_JSON,
        )
        .expect("tokenizer");
        std::fs::write(root.path().join("relu.config.json"), r#"{"n_positions":2}"#)
            .expect("config");

        let mut mgr = model_manager::ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);
        let sessions = Arc::new(load_sessions(
            &mgr,
            #[cfg(feature = "cuda")]
            &None::<std::sync::Arc<smallaios_onnx_rt::cuda::CudaRuntime>>,
        ));
        let registry = Arc::new(load_chat_registry(&mgr, &sessions));
        assert!(registry.contains_key("relu"));

        let req = server::HttpRequest {
            method: "POST".into(),
            path: "/v1/chat/completions".into(),
            headers: vec![],
            body: br#"{"model":"relu","messages":[{"role":"user","content":"abcd"}]}"#.to_vec(),
        };
        let resp = handlers::handle_chat_completions(&req, &registry);
        let body = String::from_utf8_lossy(&resp.body).into_owned();
        assert_eq!(resp.status, 400, "{}", body);
        assert!(body.contains("context window"), "{}", body);

        // A config that names a nonsensical limit keeps the model out
        // of the chat registry rather than serving it unchecked.
        std::fs::write(root.path().join("relu.config.json"), r#"{"n_positions":0}"#)
            .expect("config");
        assert!(load_chat_registry(&mgr, &sessions).is_empty());
    }

    #[test]
    fn build_runner_with_no_models_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = model_manager::ModelManager::new(dir.path().to_str().unwrap());
        assert!(build_runner(&mgr).is_none());
    }

    #[test]
    fn build_runner_with_registered_session_returns_some() {
        let (mgr, _guard) = make_temp_model_manager();
        let runner = build_runner(&mgr).expect("runner should be built");
        let names = runner.model_names();
        assert_eq!(names.len(), 1);
        assert!(names.iter().any(|n| n == "relu"));
    }

    #[test]
    fn start_zenoh_dataflow_runner_shuts_down_cleanly() {
        let (mgr, _guard) = make_temp_model_manager();
        let shutdown = Arc::new(AtomicBool::new(true));
        let handle = start_zenoh_dataflow_runner(Arc::new(mgr), Arc::clone(&shutdown))
            .expect("runner should spawn");
        join_with_timeout(handle, Duration::from_secs(2));
    }

    #[test]
    fn start_zenoh_dataflow_runner_without_models_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        assert!(start_zenoh_dataflow_runner(mgr, shutdown).is_none());
    }

    #[test]
    fn start_dds_dataflow_runner_shuts_down_cleanly() {
        let (mgr, _guard) = make_temp_model_manager();
        let shutdown = Arc::new(AtomicBool::new(true));
        let handle = start_dds_dataflow_runner(Arc::new(mgr), Arc::clone(&shutdown))
            .expect("runner should spawn");
        join_with_timeout(handle, Duration::from_secs(2));
    }

    #[test]
    fn start_dds_dataflow_runner_without_models_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        assert!(start_dds_dataflow_runner(mgr, shutdown).is_none());
    }

    #[test]
    fn start_can_dataflow_runner_loopback_shuts_down_cleanly() {
        let (mgr, _guard) = make_temp_model_manager();
        let shutdown = Arc::new(AtomicBool::new(true));
        let handle = start_can_dataflow_runner(
            Arc::new(mgr),
            Arc::clone(&shutdown),
            CanDeviceSpec::Loopback,
        )
        .expect("CAN runner should spawn");
        join_with_timeout(handle, Duration::from_secs(2));
    }

    #[test]
    fn start_can_dataflow_runner_mcp2515_falls_back_to_mock() {
        // MCP2515 driver is not wired yet; the runner should still
        // spawn (using the in-process mock) and exit on shutdown.
        let (mgr, _guard) = make_temp_model_manager();
        let shutdown = Arc::new(AtomicBool::new(true));
        let handle = start_can_dataflow_runner(
            Arc::new(mgr),
            Arc::clone(&shutdown),
            CanDeviceSpec::Mcp2515("/dev/spidev0.0".into()),
        )
        .expect("CAN runner should spawn for mcp2515 stub");
        join_with_timeout(handle, Duration::from_secs(2));
    }

    #[test]
    fn start_can_dataflow_runner_axi_falls_back_to_mock() {
        let (mgr, _guard) = make_temp_model_manager();
        let shutdown = Arc::new(AtomicBool::new(true));
        let handle = start_can_dataflow_runner(
            Arc::new(mgr),
            Arc::clone(&shutdown),
            CanDeviceSpec::AxiCan(0x4000_0000),
        )
        .expect("CAN runner should spawn for axi stub");
        join_with_timeout(handle, Duration::from_secs(2));
    }

    #[test]
    fn start_can_dataflow_runner_without_models_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        assert!(
            start_can_dataflow_runner(mgr, shutdown, CanDeviceSpec::Loopback).is_none(),
            "no models → no runner"
        );
    }

    #[test]
    fn enable_dataflow_runner_none_returns_empty_vec() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        let handles = enable_dataflow_runner("none", mgr, shutdown);
        assert!(handles.is_empty());
    }

    #[test]
    fn enable_dataflow_runner_unknown_backend_returns_empty_vec() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        let handles = enable_dataflow_runner("quic-over-pigeon", mgr, shutdown);
        assert!(handles.is_empty());
    }

    #[test]
    fn enable_dataflow_runner_zenoh_without_models_returns_empty_vec() {
        // `zenoh` + empty manager → start_zenoh_dataflow_runner returns
        // None → no handles pushed.
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        let handles = enable_dataflow_runner("zenoh", mgr, shutdown);
        assert!(handles.is_empty());
    }

    #[test]
    fn enable_dataflow_runner_dds_without_models_returns_empty_vec() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(model_manager::ModelManager::new(
            dir.path().to_str().unwrap(),
        ));
        let shutdown = Arc::new(AtomicBool::new(true));
        let handles = enable_dataflow_runner("dds", mgr, shutdown);
        assert!(handles.is_empty());
    }

    #[test]
    fn can_routing_warning_names_the_unread_file() {
        assert_eq!(
            can_routing_warning("/etc/smallaios/can-routes.toml"),
            "WARNING: SMALLAIOS_CAN_ROUTING=/etc/smallaios/can-routes.toml: \
             routing file is not read yet, no CAN message reaches a model"
        );
    }

    #[test]
    fn can_routing_warning_without_a_file_says_nothing_is_routed() {
        assert_eq!(
            can_routing_warning(""),
            "WARNING: no routing table, no CAN message reaches a model"
        );
    }

    #[test]
    fn health_answer_is_good_only_for_200_and_healthy() {
        let healthy = "HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"status\":\"healthy\"}";
        assert_eq!(health_answer_is_good(healthy), Ok(()));

        for bad in [
            "",
            "SSH-2.0-other-service\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 20\r\n",
            "HTTP/1.1 503 Service Unavailable\r\n\r\n{\"status\":\"healthy\"}",
            "HTTP/1.1 2000 OK\r\n\r\n{\"status\":\"healthy\"}",
            "SMTP/1.1 200 OK\r\n\r\n{\"status\":\"healthy\"}",
            "HTTP/1.1 200 OK\r\n\r\n{\"status\":\"unhealthy\"}",
            "HTTP/1.1 200 OK\r\n\r\nok",
        ] {
            assert!(health_answer_is_good(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn health_check_refuses_a_port_that_is_no_number() {
        let error = health_check("http").unwrap_err();
        assert!(error.contains("not a port number"), "{error}");
    }

    #[test]
    fn answering_models_counts_each_model_once() {
        let session = || Session::new(SessionConfig::default()).unwrap();
        let none = chat_api::ChatRegistry::new();
        // One chat model, named `tiny`.
        let chat = chat_api::test_support::registry();

        assert_eq!(answering_models(&BTreeMap::new(), &none), 0);
        assert_eq!(answering_models(&BTreeMap::new(), &chat), 1);

        let tensor_only = BTreeMap::from([("tensor-only".to_owned(), session())]);
        assert_eq!(answering_models(&tensor_only, &none), 1);
        assert_eq!(answering_models(&tensor_only, &chat), 2);

        // A model that serves both kinds of endpoint is one model.
        let both = BTreeMap::from([
            ("tensor-only".to_owned(), session()),
            ("tiny".to_owned(), session()),
        ]);
        assert_eq!(answering_models(&both, &chat), 2);
    }

    #[test]
    fn parse_can_device_loopback() {
        assert_eq!(
            parse_can_device("loopback").unwrap(),
            CanDeviceSpec::Loopback
        );
    }

    #[test]
    fn parse_can_device_mcp2515() {
        assert_eq!(
            parse_can_device("mcp2515:/dev/spidev0.0").unwrap(),
            CanDeviceSpec::Mcp2515("/dev/spidev0.0".to_string())
        );
    }

    #[test]
    fn parse_can_device_mcp2515_empty_path_errors() {
        assert!(parse_can_device("mcp2515:").is_err());
    }

    #[test]
    fn parse_can_device_axi_hex() {
        assert_eq!(
            parse_can_device("axi:0x40000000").unwrap(),
            CanDeviceSpec::AxiCan(0x4000_0000)
        );
    }

    #[test]
    fn parse_can_device_axi_bare_hex() {
        assert_eq!(
            parse_can_device("axi:deadbeef").unwrap(),
            CanDeviceSpec::AxiCan(0xdead_beef)
        );
    }

    #[test]
    fn parse_can_device_axi_bad_hex_errors() {
        assert!(parse_can_device("axi:not-hex").is_err());
    }

    #[test]
    fn parse_can_device_invalid_prefix_errors() {
        let err = parse_can_device("usb:/dev/ttyUSB0").unwrap_err();
        assert!(err.contains("unknown device spec"));
    }

    #[test]
    fn parse_can_device_empty_errors() {
        assert!(parse_can_device("").is_err());
    }
}
