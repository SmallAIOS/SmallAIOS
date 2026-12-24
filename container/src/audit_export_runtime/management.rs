// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

use super::config_surface::{self, AuditConfigStore};
use super::log_files::reject_paths_beside_log;
use super::{ensure_directory, http_audit, lifecycle, local_audit};
use crate::management_console::{
    self, AuthenticatedIdentity, CommandHandler, CommandOutcome, SessionEvent,
};
use smallaios_auth::{ConsoleSink, Role};
use smallaios_mgmt::audit::{AuditAction, AuditSurface, JsonValue};
use smallaios_mgmt::{ConfigPath, ConfigSurface};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub(super) fn run() -> io::Result<()> {
    // Validate explicit interactive mode before any management filesystem IO.
    // SAFETY: isatty takes an integer descriptor and retains no memory.
    if unsafe { libc::isatty(libc::STDIN_FILENO) != 1 || libc::isatty(libc::STDOUT_FILENO) != 1 } {
        return Err(io::Error::other(
            "management console requires a local input/output TTY",
        ));
    }
    let mut handler = Management::open(Path::new("/data"))?;
    let result = management_console::run(&mut handler);
    let flush = local_audit::lock(&handler.ring)?
        .flush_now()
        .map_err(|_| io::Error::other("audit flush on console exit"));
    result.and(flush)
}

pub(crate) struct Management {
    ring: local_audit::SharedRing,
    config: AuditConfigStore,
    exporter: Option<lifecycle::Running>,
    data: std::path::PathBuf,
    activation_failed: bool,
}

impl Management {
    fn open(data: &Path) -> io::Result<Self> {
        let config = config_surface::read_config(&config_surface::config_path(data))?;
        Self::open_with_config(data, config)
    }

    fn open_with_config(
        data: &Path,
        initial: smallaios_audit_export::config::Config,
    ) -> io::Result<Self> {
        reject_paths_beside_log(&initial, &config_surface::config_path(data))?;
        match std::fs::DirBuilder::new().mode(0o700).create(data) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        let ring = Arc::new(Mutex::new(local_audit::open(
            &data.join("audit/log.jsonl"),
        )?));
        let directory = data.join("audit_export");
        let created = match std::fs::symlink_metadata(&directory) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Ok(_) => false,
            Err(e) => return Err(e),
        };
        ensure_directory(&directory)
            .map_err(|_| io::Error::other("initialize audit-export directory"))?;
        if created {
            let mut record = config_surface::record(
                config_surface::timestamp_ns(),
                "kernel".into(),
                AuditAction::Custom("audit_export_directory_initialized".into()),
                JsonValue::Null,
                JsonValue::Null,
                0,
            );
            record.surface = AuditSurface::Kernel;
            local_audit::lock(&ring)?
                .append(record)
                .map_err(|_| io::Error::other("audit directory initialization"))?;
            local_audit::lock(&ring)?
                .flush_now()
                .map_err(|_| io::Error::other("sync directory initialization audit"))?;
            local_audit::maintain(&ring);
        }
        let audit = Arc::clone(&ring);
        let config = AuditConfigStore::from_config(
            &config_surface::config_path(data),
            initial,
            Box::new(move |record| {
                let mut ring = local_audit::lock(&audit)
                    .map_err(|_| smallaios_mgmt::Error::Io("lock config audit"))?;
                ring.append(record)
                    .map_err(|_| smallaios_mgmt::Error::Io("append config audit"))?;
                ring.flush_now()
                    .map_err(|_| smallaios_mgmt::Error::Io("sync config audit"))?;
                drop(ring);
                local_audit::maintain(&audit);
                Ok(())
            }),
        );
        let mut runtime = Self {
            ring,
            config,
            exporter: None,
            data: data.to_owned(),
            activation_failed: false,
        };
        // Keep the authenticated console available to repair credentials. The
        // normal HTTP startup wrapper below applies the fail-start policy.
        runtime.activation_failed = runtime.activate().is_err();
        Ok(runtime)
    }

    fn activate(&mut self) -> io::Result<()> {
        if !self.config.config().enabled {
            if let Some(mut exporter) = self.exporter.take() {
                exporter.stop()?;
            }
            self.activation_failed = false;
        } else if let Some(exporter) = &mut self.exporter {
            exporter.reload(self.config.config())?;
        } else {
            self.exporter =
                lifecycle::Running::start_if_enabled(self.config.config(), &self.data, &self.ring)?;
        }
        Ok(())
    }

    /// HTTP-mode producer over this runtime's ring and exporter status (D26).
    /// It shares ownership of the audit log until it is dropped.
    pub(super) fn http_audit(&self) -> io::Result<Arc<http_audit::HttpAudit>> {
        let exporter = self
            .exporter
            .as_ref()
            .ok_or_else(|| io::Error::other("HTTP audit requires a running exporter"))?;
        Ok(Arc::new(http_audit::HttpAudit::new(
            Arc::clone(&self.ring),
            exporter.status_handle(),
            self.config.config(),
        )))
    }
}

