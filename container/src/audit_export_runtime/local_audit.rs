// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Container filesystem adapter, verified boot replay and rotation for the
//! local chain.
use super::config_surface;
use super::log_files::{is_rotation, read_record, rotation_origin, LogFiles, SwitchError, ROTATED};
use smallaios_mgmt::audit::rotation::evaluate;
use smallaios_mgmt::audit::{
    ArchiveEntry, AuditAction, AuditRecord, AuditSurface, Flusher, FlusherError, JsonValue,
    NoopSigner, Ring, RotationOutcome, RotationReason, Storage,
};
use smallaios_mgmt::surface_zenoh::json::{self, JsonValue as Wire};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) struct DiskFlusher {
    file: File,
    /// A failed record could not be cut off again. Extending it would make the
    /// chain unreplayable, so every later write is refused.
    torn: bool,
    /// A sync failed. Records already written may never reach the disk, and a
    /// later successful sync does not prove that they did, so every later
    /// write and sync is refused.
    unsynced: bool,
    /// Absent only in tests that write to something other than a log.
    files: Option<LogFiles>,
    /// The next file, between its creation and its first line.
    next: Option<File>,
    /// Records in the active file.
    lines: u64,
    /// The active file begins with a rotation record.
    rotated: bool,
    /// Time of the active file's first record, or when it was first seen.
    since_ns: Option<u64>,
    /// The last failed rotation: when, and why.
    failed: Option<(u64, String)>,
    /// Fail the next write after this many bytes reached the file.
    #[cfg(test)]
    pub(super) fail_next_after: Option<usize>,
    /// Fail the next sync after a write that succeeded.
    #[cfg(test)]
    pub(super) fail_next_sync: bool,
    /// Log length at each successful sync: what was durable, and when.
    #[cfg(test)]
    pub(super) synced: Vec<u64>,
}

impl DiskFlusher {
    pub(super) fn new(file: File) -> Self {
        Self {
            file,
            torn: false,
            unsynced: false,
            files: None,
            next: None,
            lines: 0,
            rotated: false,
            since_ns: None,
            failed: None,
            #[cfg(test)]
            fail_next_after: None,
            #[cfg(test)]
            fail_next_sync: false,
            #[cfg(test)]
            synced: Vec::new(),
        }
    }

    fn sync(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_sync) {
            self.unsynced = true;
            return Err(io::Error::other("injected sync failure"));
        }
        let result = self.file.sync_all();
        self.unsynced |= result.is_err();
        result?;
        #[cfg(test)]
        self.synced.push(self.file.metadata()?.len());
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn files(&mut self) -> Option<&mut LogFiles> {
        self.files.as_mut()
    }

    /// Write the first line of the next file and continue there.
    fn write_first_line(&mut self, mut next: File, line: &str) -> Result<(), FlusherError> {
        let files = self.files.as_mut();
        let files = files.ok_or(FlusherError::Io("audit log cannot rotate"))?;
        let (error, lost) = match files.switch(&mut next, line) {
            Ok(()) => {
                self.file = next;
                self.lines = 1;
                self.rotated = true;
                return Ok(());
            }
            Err(SwitchError::Kept(error)) => (error, false),
            Err(SwitchError::Lost(error)) => (error, true),
        };
        self.torn |= lost;
        self.failed = Some((0, error.to_string()));
        Err(FlusherError::Io("rotate audit log"))
    }

    fn refuse_unsynced(&self) -> Result<(), FlusherError> {
        if self.unsynced {
            return Err(FlusherError::Io("an earlier audit sync failed"));
        }
        Ok(())
    }

    fn try_write(&mut self, line: &str, immediate: bool) -> io::Result<()> {
        #[cfg(test)]
        if let Some(bytes) = self.fail_next_after.take() {
            self.file.write_all(&line.as_bytes()[..bytes])?;
            return Err(io::Error::other("injected partial write"));
        }
        // One call: a process killed between two writes would leave a line
        // without its newline, which the next boot refuses to replay.
        self.file.write_all(format!("{line}\n").as_bytes())?;
        if immediate {
            self.sync()?;
        }
        Ok(())
    }
}

