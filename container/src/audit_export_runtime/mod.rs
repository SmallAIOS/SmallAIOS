// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Container-side runtime glue for the `audit-export` crate.
//!
//! `audit-export` itself is `#![no_std]` and has no I/O. This
//! module — built only when the `audit-export` cargo feature is
//! enabled — implements:
//!
//! - [`FilesystemStateStore`]: real `stage → fsync → rename`
//!   persistence of `last_state.bin` (task 4.5 / 7.7).
//! - [`load_keyfile`]: reads `/data/audit_export/immudb.token`,
//!   refuses any mode laxer than 0600 (task 7.3).
//! - [`load_config`]: parses the TOML at the standard path into
//!   a typed `audit_export::config::Config` and validates it
//!   (task 7.1).
//! - [`ensure_directory`]: idempotent first-boot creation of
//!   `/data/audit_export/` with mode 0700 (task 7.8).
//! - [`transport`] — `TlsGrpcTransport` adapter implementing
//!   `audit_export::immudb::transport::GrpcTransport` over
//!   `smallaios-net::http2` + an abstract
//!   [`transport::TlsStreamLike`] stream. The actual TLS 1.3
//!   client is a separate follow-on
//!   (`tls-tcp-client-v1`) that drops in via the trait.

#[cfg(test)]
mod allocation_tests;
mod batcher;
mod config_surface;
mod envelope;
mod events;
mod host_identity;
pub(crate) mod http_audit;
mod lifecycle;
mod local_audit;
mod log_files;
mod management;
mod reconnect;
pub(crate) mod secure_dir;
mod session;
mod tap;
pub mod transport;
mod worker;

use secure_dir::SecureDirectory;
use smallaios_audit_export::config::{AuthMode, Config};
use smallaios_audit_export::immudb::atomic_state::{commit_state, AtomicStateBackend};
use smallaios_audit_export::immudb::state::{
    PersistedState, StateCodecError, StateStore, StateStoreError,
};
use smallaios_mgmt::toml::{self, TomlValue};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(crate) fn run_management_console() -> io::Result<()> {
    management::run()
}

/// One bounded configuration read is permitted by D21. Disabled returns
/// before local audit/identity initialization or exporter resource setup.
pub(crate) fn start_configured() -> io::Result<Option<management::Management>> {
    management::start_configured(Path::new("/data"))
}

/// HTTP-mode audit producer (D26), or `None` when export is disabled.
/// `Management` is private to this module, so the binary goes through here.
pub(crate) fn http_audit_for(
    runtime: Option<&management::Management>,
) -> io::Result<Option<std::sync::Arc<http_audit::HttpAudit>>> {
    runtime.map(management::Management::http_audit).transpose()
}

/// Test-only path injection; the normal binary has no data-path override.
#[cfg(test)]
pub(crate) fn start_configured_at(data: &Path) -> io::Result<Option<management::Management>> {
    management::start_configured(data)
}

/// Used by the live rotation test only; see `log_files::TEST_ROTATE_SIZE`.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn rotate_logs_at(bytes: u64) {
    log_files::TEST_ROTATE_SIZE.store(bytes, std::sync::atomic::Ordering::Relaxed);
}

/// Errors surfaced by the container-side audit-export plumbing.
#[derive(Debug)]
pub enum RuntimeError {
    Io(io::Error),
    /// Mode of a sensitive file was laxer than required.
    /// `actual` is the observed mode bitmask; `required` is the
    /// strictest mode we accept (`0o600`).
    InsecurePermissions {
        path: PathBuf,
        actual: u32,
        required: u32,
    },
    /// State-file decode failed.
    StateCorrupt(StateCodecError),
    /// Token file empty or contained illegal bytes.
    InvalidToken,
    /// TOML parse / validation failed.
    BadConfig(String),
}

impl From<io::Error> for RuntimeError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Real filesystem-backed [`StateStore`].
///
/// Honors the spec's stage-and-rename rule: `save()` writes to
/// `<path>.tmp`, syncs the body, atomically renames over `<path>`,
/// then syncs the parent directory. Success is reported only after
/// both syncs succeed. A crash before rename leaves the previous
/// state intact (or absent on cold start); after rename the file
/// is the complete new state, never a partial write.
///
/// A single exporter owns each state path. Its parent ancestry must be
/// trusted at open time. Production sessions use [`Self::anchored`] so every
/// state operation stays bound to the directory holding their lifetime lock,
/// even if its path is renamed. The legacy constructor resolves the parent
/// anew for each operation and requires stable trusted ancestry throughout.
pub struct FilesystemStateStore {
    path: PathBuf,
    directory: Option<SecureDirectory>,
}

