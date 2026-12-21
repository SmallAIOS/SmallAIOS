// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Container filesystem adapter and verified boot replay for the local chain.
use super::{ensure_directory, validate_sensitive_file, SecureDirectory};
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, AuditSurface, Flusher, FlusherError, JsonValue, NoopSigner, Ring,
    AUDIT_RING_RECORD_BUDGET_BYTES,
};
use smallaios_mgmt::surface_zenoh::json::{self, JsonValue as Wire};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) struct DiskFlusher(File);
impl Flusher for DiskFlusher {
    fn write_line(&mut self, line: &str, immediate: bool) -> Result<(), FlusherError> {
        self.0
            .write_all(line.as_bytes())
            .and_then(|_| self.0.write_all(b"\n"))
            .map_err(|_| FlusherError::Io("append audit record"))?;
        if immediate {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FlusherError> {
        self.0
            .sync_all()
            .map_err(|_| FlusherError::Io("sync audit log"))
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
    let parent = path
        .parent()
        .ok_or_else(|| invalid("audit parent missing"))?;
    ensure_directory(parent).map_err(|_| invalid("audit directory initialization"))?;
    let dir = SecureDirectory::open(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("audit filename missing"))?;
    let file = validate_sensitive_file(dir.open_append(name)?, path)
        .map_err(|_| invalid("audit file permissions/type"))?;
    // SAFETY: the descriptor is live; flock retains no pointer. Nonblocking
    // exclusive ownership prevents two console processes from replaying and
    // extending the same chain concurrently. The file owns the lock lifetime.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other(
            "another management runtime owns this audit log",
        ));
    }
    dir.sync()?; // make creation durable before acknowledging a later record
    let reader = validate_sensitive_file(dir.open_read(name)?, path)
        .map_err(|_| invalid("audit replay file permissions/type"))?;
    let mut reader = BufReader::new(reader);
    let mut ring = Ring::new(DiskFlusher(file), NoopSigner, 0);
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take((AUDIT_RING_RECORD_BUDGET_BYTES + 2) as u64)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if read > AUDIT_RING_RECORD_BUDGET_BYTES + 1 || line.pop() != Some(b'\n') {
            return Err(invalid(
                "oversized or interrupted audit record; refusing to reset chain",
            ));
        }
        ring.restore_record(decode_record(&line)?)
            .map_err(|_| invalid("audit history hash-chain mismatch"))?;
    }
    Ok(ring)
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
    fn only_one_runtime_may_own_the_chain() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let first = open(&path).unwrap();
        assert!(open(&path).is_err());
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
