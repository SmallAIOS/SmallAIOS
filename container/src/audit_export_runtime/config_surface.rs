// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Session-authorized, durable ConfigSurface over the exporter's TOML.

use super::{apply_kv, check_owned, load_config, FilesystemCommit, SecureDirectory};
use crate::management_console::AuthenticatedIdentity;
use smallaios_audit_export::config::Config;
use smallaios_audit_export::immudb::atomic_state::commit_state;
use smallaios_auth::Role;
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, AuditSurface, JsonValue, AUDIT_RING_RECORD_BUDGET_BYTES,
};
use smallaios_mgmt::notify::{self, BroadcastTx, NotifyEvent, Subscriber};
use smallaios_mgmt::surface::{ConfigPath, ConfigSurface, Error, Value};
use smallaios_mgmt::toml::{self, TomlValue};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

type AuditAppender = Box<dyn FnMut(AuditRecord) -> Result<(), Error>>;

/// Configuration is the sole file allowed through the disabled startup gate.
/// Reject special files before reading and bound both input bytes and parsing.
/// No directory creation, credentials, state, host identity, or network access.
pub(super) fn read_config(path: &Path) -> io::Result<Config> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(e),
    };
    read_config_file(file).map_err(|e| io::Error::other(e.to_string()))
}

fn read_config_file(file: std::fs::File) -> Result<Config, Error> {
    const CONFIG_BYTE_LIMIT: u64 = 64 * 1024;
    let meta = file.metadata().map_err(|_| Error::Io("config metadata"))?;
    if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o7137 != 0 {
        return Err(Error::Io(
            "config must be an owned regular file with mode 0640 or stricter",
        ));
    }
    check_owned(&meta).map_err(|_| Error::Io("config ownership"))?;
    let mut bytes = Vec::new();
    file.take(CONFIG_BYTE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io("read config"))?;
    if bytes.len() as u64 > CONFIG_BYTE_LIMIT {
        return Err(Error::Validation("audit-export TOML exceeds 64 KiB"));
    }
    load_config(&bytes).map_err(|_| Error::Validation("invalid audit-export TOML"))
}

/// The runtime's own configuration file under its data directory.
pub(super) fn config_path(data: &Path) -> PathBuf {
    data.join("audit_export/immudb.toml")
}

pub(super) struct AuditConfigStore {
    config: Config,
    path: PathBuf,
    notifications: BroadcastTx,
    audit: AuditAppender,
    // A post-rename failure has an uncertain durability outcome. Refuse
    // additional writes until restart/reload; do not pretend it rolled back.
    uncertain: bool,
}

impl AuditConfigStore {
    pub(super) fn open(path: &Path, audit: AuditAppender) -> Result<Self, Error> {
        let parent = parent(path)?;
        let dir = SecureDirectory::open(parent).map_err(|_| Error::Io("open config directory"))?;
        let name = path
            .file_name()
            .ok_or(Error::InvalidPath("config filename"))?;
        let config = match dir.open_read(name) {
            Ok(file) => read_config_file(file)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Config::default(),
            Err(_) => return Err(Error::Io("open config")),
        };
        Ok(Self::from_config(path, config, audit))
    }

    /// Take the startup loader's already validated snapshot without a second
    /// pathname read that could select a different concurrent configuration.
    pub(super) fn from_config(path: &Path, config: Config, audit: AuditAppender) -> Self {
        let (notifications, _) = notify::channel();
        Self {
            config,
            path: path.to_owned(),
            notifications,
            audit,
            uncertain: false,
        }
    }

    pub(super) fn config(&self) -> &Config {
        &self.config
    }

    pub(super) fn for_session<'a>(
        &'a mut self,
        identity: &'a AuthenticatedIdentity,
    ) -> SessionSurface<'a> {
        SessionSurface {
            store: self,
            identity,
        }
    }

    pub(super) fn is_uncertain(&self) -> bool {
        self.uncertain
    }

    fn persist(&mut self, config: &Config) -> Result<(), Error> {
        if self.uncertain {
            return Err(Error::Io("previous commit uncertain; restart required"));
        }
        let dir = SecureDirectory::open(parent(&self.path)?)
            .map_err(|_| Error::Io("open config directory"))?;
        let destination = self
            .path
            .file_name()
            .ok_or(Error::InvalidPath("config filename"))?;
        let mut stage_name = destination.to_owned();
        stage_name.push(".tmp");
        let mut backend = FilesystemCommit {
            dir,
            stage_name: &stage_name,
            destination,
            stage: None,
            renamed: false,
        };
        let result = commit_state(&mut backend, config.to_toml_string().as_bytes());
        if result.is_err() {
            self.uncertain = backend.renamed;
            if backend.stage.is_some() && !backend.renamed {
                let _ = backend.dir.remove(&stage_name);
            }
            return Err(Error::Io(
                "configuration commit failed; no durability acknowledgement",
            ));
        }
        Ok(())
    }
}

