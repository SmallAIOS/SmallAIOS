#![no_main]
use libfuzzer_sys::fuzz_target;
use smallaios_audit_export::immudb::schema;

// Phase 3 of verifiable-audit-log-v1: every immudb response
// decoder runs against attacker-controlled bytes. None of these
// may panic, bypass the finite field/message/collection budgets, or read
// past the end of the buffer. Decoded metadata can exceed wire length.
fuzz_target!(|data: &[u8]| {
    let _ = schema::ImmutableState::decode(data);
    let _ = schema::TxHeader::decode(data);
    let _ = schema::TxEntry::decode(data);
    let _ = schema::Tx::decode(data);
    let _ = schema::LinearProof::decode(data);
    let _ = schema::InclusionProof::decode(data);
    let _ = schema::LinearAdvanceProof::decode(data);
    let _ = schema::DualProof::decode(data);
    let _ = schema::VerifiableTx::decode(data);
    let _ = schema::Signature::decode(data);
    let _ = schema::KVMetadata::decode(data);
    let _ = schema::KeyValue::decode(data);
    for result in [
        schema::ImmutableState::decode_located(data).map(|_| ()),
        schema::VerifiableTx::decode_located(data).map(|_| ()),
    ] {
        if let Err(error) = result {
            assert!(error.byte_offset <= data.len());
        }
    }
});
