// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Opt-in, standalone authenticated management console. HTTP startup is not
//! involved. Command authority comes only from a live session-table lookup;
//! login banners and caller-supplied role strings never authorize commands.

mod shadow_file;
mod tty;

use shadow_file::ShadowFile;
use smallaios_auth::atomic_write::AtomicWriter;
use smallaios_auth::console_login::{
    decide_boot, first_boot_setup, run_login_round, run_logout, BootDecision, ConsoleSink,
    ConsoleSource, LineOptions, LockoutMap, LockoutSource, LoginOutcome, ReadError, SHADOW_PATH,
};
use smallaios_auth::role::Role;
use smallaios_auth::shadow::{serialize_file, ShadowEntry, FLAG_MUST_CHANGE_PASSWORD};
use smallaios_kernel::auth::{IdlePolicy, Role as KernelRole, Session, SessionId, SessionTable};
use smallaios_security::argon2id::{
    argon2id_format_phc, argon2id_hash, argon2id_verify, Argon2idParams,
};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Opaque command authority, constructed only after checking the live table,
/// role-specific idle deadline and forced-password-change gate.
#[derive(Debug)]
pub(crate) struct AuthenticatedIdentity {
    username: String,
    role: Role,
    session_id: SessionId,
}

impl AuthenticatedIdentity {
    pub(crate) fn username(&self) -> &str {
        &self.username
    }
    pub(crate) fn role(&self) -> Role {
        self.role
    }
    pub(crate) fn session_id(&self) -> SessionId {
        self.session_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandOutcome {
    Continue,
    Logout,
}

/// Audit data only, not a capability accepted for command dispatch.
#[derive(Debug)]
pub(crate) struct SessionEvent<'a> {
    pub action: &'static str,
    pub username: &'a str,
    pub role: Role,
    pub session_id: SessionId,
}

pub(crate) trait CommandHandler {
    /// Validation refusals should be printed and return Continue. An error
    /// means command processing cannot safely continue: revoke and terminate.
    fn handle(
        &mut self,
        identity: &AuthenticatedIdentity,
        command: &str,
        output: &mut dyn ConsoleSink,
    ) -> Result<CommandOutcome, &'static str>;