impl Flusher for DiskFlusher {
    /// The ring does not commit a record whose write fails, so on any error
    /// the file is cut back to its previous length. A leftover fragment, or a
    /// complete but uncommitted line, would stop the next boot replay.
    fn write_line(&mut self, line: &str, immediate: bool) -> Result<(), FlusherError> {
        if self.torn {
            return Err(FlusherError::Io("audit log ends in a partial record"));
        }
        self.refuse_unsynced()?;
        if let Some(next) = self.next.take() {
            return self.write_first_line(next, line);
        }
        let length = self
            .file
            .metadata()
            .map_err(|_| FlusherError::Io("inspect audit log"))?
            .len();
        if self.try_write(line, immediate).is_ok() {
            self.lines += 1;
            return Ok(());
        }
        if self
            .file
            .set_len(length)
            .and_then(|()| self.file.sync_all())
            .is_err()
        {
            self.torn = true;
            return Err(FlusherError::Io("remove partial audit record"));
        }
        Err(FlusherError::Io("append audit record"))
    }
    fn flush(&mut self) -> Result<(), FlusherError> {
        self.refuse_unsynced()?;
        self.sync().map_err(|_| FlusherError::Io("sync audit log"))
    }
}

pub(super) type LocalRing = Ring<DiskFlusher, NoopSigner>;

/// Existing local audit serialization shared by console and worker self-events.
/// Never hold this guard across remote transport, verification, or backoff.
pub(super) type SharedRing = Arc<Mutex<LocalRing>>;

pub(super) fn lock(ring: &SharedRing) -> io::Result<MutexGuard<'_, LocalRing>> {
    ring.lock()
        .map_err(|_| io::Error::other("local audit ring poisoned"))
}

pub(super) fn open(path: &Path) -> io::Result<LocalRing> {
    let files = LogFiles::claim(path)?;
    let file = files.open_active()?;
    let mut reader = BufReader::new(files.read_active()?);
    let mut ring = Ring::new(DiskFlusher::new(file), NoopSigner, 0);
    let first = read_record(&mut reader)?;
    files.check_continuity(first.as_ref())?;
    if let Some(record) = &first {
        // Earlier records are in other files: this one says how many.
        if is_rotation(record) {
            rotation_origin(record)
                .and_then(|count| ring.resume_from(record.prev_hash, count).ok())
                .ok_or_else(|| invalid("audit rotation record without a valid origin"))?;
        }
        let flusher = ring.flusher_mut();
        flusher.rotated = is_rotation(record);
        flusher.since_ns = Some(record.ts_ns);
    }
    let mut next = first;
    let mut lines = 0;
    while let Some(record) = next {
        if lines > 0 && is_rotation(&record) {
            return Err(invalid("audit rotation record inside a file"));
        }
        ring.restore_record(record)
            .map_err(|_| invalid("audit history hash-chain mismatch"))?;
        lines += 1;
        next = read_record(&mut reader)?;
    }
    let flusher = ring.flusher_mut();
    flusher.lines = lines;
    flusher.files = Some(files);
    Ok(ring)
}

/// How long a failed rotation waits before the next attempt.
pub(super) const ROTATION_RETRY_NS: u64 = 10 * 60 * 1_000_000_000;

/// What the policy looks at.
struct Usage<'a> {
    active_bytes: u64,
    age_hours: u32,
    archives: &'a [ArchiveEntry],
}

impl Storage for Usage<'_> {
    fn active_size_bytes(&self) -> u64 {
        self.active_bytes
    }
    fn active_age_hours(&self, _now_unix: u64) -> u32 {
        self.age_hours
    }
    fn archives(&self) -> Vec<ArchiveEntry> {
        self.archives.to_vec()
    }
}

