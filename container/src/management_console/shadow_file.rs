// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Filesystem adapter for the existing auth atomic-shadow contract. Child
//! namespace operations are anchored to one private directory descriptor.
//! Initial path ancestry must be trusted, and this standalone console owns
//! shadow writes exclusively; no concurrent account-management process may
//! write the same file during its lifetime.

use crate::audit_export_runtime::{
    ensure_directory, secure_dir::SecureDirectory, validate_sensitive_file,
};
use smallaios_audit_export::immudb::atomic_state::{commit_state, AtomicStateBackend};
use smallaios_auth::atomic_write::{AtomicWriteError, AtomicWriter};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(super) struct ShadowFile {
    path: PathBuf,
    parent: PathBuf,
    name: OsString,
    stage_name: OsString,
    dir: SecureDirectory,
    /// Fail the parent sync that follows the rename.
    #[cfg(test)]
    pub(super) fail_parent_sync: bool,
}

/// The new file is in place, but its directory entry may not survive a crash.
const UNCERTAIN: AtomicWriteError = AtomicWriteError::Io(
    "password file was replaced but not confirmed on disk; the new password may already be active",
);
const UNCHANGED: AtomicWriteError =
    AtomicWriteError::Io("password file could not be replaced; the password is unchanged");

impl ShadowFile {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| io::Error::other("shadow requires an explicit parent directory"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("invalid shadow filename"))?;
        ensure_directory(parent).map_err(|e| io::Error::other(format!("auth directory: {e:?}")))?;
        let dir = SecureDirectory::open(parent)?;
        let mut stage_name = name.to_owned();
        stage_name.push(".tmp");
        Ok(Self {
            path: path.to_owned(),
            parent: parent.to_owned(),
            name: name.to_owned(),
            stage_name,
            dir,
            #[cfg(test)]
            fail_parent_sync: false,
        })
    }

    pub(super) fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let file = match self.dir.open_read(&self.name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut file = validate_sensitive_file(file, &self.path)
            .map_err(|e| io::Error::other(format!("unsafe shadow file: {e:?}")))?;
        let mut contents = Vec::new();
        file.read_to_end(&mut contents)?;
        Ok(Some(contents))
    }

    pub(super) fn path_str(&self) -> io::Result<&str> {
        self.path
            .to_str()
            .ok_or_else(|| io::Error::other("shadow path is not UTF-8"))
    }

    pub(super) fn cleanup(&self) -> io::Result<()> {
        let file = match self.dir.open_read(&self.stage_name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        validate_sensitive_file(file, &self.parent.join(&self.stage_name))
            .map_err(|e| io::Error::other(format!("unsafe orphan shadow: {e:?}")))?;
        self.dir.remove(&self.stage_name)?;
        self.dir.sync()
    }
}

impl AtomicWriter for ShadowFile {
    fn write_atomic(&self, path: &str, contents: &[u8]) -> Result<(), AtomicWriteError> {
        if Path::new(path) != self.path {
            return Err(AtomicWriteError::InvalidPath);
        }
        let mut backend = ShadowCommit {
            store: self,
            file: None,
            renamed: false,
        };
        let result = commit_state(&mut backend, contents);
        if result.is_err() && backend.file.is_some() && !backend.renamed {
            let _ = self.dir.remove(&self.stage_name);
        }
        // A parent-sync failure after rename is still failure. Never revert
        // the complete new file; the console must not authorize commands or
        // clear a password-change gate after an unacknowledged write. The
        // trait promises an untouched file on error and has no outcome for
        // this case, so the reason shown to the operator carries it.
        result.map_err(|_| {
            if backend.renamed {
                UNCERTAIN
            } else {
                UNCHANGED
            }
        })
    }

    fn cleanup_orphan_tmp(&self, parent_dir: &str) -> Result<(), AtomicWriteError> {
        if Path::new(parent_dir) != self.parent {
            return Err(AtomicWriteError::InvalidPath);
        }
        self.cleanup()
            .map_err(|_| AtomicWriteError::Io("shadow orphan cleanup failure"))
    }
}

struct ShadowCommit<'a> {
    store: &'a ShadowFile,
    file: Option<File>,
    renamed: bool,
}

impl AtomicStateBackend for ShadowCommit<'_> {
    type Error = io::Error;

    fn write_stage(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file = Some(self.store.dir.create_stage(&self.store.stage_name)?);
        self.file
            .as_mut()
            .expect("stage just created")
            .write_all(bytes)
    }

    fn sync_stage(&mut self) -> io::Result<()> {
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::other("missing shadow stage"))?
            .sync_all()
    }

    fn rename_stage(&mut self) -> io::Result<()> {
        self.store
            .dir
            .rename(&self.store.stage_name, &self.store.name)?;
        self.renamed = true;
        Ok(())
    }

    fn sync_parent(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if self.store.fail_parent_sync {
            return Err(io::Error::other("injected parent sync failure"));
        }
        self.store.dir.sync()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tempfile::TempDir;

    #[test]
    fn shadow_round_trip_and_orphan_cleanup_are_private_and_exact() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("auth/shadow");
        let store = ShadowFile::open(&path).unwrap();
        assert!(store.read().unwrap().is_none());
        store
            .write_atomic(store.path_str().unwrap(), b"old")
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        fs::write(path.with_extension("tmp"), b"partial").unwrap();
        fs::set_permissions(
            path.with_extension("tmp"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert!(store
            .write_atomic(store.path_str().unwrap(), b"new")
            .is_err());
        assert_eq!(store.read().unwrap().unwrap(), b"old");
        store.cleanup().unwrap();
        store
            .write_atomic(store.path_str().unwrap(), b"new")
            .unwrap();
        assert_eq!(store.read().unwrap().unwrap(), b"new");
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn insecure_and_linked_shadow_is_never_read_or_followed() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("auth/shadow");
        let store = ShadowFile::open(&path).unwrap();
        fs::write(&path, b"private").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.read().is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(temp.path().join("outside"), &path).unwrap();
        assert!(store.read().is_err());
        assert!(!temp.path().join("outside").exists());
    }

    #[test]
    fn writer_rejects_other_paths_and_keeps_existing_stage() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("auth/shadow");
        let store = ShadowFile::open(&path).unwrap();
        assert_eq!(
            store.write_atomic("/other", b"x"),
            Err(AtomicWriteError::InvalidPath)
        );
        assert_eq!(
            store.cleanup_orphan_tmp("/other"),
            Err(AtomicWriteError::InvalidPath)
        );
        let stage = path.with_extension("tmp");
        fs::write(&stage, b"do not truncate").unwrap();
        assert!(store
            .write_atomic(store.path_str().unwrap(), b"new")
            .is_err());
        assert_eq!(fs::read(stage).unwrap(), b"do not truncate");
    }
}
