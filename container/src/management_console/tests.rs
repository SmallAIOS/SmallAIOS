// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

use super::console_test_vectors::*;
use super::*;
use smallaios_auth::atomic_write::TestAtomicWriter;
use std::cell::Cell;
use std::collections::VecDeque;

const TEST_PATH: &str = "/synthetic/auth/shadow";

fn params() -> Argon2idParams {
    Argon2idParams {
        m_cost_kib: 8,
        t_cost: 1,
        p_cost: 1,
    }
}

fn account(name: &str, role: Role, must_change: bool) -> ShadowEntry {
    ShadowEntry {
        username: name.into(),
        phc: password_hash(OLD_PASSWORD, &ACCOUNT_SALT, params()),
        role,
        flags: if must_change {
            FLAG_MUST_CHANGE_PASSWORD
        } else {
            0
        },
        last_changed_unix_day: 0,
        totp_secret: None,
        lockout_until_unix: 0,
        totp_required: false,
        trailing_unknown_fields: Vec::new(),
    }
}

#[derive(Default)]
struct TestClock {
    now: Cell<u64>,
    sleeps: Cell<usize>,
}
impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.now.get()
    }
    fn sleep(&self, duration: Duration) {
        self.sleeps.set(self.sleeps.get() + 1);
        self.now.set(self.now.get() + duration.as_secs());
    }
}

enum Input {
    Line(Vec<u8>),
    Abort,
    Eof,
    Wait(u64),
    KeysAfter(u64, Vec<u8>),
    Close,
}
struct Source<'a> {
    script: VecDeque<Input>,
    clock: &'a TestClock,
    closed: bool,
    echo: Vec<bool>,
}
impl<'a> Source<'a> {
    fn new(clock: &'a TestClock, lines: &[&str]) -> Self {
        let mut script: VecDeque<_> = lines
            .iter()
            .map(|line| Input::Line(line.as_bytes().to_vec()))
            .collect();
        script.push_back(Input::Close);
        Self {
            script,
            clock,
            closed: false,
            echo: Vec::new(),
        }
    }
}
impl ConsoleSource for Source<'_> {
    fn read_line(&mut self, dst: &mut Vec<u8>, options: LineOptions) -> Result<usize, ReadError> {
        self.read_active(dst, options, &mut |_| Ok(()))
    }
}
impl InteractiveSource for Source<'_> {
    fn read_active(
        &mut self,
        dst: &mut Vec<u8>,
        options: LineOptions,
        activity: &mut dyn FnMut(bool) -> Result<(), ReadError>,
    ) -> Result<usize, ReadError> {
        self.echo.push(options.echo);
        activity(false)?;
        match self.script.pop_front().unwrap_or(Input::Close) {
            Input::Line(bytes) => {
                activity(true)?;
                dst.clear();
                dst.extend(bytes);
                Ok(dst.len())
            }
            Input::Abort => {
                activity(true)?;
                Err(ReadError::Aborted)
            }
            Input::Eof => {
                activity(true)?;
                Err(ReadError::Eof)
            }
            Input::Wait(seconds) => {
                self.clock.now.set(self.clock.now() + seconds);
                activity(false)?;
                Err(ReadError::Aborted)
            }
            Input::KeysAfter(seconds, bytes) => {
                self.clock.now.set(self.clock.now() + seconds);
                activity(true)?;
                dst.clear();
                dst.extend(bytes);
                Ok(dst.len())
            }
            Input::Close => {
                self.closed = true;
                Err(ReadError::Eof)
            }
        }
    }
    fn is_closed(&self) -> bool {
        self.closed
    }
}

#[derive(Default)]
struct Output {
    text: Vec<u8>,
}
impl ConsoleSink for Output {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.text.extend(bytes);
        Ok(())
    }
}

#[derive(Default)]
struct Handler {
    commands: Vec<(String, Role, SessionId, String)>,
    events: Vec<(String, String)>,
}
impl CommandHandler for Handler {
    fn handle(
        &mut self,
        identity: &AuthenticatedIdentity,
        command: &str,
        _output: &mut dyn ConsoleSink,
    ) -> Result<CommandOutcome, &'static str> {
        self.commands.push((
            identity.username().into(),
            identity.role(),
            identity.session_id(),
            command.into(),
        ));
        if command == "fatal-handler-error" {
            return Err("injected command persistence failure");
        }
        Ok(if command == "handler-logout" {
            CommandOutcome::Logout
        } else {
            CommandOutcome::Continue
        })
    }
    fn session_event(&mut self, event: SessionEvent<'_>) -> Result<(), &'static str> {
        self.events
            .push((event.action.into(), event.username.into()));
        Ok(())
    }
}

