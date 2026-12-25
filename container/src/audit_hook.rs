// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Service audit hooks for the HTTP container (design D26 of
//! `verifiable-audit-log-v1`).
//!
//! `main` and the handlers call the same functions in every build. Without the
//! `audit-export` feature the handle is a zero-sized type with empty methods.
//! With it, the handle is still inert unless export is enabled.

pub(crate) use imp::{note_model, AuditHandle};

/// Why the container stops serving.
#[cfg_attr(not(feature = "audit-export"), allow(dead_code))]
pub(crate) enum StopReason {
    Signal,
    /// HTTP never bound; carries the negated errno.
    BindFailed(i32),
}

/// Exit before serving: a boot record could not be written (D22, D26).
pub(crate) fn refuse_startup(error: &std::io::Error) -> ! {
    eprintln!("audit-export startup: {error}");
    std::process::exit(1);
}

#[cfg(not(feature = "audit-export"))]
mod imp {
    use super::StopReason;
    use crate::model_manager::ModelInfo;
    use crate::server::HttpServer;
    use std::io;

    #[derive(Clone, Copy)]
    pub(crate) struct AuditHandle;

    impl AuditHandle {
        #[inline(always)]
        pub(crate) fn container_start(&self, _gpu: &str, _bus: &str) -> io::Result<()> {
            Ok(())
        }

        #[inline(always)]
        pub(crate) fn begin_service<'a>(
            &self,
            _http: &mut HttpServer,
            _models: impl Iterator<Item = &'a ModelInfo>,
            _serving: impl Fn(&str) -> bool,
            _port: &str,
        ) -> io::Result<()> {
            Ok(())
        }

        #[inline(always)]
        pub(crate) fn shutdown(&self, _reason: StopReason) {}
    }

    #[inline(always)]
    pub(crate) fn note_model(_name: &str) {}

    #[test]
    fn feature_off_handle_is_zero_sized() {
        assert_eq!(std::mem::size_of::<AuditHandle>(), 0);
    }
}

#[cfg(feature = "audit-export")]
mod imp {
    use super::StopReason;
    use crate::audit_export_runtime::http_audit::HttpAudit;
    use crate::model_manager::ModelInfo;
    use crate::server::{HttpServer, RequestObserver};
    use std::io;
    use std::sync::Arc;
    use std::time::Duration;

    pub(crate) use crate::audit_export_runtime::http_audit::note_model;

    /// `None` when export is disabled: every method then returns at once.
    pub(crate) struct AuditHandle(Option<Arc<HttpAudit>>);

    impl AuditHandle {
        pub(crate) fn new(audit: Option<Arc<HttpAudit>>) -> Self {
            Self(audit)
        }

        /// Call before HTTP binds, and do not bind on error.
        pub(crate) fn container_start(&self, gpu: &str, bus: &str) -> io::Result<()> {
            match &self.0 {
                Some(audit) => audit.container_start(gpu, bus),
                None => Ok(()),
            }
        }

        /// Record the model inventory and readiness, then observe requests.
        /// Call once all routes are registered, and do not serve on error.
        /// `serving` tells whether a discovered model can run inference.
        pub(crate) fn begin_service<'a>(
            &self,
            http: &mut HttpServer,
            models: impl Iterator<Item = &'a ModelInfo>,
            serving: impl Fn(&str) -> bool,
            port: &str,
        ) -> io::Result<()> {
            let Some(audit) = &self.0 else { return Ok(()) };
            let models: Vec<&ModelInfo> = models.collect();
            audit.container_ready(
                models.iter().map(|model| {
                    let code = match model.loaded {
                        true if serving(&model.name) => 0,
                        true => -libc::ENOEXEC,
                        false => -libc::EINVAL,
                    };
                    (model.name.as_str(), code)
                }),
                port.parse().unwrap_or(0),
            )?;
            // Every accepted model, serving or not: the metadata-only handler
            // also answers for models without a session.
            let accepted = models.iter().filter(|model| model.loaded);
            audit.install(http.route_table(), accepted.map(|m| m.name.as_str()));
            http.set_request_observer(Arc::new(Observer(Arc::clone(audit))));
            audit.start_summaries()
        }

