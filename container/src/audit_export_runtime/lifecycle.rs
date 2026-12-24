// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Sole exporter thread ownership. Remote work never runs under the Ring lock.
//! Disabled construction returns before any resource setup. Ordinary transport
//! retries retain the same VerifiedWriter, including its uncertain-save floor.

use super::events::{RingEventSink, SharedRemoteState};
use super::local_audit::{self, SharedRing};
use super::session::{SessionError, SessionResources};
use super::tap::{AuditTap, TapControl};
use super::worker::{self, EventSink, LastResult, Status, Step, Worker};
use super::{config_surface, host_identity};
use smallaios_audit_export::config::Config;
use smallaios_audit_export::handoff;
use smallaios_audit_export::immudb::state::PersistedState;
use smallaios_audit_export::pipeline::{HaltReason, SelfAudit, SendOutcome};
use std::cell::Cell;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(super) struct RuntimeStatus {
    pub phase: &'static str,
    pub worker: Option<Status>,
}

/// Dropping joins the sole worker before its state ownership can be reused.
pub(super) struct Running {
    ring: SharedRing,
    config: Config,
    control: Arc<TapControl>,
    stop: Arc<AtomicBool>,
    updates: mpsc::SyncSender<Config>,
    thread: Option<JoinHandle<()>>,
    status: Arc<Mutex<RuntimeStatus>>,
    remote: SharedRemoteState,
}

impl Running {
    pub(super) fn start_if_enabled(
        config: &Config,
        data: &Path,
        ring: &SharedRing,
    ) -> io::Result<Option<Self>> {
        Self::start_with(config, data, ring, SessionResources::prepare_if_enabled)
    }

    /// `prepare` builds the resources of every session, the first and each
    /// replacement. Tests pass one that connects to a scripted server.
    fn start_with(
        config: &Config,
        data: &Path,
        ring: &SharedRing,
        mut prepare: impl FnMut(&Config, &Path) -> Result<Option<SessionResources>, SessionError>
            + Send
            + 'static,
    ) -> io::Result<Option<Self>> {
        if !config.enabled {
            return Ok(None);
        }
        config
            .validate()
            .map_err(|_| io::Error::other("invalid exporter configuration"))?;
        let remote = SharedRemoteState::new();
        let mut events = RingEventSink::new(Arc::clone(ring), remote.clone());
        // Capture before loading credentials. A rotation between preflight
        // and worker startup must still be detected after an auth halt.
        let initial_stamp = token_stamp(config);
        let config_file = config_surface::config_path(data);
        let mut resources = match prepare(config, &config_file) {
            Ok(Some(resources)) => resources,
            Ok(None) => return Err(io::Error::other("disabled exporter initialization")),
            Err(error) => {
                let event = if matches!(error, SessionError::Token(_)) {
                    SelfAudit::Halted(HaltReason::Unauthenticated)
                } else {
                    SelfAudit::AttemptRetry { code: -5 }
                };
                events.self_audit(event)?;
                return Err(io::Error::other(
                    "unsafe local exporter credentials/state ownership",
                ));
            }
        };
        if let Err(error) = resources.preflight_local(config) {
            events.client_failure(&error)?;
            return Err(io::Error::other(
                "unsafe local exporter state/trust configuration",
            ));
        }
        let host = host_identity::load_or_create(data)?;
        let (producer, receiver) = handoff::channel(config.buffer_bytes)
            .map_err(|_| io::Error::other("export reservoir allocation"))?;
        let clock = Instant::now();
        let (tap, control) = AuditTap::new(
            producer,
            config.include_actions.clone(),
            config.exclude_actions.clone(),
            clock,
        );
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(RuntimeStatus {
            phase: "starting",
            worker: None,
        }));
        let (updates, changes) = mpsc::sync_channel(1);
        // Worker cannot emit events until tap installation has succeeded.
        let (ready, begun) = mpsc::sync_channel(0);
        let thread_stop = Arc::clone(&stop);
        let thread_status = Arc::clone(&status);
        let thread_control = Arc::clone(&control);
        let thread_config = config.clone();
        let handle = thread::Builder::new()
            .name("audit-export".into())
            .spawn(move || {
                if begun.recv().is_err() {
                    return;
                }
                let worker = Worker::new(receiver, thread_config.to_pipeline_config(), host, 0);
                let context = ThreadContext {
                    stop: thread_stop,
                    status: thread_status,
                    control: thread_control,
                    changes,
                    clock,
                    config_file,
                    log_check: Cell::new(0),
                };
                if run(
                    worker,
                    thread_config,
                    Some(resources),
                    prepare,
                    HaltWatch::new(initial_stamp),
                    &context,
                    &mut events,
                )
                .is_err()
                {
                    context.control.stop();
                    context.ended();
                }
            })?;
        {
            let mut guard = local_audit::lock(ring)?;
            if let Some(previous) = guard.set_subscriber(Box::new(tap)) {
                // Never silently replace another owner of the local fan-out.
                guard.set_subscriber(previous);
                drop(guard);
                drop(ready);
                let _ = handle.join();
                return Err(io::Error::other("audit ring already has an exporter"));
            }
        }
        ready
            .send(())
            .map_err(|_| io::Error::other("exporter thread failed to start"))?;
        Ok(Some(Self {
            ring: Arc::clone(ring),
            config: config.clone(),
            control,
            stop,
            updates,
            thread: Some(handle),
            status,
            remote,
        }))
    }

    /// Capacity is immutable for an enabled lifetime (approved D20). Queued
    /// records and the writer survive scheduling-only updates. Session-affecting
    /// changes are authenticated again before any subsequent write.
    pub(super) fn reload(&mut self, config: &Config) -> io::Result<()> {
        if !config.enabled || config.buffer_bytes != self.config.buffer_bytes {
            return Err(io::Error::other("exporter lifecycle transition required"));
        }
        config
            .validate()
            .map_err(|_| io::Error::other("invalid exporter configuration"))?;
        let include = config.include_actions.clone();
        let exclude = config.exclude_actions.clone();
        local_audit::lock(&self.ring)?
            .subscriber_mut::<AuditTap>()
            .ok_or_else(|| io::Error::other("exporter tap missing"))?
            .set_filters(include, exclude);
        self.updates
            .send(config.clone())
            .map_err(|_| io::Error::other("exporter stopped"))?;
        self.config = config.clone();
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
        Ok(())
    }

    pub(super) fn status(&self) -> io::Result<RuntimeStatus> {
        self.status
            .lock()
            .map(|s| s.clone())
            .map_err(|_| io::Error::other("export status poisoned"))
    }

    /// Live status shared with the HTTP-mode producer. Never lock it while
    /// holding the ring guard.
    pub(super) fn status_handle(&self) -> Arc<Mutex<RuntimeStatus>> {
        Arc::clone(&self.status)
    }

    /// Stop dispatching, detach the tap and join the worker. An issued RPC may
    /// finish first. The transport ends each RPC and each handshake after two
    /// minutes (`transport::RPC_DEADLINE`), so a peer cannot block this join
    /// forever; the join stays so that state ownership is never reused early.
    pub(super) fn stop(&mut self) -> io::Result<()> {
        if self.thread.is_none() {
            return Ok(());
        }
        self.stop.store(true, Ordering::Release);
        self.control.stop();
        // Serialize with the last callback; only then can the old reservoir be
        // discarded. An issued RPC may finish, but cannot repopulate publication.
        let clear = self.remote.clear();
        let detach = local_audit::lock(&self.ring).map(|mut ring| {
            ring.remove_subscriber();
        });
        let joined = if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            thread
                .join()
                .map_err(|_| io::Error::other("exporter thread panicked"))
        } else {
            Ok(())
        };
        // Always join, even when a poisoned local component prevents cleanup.
        clear.and(detach).and(joined)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct ThreadContext {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<RuntimeStatus>>,
    control: Arc<TapControl>,
    changes: mpsc::Receiver<Config>,
    clock: Instant,
    config_file: PathBuf,
    /// When to look at the local log next.
    log_check: Cell<u64>,
}

