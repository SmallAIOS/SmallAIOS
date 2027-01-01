// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Service audit events of the normal HTTP container (design D26).
//!
//! Boot and stop records are appended directly. Requests are only counted:
//! the request path touches preallocated atomics and a thread-local slot, and
//! never the ring lock, the allocator, the disk or the network. One thread
//! turns the counters into `http_request_summary` records once per window.
//!
//! The first local append failure ends HTTP-mode auditing for this process
//! while inference keeps serving. Never recorded: bodies, prompts, headers, raw
//! paths, client addresses, error strings and model names not found at boot.
//!
//! This file is also compiled into the `e2e_immudb` test target, so it must not
//! name `crate::server` or `crate::audit_hook`.

use super::config_surface;
use super::lifecycle::{render_status, RuntimeStatus};
use super::local_audit::{self, SharedRing};
use super::worker::LastResult;
use smallaios_audit_export::config::Config;
use smallaios_audit_export::pipeline::HaltReason;
use smallaios_mgmt::audit::{AuditAction, AuditRecord, AuditSurface, JsonValue};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::mem::{discriminant, Discriminant};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// Not exporter self-records, so not in `verbs::ALL_VERBS` or the default
// `exclude_actions`.
const CONTAINER_START: &str = "container_start";
const CONTAINER_READY: &str = "container_ready";
const CONTAINER_STOP: &str = "container_stop";
const HTTP_REQUEST_SUMMARY: &str = "http_request_summary";

/// Longest model name copied per request; longer names count as unknown.
const MAX_MODEL_BYTES: usize = 255;
/// Requests that named no model, or none known at boot.
const UNKNOWN_MODEL: &str = "-";
/// Requests that matched no route, including unparsable ones.
const UNMATCHED_ROUTE: &str = "unmatched";
/// Requests on a route registered after `install`.
const OTHER_ROUTE: &str = "other";
/// Probe and scrape routes are not service activity.
const UNOBSERVED_ROUTES: [&str; 3] = ["/healthz", "/readyz", "/metrics"];

const GPU_BACKENDS: [&str; 2] = ["cpu", "cuda"];
const BUS_BACKENDS: [&str; 4] = ["none", "zenoh", "dds", "can"];

/// Model named by the request being served on this thread. The HTTP server
/// runs handler and observer on one thread. Const-initialised and without a
/// destructor, so no access allocates.
struct Attribution {
    armed: Cell<bool>,
    len: Cell<usize>,
    bytes: Cell<[u8; MAX_MODEL_BYTES]>,
}

thread_local! {
    static ATTRIBUTION: Attribution = const {
        Attribution {
            armed: Cell::new(false),
            len: Cell::new(0),
            bytes: Cell::new([0; MAX_MODEL_BYTES]),
        }
    };
}

/// Attribute the current request to `name`. Outside an observed request this
/// is one thread-local read. The name is only ever compared with boot names.
pub(crate) fn note_model(name: &str) {
    ATTRIBUTION.with(|slot| {
        if !slot.armed.get() {
            return;
        }
        let mut bytes = [0; MAX_MODEL_BYTES];
        let len = match bytes.get_mut(..name.len()) {
            Some(prefix) => {
                prefix.copy_from_slice(name.as_bytes());
                name.len()
            }
            None => 0,
        };
        slot.bytes.set(bytes);
        slot.len.set(len);
    });
}

#[derive(Default)]
struct Slot {
    // Mutually exclusive outcomes: their sum is the request count.
    ok: AtomicU64,
    client_error: AtomicU64,
    server_error: AtomicU64,
    aborted: AtomicU64,
    latency_us_total: AtomicU64,
    latency_us_max: AtomicU64,
}

impl Slot {
    fn add(&self, status: u16, completed: bool, latency_us: u64) {
        // Latency first: a counted request always has its latency visible.
        self.latency_us_total
            .fetch_add(latency_us, Ordering::Relaxed);
        self.latency_us_max.fetch_max(latency_us, Ordering::Relaxed);
        let outcome = match status {
            _ if !completed => &self.aborted,
            400..=499 => &self.client_error,
            500.. => &self.server_error,
            _ => &self.ok,
        };
        outcome.fetch_add(1, Ordering::Release);
    }

    /// Take the counts since the last call; `None` when no request finished.
    /// Totals are exact across windows, not between fields of one window.
    fn take(&self) -> Option<[(&'static str, u64); 6]> {
        let ok = self.ok.swap(0, Ordering::Acquire);
        let client_error = self.client_error.swap(0, Ordering::Acquire);
        let server_error = self.server_error.swap(0, Ordering::Acquire);
        let aborted = self.aborted.swap(0, Ordering::Acquire);
        if ok | client_error | server_error | aborted == 0 {
            return None;
        }
        Some([
            ("ok", ok),
            ("client_error", client_error),
            ("server_error", server_error),
            ("aborted", aborted),
            (
                "latency_us_total",
                self.latency_us_total.swap(0, Ordering::Relaxed),
            ),
            (
                "latency_us_max",
                self.latency_us_max.swap(0, Ordering::Relaxed),
            ),
        ])
    }
}

/// Every counter the process will ever use, allocated before serving starts.
struct Table {
    /// Row per registered route index; `None` for unobserved routes.
    rows: Vec<Option<usize>>,
    /// Row labels, ending with [`OTHER_ROUTE`] and [`UNMATCHED_ROUTE`].
    routes: Vec<String>,
    /// Column labels, starting with [`UNKNOWN_MODEL`].
    models: Vec<String>,
    columns: BTreeMap<String, usize>,
    /// `routes.len()` rows of `models.len()` slots.
    slots: Vec<Slot>,
}

impl Table {
    fn new<'a>(
        registered: impl Iterator<Item = (&'a str, &'a str)>,
        names: impl Iterator<Item = &'a str>,
    ) -> Self {
        let mut rows = Vec::new();
        let mut routes = Vec::new();
        for (method, prefix) in registered {
            rows.push(if UNOBSERVED_ROUTES.contains(&prefix) {
                None
            } else {
                routes.push(format!("{method} {prefix}"));
                Some(routes.len() - 1)
            });
        }
        routes.push(OTHER_ROUTE.into());
        routes.push(UNMATCHED_ROUTE.into());
        let mut models = vec![UNKNOWN_MODEL.to_owned()];
        let mut columns = BTreeMap::from([(UNKNOWN_MODEL.to_owned(), 0)]);
        for name in names {
            columns.entry(name.to_owned()).or_insert_with(|| {
                models.push(name.to_owned());
                models.len() - 1
            });
        }
        let slots = (0..routes.len() * models.len())
            .map(|_| Slot::default())
            .collect();
        Self {
            rows,
            routes,
            models,
            columns,
            slots,
        }
    }