    /// Failure is fatal to the console; unaudited sessions must not authorize
    /// further management commands. Logout has already revoked the session.
    fn session_event(&mut self, event: SessionEvent<'_>) -> Result<(), &'static str>;
}

trait InteractiveSource: ConsoleSource {
    fn read_active(
        &mut self,
        dst: &mut Vec<u8>,
        options: LineOptions,
        activity: &mut dyn FnMut(bool) -> Result<(), ReadError>,
    ) -> Result<usize, ReadError>;
    fn is_closed(&self) -> bool;
}

impl InteractiveSource for tty::TtySource {
    fn read_active(
        &mut self,
        dst: &mut Vec<u8>,
        options: LineOptions,
        activity: &mut dyn FnMut(bool) -> Result<(), ReadError>,
    ) -> Result<usize, ReadError> {
        self.read_line_with_activity(dst, options, activity)
    }
    fn is_closed(&self) -> bool {
        self.is_closed()
    }
}

trait Clock {
    fn now(&self) -> u64;
    fn sleep(&self, duration: Duration);
}

struct MonotonicClock {
    epoch: u64,
    started: Instant,
}
impl MonotonicClock {
    fn new() -> io::Result<Self> {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| io::Error::other("system time predates UNIX epoch"))?
            .as_secs();
        Ok(Self {
            epoch,
            started: Instant::now(),
        })
    }
}
impl Clock for MonotonicClock {
    fn now(&self) -> u64 {
        self.epoch.saturating_add(self.started.elapsed().as_secs())
    }
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

fn random_salt() -> io::Result<[u8; 16]> {
    let mut bytes = Vec::with_capacity(16);
    // The host OS CSPRNG is mandatory. No timestamp/PRNG fallback is allowed.
    File::open("/dev/urandom")?
        .take(16)
        .read_to_end(&mut bytes)?;
    bytes
        .try_into()
        .map_err(|_| io::Error::other("short read from the system random source"))
}

fn runtime_params() -> io::Result<Argon2idParams> {
    #[cfg(target_os = "linux")]
    let available = {
        // SAFETY: sysconf accepts these constant selectors and no pointers.
        let pages = unsafe { libc::sysconf(libc::_SC_AVPHYS_PAGES) };
        // SAFETY: same scalar-only sysconf contract.
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if pages <= 0 || page_size <= 0 {
            return Err(io::Error::other("cannot determine available RAM"));
        }
        let host = (pages as u64).saturating_mul(page_size as u64);
        // cgroup-v2 limits constrain the container even when sysconf reports
        // host memory. Missing v2 files mean no additional v2 bound is known.
        match (
            std::fs::read_to_string("/sys/fs/cgroup/memory.max"),
            std::fs::read_to_string("/sys/fs/cgroup/memory.current"),
        ) {
            (Ok(max), Ok(current)) => {
                match (max.trim().parse::<u64>(), current.trim().parse::<u64>()) {
                    (Ok(max), Ok(current)) => host.min(max.saturating_sub(current)),
                    _ => host,
                }
            }
            _ => host,
        }
    };
    #[cfg(target_os = "macos")]
    let available = {
        let mut bytes: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: the fixed NUL-terminated name and writable u64/size buffers
        // are live; no new value is supplied and sysctlbyname retains none.
        let result = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut bytes as *mut u64).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 || size != std::mem::size_of::<u64>() {
            return Err(io::Error::last_os_error());
        }
        bytes
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(io::Error::other(
        "RAM tier detection unsupported on this host",
    ));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Ok(smallaios_auth::tier::select_tier(available))
}

/// Enter the real TTY login lifecycle using the canonical shadow path.
/// No file or network access occurs before TTY validation succeeds.
pub(crate) fn run<H: CommandHandler>(handler: &mut H) -> io::Result<()> {
    let (mut source, mut output) = tty::open()?;
    let clock = MonotonicClock::new()?;
    let params = runtime_params()?;
    let store = ShadowFile::open(Path::new(SHADOW_PATH))?;
    store.cleanup()?;
    let raw = store.read()?;
    let mut users = bootstrap(
        &mut source,
        &mut output,
        &store,
        store.path_str()?,
        raw.as_deref(),
        params,
        random_salt()?,
        clock.now(),
    )?;
    validate_users(&users)?;
    let salt = random_salt()?;
    // Unknown users are checked against this hash so that they cost as much as
    // known ones. Nobody knows its password: it is random and never kept.
    let dummy_phc = password_hash(&random_salt()?, &salt, params);
    let mut table = SessionTable::new();
    run_loop(
        &mut source,
        &mut output,
        &store,
        store.path_str()?,
        &mut users,
        &mut table,
        handler,
        &clock,
        params,
        &dummy_phc,
        IdlePolicy::defaults(),
    )
}

#[allow(clippy::too_many_arguments)]
fn bootstrap<S: ConsoleSource, K: ConsoleSink, W: AtomicWriter>(
    source: &mut S,
    output: &mut K,
    writer: &W,
    path: &str,
    raw: Option<&[u8]>,
    params: Argon2idParams,
    salt: [u8; 16],
    now: u64,
) -> io::Result<Vec<ShadowEntry>> {
    match decide_boot(raw) {
        BootDecision::FirstBoot => first_boot_setup(source, output, writer, path, params, &salt, now)
            .map(|entry| vec![entry]).map_err(|e| io::Error::other(e.to_string())),
        BootDecision::SteadyState(users) => Ok(users),
        BootDecision::CorruptShadow(error) => Err(io::Error::other(format!("corrupt shadow: {error}; use the documented physical-presence recovery flow; shadow was not overwritten"))),
    }
}

fn validate_users(users: &[ShadowEntry]) -> io::Result<()> {
    // Only well-formedness matters below, so the probe is random and the result
    // of the comparison is ignored.
    let probe = random_salt()?;
    for (index, user) in users.iter().enumerate() {
        if user.username.len() > smallaios_kernel::auth::MAX_USERNAME_LEN
            || user.username.bytes().any(|b| b.is_ascii_control())
            || users[..index]
                .iter()
                .any(|old| old.username == user.username)
        {
            return Err(io::Error::other(
                "corrupt shadow: duplicate or unsafe username",
            ));
        }
        // The shadow parser checks PHC shape only. The real Argon2 parser
        // rejects invalid versions, parameters and encodings before login.
        argon2id_verify(&probe, &user.phc)
            .map_err(|_| io::Error::other("corrupt shadow: malformed Argon2id PHC"))?;
    }
    Ok(())
}

fn role_from_kernel(role: KernelRole) -> Role {
    match role {
        KernelRole::Root => Role::Root,
        KernelRole::Operator => Role::Operator,
        KernelRole::Viewer => Role::Viewer,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionGate {
    Stale,
    Expired,
    MustChange,
}

fn live_session(
    table: &SessionTable,
    id: SessionId,
    now: u64,
    policy: IdlePolicy,
) -> Result<Session, SessionGate> {
    let session = *table.lookup(id).map_err(|_| SessionGate::Stale)?;
    if now.saturating_sub(session.last_activity_unix_time) >= policy.for_role(session.role) {
        return Err(SessionGate::Expired);
    }
    Ok(session)
}

fn command_identity(
    table: &SessionTable,
    id: SessionId,
    now: u64,
    policy: IdlePolicy,
) -> Result<AuthenticatedIdentity, SessionGate> {
    let session = live_session(table, id, now, policy)?;
    if session.must_change_password {
        return Err(SessionGate::MustChange);
    }
    let username = std::str::from_utf8(session.username_bytes())
        .map_err(|_| SessionGate::Stale)?
        .to_owned();
    Ok(AuthenticatedIdentity {
        username,
        role: role_from_kernel(session.role),
        session_id: id,
    })
}

fn bind_shadow_account(
    table: &mut SessionTable,
    id: SessionId,
    users: &[ShadowEntry],
    now: u64,
) -> io::Result<usize> {
    let session = table
        .lookup_mut(id)
        .map_err(|_| io::Error::other("new session missing"))?;
    let index = users
        .iter()
        .position(|user| user.username.as_bytes() == session.username_bytes())
        .ok_or_else(|| io::Error::other("authenticated account missing"))?;
    session.user_id =
        u32::try_from(index).map_err(|_| io::Error::other("too many shadow accounts"))?;
    session.last_activity_unix_time = now;
    Ok(index)
}

/// Test-only access still passes through a real allocated session and the
/// same live-generation, idle and password-change checks as dispatch.
#[cfg(test)]
pub(crate) fn authenticated_test_identity(username: &str, role: Role) -> AuthenticatedIdentity {
    let mut table = SessionTable::new();
    let kernel_role = match role {
        Role::Root => KernelRole::Root,
        Role::Operator => KernelRole::Operator,
        Role::Viewer => KernelRole::Viewer,
    };
    let id = table
        .acquire(Session::new(0, username.as_bytes(), kernel_role, 100, false).unwrap())
        .unwrap();
    command_identity(&table, id, 100, IdlePolicy::defaults()).unwrap()
}

fn emit_event<H: CommandHandler>(
    handler: &mut H,
    action: &'static str,
    id: SessionId,
    session: Session,
) -> io::Result<()> {
    let username = std::str::from_utf8(session.username_bytes())
        .map_err(|_| io::Error::other("invalid session username"))?;
    handler
        .session_event(SessionEvent {
            action,
            username,
            role: role_from_kernel(session.role),
            session_id: id,
        })
        .map_err(io::Error::other)
}

fn logout<H: CommandHandler, K: ConsoleSink>(
    table: &mut SessionTable,
    id: SessionId,
    output: &mut K,
    handler: &mut H,
    action: &'static str,
) -> io::Result<CommandOutcome> {
    let old = table.lookup(id).copied().ok();
    run_logout(table, id, output);
    if let Some(old) = old {
        emit_event(handler, action, id, old)?;
    }
    Ok(CommandOutcome::Logout)
}

fn print(output: &mut impl ConsoleSink, text: &str) -> io::Result<()> {
    output.print(text).map_err(io::Error::other)
}

struct CheckedSink<'a, K> {
    inner: &'a mut K,
    failed: bool,
}
impl<K: ConsoleSink> ConsoleSink for CheckedSink<'_, K> {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let result = self.inner.write_bytes(bytes);
        self.failed |= result.is_err();
        result
    }
}

#[derive(Debug)]
enum ActiveReadError {
    Gate(SessionGate),
    Input(ReadError),
}

#[allow(clippy::too_many_arguments)]
fn read_active<S: InteractiveSource, C: Clock>(
    source: &mut S,
    dst: &mut Vec<u8>,
    options: LineOptions,
    table: &mut SessionTable,
    id: SessionId,
    clock: &C,
    policy: IdlePolicy,
) -> Result<usize, ActiveReadError> {
    let mut gate = None;
    let result = source.read_active(dst, options, &mut |keypress| {
        let now = clock.now();
        if let Err(error) = live_session(table, id, now, policy) {
            gate = Some(error);
            return Err(ReadError::Io("session no longer active"));
        }
        if keypress {
            table
                .reset_idle(id, now)
                .map_err(|_| ReadError::Io("session no longer active"))?;
        }
        Ok(())
    });
    if let Some(gate) = gate {
        Err(ActiveReadError::Gate(gate))
    } else {
        result.map_err(ActiveReadError::Input)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_loop<S: InteractiveSource, K: ConsoleSink, W: AtomicWriter, H: CommandHandler, C: Clock>(
    source: &mut S,
    output: &mut K,
    writer: &W,
    shadow_path: &str,
    users: &mut [ShadowEntry],
    table: &mut SessionTable,
    handler: &mut H,
    clock: &C,
    params: Argon2idParams,
    dummy_phc: &str,
    policy: IdlePolicy,
) -> io::Result<()> {
    let mut lockouts = LockoutMap::new();
    let origin = LockoutSource::Tty;
    'login: loop {
        if source.is_closed() {
            return Ok(());
        }
        // Existing LockoutMap controls the deadline; a sleep prevents repeated
        // LockedOut returns from becoming an unbounded prompt/CPU loop.
        if lockouts.is_locked(&origin, clock.now()) {
            print(output, "Authentication locked: try again later.\n")?;
            while lockouts.is_locked(&origin, clock.now()) {
                clock.sleep(Duration::from_secs(1));
            }
        }
        // The legacy password-only helper must never create a session or
        // reset source lockout for accounts whose additional policy is unmet.
        let eligible: Vec<_> = users
            .iter()
            .filter(|user| !user.totp_required && clock.now() >= user.lockout_until_unix)
            .cloned()
            .collect();
        let mut sink = CheckedSink {
            inner: output,
            failed: false,
        };
        // The helper stamps failures with the time passed in, which is read
        // before the operator types. Collect its verdict in a separate map and
        // record it when it is known, so a lockout lasts its full duration.
        let mut round = LockoutMap::new();
        let outcome = run_login_round(
            source,
            &mut sink,
            &eligible,
            table,
            &mut round,
            &origin,
            clock.now(),
            dummy_phc,
        );
        if round.failures(&origin) > 0 {
            lockouts.record_failure(&origin, clock.now());
        } else if matches!(
            outcome,
            LoginOutcome::Authenticated { .. } | LoginOutcome::SessionTableFull
        ) {
            lockouts.record_success(&origin);
        }
        if sink.failed {
            if let LoginOutcome::Authenticated { session_id, .. } = outcome {
                let _ = table.release(session_id);
            }
            return Err(io::Error::other("console output failed"));
        }
        if source.is_closed() {
            if let LoginOutcome::Authenticated { session_id, .. } = outcome {
                let _ = table.release(session_id);
            }
            return Ok(());
        }
        let id = match outcome {
            LoginOutcome::Authenticated { session_id, .. } => session_id,
            LoginOutcome::Failed => {
                if eligible.len() != users.len() {
                    print(output, "Locked accounts and accounts requiring TOTP cannot authenticate on this password-only console.\n")?;
                }
                continue;
            }
            LoginOutcome::Aborted | LoginOutcome::Eof | LoginOutcome::SessionTableFull => continue,
            LoginOutcome::LockedOut => continue,
        };
        let index = match bind_shadow_account(table, id, users, clock.now()) {
            Ok(index) => index,
            Err(error) => {
                run_logout(table, id, output);
                return Err(error);
            }
        };
        // The reusable password helper predates these shadow fields. Never
        // let successful password verification bypass either account policy.
        if users[index].totp_required || clock.now() < users[index].lockout_until_unix {
            lockouts.record_failure(&origin, clock.now());
            run_logout(table, id, output);
            print(
                output,
                if users[index].totp_required {
                    "This account requires TOTP; this console cannot authenticate it. Use a second-factor-capable management surface.\n"
                } else {
                    "Account is locked.\n"
                },
            )?;
            continue;
        }
        let fresh = *table
            .lookup(id)
            .map_err(|_| io::Error::other("new session missing"))?;
        if let Err(error) = emit_event(handler, "auth_login", id, fresh) {
            run_logout(table, id, output);
            return Err(error);
        }
        loop {
            let session = match live_session(table, id, clock.now(), policy) {
                Ok(session) => session,
                Err(gate) => {
                    logout(
                        table,
                        id,
                        output,
                        handler,
                        if gate == SessionGate::Expired {
                            "auto_logout"
                        } else {
                            "logout"
                        },
                    )?;
                    continue 'login;
                }
            };
            if session.must_change_password {
                print(
                    output,
                    "Password change required. Only passwd, whoami and logout are available.\n",
                )?;
            }
            print(output, "smallaios> ")?;
            let mut bytes = Vec::new();
            match read_active(
                source,
                &mut bytes,
                LineOptions::default(),
                table,
                id,
                clock,
                policy,
            ) {
                Ok(_) => (),
                Err(ActiveReadError::Input(ReadError::Aborted)) => continue,
                Err(ActiveReadError::Gate(gate)) => {
                    logout(
                        table,
                        id,
                        output,
                        handler,
                        if gate == SessionGate::Expired {
                            "auto_logout"
                        } else {
                            "logout"
                        },
                    )?;
                    continue 'login;
                }
                Err(ActiveReadError::Input(_)) => {
                    logout(table, id, output, handler, "logout")?;
                    continue 'login;
                }
            }
            let command = match std::str::from_utf8(&bytes) {
                Ok(command) => command.trim(),
                Err(_) => {
                    print(output, "Command must be UTF-8.\n")?;
                    continue;
                }
            };
            if command.is_empty() {
                continue;
            }
            if matches!(command, "logout" | "exit") {
                logout(table, id, output, handler, "logout")?;
                continue 'login;
            }
            if command == "whoami" {
                let session = live_session(table, id, clock.now(), policy)
                    .map_err(|_| io::Error::other("session expired"))?;
                print(
                    output,
                    &format!(
                        "{} ({})\n",
                        std::str::from_utf8(session.username_bytes()).unwrap_or("invalid"),
                        role_from_kernel(session.role).name()
                    ),
                )?;
                continue;
            }
            if command == "passwd" {
                match change_password(
                    source,
                    output,
                    writer,
                    shadow_path,
                    users,
                    table,
                    id,
                    handler,
                    clock,
                    params,
                    policy,
                ) {
                    Ok(()) => (),
                    Err(error) => {
                        logout(table, id, output, handler, "logout")?;
                        return Err(error);
                    }
                }
                continue;
            }
            let identity = match command_identity(table, id, clock.now(), policy) {
                Ok(identity) => identity,
                Err(SessionGate::MustChange) => {
                    print(output, "Password change required; command denied.\n")?;
                    continue;
                }
                Err(gate) => {
                    logout(
                        table,
                        id,
                        output,
                        handler,
                        if gate == SessionGate::Expired {
                            "auto_logout"
                        } else {
                            "logout"
                        },
                    )?;
                    continue 'login;
                }
            };
            match handler.handle(&identity, command, output) {
                Ok(CommandOutcome::Continue) => (),
                Ok(CommandOutcome::Logout) => {
                    logout(table, id, output, handler, "logout")?;
                    continue 'login;
                }
                Err(error) => {
                    // Revoke before reporting any further output or audit
                    // failure. A handler error may be uncertain persistence.
                    logout(table, id, output, handler, "logout")?;
                    return Err(io::Error::other(error));
                }
            }
        }
    }
}

fn password_hash(password: &[u8], salt: &[u8], params: Argon2idParams) -> String {
    argon2id_format_phc(salt, &argon2id_hash(password, salt, params), params)
}

#[allow(clippy::too_many_arguments)]
fn change_password<
    S: InteractiveSource,
    K: ConsoleSink,
    W: AtomicWriter,
    H: CommandHandler,
    C: Clock,
>(
    source: &mut S,
    output: &mut K,
    writer: &W,
    path: &str,
    users: &mut [ShadowEntry],
    table: &mut SessionTable,
    id: SessionId,
    handler: &mut H,
    clock: &C,
    params: Argon2idParams,
    policy: IdlePolicy,
) -> io::Result<()> {
    let session = live_session(table, id, clock.now(), policy)
        .map_err(|_| io::Error::other("session expired"))?;
    let index = users
        .iter()
        .position(|u| u.username.as_bytes() == session.username_bytes())
        .ok_or_else(|| io::Error::other("account missing"))?;
    let mut passwords = [Vec::new(), Vec::new(), Vec::new()];
    let result = (|| {
        for (password, prompt) in
            passwords
                .iter_mut()
                .zip(["Current password: ", "New password: ", "Confirm: "])
        {
            print(output, prompt)?;
            read_active(
                source,
                password,
                LineOptions::password(),
                table,
                id,
                clock,
                policy,
            )
            .map_err(|_| io::Error::other("password change interrupted; session closed"))?;
        }
        if !argon2id_verify(&passwords[0], &users[index].phc).unwrap_or(false) {
            return print(output, "Current password incorrect; password unchanged.\n");
        }
        if passwords[1].is_empty() || passwords[1] != passwords[2] {
            return print(
                output,
                "New password empty or confirmation mismatched; password unchanged.\n",
            );
        }
        let phc = password_hash(&passwords[1], &random_salt()?, params);
        live_session(table, id, clock.now(), policy)
            .map_err(|_| io::Error::other("session expired during password change"))?;
        let mut updated = users.to_vec();
        updated[index].phc = phc;
        updated[index].flags &= !FLAG_MUST_CHANGE_PASSWORD;
        updated[index].last_changed_unix_day =
            u32::try_from(clock.now() / 86_400).map_err(|_| io::Error::other("invalid clock"))?;
        writer
            .write_atomic(path, serialize_file(&updated).as_bytes())
            .map_err(|e| io::Error::other(e.to_string()))?;
        users[index] = updated[index].clone();
        table
            .lookup_mut(id)
            .map_err(|_| io::Error::other("session expired"))?
            .must_change_password = false;
        emit_event(
            handler,
            "auth_change_password",
            id,
            *table
                .lookup(id)
                .map_err(|_| io::Error::other("session expired"))?,
        )?;
        print(output, "Password changed.\n")
    })();
    for password in &mut passwords {
        password.fill(0);
    }
    result
}

#[cfg(test)]
mod console_test_vectors;
#[cfg(test)]
mod tests;
