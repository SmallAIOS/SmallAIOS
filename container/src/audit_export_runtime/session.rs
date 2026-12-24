// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Enabled-only exporter ownership and lazy, authenticated network resources.
//!
//! Prepare outside the local audit-ring lock. The returned owner must outlive
//! its verified writer, and that same writer must survive retryable failures.
//! Initial filesystem ancestry is trusted; state operations and the lifetime
//! lock subsequently share the same opened directory, even across renames.

use super::reconnect::ReconnectingTransport;
use super::transport::{
    connect_immudb, load_trust_store, parse_endpoint, parse_fingerprint, ImmudbStream,
    TlsGrpcTransport,
};
use super::{
    load_keyfile, validate_sensitive_file, FilesystemStateStore, RuntimeError, SecureDirectory,
};
use smallaios_audit_export::config::{Config, ConfigError};
use smallaios_audit_export::immudb::client::{ClientError, ImmudbClient};
use smallaios_audit_export::immudb::state::{StateStore, StateStoreError};
use smallaios_audit_export::immudb::transport::TransportError;
use smallaios_audit_export::immudb::verified_write::{verify_saved_anchor, VerifiedWriter};
use std::fs::{File, OpenOptions};
use std::io;
use std::net::Ipv6Addr;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

type Connection = TlsGrpcTransport<ImmudbStream>;
type Factory = Box<dyn FnMut() -> Result<Connection, TransportError> + Send>;
pub(super) type SessionTransport = ReconnectingTransport<Connection, Factory>;
pub(super) type SessionWriter<'a> = VerifiedWriter<'a, SessionTransport, FilesystemStateStore>;

/// Preparation errors do not disclose bearer-token contents. State decoding,
/// signature validation and network failures belong to `open_writer` instead.
#[derive(Debug)]
pub(super) enum SessionError {
    Config(ConfigError),
    InvalidEndpoint { index: usize },
    InvalidStatePath,
    ConflictingPaths,
    Token(RuntimeError),
    Ownership(io::Error),
    OrphanCleanup(StateStoreError),
}

pub(super) struct SessionResources {
    token: String,
    database: String,
    signing_pin: [u8; 32],
    transport: SessionTransport,
    store: FilesystemStateStore,
    // Drop last. Unlinking this persistent lock is prohibited: a replacement
    // inode could allow two concurrent exporters to claim the same state.
    _ownership: StateOwnership,
}

struct StateOwnership {
    _lock: File,
    _directory: SecureDirectory,
}

impl SessionResources {
    /// Disabled returns before validation, allocations, file opens, lock
    /// acquisition, trust loading, DNS or socket work. Enabled preparation
    /// validates both independent pins, then loads the exact token, acquires
    /// exclusive state ownership, and removes only a safe interrupted stage.
    /// `config_file` is the TOML this configuration is stored in.
    pub(super) fn prepare_if_enabled(
        config: &Config,
        config_file: &Path,
    ) -> Result<Option<Self>, SessionError> {
        if !config.enabled {
            return Ok(None);
        }
        config.validate().map_err(SessionError::Config)?;
        let signing_pin = parse_fingerprint(&config.state_signing_pubkey_fingerprint)
            .map_err(|_| SessionError::Config(ConfigError::StateSigningFingerprintMalformed))?;
        let endpoints: Vec<_> = std::iter::once(&config.endpoint)
            .chain(config.fallback_endpoints.iter())
            .cloned()
            .collect();
        let authorities = endpoints
            .iter()
            .enumerate()
            .map(|(index, endpoint)| {
                authority(endpoint).map_err(|_| SessionError::InvalidEndpoint { index })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let path = Path::new(&config.state_path);
        let name = state_name(path).ok_or(SessionError::InvalidStatePath)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut lock_name = name.to_os_string();
        lock_name.push(".lock");
        let mut stage_name = name.to_os_string();
        stage_name.push(".tmp");
        // A state file at the configuration's stage path would block every
        // later configuration write, including the one that corrects it.
        let mut config_stage = config_file.as_os_str().to_os_string();
        config_stage.push(".tmp");
        let protected = [
            Path::new(&config.token_path),
            Path::new(&config.trust_store_path),
            config_file,
            Path::new(&config_stage),
        ];
        reject_conflicting_paths(
            &protected,
            &[
                path.to_path_buf(),
                parent.join(&lock_name),
                parent.join(&stage_name),
            ],
        )?;

        let token =
            String::from_utf8(load_keyfile(&config.token_path).map_err(SessionError::Token)?)
                .map_err(|_| SessionError::Token(RuntimeError::InvalidToken))?;
        let directory = SecureDirectory::open(parent).map_err(SessionError::Ownership)?;
        reject_anchored_conflicting_paths(
            &protected,
            &directory,
            &[name, &lock_name, &stage_name],
        )?;
        let lock_path = parent.join(&lock_name);
        let lock = directory
            .open_append(&lock_name)
            .map_err(SessionError::Ownership)?;
        let lock = validate_sensitive_file(lock, &lock_path).map_err(|_| {
            SessionError::Ownership(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "state lock must be owned, single-link regular and at most 0600",
            ))
        })?;
        if lock.metadata().map_err(SessionError::Ownership)?.mode() & 0o7000 != 0 {
            return Err(SessionError::Ownership(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "state lock must not have special permission bits",
            )));
        }
        // SAFETY: this live owned descriptor is held for the complete session;
        // flock does not retain memory pointers. File drop releases ownership.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(SessionError::Ownership(io::Error::last_os_error()));
        }
        directory.sync().map_err(SessionError::Ownership)?;
        let store = FilesystemStateStore::anchored(
            path,
            directory.try_clone().map_err(SessionError::Ownership)?,
        );
        store
            .cleanup_orphan()
            .map_err(SessionError::OrphanCleanup)?;