    fn slot(&self, route: Option<usize>, model: &str) -> Option<&Slot> {
        let row = match route {
            None => self.routes.len() - 1,
            Some(index) => match self.rows.get(index) {
                Some(row) => (*row)?,
                None => self.routes.len() - 2,
            },
        };
        let column = self.columns.get(model).copied().unwrap_or(0);
        self.slots.get(row * self.models.len() + column)
    }

    fn take_summaries(&self, start_ns: u64, end_ns: u64) -> Vec<AuditRecord> {
        let mut records = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            let Some(counts) = slot.take() else { continue };
            let route = &self.routes[index / self.models.len()];
            let model = &self.models[index % self.models.len()];
            let mut extra = BTreeMap::from([
                ("route".into(), JsonValue::string(route.clone())),
                ("model".into(), JsonValue::string(model.clone())),
                ("window_start_ns".into(), JsonValue::UInt(start_ns)),
                ("window_end_ns".into(), JsonValue::UInt(end_ns)),
            ]);
            extra.extend(counts.map(|(key, value)| (key.into(), JsonValue::UInt(value))));
            records.push(event(end_ns, HTTP_REQUEST_SUMMARY, 0, extra));
        }
        records
    }
}

/// Side effects and periods, replaced only by tests.
struct Runtime {
    now_ns: Box<dyn Fn() -> u64 + Send + Sync>,
    log: Box<dyn Fn(&str) + Send + Sync>,
    tick: Duration,
    window: Duration,
    drain: Duration,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            now_ns: Box::new(config_surface::timestamp_ns),
            // Unlike eprintln!, a closed stderr must not panic the thread.
            log: Box::new(|line| {
                let _ = writeln!(io::stderr(), "{line}");
            }),
            tick: Duration::from_secs(1),
            window: Duration::from_secs(60),
            drain: Duration::from_secs(5),
        }
    }
}

pub(crate) struct HttpAudit {
    ring: SharedRing,
    status: Arc<Mutex<RuntimeStatus>>,
    /// Whether the record filter lets `container_stop` reach the exporter.
    exports_stop: bool,
    table: OnceLock<Table>,
    window_start_ns: AtomicU64,
    /// Latched by the first append failure; nothing is appended afterwards.
    local_failed: AtomicBool,
    stop: Arc<AtomicBool>,
    summaries: Mutex<Option<JoinHandle<()>>>,
    runtime: Runtime,
}

impl HttpAudit {
    pub(super) fn new(
        ring: SharedRing,
        status: Arc<Mutex<RuntimeStatus>>,
        config: &Config,
    ) -> Self {
        let lists_stop = |actions: &[String]| actions.iter().any(|a| a == CONTAINER_STOP);
        Self {
            ring,
            status,
            exports_stop: (config.include_actions.is_empty()
                || lists_stop(&config.include_actions))
                && !lists_stop(&config.exclude_actions),
            table: OnceLock::new(),
            window_start_ns: AtomicU64::new(0),
            local_failed: AtomicBool::new(false),
            stop: Arc::new(AtomicBool::new(false)),
            summaries: Mutex::new(None),
            runtime: Runtime::default(),
        }
    }

    /// Durably record the start. On error the caller must not bind HTTP.
    pub(crate) fn container_start(&self, gpu_backend: &str, bus_backend: &str) -> io::Result<()> {
        // Environment text is recorded only when it is a known value.
        let known = |value: &str, allowed: &[&str]| {
            let known = allowed.iter().find(|a| **a == value);
            JsonValue::string(*known.unwrap_or(&"other"))
        };
        self.append(vec![event(
            (self.runtime.now_ns)(),
            CONTAINER_START,
            0,
            BTreeMap::from([
                (
                    "version".into(),
                    JsonValue::string(env!("CARGO_PKG_VERSION")),
                ),
                ("gpu_backend".into(), known(gpu_backend, &GPU_BACKENDS)),
                ("bus_backend".into(), known(bus_backend, &BUS_BACKENDS)),
            ]),
        )])
        .map(|_| ())
        .map_err(|_| io::Error::other("cannot record container_start in the local audit log"))
    }

    /// Durably record every discovered model and `container_ready` with one
    /// sync. `models` holds each name with 0 (serving) or a negative errno. On
    /// error the caller must exit before serving.
    pub(crate) fn container_ready<'a>(
        &self,
        models: impl Iterator<Item = (&'a str, i32)>,
        port: u16,
    ) -> io::Result<()> {
        let now = (self.runtime.now_ns)();
        let mut records: Vec<_> = models
            .map(|(name, code)| record(now, AuditAction::ModelLoad { name: name.into() }, code))
            .collect();
        let discovered = records.len() as u64;
        let serving = records.iter().filter(|r| r.code == 0).count() as u64;
        records.push(event(
            now,
            CONTAINER_READY,
            0,
            BTreeMap::from([
                ("models_discovered".into(), JsonValue::UInt(discovered)),
                ("models_serving".into(), JsonValue::UInt(serving)),
                ("port".into(), JsonValue::UInt(port.into())),
            ]),
        ));
        self.append(records).map(|_| ()).map_err(|_| {
            io::Error::other("cannot record model_load/container_ready in the local audit log")
        })
    }

