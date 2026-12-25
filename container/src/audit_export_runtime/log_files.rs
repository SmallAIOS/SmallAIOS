// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The files behind the local audit log: `log.jsonl`, its older parts
//! `log.<n>.jsonl` (1 is the newest), and the switch from one to the next.
//!
//! There is no separate state file. After an interruption, which files exist
//! says how far a rotation got (design D2 of `audit-log-rotation-v1`).
use super::local_audit::decode_record;
use super::{ensure_directory, validate_sensitive_file, SecureDirectory};
use smallaios_audit_export::config::Config;
use smallaios_mgmt::audit::chain::compute_hash;
use smallaios_mgmt::audit::{ArchiveEntry, ChainHead};
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, JsonValue, RotationPolicy, AUDIT_RING_RECORD_BUDGET_BYTES,
};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

pub(super) const ROTATED: &str = "audit_log_rotated";
const ACTIVE: &str = "log.jsonl";
/// The next active file until it takes over. Its first line is complete and
/// synced before any existing file is renamed.
const STAGE: &str = "log.jsonl.new";
const LOCK: &str = "log.lock";
/// Archive numbers looked for on disk. Our own never exceed `keep_archives`.
const HIGHEST_ARCHIVE: u32 = 99;

/// Why the next file could not take over.
pub(super) enum SwitchError {
    /// The current file is still the active one.
    Kept(io::Error),
    /// The current file was moved aside and could not be moved back.
    Lost(io::Error),
}

pub(super) struct LogFiles {
    dir: SecureDirectory,
    path: PathBuf,
    /// Held for the lifetime of the log. `log.jsonl` cannot carry this lock
    /// alone, because a rotation replaces it.
    _lock: File,
    pub(super) policy: RotationPolicy,
    /// Newest first.
    archives: Vec<ArchiveEntry>,
    /// The last look at the directory failed, so `archives` may be wrong.
    outdated: bool,
    /// Called before each change on disk. An error is returned in its place.
    #[cfg(test)]
    pub(super) hook: Option<Box<dyn FnMut(&'static str) -> io::Result<()> + Send>>,
}

impl LogFiles {
    /// Take exclusive ownership of the log at `active`, before looking at any
    /// other name, and settle an interrupted rotation.
    pub(super) fn claim(active: &Path) -> io::Result<Self> {
        let parent = active
            .parent()
            .ok_or_else(|| invalid("audit parent missing"))?;
        if active.file_name() != Some(OsStr::new(ACTIVE)) {
            return Err(invalid("audit filename must be log.jsonl"));
        }
        ensure_directory(parent).map_err(|_| invalid("audit directory initialization"))?;
        let dir = SecureDirectory::open(parent)?;
        let lock = checked(dir.open_append(OsStr::new(LOCK))?, &parent.join(LOCK))?;
        own(&lock, active)?;
        let mut files = Self {
            dir,
            path: parent.to_owned(),
            _lock: lock,
            policy: policy(),
            archives: Vec::new(),
            outdated: false,
            #[cfg(test)]
            hook: None,
        };
        files.scan()?;
        files.settle()?;
        Ok(files)
    }

    /// Open the active file for appending. It is created only for a new log.
    pub(super) fn open_active(&self) -> io::Result<File> {
        let path = self.path.join(ACTIVE);
        let file = checked(self.dir.open_append(OsStr::new(ACTIVE))?, &path)?;
        // Builds without `log.lock` lock this file instead.
        own(&file, &path)?;
        self.dir.sync()?; // make creation durable before acknowledging a record
        Ok(file)
    }

    pub(super) fn read_active(&self) -> io::Result<File> {
        checked(
            self.dir.open_read(OsStr::new(ACTIVE))?,
            &self.path.join(ACTIVE),
        )
    }

    /// The active file must continue the newest archive, if that is present.
    /// `first` is the active file's first record, if it has one.
    pub(super) fn check_continuity(&self, first: Option<&AuditRecord>) -> io::Result<()> {
        let Some(newest) = self.archives.first() else {
            return Ok(());
        };
        let fits = match first {
            // An older part was kept, but the parts after it are gone.
            Some(record) if newest.number != 1 => rotation_origin(record).is_some(),
            Some(record) => self.last_hash(&newest.name)? == record.prev_hash,
            None => false,
        };
        if fits {
            return Ok(());
        }
        Err(self.refusal(&format!(
            "{ACTIVE} does not continue {}; restore the matching file, or move \
             every older log.<n>.jsonl out of the directory",
            newest.name
        )))
    }

    pub(super) fn archives(&mut self) -> io::Result<&[ArchiveEntry]> {
        if self.outdated {
            self.scan()?;
        }
        Ok(&self.archives)
    }

    /// Create the next file, empty and locked.
    pub(super) fn stage(&mut self) -> io::Result<File> {
        self.discard_stage()?;
        self.step("create")?;
        let path = self.path.join(STAGE);
        let file = checked(self.dir.open_append(OsStr::new(STAGE))?, &path)?;
        if file.metadata()?.len() != 0 {
            return Err(invalid("next audit file is not empty"));
        }
        own(&file, &path)?;
        Ok(file)
    }

