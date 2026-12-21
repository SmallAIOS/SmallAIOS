// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! D18: original record JSON plus two digests of the canonical chain bytes.
//! All parsing, hashing and owned wire construction happens on the worker.

use super::local_audit;
use smallaios_audit_export::immudb::MAX_TX_ENTRIES_PER_REQUEST;
use smallaios_audit_export::{handoff::Record, immudb::schema::KeyValue};
use smallaios_mgmt::audit::{fingerprint_hex, serialize_for_hash};
use smallaios_mgmt::host_identity::HostId;
use smallaios_security::{crypto::sha3::sha3_256, sha2::sha256};
use std::io;

/// The original JSON is embedded verbatim, not quoted/escaped a second time.
/// Both hash hex strings always have 64 bytes. The 8-byte queue ordinal is
/// conservatively left in the payload charge, although it is not in the value.
const WRAPPER_BYTES: usize = r#"{"record":,"local_sha3":"","remote_sha256":""}"#.len() + 128;
const KEY_BYTES: usize = 6 + 36 + 1 + 20 + 1 + 16;
/// Key/value lengths and repeated KeyValue envelope: three one-byte tags and
/// three worst-case u64 varints. Metadata is absent in this production format.
const KV_FRAMING_BYTES: usize = 3 * (1 + 10);
pub(super) const RECORD_WIRE_OVERHEAD: usize = WRAPPER_BYTES + KEY_BYTES + KV_FRAMING_BYTES;
/// gRPC prefix5 + outer SetRequest tag/length<=11 + proveSinceTx<=11 +
/// optional noWait<=2 =29. Three further spare bytes keep this conservative.
pub(super) const REQUEST_HEADER_RESERVE: usize = 32;
pub(super) const RECORD_WIRE_BUDGET: usize =
    smallaios_audit_export::immudb::MAX_GRPC_MESSAGE_BYTES - REQUEST_HEADER_RESERVE;

/// Exact sum of the conservative per-record admission charges, from validated
/// resident metadata. No payload snapshot or second queue is needed to decide
/// whether the wire-budget threshold warrants dispatch before the timer.
pub(super) fn pending_wire_charge(
    pending: &smallaios_audit_export::handoff::PendingInfo,
) -> Option<usize> {
    let records = usize::try_from(pending.records).ok()?;
    let payloads = pending
        .bytes
        .checked_sub(records.checked_mul(smallaios_audit_export::handoff::FRAME_BYTES)?)?;
    payloads.checked_add(records.checked_mul(RECORD_WIRE_OVERHEAD)?)
}

/// Defense-in-depth after wrapping: verify the formed fields still satisfy
/// the same wire cap without allocating another serialized request, and that
/// the request holds no more entries than immudb's default per-transaction
/// limit ([`MAX_TX_ENTRIES_PER_REQUEST`], D23 addendum). Tests compare this
/// conservative bound with the actual protobuf encoder.
pub(super) fn request_fits(kvs: &[KeyValue]) -> bool {
    if kvs.len() > MAX_TX_ENTRIES_PER_REQUEST {
        return false;
    }
    kvs.iter()
        .try_fold(REQUEST_HEADER_RESERVE, |total, kv| {
            if kv.metadata.is_some() {
                return None;
            }
            total
                .checked_add(kv.key.len())?
                .checked_add(kv.value.len())?
                .checked_add(KV_FRAMING_BYTES)
        })
        .is_some_and(|size| size <= smallaios_audit_export::immudb::MAX_GRPC_MESSAGE_BYTES)
}

pub(super) struct Envelope {
    pub timestamp_ns: u64,
    pub value: Vec<u8>,
}

/// The queue carries the replay-restored audit ordinal separately from the
/// unchanged JSONL. Queue byte offsets and enqueue time are never wire IDs.
pub(super) fn encode(host: HostId, queued: &Record) -> io::Result<KeyValue> {
    let (prefix, jsonl) = queued
        .payload
        .split_at_checked(8)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "audit ordinal missing"))?;
    let ordinal = u64::from_le_bytes(
        prefix
            .try_into()
            .map_err(|_| io::Error::other("ordinal width"))?,
    );
    if ordinal == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "audit ordinal must be positive",
        ));
    }
    let envelope = wrap(jsonl)?;
    Ok(KeyValue {
        key: format!("audit/{host}/{:020}/{ordinal:016x}", envelope.timestamp_ns).into_bytes(),
        value: envelope.value,
        metadata: None,
    })
}