fn parent(path: &Path) -> Result<&Path, Error> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or(Error::InvalidPath("config parent"))
}

pub(super) struct SessionSurface<'a> {
    store: &'a mut AuditConfigStore,
    identity: &'a AuthenticatedIdentity,
}

impl ConfigSurface for SessionSurface<'_> {
    fn read(&self, path: &ConfigPath) -> Result<Value, Error> {
        read_value(&self.store.config, path)
    }

    fn write(&mut self, path: &ConfigPath, value: Value, _who: &str) -> Result<(), Error> {
        // `who` is metadata, not authority. Always derive both authorization
        // and audit identity from the console's validated live session.
        let who = format!(
            "{}:{}@tty/session:{}",
            self.identity.role().name(),
            self.identity.username(),
            self.identity.session_id().as_u32()
        );
        let now = timestamp_ns();
        if self.identity.role() != Role::Root {
            (self.store.audit)(record(
                now,
                who,
                AuditAction::Deny("audit_export_config".into()),
                JsonValue::Null,
                JsonValue::Null,
                -1,
            ))?;
            return Err(Error::Permission("Root required for audit-export config"));
        }
        let before = self.read(path)?;
        let current = read_value(&self.store.config, path)?;
        if current.type_tag() != value.type_tag() {
            return Err(Error::TypeMismatch {
                expected: current.type_tag(),
                got: value.type_tag(),
            });
        }
        let mut candidate = self.store.config.clone();
        apply_kv(&mut candidate, field(path)?, &to_toml(&value)?)
            .map_err(|_| Error::Validation("invalid audit-export field value"))?;
        candidate
            .validate()
            .map_err(|_| Error::Validation("invalid audit-export configuration"))?;
        super::log_files::reject_paths_beside_log(&candidate, &self.store.path).map_err(|_| {
            Error::Validation(
                "token, state and trust-store files cannot be in the audit log directory",
            )
        })?;
        if self.store.config.enabled && candidate.buffer_bytes != self.store.config.buffer_bytes {
            return Err(Error::Validation(
                "disable export before changing buffer capacity",
            ));
        }
        let change = record(
            now,
            who.clone(),
            AuditAction::ConfigWrite {
                path: path.as_str().into(),
            },
            audit_value(before.clone()),
            audit_value(value.clone()),
            0,
        );
        // Refuse a change the local log cannot record before touching the file.
        // The ring only fills in fixed-width hashes, so the length is final.
        if change.to_jsonl().len() > AUDIT_RING_RECORD_BUDGET_BYTES {
            return Err(Error::Validation(
                "old and new value together exceed the audit record size limit; use a shorter value",
            ));
        }
        self.store.persist(&candidate)?;
        // The persisted file may already contain the new value. Do not
        // activate it or notify a worker until its local audit is durable.
        // An audit failure cannot safely roll back an already-renamed file.
        if (self.store.audit)(change).is_err() {
            self.store.uncertain = true;
            return Err(Error::Io(
                "configuration persisted but audit failed; restart required",
            ));
        }
        self.store.config = candidate;
        self.store.notifications.publish(NotifyEvent {
            path: path.clone(),
            before: before.clone(),
            after: value.clone(),
            who: who.clone(),
            when_ns: now,
        });
        Ok(())
    }

    fn subscribe(&self, path: &ConfigPath) -> Result<Subscriber, Error> {
        if path.as_str() != "audit_export" {
            self.read(path)?;
        }
        Ok(self.store.notifications.subscribe_path(path.clone()))
    }
}

fn field(path: &ConfigPath) -> Result<&str, Error> {
    path.as_str()
        .strip_prefix("audit_export.")
        .ok_or(Error::NotFound)
}

