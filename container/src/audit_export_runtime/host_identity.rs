// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared audit/telemetry UUID initializer for `/data/system.toml`.
//!
//! Call only after an exporter is enabled. Initial path ancestry must be
//! trusted. All namespace operations thereafter use one private directory FD.
//! Every host-identity initializer must take `system.toml.lock`; it is never
//! removed, because unlinking a locked file could create two independent lock
//! inodes. Future whole-system configuration writers must take the same lock
//! around their complete read/modify/write transaction, not just the rename.
//!
//! A pre-existing `system.toml.tmp` blocks initialization without truncation,
//! deletion or new entropy. Recovery is explicit: stop all system.toml writers,
//! inspect the stage and final file, preserve the valid identity if present,
//! and resolve the orphan before retrying. This module never resets a UUID.

use super::{check_owned, FilesystemCommit, SecureDirectory};
use smallaios_audit_export::immudb::atomic_state::commit_state;
use smallaios_mgmt::host_identity::HostId;
use smallaios_mgmt::loader_toml::system_host_id;
use smallaios_mgmt::toml;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const SYSTEM_FILE: &str = "system.toml";
const STAGE_FILE: &str = "system.toml.tmp";
const LOCK_FILE: &str = "system.toml.lock";

/// Read the shared host UUID or create it durably once, without changing any
/// other setting. The data directory must already be private and owned.
/// No entropy is consumed when a valid identity already exists.
pub(super) fn load_or_create(data_directory: &Path) -> io::Result<HostId> {
    load_or_create_with_entropy(data_directory, || {
        let mut bytes = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes)
    })
}

fn load_or_create_with_entropy(
    data_directory: &Path,
    mut entropy: impl FnMut() -> io::Result<[u8; 16]>,
) -> io::Result<HostId> {
    let dir = SecureDirectory::open(data_directory)?;
    let lock = validated_file(dir.open_append(OsStr::new(LOCK_FILE))?, 0o600)?;
    // SAFETY: the owned descriptor is live and flock retains no memory.
    // Its lock remains held until `lock` is dropped after every error/success.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    dir.sync()?;
    let mut text = String::new();
    let file = match dir.open_read(OsStr::new(SYSTEM_FILE)) {
        Ok(file) => {
            let mut file = validated_file(file, 0o644)?;
            file.read_to_string(&mut text)?;
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let table =
        toml::parse(&text).map_err(|_| invalid("invalid system.toml; identity not regenerated"))?;
    if let Some(id) =
        system_host_id(&table).map_err(|_| invalid("invalid host.id; identity not regenerated"))?
    {
        // A previous initializer may have renamed successfully but failed its
        // final directory sync. Re-establish durability before exposing the ID.
        if let Some(file) = file {
            file.sync_all()?;
        }
        dir.sync()?;
        return Ok(id);
    }
    match dir.open_read(OsStr::new(STAGE_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Ok(_) => {
            return Err(invalid(
                "system.toml.tmp exists; inspect orphan before UUID initialization",
            ))
        }
        Err(error) => return Err(error),
    }
    let id = HostId::from_random_bytes(entropy()?);
    let updated = insert_identity(&text, id)?;
    let mut backend = FilesystemCommit {
        dir,
        stage_name: OsStr::new(STAGE_FILE),
        destination: OsStr::new(SYSTEM_FILE),
        stage: None,
        renamed: false,
    };
    // Preserve a failed stage for explicit recovery; never reroll silently or
    // remove another writer's collision. No identity escapes before both syncs.
    commit_state(&mut backend, updated.as_bytes())?;
    Ok(id)
}

fn validated_file(file: File, maximum_mode: u32) -> io::Result<File> {
    let meta = file.metadata()?;
    check_owned(&meta)?;
    if !meta.is_file() || meta.nlink() != 1 || !safe_mode(meta.mode(), maximum_mode) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,
            "system identity files must be owned, single-link regular files with private write access"));
    }
    Ok(file)
}

fn safe_mode(mode: u32, maximum: u32) -> bool {
    mode & 0o7777 & !maximum == 0
}