pub(super) fn start_configured(data: &Path) -> io::Result<Option<Management>> {
    let config = config_surface::read_config(&config_surface::config_path(data))?;
    if !config.enabled {
        return Ok(None);
    }
    let runtime = Management::open_with_config(data, config)?;
    if runtime.activation_failed {
        return Err(io::Error::other("unsafe local audit-export startup"));
    }
    Ok(Some(runtime))
}

impl CommandHandler for Management {
    fn handle(
        &mut self,
        identity: &AuthenticatedIdentity,
        command: &str,
        output: &mut dyn ConsoleSink,
    ) -> Result<CommandOutcome, &'static str> {
        let (verb, rest) = take_word(command);
        let (subcommand, rest) = take_word(rest);
        match (verb, subcommand) {
            ("audit-export", "status") if rest.is_empty() => {
                let cfg = self.config.config();
                // Never load/read/render the bearer-token file for status.
                let result = if self.config.is_uncertain() {
                    "HALT: configuration commit uncertain; restart required".into()
                } else if self.activation_failed {
                    "HALT: runtime activation failed".into()
                } else if let Some(exporter) = &self.exporter {
                    lifecycle::render_status(&exporter.status().map_err(|_| "exporter status failed")?)
                } else { "disabled".into() };
                output.print(&format!("endpoint={}\nenabled={}\nlast_result={result}\n", cfg.endpoint, cfg.enabled))?;
            }
            ("audit-export", "config") => {
                // Deny even malformed mutation commands before parsing values.
                if identity.role() != Role::Root {
                    let mut surface = self.config.for_session(identity);
                    let path = ConfigPath::new("audit_export.exporter.enabled").map_err(|_| "internal config path")?;
                    let value = surface.read(&path).map_err(|_| "config read")?;
                    match surface.write(&path, value, "ignored untrusted metadata") {
                        Err(smallaios_mgmt::Error::Permission(_)) => (),
                        _ => return Err("cannot durably audit denied mutation"),
                    }
                    output.print("permission denied: Root required\n")?;
                    return Ok(CommandOutcome::Continue);
                }
                let (path, value) = take_word(rest);
                if path.is_empty() || value.is_empty() {
                    output.print("usage: audit-export config <section.field> <TOML value>\n")?;
                    return Ok(CommandOutcome::Continue);
                }
                let full_path = if path.starts_with("audit_export.") { path.to_owned() } else { format!("audit_export.{path}") };
                let result = (|| {
                    let path = ConfigPath::new(&full_path)?;
                    let mut surface = self.config.for_session(identity);
                    let current = surface.read(&path)?;
                    let value = config_surface::parse_command_value(value.trim(), &current)?;
                    surface.write(&path, value, "ignored untrusted metadata")
                })();
                match result {
                    Ok(()) => {
                        if self.activate().is_err() {
                            self.activation_failed = true;
                            output.print("configuration committed; runtime activation failed (see status)\n")?;
                        } else {
                            self.activation_failed = false;
                            output.print("configuration committed\n")?;
                        }
                    }
                    Err(smallaios_mgmt::Error::Io(_)) => return Err("configuration commit/audit I/O failure; stopping console"),
                    Err(error) => output.print(&format!("configuration refused: {error}\n"))?,
                }
            }
            _ => output.print("commands: audit-export status | audit-export config <section.field> <TOML value> | passwd | logout\n")?,
        }
        Ok(CommandOutcome::Continue)
    }

    fn session_event(&mut self, event: SessionEvent<'_>) -> Result<(), &'static str> {
        let action = match event.action {
            "auth_login" => AuditAction::AuthLogin,
            "logout" | "auth_logout" => AuditAction::AuthLogout,
            "auto_logout" => AuditAction::AutoLogout,
            "auth_change_password" => AuditAction::AuthChangePassword,
            other => AuditAction::Custom(other.into()),
        };
        local_audit::lock(&self.ring)
            .map_err(|_| "lock session audit")?
            .append(config_surface::record(
                config_surface::timestamp_ns(),
                format!(
                    "{}:{}@tty/session:{}",
                    event.role.name(),
                    event.username,
                    event.session_id.as_u32()
                ),
                action,
                JsonValue::Null,
                JsonValue::Null,
                0,
            ))
            .map_err(|_| "persist session audit")?;
        local_audit::maintain(&self.ring);
        Ok(())
    }
}