impl FilesystemStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            directory: None,
        }
    }

    /// Bind this store to the same opened directory as its session's lock.
    /// The pathname supplies only the final state/stage names after this.
    pub(crate) fn anchored(path: impl Into<PathBuf>, directory: SecureDirectory) -> Self {
        Self {
            path: path.into(),
            directory: Some(directory),
        }
    }

    fn directory(&self) -> io::Result<SecureDirectory> {
        match &self.directory {
            Some(directory) => directory.try_clone(),
            None => SecureDirectory::open(self.parent()),
        }
    }

    fn tmp_path(&self) -> PathBuf {
        let mut s = self.path.clone();
        s.set_extension(match s.extension() {
            Some(e) => {
                let mut owned = e.to_owned();
                owned.push(".tmp");
                owned
            }
            None => std::ffi::OsString::from("tmp"),
        });
        s
    }

    fn parent(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }

    /// Remove a stage file left by an interrupted write. The startup
    /// owner must call this before its first save, with no writer active.
    /// Refuses links, non-files and insecure files instead of following
    /// or truncating them. The committed state is never touched.
    pub fn cleanup_orphan(&self) -> Result<bool, StateStoreError> {
        let dir = self.directory().map_err(|_| StateStoreError::Io)?;
        let tmp = self.tmp_path();
        let name = tmp.file_name().ok_or(StateStoreError::Io)?;
        match dir
            .open_read(name)
            .map_err(RuntimeError::Io)
            .and_then(|file| validate_sensitive_file(file, &tmp))
        {
            Ok(_) => {
                dir.remove(name).map_err(|_| StateStoreError::Io)?;
                dir.sync().map_err(|_| StateStoreError::Io)?;
                Ok(true)
            }
            Err(RuntimeError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(StateStoreError::Io),
        }
    }
}

impl StateStore for FilesystemStateStore {
    fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
        // The codec permits four fields of at most 64 KiB, plus
        // a 24-byte header and four length prefixes. Bound the read
        // as well as the decode, including files that grow after open.
        const MAX_STATE_BYTES: u64 = 24 + 4 * (4 + 64 * 1024);
        let open = || -> Result<fs::File, RuntimeError> {
            let dir = self.directory()?;
            let name = self.path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "state path must name a file")
            })?;
            validate_sensitive_file(dir.open_read(name)?, &self.path)
        };
        match open() {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_STATE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| StateStoreError::Io)?;
                if bytes.len() as u64 > MAX_STATE_BYTES {
                    return Err(StateStoreError::Corrupt);
                }
                let state = PersistedState::decode(&bytes).map_err(|_| StateStoreError::Corrupt)?;
                // Reserved bytes and trailing data are not valid canonical
                // state files, even if the field decoder can read a prefix.
                if state.encode() != bytes {
                    return Err(StateStoreError::Corrupt);
                }
                Ok(Some(state))
            }
            Err(RuntimeError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(StateStoreError::Io),
        }
    }

    fn save(&mut self, state: &PersistedState) -> Result<(), StateStoreError> {
        let bytes = state.encode();
        PersistedState::decode(&bytes).map_err(|_| StateStoreError::Corrupt)?;
        let dir = self.directory().map_err(|_| StateStoreError::Io)?;
        let tmp = self.tmp_path();
        let mut backend = FilesystemCommit {
            dir,
            stage_name: tmp.file_name().ok_or(StateStoreError::Io)?,
            destination: self.path.file_name().ok_or(StateStoreError::Io)?,
            stage: None,
            renamed: false,
        };
        // This exact protocol is exercised by the bounded Kani harness.
        let result = commit_state(&mut backend, &bytes);
        if result.is_err() && backend.stage.is_some() && !backend.renamed {
            // Exclusive-writer contract: clean only this call's stage on
            // recoverable pre-rename errors. Never unlink after rename:
            // a later writer may already own a new file at that name.
            let _ = backend.dir.remove(backend.stage_name);
        }
        result.map_err(|_| StateStoreError::Io)
    }
}

/// Real operations for the shared, formally checked commit ordering.
/// Every namespace operation uses the same validated directory descriptor.
struct FilesystemCommit<'a> {
    dir: SecureDirectory,
    stage_name: &'a std::ffi::OsStr,
    destination: &'a std::ffi::OsStr,
    stage: Option<fs::File>,
    renamed: bool,
}

impl AtomicStateBackend for FilesystemCommit<'_> {
    type Error = io::Error;

    fn write_stage(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stage = Some(self.dir.create_stage(self.stage_name)?);
        self.stage
            .as_mut()
            .expect("stage just created")
            .write_all(bytes)
    }

    fn sync_stage(&mut self) -> io::Result<()> {
        self.stage
            .as_ref()
            .ok_or_else(|| io::Error::other("no stage to sync"))?
            .sync_all()
    }

    fn rename_stage(&mut self) -> io::Result<()> {
        self.dir.rename(self.stage_name, self.destination)?;
        self.renamed = true;
        Ok(())
    }

    fn sync_parent(&mut self) -> io::Result<()> {
        self.dir.sync()
    }
}