    /// Allocate every counter: one per observed route and known model. Routes
    /// are `(method, prefix)` in route-index order. Only the first call counts.
    pub(crate) fn install<'a>(
        &self,
        routes: impl Iterator<Item = (&'a str, &'a str)>,
        models: impl Iterator<Item = &'a str>,
    ) {
        self.window_start_ns
            .store((self.runtime.now_ns)(), Ordering::Relaxed);
        self.table.get_or_init(|| Table::new(routes, models));
    }

    /// Start attributing [`note_model`] calls on this thread.
    pub(crate) fn begin(&self) {
        ATTRIBUTION.with(|slot| {
            slot.len.set(0);
            slot.armed.set(true);
        });
    }

    /// Count the request that `begin` started on this thread.
    pub(crate) fn end(
        &self,
        route: Option<usize>,
        status: u16,
        completed: bool,
        elapsed: Duration,
    ) {
        ATTRIBUTION.with(|slot| {
            slot.armed.set(false);
            let bytes = slot.bytes.get();
            let model = std::str::from_utf8(&bytes[..slot.len.get()]).unwrap_or(UNKNOWN_MODEL);
            self.observe(route, model, status, completed, elapsed);
        });
    }

    /// Lookups and atomic adds only.
    fn observe(
        &self,
        route: Option<usize>,
        model: &str,
        status: u16,
        completed: bool,
        elapsed: Duration,
    ) {
        if let Some(slot) = self.table.get().and_then(|table| table.slot(route, model)) {
            let latency_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
            slot.add(status, completed, latency_us);
        }
    }

    /// Start the only thread that writes request summaries. It holds no strong
    /// reference between ticks, so dropping the producer also ends it.
    pub(crate) fn start_summaries(self: &Arc<Self>) -> io::Result<()> {
        let producer = Arc::downgrade(self);
        let stop = Arc::clone(&self.stop);
        let (tick, window) = (self.runtime.tick, self.runtime.window);
        let thread = thread::Builder::new()
            .name("audit-http-summary".into())
            .spawn(move || {
                let mut status_log = StatusLog::default();
                let mut opened = Instant::now();
                loop {
                    thread::park_timeout(tick);
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let Some(audit) = producer.upgrade() else {
                        return;
                    };
                    audit.log_status(&mut status_log);
                    if opened.elapsed() >= window {
                        opened += window;
                        audit.close_window();
                    }
                }
            })?;
        *self
            .summaries
            .lock()
            .map_err(|_| io::Error::other("audit summary thread state poisoned"))? = Some(thread);
        Ok(())
    }

    /// Record the final summaries and `container_stop`, then give the exporter
    /// a bounded chance to ship them. Call after the last request.
    pub(crate) fn shutdown(&self, reason: &str, code: i32) {
        self.stop.store(true, Ordering::Release);
        let thread = self.summaries.lock().ok().and_then(|mut t| t.take());
        if let Some(thread) = thread {
            thread.thread().unpark();
            let _ = thread.join();
        }
        if self.local_failed.load(Ordering::Relaxed) {
            return;
        }
        let mut records = self.take_window();
        records.push(event(
            (self.runtime.now_ns)(),
            CONTAINER_STOP,
            code,
            BTreeMap::from([("reason".into(), JsonValue::string(reason))]),
        ));
        if let Some(stop_ordinal) = self.append_or_halt(records) {
            self.drain(stop_ordinal);
        }
    }

    /// Wait, without the ring lock, until the worker acknowledged `ordinal`.
    /// The worker needs that lock to finish a batch. A halted or retrying
    /// exporter will not deliver in time, so it ends the wait.
    fn drain(&self, ordinal: u64) {
        if !self.exports_stop {
            return;
        }
        let started = Instant::now();
        while started.elapsed() < self.runtime.drain {
            let Some(status) = self.exporter_status() else {
                return;
            };
            let acked = status.worker.as_ref().and_then(|w| w.last_acked_ordinal);
            if acked.is_some_and(|acked| acked >= ordinal)
                || !matches!(settled_phase(&status), "starting" | "ready" | "running")
            {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn close_window(&self) {
        // After the latch, counters keep accumulating but are never written.
        if !self.local_failed.load(Ordering::Relaxed) {
            let records = self.take_window();
            if !records.is_empty() {
                self.append_or_halt(records);
            }
        }
    }

    /// Bounds are wall-clock readings and move with clock corrections.
    fn take_window(&self) -> Vec<AuditRecord> {
        let end = (self.runtime.now_ns)();
        let start = self.window_start_ns.swap(end, Ordering::Relaxed);
        self.table
            .get()
            .map_or_else(Vec::new, |table| table.take_summaries(start, end))
    }

    fn append_or_halt(&self, records: Vec<AuditRecord>) -> Option<u64> {
        // The ring guard is released before logging: stderr can block.
        let ordinal = self.append(records).ok();
        if ordinal.is_none() {
            (self.runtime.log)(
                "audit-export HALT: local audit append failed; \
                 HTTP service auditing stopped, inference continues",
            );
        }
        ordinal
    }

    /// Append all records under one ring guard with one sync, and return the
    /// last ordinal. Any failure latches: a retry could follow a torn line.
    fn append(&self, records: Vec<AuditRecord>) -> io::Result<u64> {
        let result = (|| {
            let mut ring = local_audit::lock(&self.ring)?;
            for record in records {
                ring.append(record)
                    .map_err(|_| io::Error::other("append service audit record"))?;
            }
            ring.flush_now()
                .map_err(|_| io::Error::other("sync service audit records"))?;
            Ok(ring.record_count())
        })();
        match &result {
            Ok(_) => local_audit::maintain(&self.ring),
            Err(_) => self.local_failed.store(true, Ordering::Relaxed),
        }
        result
    }

    /// Whether the summary thread was started and is still running.
    #[cfg(test)]
    pub(crate) fn is_summarizing(&self) -> bool {
        let thread = self.summaries.lock().unwrap();
        thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    fn exporter_status(&self) -> Option<RuntimeStatus> {
        self.status.lock().ok().map(|status| status.clone())
    }

    fn log_status(&self, log: &mut StatusLog) {
        if let Some(line) = self.exporter_status().and_then(|status| log.next(status)) {
            (self.runtime.log)(&line);
        }
    }
}

/// The worker sets `running` on every loop before a failed step restores its
/// real phase. Its last result tells the two apart.
fn settled_phase(status: &RuntimeStatus) -> &'static str {
    match (status.phase, status.worker.as_ref().map(|w| &w.last_result)) {
        ("running", Some(LastResult::Halted(_) | LastResult::Fatal(_))) => "HALT: remote",
        ("running", Some(LastResult::Retry { .. })) => "retry: batch",
        (phase, _) => phase,
    }
}

/// Phase, kind of the last result, and the reason if that is a halt: a new
/// token can turn one halt into another between two polls.
type StatusClass = (
    &'static str,
    Option<Discriminant<LastResult>>,
    Option<Discriminant<HaltReason>>,
);

/// Reports a status class once, after two consecutive polls agree on it.
#[derive(Default)]
struct StatusLog {
    previous: Option<StatusClass>,
    logged: Option<StatusClass>,
}

impl StatusLog {
    fn next(&mut self, mut status: RuntimeStatus) -> Option<String> {
        status.phase = settled_phase(&status);
        let result = status.worker.as_ref().map(|w| &w.last_result);
        let reason = match result {
            Some(LastResult::Halted(reason)) => Some(discriminant(reason)),
            _ => None,
        };
        let class = Some((status.phase, result.map(discriminant), reason));
        let settled = self.previous == class;
        self.previous = class;
        if !settled || self.logged == class {
            return None;
        }
        self.logged = class;
        Some(format!("audit-export status: {}", render_status(&status)))
    }
}

fn event(ts_ns: u64, verb: &str, code: i32, extra: BTreeMap<String, JsonValue>) -> AuditRecord {
    let action = AuditAction::CustomWithExtra {
        name: verb.into(),
        extra,
    };
    record(ts_ns, action, code)
}

fn record(ts_ns: u64, action: AuditAction, code: i32) -> AuditRecord {
    AuditRecord {
        surface: AuditSurface::Kernel,
        ..config_surface::record(
            ts_ns,
            "kernel".into(),
            action,
            JsonValue::Null,
            JsonValue::Null,
            code,
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tap::AuditTap;
    use super::super::worker::{FatalReason, Status};
    use super::super::{ensure_directory, http_audit_for, session, start_configured_at};
    use super::*;
    use smallaios_audit_export::handoff;
    use smallaios_audit_export::verbs;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const ROUTES: [(&str, &str); 4] = [
        ("POST", "/v1/inference"),
        ("GET", "/v1/models"),
        ("GET", "/healthz"),
        ("GET", "/metrics"),
    ];

    struct Fixture {
        _dir: tempfile::TempDir,
        path: PathBuf,
        clock: Arc<AtomicU64>,
        lines: Arc<Mutex<Vec<String>>>,
        audit: Arc<HttpAudit>,
    }

    fn fixture_with(config: &Config, timing: impl FnOnce(&mut Runtime)) -> Fixture {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let ring = Arc::new(Mutex::new(local_audit::open(&path).unwrap()));
        // Halted, so shutdown does not wait unless a test says otherwise.
        let status = Arc::new(Mutex::new(status("HALT: test", None)));
        let mut audit = HttpAudit::new(ring, status, config);
        let clock = Arc::new(AtomicU64::new(1_000));
        let lines = Arc::new(Mutex::new(Vec::new()));
        let (now, sink) = (Arc::clone(&clock), Arc::clone(&lines));
        audit.runtime.now_ns = Box::new(move || now.load(Ordering::SeqCst));
        audit.runtime.log = Box::new(move |line| sink.lock().unwrap().push(line.into()));
        timing(&mut audit.runtime);
        Fixture {
            _dir: dir,
            path,
            clock,
            lines,
            audit: Arc::new(audit),
        }
    }

    fn fixture() -> Fixture {
        let fixture = fixture_with(&Config::default(), |_| {});
        fixture
            .audit
            .install(ROUTES.into_iter(), ["alpha", "beta"].into_iter());
        fixture
    }

    impl Fixture {
        fn records(&self) -> Vec<AuditRecord> {
            fs::read_to_string(&self.path)
                .unwrap()
                .lines()
                .map(|line| local_audit::decode_record(line.as_bytes()).unwrap())
                .collect()
        }

        fn fail_next_append(&self) {
            let mut ring = local_audit::lock(&self.audit.ring).unwrap();
            ring.flusher_mut().fail_next_after = Some(20);
        }

        fn fail_next_sync(&self) {
            let mut ring = local_audit::lock(&self.audit.ring).unwrap();
            ring.flusher_mut().fail_next_sync = true;
        }

        /// Log length at each sync since the last call.
        fn take_syncs(&self) -> Vec<u64> {
            let mut ring = local_audit::lock(&self.audit.ring).unwrap();
            std::mem::take(&mut ring.flusher_mut().synced)
        }

        fn log_length(&self) -> u64 {
            fs::metadata(&self.path).unwrap().len()
        }

        fn record_count(&self) -> u64 {
            local_audit::lock(&self.audit.ring).unwrap().record_count()
        }

        fn set_status(&self, next: RuntimeStatus) {
            *self.audit.status.lock().unwrap() = next;
        }

        /// Release the log ownership and replay it like the next boot.
        fn replay(self) -> local_audit::LocalRing {
            let Self {
                _dir, path, audit, ..
            } = self;
            drop(audit);
            local_audit::open(&path).unwrap()
        }
    }

    fn status(phase: &'static str, worker: Option<(LastResult, Option<u64>)>) -> RuntimeStatus {
        RuntimeStatus {
            phase,
            worker: worker.map(|(last_result, last_acked_ordinal)| Status {
                last_verified_state: None,
                last_verified_observed_ts_ns: None,
                last_result,
                last_acked_ordinal,
            }),
        }
    }

    fn extra(record: &AuditRecord) -> &BTreeMap<String, JsonValue> {
        match &record.action {
            AuditAction::CustomWithExtra { extra, .. } => extra,
            other => panic!("no extra on {other:?}"),
        }
    }

    fn number(record: &AuditRecord, key: &str) -> u64 {
        match extra(record).get(key) {
            Some(JsonValue::UInt(n)) => *n,
            Some(JsonValue::Int(n)) => u64::try_from(*n).unwrap(),
            other => panic!("{key}: {other:?}"),
        }
    }

    fn actions(records: &[AuditRecord]) -> Vec<String> {
        records.iter().map(|r| r.action.render()).collect()
    }

    const US: Duration = Duration::from_micros(1);

    /// A producer over a real log at `path`, without an exporter.
    pub(crate) fn offline_producer(path: &Path) -> Arc<HttpAudit> {
        let ring = Arc::new(Mutex::new(local_audit::open(path).unwrap()));
        let status = Arc::new(Mutex::new(status("HALT: test", None)));
        Arc::new(HttpAudit::new(ring, status, &Config::default()))
    }

    /// Provision `data` with an enabled exporter that passes local preflight
    /// and then cannot connect: a real enabled startup without a server.
    pub(crate) fn provision_unreachable_exporter(data: &Path) {
        ensure_directory(data).unwrap();
        let exporter = data.join("audit_export");
        ensure_directory(&exporter).unwrap();
        let path = |name: &str| exporter.join(name).display().to_string();
        let mut config = Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            state_signing_pubkey_fingerprint: "22".repeat(32),
            token_path: path("token"),
            state_path: path("last_state.bin"),
            trust_store_path: path("ca.pem"),
            ..Config::default()
        };
        session::tests::valid_trust(&mut config);
        for (name, bytes) in [
            ("token", "exact.token.bytes".to_owned()),
            ("immudb.toml", config.to_toml_string()),
        ] {
            fs::write(exporter.join(name), bytes).unwrap();
            fs::set_permissions(exporter.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn boot_records_are_ordered_kernel_events_and_replay() {
        let fixture = fixture();
        fixture.audit.container_start("cuda", "zenoh").unwrap();
        fixture
            .audit
            .container_ready(
                [
                    ("bad", -libc::EINVAL),
                    ("good", 0),
                    ("unloadable", -libc::ENOEXEC),
                ]
                .into_iter(),
                8080,
            )
            .unwrap();
        let records = fixture.records();
        assert_eq!(
            actions(&records),
            [
                "container_start",
                "model_load",
                "model_load",
                "model_load",
                "container_ready"
            ]
        );
        for record in &records {
            assert_eq!(record.who, "kernel");
            assert_eq!(record.surface, AuditSurface::Kernel);
            assert_eq!(record.ts_ns, 1_000);
        }
        assert_eq!(
            extra(&records[0]),
            &BTreeMap::from([
                (
                    "version".into(),
                    JsonValue::string(env!("CARGO_PKG_VERSION"))
                ),
                ("gpu_backend".into(), JsonValue::string("cuda")),
                ("bus_backend".into(), JsonValue::string("zenoh")),
            ])
        );
        let models: Vec<_> = records[1..4]
            .iter()
            .map(|r| match &r.action {
                AuditAction::ModelLoad { name } => (name.as_str(), r.code),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(models, [("bad", -22), ("good", 0), ("unloadable", -8)]);
        assert_eq!(number(&records[4], "models_discovered"), 3);
        assert_eq!(number(&records[4], "models_serving"), 1);
        assert_eq!(number(&records[4], "port"), 8080);
        let head = records[4].hash;
        let replayed = fixture.replay();
        assert_eq!((replayed.record_count(), replayed.chain_head()), (5, head));
    }

    #[test]
    fn unknown_backend_text_is_not_recorded() {
        let fixture = fixture();
        fixture
            .audit
            .container_start("SENTINEL-GPU", "SENTINEL-BUS")
            .unwrap();
        assert!(!fs::read_to_string(&fixture.path)
            .unwrap()
            .contains("SENTINEL"));
        let records = fixture.records();
        assert_eq!(
            extra(&records[0])["gpu_backend"],
            JsonValue::string("other")
        );
        assert_eq!(
            extra(&records[0])["bus_backend"],
            JsonValue::string("other")
        );
    }

    #[test]
    fn boot_append_failures_reach_the_caller() {
        let first = fixture();
        first.fail_next_append();
        assert!(first.audit.container_start("cpu", "none").is_err());
        assert!(first.records().is_empty());

        let second = fixture();
        second.audit.container_start("cpu", "none").unwrap();
        second.fail_next_append();
        assert!(second
            .audit
            .container_ready([("m", 0)].into_iter(), 1)
            .is_err());
        assert_eq!(actions(&second.records()), ["container_start"]);
    }

    #[test]
    fn boot_groups_and_windows_are_each_synced_once_after_their_last_record() {
        let fixture = fixture();
        let audit = &fixture.audit;
        audit.container_start("cpu", "none").unwrap();
        assert_eq!(fixture.take_syncs(), [fixture.log_length()]);
        let models = [("alpha", 0), ("beta", 0), ("bad", -libc::EINVAL)];
        audit.container_ready(models.into_iter(), 1).unwrap();
        assert_eq!(fixture.take_syncs(), [fixture.log_length()]);
        assert_eq!(fixture.record_count(), 5);

        for model in ["alpha", "beta"] {
            audit.observe(Some(0), model, 200, true, US);
        }
        audit.close_window();
        assert_eq!(fixture.take_syncs(), [fixture.log_length()]);
        assert_eq!(fixture.record_count(), 7);
        audit.close_window();
        assert!(fixture.take_syncs().is_empty(), "idle window");

        audit.observe(Some(0), "alpha", 200, true, US);
        audit.shutdown("signal", 0);
        assert_eq!(fixture.take_syncs(), [fixture.log_length()]);
        assert_eq!(fixture.record_count(), 9);
    }

    #[test]
    fn failed_sync_refuses_boot_and_latches_a_window() {
        let first = fixture();
        first.fail_next_sync();
        assert!(first.audit.container_start("cpu", "none").is_err());

        let second = fixture();
        second.audit.container_start("cpu", "none").unwrap();
        second.fail_next_sync();
        let models = [("alpha", 0)].into_iter();
        assert!(second.audit.container_ready(models, 1).is_err());

        let third = fixture();
        third.audit.observe(Some(0), "alpha", 200, true, US);
        third.fail_next_sync();
        third.audit.close_window();
        let written = third.record_count();
        for _ in 0..2 {
            third.audit.observe(Some(0), "alpha", 200, true, US);
            third.audit.close_window();
        }
        third.audit.shutdown("signal", 0);
        assert_eq!(third.record_count(), written);
        assert!(third.take_syncs().is_empty());
        let lines = third.lines.lock().unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("HALT: local audit append failed"));
    }

    #[test]
    fn windows_count_exclusive_outcomes_with_injected_bounds() {
        let fixture = fixture();
        let audit = &fixture.audit;
        let post = |model, status, completed, us| {
            audit.observe(Some(0), model, status, completed, us * US);
        };
        post("alpha", 200, true, 10);
        post("alpha", 204, true, 30);
        post("alpha", 404, true, 1);
        post("alpha", 500, true, 2);
        post("alpha", 200, false, 7); // aborted, whatever the status
        post("beta", 200, true, 5);
        audit.observe(None, "", 404, true, US);
        audit.observe(Some(ROUTES.len()), "alpha", 200, true, US);
        for probe in [2, 3] {
            audit.observe(Some(probe), "", 200, true, US);
        }
        fixture.clock.store(61_000, Ordering::SeqCst);
        audit.close_window();

        let records = fixture.records();
        let label = |r: &AuditRecord, key: &str| match &extra(r)[key] {
            JsonValue::String(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        let fields = [
            "ok",
            "client_error",
            "server_error",
            "aborted",
            "latency_us_total",
            "latency_us_max",
        ];
        let rows: Vec<_> = records
            .iter()
            .map(|r| {
                assert_eq!(r.action.render(), "http_request_summary");
                assert_eq!((r.who.as_str(), r.code), ("kernel", 0));
                assert_eq!(number(r, "window_start_ns"), 1_000);
                assert_eq!(number(r, "window_end_ns"), 61_000);
                assert_eq!(extra(r).len(), 4 + fields.len());
                (
                    label(r, "route"),
                    label(r, "model"),
                    fields.map(|f| number(r, f)),
                )
            })
            .collect();
        let row = |route: &str, model: &str, counts| (route.into(), model.into(), counts);
        assert_eq!(
            rows,
            [
                row("POST /v1/inference", "alpha", [2, 1, 1, 1, 50, 30]),
                row("POST /v1/inference", "beta", [1, 0, 0, 0, 5, 5]),
                row("other", "alpha", [1, 0, 0, 0, 1, 1]),
                row("unmatched", "-", [0, 1, 0, 0, 1, 1]),
            ]
        );

        // An idle window appends nothing but still moves the next start.
        fixture.clock.store(121_000, Ordering::SeqCst);
        audit.close_window();
        assert_eq!(fixture.records().len(), 4);
        post("beta", 200, true, 9);
        // The wall clock may step back; bounds are the raw readings.
        fixture.clock.store(120_000, Ordering::SeqCst);
        audit.close_window();
        let records = fixture.records();
        assert_eq!(records.len(), 5);
        assert_eq!(number(&records[4], "window_start_ns"), 121_000);
        assert_eq!(number(&records[4], "window_end_ns"), 120_000);
        assert_eq!(number(&records[4], "latency_us_max"), 9);
    }

    #[test]
    fn first_append_failure_latches_with_one_line_while_requests_continue() {
        let fixture = fixture();
        fixture.audit.container_start("cpu", "none").unwrap();
        let before = fs::read(&fixture.path).unwrap();
        fixture.audit.observe(Some(0), "alpha", 200, true, US);
        // One transient failure: every later append would succeed.
        fixture.fail_next_append();
        fixture.audit.close_window();
        for _ in 0..3 {
            fixture.audit.begin();
            note_model("alpha");
            fixture.audit.end(Some(0), 200, true, US);
            fixture.audit.close_window();
        }
        // Counted in memory, never written.
        let table = fixture.audit.table.get().unwrap();
        let slot = table.slot(Some(0), "alpha").unwrap();
        assert_eq!(slot.ok.load(Ordering::Relaxed), 3);
        fixture.audit.shutdown("signal", 0);
        assert_eq!(fs::read(&fixture.path).unwrap(), before);
        {
            let lines = fixture.lines.lock().unwrap();
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].contains("HALT: local audit append failed"));
        }
        assert_eq!(fixture.replay().record_count(), 1);
    }

    #[test]
    fn poisoned_ring_latches_instead_of_panicking() {
        let fixture = fixture();
        let ring = Arc::clone(&fixture.audit.ring);
        assert!(thread::spawn(move || {
            let _guard = ring.lock().unwrap();
            panic!("injected ring poison");
        })
        .join()
        .is_err());
        fixture.audit.observe(Some(0), "alpha", 200, true, US);
        fixture.audit.close_window();
        fixture.audit.shutdown("signal", 0);
        assert_eq!(fixture.lines.lock().unwrap().len(), 1);
        assert!(fixture.records().is_empty());
    }

    #[test]
    fn attribution_needs_an_armed_slot_and_a_boot_name() {
        let fixture = fixture();
        let audit = &fixture.audit;
        let long = "n".repeat(MAX_MODEL_BYTES + 1);
        note_model("alpha"); // unarmed: must not leak into the next request
        for (name, status) in [("", 400), ("SENTINEL-MODEL", 404), (&*long, 404)] {
            audit.begin();
            if !name.is_empty() {
                note_model(name);
            }
            audit.end(Some(0), status, true, US);
        }
        audit.begin();
        note_model("beta");
        audit.end(Some(0), 200, true, US);
        note_model("alpha"); // disarmed by end()
        audit.begin();
        audit.end(Some(0), 200, true, US);
        audit.close_window();
        let records = fixture.records();
        assert_eq!(records.len(), 2);
        assert_eq!(extra(&records[0])["model"], JsonValue::string("-"));
        assert_eq!(number(&records[0], "client_error"), 3);
        assert_eq!(number(&records[0], "ok"), 1);
        assert_eq!(extra(&records[1])["model"], JsonValue::string("beta"));
        let log = fs::read_to_string(&fixture.path).unwrap();
        assert!(!log.contains("SENTINEL") && !log.contains(&long));
    }

    #[test]
    fn requests_finish_while_another_thread_holds_the_ring() {
        let fixture = fixture();
        let guard = local_audit::lock(&fixture.audit.ring).unwrap();
        let audit = Arc::clone(&fixture.audit);
        let (done, finished) = std::sync::mpsc::channel();
        let request = thread::spawn(move || {
            audit.begin();
            note_model("alpha");
            audit.end(Some(0), 200, true, US);
            done.send(()).unwrap();
        });
        // Generous deadlock bound, not a latency claim.
        finished
            .recv_timeout(Duration::from_secs(10))
            .expect("request path waited for the audit ring");
        drop(guard);
        request.join().unwrap();
    }

    #[test]
    fn requests_finish_during_a_rotation() {
        let fixture = fixture();
        let audit = Arc::clone(&fixture.audit);
        let served = Arc::new(AtomicU64::new(0));
        let count = Arc::clone(&served);
        {
            let mut ring = local_audit::lock(&fixture.audit.ring).unwrap();
            let files = ring.flusher_mut().files().unwrap();
            files.policy.rotate_size_bytes = 1;
            files.hook = Some(Box::new(move |_| {
                let audit = Arc::clone(&audit);
                let (done, finished) = std::sync::mpsc::channel();
                thread::spawn(move || {
                    audit.begin();
                    note_model("alpha");
                    audit.end(Some(0), 200, true, US);
                    done.send(()).unwrap();
                });
                finished
                    .recv_timeout(Duration::from_secs(10))
                    .expect("request path waited for the rotation");
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }));
        }
        // The rotation follows this append and does not turn it into a failure.
        let ordinal = fixture
            .audit
            .append(vec![event(1, "sample", 0, BTreeMap::new())]);
        assert_eq!(ordinal.unwrap(), 1);
        assert!(served.load(Ordering::Relaxed) >= 8);
        assert!(fixture.path.with_file_name("log.1.jsonl").exists());
        local_audit::lock(&fixture.audit.ring)
            .unwrap()
            .flusher_mut()
            .files()
            .unwrap()
            .hook = None;
    }

    #[test]
    fn failed_rotation_does_not_stop_service_auditing() {
        let fixture = fixture();
        {
            let mut ring = local_audit::lock(&fixture.audit.ring).unwrap();
            let files = ring.flusher_mut().files().unwrap();
            files.policy.rotate_size_bytes = 1;
            files.hook = Some(Box::new(|_| Err(io::Error::other("disk full"))));
        }
        for ordinal in 1..=3 {
            let records = vec![event(1, "sample", 0, BTreeMap::new())];
            assert_eq!(fixture.audit.append(records).unwrap(), ordinal);
        }
        assert!(!fixture.audit.local_failed.load(Ordering::Relaxed));
        assert!(!fixture.path.with_file_name("log.1.jsonl").exists());
    }

    #[test]
    fn concurrent_requests_are_counted_exactly_across_windows() {
        const THREADS: u64 = 8;
        const ROUNDS: u64 = 2;
        const REQUESTS: u64 = 50_000; // per thread and round
        let fixture = fixture_with(&Config::default(), |runtime| {
            runtime.tick = Duration::from_millis(2);
            runtime.window = Duration::from_millis(2);
        });
        fixture
            .audit
            .install(ROUTES.into_iter(), ["alpha", "beta"].into_iter());
        fixture.audit.start_summaries().unwrap();
        for _ in 0..ROUNDS {
            // These requests can only be in records after this point.
            let written = fixture.record_count();
            thread::scope(|scope| {
                for worker in 0..THREADS {
                    let audit = &fixture.audit;
                    scope.spawn(move || {
                        let model = if worker % 2 == 0 { "alpha" } else { "beta" };
                        for _ in 0..REQUESTS {
                            audit.observe(Some(0), model, 200, true, 3 * US);
                        }
                    });
                }
            });
            // Only the summary thread writes before shutdown, so it must have
            // closed a window in every round. Generous bound, not a latency claim.
            let deadline = Instant::now() + Duration::from_secs(30);
            while fixture.record_count() == written {
                assert!(Instant::now() < deadline, "no periodic summary");
                thread::sleep(Duration::from_millis(1));
            }
        }
        fixture.audit.shutdown("signal", 0);
        let records = fixture.records();
        let (stop, summaries) = records.split_last().unwrap();
        assert_eq!(stop.action.render(), "container_stop");
        let total = |key| summaries.iter().map(|r| number(r, key)).sum::<u64>();
        let requests = ROUNDS * THREADS * REQUESTS;
        assert_eq!(total("ok"), requests);
        assert_eq!(total("latency_us_total"), 3 * requests);
        assert!(fixture.audit.summaries.lock().unwrap().is_none(), "joined");
    }

    #[test]
    fn default_filters_export_service_records_but_not_exporter_records() {
        let fixture = fixture();
        let config = Config::default();
        let (producer, mut receiver) = handoff::channel(64 * 1024).unwrap();
        let (tap, control) = AuditTap::new(
            producer,
            config.include_actions,
            config.exclude_actions,
            Instant::now(),
        );
        local_audit::lock(&fixture.audit.ring)
            .unwrap()
            .set_subscriber(Box::new(tap));
        fixture.audit.container_start("cpu", "none").unwrap();
        for verb in verbs::ALL_VERBS {
            fixture
                .audit
                .append(vec![event(1, verb, 0, BTreeMap::new())])
                .unwrap();
        }
        fixture
            .audit
            .container_ready([("alpha", 0)].into_iter(), 8080)
            .unwrap();
        fixture.audit.observe(Some(0), "alpha", 200, true, US);
        fixture.audit.shutdown("signal", 0);
        let batch = receiver.begin_batch(100, 1).unwrap().unwrap();
        let exported: Vec<_> = batch
            .records
            .iter()
            .map(|r| local_audit::decode_record(&r.payload[8..]).unwrap())
            .collect();
        assert_eq!(
            actions(&exported),
            [
                "container_start",
                "model_load",
                "container_ready",
                "http_request_summary",
                "container_stop"
            ]
        );
        assert_eq!(control.rejected(), 0);
    }

    /// Runs `shutdown` on its own thread and returns how long it took.
    fn timed_shutdown(fixture: &Fixture) -> JoinHandle<Duration> {
        let audit = Arc::clone(&fixture.audit);
        thread::spawn(move || {
            let started = Instant::now();
            audit.shutdown("signal", 0);
            started.elapsed()
        })
    }

    const LONG_DRAIN: Duration = Duration::from_secs(60);

    #[test]
    fn drain_waits_for_the_stop_ordinal_without_holding_the_ring() {
        let fixture = fixture_with(&Config::default(), |r| r.drain = LONG_DRAIN);
        fixture.audit.container_start("cpu", "none").unwrap();
        // container_stop will be ordinal 2; ordinal 1 does not cover it.
        fixture.set_status(status("running", Some((LastResult::Pending, Some(1)))));
        let shutdown = timed_shutdown(&fixture);
        let deadline = Instant::now() + Duration::from_secs(10);
        // The worker appends its own event before it acknowledges a batch.
        loop {
            let mut ring = local_audit::lock(&fixture.audit.ring).unwrap();
            if ring.record_count() == 2 {
                ring.append(event(1, verbs::AUDIT_EXPORT_ATTEMPT, 0, BTreeMap::new()))
                    .unwrap();
                break;
            }
            drop(ring);
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(50));
        assert!(!shutdown.is_finished(), "ordinal 1 must not end the drain");
        let sent = LastResult::Success { tx_id: 9 };
        fixture.set_status(status("running", Some((sent, Some(2)))));
        assert!(shutdown.join().unwrap() < LONG_DRAIN / 2);
        assert_eq!(fixture.records()[1].action.render(), "container_stop");
    }

    #[test]
    fn drain_ends_at_once_when_the_stop_record_cannot_be_delivered() {
        let halted = LastResult::Halted(HaltReason::ProofFailure);
        for (include, exclude, state) in [
            (vec![], vec![], status("HALT: remote", None)),
            (vec![], vec![], status("retry: bootstrap", None)),
            // The transient phase of a halted worker's loop.
            (vec![], vec![], status("running", Some((halted, None)))),
            (vec!["model_load"], vec![], status("running", None)),
            (vec![], vec![CONTAINER_STOP], status("running", None)),
            (
                vec![CONTAINER_STOP],
                vec![CONTAINER_STOP],
                status("running", None),
            ),
        ] {
            let own = |list: Vec<&str>| list.into_iter().map(String::from).collect();
            let config = Config {
                include_actions: own(include),
                exclude_actions: own(exclude),
                ..Config::default()
            };
            let fixture = fixture_with(&config, |r| r.drain = LONG_DRAIN);
            let label = format!("{state:?}");
            fixture.set_status(state);
            let took = timed_shutdown(&fixture).join().unwrap();
            assert!(took < LONG_DRAIN / 2, "{label}");
            assert_eq!(actions(&fixture.records()), ["container_stop"]);
        }
    }

    #[test]
    fn drain_is_bounded_when_nothing_is_acknowledged() {
        let config = Config {
            include_actions: vec![CONTAINER_STOP.into()],
            ..Config::default()
        };
        let drain = Duration::from_millis(100);
        for phase in ["starting", "ready", "running"] {
            let fixture = fixture_with(&config, |r| r.drain = drain);
            fixture.set_status(status(phase, None));
            assert!(timed_shutdown(&fixture).join().unwrap() >= drain);
        }
        let production = Runtime::default();
        assert_eq!(production.drain, Duration::from_secs(5));
        assert_eq!(production.window, Duration::from_secs(60));
    }

    #[test]
    fn status_is_logged_once_per_settled_change() {
        let fixture = fixture();
        let running = |result| status("running", Some((result, None)));
        let halt = || LastResult::Halted(HaltReason::Unauthenticated);
        let mut log = StatusLog::default();
        for next in [
            status("starting", None), // seen once: never settled
            running(LastResult::Pending),
            running(LastResult::Pending),
            running(LastResult::Success { tx_id: 4 }),
            running(LastResult::Success { tx_id: 5 }), // same class, now settled
            running(LastResult::Success { tx_id: 6 }),
            // A halted worker flaps between these two on every loop.
            running(halt()),
            status("HALT: remote", Some((halt(), None))),
            running(halt()),
            status("HALT: remote", Some((halt(), None))),
            running(LastResult::Fatal(FatalReason::QueueInvariant)), // one poll
            running(halt()),
            running(halt()),
            running(LastResult::Retry { code: -5 }),
            status("retry: batch", Some((LastResult::Retry { code: -5 }, None))),
            running(halt()),
            running(halt()),
            // A new token started a session that halted between two polls.
            running(LastResult::Halted(HaltReason::ProofFailure)),
            running(LastResult::Halted(HaltReason::ProofFailure)),
        ] {
            fixture.set_status(next);
            fixture.audit.log_status(&mut log);
        }
        assert_eq!(
            *fixture.lines.lock().unwrap(),
            [
                "audit-export status: running",
                "audit-export status: running; success tx=5",
                "audit-export status: HALT: remote; Unauthenticated",
                "audit-export status: retry: batch; retry code=-5",
                "audit-export status: HALT: remote; Unauthenticated",
                "audit-export status: HALT: remote; ProofFailure",
            ]
        );
    }

    #[test]
    fn dropped_producer_ends_its_summary_thread_and_releases_the_log() {
        let fixture = fixture_with(&Config::default(), |r| r.tick = Duration::from_millis(1));
        fixture.audit.start_summaries().unwrap();
        let thread = fixture.audit.summaries.lock().unwrap().take().unwrap();
        let Fixture {
            _dir, path, audit, ..
        } = fixture;
        drop(audit);
        thread.join().unwrap();
        assert!(local_audit::open(&path).is_ok());
    }

    #[test]
    fn enabled_service_owns_the_log_exclusively_until_it_is_dropped() {
        let dir = tempfile::TempDir::new().unwrap();
        provision_unreachable_exporter(dir.path());
        let service = start_configured_at(dir.path()).unwrap().unwrap();
        let audit = http_audit_for(Some(&service)).unwrap().unwrap();
        audit.container_start("cpu", "none").unwrap();
        let refusal = start_configured_at(dir.path()).err().unwrap().to_string();
        assert!(refusal.contains("--management-console"), "{refusal}");
        // The producer shares ownership, so both must go.
        drop(service);
        assert!(start_configured_at(dir.path()).is_err());
        drop(audit);
        assert!(start_configured_at(dir.path()).unwrap().is_some());
    }
}
