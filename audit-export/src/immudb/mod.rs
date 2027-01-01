// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Clean-room immudb gRPC client subset.
//!
//! This module ships the wire-level pieces of the
//! `audit-export-immudb-client` capability:
//!
//! - [`wire`] — protobuf wire-format primitives (varint,
//!   length-delimited, fixed-width). Robust against malformed
//!   input: every decoder rejects, never panics, never
//!   allocates beyond the input length.
//! - [`schema`] — hand-translated subset of immudb's
//!   `pkg/api/schema/schema.proto`. Encode messages we send
//!   (`KeyValue`, `SetRequest`, `VerifiableSetRequest`); decode
//!   messages we receive (`ImmutableState`, `Signature`, `Tx`,
//!   `TxHeader`, `TxEntry`, `LinearProof`, `InclusionProof`,
//!   `DualProof`, `VerifiableTx`).
//!
//! Phases 4 (gRPC client) and 5 (verifier) build on top of
//! these.

pub mod atomic_state;
pub mod client;
pub mod consistency;
mod consistency_tree;
pub mod schema;
pub mod signed_state;
pub mod state;
pub mod transport;
pub mod verified_write;
pub mod verify;
pub mod wire;

/// Errors surfaced by the immudb wire-format codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// Input ended in the middle of a varint or length-delimited body.
    Truncated,
    /// A varint exceeded the maximum 10-byte u64 representation.
    VarintOverflow,
    /// A length-delimited field declared a length larger than the
    /// remaining input or larger than the cap configured by the
    /// caller.
    OversizedField,
    /// Wire-type bits in a field key were not one of the four
    /// values we accept (0, 1, 2, 5).
    UnknownWireType,
    /// A `string` field contained bytes that were not valid UTF-8.
    InvalidUtf8,
    /// A required field of a message was absent on decode.
    MissingRequiredField,
    /// A field's wire type did not match the expected type for its tag.
    WireTypeMismatch,
}

/// Result alias for immudb wire-format operations.
pub type Result<T> = core::result::Result<T, WireError>;

/// A wire error located within the protobuf message body passed to the decoder.
///
/// `byte_offset` is zero-based and excludes any transport framing (including
/// the five-byte gRPC prefix). It is the offending byte for varint overflow or
/// invalid UTF-8, the key start for an unsupported wire type, or the length
/// prefix start for an oversized field. A truncated primitive or missing
/// required field points to the first missing byte, so the message length is
/// a valid offset. Embedded-message positions are translated into the original
/// root body, including when the child's end precedes the root body's end.
/// A whole input beyond the aggregate cap points to its first disallowed byte,
/// [`MAX_PROTOBUF_MESSAGE_BYTES`], before any field is decoded or allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocatedWireError {
    pub error: WireError,
    pub byte_offset: usize,
}

/// Result alias for schema decoders that retain wire-error locations.
pub type LocatedResult<T> = core::result::Result<T, LocatedWireError>;

/// Conservative outgoing gRPC request budget, including its five-byte prefix.
/// The batcher reserves framing/wrapper overhead before selecting records.
pub const MAX_GRPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum `KeyValue` entries in one outgoing `VerifiableSet` request, which
/// immudb commits as a single transaction.
///
/// immudb v1.11.0 (commit `f07d3ac`, the vendored schema pin) creates every
/// database with `store.DefaultMaxTxEntries = 1 << 10` entries per
/// transaction (`embedded/store/options.go:37`; the server-side database
/// default is set at `pkg/server/db_options.go:151`). The limit is fixed per
/// database at creation: `MaxTxEntries` is marked permanent
/// (`pkg/server/db_options.go:63`) and a settings update that changes it is
/// refused (`db_options.go:441-444`). A request with more entries fails with
/// gRPC status UNKNOWN (2), which [`client::GrpcStatus::classify`] treats as a
/// hard, non-retryable failure.
///
/// Request builders must therefore cut a batch at this many records even when
/// `batch_size` is larger (it may be up to [`crate::config::BATCH_SIZE_MAX`]).
/// A database created with a smaller limit needs `batch_size` at or below
/// that limit. The schema-pin check compares only `schema.proto`, so re-check
/// this value against `options.go` whenever the pin moves.
pub const MAX_TX_ENTRIES_PER_REQUEST: usize = 1024;

/// Incoming protobuf body and embedded aggregate-message bound. The inbound
/// transport permits this body plus its five-byte gRPC prefix. This distinct
/// response contract does not relax the outgoing framed-request budget.
pub const MAX_PROTOBUF_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Cap on each individual byte/string field and skipped unknown field.
/// Known embedded messages instead use [`MAX_PROTOBUF_MESSAGE_BYTES`], so a
/// large transaction may contain many individually bounded entries.
pub const DEFAULT_FIELD_CAP: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_tx_entries_per_request_pins_immudb_v1_11_default() {
        // immudb v1.11.0 (f07d3ac) embedded/store/options.go:37:
        // `const DefaultMaxTxEntries = 1 << 10 // 1024`.
        assert_eq!(MAX_TX_ENTRIES_PER_REQUEST, 1 << 10);
        assert_eq!(MAX_TX_ENTRIES_PER_REQUEST, 1024);
        // batch_size keeps its 1..=10,000 range, so for the largest
        // configurable batch the entry cap is the limit that applies.
        let largest_batch = crate::config::BATCH_SIZE_MAX as usize;
        assert_eq!(largest_batch.min(MAX_TX_ENTRIES_PER_REQUEST), 1024);
    }
}
