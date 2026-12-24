// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Operations anchored to an opened, private audit-export directory.
//!
//! The initial path must have trusted ancestry: `O_NOFOLLOW` rejects a link
//! only at its final component, not symlinks or substitutions in ancestors
//! during that initial open. Once opened, every child operation and directory
//! sync uses the held descriptor, even if the directory is renamed afterward.
//! Callers must serialize state transactions and orphan cleanup; exclusive
//! stage creation does not provide a transaction-wide multi-writer lock.

use std::ffi::{CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// A directory owned by this process's effective UID, with no permissions
/// outside owner `rwx`. Opening it establishes the anchor for all operations.
pub(crate) struct SecureDirectory {
    directory: File,
}

impl SecureDirectory {
    /// Identity of the held directory, not a fresh pathname lookup. Callers
    /// can detect namespace aliases before modifying a child entry.
    pub(crate) fn identity(&self) -> io::Result<(u64, u64)> {
        let metadata = self.directory.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    /// Existing child-entry identity without opening it or following a link.
    /// This also catches case-folded aliases on case-insensitive filesystems.
    pub(crate) fn child_identity(&self, name: &OsStr) -> io::Result<Option<(u64, u64)>> {
        // libc's dev_t/ino_t widths and signedness vary across Unix targets;
        // normalize to the same u64 representation as Rust MetadataExt.
        #[allow(clippy::unnecessary_cast)]
        let identity = |stat: libc::stat| (stat.st_dev as u64, stat.st_ino as u64);
        Ok(self.child_stat(name)?.map(identity))
    }

    /// Size of an existing child entry, without opening or following it.
    pub(crate) fn child_size(&self, name: &OsStr) -> io::Result<Option<u64>> {
        Ok(self
            .child_stat(name)?
            .map(|stat| u64::try_from(stat.st_size).unwrap_or(0)))
    }

    fn child_stat(&self, name: &OsStr) -> io::Result<Option<libc::stat>> {
        let name = child_name(name)?;
        let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: fd/name remain live; fstatat initializes metadata on success,
        // retains no pointers, and AT_SYMLINK_NOFOLLOW inspects the entry only.
        let result = unsafe {
            libc::fstatat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                metadata.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: successful fstatat initialized the complete stat structure.
        Ok(Some(unsafe { metadata.assume_init() }))
    }

    /// Duplicate this already-resolved directory handle without walking its
    /// pathname again. The duplicate retains the same namespace anchor.
    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            directory: self.directory.try_clone()?,
        })
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = directory.metadata()?;
        // SAFETY: geteuid has no arguments, cannot fail and retains no memory.
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "audit directory must be private and owned by the process user",
            ));
        }
        Ok(Self { directory })
    }

    /// Open a child without following a final-component symlink or waiting on
    /// a FIFO. The caller must check the returned file's type, ownership, link
    /// count and permissions before reading sensitive data.
    pub(crate) fn open_read(&self, name: &OsStr) -> io::Result<File> {
        self.open_child(
            name,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    }

    /// Create a new 0600 stage file (subject to a stricter umask). An existing
    /// file, directory or link is never opened or truncated.
    pub(crate) fn create_stage(&self, name: &OsStr) -> io::Result<File> {
        self.open_child(
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    }

    /// Open an append-only log; callers validate the opened file's metadata.
    pub(crate) fn open_append(&self, name: &OsStr) -> io::Result<File> {
        self.open_child(
            name,
            libc::O_WRONLY
                | libc::O_APPEND
                | libc::O_CREAT
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | libc::O_CLOEXEC,
        )
    }

    fn open_child(&self, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        let name = child_name(name)?;
        // SAFETY: the directory descriptor and NUL-terminated child name are
        // live for this call. openat retains no pointers. The mode argument is
        // supplied with C integer promotion and used only with O_CREAT.
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                flags,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a new owned descriptor; from_raw_fd takes
        // its sole ownership, ensuring it is closed on every subsequent path.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Atomically replace one child entry with another within this directory.
    pub(crate) fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let from = child_name(from)?;
        let to = child_name(to)?;
        let fd = self.directory.as_raw_fd();
        // SAFETY: fd and both NUL-terminated names remain live for this call;
        // renameat retains no pointers and both names are single components.
        let result = unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) };
        syscall_result(result)
    }

    /// Remove a child entry without following links. Directories are refused.
    pub(crate) fn remove(&self, name: &OsStr) -> io::Result<()> {
        let name = child_name(name)?;
        // SAFETY: the directory descriptor and NUL-terminated name are live;
        // unlinkat retains no pointers. Flags zero means unlink, not rmdir.
        let result = unsafe { libc::unlinkat(self.directory.as_raw_fd(), name.as_ptr(), 0) };
        syscall_result(result)
    }

    /// Sync the same opened directory used by child operations.
    pub(crate) fn sync(&self) -> io::Result<()> {
        self.directory.sync_all()
    }
}

fn child_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "audit filename must be one normal path component",
        ));
    }
    CString::new(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "audit filename contains NUL"))
}

