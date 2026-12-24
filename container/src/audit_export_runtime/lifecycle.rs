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
        let mut resources = match SessionResources::prepare_if_enabled(config, &config_file) {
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
                };
                if run(
                    worker,
                    thread_config,
                    Some(resources),
                    initial_stamp,
                    &context,
                    &mut events,
                )
                .is_err()
                {
                    context.control.stop();
                    context.phase("HALT: local exporter integration failure", None);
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
}

impl ThreadContext {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn phase(&self, phase: &'static str, worker: Option<&Worker>) {
        if let Ok(mut status) = self.status.lock() {
            status.phase = phase;
            if let Some(worker) = worker {
                status.worker = Some(worker.status().clone());
            }
        }
    }
    fn update(&self) -> Option<Config> {
        self.changes.try_iter().last()
    }
    fn pause(&self) {
        thread::park_timeout(Duration::from_millis(10));
    }
}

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
    initial_stamp: Option<TokenStamp>,
    ctx: &ThreadContext,
    events: &mut RingEventSink,
) -> io::Result<()> {
    let mut initialized = false;
    let mut prior: Option<(Option<PersistedState>, u64)> = None;
    let mut bootstrap_backoff = 0u64;
    let mut next_bootstrap = 0u64;
    let mut auth_reminder = None;
    let mut halted: Option<HaltReason> = None;
    let mut stamp = initial_stamp;
    let mut token_check = 0u64;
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
            stamp = token_stamp(&config);
        }
        let now = ctx.now();
        worker
            .report_overflow(now, ctx.control.rejected(), events)
            .map_err(|_| io::Error::other("overflow audit failed"))?;
        if halted == Some(HaltReason::Unauthenticated) {
            remind_auth(now, &mut auth_reminder, events)?;
            if now >= token_check {
                token_check = now.saturating_add(1000);
                let current = token_stamp(&config);
                if current != stamp {
                    stamp = current;
                    halted = None;
                    resources = None;
                }
            }
        }
        if halted.is_some() || now < next_bootstrap {
            ctx.pause();
            continue;
        }
        if resources.is_none() {
            match SessionResources::prepare_if_enabled(&config, &ctx.config_file) {
                Ok(Some(prepared)) => resources = Some(prepared),
                Ok(None) => return Err(io::Error::other("disabled worker configuration")),
                Err(error) => {
                    let reason = match error {
                        SessionError::Token(_) => HaltReason::Unauthenticated,
                        _ => HaltReason::DecodeFailure,
                    };
                    events.self_audit(SelfAudit::Halted(reason.clone()))?;
                    ctx.phase("HALT: exporter preparation failed", Some(&worker));
                    auth_reminder = Some(now);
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
                    SendOutcome::Retry { .. } => {
                        bootstrap_backoff = if bootstrap_backoff == 0 {
                            config.backoff_initial_ms
                        } else {
                            bootstrap_backoff
                                .saturating_mul(2)
                                .min(config.backoff_cap_ms)
                        };
                        next_bootstrap = finished.saturating_add(bootstrap_backoff);
                        ctx.phase("retry: bootstrap", Some(&worker));
                    }
                    SendOutcome::Halt(reason) => {
                        ctx.phase("HALT: bootstrap verification", Some(&worker));
                        auth_reminder = Some(finished);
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
                ctx.phase("HALT: reload anchor/freshness mismatch", Some(&worker));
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
        ctx.phase("ready", Some(&worker));
        let mut remote_halt = false;
        auth_reminder = None;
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
                    stamp = token_stamp(&config);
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
            ctx.phase("running", Some(&worker));
            match step {
                Err(_) => return Err(io::Error::other("exporter worker failed")),
                Ok(Step::Halted(reason)) => {
                    remote_halt = true;
                    ctx.phase("HALT: remote", Some(&worker));
                    if reason == HaltReason::Unauthenticated {
                        // The first halt already emitted its attempt record.
                        if auth_reminder.is_none() {
                            auth_reminder = Some(now);
                        }
                        remind_auth(now, &mut auth_reminder, events)?;
                        if now >= token_check {
                            token_check = now.saturating_add(1000);
                            let current = token_stamp(&config);
                            if current != stamp {
                                stamp = current;
                                prior = Some((writer.state().cloned(), writer.observed_tx_id()));
                                drop(writer);
                                resources = None;
                                halted = None;
                                next_bootstrap = 0;
                                continue 'bootstrap;
                            }
                        }
                    }
                }
                Ok(Step::Retry { .. }) => ctx.phase("retry: batch", Some(&worker)),
                Ok(Step::Sent { .. }) => {
                    bootstrap_backoff = 0;
                }
                Ok(Step::Idle) => (),
            }
            ctx.pause();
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
    use super::*;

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
}