fn exercise(
    source: &mut Source<'_>,
    users: &mut [ShadowEntry],
    writer: &TestAtomicWriter,
    handler: &mut Handler,
    table: &mut SessionTable,
    output: &mut Output,
    policy: IdlePolicy,
) -> io::Result<()> {
    let clock = source.clock;
    run_loop(
        source,
        output,
        writer,
        TEST_PATH,
        users,
        table,
        handler,
        clock,
        params(),
        &password_hash(DUMMY_PASSWORD, &DUMMY_SALT, params()),
        policy,
    )
}

#[test]
fn fatal_handler_error_revokes_before_any_later_command() {
    let clock = TestClock::default();
    let mut source = Source::new(
        &clock,
        &[
            "root",
            "old-password",
            "fatal-handler-error",
            "audit-export config exporter.enabled true",
        ],
    );
    let mut users = vec![account("root", Role::Root, false)];
    let mut table = SessionTable::new();
    let mut handler = Handler::default();
    let error = exercise(
        &mut source,
        &mut users,
        &TestAtomicWriter::new(),
        &mut handler,
        &mut table,
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("persistence failure"));
    assert_eq!(handler.commands.len(), 1);
    assert_eq!(table.live_count(), 0);
    assert!(table.lookup(handler.commands[0].2).is_err());
    assert_eq!(handler.events.last().unwrap().0, "logout");
}

#[test]
fn real_password_login_dispatches_each_role_from_live_table_and_logs_out() {
    for role in [Role::Root, Role::Operator, Role::Viewer] {
        let clock = TestClock::default();
        let mut source = Source::new(
            &clock,
            &["alice", "old-password", "audit-export status", "logout"],
        );
        let mut users = vec![account("alice", role, false)];
        let mut table = SessionTable::new();
        let mut handler = Handler::default();
        exercise(
            &mut source,
            &mut users,
            &TestAtomicWriter::new(),
            &mut handler,
            &mut table,
            &mut Output::default(),
            IdlePolicy::defaults(),
        )
        .unwrap();
        assert_eq!(handler.commands.len(), 1);
        assert_eq!(handler.commands[0].0, "alice");
        assert_eq!(handler.commands[0].1, role);
        assert!(table.lookup(handler.commands[0].2).is_err());
        assert_eq!(
            handler.events,
            [
                ("auth_login".into(), "alice".into()),
                ("logout".into(), "alice".into())
            ]
        );
        assert!(!source.echo[1]);
        assert_eq!(table.live_count(), 0);
    }
}

#[test]
fn stale_generation_cannot_become_authority_for_reused_root_slot() {
    let mut table = SessionTable::new();
    let old = table
        .acquire(Session::new(0, b"viewer", KernelRole::Viewer, 10, false).unwrap())
        .unwrap();
    table.release(old).unwrap();
    let new = table
        .acquire(Session::new(1, b"root", KernelRole::Root, 10, false).unwrap())
        .unwrap();
    assert_eq!(old.slot(), new.slot());
    assert!(matches!(
        command_identity(&table, old, 10, IdlePolicy::defaults()),
        Err(SessionGate::Stale)
    ));
    assert_eq!(
        command_identity(&table, new, 10, IdlePolicy::defaults())
            .unwrap()
            .role(),
        Role::Root
    );
}

#[test]
fn reusable_login_session_is_bound_to_original_shadow_account_index() {
    let clock = TestClock::default();
    let users = vec![
        account("root", Role::Root, false),
        account("alice", Role::Viewer, false),
    ];
    let mut source = Source::new(&clock, &["alice", "old-password"]);
    let mut table = SessionTable::new();
    let outcome = run_login_round(
        &mut source,
        &mut Output::default(),
        &users,
        &mut table,
        &mut LockoutMap::new(),
        &LockoutSource::Tty,
        0,
        &password_hash(DUMMY_PASSWORD, &DUMMY_SALT, params()),
    );
    let LoginOutcome::Authenticated { session_id, .. } = outcome else {
        panic!("expected real password login");
    };
    // Existing reusable helper does not know the original shadow table index.
    assert_eq!(table.lookup(session_id).unwrap().user_id, 0);
    assert_eq!(
        bind_shadow_account(&mut table, session_id, &users, 5).unwrap(),
        1
    );
    let session = table.lookup(session_id).unwrap();
    assert_eq!(session.user_id, 1);
    assert_eq!(session.username_bytes(), b"alice");
    assert_eq!(session.role, KernelRole::Viewer);
    assert_eq!(session.last_activity_unix_time, 5);
}