pub(super) fn read_value(config: &Config, path: &ConfigPath) -> Result<Value, Error> {
    // Reuse the canonical schema's section/field spelling. This also makes
    // newly serialized fields fail visibly if they need a new value type.
    let table = toml::parse(&config.to_toml_string())
        .map_err(|_| Error::Validation("internal TOML serializer"))?;
    let (section, key) = field(path)?.split_once('.').ok_or(Error::NotFound)?;
    let value = table
        .get(section)
        .and_then(|v| v.as_table().ok())
        .and_then(|t| t.get(key))
        .ok_or(Error::NotFound)?;
    typed_value(value, key == "batch_size")
}

pub(super) fn parse_command_value(text: &str, current: &Value) -> Result<Value, Error> {
    let table = toml::parse(&format!("value = {text}\n"))
        .map_err(|_| Error::Validation("expected a TOML value"))?;
    if table.len() != 1 {
        return Err(Error::Validation("exactly one value required"));
    }
    let value = typed_value(
        table.get("value").ok_or(Error::NotFound)?,
        matches!(current, Value::U32(_)),
    )?;
    if current.type_tag() != value.type_tag() {
        return Err(Error::TypeMismatch {
            expected: current.type_tag(),
            got: value.type_tag(),
        });
    }
    Ok(value)
}