        /// Call after the last request, or instead of serving.
        pub(crate) fn shutdown(&self, reason: StopReason) {
            if let Some(audit) = &self.0 {
                match reason {
                    StopReason::Signal => audit.shutdown("signal", 0),
                    StopReason::BindFailed(code) => audit.shutdown("bind_failed", code),
                }
            }
        }
    }

    struct Observer(Arc<HttpAudit>);

    impl RequestObserver for Observer {
        fn begin(&self) {
            self.0.begin();
        }

        fn end(&self, route: Option<usize>, status: u16, completed: bool, elapsed: Duration) {
            self.0.end(route, status, completed, elapsed);
        }
    }
}

#[cfg(all(test, feature = "audit-export"))]
mod tests {
    use super::*;
    use crate::audit_export_runtime::http_audit::tests::provision_unreachable_exporter;
    use crate::audit_export_runtime::{ensure_directory, http_audit_for, start_configured_at};
    use crate::handlers;
    use crate::model_manager::ModelManager;
    use crate::server::HttpServer;
    use smallaios_mgmt::surface_zenoh::json::{self, JsonValue as Json};
    use smallaios_onnx_rt::session::{Session, SessionConfig};
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn models(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Arc<ModelManager>) {
        let dir = tempfile::TempDir::new().unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.path().join(name), bytes).unwrap();
        }
        let mut manager = ModelManager::new(dir.path().to_str().unwrap());
        manager.load_directory();
        (dir, Arc::new(manager))
    }

    fn server(manager: &Arc<ModelManager>) -> (HttpServer, Arc<AtomicBool>, SocketAddr) {
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut http = HttpServer::bind("127.0.0.1:0", Arc::clone(&shutdown)).unwrap();
        let mgr = Arc::clone(manager);
        http.route_fn("POST", "/v1/inference", move |req| {
            handlers::handle_inference(req, &mgr)
        });
        let mgr = Arc::clone(manager);
        http.route_fn("GET", "/v1/models/", move |req| {
            handlers::handle_get_model(req, &mgr)
        });
        http.route("GET", "/healthz", |_req| handlers::handle_health());
        let addr = http.local_addr().unwrap();
        (http, shutdown, addr)
    }

    fn request(addr: SocketAddr, line: &str, body: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(
            stream,
            "{line} HTTP/1.1\r\nAuthorization: Bearer SENTINEL-TOKEN\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn log(data: &Path) -> String {
        std::fs::read_to_string(data.join("audit/log.jsonl")).unwrap()
    }

    /// Service records only; the exporter's own events interleave with them.
    fn service_records(log: &str) -> Vec<BTreeMap<String, Json>> {
        log.lines()
            .filter_map(|line| match json::decode(line.as_bytes()).unwrap() {
                Json::Object(record) => Some(record),
                _ => None,
            })
            .filter(|record| !text(record, "action").contains("audit_export"))
            .collect()
    }

    fn text<'a>(record: &'a BTreeMap<String, Json>, key: &str) -> &'a str {
        record[key].as_str().unwrap()
    }

    fn extra(record: &BTreeMap<String, Json>) -> &BTreeMap<String, Json> {
        match &record["extra"] {
            Json::Object(extra) => extra,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn enabled_service_records_boot_requests_and_stop_without_request_content() {
        let data = tempfile::TempDir::new().unwrap();
        provision_unreachable_exporter(data.path());
        let runtime = start_configured_at(data.path()).unwrap().unwrap();
        let producer = http_audit_for(Some(&runtime)).unwrap().unwrap();
        let audit = AuditHandle::new(Some(Arc::clone(&producer)));
        audit.container_start("cpu", "none").unwrap();
        assert_eq!(service_records(&log(data.path())).len(), 1, "before bind");

        let header = [0x08, 0x07, 0x12, 0x04, b't', b'e', b's', b't'];
        let (_models, manager) = models(&[("known.onnx", &header), ("bad.onnx", b"junk")]);
        let (mut http, shutdown, addr) = server(&manager);
        audit
            .begin_service(&mut http, manager.discovered(), |_| false, "8080")
            .unwrap();
        // Without this thread nothing is summarised until shutdown.
        assert!(producer.is_summarizing());
        let running = std::thread::spawn(move || http.run());

        let prompt = r#"{"model":"known","prompt":"SENTINEL-PROMPT"}"#;
        assert!(request(addr, "POST /v1/inference", prompt).contains("200 OK"));
        let long = format!(r#"{{"model":"SENTINEL{}"}}"#, "x".repeat(300));
        for body in [r#"{"model":"SENTINEL-MODEL"}"#, &long] {
            assert!(request(addr, "POST /v1/inference", body).contains("404"));
        }
        assert!(request(addr, "GET /v1/models/SENTINEL-PATH", "").contains("404"));
        assert!(request(addr, "GET /SENTINEL-UNMATCHED", "").contains("404"));
        assert!(request(addr, "GET /healthz", "").contains("200 OK"));
        shutdown.store(true, Ordering::Relaxed);
        running.join().unwrap();
        audit.shutdown(StopReason::Signal);
        assert!(!producer.is_summarizing());
        drop((producer, audit, runtime));

        let log = log(data.path());
        assert!(!log.contains("SENTINEL"), "{log}");
        assert!(!log.contains("127.0.0.1"), "{log}");
        let records = service_records(&log);
        let actions: Vec<_> = records.iter().map(|r| text(r, "action")).collect();
        assert_eq!(
            actions,
            [
                "container_start",
                "model_load",
                "model_load",
                "container_ready",
                "http_request_summary",
                "http_request_summary",
                "http_request_summary",
                "http_request_summary",
                "container_stop"
            ]
        );
        for record in &records {
            assert_eq!(text(record, "who"), "kernel");
            assert_eq!(text(record, "surface"), "kernel");
        }
        let code = |index: usize| records[index]["code"].as_int().unwrap();
        assert_eq!((text(&records[1], "model"), code(1)), ("bad", -22));
        // Accepted at discovery, but it has no session.
        assert_eq!((text(&records[2], "model"), code(2)), ("known", -8));
        let summaries: Vec<_> = records[4..8]
            .iter()
            .map(|record| {
                let extra = extra(record);
                let count = |key: &str| extra[key].as_u64().unwrap();
                (
                    text(extra, "route"),
                    text(extra, "model"),
                    count("ok"),
                    count("client_error"),
                )
            })
            .collect();
        assert_eq!(
            summaries,
            [
                ("POST /v1/inference", "-", 0, 2),
                ("POST /v1/inference", "known", 1, 0),
                ("GET /v1/models/", "-", 0, 1),
                ("unmatched", "-", 0, 1),
            ]
        );
        assert_eq!(text(extra(&records[8]), "reason"), "signal");
        assert_eq!(code(8), 0);
        // The next boot replays the complete chain.
        assert!(start_configured_at(data.path()).unwrap().is_some());
    }

    #[test]
    fn executor_handler_attributes_accepted_models_with_or_without_a_session() {
        let data = tempfile::TempDir::new().unwrap();
        provision_unreachable_exporter(data.path());
        let runtime = start_configured_at(data.path()).unwrap().unwrap();
        let audit = AuditHandle::new(http_audit_for(Some(&runtime)).unwrap());
        let header = [0x08, 0x07, 0x12, 0x04, b't', b'e', b's', b't'];
        let (_models, manager) = models(&[
            ("bad.onnx", b"junk"),
            ("known.onnx", &header),
            ("unloadable.onnx", &header),
        ]);
        let session = Session::new(SessionConfig::default()).unwrap();
        let sessions = BTreeMap::from([("known".to_owned(), session)]);
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut http = HttpServer::bind("127.0.0.1:0", Arc::clone(&shutdown)).unwrap();
        http.route_fn("POST", "/v1/inference", move |req| {
            handlers::handle_inference_exec(req, &sessions)
        });
        let addr = http.local_addr().unwrap();
        audit
            .begin_service(&mut http, manager.discovered(), |n| n == "known", "x")
            .unwrap();
        let running = std::thread::spawn(move || http.run());
        // A bad request, then models without a session, rejected and unknown.
        for (model, status) in [
            ("known", "400"),
            ("unloadable", "404"),
            ("bad", "404"),
            ("nope", "404"),
        ] {
            let body = format!(r#"{{"model":"{model}"}}"#);
            assert!(request(addr, "POST /v1/inference", &body).contains(status));
        }
        shutdown.store(true, Ordering::Relaxed);
        running.join().unwrap();
        audit.shutdown(StopReason::Signal);

        let records = service_records(&log(data.path()));
        let codes = [0, 1, 2].map(|i| records[i]["code"].as_int().unwrap());
        assert_eq!(codes, [-22, 0, -8]);
        assert_eq!(extra(&records[3])["port"].as_u64(), Some(0), "not a port");
        let named: Vec<_> = records[4..7]
            .iter()
            .map(|r| (text(extra(r), "model"), extra(r)["client_error"].as_u64()))
            .collect();
        assert_eq!(
            named,
            [("-", Some(2)), ("known", Some(1)), ("unloadable", Some(1))]
        );
    }

    #[test]
    fn chat_requests_are_attributed_to_their_model_without_content() {
        let data = tempfile::TempDir::new().unwrap();
        provision_unreachable_exporter(data.path());
        let runtime = start_configured_at(data.path()).unwrap().unwrap();
        let audit = AuditHandle::new(http_audit_for(Some(&runtime)).unwrap());
        let header = [0x08, 0x07, 0x12, 0x04, b't', b'e', b's', b't'];
        let (_models, manager) = models(&[("tiny.onnx", &header)]);
        let registry = crate::chat_api::test_support::registry();
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut http = HttpServer::bind("127.0.0.1:0", Arc::clone(&shutdown)).unwrap();
        let chat = Arc::clone(&registry);
        http.route_fn("POST", "/v1/chat/completions", move |req| {
            handlers::handle_chat_completions(req, &chat)
        });
        let chat = Arc::clone(&registry);
        http.route_fn("POST", "/v1/messages", move |req| {
            handlers::handle_messages(req, &chat)
        });
        let addr = http.local_addr().unwrap();
        audit
            .begin_service(
                &mut http,
                manager.discovered(),
                |name| registry.contains_key(name),
                "8080",
            )
            .unwrap();
        let running = std::thread::spawn(move || http.run());

        let body = |model: &str, stream: bool| {
            format!(
                r#"{{"model":"{model}","max_tokens":2,"stream":{stream},"messages":[{{"role":"user","content":"SENTINEL-PROMPT a"}}]}}"#
            )
        };
        for route in ["/v1/chat/completions", "/v1/messages"] {
            let line = format!("POST {route}");
            for stream in [false, true] {
                let response = request(addr, &line, &body("tiny", stream));
                assert!(response.contains("200 OK"), "{response}");
            }
            assert!(request(addr, &line, &body("SENTINEL-MODEL", false)).contains("404"));
        }
        // Refused from its announced length, before any route is matched.
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .write_all(b"POST /v1/messages HTTP/1.1\r\nContent-Length: 999999999\r\n\r\n")
            .unwrap();
        let mut refused = String::new();
        stream.read_to_string(&mut refused).unwrap();
        assert!(refused.contains("413"), "{refused}");
        shutdown.store(true, Ordering::Relaxed);
        running.join().unwrap();
        audit.shutdown(StopReason::Signal);

        let log = log(data.path());
        assert!(!log.contains("SENTINEL"), "{log}");
        let records = service_records(&log);
        // Served through the chat registry, so it counts as serving.
        assert_eq!(text(&records[0], "model"), "tiny");
        assert_eq!(records[0]["code"].as_int(), Some(0));
        let mut summaries: Vec<_> = records
            .iter()
            .filter(|r| text(r, "action") == "http_request_summary")
            .map(|r| {
                let extra = extra(r);
                let count = |key: &str| extra[key].as_u64().unwrap();
                (
                    text(extra, "route"),
                    text(extra, "model"),
                    count("ok"),
                    count("client_error"),
                )
            })
            .collect();
        summaries.sort_unstable();
        assert_eq!(
            summaries,
            [
                ("POST /v1/chat/completions", "-", 0, 1),
                ("POST /v1/chat/completions", "tiny", 2, 0),
                ("POST /v1/messages", "-", 0, 1),
                ("POST /v1/messages", "tiny", 2, 0),
                ("unmatched", "-", 0, 1),
            ]
        );
    }

    #[test]
    fn bind_failure_is_recorded_with_its_errno() {
        let data = tempfile::TempDir::new().unwrap();
        provision_unreachable_exporter(data.path());
        let runtime = start_configured_at(data.path()).unwrap().unwrap();
        let audit = AuditHandle::new(http_audit_for(Some(&runtime)).unwrap());
        audit.container_start("cpu", "none").unwrap();
        audit.shutdown(StopReason::BindFailed(-libc::EADDRINUSE));
        drop((audit, runtime));
        let records = service_records(&log(data.path()));
        assert_eq!(records.len(), 2);
        assert_eq!(text(&records[1], "action"), "container_stop");
        assert_eq!(text(extra(&records[1]), "reason"), "bind_failed");
        assert_eq!(
            records[1]["code"].as_int(),
            Some(-i64::from(libc::EADDRINUSE))
        );
    }

    /// Run by exact name in the `container-audit-runtime-off` CI job.
    #[test]
    fn disabled_http_service_records_nothing_and_installs_no_observer() {
        let root = tempfile::TempDir::new().unwrap();
        let missing = root.path().join("missing");
        let disabled = root.path().join("disabled");
        ensure_directory(&disabled).unwrap();
        ensure_directory(disabled.join("audit_export")).unwrap();
        let config = disabled.join("audit_export/immudb.toml");
        std::fs::write(&config, "[exporter]\nenabled = false\n").unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        for data in [&missing, &disabled] {
            let runtime = start_configured_at(data).unwrap();
            assert!(runtime.is_none());
            let producer = http_audit_for(runtime.as_ref()).unwrap();
            // No producer means no ring, counters or summary thread.
            assert!(producer.is_none());
            let audit = AuditHandle::new(producer);
            audit.container_start("cpu", "none").unwrap();
            let (_models, manager) = models(&[("bad.onnx", b"junk")]);
            let (mut http, shutdown, addr) = server(&manager);
            audit
                .begin_service(&mut http, manager.discovered(), |_| true, "8080")
                .unwrap();
            assert!(!http.has_request_observer());
            let running = std::thread::spawn(move || http.run());
            assert!(request(addr, "POST /v1/inference", r#"{"model":"m"}"#).contains("404"));
            shutdown.store(true, Ordering::Relaxed);
            running.join().unwrap();
            audit.shutdown(StopReason::Signal);
            assert!(!data.join("audit").exists());
        }
        assert!(!missing.exists());
        assert_eq!(std::fs::read_dir(&disabled).unwrap().count(), 1);
    }
}