        let factory = connection_factory(config.clone(), endpoints, authorities, connect_immudb);
        Ok(Some(Self {
            token,
            database: config.database.clone(),
            signing_pin,
            transport: ReconnectingTransport::new(factory),
            store,
            _ownership: StateOwnership {
                _lock: lock,
                _directory: directory,
            },
        }))
    }

    /// Authenticate saved state and the server's current history. This is the
    /// first possible network operation; do not call under the local Ring lock.
    /// Keep the resulting writer alive across retryable write failures.
    pub(super) fn open_writer(&mut self) -> Result<SessionWriter<'_>, ClientError> {
        let client = ImmudbClient::new(
            &mut self.transport,
            &mut self.store,
            self.token.clone(),
            self.database.clone(),
        );
        VerifiedWriter::open(client, self.signing_pin)
    }

    /// Synchronous local-only startup gate. `config` is the configuration used
    /// to prepare this owner. Saved-state authentication uses the same helper
    /// as VerifiedWriter::open; trust parsing uses the actual TLS loader.
    /// No DNS, transport factory, CurrentState RPC or state write occurs.
    pub(super) fn preflight_local(&mut self, config: &Config) -> Result<(), ClientError> {
        verify_saved_anchor(None, &self.database, &self.signing_pin)?;
        let saved = self.store.load()?;
        verify_saved_anchor(saved.as_ref(), &self.database, &self.signing_pin)?;
        load_trust_store(config)?;
        Ok(())
    }

    /// Keep everything else and connect elsewhere, for scripted servers.
    #[cfg(test)]
    pub(super) fn connect_with(
        &mut self,
        connect: impl FnMut() -> Result<Connection, TransportError> + Send + 'static,
    ) {
        self.transport = ReconnectingTransport::new(Box::new(connect));
    }
}

fn connection_factory(
    mut config: Config,
    endpoints: Vec<String>,
    authorities: Vec<String>,
    mut connect: impl FnMut(&Config) -> Result<ImmudbStream, TransportError> + Send + 'static,
) -> Factory {
    let mut index = 0;
    Box::new(move || {
        config.endpoint.clone_from(&endpoints[index]);
        match connect(&config) {
            Ok(stream) => Ok(TlsGrpcTransport::new(stream, authorities[index].clone())),
            Err(error) => {
                // One connection attempt, never an internal RPC replay.
                // Retry/backoff remains the worker's responsibility.
                index = (index + 1) % endpoints.len();
                Err(error)
            }
        }
    })
}

fn state_name(path: &Path) -> Option<&std::ffi::OsStr> {
    // Path::file_name otherwise normalizes trailing `/` and `/.`, potentially
    // selecting a different namespace entry than the configured string names.
    let text = path.to_str()?;
    if text.is_empty() || text.contains('\0') || text.ends_with('/') || text.ends_with("/.") {
        return None;
    }
    path.file_name()
}

