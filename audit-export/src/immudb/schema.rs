// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Hand-translated subset of immudb's `pkg/api/schema/schema.proto`.
//!
//! Field tags are pinned to immudb wire-protocol version 1.11.0 —
//! the SHA recorded in `audit-export/vendor/IMMUDB_SCHEMA_SHA` is
//! the source of truth. The CI pin-checker (Phase 12 task 12.x)
//! re-verifies this on every PR.
//!
//! ## Encoder/decoder split
//!
//! We encode only the messages we send:
//!
//! - [`KVMetadata`] — used inside [`KeyValue`]; we only ever set
//!   `nonIndexable = false`, so the encoder accepts a single
//!   field.
//! - [`KeyValue`]
//! - [`SetRequest`]
//! - [`VerifiableSetRequest`]
//!
//! And decode only the messages we receive. The decoders skip
//! unknown fields per the protobuf forward-compat contract.
//!
//! Aggregate bodies are at most 4 MiB, individual bytes/string/unknown fields
//! at most 64 KiB, and all nested repeated collections share 262,144 slots.
//! This is not a 4 MiB heap bound: explicit geometric reservations request
//! fewer than twice that many slots, each at most `size_of::<TxEntry>()` on
//! current 64-bit targets (80 bytes). Thus repeated metadata requests stay
//! below 40 MiB, plus at most 4 MiB of copied field data and fixed structures.
//! Allocator bookkeeping, the caller's input and later verifier work are extra.

use super::wire::{
    decode_fixed32, decode_fixed64, decode_key, decode_len_delim, decode_varint, encode_key,
    encode_len_delim, encode_varint, WireType,
};
use super::{
    LocatedResult, LocatedWireError, Result, WireError, DEFAULT_FIELD_CAP,
    MAX_PROTOBUF_MESSAGE_BYTES,
};
use alloc::string::String;
use alloc::vec::Vec;

// A single cursor wraps the existing wire primitives. Every message uses this
// decoder for both the legacy and located APIs; diagnostics never reparse input.
// Valid digest/TxEntry items carry at least 32 bytes. Each linear-advance
// inclusion wrapper is paired with a 32-byte linear digest, even if its path
// is empty. Allow two repeated slots per digest across the WHOLE root body.
const MAX_DECODED_COLLECTION_ITEMS: usize = MAX_PROTOBUF_MESSAGE_BYTES / 16;

struct Decoder<'a, 'budget> {
    input: &'a [u8],
    cursor: usize,
    field_start: usize,
    remaining_items: &'budget mut usize,
}

impl<'a, 'budget> Decoder<'a, 'budget> {
    fn new(input: &'a [u8], remaining_items: &'budget mut usize) -> LocatedResult<Self> {
        if input.len() > MAX_PROTOBUF_MESSAGE_BYTES {
            // The first byte beyond the permitted message boundary. Check
            // before decoding any field or allocating any owned field value.
            return Err(LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: MAX_PROTOBUF_MESSAGE_BYTES,
            });
        }
        Ok(Self {
            input,
            cursor: 0,
            field_start: 0,
            remaining_items,
        })
    }

    fn finished(&self) -> bool {
        self.cursor == self.input.len()
    }

    fn primitive<T>(
        &mut self,
        decode: impl FnOnce(&'a [u8], &mut usize) -> Result<T>,
    ) -> LocatedResult<T> {
        let start = self.cursor;
        decode(self.input, &mut self.cursor).map_err(|error| LocatedWireError {
            byte_offset: match error {
                // These primitives exhaust the available bytes on a truncated
                // varint, or detect a fixed-width value extending past EOF.
                WireError::Truncated => self.input.len(),
                // decode_varint has consumed the byte that exceeds u64.
                WireError::VarintOverflow => self.cursor - 1,
                // The offending key or length prefix starts at this position.
                // UTF-8 and required-field errors are located separately.
                _ => start,
            },
            error,
        })
    }

    fn key(&mut self) -> LocatedResult<(u32, WireType)> {
        self.field_start = self.cursor;
        self.primitive(decode_key)
    }

    fn varint(&mut self) -> LocatedResult<u64> {
        self.primitive(decode_varint)
    }

    fn bytes(&mut self) -> LocatedResult<&'a [u8]> {
        self.primitive(|input, cursor| decode_len_delim(input, cursor, DEFAULT_FIELD_CAP))
    }

    fn string(&mut self) -> LocatedResult<String> {
        let bytes = self.bytes()?;
        let start = self.cursor - bytes.len();
        core::str::from_utf8(bytes)
            .map(String::from)
            .map_err(|error| LocatedWireError {
                error: WireError::InvalidUtf8,
                byte_offset: start + error.valid_up_to(),
            })
    }

    fn message<T>(
        &mut self,
        decode: impl FnOnce(&[u8], &mut usize) -> LocatedResult<T>,
    ) -> LocatedResult<T> {
        let body = self.primitive(|input, cursor| {
            decode_len_delim(input, cursor, MAX_PROTOBUF_MESSAGE_BYTES)
        })?;
        let start = self.cursor - body.len();
        decode(body, self.remaining_items).map_err(|mut error| {
            // Each child offset is bounded by its input length. Since the
            // child body is a slice of ours, this sum cannot exceed our length.
            error.byte_offset += start;
            error
        })
    }

    /// Charge a root-shared slot before growing a repeated collection. Explicit
    /// geometric reservations avoid minimum-capacity amplification for tiny
    /// collections; requested slots stay below twice the charged item count.
    /// The wire cap is NOT a heap cap: metadata and owned field copies coexist.
    fn repeated<T>(
        &mut self,
        output: &mut Vec<T>,
        decode: impl FnOnce(&mut Self) -> LocatedResult<T>,
    ) -> LocatedResult<()> {
        let exhausted = LocatedWireError {
            error: WireError::OversizedField,
            byte_offset: self.field_start,
        };
        if *self.remaining_items == 0 {
            return Err(exhausted);
        }
        *self.remaining_items -= 1;
        if output.len() == output.capacity() {
            output
                .try_reserve_exact(output.capacity().max(1))
                .map_err(|_| exhausted)?;
        }
        output.push(decode(self)?);
        Ok(())
    }

    fn skip(&mut self, wire_type: WireType) -> LocatedResult<()> {
        match wire_type {
            WireType::Varint => {
                self.varint()?;
            }
            WireType::I64 => {
                self.primitive(decode_fixed64)?;
            }
            WireType::Len => {
                self.bytes()?;
            }
            WireType::I32 => {
                self.primitive(decode_fixed32)?;
            }
        }
        Ok(())
    }
}