impl ThreadContext {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    /// Publish a phase of the running session with the worker's own result.
    fn phase(&self, phase: &'static str, worker: &Worker) {
        self.publish(phase, worker.status().clone());
    }
    /// Publish why no session could be built. The worker takes no part in
    /// that: its own last result can be a halt that a new token has cleared.
    fn no_session(&self, phase: &'static str, worker: &Worker, result: LastResult) {
        self.publish(
            phase,
            Status {
                last_result: result,
                ..worker.status().clone()
            },
        );
    }
    fn publish(&self, phase: &'static str, worker: Status) {
        if let Ok(mut status) = self.status.lock() {
            status.phase = phase;
            status.worker = Some(worker);
        }
    }
    /// The exporter thread ends after a local failure. Only a fatal result of
    /// the worker explains that; an earlier halt or retry does not.
    fn ended(&self) {
        if let Ok(mut status) = self.status.lock() {
            status.phase = "HALT: local exporter integration failure";
            if let Some(worker) = &mut status.worker {
                if !matches!(worker.last_result, LastResult::Fatal(_)) {
                    worker.last_result = LastResult::Pending;
                }
            }
        }
    }
    fn update(&self) -> Option<Config> {
        self.changes.try_iter().last()
    }
    fn pause(&self, events: &RingEventSink) {
        // An idle exporter appends nothing, but its log still gets old.
        let now = self.now();
        if now >= self.log_check.get() {
            self.log_check.set(now.saturating_add(LOG_CHECK_MS));
            events.maintain();
        }
        thread::park_timeout(Duration::from_millis(10));
    }
}

/// How often the local log is checked while nothing is appended.
const LOG_CHECK_MS: u64 = if cfg!(test) { 20 } else { 60_000 };