    /// Write the first line of `stage` and make it the active file. The
    /// directory syncs keep a later rename from reaching the disk before an
    /// earlier one.
    pub(super) fn switch(&mut self, stage: &mut File, line: &str) -> Result<(), SwitchError> {
        self.prepare(stage, line).map_err(SwitchError::Kept)?;
        let current = self.identity(ACTIVE).map_err(SwitchError::Kept)?;
        let first = archive_name(1);
        let archived = self
            .step("archive")
            .and_then(|()| self.dir.rename(OsStr::new(ACTIVE), OsStr::new(&first)));
        // A network filesystem can report a failure for a rename it carried
        // out. Only the unmoved file may be written to again.
        let activated = match archived {
            Err(error) if self.identity(ACTIVE).is_ok_and(|now| now == current) => {
                return Err(SwitchError::Kept(error));
            }
            archived => archived
                .and_then(|()| self.sync_dir("sync archive"))
                .and_then(|()| self.step("activate"))
                .and_then(|()| self.dir.rename(OsStr::new(STAGE), OsStr::new(ACTIVE))),
        };
        if let Err(error) = activated {
            // Records must not follow in a file that a restart would treat as
            // an archive, so the way back has to be durable too.
            let undone = self
                .step("undo")
                .and_then(|()| self.dir.rename(OsStr::new(&first), OsStr::new(ACTIVE)))
                .and_then(|()| self.sync_dir("sync undo"));
            return Err(match undone {
                Ok(()) => SwitchError::Kept(error),
                Err(_) => SwitchError::Lost(error),
            });
        }
        // If this sync fails, a restart finds the state before the last rename
        // and completes it. Nothing is lost, so the switch stands.
        let _ = self.sync_dir("sync active");
        let _ = self.scan(); // on failure, `archives` looks again
        Ok(())
    }

    fn prepare(&mut self, stage: &mut File, line: &str) -> io::Result<()> {
        self.step("write")?;
        stage.write_all(format!("{line}\n").as_bytes())?;
        self.step("sync next")?;
        stage.sync_all()?;
        let shifted = self.shift();
        // Also after a failure: some archives may have moved.
        self.scan()?;
        shifted?;
        self.sync_dir("sync shift")
    }

    /// Free number 1, and drop whatever would exceed `keep_archives`.
    fn shift(&mut self) -> io::Result<()> {
        // A rename replaces its target, so never act on a remembered list.
        self.scan()?;
        let keep = self.policy.keep_archives.max(1);
        let numbers: Vec<u32> = self.archives.iter().map(|a| a.number).collect();
        // Only an unbroken run from 1 has to move.
        let run = (1..)
            .take_while(|n| numbers.contains(n))
            .last()
            .unwrap_or(0);
        for number in numbers.iter().rev().copied() {
            if number > keep || (number == keep && run >= keep) {
                self.step("drop")?;
                self.dir.remove(OsStr::new(&archive_name(number)))?;
            }
        }
        for number in (1..=run.min(keep - 1)).rev() {
            self.step("shift")?;
            self.dir.rename(
                OsStr::new(&archive_name(number)),
                OsStr::new(&archive_name(number + 1)),
            )?;
        }
        Ok(())
    }

    pub(super) fn evict(&mut self, name: &str) -> io::Result<()> {
        self.step("evict")?;
        let removed = self
            .dir
            .remove(OsStr::new(name))
            .and_then(|()| self.dir.sync());
        self.scan()?;
        removed
    }

    pub(super) fn discard_stage(&mut self) -> io::Result<()> {
        if self.dir.child_identity(OsStr::new(STAGE))?.is_some() {
            self.step("discard")?;
            self.dir.remove(OsStr::new(STAGE))?;
        }
        Ok(())
    }

    fn identity(&self, name: &str) -> io::Result<Option<(u64, u64)>> {
        self.dir.child_identity(OsStr::new(name))
    }

    fn sync_dir(&mut self, step: &'static str) -> io::Result<()> {
        self.step(step)?;
        self.dir.sync()
    }

    /// Bring the directory back to one active file and its archives.
    fn settle(&mut self) -> io::Result<()> {
        let staged = self.identity(STAGE)?.is_some();
        if self.identity(ACTIVE)?.is_some() {
            if staged {
                // Normally the rotation stopped before the active file moved.
                // But an older build may have begun its own `log.jsonl` while
                // ours was away. Then the next file is the real continuation
                // and must survive, so look before deleting it.
                let _held = self.open_active()?;
                let first = read_record(&mut BufReader::new(self.read_active()?))?;
                if self.archives.first().is_some_and(|a| a.number == 1) {
                    self.check_continuity(first.as_ref())?;
                }
                self.discard_stage()?;
                self.dir.sync()?;
            }
            return Ok(());
        }
        if self.archives.is_empty() && !staged {
            return Ok(()); // a new log
        }
        if staged && self.archives.first().is_some_and(|a| a.number == 1) {
            let next = checked(
                self.dir.open_read(OsStr::new(STAGE))?,
                &self.path.join(STAGE),
            )?;
            let first = read_record(&mut BufReader::new(next)).ok().flatten();
            let last = self.last_hash(&archive_name(1))?;
            if first.is_some_and(|r| rotation_origin(&r).is_some() && r.prev_hash == last) {
                self.dir.rename(OsStr::new(STAGE), OsStr::new(ACTIVE))?;
                return self.dir.sync();
            }
        }
        Err(self.refusal(&format!(
            "{ACTIVE} is missing but older audit files exist; restore it, or move \
             every other log file out of the directory to begin a new chain"
        )))
    }