// ===== KVMetadata =====

/// Subset of `immudb.schema.KVMetadata` we need.
///
/// We only emit `nonIndexable = false` (default), which means
/// the encoded form is empty bytes; we still keep the struct
/// for round-tripping in tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KVMetadata {
    pub deleted: bool,
    pub non_indexable: bool,
    /// A field not represented by this subset was present on the wire.
    /// Hash verification must reject it rather than hash incomplete metadata.
    pub unsupported_fields: bool,
}

impl KVMetadata {
    /// Tag layout: `deleted = 1`, `expiration = 2` (skipped),
    /// `nonIndexable = 3`.
    pub fn encode(&self, out: &mut Vec<u8>) {
        if self.deleted {
            encode_key(1, WireType::Varint, out);
            encode_varint(1, out);
        }
        if self.non_indexable {
            encode_key(3, WireType::Varint, out);
            encode_varint(1, out);
        }
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Varint) => out.deleted = decoder.varint()? != 0,
                (3, WireType::Varint) => out.non_indexable = decoder.varint()? != 0,
                _ => {
                    out.unsupported_fields = true;
                    decoder.skip(wt)?;
                }
            }
        }
        Ok(out)
    }
}

// ===== KeyValue =====

/// `KeyValue { bytes key = 1; bytes value = 2; KVMetadata metadata = 3; }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub metadata: Option<KVMetadata>,
}

impl KeyValue {
    pub fn encode(&self, out: &mut Vec<u8>) {
        encode_key(1, WireType::Len, out);
        encode_len_delim(&self.key, out);
        encode_key(2, WireType::Len, out);
        encode_len_delim(&self.value, out);
        if let Some(m) = &self.metadata {
            // Embedded message: encode body to a temp Vec then wrap.
            let mut body = Vec::new();
            m.encode(&mut body);
            encode_key(3, WireType::Len, out);
            encode_len_delim(&body, out);
        }
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut key: Option<Vec<u8>> = None;
        let mut value: Option<Vec<u8>> = None;
        let mut metadata: Option<KVMetadata> = None;
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => key = Some(decoder.bytes()?.to_vec()),
                (2, WireType::Len) => value = Some(decoder.bytes()?.to_vec()),
                (3, WireType::Len) => {
                    metadata = Some(decoder.message(KVMetadata::decode_with_budget)?);
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(Self {
            key: key.ok_or(LocatedWireError {
                error: WireError::MissingRequiredField,
                byte_offset: input.len(),
            })?,
            value: value.ok_or(LocatedWireError {
                error: WireError::MissingRequiredField,
                byte_offset: input.len(),
            })?,
            metadata,
        })
    }
}

// ===== SetRequest =====

/// `SetRequest { repeated KeyValue KVs = 1; uint32 noWait = 2; ... }`.
///
/// We never emit preconditions; the field exists in the wire
/// schema but is always omitted (default empty repeated).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SetRequest {
    pub kvs: Vec<KeyValue>,
    pub no_wait: bool,
}

impl SetRequest {
    pub fn encode(&self, out: &mut Vec<u8>) {
        for kv in &self.kvs {
            let mut body = Vec::new();
            kv.encode(&mut body);
            encode_key(1, WireType::Len, out);
            encode_len_delim(&body, out);
        }
        if self.no_wait {
            encode_key(2, WireType::Varint, out);
            encode_varint(1, out);
        }
    }
}

// ===== VerifiableSetRequest =====

/// `VerifiableSetRequest { SetRequest setRequest = 1; uint64 proveSinceTx = 2; }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiableSetRequest {
    pub set_request: SetRequest,
    pub prove_since_tx: u64,
}

impl VerifiableSetRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut body = Vec::new();
        self.set_request.encode(&mut body);
        encode_key(1, WireType::Len, &mut out);
        encode_len_delim(&body, &mut out);
        if self.prove_since_tx != 0 {
            encode_key(2, WireType::Varint, &mut out);
            encode_varint(self.prove_since_tx, &mut out);
        }
        out
    }
}

// ===== Signature =====