/// Strictest mode we accept for `immudb.token`.
const TOKEN_REQUIRED_MODE: u32 = 0o600;

/// Bytes mask we apply when comparing modes (low 9 bits = rwxrwxrwx).
const PERMISSION_BITS: u32 = 0o777;

/// Check the opened object, not path metadata obtained before open.
/// O_NONBLOCK avoids hanging on a FIFO before the regular-file check.
fn open_sensitive_file(path: &Path) -> Result<fs::File, RuntimeError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    validate_sensitive_file(file, path)
}

pub(crate) fn validate_sensitive_file(
    file: fs::File,
    path: &Path,
) -> Result<fs::File, RuntimeError> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sensitive file must be regular with exactly one link",
        )
        .into());
    }
    check_owned(&meta)?;
    let mode = meta.mode() & PERMISSION_BITS;
    if mode & !TOKEN_REQUIRED_MODE != 0 {
        return Err(RuntimeError::InsecurePermissions {
            path: path.to_path_buf(),
            actual: mode,
            required: TOKEN_REQUIRED_MODE,
        });
    }
    Ok(file)
}

fn open_directory(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn check_owned(meta: &fs::Metadata) -> io::Result<()> {
    // SAFETY: geteuid takes no arguments, cannot fail, and has no
    // memory-safety preconditions. The container process is the
    // kernel owner of its audit files, including non-root deployments.
    let uid = unsafe { libc::geteuid() };
    if meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "audit file must be owned by the running process user",
        ));
    }
    Ok(())
}

/// Load the exact bearer-token bytes. Refuses newlines, leading or
/// trailing whitespace, PEM framing, and modes laxer than 0600.
pub fn load_keyfile(path: impl AsRef<Path>) -> Result<Vec<u8>, RuntimeError> {
    let mut f = open_sensitive_file(path.as_ref())?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    if buf.is_empty()
        || std::str::from_utf8(&buf).is_err()
        || buf.iter().any(|&b| b < 0x20 || b == 0x7f)
        || buf.first().is_some_and(u8::is_ascii_whitespace)
        || buf.last().is_some_and(u8::is_ascii_whitespace)
        || buf.starts_with(b"-----BEGIN ")
        || buf.starts_with(b"-----END ")
    {
        return Err(RuntimeError::InvalidToken);
    }
    Ok(buf)
}

/// Idempotent first-boot creation of the audit-export data
/// directory with mode 0700. Returns `Ok(())` whether the
/// directory existed or was just created.
pub fn ensure_directory(path: impl AsRef<Path>) -> Result<(), RuntimeError> {
    let path = path.as_ref();
    let created = match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(RuntimeError::Io(e)),
    };
    let dir = open_directory(path)?;
    check_owned(&dir.metadata()?)?;
    dir.set_permissions(fs::Permissions::from_mode(0o700))?;
    dir.sync_all()?;
    if created {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        open_directory(parent)?.sync_all()?;
    }
    Ok(())
}

/// Parse + validate a TOML payload into a `Config`. Uses the
/// `audit-export::config` validation rules.
///
/// The workspace's clean-room TOML parser handles syntax (including
/// quoted comments, multiline arrays, and duplicate-key rejection).
/// Mapping from its AST accepts only declared sections and exact field
/// types; integer narrowing is checked before schema validation.
pub fn load_config(toml_bytes: &[u8]) -> Result<Config, RuntimeError> {
    let text =
        std::str::from_utf8(toml_bytes).map_err(|_| RuntimeError::BadConfig("non-UTF-8".into()))?;
    let table = toml::parse(text).map_err(|e| RuntimeError::BadConfig(e.to_string()))?;
    let mut config = Config::default();
    for (section, value) in table {
        if !matches!(
            section.as_str(),
            "exporter" | "tls" | "verification" | "record_filter"
        ) {
            return Err(RuntimeError::BadConfig(format!(
                "unknown section '{section}'"
            )));
        }
        let fields = value
            .as_table()
            .map_err(|e| RuntimeError::BadConfig(format!("{section}: {e}")))?;
        for (key, value) in fields {
            let qualified = format!("{section}.{key}");
            apply_kv(&mut config, &qualified, value)
                .map_err(|e| RuntimeError::BadConfig(format!("{qualified}: {e}")))?;
        }
    }
    config
        .validate()
        .map_err(|e| RuntimeError::BadConfig(format!("{e:?}")))?;
    Ok(config)
}