fn typed_value(value: &TomlValue, u32_field: bool) -> Result<Value, Error> {
    match value {
        TomlValue::Bool(v) => Ok(Value::Bool(*v)),
        TomlValue::Integer(v) if u32_field => u32::try_from(*v)
            .map(Value::U32)
            .map_err(|_| Error::Validation("u32 range")),
        TomlValue::Integer(v) => u64::try_from(*v)
            .map(Value::U64)
            .map_err(|_| Error::Validation("u64 range")),
        TomlValue::String(v) => Ok(Value::String(v.clone())),
        TomlValue::Array(values) => values
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .map_err(|_| Error::Validation("expected string array"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Value::StringList),
        _ => Err(Error::Validation("unsupported field type")),
    }
}

fn to_toml(value: &Value) -> Result<TomlValue, Error> {
    match value {
        Value::Bool(v) => Ok(TomlValue::Bool(*v)),
        Value::U32(v) => Ok(TomlValue::Integer(i64::from(*v))),
        Value::U64(v) => i64::try_from(*v)
            .map(TomlValue::Integer)
            .map_err(|_| Error::Validation("TOML integer range")),
        Value::String(v) => Ok(TomlValue::String(v.clone())),
        Value::StringList(v) => Ok(TomlValue::Array(
            v.iter().cloned().map(TomlValue::String).collect(),
        )),
        _ => Err(Error::Validation("unsupported audit-export field type")),
    }
}

fn audit_value(value: Value) -> JsonValue {
    match value {
        Value::Bool(v) => JsonValue::Bool(v),
        Value::U32(v) => JsonValue::UInt(v.into()),
        Value::U64(v) => JsonValue::UInt(v),
        Value::String(v) => JsonValue::String(v),
        Value::StringList(v) => JsonValue::Array(v.into_iter().map(JsonValue::String).collect()),
        _ => JsonValue::Null,
    }
}

pub(super) fn timestamp_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

pub(super) fn record(
    ts_ns: u64,
    who: String,
    action: AuditAction,
    before: JsonValue,
    after: JsonValue,
    code: i32,
) -> AuditRecord {
    AuditRecord {
        ts_ns,
        who,
        surface: AuditSurface::Tty,
        action,
        before,
        after,
        code,
        prev_hash: [0; 32],
        hash: [0; 32],
        signature: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn every_serialized_config_field_is_typed_and_round_trips() {
        let config = Config::default();
        let table = toml::parse(&config.to_toml_string()).unwrap();
        let mut fields = 0;
        for (section, value) in table {
            for (key, original) in value.as_table().unwrap() {
                let path = ConfigPath::new(&format!("audit_export.{section}.{key}")).unwrap();
                let value = read_value(&config, &path).unwrap();
                assert_eq!(&to_toml(&value).unwrap(), original);
                fields += 1;
            }
        }
        assert_eq!(fields, 18);
    }

    #[test]
    fn command_values_are_strict_and_cannot_inject_extra_fields() {
        let strings = Value::StringList(Vec::new());
        assert_eq!(
            parse_command_value("['a#b', \"c\"]", &strings).unwrap(),
            Value::StringList(vec!["a#b".into(), "c".into()])
        );
        for (text, current) in [
            ("[1]", strings),
            ("false\nexporter.enabled = true", Value::Bool(false)),
            ("'false'", Value::Bool(false)),
            ("-1", Value::U64(0)),
            ("4294967296", Value::U32(0)),
            ("{ nested = true }", Value::String(String::new())),
        ] {
            assert!(
                parse_command_value(text, &current).is_err(),
                "accepted {text}"
            );
        }
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        super::super::ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("immudb.toml");
        (dir, path)
    }

    #[test]
    fn startup_read_is_bounded_and_does_not_create_missing_configuration() {
        let (dir, path) = setup();
        assert!(!read_config(&path).unwrap().enabled);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        fs::write(&path, Config::default().to_toml_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!read_config(&path).unwrap().enabled);
        let oversized = format!(
            "{}\n#{}",
            Config::default().to_toml_string(),
            "x".repeat(65536)
        );
        fs::write(&path, oversized).unwrap();
        assert!(read_config(&path).is_err());
        assert!(AuditConfigStore::open(&path, Box::new(|_| Ok(()))).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("missing-config", &path).unwrap();
        assert!(read_config(&path).is_err());
    }

    #[test]
    fn enabled_capacity_change_is_refused_before_any_mutation() {
        let (_dir, path) = setup();
        let mut store = AuditConfigStore::open(&path, Box::new(|_| Ok(()))).unwrap();
        store.config.enabled = true;
        store.config.endpoint = "https://localhost:3322".into();
        store.config.server_pubkey_fingerprint = "11".repeat(32);
        store.config.state_signing_pubkey_fingerprint = "22".repeat(32);
        store.config.trust_store_path = "/configured/ca.pem".into();
        let original = store.config.clone();
        store.persist(&original).unwrap();
        let bytes = fs::read(&path).unwrap();
        let id = crate::management_console::authenticated_test_identity("root", Role::Root);
        let field = ConfigPath::new("audit_export.exporter.buffer_bytes").unwrap();
        let mut notify = store.for_session(&id).subscribe(&field).unwrap();
        assert!(matches!(
            store
                .for_session(&id)
                .write(&field, Value::U64(2 * 1024 * 1024), ""),
            Err(Error::Validation(_))
        ));
        assert!(notify.poll().unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(store.config.buffer_bytes, original.buffer_bytes);
        let enabled = ConfigPath::new("audit_export.exporter.enabled").unwrap();
        store
            .for_session(&id)
            .write(&enabled, Value::Bool(false), "")
            .unwrap();
        store
            .for_session(&id)
            .write(&field, Value::U64(2 * 1024 * 1024), "")
            .unwrap();
        assert_eq!(read_config(&path).unwrap().buffer_bytes, 2 * 1024 * 1024);
    }

    #[test]
    fn config_mode_and_atomic_persistence() {
        let (_dir, path) = setup();
        let mut store = AuditConfigStore::open(&path, Box::new(|_| Ok(()))).unwrap();
        assert!(!path.exists()); // merely inspecting defaults performs no write
        let mut config = store.config().clone();
        config.database = "round-trip".into();
        store.persist(&config).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            AuditConfigStore::open(&path, Box::new(|_| Ok(())))
                .unwrap()
                .config()
                .database,
            "round-trip"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(AuditConfigStore::open(&path, Box::new(|_| Ok(()))).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(AuditConfigStore::open(&path, Box::new(|_| Ok(()))).is_err());
    }

    #[test]
    fn stage_collision_does_not_change_config_or_notify() {
        let (dir, path) = setup();
        let mut store = AuditConfigStore::open(&path, Box::new(|_| Ok(()))).unwrap();
        let old = store.config().clone();
        store.persist(&old).unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::write(dir.path().join("immudb.toml.tmp"), b"orphan").unwrap();
        let mut new = old;
        new.database = "not-committed".into();
        assert!(store.persist(&new).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(store.notifications.published_count(), 0);
        assert!(!store.is_uncertain());
        assert_eq!(
            fs::read(dir.path().join("immudb.toml.tmp")).unwrap(),
            b"orphan"
        );
    }

    #[test]
    fn config_read_rejects_symlink_and_wrong_type() {
        let (dir, path) = setup();
        let target = dir.path().join("actual");
        fs::write(&target, Config::default().to_toml_string()).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(AuditConfigStore::open(&path, Box::new(|_| Ok(()))).is_err());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(AuditConfigStore::open(&path, Box::new(|_| Ok(()))).is_err());
    }

    #[test]
    fn live_identity_gates_mutation_and_cannot_spoof_audit_actor() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let (_dir, path) = setup();
        let records = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&records);
        let mut store = AuditConfigStore::open(
            &path,
            Box::new(move |record| {
                sink.borrow_mut().push(record);
                Ok(())
            }),
        )
        .unwrap();
        let field = ConfigPath::new("audit_export.exporter.database").unwrap();
        for role in [Role::Viewer, Role::Operator] {
            let id = crate::management_console::authenticated_test_identity("alice", role);
            let mut surface = store.for_session(&id);
            assert!(surface.read(&field).is_ok());
            assert!(matches!(
                surface.write(&field, Value::String("denied".into()), "root:forged@tty"),
                Err(Error::Permission(_))
            ));
            assert!(!path.exists());
        }
        assert_eq!(records.borrow().len(), 2);
        assert!(records.borrow().iter().all(|r| r.action
            == AuditAction::Deny("audit_export_config".into())
            && !r.who.contains("forged")));
        let id = crate::management_console::authenticated_test_identity("real-root", Role::Root);
        let mut surface = store.for_session(&id);
        let mut notify = surface.subscribe(&field).unwrap();
        surface
            .write(&field, Value::String("committed".into()), "root:forged@tty")
            .unwrap();
        let change = notify.poll().unwrap().unwrap();
        assert_eq!(change.after, Value::String("committed".into()));
        assert!(change.who.contains("real-root"));
        assert!(!change.who.contains("forged"));
        assert_eq!(store.config().database, "committed");
        assert_eq!(
            load_config(&std::fs::read(path).unwrap()).unwrap().database,
            "committed"
        );
        assert!(matches!(
            records.borrow().last().unwrap().action,
            AuditAction::ConfigWrite { .. }
        ));
    }

    #[test]
    fn validation_failure_preserves_disk_memory_notify_and_audit() {
        let (_dir, path) = setup();
        let mut store = AuditConfigStore::open(
            &path,
            Box::new(|_| panic!("invalid config must not emit successful-write audit")),
        )
        .unwrap();
        let initial = store.config().clone();
        store.persist(&initial).unwrap();
        let old = std::fs::read(&path).unwrap();
        let id = crate::management_console::authenticated_test_identity("root", Role::Root);
        let mut surface = store.for_session(&id);
        let field = ConfigPath::new("audit_export.exporter.enabled").unwrap();
        let mut notify = surface.subscribe(&field).unwrap();
        assert!(surface.write(&field, Value::Bool(true), "").is_err());
        assert!(notify.poll().unwrap().is_none());
        assert!(!store.config().enabled);
        assert_eq!(std::fs::read(path).unwrap(), old);
    }

    #[test]
    fn audit_failure_after_persist_never_activates_or_notifies() {
        let (_dir, path) = setup();
        let mut store =
            AuditConfigStore::open(&path, Box::new(|_| Err(Error::Io("disk full")))).unwrap();
        let old = store.config().database.clone();
        let id = crate::management_console::authenticated_test_identity("root", Role::Root);
        let field = ConfigPath::new("audit_export.exporter.database").unwrap();
        let mut notify = store.for_session(&id).subscribe(&field).unwrap();
        assert!(matches!(
            store.for_session(&id).write(
                &field,
                Value::String("persisted-not-activated".into()),
                ""
            ),
            Err(Error::Io(_))
        ));
        assert_eq!(store.config().database, old);
        assert!(store.is_uncertain());
        assert!(notify.poll().unwrap().is_none());
        let committed = fs::read(&path).unwrap();
        assert_eq!(
            load_config(&committed).unwrap().database,
            "persisted-not-activated"
        );
        // Further writes fail closed, preserving the known disk outcome.
        assert!(store
            .for_session(&id)
            .write(&field, Value::String("later".into()), "")
            .is_err());
        assert_eq!(fs::read(&path).unwrap(), committed);
        assert!(notify.poll().unwrap().is_none());
    }
}