/// Rotate the log and delete old files if a limit is reached. Call it after a
/// group of records was appended and synced, never while holding the ring. A
/// failure leaves those records untouched and is reported on stderr.
pub(super) fn maintain(ring: &SharedRing) {
    if let Some(line) = maintain_at(ring, config_surface::timestamp_ns()) {
        // The ring is free again: stderr can block. A closed one is ignored.
        let _ = writeln!(io::stderr(), "{line}");
    }
}

/// [`maintain`] at a given time. Returns a failure that was not reported yet.
pub(super) fn maintain_at(ring: &SharedRing, now_ns: u64) -> Option<String> {
    let mut ring = lock(ring).ok()?;
    let reported = ring.flusher().failed.clone();
    if let Some((at, _)) = &reported {
        // A clock that stepped back must not postpone the retry.
        if now_ns >= *at && now_ns - at < ROTATION_RETRY_NS {
            return None;
        }
    }
    ring.flusher_mut().failed = None;
    match apply_limits(&mut ring, now_ns) {
        Ok(()) => None,
        Err(reason) => {
            let repeated = reported.is_some_and(|(_, last)| last == reason);
            let line = (!repeated).then(|| {
                let effect = if ring.flusher().torn || ring.flusher().unsynced {
                    "no further audit record can be written until a restart"
                } else {
                    "auditing continues in the current file; retrying in 10 minutes"
                };
                format!("audit log rotation failed: {reason}; {effect}")
            });
            ring.flusher_mut().failed = Some((now_ns, reason));
            line
        }
    }
}

fn apply_limits(ring: &mut LocalRing, now_ns: u64) -> Result<(), String> {
    loop {
        let flusher = ring.flusher_mut();
        if flusher.torn || flusher.unsynced {
            return Ok(()); // already refusing every write
        }
        let Some(files) = &mut flusher.files else {
            return Ok(());
        };
        let active_bytes = flusher.file.metadata().map_err(|e| e.to_string())?.len();
        if flusher.lines == 0 {
            return Ok(());
        }
        // Nothing but its own rotation record: there is nothing to set aside.
        // This also ends the loop when the size limit is below one record.
        let fresh = flusher.rotated && flusher.lines == 1;
        let since_ns = *flusher.since_ns.get_or_insert(now_ns);
        let age_hours = now_ns.saturating_sub(since_ns) / (3600 * 1_000_000_000);
        let policy = files.policy;
        let usage = Usage {
            active_bytes,
            age_hours: u32::try_from(age_hours).unwrap_or(u32::MAX),
            archives: files.archives().map_err(|e| e.to_string())?,
        };
        match evaluate(&usage, &policy, now_ns / 1_000_000_000) {
            RotationOutcome::NoOp => return Ok(()),
            // Each eviction removes a file, so this ends.
            RotationOutcome::Evict { archive } => {
                files.evict(&archive).map_err(|e| e.to_string())?;
            }
            RotationOutcome::Rotate { .. } if fresh => return Ok(()),
            RotationOutcome::Rotate { reason } => rotate(ring, reason, now_ns)?,
        }
    }
}