/// Consume only a command word, preserving quoted TOML values verbatim.
fn take_word(input: &str) -> (&str, &str) {
    let input = input.trim();
    input
        .split_once(char::is_whitespace)
        .map_or((input, ""), |(word, rest)| (word, rest.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::management_console::authenticated_test_identity;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[derive(Default)]
    struct Output(Vec<u8>);
    impl ConsoleSink for Output {
        fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
            self.0.extend_from_slice(bytes);
            Ok(())
        }
    }

    #[test]
    fn real_startup_gate_missing_or_disabled_config_leaves_other_files_untouched() {
        let dir = tempfile::TempDir::new().unwrap();
        let missing = dir.path().join("not-created");
        assert!(start_configured(&missing).unwrap().is_none());
        assert!(!missing.exists());
        let exporter_dir = dir.path().join("audit_export");
        ensure_directory(&exporter_dir).unwrap();
        let config = smallaios_audit_export::config::Config {
            token_path: exporter_dir.join("token").display().to_string(),
            state_path: exporter_dir.join("state").display().to_string(),
            trust_store_path: exporter_dir.join("trust").display().to_string(),
            ..Default::default()
        };
        let path = exporter_dir.join("immudb.toml");
        fs::write(&path, config.to_toml_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        for path in [
            &config.token_path,
            &config.state_path,
            &config.trust_store_path,
        ] {
            std::os::unix::fs::symlink("must-not-be-opened", path).unwrap();
        }
        fs::write(dir.path().join("system.toml"), "invalid = [").unwrap();
        assert!(start_configured(dir.path()).unwrap().is_none());
        assert!(!dir.path().join("audit").exists());
        assert!(!dir.path().join("system.toml.lock").exists());
        assert!(!exporter_dir.join("state.lock").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("system.toml")).unwrap(),
            "invalid = ["
        );
    }

    #[test]
    fn unsafe_enabled_startup_is_refused_but_authenticated_console_can_disable_it() {
        let dir = tempfile::TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let exporter_dir = dir.path().join("audit_export");
        ensure_directory(&exporter_dir).unwrap();
        let config = smallaios_audit_export::config::Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            server_pubkey_fingerprint: "11".repeat(32),
            state_signing_pubkey_fingerprint: "22".repeat(32),
            token_path: exporter_dir.join("missing-token").display().to_string(),
            state_path: exporter_dir.join("last_state.bin").display().to_string(),
            trust_store_path: exporter_dir.join("ca.pem").display().to_string(),
            ..Default::default()
        };
        let path = exporter_dir.join("immudb.toml");
        fs::write(&path, config.to_toml_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(start_configured(dir.path()).is_err());
        assert!(!dir.path().join("system.toml").exists());
        let mut console = Management::open(dir.path()).unwrap();
        assert!(console.activation_failed);
        assert!(console.exporter.is_none());
        let viewer = authenticated_test_identity("viewer", Role::Viewer);
        let mut output = Output::default();
        console
            .handle(&viewer, "audit-export status", &mut output)
            .unwrap();
        let output = String::from_utf8(output.0).unwrap();
        assert!(output.contains("HALT: runtime activation failed"));
        assert!(!output.contains("missing-token"));
        let root = authenticated_test_identity("root", Role::Root);
        console
            .handle(
                &root,
                "audit-export config exporter.enabled false",
                &mut Output::default(),
            )
            .unwrap();
        assert!(!console.activation_failed);
        assert!(!console.config.config().enabled);
    }

    #[test]
    fn real_command_handler_roles_durable_config_and_restart_chain() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut handler = Management::open(dir.path()).unwrap();
        assert_eq!(handler.ring.lock().unwrap().record_count(), 1);
        assert_eq!(
            handler
                .ring
                .lock()
                .unwrap()
                .latest()
                .unwrap()
                .action
                .render(),
            "audit_export_directory_initialized"
        );
        let token_path = dir.path().join("audit_export/immudb.token");
        fs::write(&token_path, b"secret-never-print").unwrap();
        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o000)).unwrap();
        for role in [Role::Viewer, Role::Operator, Role::Root] {
            let id = authenticated_test_identity("actor", role);
            let mut output = Output::default();
            handler
                .handle(&id, "audit-export status", &mut output)
                .unwrap();
            let status = String::from_utf8(output.0).unwrap();
            assert!(status.contains("enabled=false"));
            assert!(status.contains("last_result=disabled"));
            assert!(!status.contains("secret-never-print"));
            assert!(!status.contains("immudb.token"));
        }
        for role in [Role::Viewer, Role::Operator] {
            let id = authenticated_test_identity("actor", role);
            handler
                .handle(
                    &id,
                    "audit-export config exporter.database 'denied'",
                    &mut Output::default(),
                )
                .unwrap();
            assert_eq!(
                handler.ring.lock().unwrap().latest().unwrap().action,
                AuditAction::Deny("audit_export_config".into())
            );
            assert!(!dir.path().join("audit_export/immudb.toml").exists());
        }
        let root = authenticated_test_identity("real-root", Role::Root);
        handler
            .handle(
                &root,
                "audit-export config exporter.database 'approved'",
                &mut Output::default(),
            )
            .unwrap();
        assert_eq!(handler.config.config().database, "approved");
        let count = handler.ring.lock().unwrap().record_count();
        let head = handler.ring.lock().unwrap().chain_head();
        drop(handler);
        let reopened = Management::open(dir.path()).unwrap();
        assert_eq!(reopened.config.config().database, "approved");
        assert_eq!(reopened.ring.lock().unwrap().record_count(), count);
        assert_eq!(reopened.ring.lock().unwrap().chain_head(), head);
        // First-boot initialization is not emitted on every console launch.
        assert_eq!(
            fs::read_to_string(dir.path().join("audit/log.jsonl"))
                .unwrap()
                .matches("audit_export_directory_initialized")
                .count(),
            1
        );
    }

    /// Regression: the TOML was replaced before the ring refused the record,
    /// which stopped the console with the new value already on disk.
    #[test]
    fn unauditable_config_write_is_refused_before_the_file_changes() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut handler = Management::open(dir.path()).unwrap();
        let root = authenticated_test_identity("root", Role::Root);
        let command = |first: &str| {
            let mut names: Vec<_> = (0..100).map(|i| format!("'action_{i:0>17}'")).collect();
            names[0] = format!("'{first}'");
            format!(
                "audit-export config record_filter.include_actions [{}]",
                names.join(",")
            )
        };
        handler
            .handle(&root, &command("first"), &mut Output::default())
            .unwrap();
        let path = config_surface::config_path(dir.path());
        let (toml, count) = (
            fs::read(&path).unwrap(),
            handler.ring.lock().unwrap().record_count(),
        );
        let second = command("second");
        assert!(second.len() < 4096, "fits one console line");
        let mut output = Output::default();
        handler.handle(&root, &second, &mut output).unwrap();
        let output = String::from_utf8(output.0).unwrap();
        assert!(output.contains("configuration refused"), "{output}");
        assert!(output.contains("audit record size limit"), "{output}");
        assert_eq!(fs::read(&path).unwrap(), toml);
        assert_eq!(handler.ring.lock().unwrap().record_count(), count);
        assert!(!handler.config.is_uncertain());
        // The console and the store both keep working.
        handler
            .handle(
                &root,
                "audit-export config record_filter.include_actions []",
                &mut Output::default(),
            )
            .unwrap();
        assert!(handler.config.config().include_actions.is_empty());
    }

    #[test]
    fn a_configured_file_in_the_log_directory_survives_and_stops_the_start() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = authenticated_test_identity("root", Role::Root);
        let token = dir.path().join("audit/log.jsonl.new").display().to_string();
        // The console refuses to set such a path.
        let mut handler = Management::open(dir.path()).unwrap();
        let mut output = Output::default();
        let command = format!("audit-export config exporter.token_path '{token}'");
        handler.handle(&root, &command, &mut output).unwrap();
        let output = String::from_utf8(output.0).unwrap();
        assert!(
            output.contains("cannot be in the audit log directory"),
            "{output}"
        );
        drop(handler);

        // An edited file is refused before the log's own cleanup runs.
        let config = smallaios_audit_export::config::Config {
            token_path: token.clone(),
            ..Default::default()
        };
        let path = config_surface::config_path(dir.path());
        for (file, body) in [
            (path.as_path(), config.to_toml_string()),
            (Path::new(&token), "the token".into()),
        ] {
            fs::write(file, body).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let error = Management::open(dir.path()).err().unwrap().to_string();
        assert!(error.contains("belongs to the audit log"), "{error}");
        assert_eq!(fs::read_to_string(&token).unwrap(), "the token");
    }

    #[test]
    fn logout_event_uses_auth_flush_path_and_session_identity() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut handler = Management::open(dir.path()).unwrap();
        let id = authenticated_test_identity("actor", Role::Viewer);
        handler
            .session_event(SessionEvent {
                action: "logout",
                username: id.username(),
                role: id.role(),
                session_id: id.session_id(),
            })
            .unwrap();
        let ring = handler.ring.lock().unwrap();
        let record = ring.latest().unwrap();
        assert_eq!(record.action, AuditAction::AuthLogout);
        assert!(record.action.is_auth_event());
        assert!(record.who.contains("/session:"));
    }

    #[test]
    fn command_whitespace_preserves_toml_string_contents() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut handler = Management::open(dir.path()).unwrap();
        let id = authenticated_test_identity("root", Role::Root);
        handler.handle(&id, "  audit-export\t config   record_filter.include_actions   ['auth_login', 'with spaces']  ", &mut Output::default()).unwrap();
        assert_eq!(
            handler.config.config().include_actions,
            ["auth_login", "with spaces"]
        );
        let mut status = Output::default();
        handler
            .handle(&id, " audit-export   status  ", &mut status)
            .unwrap();
        assert!(String::from_utf8(status.0)
            .unwrap()
            .contains("enabled=false"));
        let mut rejected = Output::default();
        handler
            .handle(&id, "audit-export status extra", &mut rejected)
            .unwrap();
        assert!(String::from_utf8(rejected.0)
            .unwrap()
            .starts_with("commands:"));
    }
}