fn syscall_result(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use tempfile::TempDir;

    fn private_directory(path: &Path) {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }

    fn private_temp_directory() -> TempDir {
        let temp = TempDir::new().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        temp
    }

    fn file_contents(dir: &SecureDirectory, name: &str) -> Vec<u8> {
        let mut content = Vec::new();
        dir.open_read(OsStr::new(name))
            .unwrap()
            .read_to_end(&mut content)
            .unwrap();
        content
    }

    #[test]
    fn all_operations_remain_anchored_after_directory_rename() {
        let temp = private_temp_directory();
        let original = temp.path().join("audit");
        let moved = temp.path().join("moved");
        private_directory(&original);
        let dir = SecureDirectory::open(&original).unwrap();
        fs::rename(&original, &moved).unwrap();
        private_directory(&original);
        fs::write(original.join("state"), b"replacement").unwrap();
        fs::write(original.join("stage"), b"do not truncate").unwrap();
        let mut stage = dir.create_stage(OsStr::new("stage")).unwrap();
        stage.write_all(b"anchored").unwrap();
        stage.sync_all().unwrap();
        dir.rename(OsStr::new("stage"), OsStr::new("state"))
            .unwrap();
        dir.sync().unwrap();
        assert_eq!(file_contents(&dir, "state"), b"anchored");
        assert_eq!(fs::read(moved.join("state")).unwrap(), b"anchored");
        assert_eq!(fs::read(original.join("state")).unwrap(), b"replacement");
        assert_eq!(
            fs::read(original.join("stage")).unwrap(),
            b"do not truncate"
        );
        dir.remove(OsStr::new("state")).unwrap();
        dir.sync().unwrap();
        assert!(!moved.join("state").exists());
        assert_eq!(fs::read(original.join("state")).unwrap(), b"replacement");
    }

    #[test]
    fn operations_and_sync_survive_ancestor_rename_and_path_replacement() {
        let temp = private_temp_directory();
        let parent = temp.path().join("parent");
        let moved = temp.path().join("moved");
        private_directory(&parent);
        private_directory(&parent.join("audit"));
        let dir = SecureDirectory::open(&parent.join("audit")).unwrap();
        fs::rename(&parent, &moved).unwrap();
        // Neither child operations nor sync should try to reopen this path.
        fs::write(&parent, b"not a directory").unwrap();
        dir.create_stage(OsStr::new("stage"))
            .unwrap()
            .write_all(b"still anchored")
            .unwrap();
        dir.rename(OsStr::new("stage"), OsStr::new("state"))
            .unwrap();
        dir.sync().unwrap();
        assert_eq!(file_contents(&dir, "state"), b"still anchored");
        assert_eq!(
            fs::read(moved.join("audit/state")).unwrap(),
            b"still anchored"
        );
        dir.remove(OsStr::new("state")).unwrap();
        dir.sync().unwrap();
        assert!(!moved.join("audit/state").exists());
        assert_eq!(fs::read(parent).unwrap(), b"not a directory");
    }

    #[test]
    fn stage_creation_never_follows_links_or_truncates_existing_files() {
        let temp = private_temp_directory();
        let dir = SecureDirectory::open(temp.path()).unwrap();
        fs::write(temp.path().join("target"), b"keep").unwrap();
        fs::write(temp.path().join("existing"), b"old stage").unwrap();
        std::os::unix::fs::symlink("target", temp.path().join("link")).unwrap();
        for name in ["existing", "link"] {
            assert_eq!(
                dir.create_stage(OsStr::new(name)).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
        }
        assert!(dir.open_read(OsStr::new("link")).is_err());
        assert_eq!(fs::read(temp.path().join("target")).unwrap(), b"keep");
        assert_eq!(
            fs::read(temp.path().join("existing")).unwrap(),
            b"old stage"
        );
        dir.remove(OsStr::new("link")).unwrap();
        assert_eq!(fs::read(temp.path().join("target")).unwrap(), b"keep");
    }

    #[test]
    fn invalid_child_names_are_rejected_by_every_operation() {
        let temp = private_temp_directory();
        let dir = SecureDirectory::open(temp.path()).unwrap();
        for name in [
            "",
            ".",
            "..",
            "../outside",
            "child/file",
            "/absolute",
            "bad\0name",
        ] {
            let name = OsStr::new(name);
            assert_eq!(
                dir.open_read(name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                dir.create_stage(name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                dir.rename(name, OsStr::new("valid")).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                dir.rename(OsStr::new("valid"), name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                dir.remove(name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn directory_open_rejects_links_files_and_nonprivate_permissions() {
        let temp = private_temp_directory();
        let private = temp.path().join("private");
        private_directory(&private);
        std::os::unix::fs::symlink(&private, temp.path().join("link")).unwrap();
        fs::write(temp.path().join("file"), b"x").unwrap();
        assert!(SecureDirectory::open(&temp.path().join("link")).is_err());
        assert!(SecureDirectory::open(&temp.path().join("file")).is_err());
        for mode in [0o701, 0o710, 0o750, 0o777] {
            fs::set_permissions(&private, fs::Permissions::from_mode(mode)).unwrap();
            assert!(SecureDirectory::open(&private).is_err());
        }
        fs::set_permissions(&private, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(SecureDirectory::open(&private).is_ok());
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn created_stage_is_private_and_descriptors_are_close_on_exec() {
        let temp = private_temp_directory();
        let dir = SecureDirectory::open(temp.path()).unwrap();
        let stage = dir.create_stage(OsStr::new("stage")).unwrap();
        assert_eq!(stage.metadata().unwrap().mode() & 0o077, 0);
        let read = dir.open_read(OsStr::new("stage")).unwrap();
        for file in [&dir.directory, &stage, &read] {
            // SAFETY: each descriptor is live; F_GETFD takes no extra argument
            // and neither retains pointers nor changes descriptor ownership.
            let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0);
            assert_ne!(flags & libc::FD_CLOEXEC, 0);
        }
    }

    #[test]
    fn removing_a_directory_is_not_recursive() {
        let temp = private_temp_directory();
        let dir = SecureDirectory::open(temp.path()).unwrap();
        private_directory(&temp.path().join("child"));
        assert!(dir.remove(OsStr::new("child")).is_err());
        assert!(temp.path().join("child").is_dir());
    }
}