/// Preserve the existing ignored path/query suffix and default port policy,
/// but never copy unvalidated authority bytes into HTTP/2 pseudoheaders.
fn authority(endpoint: &str) -> Result<String, ()> {
    let raw = endpoint
        .strip_prefix("https://")
        .ok_or(())?
        .split(['/', '?'])
        .next()
        .ok_or(())?;
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '@' | '#' | '\\' | '%'))
    {
        return Err(());
    }
    let explicit_port = if let Some(bracketed) = raw.strip_prefix('[') {
        let (ip, suffix) = bracketed.split_once(']').ok_or(())?;
        ip.parse::<Ipv6Addr>().map_err(|_| ())?;
        if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':').ok_or(())?)
        }
    } else {
        if raw.contains(['[', ']']) || raw.matches(':').count() > 1 {
            return Err(());
        }
        raw.split_once(':').map(|(_, port)| port)
    };
    if explicit_port
        .is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(());
    }
    let (host, port) = parse_endpoint(endpoint).map_err(|_| ())?;
    if port == 0 {
        return Err(());
    }
    Ok(if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

fn reject_conflicting_paths(
    protected: &[&Path],
    state_paths: &[PathBuf],
) -> Result<(), SessionError> {
    for protected in protected {
        let protected = lexical_absolute(protected)?;
        for path in state_paths {
            if lexical_absolute(path)? == protected {
                return Err(SessionError::ConflictingPaths);
            }
        }
    }
    Ok(())
}

/// Lexical checks alone miss trusted namespace aliases such as `/tmp` versus
/// `/private/tmp`, or a credential's parent reached through a directory link.
/// Compare parent identities against the already-open state anchor, then the
/// final component. Never follow/open the credential file for this comparison.
/// Do this before lock creation or orphan deletion: a valid token can itself
/// be the stage file and would otherwise be removed after being loaded.
fn reject_anchored_conflicting_paths(
    protected: &[&Path],
    state_directory: &SecureDirectory,
    state_names: &[&std::ffi::OsStr],
) -> Result<(), SessionError> {
    let state_identity = state_directory
        .identity()
        .map_err(SessionError::Ownership)?;
    let state_entries = state_names
        .iter()
        .map(|name| state_directory.child_identity(name))
        .collect::<io::Result<Vec<_>>>()
        .map_err(SessionError::Ownership)?;
    for protected in protected {
        // No-follow metadata catches existing case-folded or other inode
        // aliases even when final-component bytes differ. It neither reads
        // credentials nor follows a final credential-file symlink.
        match std::fs::symlink_metadata(protected) {
            Ok(metadata) => {
                if state_entries.contains(&Some((metadata.dev(), metadata.ino()))) {
                    return Err(SessionError::ConflictingPaths);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(SessionError::Ownership(error)),
        }
        let Some(name) = protected.file_name() else {
            continue;
        };
        if !state_names.contains(&name) {
            continue;
        }
        let parent = protected
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // Credential parent directories need not be private (e.g. /etc for
        // CA files). Ancestor links are deliberately resolved here; the final
        // credential entry is not. Initial ancestry remains caller-trusted.
        let directory = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(parent)
        {
            Ok(directory) => directory,
            // Trust loading stays lazy. A nonexistent parent cannot currently
            // alias the held state directory, and no child is opened/created.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(SessionError::Ownership(error)),
        };
        let metadata = directory.metadata().map_err(SessionError::Ownership)?;
        if (metadata.dev(), metadata.ino()) == state_identity {
            return Err(SessionError::ConflictingPaths);
        }
    }
    Ok(())
}

fn lexical_absolute(path: &Path) -> Result<PathBuf, SessionError> {
    let absolute = std::path::absolute(path).map_err(SessionError::Ownership)?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => (),
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use smallaios_audit_export::immudb::state::{PersistedState, StateStore};
    use smallaios_audit_export::immudb::transport::GrpcTransport;
    use std::fs;
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// Configuration file for tests whose paths cannot conflict with it.
    const NO_CONFIG: &str = "/nonexistent/immudb.toml";

    fn directory() -> tempfile::TempDir {
        let temp = tempfile::TempDir::new().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        temp
    }

    fn config(directory: &Path) -> Config {
        Config {
            enabled: true,
            endpoint: "https://localhost:3322".into(),
            token_path: directory.join("token").to_str().unwrap().into(),
            state_path: directory.join("state.bin").to_str().unwrap().into(),
            // Missing on purpose: prepare must not load trust or connect.
            trust_store_path: directory.join("missing-ca.pem").to_str().unwrap().into(),
            server_pubkey_fingerprint: "11".repeat(32),
            state_signing_pubkey_fingerprint: "22".repeat(32),
            ..Config::default()
        }
    }

    fn write(path: impl AsRef<Path>, bytes: &[u8], mode: u32) {
        fs::write(path.as_ref(), bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn setup() -> (tempfile::TempDir, Config) {
        let temp = directory();
        let cfg = config(temp.path());
        write(&cfg.token_path, b"exact.token.bytes", 0o600);
        (temp, cfg)
    }

    fn state(tx_id: u64) -> PersistedState {
        PersistedState {
            tx_id,
            db: "smallaios_audit".into(),
            tx_hash: vec![7; 32],
            public_key: vec![8; 65],
            signature: vec![9; 70],
        }
    }

    fn failed_factory(resources: &mut SessionResources) -> Arc<AtomicUsize> {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        resources.connect_with(move || {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(TransportError::ConnectFailed)
        });
        calls
    }

    pub(crate) fn valid_trust(config: &mut Config) {
        const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let der = include_bytes!("../../../tls-client/tests/corpus/g01_root.der");
        config.server_pubkey_fingerprint =
            smallaios_mgmt::audit::fingerprint_hex(&smallaios_security::sha2::sha256(der));
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for chunk in der.chunks(3) {
            let word = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            pem.push(BASE64[((word >> 18) & 63) as usize] as char);
            pem.push(BASE64[((word >> 12) & 63) as usize] as char);
            pem.push(if chunk.len() > 1 {
                BASE64[((word >> 6) & 63) as usize] as char
            } else {
                '='
            });
            pem.push(if chunk.len() > 2 {
                BASE64[(word & 63) as usize] as char
            } else {
                '='
            });
        }
        pem.push_str("\n-----END CERTIFICATE-----\n");
        write(&config.trust_store_path, pem.as_bytes(), 0o640);
    }

    fn signed_fixture() -> PersistedState {
        use smallaios_audit_export::immudb::schema::ImmutableState;
        let state = ImmutableState::decode(include_bytes!(
            "../../../audit-export/tests/proof_vectors/state_v1_w0001.bin"
        ))
        .unwrap();
        let signature = state.signature.unwrap();
        PersistedState {
            db: state.db,
            tx_id: state.tx_id,
            tx_hash: state.tx_hash,
            public_key: signature.public_key,
            signature: signature.signature,
        }
    }

    #[test]
    fn local_preflight_authenticates_real_saved_fixture_without_connecting_or_writing() {
        let (_temp, mut cfg) = setup();
        let state = signed_fixture();
        cfg.database = state.db.clone();
        cfg.state_signing_pubkey_fingerprint = smallaios_mgmt::audit::fingerprint_hex(
            &smallaios_security::sha2::sha256(&state.public_key),
        );
        valid_trust(&mut cfg);
        let mut resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        let calls = failed_factory(&mut resources);
        resources.preflight_local(&cfg).unwrap(); // cold start remains absent
        assert!(!Path::new(&cfg.state_path).exists());
        write(&cfg.state_path, &state.encode(), 0o600);
        resources.preflight_local(&cfg).unwrap();
        assert_eq!(fs::read(&cfg.state_path).unwrap(), state.encode());
        for altered in [
            PersistedState {
                tx_id: 0,
                ..state.clone()
            },
            PersistedState {
                db: "wrong-database".into(),
                ..state.clone()
            },
            PersistedState {
                signature: vec![0; 70],
                ..state.clone()
            },
        ] {
            write(&cfg.state_path, &altered.encode(), 0o600);
            assert!(matches!(
                resources.preflight_local(&cfg),
                Err(ClientError::VerificationAt { .. })
            ));
            assert_eq!(fs::read(&cfg.state_path).unwrap(), altered.encode());
        }
        write(&cfg.state_path, b"corrupt", 0o600);
        assert_eq!(
            resources.preflight_local(&cfg),
            Err(ClientError::StatePersist(StateStoreError::Corrupt))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn local_preflight_refuses_missing_malformed_oversize_and_unsafe_trust_without_connecting() {
        use std::os::unix::ffi::OsStrExt;

        for kind in [
            "missing",
            "malformed",
            "oversize",
            "mode",
            "symlink",
            "hardlink",
            "directory",
            "fifo",
        ] {
            let (temp, mut cfg) = setup();
            match kind {
                "missing" => (),
                "malformed" => write(&cfg.trust_store_path, b"not PEM", 0o600),
                "oversize" => write(&cfg.trust_store_path, &vec![b'x'; 1024 * 1024 + 1], 0o600),
                "mode" => {
                    valid_trust(&mut cfg);
                    fs::set_permissions(&cfg.trust_store_path, fs::Permissions::from_mode(0o644))
                        .unwrap();
                }
                "symlink" | "hardlink" => {
                    let target = temp.path().join("target.pem");
                    write(&target, b"not read", 0o600);
                    if kind == "symlink" {
                        symlink(target, &cfg.trust_store_path).unwrap();
                    } else {
                        fs::hard_link(target, &cfg.trust_store_path).unwrap();
                    }
                }
                "directory" => fs::create_dir(&cfg.trust_store_path).unwrap(),
                "fifo" => {
                    let path = std::ffi::CString::new(
                        Path::new(&cfg.trust_store_path).as_os_str().as_bytes(),
                    )
                    .unwrap();
                    // SAFETY: valid live NUL-terminated fixture pathname.
                    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                }
                _ => unreachable!(),
            }
            let mut resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
                .unwrap()
                .unwrap();
            let calls = failed_factory(&mut resources);
            assert!(
                matches!(
                    resources.preflight_local(&cfg),
                    Err(ClientError::Transport(_))
                ),
                "{kind}"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            assert!(!Path::new(&cfg.state_path).exists());
        }
    }

    #[test]
    fn local_preflight_rejects_tls_pin_absent_from_ca_bundle_without_connecting() {
        let (_temp, mut cfg) = setup();
        valid_trust(&mut cfg);
        let matching_pin = cfg.server_pubkey_fingerprint.clone();
        cfg.server_pubkey_fingerprint = "99".repeat(32);
        assert_ne!(cfg.server_pubkey_fingerprint, matching_pin);
        let mut resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        let calls = failed_factory(&mut resources);
        assert_eq!(
            resources.preflight_local(&cfg),
            Err(ClientError::Transport(TransportError::TlsHandshake))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!Path::new(&cfg.state_path).exists());
    }

    #[test]
    fn disabled_skips_invalid_config_hostile_paths_locks_and_file_creation() {
        let temp = directory();
        let mut cfg = config(temp.path());
        cfg.enabled = false;
        cfg.endpoint = "not https".into();
        cfg.state_signing_pubkey_fingerprint = "malformed".into();
        symlink("missing", &cfg.token_path).unwrap();
        symlink("missing", &cfg.state_path).unwrap();
        symlink("missing", &cfg.trust_store_path).unwrap();
        let before = fs::read_dir(temp.path()).unwrap().count();
        assert!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), before);
        assert!(!temp.path().join("state.bin.lock").exists());
        assert!(!temp.path().join("state.bin.tmp").exists());
    }

    #[test]
    fn malformed_signing_pin_wins_before_any_filesystem_side_effect() {
        let temp = directory();
        let mut cfg = config(temp.path());
        for pin in ["", "bad", &"g".repeat(64)] {
            cfg.state_signing_pubkey_fingerprint = pin.into();
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::Config(
                    ConfigError::EnabledRequiresStateSigningFingerprint
                        | ConfigError::StateSigningFingerprintMalformed
                ))
            ));
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn exact_token_is_loaded_and_signing_pin_is_not_the_tls_pin() {
        let (_temp, cfg) = setup();
        let resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        assert_eq!(resources.token, "exact.token.bytes");
        assert_eq!(resources.signing_pin, [0x22; 32]);
        assert_ne!(
            resources.signing_pin,
            parse_fingerprint(&cfg.server_pubkey_fingerprint).unwrap()
        );
        assert!(!Path::new(&cfg.trust_store_path).exists());
        assert!(!Path::new(&cfg.state_path).exists());
    }

    #[test]
    fn invalid_token_never_acquires_state_ownership_or_cleans_stage() {
        let (temp, cfg) = setup();
        let stage = temp.path().join("state.bin.tmp");
        write(&stage, b"orphan", 0o600);
        for token in [b"".as_slice(), b" token", b"token\n", &[0xff]] {
            write(&cfg.token_path, token, 0o600);
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::Token(_))
            ));
            assert_eq!(fs::read(&stage).unwrap(), b"orphan");
            assert!(!temp.path().join("state.bin.lock").exists());
        }
        write(&cfg.token_path, b"valid", 0o644);
        assert!(matches!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::Token(
                RuntimeError::InsecurePermissions { .. }
            ))
        ));
    }

    #[test]
    fn state_owner_is_exclusive_until_resources_drop_and_lock_inode_persists() {
        let (temp, cfg) = setup();
        let resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        let lock_path = temp.path().join("state.bin.lock");
        let inode = fs::metadata(&lock_path).unwrap().ino();
        assert!(
            matches!(SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::Ownership(error)) if error.kind() == io::ErrorKind::WouldBlock)
        );
        // A losing owner cannot remove a stage belonging to the live writer.
        write(temp.path().join("state.bin.tmp"), b"active stage", 0o600);
        assert!(SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)).is_err());
        assert_eq!(
            fs::read(temp.path().join("state.bin.tmp")).unwrap(),
            b"active stage"
        );
        drop(resources);
        let _next = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        assert_eq!(fs::metadata(lock_path).unwrap().ino(), inode);
        assert!(!temp.path().join("state.bin.tmp").exists());
    }

    #[test]
    fn cleanup_removes_only_safe_orphan_and_preserves_committed_state_bytes() {
        let (temp, cfg) = setup();
        let bytes = state(5).encode();
        write(&cfg.state_path, &bytes, 0o600);
        write(
            temp.path().join("state.bin.tmp"),
            b"partial candidate",
            0o600,
        );
        let resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        assert_eq!(resources.store.load().unwrap(), Some(state(5)));
        assert_eq!(fs::read(&cfg.state_path).unwrap(), bytes);
        assert!(!temp.path().join("state.bin.tmp").exists());
    }

    #[test]
    fn failed_cleanup_releases_lock_and_does_not_follow_or_unlink_symlink() {
        let (temp, cfg) = setup();
        let outside = temp.path().join("outside");
        write(&outside, b"do not remove", 0o600);
        let stage = temp.path().join("state.bin.tmp");
        symlink(&outside, &stage).unwrap();
        assert!(matches!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::OrphanCleanup(StateStoreError::Io))
        ));
        assert!(fs::symlink_metadata(&stage)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&outside).unwrap(), b"do not remove");
        // Test-only repair of the explicit bad fixture; preparation never
        // removes this unsafe entry or replaces the lock inode itself.
        fs::remove_file(&stage).unwrap();
        assert!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn hostile_lock_files_are_rejected_without_modification() {
        for mode in [0o644, 0o620] {
            let (temp, cfg) = setup();
            let lock = temp.path().join("state.bin.lock");
            write(&lock, b"not truncated", mode);
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::Ownership(_))
            ));
            assert_eq!(fs::read(lock).unwrap(), b"not truncated");
        }
        for hard_link in [false, true] {
            let (temp, cfg) = setup();
            let outside = temp.path().join("outside");
            write(&outside, b"not truncated", 0o600);
            let lock = temp.path().join("state.bin.lock");
            if hard_link {
                fs::hard_link(&outside, lock).unwrap();
            } else {
                symlink(&outside, lock).unwrap();
            }
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::Ownership(_))
            ));
            assert_eq!(fs::read(outside).unwrap(), b"not truncated");
        }
    }

    #[test]
    fn writer_startup_is_first_connect_and_corrupt_disk_fails_before_network() {
        let (_temp, cfg) = setup();
        let mut resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        let calls = failed_factory(&mut resources);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            resources.open_writer(),
            Err(ClientError::Transport(TransportError::ConnectFailed))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        write(&cfg.state_path, b"corrupt", 0o600);
        assert!(matches!(
            resources.open_writer(),
            Err(ClientError::StatePersist(StateStoreError::Corrupt))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(fs::read(&cfg.state_path).unwrap(), b"corrupt");
    }

    #[test]
    fn directory_replacement_cannot_redirect_locked_state_load_save_or_cleanup() {
        let temp = directory();
        let original = temp.path().join("active");
        fs::create_dir(&original).unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
        let cfg = config(&original);
        write(&cfg.token_path, b"token", 0o600);
        write(&cfg.state_path, &state(1).encode(), 0o600);
        let mut resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
            .unwrap()
            .unwrap();
        let moved = temp.path().join("moved");
        fs::rename(&original, &moved).unwrap();
        fs::create_dir(&original).unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
        write(original.join("state.bin"), &state(99).encode(), 0o600);
        write(
            original.join("state.bin.tmp"),
            b"replacement's stage",
            0o600,
        );
        write(moved.join("state.bin.tmp"), b"old orphan", 0o600);
        assert_eq!(resources.store.load().unwrap(), Some(state(1)));
        assert!(resources.store.cleanup_orphan().unwrap());
        resources.store.save(&state(2)).unwrap();
        assert_eq!(
            fs::read(moved.join("state.bin")).unwrap(),
            state(2).encode()
        );
        assert_eq!(
            fs::read(original.join("state.bin")).unwrap(),
            state(99).encode()
        );
        assert_eq!(
            fs::read(original.join("state.bin.tmp")).unwrap(),
            b"replacement's stage"
        );
        let moved_config = config(&moved);
        assert!(
            matches!(SessionResources::prepare_if_enabled(&moved_config, Path::new(NO_CONFIG)),
            Err(SessionError::Ownership(error)) if error.kind() == io::ErrorKind::WouldBlock)
        );
        drop(resources);
        assert!(
            SessionResources::prepare_if_enabled(&moved_config, Path::new(NO_CONFIG))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn canonical_authorities_and_all_fallbacks_are_validated_before_io() {
        for (endpoint, expected) in [
            ("https://example.test", "example.test:3322"),
            ("https://example.test:443/path?ignored", "example.test:443"),
            ("https://[::1]", "[::1]:3322"),
            ("https://[2001:db8::1]:443?ignored", "[2001:db8::1]:443"),
        ] {
            assert_eq!(authority(endpoint).unwrap(), expected);
        }
        let temp = directory();
        let mut cfg = config(temp.path());
        for endpoint in [
            "http://host",
            "https://",
            "https://user@host",
            "https://host#fragment",
            "https://host\r\nx",
            "https://host name",
            "https://host\\name",
            "https://host%2fother",
            "https://[host]",
            "https://::1:3322",
            "https://host]",
            "https://host:+3322",
            "https://host:0",
            "https://host:70000",
        ] {
            cfg.fallback_endpoints = vec![endpoint.into()];
            assert!(
                matches!(
                    SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                    Err(SessionError::InvalidEndpoint { index: 1 })
                ),
                "{endpoint}"
            );
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn fallbacks_rotate_once_per_connect_failure_without_internal_retry() {
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&attempts);
        let endpoints = vec!["https://first".into(), "https://second".into()];
        let authorities = endpoints
            .iter()
            .map(|e: &String| authority(e).unwrap())
            .collect();
        let factory = connection_factory(Config::default(), endpoints, authorities, move |cfg| {
            observed.lock().unwrap().push(cfg.endpoint.clone());
            Err(TransportError::ConnectFailed)
        });
        let mut transport = ReconnectingTransport::new(factory);
        assert!(attempts.lock().unwrap().is_empty());
        for _ in 0..3 {
            assert!(transport.unary_call("read", &[], b"").is_err());
        }
        assert_eq!(
            *attempts.lock().unwrap(),
            ["https://first", "https://second", "https://first"]
        );
    }

    #[test]
    fn credential_state_path_collisions_fail_before_open_or_cleanup() {
        for suffix in ["", ".tmp", ".lock"] {
            let temp = directory();
            let mut cfg = config(temp.path());
            cfg.token_path = format!("{}{suffix}", cfg.state_path);
            write(&cfg.token_path, b"must survive", 0o600);
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::ConflictingPaths)
            ));
            assert_eq!(fs::read(&cfg.token_path).unwrap(), b"must survive");
        }
    }

    #[test]
    fn parent_directory_aliases_cannot_turn_credentials_into_orphans() {
        for trust in [false, true] {
            let temp = directory();
            let actual = temp.path().join("actual");
            fs::create_dir(&actual).unwrap();
            fs::set_permissions(&actual, fs::Permissions::from_mode(0o700)).unwrap();
            let alias = temp.path().join("alias");
            symlink(&actual, &alias).unwrap();
            let mut cfg = config(&actual);
            write(&cfg.token_path, b"valid-token", 0o600);
            let stage = actual.join("state.bin.tmp");
            write(&stage, b"credential-must-survive", 0o600);
            let protected = alias.join("state.bin.tmp").to_str().unwrap().to_owned();
            if trust {
                cfg.trust_store_path = protected;
            } else {
                cfg.token_path = protected;
            }
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
                Err(SessionError::ConflictingPaths)
            ));
            assert_eq!(fs::read(stage).unwrap(), b"credential-must-survive");
            assert!(!actual.join("state.bin.lock").exists());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn tmp_private_tmp_alias_preserves_stage_named_token() {
        let temp = tempfile::TempDir::new_in("/private/tmp").unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut cfg = config(temp.path());
        let stage = temp.path().join("state.bin.tmp");
        write(&stage, b"must-survive", 0o600);
        cfg.token_path = Path::new("/")
            .join(stage.strip_prefix("/private").unwrap())
            .to_str()
            .unwrap()
            .into();
        assert!(matches!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::ConflictingPaths)
        ));
        assert_eq!(fs::read(&stage).unwrap(), b"must-survive");
        assert!(!temp.path().join("state.bin.lock").exists());
    }

    #[test]
    fn opened_parent_identity_protects_even_absent_final_credentials() {
        let (temp, mut cfg) = setup();
        let alias = temp.path().join("alias");
        symlink(temp.path(), &alias).unwrap();
        cfg.trust_store_path = alias.join("state.bin").to_str().unwrap().into();
        assert!(!Path::new(&cfg.trust_store_path).exists());
        assert!(matches!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::ConflictingPaths)
        ));
        assert!(!temp.path().join("state.bin.lock").exists());
    }

    #[test]
    fn existing_inode_alias_is_rejected_when_filename_bytes_differ() {
        let (temp, mut cfg) = setup();
        let stage = temp.path().join("state.bin.tmp");
        write(&stage, b"credential-must-survive", 0o600);
        let alias = temp.path().join("STATE.BIN.TMP");
        // Exercise native case folding where available; on a case-sensitive
        // filesystem, a hard link exercises the same existing-inode guard.
        // Use the trust path so token validation's separate nlink check does
        // not preempt this collision check.
        if !alias.exists() {
            fs::hard_link(&stage, &alias).unwrap();
        }
        cfg.trust_store_path = alias.to_str().unwrap().into();
        assert!(matches!(
            SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG)),
            Err(SessionError::ConflictingPaths)
        ));
        assert_eq!(fs::read(stage).unwrap(), b"credential-must-survive");
        assert!(!temp.path().join("state.bin.lock").exists());
    }

    #[test]
    fn public_or_missing_trust_parent_keeps_preparation_lazy() {
        let (temp, mut cfg) = setup();
        let public = temp.path().join("public");
        fs::create_dir(&public).unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
        for parent in [&public, &temp.path().join("missing")] {
            // Matching basename forces parent identity comparison too.
            cfg.trust_store_path = parent.join("state.bin.tmp").to_str().unwrap().into();
            let resources = SessionResources::prepare_if_enabled(&cfg, Path::new(NO_CONFIG))
                .unwrap()
                .unwrap();
            assert!(!Path::new(&cfg.trust_store_path).exists());
            drop(resources);
        }
    }

    #[test]
    fn resources_can_move_to_the_single_worker_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<SessionResources>();
    }

    /// Regression: a state file saved at the configuration's stage path made
    /// every later configuration write fail.
    #[test]
    fn state_paths_never_collide_with_the_configuration_file_or_its_stage() {
        let (temp, mut cfg) = setup();
        let real = temp.path().join("real");
        fs::DirBuilder::new().mode(0o700).create(&real).unwrap();
        let alias = temp.path().join("alias");
        symlink(&real, &alias).unwrap();
        let config_file = real.join("immudb.toml");
        write(&config_file, b"configuration", 0o600);
        // The file itself, and its stage, which is absent until a write.
        for state in ["immudb.toml", "immudb.toml.tmp"] {
            cfg.state_path = real.join(state).to_str().unwrap().into();
            // The same directory under another name needs the identity check.
            for config_file in [&config_file, &alias.join("immudb.toml")] {
                assert!(
                    matches!(
                        SessionResources::prepare_if_enabled(&cfg, config_file),
                        Err(SessionError::ConflictingPaths)
                    ),
                    "{state} with {config_file:?}"
                );
            }
        }
        // A state path whose own lock or stage would be the configuration.
        for (state, config_file) in [("s", "s.lock"), ("s", "s.tmp")] {
            cfg.state_path = real.join(state).to_str().unwrap().into();
            assert!(matches!(
                SessionResources::prepare_if_enabled(&cfg, &real.join(config_file)),
                Err(SessionError::ConflictingPaths)
            ));
        }
        assert_eq!(fs::read_dir(&real).unwrap().count(), 1);
        assert_eq!(fs::read(&config_file).unwrap(), b"configuration");
        // The documented layout keeps both files in one directory.
        cfg.state_path = real.join("last_state.bin").to_str().unwrap().into();
        assert!(SessionResources::prepare_if_enabled(&cfg, &config_file)
            .unwrap()
            .is_some());
    }
}