#[test]
fn must_change_blocks_handler_until_atomic_password_rotation_succeeds() {
    let clock = TestClock::default();
    let mut source = Source::new(
        &clock,
        &[
            "alice",
            "old-password",
            "audit-export config",
            "whoami",
            "passwd",
            "old-password",
            "new-password",
            "new-password",
            "audit-export status",
            "logout",
        ],
    );
    let mut users = vec![account("alice", Role::Root, true)];
    let writer = TestAtomicWriter::new();
    let mut handler = Handler::default();
    exercise(
        &mut source,
        &mut users,
        &writer,
        &mut handler,
        &mut SessionTable::new(),
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert_eq!(handler.commands.len(), 1);
    assert_eq!(handler.commands[0].3, "audit-export status");
    assert_eq!(users[0].flags & FLAG_MUST_CHANGE_PASSWORD, 0);
    assert!(argon2id_verify(NEW_PASSWORD, &users[0].phc).unwrap());
    let persisted = smallaios_auth::shadow::parse_file(
        std::str::from_utf8(&writer.read(TEST_PATH).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(persisted, users);
    assert!(handler
        .events
        .iter()
        .any(|(action, _)| action == "auth_change_password"));
    assert_eq!(&source.echo[5..8], [false, false, false]);
}

#[test]
fn password_persistence_failure_never_clears_gate_or_dispatches() {
    let clock = TestClock::default();
    let mut source = Source::new(
        &clock,
        &[
            "alice",
            "old-password",
            "passwd",
            "old-password",
            "new-password",
            "new-password",
            "audit-export config",
        ],
    );
    let mut users = vec![account("alice", Role::Root, true)];
    let old = users.clone();
    let writer = TestAtomicWriter::new();
    writer.seed(TEST_PATH, serialize_file(&users).as_bytes());
    writer.inject_crash_after_stage();
    let mut handler = Handler::default();
    let mut table = SessionTable::new();
    assert!(exercise(
        &mut source,
        &mut users,
        &writer,
        &mut handler,
        &mut table,
        &mut Output::default(),
        IdlePolicy::defaults()
    )
    .is_err());
    assert_eq!(users, old);
    assert!(handler.commands.is_empty());
    assert_eq!(table.live_count(), 0);
    assert!(!handler
        .events
        .iter()
        .any(|(action, _)| action == "auth_change_password"));
}

#[test]
fn incorrect_old_password_or_confirmation_leaves_gate_closed() {
    for attempts in [
        ["wrong", "new-password", "new-password"],
        ["old-password", "new-password", "mismatch"],
    ] {
        let clock = TestClock::default();
        let mut source = Source::new(
            &clock,
            &[
                "alice",
                "old-password",
                "passwd",
                attempts[0],
                attempts[1],
                attempts[2],
                "audit-export config",
                "logout",
            ],
        );
        let mut users = vec![account("alice", Role::Root, true)];
        let writer = TestAtomicWriter::new();
        let mut handler = Handler::default();
        exercise(
            &mut source,
            &mut users,
            &writer,
            &mut handler,
            &mut SessionTable::new(),
            &mut Output::default(),
            IdlePolicy::defaults(),
        )
        .unwrap();
        assert!(handler.commands.is_empty());
        assert!(writer.read(TEST_PATH).is_none());
        assert_ne!(users[0].flags & FLAG_MUST_CHANGE_PASSWORD, 0);
    }
}

#[test]
fn first_boot_uses_real_helper_and_persists_only_root_after_confirmation() {
    let clock = TestClock::default();
    let mut source = Source::new(
        &clock,
        &[
            "password-one",
            "mismatch",
            "chosen-password",
            "chosen-password",
        ],
    );
    let writer = TestAtomicWriter::new();
    let users = bootstrap(
        &mut source,
        &mut Output::default(),
        &writer,
        TEST_PATH,
        None,
        params(),
        FIRST_BOOT_SALT,
        100,
    )
    .unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].username, "root");
    assert_eq!(users[0].role, Role::Root);
    assert_eq!(users[0].flags, 0);
    assert!(argon2id_verify(CHOSEN_PASSWORD, &users[0].phc).unwrap());
    assert_eq!(
        writer.read(TEST_PATH).unwrap(),
        serialize_file(&users).as_bytes()
    );
    assert!(source.echo.iter().all(|echo| !echo));
}

#[test]
fn corrupt_shadow_is_not_reinitialized() {
    let clock = TestClock::default();
    let mut source = Source::new(&clock, &[]);
    let writer = TestAtomicWriter::new();
    assert!(bootstrap(
        &mut source,
        &mut Output::default(),
        &writer,
        TEST_PATH,
        Some(b"not shadow"),
        params(),
        FIRST_BOOT_SALT,
        100
    )
    .is_err());
    assert!(writer.read(TEST_PATH).is_none());
    assert!(source.echo.is_empty());
    let mut users = vec![account("alice", Role::Root, false)];
    users[0].phc = "$argon2id$v=18$m=8,t=1,p=1$c2FsdHNhbHQ$dGFn".into();
    assert!(validate_users(&users).is_err());
}

#[test]
fn five_failures_wait_out_lockout_before_accepting_another_password() {
    let clock = TestClock::default();
    let mut source = Source::new(
        &clock,
        &[
            "alice",
            "wrong",
            "alice",
            "wrong",
            "missing",
            "old-password",
            "alice",
            "wrong",
            "alice",
            "wrong",
            "alice",
            "old-password",
            "audit-export status",
            "logout",
        ],
    );
    let mut users = vec![account("alice", Role::Root, false)];
    let mut handler = Handler::default();
    exercise(
        &mut source,
        &mut users,
        &TestAtomicWriter::new(),
        &mut handler,
        &mut SessionTable::new(),
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert_eq!(clock.sleeps.get(), 60);
    assert_eq!(clock.now(), 60);
    assert_eq!(handler.commands.len(), 1);
}

/// Regression: the lockout was counted from before the username prompt, so an
/// operator who took longer than the lockout to type was never locked out.
#[test]
fn slow_fifth_failure_is_still_followed_by_a_full_lockout() {
    let clock = TestClock::default();
    let mut lines = ["alice", "wrong"].repeat(4);
    lines.push("alice");
    let mut source = Source::new(&clock, &lines);
    source.script.pop_back(); // Close
    source
        .script
        .push_back(Input::KeysAfter(90, b"wrong".to_vec()));
    for line in ["alice", "old-password", "logout"] {
        source.script.push_back(Input::Line(line.into()));
    }
    source.script.push_back(Input::Close);
    let mut handler = Handler::default();
    exercise(
        &mut source,
        &mut [account("alice", Role::Root, false)],
        &TestAtomicWriter::new(),
        &mut handler,
        &mut SessionTable::new(),
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert_eq!(clock.sleeps.get(), 60);
    assert_eq!(clock.now(), 150);
    assert!(handler.events.iter().any(|(a, _)| a == "auth_login"));
}

/// A successful login still clears earlier failures: four failures before it
/// and one after it are not five in a row.
#[test]
fn successful_login_resets_the_failure_count() {
    let clock = TestClock::default();
    let mut lines = ["alice", "wrong"].repeat(4);
    lines.extend(["alice", "old-password", "logout", "alice", "wrong"]);
    lines.extend(["alice", "old-password", "logout"]);
    let mut handler = Handler::default();
    exercise(
        &mut Source::new(&clock, &lines),
        &mut [account("alice", Role::Root, false)],
        &TestAtomicWriter::new(),
        &mut handler,
        &mut SessionTable::new(),
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert_eq!(clock.sleeps.get(), 0);
    let logins = handler.events.iter().filter(|(a, _)| a == "auth_login");
    assert_eq!(logins.count(), 2);
}

/// Regression: a sync failure after the rename was reported like a write that
/// never happened, although the new password was already in the file.
#[test]
fn password_change_with_uncertain_durability_says_the_new_password_may_be_active() {
    for replaced in [true, false] {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("auth/shadow");
        let mut store = ShadowFile::open(&path).unwrap();
        let mut users = [account("alice", Role::Root, false)];
        let old = serialize_file(&users);
        store
            .write_atomic(store.path_str().unwrap(), old.as_bytes())
            .unwrap();
        if replaced {
            store.fail_parent_sync = true;
        } else {
            std::fs::write(path.with_extension("tmp"), b"orphan").unwrap();
        }
        let clock = TestClock::default();
        let mut handler = Handler::default();
        let mut table = SessionTable::new();
        let error = run_loop(
            &mut Source::new(
                &clock,
                &["alice", "old-password", "passwd", "old-password", "n", "n"],
            ),
            &mut Output::default(),
            &store,
            store.path_str().unwrap(),
            &mut users,
            &mut table,
            &mut handler,
            &clock,
            params(),
            &password_hash(DUMMY_PASSWORD, &DUMMY_SALT, params()),
            IdlePolicy::defaults(),
        )
        .unwrap_err()
        .to_string();
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert_eq!(on_disk != old, replaced);
        assert_eq!(
            error.contains("the new password may already be active"),
            replaced,
            "{error}"
        );
        assert_eq!(
            error.contains("the password is unchanged"),
            !replaced,
            "{error}"
        );
        assert_eq!(table.live_count(), 0);
        assert!(!handler
            .events
            .iter()
            .any(|(action, _)| action == "auth_change_password"));
    }
}

#[test]
fn totp_required_and_persisted_locked_accounts_never_reach_handler() {
    for totp in [false, true] {
        let clock = TestClock::default();
        let mut source = Source::new(&clock, &["alice", "old-password"]);
        let mut user = account("alice", Role::Root, false);
        user.totp_required = totp;
        user.lockout_until_unix = if totp { 0 } else { 100 };
        let mut users = vec![user];
        let mut handler = Handler::default();
        let mut output = Output::default();
        exercise(
            &mut source,
            &mut users,
            &TestAtomicWriter::new(),
            &mut handler,
            &mut SessionTable::new(),
            &mut output,
            IdlePolicy::defaults(),
        )
        .unwrap();
        assert!(handler.commands.is_empty());
        assert!(handler.events.is_empty());
        assert!(std::str::from_utf8(&output.text)
            .unwrap()
            .contains("requiring TOTP cannot authenticate"));
    }
}

#[test]
fn idle_expiry_is_checked_before_a_keypress_can_revive_session() {
    for (role, timeout) in [
        (Role::Root, 900),
        (Role::Operator, 3600),
        (Role::Viewer, 3600),
    ] {
        let clock = TestClock::default();
        let mut source = Source::new(&clock, &["alice", "old-password"]);
        source.script.pop_back();
        source
            .script
            .push_back(Input::KeysAfter(timeout, b"audit-export config".to_vec()));
        source.script.push_back(Input::Close);
        let mut handler = Handler::default();
        let mut table = SessionTable::new();
        exercise(
            &mut source,
            &mut [account("alice", role, false)],
            &TestAtomicWriter::new(),
            &mut handler,
            &mut table,
            &mut Output::default(),
            IdlePolicy::defaults(),
        )
        .unwrap();
        assert!(handler.commands.is_empty());
        assert!(handler
            .events
            .iter()
            .any(|(action, _)| action == "auto_logout"));
        assert_eq!(table.live_count(), 0);
    }
}

#[test]
fn every_keypress_resets_idle_and_empty_poll_expires_without_command() {
    let clock = TestClock::default();
    let mut source = Source::new(&clock, &["alice", "old-password"]);
    source.script.pop_back();
    source.script.extend([
        Input::KeysAfter(899, b"audit-export status".to_vec()),
        Input::KeysAfter(899, b"audit-export status".to_vec()),
        Input::Wait(900),
        Input::Close,
    ]);
    let mut handler = Handler::default();
    exercise(
        &mut source,
        &mut [account("alice", Role::Root, false)],
        &TestAtomicWriter::new(),
        &mut handler,
        &mut SessionTable::new(),
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert_eq!(handler.commands.len(), 2);
    assert!(handler
        .events
        .iter()
        .any(|(action, _)| action == "auto_logout"));
}

#[test]
fn abort_does_not_authenticate_and_ctrl_d_at_shell_revokes_session() {
    let clock = TestClock::default();
    let mut source = Source::new(&clock, &["alice", "old-password"]);
    source.script.push_front(Input::Abort);
    source.script.pop_back();
    source.script.extend([Input::Eof, Input::Close]);
    let mut handler = Handler::default();
    let mut table = SessionTable::new();
    exercise(
        &mut source,
        &mut [account("alice", Role::Root, false)],
        &TestAtomicWriter::new(),
        &mut handler,
        &mut table,
        &mut Output::default(),
        IdlePolicy::defaults(),
    )
    .unwrap();
    assert!(handler.commands.is_empty());
    assert_eq!(handler.events.len(), 2);
    assert_eq!(handler.events[1].0, "logout");
    assert_eq!(table.live_count(), 0);
    assert_eq!(clock.sleeps.get(), 0);
}