/// How often a halted exporter looks at the token file.
const TOKEN_CHECK_MS: u64 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct TokenStamp(u64, u64, u64, i64, i64, i64, i64);
fn token_stamp(config: &Config) -> Option<TokenStamp> {
    // Metadata only, only when enabled. The actual loader still validates the
    // opened descriptor and exact bytes before any replacement session uses it.
    std::fs::symlink_metadata(&config.token_path).ok().map(|m| {
        TokenStamp(
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    })
}

/// What both loops of [`run`] do while export is halted.
struct HaltWatch {
    /// The token file that the current or last attempted session loaded.
    stamp: Option<TokenStamp>,
    next_check: u64,
    /// Last authentication halt record, for the per-minute reminder.
    reminded: Option<u64>,
}

impl HaltWatch {
    fn new(stamp: Option<TokenStamp>) -> Self {
        Self {
            stamp,
            next_check: 0,
            reminded: None,
        }
    }

    /// Returns true once per change of the token file, if a new token may
    /// clear a halt for `reason`: the caller then builds a new session, which
    /// authenticates the saved state again before it sends any record.
    ///
    /// `DecodeFailure` is included because immudb v1.11.0 forgets its login
    /// sessions when it restarts. It refuses the old token with gRPC status 2,
    /// or 13 once the same user has logged in again, and design D23 puts both
    /// in that class. Proof and rollback halts are
    /// evidence of tampering, which no credential may clear.
    fn token_replaced(
        &mut self,
        reason: &HaltReason,
        now: u64,
        config: &Config,
        events: &mut RingEventSink,
    ) -> io::Result<bool> {
        match reason {
            HaltReason::Unauthenticated => {
                self.reminded.get_or_insert(now);
                remind_auth(now, &mut self.reminded, events)?;
            }
            HaltReason::DecodeFailure => (),
            HaltReason::ProofFailure | HaltReason::RollbackSuspected => return Ok(false),
        }
        if now < self.next_check {
            return Ok(false);
        }
        self.next_check = now.saturating_add(TOKEN_CHECK_MS);
        let current = token_stamp(config);
        if current == self.stamp {
            return Ok(false);
        }
        self.stamp = current;
        self.reminded = None;
        Ok(true)
    }
}

fn session_changed(a: &Config, b: &Config) -> bool {
    a.endpoint != b.endpoint
        || a.fallback_endpoints != b.fallback_endpoints
        || a.auth_mode != b.auth_mode
        || a.token_path != b.token_path
        || a.state_path != b.state_path
        || a.database != b.database
        || a.require_pqc != b.require_pqc
        || a.trust_store_path != b.trust_store_path
        || a.server_pubkey_fingerprint != b.server_pubkey_fingerprint
        || a.state_signing_pubkey_fingerprint != b.state_signing_pubkey_fingerprint
}

fn run(
    mut worker: Worker,
    mut config: Config,
    mut resources: Option<SessionResources>,
    mut prepare: impl FnMut(&Config, &Path) -> Result<Option<SessionResources>, SessionError>,
    mut watch: HaltWatch,
    ctx: &ThreadContext,
    events: &mut RingEventSink,
) -> io::Result<()> {
    let mut initialized = false;
    let mut prior: Option<(Option<PersistedState>, u64)> = None;
    let mut bootstrap_backoff = 0u64;
    let mut next_bootstrap = 0u64;
    let mut halted: Option<HaltReason> = None;
    'bootstrap: while !ctx.stopped() {
        if let Some(next) = ctx.update() {
            config = next;
            worker
                .reconfigure(config.to_pipeline_config())
                .map_err(io::Error::other)?;
            resources = None;
            halted = None;
            next_bootstrap = 0;
            bootstrap_backoff = 0;
            watch.stamp = token_stamp(&config);
        }
        let now = ctx.now();
        worker
            .report_overflow(now, ctx.control.rejected(), events)
            .map_err(|_| io::Error::other("overflow audit failed"))?;
        if let Some(reason) = &halted {
            if watch.token_replaced(reason, now, &config, events)? {
                halted = None;
                resources = None;
            }
        }
        if halted.is_some() || now < next_bootstrap {
            ctx.pause(events);
            continue;
        }
        if resources.is_none() {
            match prepare(&config, &ctx.config_file) {
                Ok(Some(prepared)) => resources = Some(prepared),
                Ok(None) => return Err(io::Error::other("disabled worker configuration")),
                Err(error) => {
                    let reason = match error {
                        SessionError::Token(_) => HaltReason::Unauthenticated,
                        _ => HaltReason::DecodeFailure,
                    };
                    events.self_audit(SelfAudit::Halted(reason.clone()))?;
                    ctx.no_session(
                        "HALT: exporter preparation failed",
                        &worker,
                        LastResult::Halted(reason.clone()),
                    );
                    watch.reminded = Some(now);
                    halted = Some(reason);
                    continue;
                }
            }
        }
        let mut writer = match resources
            .as_mut()
            .expect("prepared resources")
            .open_writer()
        {
            Ok(writer) => writer,
            Err(error) => {
                events.client_failure(&error)?;
                let finished = ctx.now();
                match worker::classify(&error) {
                    SendOutcome::Retry { code } => {
                        bootstrap_backoff = if bootstrap_backoff == 0 {
                            config.backoff_initial_ms
                        } else {
                            bootstrap_backoff
                                .saturating_mul(2)
                                .min(config.backoff_cap_ms)
                        };
                        next_bootstrap = finished.saturating_add(bootstrap_backoff);
                        ctx.no_session("retry: bootstrap", &worker, LastResult::Retry { code });
                    }
                    SendOutcome::Halt(reason) => {
                        ctx.no_session(
                            "HALT: bootstrap verification",
                            &worker,
                            LastResult::Halted(reason.clone()),
                        );
                        watch.reminded = Some(finished);
                        halted = Some(reason);
                    }
                    SendOutcome::Success { .. } => unreachable!(),
                }
                continue;
            }
        };
        // Never accept a different disk anchor or forget a verified-but-unsaved
        // reply's freshness floor just because an operator reloads credentials.
        if let Some((anchor, floor)) = &prior {
            if writer.state() != anchor.as_ref() || writer.observed_tx_id() < *floor {
                events.self_audit(SelfAudit::Halted(HaltReason::RollbackSuspected))?;
                ctx.no_session(
                    "HALT: reload anchor/freshness mismatch",
                    &worker,
                    LastResult::Halted(HaltReason::RollbackSuspected),
                );
                halted = Some(HaltReason::RollbackSuspected);
                continue;
            }
        }
        if !initialized {
            worker
                .bind_initial_state(&writer)
                .map_err(|_| io::Error::other("bootstrap anchor bind"))?;
            if writer.state().is_none() {
                events.state_init(writer.observed_tx_id())?;
            }
            initialized = true;
        } else {
            worker
                .resume_after_reload(&writer)
                .map_err(|_| io::Error::other("reload anchor bind"))?;
        }
        ctx.phase("ready", &worker);
        let mut remote_halt = false;
        watch.reminded = None;
        loop {
            if ctx.stopped() {
                return Ok(());
            }
            if let Some(next) = ctx.update() {
                let restart = remote_halt || session_changed(&config, &next);
                worker
                    .reconfigure(next.to_pipeline_config())
                    .map_err(io::Error::other)?;
                config = next;
                if restart {
                    prior = Some((writer.state().cloned(), writer.observed_tx_id()));
                    drop(writer);
                    resources = None;
                    next_bootstrap = 0;
                    bootstrap_backoff = 0;
                    halted = None;
                    watch.stamp = token_stamp(&config);
                    continue 'bootstrap;
                }
            }
            let now = ctx.now();
            worker
                .report_overflow(now, ctx.control.rejected(), events)
                .map_err(|_| io::Error::other("overflow audit failed"))?;
            let step = worker.drive_once_with_clock(&mut writer, events, || {
                (ctx.now(), config_surface::timestamp_ns())
            });
            let now = ctx.now();
            ctx.phase("running", &worker);
            match step {
                Err(_) => return Err(io::Error::other("exporter worker failed")),
                Ok(Step::Halted(reason)) => {
                    remote_halt = true;
                    ctx.phase("HALT: remote", &worker);
                    // The halt itself already emitted its record.
                    if watch.token_replaced(&reason, now, &config, events)? {
                        prior = Some((writer.state().cloned(), writer.observed_tx_id()));
                        drop(writer);
                        resources = None;
                        halted = None;
                        next_bootstrap = 0;
                        continue 'bootstrap;
                    }
                }
                Ok(Step::Retry { .. }) => ctx.phase("retry: batch", &worker),
                Ok(Step::Sent { .. }) => {
                    bootstrap_backoff = 0;
                }
                Ok(Step::Idle) => (),
            }
            ctx.pause(events);
        }
    }
    Ok(())
}