fn apply_kv(cfg: &mut Config, key: &str, value: &TomlValue) -> Result<(), String> {
    match key {
        "exporter.enabled" => cfg.enabled = parse_bool(value)?,
        "exporter.endpoint" => cfg.endpoint = parse_string(value)?,
        "exporter.fallback_endpoints" => cfg.fallback_endpoints = parse_string_array(value)?,
        "exporter.auth_mode" => {
            cfg.auth_mode = match parse_string(value)?.as_str() {
                "bearer" => AuthMode::Bearer,
                "mtls" => AuthMode::Mtls,
                _ => return Err("invalid auth_mode: expected 'bearer' or 'mtls'".into()),
            }
        }
        "exporter.token_path" => cfg.token_path = parse_string(value)?,
        "exporter.state_path" => cfg.state_path = parse_string(value)?,
        "exporter.database" => cfg.database = parse_string(value)?,
        "exporter.batch_size" => cfg.batch_size = parse_unsigned(value)?,
        "exporter.batch_interval_ms" => cfg.batch_interval_ms = parse_unsigned(value)?,
        "exporter.buffer_bytes" => cfg.buffer_bytes = parse_unsigned(value)?,
        "exporter.backoff_initial_ms" => cfg.backoff_initial_ms = parse_unsigned(value)?,
        "exporter.backoff_cap_ms" => cfg.backoff_cap_ms = parse_unsigned(value)?,
        "tls.require_pqc" => cfg.require_pqc = parse_bool(value)?,
        "tls.server_pubkey_fingerprint" => cfg.server_pubkey_fingerprint = parse_string(value)?,
        "tls.trust_store_path" => cfg.trust_store_path = parse_string(value)?,
        "verification.state_signing_pubkey_fingerprint" => {
            cfg.state_signing_pubkey_fingerprint = parse_string(value)?;
        }
        "record_filter.include_actions" => cfg.include_actions = parse_string_array(value)?,
        "record_filter.exclude_actions" => cfg.exclude_actions = parse_string_array(value)?,
        other => return Err(format!("unknown key '{other}'")),
    }
    Ok(())
}

fn parse_bool(value: &TomlValue) -> Result<bool, String> {
    value.as_bool().map_err(|e| e.to_string())
}

fn parse_unsigned<T: TryFrom<i64>>(value: &TomlValue) -> Result<T, String> {
    let integer = value.as_integer().map_err(|e| e.to_string())?;
    T::try_from(integer).map_err(|_| "integer outside unsigned field range".into())
}

fn parse_string(value: &TomlValue) -> Result<String, String> {
    value.as_str().map(str::to_owned).map_err(|e| e.to_string())
}