pub(super) fn wrap(jsonl: &[u8]) -> io::Result<Envelope> {
    let record = local_audit::decode_record(jsonl)?;
    let canonical = serialize_for_hash(&record);
    if sha3_256(&canonical).as_bytes() != &record.hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "audit record hash mismatch",
        ));
    }
    let remote = sha256(&canonical);
    let original = std::str::from_utf8(jsonl)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "audit record UTF-8"))?;
    Ok(Envelope {
        timestamp_ns: record.ts_ns,
        value: format!(
            "{{\"record\":{original},\"local_sha3\":\"{}\",\"remote_sha256\":\"{}\"}}",
            fingerprint_hex(&record.hash),
            fingerprint_hex(&remote)
        )
        .into_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::config_surface;
    use super::*;
    use smallaios_mgmt::audit::{AuditAction, JsonValue, Ring};
    use smallaios_mgmt::surface_zenoh::json;

    fn committed() -> smallaios_mgmt::audit::AuditRecord {
        let mut ring = Ring::in_memory();
        ring.append(config_surface::record(
            123,
            "root:test@tty".into(),
            AuditAction::ConfigWrite {
                path: "audit_export.exporter.database".into(),
            },
            JsonValue::String("old\nvalue".into()),
            JsonValue::String("new α".into()),
            0,
        ))
        .unwrap();
        ring.latest().unwrap().clone()
    }

    #[test]
    fn original_record_and_both_canonical_digests_round_trip() {
        let record = committed();
        let jsonl = record.to_jsonl();
        let envelope = wrap(jsonl.as_bytes()).unwrap();
        assert_eq!(envelope.timestamp_ns, 123);
        let object = json::decode(&envelope.value).unwrap();
        assert_eq!(
            object.get("record").unwrap(),
            &json::decode(jsonl.as_bytes()).unwrap()
        );
        assert_eq!(
            object.get("local_sha3").unwrap().as_str(),
            Some(fingerprint_hex(&record.hash).as_str())
        );
        assert_eq!(
            object.get("remote_sha256").unwrap().as_str(),
            Some(fingerprint_hex(&sha256(&serialize_for_hash(&record))).as_str())
        );
        assert_ne!(
            sha256(jsonl.as_bytes()),
            sha256(&serialize_for_hash(&record))
        );
    }

    #[test]
    fn signature_is_preserved_but_not_in_either_content_digest() {
        let mut record = committed();
        let before = wrap(record.to_jsonl().as_bytes()).unwrap();
        record.signature = vec![0x12, 0x34];
        let after = wrap(record.to_jsonl().as_bytes()).unwrap();
        let before = json::decode(&before.value).unwrap();
        let after = json::decode(&after.value).unwrap();
        assert_eq!(before.get("local_sha3"), after.get("local_sha3"));
        assert_eq!(before.get("remote_sha256"), after.get("remote_sha256"));
        assert_eq!(
            after
                .get("record")
                .unwrap()
                .get("signature")
                .unwrap()
                .as_str(),
            Some("1234")
        );
    }

    #[test]
    fn corrupt_record_and_noncanonical_json_fail_closed() {
        let mut record = committed();
        record.hash[0] ^= 1;
        assert!(wrap(record.to_jsonl().as_bytes()).is_err());
        let record = committed();
        let jsonl = record.to_jsonl();
        assert!(wrap(format!(" {jsonl}").as_bytes()).is_err());
        assert!(wrap(b"not JSON").is_err());
        assert_eq!(
            wrap(jsonl.as_bytes()).unwrap().value,
            wrap(jsonl.as_bytes()).unwrap().value
        );
    }

    #[test]
    fn key_uses_stable_full_width_ordinal_not_queue_offset_or_retry_time() {
        let record = committed();
        let host: HostId = "f47ac10b-58cc-4372-a567-0e02b2c3d479".parse().unwrap();
        let mut payload = 0x1234_5678_9abc_def0u64.to_le_bytes().to_vec();
        payload.extend_from_slice(record.to_jsonl().as_bytes());
        let mut queued = Record {
            offset: 11,
            enqueued_ms: 22,
            payload,
        };
        let first = encode(host, &queued).unwrap();
        assert_eq!(
            std::str::from_utf8(&first.key).unwrap(),
            format!("audit/{host}/00000000000000000123/123456789abcdef0")
        );
        queued.offset = 99;
        queued.enqueued_ms = 100;
        assert_eq!(encode(host, &queued).unwrap(), first);
        queued.payload[..8].fill(0);
        assert!(encode(host, &queued).is_err());
        queued.payload.truncate(7);
        assert!(encode(host, &queued).is_err());
    }

    #[test]
    fn maximum_json_signature_timestamp_and_ordinal_fit_the_actual_request_codec() {
        use smallaios_audit_export::handoff::MAX_PAYLOAD_BYTES;
        use smallaios_audit_export::immudb::{
            schema::{SetRequest, VerifiableSetRequest},
            MAX_GRPC_MESSAGE_BYTES,
        };
        let host: HostId = "ffffffff-ffff-4fff-bfff-ffffffffffff".parse().unwrap();
        for signature_bytes in [0, 1, 900] {
            let mut record = committed();
            record.ts_ns = u64::MAX;
            record.signature = vec![0x7f; signature_bytes];
            let padding = 4096 - record.to_jsonl().len();
            record.who.push_str(&"x".repeat(padding));
            record.hash = *sha3_256(&serialize_for_hash(&record)).as_bytes();
            let jsonl = record.to_jsonl();
            assert_eq!(jsonl.len(), 4096);
            let mut payload = u64::MAX.to_le_bytes().to_vec();
            payload.extend_from_slice(jsonl.as_bytes());
            assert_eq!(payload.len(), MAX_PAYLOAD_BYTES);
            let kv = encode(
                host,
                &Record {
                    offset: 0,
                    enqueued_ms: 0,
                    payload,
                },
            )
            .unwrap();
            assert_eq!(kv.key.len(), KEY_BYTES);
            assert_eq!(kv.value.len(), 4096 + WRAPPER_BYTES);
            let charge = MAX_PAYLOAD_BYTES + RECORD_WIRE_OVERHEAD;
            let count = RECORD_WIRE_BUDGET / charge;
            assert!((count + 1) * charge > RECORD_WIRE_BUDGET);
            // Repeated keys here test only encoder length, not write validity.
            let kvs = vec![kv; count];
            assert!(request_fits(&kvs));
            let request = VerifiableSetRequest {
                set_request: SetRequest { kvs, no_wait: true },
                prove_since_tx: u64::MAX,
            };
            let framed_len = 5 + request.encode().len();
            assert!(framed_len <= REQUEST_HEADER_RESERVE + count * charge);
            assert!(framed_len <= MAX_GRPC_MESSAGE_BYTES);
        }
    }

    #[test]
    fn formed_request_guard_and_pending_charge_fail_closed_on_unsupported_size_or_metadata() {
        use smallaios_audit_export::handoff::{PendingInfo, FRAME_BYTES};
        use smallaios_audit_export::immudb::{schema::KVMetadata, MAX_GRPC_MESSAGE_BYTES};
        let mut kv = KeyValue {
            key: vec![],
            value: vec![0; MAX_GRPC_MESSAGE_BYTES],
            metadata: None,
        };
        assert!(!request_fits(&[kv.clone()]));
        kv.value.clear();
        kv.metadata = Some(KVMetadata::default());
        assert!(!request_fits(&[kv]));
        let mut info = PendingInfo {
            records: 2,
            bytes: FRAME_BYTES * 2 + 17,
            oldest_enqueued_ms: None,
            dropped_total: 0,
            exhausted: false,
        };
        assert_eq!(
            pending_wire_charge(&info),
            Some(17 + 2 * RECORD_WIRE_OVERHEAD)
        );
        info.bytes = 1;
        assert_eq!(pending_wire_charge(&info), None);
        info.records = u64::MAX;
        assert_eq!(pending_wire_charge(&info), None);
    }

    #[test]
    fn formed_request_guard_rejects_more_entries_than_one_immudb_transaction() {
        use smallaios_audit_export::immudb::MAX_GRPC_MESSAGE_BYTES;
        let tiny = |index: usize| KeyValue {
            key: format!("k{index}").into_bytes(),
            value: Vec::new(),
            metadata: None,
        };
        let at_cap: Vec<_> = (0..MAX_TX_ENTRIES_PER_REQUEST).map(tiny).collect();
        assert_eq!(at_cap.len(), 1024);
        assert!(request_fits(&at_cap));
        let over_cap: Vec<_> = (0..=MAX_TX_ENTRIES_PER_REQUEST).map(tiny).collect();
        assert_eq!(over_cap.len(), 1025);
        // Far inside the byte budget, so only the entry count rejects it.
        let bytes: usize = over_cap
            .iter()
            .map(|kv| kv.key.len() + KV_FRAMING_BYTES)
            .sum();
        assert!(REQUEST_HEADER_RESERVE + bytes < MAX_GRPC_MESSAGE_BYTES / 100);
        assert!(!request_fits(&over_cap));
        assert!(request_fits(&over_cap[1..]));
    }
}