fn rotate(ring: &mut LocalRing, reason: RotationReason, now_ns: u64) -> Result<(), String> {
    // The last records must be durable before the file is set aside.
    ring.flush_now()
        .map_err(|_| "cannot sync the current file".to_string())?;
    let previous_records = ring.record_count();
    let flusher = ring.flusher_mut();
    if let Some(files) = &mut flusher.files {
        flusher.next = Some(files.stage().map_err(|e| e.to_string())?);
    }
    let record = AuditRecord {
        surface: AuditSurface::Kernel,
        ..config_surface::record(
            now_ns,
            "kernel".into(),
            AuditAction::CustomWithExtra {
                name: ROTATED.into(),
                extra: BTreeMap::from([
                    ("previous_records".into(), JsonValue::UInt(previous_records)),
                    (
                        "reason".into(),
                        JsonValue::string(match reason {
                            RotationReason::SizeThreshold => "size",
                            RotationReason::AgeThreshold => "age",
                        }),
                    ),
                ]),
            },
            JsonValue::Null,
            JsonValue::Null,
            0,
        )
    };
    let appended = ring.append(record);
    let flusher = ring.flusher_mut();
    flusher.next = None;
    if appended.is_ok() {
        flusher.since_ns = Some(now_ns);
        return Ok(());
    }
    // Best effort: the next attempt and the next start remove it as well.
    if !flusher.torn {
        if let Some(files) = &mut flusher.files {
            let _ = files.discard_stage();
        }
    }
    Err(flusher
        .failed
        .take()
        .map_or_else(|| "cannot append the rotation record".into(), |(_, e)| e))
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(super) fn decode_record(bytes: &[u8]) -> io::Result<AuditRecord> {
    let Wire::Object(fields) = json::decode(bytes).map_err(|_| invalid("invalid audit JSON"))?
    else {
        return Err(invalid("audit object required"));
    };
    let get = |key: &str| {
        fields
            .get(key)
            .ok_or_else(|| invalid("missing audit field"))
    };
    let text = |key: &str| {
        get(key)?
            .as_str()
            .ok_or_else(|| invalid("audit string required"))
    };
    let action_text = text("action")?;
    let action = match action_text {
        "auth_login" => AuditAction::AuthLogin,
        "auth_logout" => AuditAction::AuthLogout,
        "auto_logout" => AuditAction::AutoLogout,
        "auth_create_user" => AuditAction::AuthCreateUser,
        "auth_change_password" => AuditAction::AuthChangePassword,
        "firstboot_complete" => AuditAction::FirstbootComplete,
        "audit_chain_committed" => AuditAction::AuditChainCommitted,
        "checkpoint" => AuditAction::Checkpoint,
        "DENY_BURST" => AuditAction::DenyBurst {
            count: u32::try_from(
                get("count")?
                    .as_u64()
                    .ok_or_else(|| invalid("denial count"))?,
            )
            .map_err(|_| invalid("denial count range"))?,
        },
        "config_write" => AuditAction::ConfigWrite {
            path: text("path")?.into(),
        },
        "model_load" => AuditAction::ModelLoad {
            name: text("model")?.into(),
        },
        s if s.starts_with("DENY:") => AuditAction::Deny(s[5..].into()),
        s => match fields.get("extra") {
            None => AuditAction::Custom(s.into()),
            Some(Wire::Object(extra)) => AuditAction::CustomWithExtra {
                name: s.into(),
                extra: extra
                    .iter()
                    .map(|(key, value)| (key.clone(), local_value(value)))
                    .collect(),
            },
            Some(_) => return Err(invalid("custom audit extra must be an object")),
        },
    };
    if fields.contains_key("extra") && !matches!(action, AuditAction::CustomWithExtra { .. }) {
        return Err(invalid("built-in audit actions cannot carry custom extra"));
    }
    let record = AuditRecord {
        ts_ns: get("ts")?
            .as_u64()
            .ok_or_else(|| invalid("audit timestamp"))?,
        who: text("who")?.into(),
        surface: AuditSurface::from_name(text("surface")?)
            .ok_or_else(|| invalid("audit surface"))?,
        action,
        before: local_value(get("before")?),
        after: local_value(get("after")?),
        code: i32::try_from(get("code")?.as_int().ok_or_else(|| invalid("audit code"))?)
            .map_err(|_| invalid("audit code range"))?,
        prev_hash: hex(text("prev_hash")?)?
            .try_into()
            .map_err(|_| invalid("audit prev hash length"))?,
        hash: hex(text("hash")?)?
            .try_into()
            .map_err(|_| invalid("audit hash length"))?,
        signature: match fields.get("signature") {
            Some(v) => hex(v.as_str().ok_or_else(|| invalid("audit signature"))?)?,
            None => Vec::new(),
        },
    };
    if record.to_jsonl().as_bytes() != bytes {
        return Err(invalid("noncanonical audit record"));
    }
    Ok(record)
}

fn local_value(value: &Wire) -> JsonValue {
    match value {
        Wire::Null => JsonValue::Null,
        Wire::Bool(v) => JsonValue::Bool(*v),
        Wire::Int(v) => JsonValue::Int(*v),
        Wire::UInt(v) => JsonValue::UInt(*v),
        Wire::String(v) => JsonValue::String(v.clone()),
        Wire::Array(v) => JsonValue::Array(v.iter().map(local_value).collect()),
        Wire::Object(v) => {
            JsonValue::Object(v.iter().map(|(k, v)| (k.clone(), local_value(v))).collect())
        }
    }
}

fn hex(value: &str) -> io::Result<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return Err(invalid("odd hex length"));
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|p| {
            let nibble = |c: u8| match c {
                b'0'..=b'9' => Ok(c - b'0'),
                b'a'..=b'f' => Ok(c - b'a' + 10),
                _ => Err(invalid("noncanonical hex")),
            };
            Ok(nibble(p[0])? * 16 + nibble(p[1])?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_export_runtime::config_surface::record;
    use smallaios_mgmt::audit::AUDIT_RING_RECORD_BUDGET_BYTES;

    fn sample(action: AuditAction) -> AuditRecord {
        record(
            123,
            "root:test@tty".into(),
            action,
            JsonValue::UInt(u64::MAX),
            JsonValue::String("quote\"\n".into()),
            0,
        )
    }

    #[test]
    fn replay_continues_real_chain_without_reexport_or_duplicate_writes() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let mut ring = open(&path).unwrap();
        for action in [
            AuditAction::AuthLogin,
            AuditAction::ConfigWrite {
                path: "audit_export.exporter.database".into(),
            },
            AuditAction::Deny("audit_export_config".into()),
            AuditAction::ModelLoad {
                name: "model".into(),
            },
            AuditAction::DenyBurst { count: 4 },
        ] {
            ring.append(sample(action)).unwrap();
        }
        ring.flush_now().unwrap();
        let head = ring.chain_head();
        let count = ring.record_count();
        let original = std::fs::read(&path).unwrap();
        drop(ring);
        let mut restored = open(&path).unwrap();
        assert_eq!(restored.chain_head(), head);
        assert_eq!(restored.record_count(), count);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        restored.append(sample(AuditAction::AuthLogout)).unwrap();
        assert_eq!(restored.latest().unwrap().prev_hash, head);
        assert_eq!(restored.record_count(), count + 1);
    }

    #[test]
    fn replay_rejects_tampering_and_partial_records_without_resetting_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let mut ring = open(&path).unwrap();
        ring.append(sample(AuditAction::AuthLogin)).unwrap();
        drop(ring);
        let original = std::fs::read(&path).unwrap();
        for corrupted in [
            String::from_utf8(original.clone())
                .unwrap()
                .replace("root:test", "evil:test")
                .into_bytes(),
            original[..original.len() - 1].to_vec(),
            vec![b'x'; AUDIT_RING_RECORD_BUDGET_BYTES + 2],
        ] {
            std::fs::write(&path, &corrupted).unwrap();
            assert!(open(&path).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), corrupted);
        }
    }

    #[test]
    fn failed_write_is_cut_off_so_the_chain_extends_and_replays() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let mut ring = open(&path).unwrap();
        ring.append(sample(AuditAction::AuthLogin)).unwrap();
        let before = std::fs::read(&path).unwrap();
        let head = ring.chain_head();
        for bytes in [0, 1, 40] {
            ring.flusher_mut().fail_next_after = Some(bytes);
            assert!(ring.append(sample(AuditAction::AuthLogout)).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!((ring.chain_head(), ring.record_count()), (head, 1));
        }
        // The next record starts on a clean line and links to the last commit.
        ring.append(sample(AuditAction::AuthLogout)).unwrap();
        assert_eq!(ring.latest().unwrap().prev_hash, head);
        let head = ring.chain_head();
        drop(ring);
        let restored = open(&path).unwrap();
        assert_eq!((restored.chain_head(), restored.record_count()), (head, 2));
    }

    #[test]
    fn failed_sync_refuses_every_later_append_and_keeps_the_log_replayable() {
        for immediate in [true, false] {
            let dir = tempfile::TempDir::new().unwrap();
            let path = dir.path().join("audit/log.jsonl");
            let mut ring = open(&path).unwrap();
            ring.append(sample(AuditAction::AuthLogin)).unwrap();
            let (action, committed) = if immediate {
                (AuditAction::AuthLogout, 1)
            } else {
                (AuditAction::Checkpoint, 2)
            };
            assert_eq!(action.is_auth_event(), immediate);
            ring.flusher_mut().fail_next_sync = true;
            assert_eq!(ring.append(sample(action)).is_err(), immediate);
            if !immediate {
                assert!(ring.flush_now().is_err());
            }
            let (head, bytes) = (ring.chain_head(), std::fs::read(&path).unwrap());
            // The disk works again, but what it lost before is unknown.
            for action in [AuditAction::AuthLogin, AuditAction::Checkpoint] {
                assert!(ring.append(sample(action)).is_err());
            }
            assert!(ring.flush_now().is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            drop(ring);
            let restored = open(&path).unwrap();
            assert_eq!(
                (restored.chain_head(), restored.record_count()),
                (head, committed)
            );
        }
    }

    #[test]
    fn record_and_newline_reach_the_file_in_one_write() {
        // A datagram socket keeps the boundary of every write call.
        let (writer, reader) = std::os::unix::net::UnixDatagram::pair().unwrap();
        let mut flusher = DiskFlusher::new(File::from(std::os::fd::OwnedFd::from(writer)));
        flusher.write_line("{}", false).unwrap();
        let mut buffer = [0; 8];
        let read = reader.recv(&mut buffer).unwrap();
        assert_eq!(&buffer[..read], b"{}\n");
    }

    #[test]
    fn unrestorable_write_failure_refuses_every_later_append() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("log.jsonl");
        std::fs::write(&path, b"").unwrap();
        // A read-only descriptor can neither append nor truncate.
        let mut flusher = DiskFlusher::new(File::open(&path).unwrap());
        assert_eq!(
            flusher.write_line("{}", false),
            Err(FlusherError::Io("remove partial audit record"))
        );
        // Even a descriptor that works again must not extend the fragment.
        flusher.file = File::options().append(true).open(&path).unwrap();
        assert_eq!(
            flusher.write_line("{}", false),
            Err(FlusherError::Io("audit log ends in a partial record"))
        );
        assert!(std::fs::read(&path).unwrap().is_empty());
    }

    #[test]
    fn only_one_runtime_may_own_the_chain() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let first = open(&path).unwrap();
        let refusal = open(&path).unwrap_err().to_string();
        assert!(refusal.contains(path.to_str().unwrap()), "{refusal}");
        assert!(refusal.contains("--management-console"), "{refusal}");
        assert!(refusal.contains("stop that process first"), "{refusal}");
        drop(first);
        assert!(open(&path).is_ok());
    }

    #[test]
    fn replay_preserves_full_u64_nested_extra_and_rejects_extra_tampering() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let mut ring = open(&path).unwrap();
        ring.append(sample(AuditAction::CustomWithExtra {
            name: "immudb_state".into(),
            extra: [
                ("tx_id".into(), JsonValue::UInt(u64::MAX)),
                (
                    "detail".into(),
                    JsonValue::Object(
                        [
                            ("escaped".into(), JsonValue::string("quote\"\\\n")),
                            (
                                "array".into(),
                                JsonValue::Array(vec![
                                    JsonValue::Null,
                                    JsonValue::Bool(true),
                                    JsonValue::Int(-1),
                                ]),
                            ),
                        ]
                        .into(),
                    ),
                ),
            ]
            .into(),
        }))
        .unwrap();
        ring.flush_now().unwrap();
        let record = ring.latest().unwrap().clone();
        let head = ring.chain_head();
        assert_eq!(decode_record(record.to_jsonl().as_bytes()).unwrap(), record);
        let original = std::fs::read_to_string(&path).unwrap();
        drop(ring);
        let replay = open(&path).unwrap();
        assert_eq!(replay.chain_head(), head);
        assert_eq!(replay.record_count(), 1);
        drop(replay);
        // Mutation remains canonical JSON and still decodes structurally;
        // only authenticated chain replay must reject it.
        let mut changed = record.clone();
        let AuditAction::CustomWithExtra { extra, .. } = &mut changed.action else {
            unreachable!()
        };
        extra.insert("tx_id".into(), JsonValue::UInt(u64::MAX - 1));
        let changed = changed.to_jsonl();
        assert!(decode_record(changed.as_bytes()).is_ok());
        std::fs::write(&path, format!("{changed}\n")).unwrap();
        assert!(open(&path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{changed}\n")
        );
        // The unchanged record remains accepted when explicitly restored by
        // this test, proving rejection did not rewrite or reset the file.
        std::fs::write(&path, original).unwrap();
        assert!(open(&path).is_ok());
    }

    #[test]
    fn replay_rejects_extra_on_every_builtin_action_and_nonobject_custom_extra() {
        for action in [
            AuditAction::AuthLogin,
            AuditAction::AuthLogout,
            AuditAction::AutoLogout,
            AuditAction::AuthCreateUser,
            AuditAction::AuthChangePassword,
            AuditAction::FirstbootComplete,
            AuditAction::AuditChainCommitted,
            AuditAction::Checkpoint,
            AuditAction::Deny("audit_export_config".into()),
            AuditAction::DenyBurst { count: 1 },
            AuditAction::ConfigWrite { path: "x".into() },
            AuditAction::ModelLoad { name: "x".into() },
        ] {
            let line = sample(action).to_jsonl();
            let Wire::Object(mut fields) = json::decode(line.as_bytes()).unwrap() else {
                unreachable!()
            };
            fields.insert("extra".into(), Wire::Object(Default::default()));
            assert!(decode_record(json::encode(&Wire::Object(fields)).as_bytes()).is_err());
        }
        for bad_extra in [
            Wire::Null,
            Wire::Bool(false),
            Wire::Int(0),
            Wire::UInt(u64::MAX),
            Wire::String("{}".into()),
            Wire::Array(vec![]),
        ] {
            let line = sample(AuditAction::Custom("event".into())).to_jsonl();
            let Wire::Object(mut fields) = json::decode(line.as_bytes()).unwrap() else {
                unreachable!()
            };
            fields.insert("extra".into(), bad_extra);
            assert!(decode_record(json::encode(&Wire::Object(fields)).as_bytes()).is_err());
        }
    }

    #[test]
    fn replay_retains_empty_extra_and_rejects_unknown_top_level_fields() {
        let record = sample(AuditAction::CustomWithExtra {
            name: "event".into(),
            extra: Default::default(),
        });
        let line = record.to_jsonl();
        let replay = decode_record(line.as_bytes()).unwrap();
        assert!(
            matches!(replay.action, AuditAction::CustomWithExtra { extra, .. } if extra.is_empty())
        );
        let Wire::Object(mut fields) = json::decode(line.as_bytes()).unwrap() else {
            unreachable!()
        };
        fields.insert("ignored_attack".into(), Wire::String("value".into()));
        assert!(decode_record(json::encode(&Wire::Object(fields)).as_bytes()).is_err());
    }
}