    fn scan(&mut self) -> io::Result<()> {
        self.outdated = true;
        self.step("scan")?;
        let mut found = Vec::new();
        for number in 1..=HIGHEST_ARCHIVE {
            let name = archive_name(number);
            if let Some(size_bytes) = self.dir.child_size(OsStr::new(&name))? {
                found.push(ArchiveEntry {
                    name,
                    size_bytes,
                    number,
                });
            }
        }
        self.archives = found;
        self.outdated = false;
        Ok(())
    }

    /// Hash of the last record in an archive, without reading the rest.
    fn last_hash(&self, name: &str) -> io::Result<ChainHead> {
        let mut file = checked(self.dir.open_read(OsStr::new(name))?, &self.path.join(name))?;
        let length = file.metadata()?.len();
        let window = length.min((AUDIT_RING_RECORD_BUDGET_BYTES + 2) as u64);
        file.seek(SeekFrom::Start(length - window))?;
        let mut tail = Vec::new();
        file.take(window).read_to_end(&mut tail)?;
        let damaged = || self.refusal(&format!("{name} does not end in a complete record"));
        if tail.pop() != Some(b'\n') {
            return Err(damaged());
        }
        let line = tail.rsplit(|byte| *byte == b'\n').next().unwrap_or(&tail);
        match decode_record(line) {
            Ok(record) if compute_hash(&record) == record.hash => Ok(record.hash),
            _ => Err(damaged()),
        }
    }

    fn refusal(&self, reason: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("audit log in {}: {reason}", self.path.display()),
        )
    }

    #[cfg(not(test))]
    fn step(&mut self, _name: &'static str) -> io::Result<()> {
        Ok(())
    }
    #[cfg(test)]
    fn step(&mut self, name: &'static str) -> io::Result<()> {
        self.hook.as_mut().map_or(Ok(()), |hook| hook(name))
    }
}

#[cfg(not(test))]
fn policy() -> RotationPolicy {
    RotationPolicy::v1_defaults()
}

/// Lets a live test rotate without writing 16 MiB. There is no such override
/// in a production build.
#[cfg(test)]
pub(super) static TEST_ROTATE_SIZE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(RotationPolicy::v1_defaults().rotate_size_bytes);
#[cfg(test)]
fn policy() -> RotationPolicy {
    RotationPolicy {
        rotate_size_bytes: TEST_ROTATE_SIZE.load(std::sync::atomic::Ordering::Relaxed),
        ..RotationPolicy::v1_defaults()
    }
}

/// The record count before a rotation record, or `None` for other records.
pub(super) fn rotation_origin(record: &AuditRecord) -> Option<u64> {
    match &record.action {
        AuditAction::CustomWithExtra { name, extra } if name == ROTATED => {
            match extra.get("previous_records") {
                Some(JsonValue::UInt(count)) => Some(*count),
                Some(JsonValue::Int(count)) => u64::try_from(*count).ok(),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) fn is_rotation(record: &AuditRecord) -> bool {
    matches!(&record.action, AuditAction::CustomWithExtra { name, .. } if name == ROTATED)
}

/// The next complete line as a record, or `None` at the end of the file.
pub(super) fn read_record(reader: &mut impl BufRead) -> io::Result<Option<AuditRecord>> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take((AUDIT_RING_RECORD_BUDGET_BYTES + 2) as u64)
        .read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if read > AUDIT_RING_RECORD_BUDGET_BYTES + 1 || line.pop() != Some(b'\n') {
        return Err(invalid(
            "oversized or interrupted audit record; refusing to reset chain",
        ));
    }
    decode_record(&line).map(Some)
}

/// Rotation creates, renames and deletes files in the log's directory, so no
/// file the exporter is configured to use may be there. `config_file` is the
/// TOML at `<data>/audit_export/immudb.toml`; the log is in `<data>/audit`.
pub(super) fn reject_paths_beside_log(config: &Config, config_file: &Path) -> io::Result<()> {
    let data = config_file.parent().and_then(Path::parent);
    let logs = data
        .ok_or_else(|| invalid("audit data root"))?
        .join("audit");
    for path in [
        &config.token_path,
        &config.state_path,
        &config.trust_store_path,
    ] {
        let Some(parent) = Path::new(path).parent() else {
            continue;
        };
        // Also compare resolved paths: the directory may have another name.
        let same = match (parent.canonicalize(), logs.canonicalize()) {
            (Ok(parent), Ok(logs)) => parent == logs,
            _ => false,
        };
        if same || parent == logs {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "audit-export path {path} is in {}, which belongs to the audit log",
                    logs.display()
                ),
            ));
        }
    }
    Ok(())
}