/// `Signature { bytes publicKey = 1; bytes signature = 2; }`.
///
/// Note the field-tag order matches the upstream proto: `publicKey`
/// is tag 1, `signature` is tag 2. (Be careful — the field order
/// reads "backwards" relative to the human-friendly name of the
/// struct.)
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Signature {
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl Signature {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => out.public_key = decoder.bytes()?.to_vec(),
                (2, WireType::Len) => out.signature = decoder.bytes()?.to_vec(),
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== ImmutableState =====

/// `ImmutableState { string db = 1; uint64 txId = 2; bytes txHash = 3; Signature signature = 4; }`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImmutableState {
    pub db: String,
    pub tx_id: u64,
    pub tx_hash: Vec<u8>,
    pub signature: Option<Signature>,
}

impl ImmutableState {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    /// Decode with byte positions relative to this protobuf message body.
    /// See [`LocatedWireError`] for the offset convention.
    pub fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => out.db = decoder.string()?,
                (2, WireType::Varint) => out.tx_id = decoder.varint()?,
                (3, WireType::Len) => out.tx_hash = decoder.bytes()?.to_vec(),
                (4, WireType::Len) => {
                    out.signature = Some(decoder.message(Signature::decode_with_budget)?);
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== TxHeader =====

/// `TxHeader { uint64 id = 1; bytes prevAlh = 2; int64 ts = 3; ... }`.
///
/// We decode only the fields the verifier needs (`id`, `prevAlh`,
/// `ts`, `nentries`, `eH`, `blTxId`, `blRoot`, `version`).
/// `metadata` is stored as opaque bytes for forward-compat.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TxHeader {
    pub id: u64,
    pub prev_alh: Vec<u8>,
    pub ts: i64,
    pub nentries: i32,
    pub e_h: Vec<u8>,
    pub bl_tx_id: u64,
    pub bl_root: Vec<u8>,
    pub version: i32,
    pub metadata: Option<Vec<u8>>,
}

impl TxHeader {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Varint) => out.id = decoder.varint()?,
                (2, WireType::Len) => out.prev_alh = decoder.bytes()?.to_vec(),
                (3, WireType::Varint) => out.ts = decoder.varint()? as i64,
                (4, WireType::Varint) => out.nentries = decoder.varint()? as i32,
                (5, WireType::Len) => out.e_h = decoder.bytes()?.to_vec(),
                (6, WireType::Varint) => out.bl_tx_id = decoder.varint()?,
                (7, WireType::Len) => out.bl_root = decoder.bytes()?.to_vec(),
                (8, WireType::Varint) => out.version = decoder.varint()? as i32,
                (9, WireType::Len) => out.metadata = Some(decoder.bytes()?.to_vec()),
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== TxEntry =====

/// `TxEntry { bytes key = 1; bytes hValue = 2; int32 vLen = 3; KVMetadata metadata = 4; bytes value = 5; }`.
///
/// Field tag order matches the upstream proto. Note tag 2 is
/// `hValue` (the value digest), not `metadata`; metadata is tag 4.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TxEntry {
    pub key: Vec<u8>,
    pub h_value: Vec<u8>,
    pub v_len: i32,
    pub metadata: Option<KVMetadata>,
    pub value: Vec<u8>,
}

impl TxEntry {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => out.key = decoder.bytes()?.to_vec(),
                (2, WireType::Len) => out.h_value = decoder.bytes()?.to_vec(),
                (3, WireType::Varint) => out.v_len = decoder.varint()? as i32,
                (4, WireType::Len) => {
                    out.metadata = Some(decoder.message(KVMetadata::decode_with_budget)?);
                }
                (5, WireType::Len) => out.value = decoder.bytes()?.to_vec(),
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== Tx =====

/// `Tx { TxHeader header = 1; repeated TxEntry entries = 2; }`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tx {
    pub header: Option<TxHeader>,
    pub entries: Vec<TxEntry>,
}

impl Tx {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => {
                    out.header = Some(decoder.message(TxHeader::decode_with_budget)?);
                }
                (2, WireType::Len) => {
                    decoder.repeated(&mut out.entries, |decoder| {
                        decoder.message(TxEntry::decode_with_budget)
                    })?;
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== LinearProof =====

/// `LinearProof { uint64 sourceTxId = 1; uint64 targetTxId = 2; repeated bytes terms = 3; }`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LinearProof {
    pub source_tx_id: u64,
    pub target_tx_id: u64,
    pub terms: Vec<Vec<u8>>,
}

impl LinearProof {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Varint) => out.source_tx_id = decoder.varint()?,
                (2, WireType::Varint) => out.target_tx_id = decoder.varint()?,
                (3, WireType::Len) => {
                    decoder.repeated(&mut out.terms, |decoder| Ok(decoder.bytes()?.to_vec()))?
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== InclusionProof =====

/// `InclusionProof { int32 leaf = 1; int32 width = 2; repeated bytes terms = 3; }`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InclusionProof {
    pub leaf: i32,
    pub width: i32,
    pub terms: Vec<Vec<u8>>,
}

impl InclusionProof {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Varint) => out.leaf = decoder.varint()? as i32,
                (2, WireType::Varint) => out.width = decoder.varint()? as i32,
                (3, WireType::Len) => {
                    decoder.repeated(&mut out.terms, |decoder| Ok(decoder.bytes()?.to_vec()))?
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== LinearAdvanceProof =====

/// The linear-chain portion not yet covered by a source binary-link tree,
/// plus inclusion paths into the target tree.
///
/// Nested inclusion messages may omit `leaf` and `width`; the verifier
/// must interpret their positions in the enclosing dual-proof context.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LinearAdvanceProof {
    pub linear_proof_terms: Vec<Vec<u8>>,
    pub inclusion_proofs: Vec<InclusionProof>,
}

impl LinearAdvanceProof {
    /// Decode `repeated bytes linearProofTerms = 1` and
    /// `repeated InclusionProof inclusionProofs = 2`.
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => decoder.repeated(&mut out.linear_proof_terms, |decoder| {
                    Ok(decoder.bytes()?.to_vec())
                })?,
                (2, WireType::Len) => {
                    decoder.repeated(&mut out.inclusion_proofs, |decoder| {
                        decoder.message(InclusionProof::decode_with_budget)
                    })?;
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== DualProof =====

/// `DualProof` — see schema.proto for full layout.
///
/// We decode all eight fields but the verifier (Phase 5) is the
/// authority for what they mean. `inclusionProof` and
/// `consistencyProof` are stored as `Vec<Vec<u8>>` — repeated
/// bytes sibling-hash terms.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DualProof {
    pub source_tx_header: Option<TxHeader>,
    pub target_tx_header: Option<TxHeader>,
    pub inclusion_proof: Vec<Vec<u8>>,
    pub consistency_proof: Vec<Vec<u8>>,
    pub target_bl_tx_alh: Vec<u8>,
    pub last_inclusion_proof: Vec<Vec<u8>>,
    pub linear_proof: Option<LinearProof>,
    pub linear_advance_proof: Option<LinearAdvanceProof>,
}

impl DualProof {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => {
                    out.source_tx_header = Some(decoder.message(TxHeader::decode_with_budget)?);
                }
                (2, WireType::Len) => {
                    out.target_tx_header = Some(decoder.message(TxHeader::decode_with_budget)?);
                }
                (3, WireType::Len) => decoder.repeated(&mut out.inclusion_proof, |decoder| {
                    Ok(decoder.bytes()?.to_vec())
                })?,
                (4, WireType::Len) => decoder.repeated(&mut out.consistency_proof, |decoder| {
                    Ok(decoder.bytes()?.to_vec())
                })?,
                (5, WireType::Len) => out.target_bl_tx_alh = decoder.bytes()?.to_vec(),
                (6, WireType::Len) => decoder
                    .repeated(&mut out.last_inclusion_proof, |decoder| {
                        Ok(decoder.bytes()?.to_vec())
                    })?,
                (7, WireType::Len) => {
                    out.linear_proof = Some(decoder.message(LinearProof::decode_with_budget)?);
                }
                (8, WireType::Len) => {
                    out.linear_advance_proof =
                        Some(decoder.message(LinearAdvanceProof::decode_with_budget)?);
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

// ===== VerifiableTx =====

/// `VerifiableTx { Tx tx = 1; DualProof dualProof = 2; Signature signature = 3; }`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VerifiableTx {
    pub tx: Option<Tx>,
    pub dual_proof: Option<DualProof>,
    pub signature: Option<Signature>,
}

impl VerifiableTx {
    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_located(input).map_err(|error| error.error)
    }

    /// Decode with byte positions relative to this protobuf message body.
    /// See [`LocatedWireError`] for the offset convention.
    pub fn decode_located(input: &[u8]) -> LocatedResult<Self> {
        let mut remaining_items = MAX_DECODED_COLLECTION_ITEMS;
        Self::decode_with_budget(input, &mut remaining_items)
    }

    fn decode_with_budget(input: &[u8], remaining_items: &mut usize) -> LocatedResult<Self> {
        let mut out = Self::default();
        let mut decoder = Decoder::new(input, remaining_items)?;
        while !decoder.finished() {
            let (tag, wt) = decoder.key()?;
            match (tag, wt) {
                (1, WireType::Len) => {
                    out.tx = Some(decoder.message(Tx::decode_with_budget)?);
                }
                (2, WireType::Len) => {
                    out.dual_proof = Some(decoder.message(DualProof::decode_with_budget)?);
                }
                (3, WireType::Len) => {
                    out.signature = Some(decoder.message(Signature::decode_with_budget)?);
                }
                _ => decoder.skip(wt)?,
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn many_entry_transaction(count: usize) -> Vec<u8> {
        let mut header = Vec::new();
        encode_key(1, WireType::Varint, &mut header);
        encode_varint(17, &mut header);
        encode_key(4, WireType::Varint, &mut header);
        encode_varint(count as u64, &mut header);
        let mut tx = Vec::new();
        encode_key(1, WireType::Len, &mut tx);
        encode_len_delim(&header, &mut tx);
        for ordinal in 0..count {
            let key = alloc::format!(
                "audit/01234567-89ab-4cde-8fab-0123456789ab/00000000000000000001/{ordinal:018}"
            );
            assert_eq!(key.len(), 82);
            let mut entry = Vec::new();
            encode_key(1, WireType::Len, &mut entry);
            encode_len_delim(key.as_bytes(), &mut entry);
            encode_key(2, WireType::Len, &mut entry);
            encode_len_delim(&[0xab; 32], &mut entry);
            encode_key(3, WireType::Varint, &mut entry);
            encode_varint(512, &mut entry);
            encode_key(2, WireType::Len, &mut tx);
            encode_len_delim(&entry, &mut tx);
        }
        tx
    }

    #[test]
    fn large_nested_transaction_with_realistic_audit_keys_decodes() {
        let tx = many_entry_transaction(1000);
        assert!(tx.len() > DEFAULT_FIELD_CAP);
        let (response, _) = embed(&[1], &tx);
        assert!(response.len() <= MAX_PROTOBUF_MESSAGE_BYTES);
        let decoded = VerifiableTx::decode_located(&response).unwrap();
        let tx = decoded.tx.as_ref().unwrap();
        assert_eq!(tx.entries.len(), 1000);
        assert_eq!(tx.header.as_ref().unwrap().nentries, 1000);
        assert_eq!(tx.entries[999].key.len(), 82);
        assert!(tx.entries[999].key.ends_with(b"000000000000000999"));
        assert_eq!(tx.entries[999].h_value, [0xab; 32]);
        assert_eq!(tx.entries[999].v_len, 512);
        assert_eq!(VerifiableTx::decode(&response).unwrap(), decoded);
    }

    #[test]
    fn malicious_empty_items_exhaust_one_finite_root_budget() {
        for (path, tag) in [(&[1][..], 2), (&[2, 8][..], 2)] {
            let mut body = Vec::new();
            for _ in 0..=MAX_DECODED_COLLECTION_ITEMS {
                encode_key(tag, WireType::Len, &mut body);
                encode_len_delim(&[], &mut body);
            }
            let (input, body_start) = embed(path, &body);
            assert!(input.len() < MAX_PROTOBUF_MESSAGE_BYTES);
            assert_eq!(
                VerifiableTx::decode_located(&input).unwrap_err(),
                LocatedWireError {
                    error: WireError::OversizedField,
                    byte_offset: body_start + MAX_DECODED_COLLECTION_ITEMS * 2,
                }
            );
        }
    }

    #[test]
    fn repeated_item_budget_is_shared_across_siblings_and_nested_levels() {
        // Two empty Tx entries consume two slots. A following dual proof may
        // consume only one more digest slot; a fourth item fails at its key.
        let input = [0x0a, 4, 0x12, 0, 0x12, 0, 0x12, 4, 0x1a, 0, 0x1a, 0];
        let mut budget = 3;
        assert_eq!(
            VerifiableTx::decode_with_budget(&input, &mut budget).unwrap_err(),
            LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: 10,
            }
        );
        assert_eq!(budget, 0);

        // The inclusion wrapper itself consumes a slot, then its two digest
        // terms consume the remaining slots. Every parent translates offsets.
        let (input, body_start) = embed(&[2, 8, 2], &[0x1a, 0, 0x1a, 0, 0x1a, 0]);
        let mut budget = 3;
        assert_eq!(
            VerifiableTx::decode_with_budget(&input, &mut budget).unwrap_err(),
            LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: body_start + 4,
            }
        );
    }

    #[test]
    fn exhausted_budget_does_not_grow_vector_or_decode_item() {
        let mut budget = 0;
        let mut decoder = Decoder::new(&[0x12, 0], &mut budget).unwrap();
        decoder.key().unwrap();
        let mut entries: Vec<TxEntry> = Vec::new();
        assert_eq!(
            decoder.repeated(&mut entries, |_| panic!("must not decode over-budget item")),
            Err(LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: 0,
            })
        );
        assert_eq!(entries.capacity(), 0);
    }

    #[test]
    fn every_digest_collection_charges_before_growth() {
        let cases: &[(&[u32], u32, usize)] = &[
            (&[2], 3, 0),
            (&[2], 4, 0),
            (&[2], 6, 0),
            (&[2, 7], 3, 0),
            (&[2, 8], 1, 0),
            (&[2, 8, 2], 3, 1),
        ];
        for &(path, tag, wrapper_cost) in cases {
            let mut body = Vec::new();
            for _ in 0..4 {
                encode_key(tag, WireType::Len, &mut body);
                encode_len_delim(&[], &mut body);
            }
            let (input, body_start) = embed(path, &body);
            let mut budget = 3;
            assert_eq!(
                VerifiableTx::decode_with_budget(&input, &mut budget).unwrap_err(),
                LocatedWireError {
                    error: WireError::OversizedField,
                    byte_offset: body_start + (3 - wrapper_cost) * 2,
                },
                "path={path:?}, tag={tag}"
            );
        }
    }

    #[test]
    fn codec_pairs_keep_allowance_for_empty_inclusion_messages() {
        // Codec-valid paired messages require two slots per linear digest.
        // Empty paths are deliberately left for context-sensitive verification,
        // not given an invented decoder-level validity rule. This test does
        // not claim that this synthetic large proof verifies cryptographically.
        let count = MAX_PROTOBUF_MESSAGE_BYTES / 32 / 2 + 1;
        let mut advance = Vec::new();
        for _ in 0..count {
            encode_key(1, WireType::Len, &mut advance);
            encode_len_delim(&[0x42; 32], &mut advance);
        }
        for _ in 0..count - 1 {
            encode_key(2, WireType::Len, &mut advance);
            encode_len_delim(&[], &mut advance);
        }
        assert!(count * 2 - 1 > MAX_PROTOBUF_MESSAGE_BYTES / 32);
        let (input, _) = embed(&[2, 8], &advance);
        assert!(input.len() < MAX_PROTOBUF_MESSAGE_BYTES);
        let result = VerifiableTx::decode_located(&input).unwrap();
        let proof = result.dual_proof.unwrap().linear_advance_proof.unwrap();
        assert_eq!(proof.linear_proof_terms.len(), count);
        assert_eq!(proof.inclusion_proofs.len(), count - 1);
        assert!(proof
            .inclusion_proofs
            .iter()
            .all(|proof| proof.terms.is_empty()));
        assert!(proof.inclusion_proofs.capacity() < count * 2);
    }

    #[test]
    fn decoded_metadata_bound_is_explicit_and_not_a_wire_size_claim() {
        let largest_slot = core::mem::size_of::<TxEntry>()
            .max(core::mem::size_of::<InclusionProof>())
            .max(core::mem::size_of::<Vec<u8>>());
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(largest_slot, 80);
            assert_eq!(
                2 * MAX_DECODED_COLLECTION_ITEMS * largest_slot,
                40 * 1024 * 1024
            );
        }
        assert!(MAX_DECODED_COLLECTION_ITEMS * largest_slot > MAX_PROTOBUF_MESSAGE_BYTES);
    }

    #[test]
    fn every_root_decoder_rejects_overall_cap_before_parsing_fields() {
        // Deliberately invalid first byte: aggregate rejection must win before
        // field parsing (and therefore before any field-owned allocation).
        let input = alloc::vec![0xff; MAX_PROTOBUF_MESSAGE_BYTES + 1];
        let expected = LocatedWireError {
            error: WireError::OversizedField,
            byte_offset: MAX_PROTOBUF_MESSAGE_BYTES,
        };
        macro_rules! check {
            ($($message:ident),+ $(,)?) => {$(
                assert_eq!($message::decode_located(&input).unwrap_err(), expected);
                assert_eq!($message::decode(&input).unwrap_err(), expected.error);
            )+};
        }
        check!(
            KVMetadata,
            KeyValue,
            Signature,
            ImmutableState,
            TxHeader,
            TxEntry,
            Tx,
            LinearProof,
            InclusionProof,
            LinearAdvanceProof,
            DualProof,
            VerifiableTx,
        );
    }

    #[test]
    fn root_aggregate_cap_accepts_exact_boundary_without_relaxing_unknown_fields() {
        // Many small unknown varints, not one oversized unknown bytes field.
        // No fields in this body require owned allocation during decoding.
        let mut input = Vec::with_capacity(MAX_PROTOBUF_MESSAGE_BYTES + 1);
        for _ in 0..MAX_PROTOBUF_MESSAGE_BYTES / 2 {
            input.extend_from_slice(&[0x78, 0]);
        }
        assert_eq!(input.len(), MAX_PROTOBUF_MESSAGE_BYTES);
        assert_eq!(
            ImmutableState::decode_located(&input).unwrap(),
            ImmutableState::default()
        );
        assert_eq!(
            VerifiableTx::decode_located(&input).unwrap(),
            VerifiableTx::default()
        );
        input.push(0);
        assert_eq!(
            VerifiableTx::decode_located(&input).unwrap_err(),
            LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: MAX_PROTOBUF_MESSAGE_BYTES,
            }
        );
    }

    #[test]
    fn oversized_nested_aggregate_reports_its_length_prefix() {
        for path in [&[1][..], &[2, 7][..], &[2, 8, 2][..]] {
            let mut declared = Vec::new();
            encode_key(*path.last().unwrap(), WireType::Len, &mut declared);
            let length_offset = declared.len();
            encode_varint((MAX_PROTOBUF_MESSAGE_BYTES + 1) as u64, &mut declared);
            let (mut input, parent_start) = embed(&path[..path.len() - 1], &declared);
            input.extend_from_slice(&[0x78, 0]);
            assert_eq!(
                VerifiableTx::decode_located(&input).unwrap_err(),
                LocatedWireError {
                    error: WireError::OversizedField,
                    byte_offset: parent_start + length_offset,
                }
            );
        }
    }

    #[test]
    fn oversized_individual_strings_bytes_and_unknown_fields_remain_rejected() {
        for tag in [1, 3, 99] {
            let mut input = alloc::vec![0x10, 1];
            encode_key(tag, WireType::Len, &mut input);
            let length_offset = input.len();
            encode_len_delim(&alloc::vec![b'x'; DEFAULT_FIELD_CAP + 1], &mut input);
            assert_state_error(&input, WireError::OversizedField, length_offset);
        }
        // A nested TxEntry key remains an individual field, even though its
        // Tx/VerifiableTx ancestors now allow larger aggregate messages.
        let mut entry = alloc::vec![0x0a];
        encode_len_delim(&alloc::vec![b'k'; DEFAULT_FIELD_CAP + 1], &mut entry);
        let (input, entry_start) = embed(&[1, 2], &entry);
        assert_eq!(
            VerifiableTx::decode_located(&input).unwrap_err(),
            LocatedWireError {
                error: WireError::OversizedField,
                byte_offset: entry_start + 1,
            }
        );
    }

    #[test]
    fn malformed_large_child_keeps_root_relative_offset_before_outer_end() {
        let mut tx = many_entry_transaction(1000);
        tx.push(0x80); // truncated key in an otherwise valid large transaction
        let (mut input, tx_start) = embed(&[1], &tx);
        input.extend_from_slice(&[0x78, 0]);
        let error = VerifiableTx::decode_located(&input).unwrap_err();
        assert_eq!(
            error,
            LocatedWireError {
                error: WireError::Truncated,
                byte_offset: tx_start + tx.len(),
            }
        );
        assert!(error.byte_offset > DEFAULT_FIELD_CAP);
        assert!(error.byte_offset < input.len());
    }

    fn assert_state_error(input: &[u8], error: WireError, byte_offset: usize) {
        assert_eq!(
            ImmutableState::decode_located(input).unwrap_err(),
            LocatedWireError { error, byte_offset },
            "input: {input:02x?}",
        );
        assert_eq!(ImmutableState::decode(input), Err(error));
        assert!(byte_offset <= input.len());
    }

    #[test]
    fn located_primitive_errors_have_exact_nonzero_positions() {
        let cases: &[(&[u8], WireError, usize)] = &[
            (&[0x80], WireError::Truncated, 1),       // field key
            (&[0x10], WireError::Truncated, 1),       // value varint
            (&[0x0a], WireError::Truncated, 1),       // absent length
            (&[0x0a, 0x80], WireError::Truncated, 2), // length varint
            (&[0x0a, 3, b'a'], WireError::OversizedField, 1),
            (&[0x9d, 0x06, 1], WireError::Truncated, 3), // skipped fixed32
            (&[0x99, 0x06, 1, 2], WireError::Truncated, 4), // skipped fixed64
            (&[0x98, 0x06, 0x80], WireError::Truncated, 3), // skipped varint
            (&[0x9a, 0x06, 3, 1], WireError::OversizedField, 2), // skipped bytes
            (&[0x9b, 0x06], WireError::UnknownWireType, 0), // two-byte key
        ];
        for &(suffix, error, offset) in cases {
            // A preceding valid field proves the location is not an arbitrary
            // zero or merely relative to the primitive that happened to fail.
            let mut input = alloc::vec![0x10, 1];
            input.extend_from_slice(suffix);
            assert_state_error(&input, error, offset + 2);
        }
    }

    #[test]
    fn located_overflow_points_to_consumed_offending_byte() {
        for prefix in [&[][..], &[0x10][..], &[0x0a][..]] {
            let mut input = alloc::vec![0x10, 1];
            input.extend_from_slice(prefix);
            input.extend_from_slice(&[0x80; 9]);
            input.push(2); // two high bits cannot fit in u64
            let offset = input.len() - 1;
            assert_state_error(&input, WireError::VarintOverflow, offset);

            // Preserve the existing parser's distinction: ten continuation
            // bytes at EOF are truncated; a consumed eleventh byte overflows.
            *input.last_mut().unwrap() = 0x80;
            assert_state_error(&input, WireError::Truncated, input.len());
            input.push(0);
            let offset = input.len() - 1;
            assert_state_error(&input, WireError::VarintOverflow, offset);
        }
    }

    #[test]
    fn located_invalid_utf8_identifies_first_invalid_body_byte() {
        // A two-byte valid character precedes the invalid byte.
        assert_state_error(
            &[0x10, 1, 0x0a, 4, 0xc3, 0xa9, 0xff, b'x'],
            WireError::InvalidUtf8,
            6,
        );
        // An incomplete character within a complete byte string points to the
        // start of that character, not to a missing protobuf byte.
        assert_state_error(&[0x0a, 2, b'x', 0xc3], WireError::InvalidUtf8, 3);
    }

    #[test]
    fn located_oversized_field_points_to_length_prefix_without_allocating_body() {
        let mut input = alloc::vec![0x10, 1, 0x1a];
        encode_varint((DEFAULT_FIELD_CAP + 1) as u64, &mut input);
        assert_state_error(&input, WireError::OversizedField, 3);

        let mut input = alloc::vec![0x1a];
        encode_varint(u64::MAX, &mut input);
        assert_state_error(&input, WireError::OversizedField, 1);

        // The existing cap still accepts its exact boundary.
        let body = alloc::vec![0; DEFAULT_FIELD_CAP];
        let mut input = alloc::vec![0x1a];
        encode_len_delim(&body, &mut input);
        assert_eq!(
            ImmutableState::decode_located(&input).unwrap().tx_hash,
            body
        );
    }

    fn embed(path: &[u32], payload: &[u8]) -> (Vec<u8>, usize) {
        let mut body = payload.to_vec();
        let mut body_start = 0;
        for &tag in path.iter().rev() {
            let mut parent = Vec::new();
            encode_key(tag, WireType::Len, &mut parent);
            encode_varint(body.len() as u64, &mut parent);
            body_start += parent.len();
            parent.extend_from_slice(&body);
            body = parent;
        }
        (body, body_start)
    }

    #[test]
    fn located_nested_errors_translate_every_response_child_path() {
        let paths: &[&[u32]] = &[
            &[1],
            &[1, 1],
            &[1, 2],
            &[1, 2, 4], // Tx/header/entry/metadata
            &[2],
            &[2, 1],
            &[2, 2],
            &[2, 7], // DualProof/headers/linear
            &[2, 8],
            &[2, 8, 2], // linear advance/inclusion
            &[3],       // Signature
        ];
        for path in paths {
            for (payload, error, offset) in [
                (&[0x80][..], WireError::Truncated, 1),
                (&[0x0f][..], WireError::UnknownWireType, 0),
                (&[0x7a, 5, 0][..], WireError::OversizedField, 1),
            ] {
                let (mut input, body_start) = embed(path, payload);
                input.extend_from_slice(&[0xf8, 0x07, 0]); // valid outer field
                let located = VerifiableTx::decode_located(&input).unwrap_err();
                assert_eq!(
                    located,
                    LocatedWireError {
                        error,
                        byte_offset: body_start + offset,
                    },
                    "path: {path:?}"
                );
                assert!(located.byte_offset < input.len());
                assert_eq!(VerifiableTx::decode(&input), Err(error));
            }
        }
        // An embedded EOF is not the enclosing message's EOF.
        assert_state_error(&[0x22, 1, 0x80, 0x10, 1], WireError::Truncated, 3);
    }

    #[test]
    fn located_nested_offsets_include_multibyte_lengths_and_skipped_fields() {
        // 99/bytes is unknown to Signature, with a two-byte tag and length.
        let mut signature = Vec::new();
        encode_key(99, WireType::Len, &mut signature);
        encode_len_delim(&[0; 130], &mut signature);
        assert_eq!(signature.len(), 134);
        signature.push(0x80); // truncated next field key
        let mut input = alloc::vec![0x10, 7, 0x22];
        encode_len_delim(&signature, &mut input);
        input.extend_from_slice(&[0x10, 9]);
        // 2 preceding bytes + 1 tag + 2 length bytes + 135 child bytes.
        assert_state_error(&input, WireError::Truncated, 140);
    }

    #[test]
    fn located_api_keeps_defaults_unknown_fields_and_wrong_wire_type_behavior() {
        assert_eq!(
            ImmutableState::decode_located(&[]).unwrap(),
            ImmutableState::default()
        );
        assert_eq!(
            VerifiableTx::decode_located(&[]).unwrap(),
            VerifiableTx::default()
        );
        // Known tags with a different accepted wire type continue to be skipped.
        let input = [0x08, 1, 0x15, 0, 0, 0, 0, 0x9a, 0x06, 0];
        assert_eq!(
            ImmutableState::decode_located(&input).unwrap(),
            ImmutableState::default()
        );
        assert_eq!(
            ImmutableState::decode(&input).unwrap(),
            ImmutableState::default()
        );
        assert_eq!(
            KeyValue::decode_located(&[0x0a, 0]).unwrap_err(),
            LocatedWireError {
                error: WireError::MissingRequiredField,
                byte_offset: 2,
            }
        );
    }

    #[test]
    fn located_live_fixtures_and_every_truncated_prefix_remain_bounded() {
        let state = include_bytes!("../../tests/proof_vectors/state_v1_w0001.bin");
        let tx = include_bytes!("../../tests/proof_vectors/tx_w0001.pb");
        let decoded = ImmutableState::decode_located(state).unwrap();
        assert_eq!(decoded.tx_id, 1);
        assert_eq!(decoded.db, "defaultdb");
        assert_eq!(decoded, ImmutableState::decode(state).unwrap());
        let decoded = VerifiableTx::decode_located(tx).unwrap();
        assert_eq!(decoded.tx.as_ref().unwrap().header.as_ref().unwrap().id, 1);
        assert_eq!(decoded, VerifiableTx::decode(tx).unwrap());
        for end in 0..state.len() {
            if let Err(located) = ImmutableState::decode_located(&state[..end]) {
                assert!(located.byte_offset <= end);
                assert_eq!(ImmutableState::decode(&state[..end]), Err(located.error));
            }
        }
        for end in 0..tx.len() {
            if let Err(located) = VerifiableTx::decode_located(&tx[..end]) {
                assert!(located.byte_offset <= end);
                assert_eq!(VerifiableTx::decode(&tx[..end]), Err(located.error));
            }
        }
    }

    #[test]
    fn located_all_one_and_two_byte_inputs_remain_bounded() {
        for first in 0..=u8::MAX {
            for second in 0..=u8::MAX {
                let bytes = [first, second];
                for input in [&bytes[..1], &bytes[..]] {
                    if let Err(error) = ImmutableState::decode_located(input) {
                        assert!(error.byte_offset <= input.len());
                        assert_eq!(ImmutableState::decode(input), Err(error.error));
                    }
                    if let Err(error) = VerifiableTx::decode_located(input) {
                        assert!(error.byte_offset <= input.len());
                        assert_eq!(VerifiableTx::decode(input), Err(error.error));
                    }
                }
            }
        }
    }

    #[test]
    fn metadata_unknown_fields_are_not_silently_hashable() {
        for field in [2, 99] {
            let mut bytes = Vec::new();
            encode_key(field, WireType::Len, &mut bytes);
            encode_len_delim(&[], &mut bytes);
            assert!(KVMetadata::decode(&bytes).unwrap().unsupported_fields);
        }
        assert!(!KVMetadata::decode(&[]).unwrap().unsupported_fields);
    }

    #[test]
    fn metadata_wrong_wire_type_is_not_silently_hashable() {
        assert!(KVMetadata::decode(&[0x0a, 0]).unwrap().unsupported_fields);
        assert!(KVMetadata::decode(&[0x1a, 0]).unwrap().unsupported_fields);
    }

    #[test]
    fn keyvalue_encode_decode_roundtrip() {
        let kv = KeyValue {
            key: b"audit/host-1/000001".to_vec(),
            value: b"{\"action\":\"auth_login\"}".to_vec(),
            metadata: Some(KVMetadata {
                deleted: false,
                non_indexable: false,
                unsupported_fields: false,
            }),
        };
        let mut buf = Vec::new();
        kv.encode(&mut buf);
        let decoded = KeyValue::decode(&buf).unwrap();
        // metadata round-trips as default (empty body) ⇒ Some(default).
        assert_eq!(decoded.key, kv.key);
        assert_eq!(decoded.value, kv.value);
    }

    #[test]
    fn keyvalue_decode_missing_key_rejected() {
        let mut buf = Vec::new();
        // Only encode value (tag 2).
        encode_key(2, WireType::Len, &mut buf);
        encode_len_delim(b"v", &mut buf);
        assert_eq!(
            KeyValue::decode(&buf).unwrap_err(),
            WireError::MissingRequiredField
        );
    }

    #[test]
    fn set_request_encodes_multiple_kvs() {
        let req = SetRequest {
            kvs: alloc::vec![
                KeyValue {
                    key: b"k1".to_vec(),
                    value: b"v1".to_vec(),
                    metadata: None,
                },
                KeyValue {
                    key: b"k2".to_vec(),
                    value: b"v2".to_vec(),
                    metadata: None,
                },
            ],
            no_wait: false,
        };
        let mut buf = Vec::new();
        req.encode(&mut buf);
        // Two `KVs` field instances of tag 1 wire type 2.
        assert_eq!(buf[0], (1 << 3) | 2);
        // The second occurrence should also start with tag 1.
        let mut cur = 0;
        let (tag, wt) = decode_key(&buf, &mut cur).unwrap();
        assert_eq!(tag, 1);
        assert_eq!(wt, WireType::Len);
        let _body = decode_len_delim(&buf, &mut cur, DEFAULT_FIELD_CAP).unwrap();
        let (tag2, wt2) = decode_key(&buf, &mut cur).unwrap();
        assert_eq!(tag2, 1);
        assert_eq!(wt2, WireType::Len);
    }

    #[test]
    fn verifiable_set_request_with_prove_since_tx() {
        let req = VerifiableSetRequest {
            set_request: SetRequest::default(),
            prove_since_tx: 42,
        };
        let buf = req.encode();
        // Should contain tag 2 varint = 42 somewhere.
        // Tag 2, wire type 0 ⇒ key byte = (2 << 3) = 0x10.
        assert!(buf.contains(&0x10u8));
    }

    #[test]
    fn verifiable_set_request_zero_omits_prove_since_tx() {
        let req = VerifiableSetRequest {
            set_request: SetRequest::default(),
            prove_since_tx: 0,
        };
        let buf = req.encode();
        // Tag 2 wire type 0 key byte = (2 << 3) = 0x10; default value
        // omission means it must NOT appear anywhere in the encoding.
        assert!(!buf.contains(&0x10u8));
    }

    #[test]
    fn immutable_state_decode_full() {
        // Manually construct ImmutableState{db="t", txId=7, txHash=[1,2,3],
        // signature{publicKey=[10,11], signature=[4,5]}}.
        let mut sig_body = Vec::new();
        encode_key(1, WireType::Len, &mut sig_body); // publicKey
        encode_len_delim(&[10u8, 11], &mut sig_body);
        encode_key(2, WireType::Len, &mut sig_body); // signature
        encode_len_delim(&[4u8, 5], &mut sig_body);
        let mut buf = Vec::new();
        encode_key(1, WireType::Len, &mut buf);
        encode_len_delim(b"t", &mut buf);
        encode_key(2, WireType::Varint, &mut buf);
        encode_varint(7, &mut buf);
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[1u8, 2, 3], &mut buf);
        encode_key(4, WireType::Len, &mut buf);
        encode_len_delim(&sig_body, &mut buf);
        let st = ImmutableState::decode(&buf).unwrap();
        assert_eq!(st.db, "t");
        assert_eq!(st.tx_id, 7);
        assert_eq!(st.tx_hash, alloc::vec![1, 2, 3]);
        let sig = st.signature.unwrap();
        assert_eq!(sig.public_key, alloc::vec![10, 11]);
        assert_eq!(sig.signature, alloc::vec![4, 5]);
    }

    /// Regression test for the v0.2.1 vendoring round-trip: the
    /// tag numbers in this test are read out of the *upstream*
    /// `audit-export/vendor/schema.proto`. If you ever re-vendor
    /// from a new immudb release, re-verify these constants
    /// against the new file before bumping `IMMUDB_SCHEMA_SHA`.
    #[test]
    fn upstream_proto_field_tags_pinned() {
        // Signature: publicKey = 1, signature = 2 (NOT the other way).
        let mut sig_body = Vec::new();
        encode_key(1, WireType::Len, &mut sig_body);
        encode_len_delim(b"PUB", &mut sig_body);
        encode_key(2, WireType::Len, &mut sig_body);
        encode_len_delim(b"SIG", &mut sig_body);
        let s = Signature::decode(&sig_body).unwrap();
        assert_eq!(s.public_key, b"PUB");
        assert_eq!(s.signature, b"SIG");

        // TxEntry: key=1, hValue=2, vLen=3, metadata=4, value=5.
        let mut tx_entry = Vec::new();
        encode_key(1, WireType::Len, &mut tx_entry);
        encode_len_delim(b"K", &mut tx_entry);
        encode_key(2, WireType::Len, &mut tx_entry);
        encode_len_delim(b"H", &mut tx_entry);
        encode_key(3, WireType::Varint, &mut tx_entry);
        encode_varint(42, &mut tx_entry);
        encode_key(4, WireType::Len, &mut tx_entry);
        encode_len_delim(&[], &mut tx_entry); // empty metadata
        encode_key(5, WireType::Len, &mut tx_entry);
        encode_len_delim(b"V", &mut tx_entry);
        let e = TxEntry::decode(&tx_entry).unwrap();
        assert_eq!(e.key, b"K");
        assert_eq!(e.h_value, b"H");
        assert_eq!(e.v_len, 42);
        assert!(e.metadata.is_some());
        assert_eq!(e.value, b"V");
    }

    #[test]
    fn unknown_field_skipped() {
        // ImmutableState body containing an unknown tag 99 first.
        let mut buf = Vec::new();
        encode_key(99, WireType::Len, &mut buf);
        encode_len_delim(b"future-field", &mut buf);
        encode_key(1, WireType::Len, &mut buf);
        encode_len_delim(b"db1", &mut buf);
        let st = ImmutableState::decode(&buf).unwrap();
        assert_eq!(st.db, "db1");
    }

    #[test]
    fn linear_proof_decode_terms_in_order() {
        let mut buf = Vec::new();
        encode_key(1, WireType::Varint, &mut buf);
        encode_varint(10, &mut buf);
        encode_key(2, WireType::Varint, &mut buf);
        encode_varint(20, &mut buf);
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[0xaa; 32], &mut buf);
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[0xbb; 32], &mut buf);
        let p = LinearProof::decode(&buf).unwrap();
        assert_eq!(p.source_tx_id, 10);
        assert_eq!(p.target_tx_id, 20);
        assert_eq!(p.terms.len(), 2);
        assert_eq!(p.terms[0][0], 0xaa);
        assert_eq!(p.terms[1][0], 0xbb);
    }

    #[test]
    fn inclusion_proof_decode_basic() {
        let mut buf = Vec::new();
        encode_key(1, WireType::Varint, &mut buf);
        encode_varint(3, &mut buf);
        encode_key(2, WireType::Varint, &mut buf);
        encode_varint(8, &mut buf);
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[0xcc; 32], &mut buf);
        let p = InclusionProof::decode(&buf).unwrap();
        assert_eq!(p.leaf, 3);
        assert_eq!(p.width, 8);
        assert_eq!(p.terms.len(), 1);
    }

    #[test]
    fn tx_header_decode_subset() {
        let mut buf = Vec::new();
        encode_key(1, WireType::Varint, &mut buf);
        encode_varint(99, &mut buf);
        encode_key(3, WireType::Varint, &mut buf);
        encode_varint(1_700_000_000, &mut buf);
        encode_key(4, WireType::Varint, &mut buf);
        encode_varint(2, &mut buf);
        let h = TxHeader::decode(&buf).unwrap();
        assert_eq!(h.id, 99);
        assert_eq!(h.ts, 1_700_000_000);
        assert_eq!(h.nentries, 2);
    }

    #[test]
    fn dual_proof_decode_repeated_terms() {
        let mut buf = Vec::new();
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[0x11; 32], &mut buf);
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&[0x22; 32], &mut buf);
        encode_key(4, WireType::Len, &mut buf);
        encode_len_delim(&[0x33; 32], &mut buf);
        let p = DualProof::decode(&buf).unwrap();
        assert_eq!(p.inclusion_proof.len(), 2);
        assert_eq!(p.consistency_proof.len(), 1);
    }

    #[test]
    fn verifiable_tx_decode_nested() {
        // Build a minimal VerifiableTx with just a Signature subfield.
        // Signature: publicKey (tag 1) = "PK", signature (tag 2) = [1,2,3].
        let mut sig_body = Vec::new();
        encode_key(1, WireType::Len, &mut sig_body);
        encode_len_delim(b"PK", &mut sig_body);
        encode_key(2, WireType::Len, &mut sig_body);
        encode_len_delim(&[1u8, 2, 3], &mut sig_body);
        let mut buf = Vec::new();
        encode_key(3, WireType::Len, &mut buf);
        encode_len_delim(&sig_body, &mut buf);
        let vt = VerifiableTx::decode(&buf).unwrap();
        let s = vt.signature.unwrap();
        assert_eq!(s.public_key, b"PK");
        assert_eq!(s.signature, alloc::vec![1, 2, 3]);
    }

    #[test]
    fn malformed_input_does_not_panic() {
        // Random bytes — must not panic, must return Err.
        let bad = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        let _ = ImmutableState::decode(&bad);
        let _ = TxHeader::decode(&bad);
        let _ = DualProof::decode(&bad);
        let _ = VerifiableTx::decode(&bad);
    }
}