fn parse_string_array(value: &TomlValue) -> Result<Vec<String>, String> {
    match value {
        TomlValue::Array(items) => items.iter().map(parse_string).collect(),
        _ => Err(format!("expected array, got {}", value.type_tag())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallaios_audit_export::config::{DEFAULT_STATE_PATH, DEFAULT_TOKEN_PATH};
    use tempfile::TempDir;

    fn write_with_mode(dir: &Path, name: &str, contents: &[u8], mode: u32) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, contents).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[test]
    fn ensure_directory_creates_with_0700() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("audit_export");
        ensure_directory(&target).unwrap();
        let mode = fs::metadata(&target).unwrap().mode() & PERMISSION_BITS;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn ensure_directory_idempotent() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("audit_export");
        ensure_directory(&target).unwrap();
        ensure_directory(&target).unwrap();
        assert!(target.is_dir());
    }

    #[test]
    fn keyfile_loader_returns_exact_token_bytes() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"abc123", 0o600);
        let bytes = load_keyfile(&p).unwrap();
        assert_eq!(bytes, b"abc123");
    }

    #[test]
    fn keyfile_loader_rejects_whitespace_and_pem_framing() {
        let dir = TempDir::new().unwrap();
        for bytes in [
            &b"abc123\n"[..],
            &b"abc123\r\n"[..],
            &b" abc"[..],
            &b"abc "[..],
            &b"\tabc"[..],
            &b"abc\t"[..],
            &b"-----BEGIN TOKEN-----"[..],
            &b"-----END TOKEN-----"[..],
        ] {
            let p = write_with_mode(dir.path(), "tok", bytes, 0o600);
            assert!(matches!(load_keyfile(p), Err(RuntimeError::InvalidToken)));
        }
    }

    #[test]
    fn sensitive_loaders_refuse_symlinks_hardlinks_and_directories() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let target = write_with_mode(dir.path(), "target", b"abc", 0o600);
        let symlink = dir.path().join("symlink");
        std::os::unix::fs::symlink(&target, &symlink).unwrap();
        let hardlink = dir.path().join("hardlink");
        fs::hard_link(&target, &hardlink).unwrap();
        for path in [&symlink, &hardlink, &dir.path().to_path_buf()] {
            assert!(load_keyfile(path).is_err());
            assert_eq!(
                FilesystemStateStore::new(path).load(),
                Err(StateStoreError::Io)
            );
        }
        assert_eq!(fs::read(&target).unwrap(), b"abc");
    }

    #[test]
    fn sensitive_loaders_refuse_fifo_without_blocking() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("fifo");
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a live, NUL-terminated pathname for this test's
        // private temporary directory. mkfifo retains no pointer.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(load_keyfile(&path).is_err());
        assert_eq!(
            FilesystemStateStore::new(&path).load(),
            Err(StateStoreError::Io)
        );
    }

    #[test]
    fn ensure_directory_rejects_links_and_regular_files() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("actual");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_directory(&link).is_err());
        assert_eq!(
            fs::metadata(&target).unwrap().mode() & PERMISSION_BITS,
            0o755
        );
        let file = write_with_mode(dir.path(), "file", b"x", 0o600);
        assert!(ensure_directory(&file).is_err());
        assert_eq!(fs::metadata(&file).unwrap().mode() & PERMISSION_BITS, 0o600);
    }

    #[test]
    fn keyfile_loader_rejects_0644() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"abc", 0o644);
        match load_keyfile(&p).unwrap_err() {
            RuntimeError::InsecurePermissions {
                actual, required, ..
            } => {
                assert_eq!(actual, 0o644);
                assert_eq!(required, 0o600);
            }
            other => panic!("expected InsecurePermissions, got {other:?}"),
        }
    }

    #[test]
    fn keyfile_loader_accepts_stricter_0400() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"abc", 0o400);
        load_keyfile(&p).unwrap();
    }

    #[test]
    fn keyfile_loader_rejects_empty() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"", 0o600);
        assert!(matches!(
            load_keyfile(&p).unwrap_err(),
            RuntimeError::InvalidToken
        ));
    }

    #[test]
    fn keyfile_loader_rejects_control_bytes() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"abc\x01def", 0o600);
        assert!(matches!(
            load_keyfile(&p).unwrap_err(),
            RuntimeError::InvalidToken
        ));
    }

    #[test]
    fn keyfile_loader_rejects_invalid_utf8_without_lossy_conversion() {
        let dir = TempDir::new().unwrap();
        let p = write_with_mode(dir.path(), "tok", b"abc\xff", 0o600);
        assert!(matches!(load_keyfile(p), Err(RuntimeError::InvalidToken)));
    }

    #[test]
    fn state_store_round_trip() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        let mut store = FilesystemStateStore::new(&path);
        let s = PersistedState {
            db: "smallaios_audit".into(),
            tx_id: 99,
            tx_hash: vec![0xaa; 32],
            public_key: vec![0xbb; 32],
            signature: vec![0xcc; 64],
        };
        store.save(&s).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, s);
        // tmp file must not linger.
        assert!(!store.tmp_path().exists());
    }

    #[test]
    fn state_store_cold_start_returns_none() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("missing.bin");
        let store = FilesystemStateStore::new(&path);
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn state_store_written_file_is_0600() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        let mut store = FilesystemStateStore::new(&path);
        let s = PersistedState {
            db: "x".into(),
            tx_id: 1,
            tx_hash: vec![],
            public_key: vec![],
            signature: vec![],
        };
        store.save(&s).unwrap();
        let mode = fs::metadata(&path).unwrap().mode() & PERMISSION_BITS;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn state_store_atomic_replaces_previous() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        let mut store = FilesystemStateStore::new(&path);
        let s1 = PersistedState {
            db: "v1".into(),
            tx_id: 1,
            tx_hash: vec![1; 32],
            public_key: vec![],
            signature: vec![],
        };
        store.save(&s1).unwrap();
        let s2 = PersistedState {
            db: "v2".into(),
            tx_id: 2,
            tx_hash: vec![2; 32],
            public_key: vec![],
            signature: vec![],
        };
        store.save(&s2).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, s2);
    }

    #[test]
    fn state_store_corrupt_file_returns_err() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        write_with_mode(
            dir.path(),
            "last_state.bin",
            b"not a state file at all",
            0o600,
        );
        let store = FilesystemStateStore::new(&path);
        assert!(matches!(
            store.load().unwrap_err(),
            StateStoreError::Corrupt
        ));
    }

    #[test]
    fn state_store_rejects_insecure_and_noncanonical_files() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        let mut store = FilesystemStateStore::new(&path);
        let state = PersistedState::default();
        store.save(&state).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(store.load(), Err(StateStoreError::Io));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(store.load().unwrap(), Some(state.clone()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        for bad in [
            {
                let mut b = state.encode();
                b.push(0);
                b
            },
            {
                let mut b = state.encode();
                b[9] = 1;
                b
            },
            vec![0; 24 + 4 * (4 + 64 * 1024) + 1],
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(store.load(), Err(StateStoreError::Corrupt));
        }
    }

    #[test]
    fn state_store_orphan_cleanup_preserves_committed_state() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("last_state.bin");
        let mut store = FilesystemStateStore::new(&path);
        let old = PersistedState {
            tx_id: 7,
            ..Default::default()
        };
        let new = PersistedState {
            tx_id: 8,
            ..Default::default()
        };
        store.save(&old).unwrap();
        write_with_mode(dir.path(), "last_state.bin.tmp", b"partial", 0o600);
        assert_eq!(store.save(&new), Err(StateStoreError::Io));
        assert_eq!(store.load().unwrap(), Some(old));
        assert_eq!(fs::read(store.tmp_path()).unwrap(), b"partial");
        assert!(store.cleanup_orphan().unwrap());
        assert!(!store.cleanup_orphan().unwrap());
        store.save(&new).unwrap();
        assert_eq!(store.load().unwrap(), Some(new));
    }

    #[test]
    fn state_store_refuses_hostile_stage_paths_without_touching_targets() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let mut store = FilesystemStateStore::new(dir.path().join("state"));
        let target = write_with_mode(dir.path(), "target", b"keep", 0o600);
        std::os::unix::fs::symlink(&target, store.tmp_path()).unwrap();
        assert_eq!(
            store.save(&PersistedState::default()),
            Err(StateStoreError::Io)
        );
        assert_eq!(store.cleanup_orphan(), Err(StateStoreError::Io));
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(fs::symlink_metadata(store.tmp_path()).unwrap().is_symlink());
    }

    #[test]
    fn state_store_failure_before_rename_leaves_no_partial_committed_file() {
        let dir = TempDir::new().unwrap();
        ensure_directory(dir.path()).unwrap();
        let path = dir.path().join("state");
        fs::create_dir(&path).unwrap(); // rename of file onto directory must fail
        let mut store = FilesystemStateStore::new(&path);
        assert_eq!(
            store.save(&PersistedState::default()),
            Err(StateStoreError::Io)
        );
        assert!(path.is_dir());
        assert!(!store.tmp_path().exists());
    }

    #[test]
    fn state_store_refuses_nonprivate_parent() {
        let dir = TempDir::new().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let mut store = FilesystemStateStore::new(dir.path().join("state"));
        assert_eq!(
            store.save(&PersistedState::default()),
            Err(StateStoreError::Io)
        );
        assert!(!store.tmp_path().exists());
    }

    #[test]
    fn load_config_minimal_disabled() {
        let toml = b"[exporter]\nenabled = false\n";
        let c = load_config(toml).unwrap();
        assert!(!c.enabled);
    }

    #[test]
    fn load_config_enabled_without_trust_store_rejected() {
        // tls-tcp-client-v1 task 6.4: an enabled exporter with no
        // anchor bundle could only ever fail at connect time, so
        // the loader refuses it up front.
        let toml = br#"
[exporter]
enabled  = true
endpoint = "https://immudb.example.com:3322"

[tls]
server_pubkey_fingerprint = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;
        match load_config(toml) {
            Err(RuntimeError::BadConfig(msg)) => assert!(
                msg.contains("TrustStoreRequired"),
                "unexpected config error: {msg}"
            ),
            other => panic!("expected TrustStoreRequired, got {other:?}"),
        }
    }

    #[test]
    fn load_config_full_enabled() {
        let toml = br#"
[exporter]
enabled        = true
endpoint       = "https://immudb.example.com:3322"
fallback_endpoints = []
auth_mode      = "bearer"
token_path     = "/data/audit_export/immudb.token"
state_path     = "/data/audit_export/last_state.bin"
database       = "smallaios_audit"
batch_size     = 100
batch_interval_ms = 1000
buffer_bytes   = 4194304
backoff_initial_ms = 10000
backoff_cap_ms = 300000

[tls]
require_pqc    = false
server_pubkey_fingerprint = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
trust_store_path = "/data/audit_export/anchors.pem"

[verification]
state_signing_pubkey_fingerprint = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"

[record_filter]
include_actions = []
exclude_actions = ["audit_export_attempt", "immudb_state"]
"#;
        let c = load_config(toml).unwrap();
        assert!(c.enabled);
        assert_eq!(c.endpoint, "https://immudb.example.com:3322");
        assert_eq!(c.trust_store_path, "/data/audit_export/anchors.pem");
        assert_eq!(
            c.state_signing_pubkey_fingerprint,
            "abcdef0123456789".repeat(4)
        );
        assert_ne!(
            c.server_pubkey_fingerprint,
            c.state_signing_pubkey_fingerprint
        );
        assert_eq!(c.database, "smallaios_audit");
        assert_eq!(c.token_path, DEFAULT_TOKEN_PATH);
        assert_eq!(c.state_path, DEFAULT_STATE_PATH);
        assert_eq!(
            c.exclude_actions,
            vec!["audit_export_attempt", "immudb_state"]
        );
    }

    #[test]
    fn load_config_rejects_invalid_per_validate() {
        // enabled=true but endpoint empty — validate() rejects.
        let toml = b"[exporter]\nenabled = true\n";
        match load_config(toml).unwrap_err() {
            RuntimeError::BadConfig(msg) => assert!(msg.contains("EnabledRequires")),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn load_config_rejects_unknown_key() {
        let toml = b"[exporter]\nmystery = 42\n";
        let err = load_config(toml).unwrap_err();
        assert!(matches!(err, RuntimeError::BadConfig(_)));
    }

    #[test]
    fn load_config_strips_inline_comments() {
        let toml = br#"
[exporter]
enabled = false # trailing comment
database = "foo" # another
"#;
        let c = load_config(toml).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.database, "foo");
    }

    #[test]
    fn load_config_handles_escaped_string() {
        let toml = br#"
[exporter]
enabled = false
endpoint = "x\\y"
"#;
        let c = load_config(toml).unwrap();
        assert_eq!(c.endpoint, "x\\y");
    }

    #[test]
    fn load_config_shipped_example_matches_defaults() {
        let config = load_config(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/immudb.toml"
        )))
        .unwrap();
        assert_eq!(config.to_toml_string(), Config::default().to_toml_string());
    }

    #[test]
    fn load_config_canonical_roundtrip_all_fields() {
        let expected = Config {
            enabled: true,
            endpoint: "https://audit.example:3322".into(),
            fallback_endpoints: vec![
                "https://backup.example:3322".into(),
                "https://second.example:3322".into(),
            ],
            auth_mode: AuthMode::Bearer,
            token_path: "/data/audit #1/token\\name".into(),
            state_path: "/data/audit #2/state\"name".into(),
            database: "audit_é".into(),
            batch_size: 321,
            batch_interval_ms: 4321,
            buffer_bytes: 8 * 1024 * 1024,
            backoff_initial_ms: 2345,
            backoff_cap_ms: 45678,
            require_pqc: true,
            server_pubkey_fingerprint: "12".repeat(32),
            state_signing_pubkey_fingerprint: "ab".repeat(32),
            trust_store_path: "/data/trust #3/anchors.pem".into(),
            include_actions: vec!["one,two".into(), "line\nreturn\rtab\tquote\"".into()],
            exclude_actions: vec!["hash#value".into(), "slash\\value".into()],
        };
        let rendered = expected.to_toml_string();
        let actual = load_config(rendered.as_bytes()).unwrap();
        assert_eq!(actual.enabled, expected.enabled);
        assert_eq!(actual.endpoint, expected.endpoint);
        assert_eq!(actual.fallback_endpoints, expected.fallback_endpoints);
        assert_eq!(actual.auth_mode, expected.auth_mode);
        assert_eq!(actual.token_path, expected.token_path);
        assert_eq!(actual.state_path, expected.state_path);
        assert_eq!(actual.database, expected.database);
        assert_eq!(actual.batch_size, expected.batch_size);
        assert_eq!(actual.batch_interval_ms, expected.batch_interval_ms);
        assert_eq!(actual.buffer_bytes, expected.buffer_bytes);
        assert_eq!(actual.backoff_initial_ms, expected.backoff_initial_ms);
        assert_eq!(actual.backoff_cap_ms, expected.backoff_cap_ms);
        assert_eq!(actual.require_pqc, expected.require_pqc);
        assert_eq!(
            actual.server_pubkey_fingerprint,
            expected.server_pubkey_fingerprint
        );
        assert_eq!(
            actual.state_signing_pubkey_fingerprint,
            expected.state_signing_pubkey_fingerprint
        );
        assert_eq!(actual.trust_store_path, expected.trust_store_path);
        assert_eq!(actual.include_actions, expected.include_actions);
        assert_eq!(actual.exclude_actions, expected.exclude_actions);
        assert_eq!(actual.to_toml_string(), rendered);
    }

    #[test]
    fn load_config_quoted_hashes_literal_strings_and_multiline_arrays() {
        let input = br##"
[exporter] # section comment
database = "audit#name" # actual comment
token_path = 'C:\audit\#token' # literal backslashes
fallback_endpoints = [
    "https://first.example:3322", # first entry
    'https://second.example:3322',
]
[record_filter]
include_actions = [
    'comma,hash#value',
    "quote\"#value", # hash is still in the quoted string
]
exclude_actions = []
"##;
        let config = load_config(input).unwrap();
        assert_eq!(config.database, "audit#name");
        assert_eq!(config.token_path, r"C:\audit\#token");
        assert_eq!(
            config.fallback_endpoints,
            ["https://first.example:3322", "https://second.example:3322"]
        );
        assert_eq!(
            config.include_actions,
            ["comma,hash#value", "quote\"#value"]
        );
        assert!(config.exclude_actions.is_empty());
    }

    #[test]
    fn load_config_rejects_duplicate_keys_including_dotted_aliases() {
        for input in [
            "[exporter]\nenabled = false\nenabled = true\n",
            "[exporter]\nenabled = false\n[exporter]\nenabled = true\n",
            "exporter.enabled = false\n[exporter]\nenabled = true\n",
            "[record_filter]\ninclude_actions = []\ninclude_actions = ['x']\n",
        ] {
            match load_config(input.as_bytes()) {
                Err(RuntimeError::BadConfig(message)) => {
                    assert!(message.contains("duplicate key"), "{message}")
                }
                other => panic!("duplicate input accepted: {other:?}"),
            }
        }
    }

    #[test]
    fn load_config_rejects_wrong_field_types_without_coercion() {
        for (section, field, value) in [
            ("exporter", "enabled", "'false'"),
            ("exporter", "endpoint", "42"),
            ("exporter", "fallback_endpoints", "'[]'"),
            (
                "exporter",
                "fallback_endpoints",
                "['https://valid.example', 42]",
            ),
            ("exporter", "auth_mode", "true"),
            ("exporter", "token_path", "[]"),
            ("exporter", "state_path", "false"),
            ("exporter", "database", "100"),
            ("exporter", "batch_size", "'100'"),
            ("exporter", "batch_interval_ms", "true"),
            ("exporter", "buffer_bytes", "'4194304'"),
            ("exporter", "backoff_initial_ms", "'10000'"),
            ("exporter", "backoff_cap_ms", "[]"),
            ("tls", "require_pqc", "1"),
            ("tls", "server_pubkey_fingerprint", "[]"),
            ("tls", "trust_store_path", "false"),
            ("verification", "state_signing_pubkey_fingerprint", "1"),
            ("record_filter", "include_actions", "[true]"),
            ("record_filter", "exclude_actions", "'action'"),
        ] {
            let input = format!("[{section}]\n{field} = {value}\n");
            match load_config(input.as_bytes()) {
                Err(RuntimeError::BadConfig(message)) => {
                    assert!(message.contains(&format!("{section}.{field}")), "{message}")
                }
                other => panic!("wrong field type accepted for {section}.{field}: {other:?}"),
            }
        }
    }

    #[test]
    fn invalid_auth_mode_error_does_not_echo_the_input() {
        match load_config(b"[exporter]\nauth_mode = 'pasted-token'\n") {
            Err(RuntimeError::BadConfig(message)) => {
                assert!(message.contains("exporter.auth_mode"), "{message}");
                assert!(!message.contains("pasted-token"), "{message}");
            }
            _ => panic!("invalid auth_mode accepted"),
        }
    }

    #[test]
    fn load_config_checked_integer_conversions_do_not_wrap() {
        for (field, value) in [
            ("batch_size", "4294967396"), // used to truncate to valid 100
            ("batch_size", "4294967296"),
            ("batch_size", "-1"),
            ("batch_interval_ms", "-1"),
            ("buffer_bytes", "-1"),
            ("buffer_bytes", "9223372036854775807"),
            ("backoff_initial_ms", "-1"),
            ("backoff_cap_ms", "-1"),
            ("backoff_cap_ms", "18446744073709551615"),
        ] {
            let input = format!("[exporter]\n{field} = {value}\n");
            assert!(
                matches!(
                    load_config(input.as_bytes()),
                    Err(RuntimeError::BadConfig(_))
                ),
                "{field}={value} accepted"
            );
        }
        assert!(parse_unsigned::<u32>(&TomlValue::Integer(i64::MAX)).is_err());
        assert!(parse_unsigned::<usize>(&TomlValue::Integer(-1)).is_err());
        let config =
            load_config(b"[exporter]\nbatch_size = +100\nbuffer_bytes = 4_194_304\n").unwrap();
        assert_eq!(config.batch_size, 100);
        assert_eq!(config.buffer_bytes, 4_194_304);
    }

    #[test]
    fn load_config_rejects_unknown_sections_and_nested_fields() {
        for input in [
            "enabled = false\n",
            "[unknown]\n",
            "[exporter.unknown]\n",
            "[tls]\nunknown = false\n",
            "[verification]\nunknown = 'value'\n",
            "[record_filter]\nunknown = []\n",
            "exporter = false\n",
            "[exporter.enabled]\n",
        ] {
            assert!(
                matches!(
                    load_config(input.as_bytes()),
                    Err(RuntimeError::BadConfig(_))
                ),
                "{input:?} accepted"
            );
        }
    }

    #[test]
    fn load_config_rejects_non_utf8_and_malformed_toml() {
        for input in [
            &b"\xff"[..],
            &b"[exporter]\ndatabase = \"unterminated"[..],
            &b"[exporter]\nenabled false"[..],
            &b"[record_filter]\ninclude_actions = ['x' 'y']"[..],
        ] {
            assert!(matches!(
                load_config(input),
                Err(RuntimeError::BadConfig(_))
            ));
        }
    }
}