fn insert_identity(original: &str, id: HostId) -> io::Result<String> {
    // Insert inside an existing explicit [host] header, if any. Otherwise a
    // root dotted key preserves every existing byte (including comments and
    // settings) and works with a host namespace defined only by dotted keys.
    let mut offset = 0;
    let mut host_header_end = None;
    for line in original.split_inclusive('\n') {
        offset += line.len();
        let is_host_header = line.trim_start().starts_with('[')
            && toml::parse(line).is_ok_and(|table| {
                table.len() == 1
                    && matches!(table.get("host"), Some(toml::TomlValue::Table(host)) if host.is_empty())
            });
        if is_host_header {
            host_header_end = Some(offset);
            break;
        }
    }
    let updated = if let Some(end) = host_header_end {
        let newline = if original[..end].ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!(
            "{}{newline}id = \"{id}\"\n{}",
            &original[..end],
            &original[end..]
        )
    } else {
        format!("host.id = \"{id}\"\n{original}")
    };
    let parsed = toml::parse(&updated)
        .map_err(|_| invalid("cannot add host.id without changing TOML structure"))?;
    if system_host_id(&parsed).map_err(|_| invalid("invalid generated identity field"))? != Some(id)
    {
        return Err(invalid("generated host.id was not preserved"));
    }
    // Verify that the one insertion did not reinterpret any existing setting.
    let before = toml::parse(original).map_err(|_| invalid("invalid system.toml"))?;
    let mut restored = parsed;
    if let Some(toml::TomlValue::Table(host)) = restored.get_mut("host") {
        host.remove("id");
    }
    if !before.contains_key("host") {
        restored.remove("host");
    }
    if restored != before {
        return Err(invalid("host.id insertion changed another setting"));
    }
    Ok(updated)
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    fn directory() -> tempfile::TempDir {
        let temp = tempfile::TempDir::new().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        temp
    }
    fn seed(temp: &tempfile::TempDir, contents: &[u8], mode: u32) {
        fs::write(temp.path().join(SYSTEM_FILE), contents).unwrap();
        fs::set_permissions(
            temp.path().join(SYSTEM_FILE),
            fs::Permissions::from_mode(mode),
        )
        .unwrap();
    }

    #[test]
    fn creates_once_then_restart_reads_without_entropy_or_rewrite() {
        let temp = directory();
        let calls = Cell::new(0);
        let id = load_or_create_with_entropy(temp.path(), || {
            calls.set(calls.get() + 1);
            Ok([0x12; 16])
        })
        .unwrap();
        let bytes = fs::read(temp.path().join(SYSTEM_FILE)).unwrap();
        let inode = fs::metadata(temp.path().join(SYSTEM_FILE)).unwrap().ino();
        assert_eq!(
            fs::metadata(temp.path().join(SYSTEM_FILE)).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(id, HostId::from_random_bytes([0x12; 16]));
        assert_eq!(
            load_or_create_with_entropy(temp.path(), || panic!("identity already exists")).unwrap(),
            id
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(fs::read(temp.path().join(SYSTEM_FILE)).unwrap(), bytes);
        assert_eq!(
            fs::metadata(temp.path().join(SYSTEM_FILE)).unwrap().ino(),
            inode
        );
        assert!(!temp.path().join(STAGE_FILE).exists());
    }

    #[test]
    fn preserves_all_other_settings_and_comments_across_supported_host_shapes() {
        for original in [
            "# important\n[idle]\nroot_minutes = 12 # tail\n",
            "# host comment\n[host] # stable header\nname = 'unit-a'\n[idle]\nroot_minutes=15\n",
            "[ host ] # whitespace header\nname = 'unit-b'\n",
            "[ \"host\" ] # quoted header\nname = 'unit-c'\n",
            "host.name = 'unit-a' # dotted metadata\n[flash]\nreadback_verify = false\n",
            "[host]",
        ] {
            let temp = directory();
            seed(&temp, original.as_bytes(), 0o644);
            let id = load_or_create_with_entropy(temp.path(), || Ok([7; 16])).unwrap();
            let after = fs::read_to_string(temp.path().join(SYSTEM_FILE)).unwrap();
            for line in original.lines() {
                assert!(after.contains(line), "lost {line}");
            }
            assert_eq!(
                system_host_id(&toml::parse(&after).unwrap()).unwrap(),
                Some(id)
            );
        }
    }

    #[test]
    fn malformed_present_identity_or_toml_never_rerolls_or_overwrites() {
        for text in [
            "host.id = ''",
            "host.id = 3",
            "host.id = []",
            "host.id = 'bad'",
            "[host.id]\nx=1",
            "host = 'bad'",
            "not TOML",
        ] {
            let temp = directory();
            seed(&temp, text.as_bytes(), 0o644);
            assert!(load_or_create_with_entropy(temp.path(), || panic!(
                "malformed identity cannot reroll"
            ))
            .is_err());
            assert_eq!(
                fs::read_to_string(temp.path().join(SYSTEM_FILE)).unwrap(),
                text
            );
            assert!(!temp.path().join(STAGE_FILE).exists());
        }
    }

    #[test]
    fn stage_collision_is_preserved_before_entropy() {
        let temp = directory();
        seed(&temp, b"[idle]\nroot_minutes=15\n", 0o600);
        let stage = temp.path().join(STAGE_FILE);
        fs::write(&stage, b"unacknowledged candidate").unwrap();
        assert!(
            load_or_create_with_entropy(temp.path(), || panic!("collision must not generate"))
                .is_err()
        );
        assert_eq!(fs::read(&stage).unwrap(), b"unacknowledged candidate");
        assert!(!fs::read_to_string(temp.path().join(SYSTEM_FILE))
            .unwrap()
            .contains("host.id"));
    }

    #[test]
    fn invalid_utf8_lax_permissions_hard_links_and_symlinks_are_rejected() {
        // Some filesystems strip set-ID bits even immediately after chmod;
        // test those bits against the same production predicate separately.
        for mode in [0o4644, 0o2644, 0o1644] {
            assert!(!safe_mode(mode, 0o644));
        }
        for mode in [0o666, 0o664, 0o744] {
            let temp = directory();
            seed(&temp, b"", mode);
            assert!(load_or_create_with_entropy(temp.path(), || panic!(
                "unsafe permissions {mode:o}"
            ))
            .is_err());
        }
        let temp = directory();
        seed(&temp, &[0xff], 0o600);
        assert!(load_or_create_with_entropy(temp.path(), || panic!("bad utf8")).is_err());
        let temp = directory();
        seed(&temp, b"", 0o600);
        fs::hard_link(temp.path().join(SYSTEM_FILE), temp.path().join("alias")).unwrap();
        assert!(load_or_create_with_entropy(temp.path(), || panic!("hard linked")).is_err());
        for name in [SYSTEM_FILE, LOCK_FILE, STAGE_FILE] {
            let temp = directory();
            std::os::unix::fs::symlink(temp.path().join("outside"), temp.path().join(name))
                .unwrap();
            assert!(load_or_create_with_entropy(temp.path(), || panic!("symlink")).is_err());
            assert!(!temp.path().join("outside").exists());
        }
    }

    #[test]
    fn concurrent_initializers_never_generate_independent_identities() {
        let temp = directory();
        let path = temp.path().to_owned();
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let calls = Arc::new(AtomicUsize::new(0));
        let child_entered = Arc::clone(&entered);
        let child_release = Arc::clone(&release);
        let child_calls = Arc::clone(&calls);
        let initializer = std::thread::spawn(move || {
            load_or_create_with_entropy(&path, || {
                child_calls.fetch_add(1, Ordering::SeqCst);
                child_entered.wait();
                child_release.wait();
                Ok([9; 16])
            })
            .unwrap()
        });
        entered.wait();
        let error =
            load_or_create_with_entropy(temp.path(), || panic!("lock loser cannot generate"))
                .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        release.wait();
        let id = initializer.join().unwrap();
        assert_eq!(
            load_or_create_with_entropy(temp.path(), || panic!("retry reads winner")).unwrap(),
            id
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn entropy_error_returns_no_identity_and_never_creates_final_file() {
        let temp = directory();
        assert!(
            load_or_create_with_entropy(temp.path(), || Err(io::Error::other("rng unavailable")))
                .is_err()
        );
        assert!(!temp.path().join(SYSTEM_FILE).exists());
        assert!(!temp.path().join(STAGE_FILE).exists());
    }
}