fn remind_auth(now: u64, last: &mut Option<u64>, events: &mut RingEventSink) -> io::Result<()> {
    if last.is_some_and(|then| now.saturating_sub(then) >= 60_000) {
        events.self_audit(SelfAudit::Halted(HaltReason::Unauthenticated))?;
        *last = Some(now);
    }
    Ok(())
}

pub(super) fn render_status(status: &RuntimeStatus) -> String {
    match status.worker.as_ref().map(|s| &s.last_result) {
        Some(LastResult::Success { tx_id }) => format!("{}; success tx={tx_id}", status.phase),
        Some(LastResult::Retry { code }) => format!("{}; retry code={code}", status.phase),
        Some(LastResult::Halted(reason)) => format!("{}; {reason:?}", status.phase),
        Some(LastResult::Fatal(reason)) => format!("{}; {reason:?}", status.phase),
        _ => status.phase.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::config_surface::record;
    use super::super::session::tests::valid_trust;
    use super::super::transport::tests::{canned_unary_response, connect_harness};
    use super::super::transport::TlsGrpcTransport;
    use super::super::worker::tests::fixture_pin;
    use super::*;
    use smallaios_audit_export::immudb::client::method;
    use smallaios_audit_export::immudb::schema::ImmutableState;
    use smallaios_mgmt::audit::{fingerprint_hex, AuditAction, JsonValue};
    use smallaios_net::http2::frame::{flags, FrameHeader, FrameType};
    use smallaios_net::http2::{hpack, CONNECTION_PREFACE};
    use smallaios_tls_client::{harness, record as tls_record};
    use std::collections::VecDeque;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;

    fn missing_token_config(dir: &Path) -> Config {
        super::super::ensure_directory(dir).unwrap();
        Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            server_pubkey_fingerprint: "11".repeat(32),
            state_signing_pubkey_fingerprint: "22".repeat(32),
            trust_store_path: dir.join("unopened-trust").display().to_string(),
            token_path: dir.join("missing-token").display().to_string(),
            state_path: dir.join("unopened-state").display().to_string(),
            buffer_bytes: 1024 * 1024,
            ..Config::default()
        }
    }

    // Exercise the real shutdown method against a paused sole consumer,
    // without inventing a successful network bootstrap or credentials.
    fn parked_runtime(ring: &SharedRing) -> Running {
        let (producer, receiver) = handoff::channel(1024).unwrap();
        let (tap, control) = AuditTap::new(producer, vec![], vec![], Instant::now());
        local_audit::lock(ring)
            .unwrap()
            .set_subscriber(Box::new(tap));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let (updates, changes) = mpsc::sync_channel(1);
        let thread = thread::spawn(move || {
            let _receiver = receiver;
            let _changes = changes;
            while !thread_stop.load(Ordering::Acquire) {
                thread::park_timeout(Duration::from_millis(10));
            }
        });
        Running {
            ring: Arc::clone(ring),
            config: Config::default(),
            control,
            stop,
            updates,
            thread: Some(thread),
            status: Arc::new(Mutex::new(RuntimeStatus {
                phase: "test paused",
                worker: None,
            })),
            remote: SharedRemoteState::new(),
        }
    }

    #[test]
    fn missing_token_refuses_startup_before_thread_tap_or_identity() {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let config = missing_token_config(dir.path());
        assert!(Running::start_if_enabled(&config, dir.path(), &ring).is_err());
        assert!(!dir.path().join("system.toml").exists());
        assert!(!Path::new(&config.state_path).exists());
        assert!(!Path::new(&config.trust_store_path).exists());
        {
            let mut ring = local_audit::lock(&ring).unwrap();
            assert!(ring.subscriber_mut::<AuditTap>().is_none());
            assert_eq!(ring.record_count(), 1);
            assert_eq!(
                ring.latest().unwrap().action.render(),
                "audit_export_attempt"
            );
            assert_eq!(ring.latest().unwrap().code, -13);
        }
    }

    #[test]
    fn shutdown_detaches_joins_and_is_idempotent() {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let mut runtime = parked_runtime(&ring);
        runtime.stop().unwrap();
        assert!(runtime.thread.is_none());
        assert!(local_audit::lock(&ring)
            .unwrap()
            .remove_subscriber()
            .is_none());
        assert!(runtime.remote.snapshot().unwrap().is_none());
        // Idempotent stop must not detach a subsequently installed exporter.
        let (producer, _) = handoff::channel(1024).unwrap();
        let (tap, _) = AuditTap::new(producer, vec![], vec![], Instant::now());
        local_audit::lock(&ring)
            .unwrap()
            .set_subscriber(Box::new(tap));
        runtime.stop().unwrap();
        assert!(local_audit::lock(&ring)
            .unwrap()
            .remove_subscriber()
            .is_some());
    }

    #[test]
    fn poisoned_ring_shutdown_still_joins_the_sole_worker() {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let mut runtime = parked_runtime(&ring);
        let poison = Arc::clone(&ring);
        assert!(thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("injected ring poison");
        })
        .join()
        .is_err());
        assert!(runtime.stop().is_err());
        assert!(
            runtime.thread.is_none(),
            "failed cleanup must not detach a live worker"
        );
    }

    #[test]
    fn auth_reminder_is_once_per_full_minute() {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let mut events = RingEventSink::new(Arc::clone(&ring), SharedRemoteState::new());
        let mut last = Some(100);
        for now in [100, 60_099] {
            remind_auth(now, &mut last, &mut events).unwrap();
        }
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), 0);
        remind_auth(60_100, &mut last, &mut events).unwrap();
        remind_auth(60_100, &mut last, &mut events).unwrap();
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), 1);
        assert_eq!(
            local_audit::lock(&ring).unwrap().latest().unwrap().code,
            -13
        );
    }

    #[test]
    fn disabled_skips_validation_identity_queue_thread_tap_and_resources() {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let config = Config {
            enabled: false,
            endpoint: "invalid endpoint".into(),
            buffer_bytes: usize::MAX,
            token_path: "/must/not/open/token".into(),
            state_path: "/must/not/open/state".into(),
            trust_store_path: "/must/not/open/trust".into(),
            ..Config::default()
        };
        assert!(
            Running::start_if_enabled(&config, &dir.path().join("missing-data"), &ring)
                .unwrap()
                .is_none()
        );
        assert!(!dir.path().join("missing-data").exists());
        assert!(local_audit::lock(&ring)
            .unwrap()
            .remove_subscriber()
            .is_none());
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), 0);
    }

    #[test]
    fn scheduling_changes_do_not_replace_the_authenticated_session() {
        let config = Config::default();
        let mut next = config.clone();
        next.batch_size = 500;
        next.batch_interval_ms = 400;
        next.backoff_initial_ms = 500;
        next.backoff_cap_ms = 20_000;
        next.exclude_actions.push("another_action".into());
        assert!(!session_changed(&config, &next));
        next.token_path = "/different/token".into();
        assert!(session_changed(&config, &next));
    }

    /// Signed states of one real immudb database, in history order.
    const TX_1: &[u8] =
        include_bytes!("../../../audit-export/tests/proof_vectors/state_v1_w0001.bin");
    const TX_2: &[u8] =
        include_bytes!("../../../audit-export/tests/proof_vectors/state_v1_w0002.bin");
    const FORGED: &[u8] = include_bytes!(
        "../../../audit-export/tests/proof_vectors/state_v1_w0001_tampered_signature.bin"
    );

    fn persisted(fixture: &[u8]) -> PersistedState {
        let state = ImmutableState::decode(fixture).unwrap();
        let signature = state.signature.unwrap();
        PersistedState {
            db: state.db,
            tx_id: state.tx_id,
            tx_hash: state.tx_hash,
            public_key: signature.public_key,
            signature: signature.signature,
        }
    }

    /// One scripted answer of the server to one RPC.
    #[derive(Clone, Copy)]
    enum Reply {
        State(&'static [u8]),
        Status(&'static str),
        Close,
    }
    use Reply::{Close, State, Status as Refuse};

    #[derive(Clone, Debug, PartialEq)]
    struct Request {
        method: String,
        token: String,
        body: Vec<u8>,
    }

    /// A TLS 1.3 and HTTP/2 server that logs every RPC and answers it from a
    /// script. Without a script entry it refuses the login like a restarted
    /// immudb v1.11.0: gRPC status 2.
    struct Server {
        port: u16,
        script: Arc<Mutex<VecDeque<Reply>>>,
        requests: Arc<Mutex<Vec<Request>>>,
    }

    impl Server {
        fn start(script: &[Reply]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let server = Self {
                port: listener.local_addr().unwrap().port(),
                script: Arc::new(Mutex::new(script.iter().copied().collect())),
                requests: Arc::default(),
            };
            let (script, requests) = (Arc::clone(&server.script), Arc::clone(&server.requests));
            // One connection at a time, until the test process ends.
            thread::spawn(move || {
                for socket in listener.incoming() {
                    let _ = Self::serve(socket.unwrap(), &script, &requests);
                }
            });
            server
        }

        fn read_record(socket: &mut TcpStream) -> io::Result<Vec<u8>> {
            let mut record = vec![0; 5];
            socket.read_exact(&mut record)?;
            let length = usize::from(u16::from_be_bytes([record[3], record[4]]));
            record.resize(5 + length, 0);
            socket.read_exact(&mut record[5..])?;
            Ok(record)
        }

        fn serve(
            mut socket: TcpStream,
            script: &Mutex<VecDeque<Reply>>,
            requests: &Mutex<Vec<Request>>,
        ) -> io::Result<()> {
            let hello = Self::read_record(&mut socket)?;
            let mut tls = harness::server_respond(
                &hello,
                tls_record::CipherSuite::ChaCha20Poly1305Sha256,
                &harness::server_cert_ed25519(),
                harness::ServerFlightOptions::default(),
            );
            socket.write_all(&tls.records)?;
            tls.complete(&Self::read_record(&mut socket)?).unwrap();
            let mut inbound = Vec::new();
            let mut preface = CONNECTION_PREFACE.len();
            let mut request = None;
            loop {
                let (kind, plain) = tls
                    .open_app_record(&Self::read_record(&mut socket)?)
                    .unwrap();
                if kind != tls_record::ContentType::ApplicationData {
                    return Ok(()); // close_notify
                }
                inbound.extend(plain);
                if inbound.len() < preface {
                    continue;
                }
                inbound.drain(..preface);
                preface = 0;
                while inbound.len() >= 9 {
                    let header = FrameHeader::parse(&inbound[..9]).unwrap();
                    let end = 9 + header.length as usize;
                    if inbound.len() < end {
                        break;
                    }
                    let payload: Vec<u8> = inbound.drain(..end).skip(9).collect();
                    match header.frame_type {
                        FrameType::Headers => {
                            let headers = hpack::decode_block(&payload).unwrap();
                            let field = |name| {
                                let found = headers.iter().find(|h| h.name == name).unwrap();
                                found.value.clone()
                            };
                            request = Some(Request {
                                method: field(":path"),
                                token: field("authorization"),
                                body: Vec::new(),
                            });
                        }
                        FrameType::Data => {
                            request.as_mut().unwrap().body.extend(payload);
                            if header.flags & flags::END_STREAM == 0 {
                                continue;
                            }
                            requests.lock().unwrap().push(request.take().unwrap());
                            let reply = script.lock().unwrap().pop_front();
                            let (state, status) = match reply.unwrap_or(Refuse("2")) {
                                State(state) => (state, "0"),
                                Refuse(status) => (&[][..], status),
                                Close => return Ok(()),
                            };
                            let mut message = vec![0];
                            message.extend((state.len() as u32).to_be_bytes());
                            message.extend(state);
                            let reply = canned_unary_response(header.stream_id, &message, status);
                            socket.write_all(&tls.seal_app_record(&reply).unwrap())?;
                        }
                        _ => (),
                    }
                }
            }
        }
    }

    /// The production exporter thread, tap and worker on the scripted server.
    struct Exporter {
        directory: tempfile::TempDir,
        config: Config,
        ring: SharedRing,
        server: Server,
        runtime: Running,
        exported: Vec<String>,
    }

    impl Exporter {
        fn start(saved: &[u8], script: &[Reply]) -> Self {
            let directory = tempfile::TempDir::new().unwrap();
            let mut config = Config {
                database: "defaultdb".into(),
                state_signing_pubkey_fingerprint: fingerprint_hex(&fixture_pin()),
                batch_size: 2,
                batch_interval_ms: 100,
                backoff_initial_ms: 100,
                ..missing_token_config(directory.path())
            };
            valid_trust(&mut config);
            private_file(&config.state_path, &persisted(saved).encode());
            private_file(&config.token_path, b"old-token");
            let ring = Arc::new(Mutex::new(
                local_audit::open(&directory.path().join("audit/log.jsonl")).unwrap(),
            ));
            let server = Server::start(script);
            let port = server.port;
            let runtime = Running::start_with(&config, directory.path(), &ring, move |c, file| {
                let mut prepared = SessionResources::prepare_if_enabled(c, file)?;
                if let Some(resources) = &mut prepared {
                    resources.connect_with(move || {
                        Ok(TlsGrpcTransport::new(connect_harness(port)?, "localhost"))
                    });
                }
                Ok(prepared)
            })
            .unwrap()
            .unwrap();
            let mut exporter = Self {
                directory,
                config,
                ring,
                server,
                runtime,
                exported: Vec::new(),
            };
            exporter.append(3);
            exporter
        }

        fn append(&mut self, count: usize) {
            for _ in 0..count {
                let action = AuditAction::ConfigWrite {
                    path: format!("audit_export.record_{}", self.exported.len()),
                };
                let mut ring = local_audit::lock(&self.ring).unwrap();
                ring.append(record(
                    7,
                    "root:lifecycle@tty".into(),
                    action,
                    JsonValue::Null,
                    JsonValue::Null,
                    0,
                ))
                .unwrap();
                self.exported.push(ring.latest().unwrap().to_jsonl());
            }
        }

        /// Make any used log old enough to rotate at the next check.
        fn rotate_by_age(&self) {
            let mut ring = local_audit::lock(&self.ring).unwrap();
            ring.flusher_mut().files().unwrap().policy.rotate_age_hours = 0;
        }

        fn wait_for(&self, done: impl Fn() -> bool) {
            let started = Instant::now();
            while !done() {
                assert!(started.elapsed() < Duration::from_secs(20), "timed out");
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// Replace the token like the operator guide: an atomic rename.
        fn replace_token(&self) {
            let staged = self.directory.path().join("token.new");
            private_file(&staged, b"new-token");
            fs::rename(&staged, &self.config.token_path).unwrap();
        }

        fn requests(&self) -> Vec<Request> {
            self.server.requests.lock().unwrap().clone()
        }

        /// `(method, token)` of every RPC after the first `skip`.
        fn calls(&self, skip: usize) -> Vec<(String, String)> {
            let calls = self.requests().into_iter().skip(skip);
            calls.map(|r| (r.method, r.token)).collect()
        }

        /// Exporter events with a failure code, oldest first.
        fn failures(&self) -> Vec<(String, i64)> {
            let log = fs::read_to_string(self.directory.path().join("audit/log.jsonl")).unwrap();
            log.lines()
                .map(|line| {
                    use smallaios_mgmt::surface_zenoh::json;
                    let row = json::decode(line.as_bytes()).unwrap();
                    let action = row.get("action").and_then(json::JsonValue::as_str);
                    let code = row.get("code").and_then(json::JsonValue::as_int);
                    (action.unwrap().to_owned(), code.unwrap())
                })
                .filter(|(_, code)| *code != 0)
                .collect()
        }

        /// Wait until the exporter has halted `count` times.
        fn wait_halted(&self, verb: &str, count: usize) {
            let started = Instant::now();
            loop {
                let failures = self.failures();
                if failures.iter().filter(|(action, _)| action == verb).count() == count
                    && self.runtime.status().unwrap().phase.starts_with("HALT")
                {
                    return;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "{verb} x{count}: {failures:?} {:?}",
                    self.runtime.status()
                );
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// Wait until the console and the container log show this status.
        fn wait_status(&self, expected: &str) {
            let started = Instant::now();
            loop {
                let shown = render_status(&self.runtime.status().unwrap());
                if shown == expected {
                    return;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "expected {expected:?}, shown {shown:?}"
                );
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// The exporter stays halted for at least two token checks.
        fn assert_no_attempt(&self) {
            let before = (self.requests(), self.failures());
            thread::sleep(Duration::from_millis(2 * TOKEN_CHECK_MS + 300));
            assert_eq!((self.requests(), self.failures()), before);
        }

        /// This write carries exactly the records `range`, oldest first.
        fn assert_batch(&self, request: &Request, range: std::ops::Range<usize>) {
            assert_eq!(request.method, method::VERIFIABLE_SET);
            let positions: Vec<_> = self
                .exported
                .iter()
                .map(|line| {
                    let mut windows = request.body.windows(line.len());
                    windows.position(|window| window == line.as_bytes())
                })
                .collect();
            for (index, position) in positions.iter().enumerate() {
                assert_eq!(position.is_some(), range.contains(&index), "{positions:?}");
            }
            assert!(positions[range].is_sorted());
        }
    }

    fn private_file(path: impl AsRef<Path>, body: &[u8]) {
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn call(method: &str, token: &str) -> (String, String) {
        (method.into(), format!("Bearer {token}"))
    }

    const DECODE_FAILURE: &str = "audit_export_decode_failure";

    #[test]
    fn new_token_resumes_a_refused_login_during_bootstrap_with_the_queue() {
        let mut exporter = Exporter::start(TX_1, &[Refuse("2"), State(TX_1)]);
        exporter.wait_halted(DECODE_FAILURE, 1);
        exporter.append(1);
        exporter.assert_no_attempt(); // same token
        assert_eq!(
            exporter.calls(0),
            [call(method::CURRENT_STATE, "old-token")]
        );
        exporter.replace_token();
        // The saved state is authenticated before the first pending batch. The
        // server then refuses the new login as well, which halts again.
        exporter.wait_halted(DECODE_FAILURE, 2);
        assert_eq!(
            exporter.calls(1),
            [
                call(method::CURRENT_STATE, "new-token"),
                call(method::VERIFIABLE_SET, "new-token"),
            ]
        );
        exporter.assert_batch(&exporter.requests()[2], 0..2);
        exporter.assert_no_attempt();
        // Decode-class halts have no reminders and no other event.
        assert_eq!(
            exporter.failures(),
            [(DECODE_FAILURE.into(), -74), (DECODE_FAILURE.into(), -74)]
        );
    }

    #[test]
    fn new_token_resumes_a_refused_login_while_running_with_the_same_batch() {
        // The restart itself: the connection is lost, then the login.
        let script = [State(TX_1), Close, Refuse("2"), State(TX_1)];
        let mut exporter = Exporter::start(TX_1, &script);
        exporter.wait_halted(DECODE_FAILURE, 1);
        exporter.append(1);
        exporter.assert_no_attempt(); // same token
        let before = exporter.requests();
        assert_eq!(
            exporter.calls(0),
            [
                call(method::CURRENT_STATE, "old-token"),
                call(method::VERIFIABLE_SET, "old-token"),
                call(method::CURRENT_STATE, "old-token"),
            ]
        );
        exporter.assert_batch(&before[1], 0..2);
        exporter.replace_token();
        exporter.wait_halted(DECODE_FAILURE, 2);
        assert_eq!(
            exporter.calls(before.len()),
            [
                call(method::CURRENT_STATE, "new-token"),
                call(method::VERIFIABLE_SET, "new-token"),
            ]
        );
        // Same keys, values and proof baseline as the interrupted write.
        assert_eq!(exporter.requests()[4].body, before[1].body);
        exporter.assert_no_attempt();
    }

    #[test]
    fn rotation_during_an_unfinished_write_keeps_its_batch_and_the_queue() {
        let script = [State(TX_1), Close, Refuse("2"), State(TX_1)];
        let mut exporter = Exporter::start(TX_1, &script);
        exporter.wait_halted(DECODE_FAILURE, 1);
        let before = exporter.requests();
        exporter.rotate_by_age();
        let archive = exporter.directory.path().join("audit/log.1.jsonl");
        exporter.wait_for(|| archive.exists());
        exporter.append(1);
        exporter.replace_token();
        // The repeated write has the keys and values from before the rotation.
        exporter.wait_for(|| exporter.requests().len() == before.len() + 2);
        let requests = exporter.requests();
        assert_eq!(requests.last().unwrap().body, before[1].body);
        exporter.assert_batch(requests.last().unwrap(), 0..2);
    }

    #[test]
    fn idle_exporter_rotates_an_old_log_without_an_append() {
        let exporter = Exporter::start(TX_1, &[]);
        exporter.wait_halted(DECODE_FAILURE, 1);
        let count = local_audit::lock(&exporter.ring).unwrap().record_count();
        exporter.rotate_by_age();
        let archive = exporter.directory.path().join("audit/log.1.jsonl");
        exporter.wait_for(|| archive.exists());
        // Once: the new log holds nothing but its rotation record.
        thread::sleep(Duration::from_millis(10 * LOG_CHECK_MS));
        let ring = local_audit::lock(&exporter.ring).unwrap();
        assert_eq!(ring.record_count(), count + 1);
        assert_eq!(ring.latest().unwrap().action.render(), "audit_log_rotated");
    }

    #[test]
    fn resumed_session_rejects_a_server_behind_the_saved_state() {
        let script = [State(TX_2), Refuse("13"), State(TX_1)];
        let exporter = Exporter::start(TX_2, &script);
        exporter.wait_halted(DECODE_FAILURE, 1);
        exporter.replace_token();
        exporter.wait_halted("audit_export_rollback_suspected", 1);
        // Not the reason of the halt that the new token cleared.
        exporter.wait_status("HALT: bootstrap verification; RollbackSuspected");
        // No record reaches the server that lost history.
        assert_eq!(
            exporter.calls(2),
            [call(method::CURRENT_STATE, "new-token")]
        );
    }

    #[test]
    fn failed_resume_shows_its_own_result_instead_of_the_cleared_halt() {
        type Break = fn(&Exporter);
        let cases: [(&str, &[Reply], Break); 5] = [
            (
                "HALT: bootstrap verification; ProofFailure",
                &[State(FORGED)],
                Exporter::replace_token,
            ),
            (
                "retry: bootstrap; retry code=14",
                &[Refuse("14"); 8],
                Exporter::replace_token,
            ),
            (
                "HALT: exporter preparation failed; Unauthenticated",
                &[],
                |exporter| {
                    let public = fs::Permissions::from_mode(0o644);
                    fs::set_permissions(&exporter.config.token_path, public).unwrap();
                },
            ),
            (
                "HALT: reload anchor/freshness mismatch; RollbackSuspected",
                &[State(TX_2)],
                |exporter| {
                    fs::write(&exporter.config.state_path, persisted(TX_2).encode()).unwrap();
                    exporter.replace_token();
                },
            ),
            // The refused login cannot be recorded: the exporter ends.
            (
                "HALT: local exporter integration failure",
                &[],
                |exporter| {
                    let ring = Arc::clone(&exporter.ring);
                    let poison = thread::spawn(move || {
                        let _guard = ring.lock().unwrap();
                        panic!("injected ring poison");
                    });
                    assert!(poison.join().is_err());
                    exporter.replace_token();
                },
            ),
        ];
        thread::scope(|scope| {
            for (expected, replies, change) in cases {
                scope.spawn(move || {
                    let script = [&[State(TX_1), Refuse("2")], replies].concat();
                    let exporter = Exporter::start(TX_1, &script);
                    exporter.wait_status("HALT: remote; DecodeFailure");
                    change(&exporter);
                    exporter.wait_status(expected);
                });
            }
        });
    }

    #[test]
    fn new_token_never_clears_a_proof_or_rollback_halt() {
        let proof = "audit_export_proof_failure";
        let rollback = "audit_export_rollback_suspected";
        let cases: [(&str, &[u8], &[Reply]); 4] = [
            // Refused by the bootstrap loop.
            (proof, TX_1, &[State(FORGED)]),
            (rollback, TX_2, &[State(TX_1)]),
            // Refused by the running loop, on the connection after a lost one.
            (proof, TX_1, &[State(TX_1), Close, State(FORGED)]),
            (rollback, TX_2, &[State(TX_2), Close, State(TX_1)]),
        ];
        thread::scope(|scope| {
            for (verb, saved, script) in cases {
                scope.spawn(move || {
                    let exporter = Exporter::start(saved, script);
                    exporter.wait_halted(verb, 1);
                    exporter.replace_token();
                    exporter.assert_no_attempt();
                    assert_eq!(exporter.requests().len(), script.len());
                });
            }
        });
    }

    #[test]
    fn halt_watch_reacts_once_per_change_and_reminds_only_about_authentication() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = missing_token_config(dir.path());
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let mut events = RingEventSink::new(Arc::clone(&ring), SharedRemoteState::new());
        for (reason, clears, reminders) in [
            (HaltReason::Unauthenticated, true, 2),
            (HaltReason::DecodeFailure, true, 0),
            (HaltReason::ProofFailure, false, 0),
            (HaltReason::RollbackSuspected, false, 0),
        ] {
            private_file(&config.token_path, b"old");
            let before = local_audit::lock(&ring).unwrap().record_count();
            let mut watch = HaltWatch::new(token_stamp(&config));
            let mut replaced = |now| {
                watch
                    .token_replaced(&reason, now, &config, &mut events)
                    .unwrap()
            };
            for now in [0, 500, 59_999, 60_000, 119_999, 120_000] {
                assert!(!replaced(now), "{reason:?}: unchanged token");
            }
            private_file(&config.token_path, b"replacement");
            assert!(!replaced(120_998), "{reason:?}: one check per second");
            assert_eq!(replaced(120_999), clears, "{reason:?}");
            assert!(!replaced(200_000), "{reason:?}: once per change");
            let after = local_audit::lock(&ring).unwrap().record_count();
            assert_eq!(after - before, reminders, "{reason:?}");
        }
    }
}