fn archive_name(number: u32) -> String {
    format!("log.{number}.jsonl")
}

fn checked(file: File, path: &Path) -> io::Result<File> {
    validate_sensitive_file(file, path).map_err(|_| invalid("audit file permissions/type"))
}

/// Nonblocking exclusive ownership prevents two processes from replaying and
/// extending the same chain. The open file owns the lock.
fn own(file: &File, active: &Path) -> io::Result<()> {
    // SAFETY: the descriptor is live; flock retains no pointer.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other(format!(
            "audit log {} is in use by another process: only one enabled container \
             service or --management-console may own it; stop that process first",
            active.display()
        )));
    }
    Ok(())
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
    use super::super::local_audit::{
        lock, maintain_at, open, LocalRing, SharedRing, ROTATION_RETRY_NS,
    };
    use super::*;
    use crate::audit_export_runtime::config_surface;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    const HOUR_NS: u64 = 3600 * 1_000_000_000;
    /// Every step of a rotation that moves archives and drops the oldest.
    const STEPS: [&str; 10] = [
        "create",
        "write",
        "sync next",
        "drop",
        "shift",
        "sync shift",
        "archive",
        "sync archive",
        "activate",
        "sync active",
    ];

    struct Log {
        dir: tempfile::TempDir,
        ring: SharedRing,
    }

    impl Log {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().unwrap();
            let ring = Arc::new(Mutex::new(
                open(&dir.path().join("audit/log.jsonl")).unwrap(),
            ));
            Self { dir, ring }
        }
        fn audit(&self) -> PathBuf {
            self.dir.path().join("audit")
        }
        fn append(&self, count: usize, ts_ns: u64) {
            append(&mut lock(&self.ring).unwrap(), count, ts_ns);
        }
        fn files<T>(&self, act: impl FnOnce(&mut LogFiles) -> T) -> T {
            act(lock(&self.ring).unwrap().flusher_mut().files().unwrap())
        }
        /// Rotate by size: any file with more than its rotation record is due.
        fn rotate(&self, now_ns: u64) -> Option<String> {
            self.files(|f| f.policy.rotate_size_bytes = 1);
            maintain_at(&self.ring, now_ns)
        }
        fn position(&self) -> (ChainHead, u64) {
            let ring = lock(&self.ring).unwrap();
            (ring.chain_head(), ring.record_count())
        }
        fn close(self) -> tempfile::TempDir {
            self.dir
        }
    }

    fn append(ring: &mut LocalRing, count: usize, ts_ns: u64) {
        for _ in 0..count {
            let action = AuditAction::Custom("sample".into());
            let null = || JsonValue::Null;
            ring.append(config_surface::record(
                ts_ns,
                "kernel".into(),
                action,
                null(),
                null(),
                0,
            ))
            .unwrap();
        }
        ring.flush_now().unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != LOCK)
            .collect();
        names.sort();
        names
    }

    /// Records of the retained files, oldest first, as an auditor reads them.
    fn history(dir: &Path) -> Vec<AuditRecord> {
        let mut records = Vec::new();
        for number in (0..=HIGHEST_ARCHIVE).rev() {
            let name = if number == 0 {
                ACTIVE.into()
            } else {
                archive_name(number)
            };
            let Ok(file) = File::open(dir.join(name)) else {
                continue;
            };
            let mut reader = BufReader::new(file);
            while let Some(record) = read_record(&mut reader).unwrap() {
                records.push(record);
            }
        }
        for pair in records.windows(2) {
            assert_eq!(pair[1].prev_hash, pair[0].hash);
        }
        records
    }

    fn copy(from: &Path, to: &Path) {
        fs::create_dir(to).unwrap();
        fs::set_permissions(to, fs::Permissions::from_mode(0o700)).unwrap();
        for name in names(from) {
            fs::copy(from.join(&name), to.join(&name)).unwrap();
        }
    }

    fn reopen_error(dir: &tempfile::TempDir) -> String {
        match open(&dir.path().join("audit/log.jsonl")) {
            Ok(_) => panic!("the log must be refused"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn restart_after_rotation_continues_numbers_and_chain() {
        let log = Log::new();
        log.append(500, 1);
        assert_eq!(log.rotate(2), None);
        log.append(2, 3);
        let (head, count) = log.position();
        assert_eq!(count, 503);
        assert_eq!(names(&log.audit()), ["log.1.jsonl", "log.jsonl"]);
        for name in names(&log.audit()) {
            let mode = fs::metadata(log.audit().join(name)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o7777, 0o600);
        }
        let dir = log.close();
        let mut ring = open(&dir.path().join("audit/log.jsonl")).unwrap();
        assert_eq!((ring.chain_head(), ring.record_count()), (head, 503));
        // Only the active file was read.
        assert_eq!(ring.len(), 3);
        append(&mut ring, 1, 4);
        assert_eq!(ring.record_count(), 504);

        let records = history(&dir.path().join("audit"));
        assert_eq!(records.len(), 504);
        assert_eq!(rotation_origin(&records[500]), Some(500));
        let AuditAction::CustomWithExtra { extra, .. } = &records[500].action else {
            panic!("rotation record expected");
        };
        assert_eq!(extra.get("reason"), Some(&JsonValue::string("size")));
        assert_eq!(records[500].who, "kernel");
    }

    #[test]
    fn rotation_keeps_the_configured_number_of_archives() {
        let log = Log::new();
        log.files(|f| f.policy.keep_archives = 3);
        for round in 0..6 {
            log.append(2, round);
            assert_eq!(log.rotate(round), None);
        }
        assert_eq!(
            names(&log.audit()),
            ["log.1.jsonl", "log.2.jsonl", "log.3.jsonl", "log.jsonl"]
        );
        // Six rounds of two records and one rotation record each.
        assert_eq!(log.position().1, 18);
        // The newest archive has the highest numbers.
        let records = history(&log.audit());
        assert_eq!(records.last().unwrap().hash, log.position().0);
        assert_eq!(rotation_origin(records.last().unwrap()), Some(17));
        // Nothing but its rotation record: no further rotation.
        assert_eq!(log.rotate(9), None);
        assert_eq!(log.position().1, 18);
    }

    #[test]
    fn age_rotates_a_used_log_but_not_an_idle_one() {
        let log = Log::new();
        log.append(1, 10 * HOUR_NS);
        maintain_at(&log.ring, 10 * HOUR_NS);
        maintain_at(&log.ring, 34 * HOUR_NS - 1);
        assert_eq!(log.position().1, 1);
        // The clock stepped back: age is zero, not huge.
        maintain_at(&log.ring, HOUR_NS);
        assert_eq!(log.position().1, 1);
        assert_eq!(maintain_at(&log.ring, 34 * HOUR_NS), None);
        assert_eq!(log.position().1, 2);
        maintain_at(&log.ring, 500 * HOUR_NS);
        assert_eq!(log.position().1, 2, "an idle log does not rotate");
        // The age of the new file counts from its rotation record, also after
        // a restart.
        log.append(1, 40 * HOUR_NS);
        let dir = log.close();
        let ring = Arc::new(Mutex::new(
            open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        maintain_at(&ring, 58 * HOUR_NS - 1);
        assert_eq!(lock(&ring).unwrap().record_count(), 3);
        maintain_at(&ring, 58 * HOUR_NS);
        assert_eq!(lock(&ring).unwrap().record_count(), 4);
    }

    #[test]
    fn failsafe_deletes_the_oldest_archives_until_the_total_fits() {
        let log = Log::new();
        for round in 0..4 {
            log.append(3, round);
            log.rotate(round);
        }
        assert_eq!(names(&log.audit()).len(), 5);
        let size = |name: &str| fs::metadata(log.audit().join(name)).unwrap().len();
        let limit = size("log.jsonl") + size("log.1.jsonl") + size("log.2.jsonl");
        log.files(|f| f.policy.max_total_disk_bytes = limit);
        maintain_at(&log.ring, 9);
        assert_eq!(
            names(&log.audit()),
            ["log.1.jsonl", "log.2.jsonl", "log.jsonl"]
        );
        // Without archives there is nothing left to give up.
        log.files(|f| f.policy.max_total_disk_bytes = 1);
        assert_eq!(maintain_at(&log.ring, 9), None);
        assert_eq!(names(&log.audit()), ["log.jsonl"]);
        log.append(1, 9);
        let (head, count) = log.position();
        let dir = log.close();
        let ring = open(&dir.path().join("audit/log.jsonl")).unwrap();
        assert_eq!((ring.chain_head(), ring.record_count()), (head, count));
    }

    /// A log whose next rotation passes every step of [`STEPS`].
    fn full_log() -> Log {
        let log = Log::new();
        log.files(|f| f.policy.keep_archives = 2);
        for round in 0..2 {
            log.append(3, round);
            assert_eq!(log.rotate(round), None);
        }
        log.append(3, 5);
        log
    }

    #[test]
    fn a_failure_at_any_step_keeps_every_record_and_is_retried() {
        for failing in STEPS {
            let log = full_log();
            let before = log.position();
            log.files(|f| {
                f.hook = Some(Box::new(move |step| {
                    if step == failing {
                        return Err(io::Error::other(format!("injected at {step}")));
                    }
                    Ok(())
                }));
            });
            let reported = log.rotate(6);
            // The last sync is not needed for the switch to hold.
            let switched = failing == "sync active";
            assert_eq!(reported.is_none(), switched, "{failing}");
            if let Some(line) = reported {
                assert!(line.contains(&format!("injected at {failing}")), "{line}");
                assert!(line.contains("auditing continues"), "{line}");
                assert_eq!(log.position(), before);
                assert!(!log.audit().join(STAGE).exists(), "{failing}");
            }
            // Records keep going to the active file, in order.
            log.append(2, 7);
            let (head, count) = log.position();
            assert_eq!(history(&log.audit()).last().unwrap().hash, head);

            // Not again before the pause is over, then once more, silently.
            if !switched {
                let hook = log.files(|f| f.hook.take());
                assert_eq!(log.rotate(ROTATION_RETRY_NS), None);
                assert_eq!(log.position().1, count, "{failing}: too early");
                log.files(|f| f.hook = hook);
                assert_eq!(log.rotate(HOUR_NS), None, "{failing}");
                assert_eq!(log.position().1, count, "{failing}");
                log.files(|f| f.hook = None);
                assert_eq!(log.rotate(2 * HOUR_NS), None);
                assert_eq!(log.position().1, count + 1, "{failing}");
            }
            let at = log.position();
            let dir = log.close();
            let ring = open(&dir.path().join("audit/log.jsonl")).unwrap();
            assert_eq!((ring.chain_head(), ring.record_count()), at, "{failing}");
        }
    }

    #[test]
    fn a_switch_that_cannot_be_undone_stops_auditing_until_a_restart() {
        for failing_undo in ["undo", "sync undo"] {
            let log = full_log();
            let (_, count) = log.position();
            log.files(|f| {
                f.hook = Some(Box::new(move |step| {
                    if step == "activate" || step == failing_undo {
                        return Err(io::Error::other("injected"));
                    }
                    Ok(())
                }));
            });
            let line = log.rotate(6).unwrap();
            assert!(line.contains("until a restart"), "{line}");
            let mut ring = lock(&log.ring).unwrap();
            assert!(ring
                .append(config_surface::record(
                    7,
                    "kernel".into(),
                    AuditAction::AuthLogin,
                    JsonValue::Null,
                    JsonValue::Null,
                    0,
                ))
                .is_err());
            assert_eq!(ring.record_count(), count);
            drop(ring);
            assert_eq!(log.rotate(HOUR_NS), None);
            // The restart completes the rotation, or finds it undone.
            let dir = log.close();
            let ring = open(&dir.path().join("audit/log.jsonl")).unwrap();
            let expected = if failing_undo == "undo" {
                count + 1
            } else {
                count
            };
            assert_eq!(ring.record_count(), expected);
            history(&dir.path().join("audit"));
        }
    }

    #[test]
    fn a_crash_at_any_step_loses_repeats_and_renumbers_nothing() {
        let log = full_log();
        let (_, count) = log.position();
        let before = history(&log.audit());
        // A copy of the directory as it is before each step.
        let copies = tempfile::TempDir::new().unwrap();
        let (source, target) = (log.audit(), copies.path().to_owned());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let steps = Arc::clone(&seen);
        log.files(|f| {
            f.hook = Some(Box::new(move |step| {
                if step == "scan" {
                    return Ok(());
                }
                fs::create_dir(target.join(step)).unwrap();
                copy(&source, &target.join(step).join("audit"));
                steps.lock().unwrap().push(step);
                Ok(())
            }));
        });
        assert_eq!(log.rotate(6), None);
        assert_eq!(*seen.lock().unwrap(), STEPS);

        // Archive 2 may be gone: `keep_archives` deletes it.
        let retained = before.iter().position(|r| rotation_origin(r) == Some(3));
        let kept = &before[retained.unwrap()..];
        for step in STEPS {
            let audit = copies.path().join(step).join("audit");
            let mut ring = open(&audit.join(ACTIVE)).unwrap_or_else(|e| panic!("{step}: {e}"));
            let done = matches!(step, "sync archive" | "activate" | "sync active");
            assert_eq!(ring.record_count(), count + u64::from(done), "{step}");
            append(&mut ring, 1, 8);
            let after = history(&audit);
            let start = after.iter().position(|r| *r == kept[0]).expect(step);
            assert_eq!(&after[start..start + kept.len()], kept, "{step}");
            assert_eq!(after.len(), start + kept.len() + usize::from(done) + 1);
            assert!(!audit.join(STAGE).exists(), "{step}");
        }
    }

    #[test]
    fn an_outdated_archive_list_never_overwrites_an_archive() {
        for outdated in [0, 1] {
            let log = Log::new();
            for round in 0..3 {
                log.append(2, round);
                assert_eq!(log.rotate(round), None);
            }
            log.append(2, 5);
            // As after a rotation whose last look at the directory failed.
            log.files(|f| f.archives.truncate(outdated));
            assert_eq!(log.rotate(6), None);
            assert_eq!(names(&log.audit()).len(), 5);
            assert_eq!(history(&log.audit()).len() as u64, log.position().1);
        }
    }

    #[test]
    fn the_total_limit_counts_an_archive_that_a_failed_look_missed() {
        let log = full_log();
        let size = |name| fs::metadata(log.audit().join(name)).unwrap().len();
        let total = names(&log.audit()).iter().map(size).sum();
        let mut switched = false;
        log.files(|f| {
            f.policy.keep_archives = 8;
            f.policy.max_total_disk_bytes = total; // the rotation record exceeds it
            f.hook = Some(Box::new(move |step| {
                if step == "scan" && std::mem::take(&mut switched) {
                    return Err(io::Error::other("injected"));
                }
                switched |= step == "sync active";
                Ok(())
            }));
        });
        assert_eq!(log.rotate(6), None);
        assert_eq!(
            names(&log.audit()),
            ["log.1.jsonl", "log.2.jsonl", "log.jsonl"]
        );
    }

    #[test]
    fn exporter_files_are_never_accepted_in_the_log_directory() {
        let dir = tempfile::TempDir::new().unwrap();
        let config_file = config_surface::config_path(dir.path());
        let audit = dir.path().join("audit");
        let inside = |name: &str| audit.join(name).display().to_string();
        let set: [fn(&mut Config, String); 3] = [
            |c, path| c.token_path = path,
            |c, path| c.state_path = path,
            |c, path| c.trust_store_path = path,
        ];
        for set in set {
            for exists in [false, true] {
                if exists {
                    ensure_directory(&audit).unwrap();
                    std::os::unix::fs::symlink(&audit, dir.path().join("alias")).unwrap();
                    let mut config = Config::default();
                    set(
                        &mut config,
                        dir.path().join("alias/x").display().to_string(),
                    );
                    assert!(reject_paths_beside_log(&config, &config_file).is_err());
                    fs::remove_file(dir.path().join("alias")).unwrap();
                }
                for name in [STAGE, "log.3.jsonl", LOCK, "token"] {
                    let mut config = Config::default();
                    set(&mut config, inside(name));
                    let error = reject_paths_beside_log(&config, &config_file).unwrap_err();
                    assert!(error.to_string().contains("belongs to the audit log"));
                }
            }
            let mut config = Config::default();
            set(
                &mut config,
                dir.path().join("audit_export/x").display().to_string(),
            );
            reject_paths_beside_log(&config, &config_file).unwrap();
            fs::remove_dir(&audit).unwrap();
        }
    }

    #[test]
    fn a_rename_that_happened_despite_its_error_is_undone() {
        let log = full_log();
        let before = log.position();
        let audit = log.audit();
        log.files(|f| {
            f.hook = Some(Box::new(move |step| {
                if step == "archive" {
                    fs::rename(audit.join(ACTIVE), audit.join("log.1.jsonl")).unwrap();
                    return Err(io::Error::other("reported as failed"));
                }
                Ok(())
            }));
        });
        assert!(log.rotate(6).unwrap().contains("auditing continues"));
        assert_eq!(log.position(), before);
        log.append(2, 7);
        let at = log.position();
        let dir = log.close();
        let ring = open(&dir.path().join("audit/log.jsonl")).unwrap();
        assert_eq!((ring.chain_head(), ring.record_count()), at);
    }

    #[test]
    fn rotation_first_makes_the_current_file_durable() {
        let log = full_log();
        lock(&log.ring).unwrap().flusher_mut().fail_next_sync = true;
        let line = log.rotate(6).unwrap();
        assert!(line.contains("cannot sync the current file"), "{line}");
        assert!(line.contains("until a restart"), "{line}");
        let dir = log.close();
        assert_eq!(
            names(&dir.path().join("audit")),
            ["log.1.jsonl", "log.2.jsonl", "log.jsonl"]
        );
    }

    #[test]
    fn a_chain_begun_by_an_older_build_does_not_delete_the_real_next_file() {
        let log = full_log();
        let (_, count) = log.position();
        let (source, copies) = (log.audit(), tempfile::TempDir::new().unwrap());
        let target = copies.path().join("audit");
        let copied = target.clone();
        log.files(|f| {
            f.hook = Some(Box::new(move |step| {
                if step == "activate" {
                    copy(&source, &copied);
                }
                Ok(())
            }));
        });
        assert_eq!(log.rotate(6), None);
        // `log.jsonl` is away, and a build that creates it when missing starts.
        for foreign in [Vec::new(), history_from_zero()] {
            fs::write(target.join(ACTIVE), foreign).unwrap();
            fs::set_permissions(target.join(ACTIVE), fs::Permissions::from_mode(0o600)).unwrap();
            assert!(reopen_error(&copies).contains("does not continue log.1.jsonl"));
            assert!(target.join(STAGE).exists());
        }
        fs::remove_file(target.join(ACTIVE)).unwrap();
        let ring = open(&target.join(ACTIVE)).unwrap();
        assert_eq!(ring.record_count(), count + 1);
    }

    #[test]
    fn archives_may_be_moved_away_but_not_exchanged() {
        let log = full_log();
        let (head, count) = log.position();
        let audit = log.audit();
        let dir = log.close();
        let reopen = || open(&audit.join(ACTIVE)).map(|r| (r.chain_head(), r.record_count()));

        // The older archive is never opened.
        let mode = |bits| fs::Permissions::from_mode(bits);
        fs::set_permissions(audit.join("log.2.jsonl"), mode(0o000)).unwrap();
        assert_eq!(reopen().unwrap(), (head, count));
        fs::set_permissions(audit.join("log.2.jsonl"), mode(0o600)).unwrap();

        let newest = fs::read(audit.join("log.1.jsonl")).unwrap();
        fs::copy(audit.join("log.2.jsonl"), audit.join("log.1.jsonl")).unwrap();
        let error = reopen_error(&dir);
        assert!(error.contains("log.jsonl does not continue log.1.jsonl"));
        fs::write(audit.join("log.1.jsonl"), &newest[..newest.len() - 1]).unwrap();
        assert!(reopen_error(&dir).contains("log.1.jsonl does not end"));
        // Changed content under an unchanged hash field.
        let text = String::from_utf8(newest.clone()).unwrap();
        let last = text.trim_end().rfind("\"who\":\"kernel\"").unwrap();
        let edited = format!("{}\"who\":\"nobody\"{}", &text[..last], &text[last + 14..]);
        fs::write(audit.join("log.1.jsonl"), edited).unwrap();
        assert!(reopen_error(&dir).contains("log.1.jsonl does not end"));

        fs::remove_file(audit.join("log.1.jsonl")).unwrap();
        assert_eq!(reopen().unwrap(), (head, count));
        fs::remove_file(audit.join("log.2.jsonl")).unwrap();
        assert_eq!(reopen().unwrap(), (head, count));
    }

    #[test]
    fn a_missing_or_restarted_active_file_never_begins_a_second_chain() {
        let log = full_log();
        let audit = log.audit();
        let dir = log.close();
        let active = fs::read(audit.join(ACTIVE)).unwrap();
        fs::remove_file(audit.join(ACTIVE)).unwrap();
        assert!(reopen_error(&dir).contains("log.jsonl is missing"));
        assert!(!audit.join(ACTIVE).exists());

        // A next file that does not follow the newest archive is no way out.
        for stage in [
            &b""[..],
            &active[..20],
            &fs::read(audit.join("log.1.jsonl")).unwrap(),
        ] {
            fs::write(audit.join(STAGE), stage).unwrap();
            fs::set_permissions(audit.join(STAGE), fs::Permissions::from_mode(0o600)).unwrap();
            assert!(reopen_error(&dir).contains("log.jsonl is missing"));
        }
        fs::remove_file(audit.join(STAGE)).unwrap();

        for wrong in [Vec::new(), history_from_zero()] {
            fs::write(audit.join(ACTIVE), wrong).unwrap();
            fs::set_permissions(audit.join(ACTIVE), fs::Permissions::from_mode(0o600)).unwrap();
            assert!(reopen_error(&dir).contains("does not continue"));
        }
        fs::write(audit.join(ACTIVE), active).unwrap();
        open(&audit.join(ACTIVE)).unwrap();
    }

    fn history_from_zero() -> Vec<u8> {
        let log = Log::new();
        log.append(1, 1);
        fs::read(log.audit().join(ACTIVE)).unwrap()
    }

    #[test]
    fn a_changed_or_misplaced_rotation_record_is_refused() {
        let log = full_log();
        let audit = log.audit();
        let dir = log.close();
        let active = fs::read_to_string(audit.join(ACTIVE)).unwrap();
        let first = active.lines().next().unwrap();
        // The count is covered by the record's hash.
        assert!(first.contains("\"previous_records\":7"), "{first}");
        let changed = active.replacen("\"previous_records\":7", "\"previous_records\":9", 1);
        fs::write(audit.join(ACTIVE), changed).unwrap();
        assert!(reopen_error(&dir).contains("hash-chain mismatch"));

        // Two parts joined into one file.
        let joined = fs::read_to_string(audit.join("log.1.jsonl")).unwrap() + &active;
        fs::write(audit.join(ACTIVE), joined).unwrap();
        fs::remove_file(audit.join("log.1.jsonl")).unwrap();
        assert!(reopen_error(&dir).contains("inside a file"));
    }

    #[test]
    fn no_second_owner_even_while_the_active_file_is_away() {
        let log = full_log();
        let audit = log.audit();
        let refused = Arc::new(Mutex::new(Vec::new()));
        let (seen, dir) = (Arc::clone(&refused), audit.clone());
        log.files(|f| {
            f.hook = Some(Box::new(move |step| {
                if step == "scan" {
                    return Ok(());
                }
                let before = names(&dir);
                let error = open(&dir.join(ACTIVE)).err().unwrap().to_string();
                assert!(error.contains("in use by another process"), "{error}");
                assert_eq!(names(&dir), before, "{step}");
                seen.lock().unwrap().push(dir.join(ACTIVE).exists());
                Ok(())
            }));
        });
        assert_eq!(log.rotate(6), None);
        let refused = refused.lock().unwrap();
        assert_eq!(refused.len(), STEPS.len());
        assert!(refused.contains(&false), "tried while log.jsonl was absent");
        drop(refused);
        // A build without `log.lock` still finds the new file locked.
        let file = File::open(audit.join(ACTIVE)).unwrap();
        assert!(own(&file, &audit.join(ACTIVE)).is_err());
    }
}
