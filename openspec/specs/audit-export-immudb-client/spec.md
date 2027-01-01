# audit-export-immudb-client Specification

## Purpose
The clean-room immudb client used by the audit exporter: gRPC over HTTP/2 and native TLS 1.3, verified writes, and verification of every signed state and consistency proof before a record counts as exported.

## Requirements

### Requirement: TlsStreamLike trait bound by TLS 1.3 over TCP

The `TlsStreamLike` trait declared in `container::audit_export_runtime::transport` SHALL have at least one concrete implementation backed by `tls_client::std_io::TcpTlsStream`. When `[exporter] enabled = true` and `endpoint` resolves to a real TCP host, `TlsGrpcTransport::unary_call` SHALL run a full TLS 1.3 handshake (per `tls-client-handshake`) and a chain verification against the configured trust store (per `tls-client-cert-chain`) before sending the gRPC connection preface.

#### Scenario: Handshake completes before HTTP/2 preface
- **WHEN** the exporter opens a connection to `https://immudb.example.com:3322` for the first time
- **THEN** the order of bytes on the wire SHALL be: TCP SYN, TLS ClientHello, … server Finished, client Finished, HTTP/2 connection preface
- **AND** no HTTP/2 frame SHALL be sent before the TLS handshake reports `Done`

#### Scenario: Handshake failure aborts before connect retry classification
- **WHEN** the handshake returns `TlsClientError::ChainUntrusted`
- **THEN** the exporter SHALL surface `TransportError::TlsHandshake`
- **AND** the audit pipeline SHALL classify the result as `RetryClass::HardFail` (no point retrying a bad cert)

### Requirement: Native HTTP/2 TLS negotiation without client credentials

The immudb transport SHALL offer and require ALPN `h2` before sending HTTP/2
application data. It SHALL reject missing, malformed, duplicate or unoffered
ALPN selections. TLS 1.3, CA-chain validation, hostname validation, configured
certificate pin and PQC requirements SHALL remain enforced.

#### Scenario: No h2 or required client credentials
- **WHEN** the server does not select `h2` or refuses an empty client Certificate
- **THEN** the connection SHALL fail without falling back to HTTP/1, cleartext or relaxed authentication

### Requirement: Initial TLS client-certificate request

An initial TLS 1.3 CertificateRequest MAY be accepted only in its correct
handshake position with an empty request context and valid required extensions.
The client SHALL authenticate the server, transcript-bind the request, and
send an empty Certificate list followed by a correctly transcript-bound
Finished. It SHALL NOT load client credentials or send CertificateVerify.
Malformed, duplicate and post-handshake requests SHALL be rejected; immudb
`auth_mode = mtls` SHALL remain unsupported.

#### Scenario: Optional client certificate request with h2 succeeds
- **WHEN** the authenticated TLS 1.3 server selects `h2` and sends a valid initial CertificateRequest
- **THEN** the client SHALL answer with an empty Certificate and correct Finished
- **AND** retain all server-authentication and configured PQC checks

### Requirement: Clean-room immudb gRPC client over HTTP/2 + TLS 1.3

The `audit-export/` crate SHALL provide a `#![no_std]` immudb client that speaks gRPC over HTTP/2 over TLS 1.3, without taking a dependency on `tokio`, `tonic`, `hyper`, `prost`, or any other `std`-only library.

The client SHALL pin to immudb wire protocol version 1.11.0, commit `f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`. The protobuf message subset SHALL be hand-written from a checked-in `schema.proto` snapshot whose source commit SHA is recorded in `audit-export/vendor/IMMUDB_SCHEMA_SHA`.

#### Scenario: TLS 1.2 handshake rejected
- **WHEN** the configured immudb endpoint negotiates TLS 1.2 only
- **THEN** the client SHALL abort the handshake before sending any application data
- **AND** SHALL append `audit_export_proof_failure` with `code = -EBADMSG` and no `extra.failure_reason`
- **AND** SHALL halt export without retrying

#### Scenario: PQC hybrid offered first
- **WHEN** `tls.require_pqc = true` is set
- **THEN** the client's ClientHello SHALL list `X25519+ML-KEM-768` as the first key share
- **AND** SHALL refuse pure-classical fallback

### Requirement: HTTP/2 and gRPC subset

The client SHALL implement exactly the gRPC subset required for length-prefixed protobuf framing (5-byte length prefix + protobuf body) with end-of-stream signaling via `END_STREAM` HTTP/2 flag, and SHALL reject server push, PRIORITY frames and dynamic-table HPACK on the inbound side.

#### Scenario: HTTP/2 server push refused
- **WHEN** the server sends a `PUSH_PROMISE` frame
- **THEN** the client SHALL respond `GOAWAY` with `PROTOCOL_ERROR`
- **AND** SHALL drop the connection

### Requirement: Trailers-only gRPC responses

A trailers-only response (one HEADERS frame with `END_STREAM`) SHALL be accepted and its `grpc-status` applied like a trailing one; without an error status it SHALL fail as a decode error. A complete trailers-only response SHALL also be applied when it arrives before the request is completely sent; the client SHALL then send no more of that request.

#### Scenario: Trailers-only error status is applied
- **WHEN** the server answers an RPC with one HEADERS frame carrying `END_STREAM` and `grpc-status: 14`
- **THEN** the exporter SHALL treat it as gRPC `UNAVAILABLE` and back off
- **AND** SHALL NOT append `audit_export_decode_failure`

#### Scenario: Early trailers-only response ends the request
- **WHEN** the server sends a complete trailers-only response with `grpc-status: 14` while a large request still waits for flow control
- **THEN** the client SHALL send no further DATA for that request
- **AND** the exporter SHALL treat the response as gRPC `UNAVAILABLE` and back off

### Requirement: Immudb `verifiableSet` write path

Each export batch SHALL be sent via the immudb `VerifiableSet` RPC at path `/immudb.schema.ImmuService/VerifiableSet`. The request SHALL include `proveSinceTx` set to the last-known transaction id loaded from `/data/audit_export/last_state.bin`, or `0` on first-time use. The reply SHALL be parsed as a `VerifiableTx` protobuf message containing the new signed state and the dual proof.

#### Scenario: First-ever export uses proveSinceTx = 0
- **WHEN** the exporter starts on a fresh `/data/audit_export/` with no `last_state.bin`
- **THEN** the first `VerifiableSet` request SHALL carry `proveSinceTx: 0`
- **AND** before that request the exporter SHALL have appended `audit_export_state_init` with `extra.initial_tx_id` from the authenticated `CurrentState` reply

#### Scenario: Subsequent batches use last-known tx id
- **WHEN** `/data/audit_export/last_state.bin` contains `{ txId: 42 }` at batch time
- **THEN** the next `VerifiableSet` request SHALL carry `proveSinceTx: 42`

### Requirement: Durable exporter state before batch acknowledgement

Successful writes SHALL atomically replace `/data/audit_export/last_state.bin` with the new state via stage-and-rename. Failure to durably persist the new state SHALL prevent acknowledging the batch upstream, causing the records to remain in the in-memory buffer for retry.

#### Scenario: State persist failure prevents batch ack
- **WHEN** `VerifiableSet` succeeds but writing `last_state.bin` returns I/O error
- **THEN** the exporter SHALL keep the batch's records in the buffer
- **AND** SHALL retry the same batch with the same `proveSinceTx` on the next attempt

### Requirement: Inclusion + dual consistency + signed-state verification

Every `VerifiableTx` response SHALL be verified before its state is persisted. Verification SHALL include: (a) recomputing `TxHeader.eh` from entries, (b) recomputing `Alh`, (c) walking the inclusion proof for each record in the batch, (d) verifying the dual / linear consistency proof from the previously-stored state to the new state, and (e) verifying the ECDSA-P256/SHA-256 signature over `(db, txId, txHash)` against the signing-key fingerprint configured in `verification.state_signing_pubkey_fingerprint`.

The signed payload SHALL be `u32_be(db_utf8_length) || db_utf8 || u64_be(txId) || txHash`, with exactly 32 bytes in `txHash`. The signature SHALL be a strict DER sequence of integers `(r, s)`. The server signing public key SHALL be exactly 65 bytes of uncompressed P-256 SEC1 encoding (`04 || X || Y`); its fingerprint SHALL be SHA-256 of those 65 bytes, not of PEM or SPKI. Unsupported keys, malformed payloads, or invalid signatures SHALL fail closed.

Any verification step that fails SHALL cause the exporter to halt, emit an `audit_export_proof_failure` record with the failed check in `extra.failure_reason` and `code = -EBADE` for an inclusion failure or `-EBADMSG` otherwise, and send no further batch until operator intervention: an accepted `audit-export config` write in the console process that owns the exporter, or a process restart (the halt is held in memory, so an automatic restart also ends it). Either SHALL authenticate the saved state against the server again before any write and SHALL halt again if that fails. There is no separate acknowledgement command. Neither trust anchor SHALL be TOFU-trusted. Enabled export SHALL require both `verification.state_signing_pubkey_fingerprint` and `tls.server_pubkey_fingerprint`; the latter retains its TLS-client meaning, SHA-256 of the trust-anchor certificate DER. Neither pin SHALL substitute for the other.

#### Scenario: Tampered ECDSA signature rejected
- **WHEN** the server's signed state has a signature that does not match the configured fingerprint
- **THEN** the verifier SHALL return failure
- **AND** the exporter SHALL halt with `audit_export_proof_failure code = -EBADMSG`

#### Scenario: Partially indexed history requires an authenticated bridge
- **WHEN** the target binary-link ID is strictly greater than the saved source binary-link ID and strictly less than the saved source transaction ID minus one
- **THEN** verification SHALL require an additional linear proof from the target binary-link ID to the saved source transaction ID
- **AND** only after all other dual-proof checks succeed, the client SHALL obtain it with one read-only `VerifiableTxById` request using those IDs
- **AND** the bridge's IDs and ALHs SHALL match the independently authenticated endpoints before state persistence or batch acknowledgement
- **AND** missing, malformed or mismatched evidence SHALL fail closed

#### Scenario: Immediate predecessor is bound without an extra request
- **WHEN** the newly indexed tree ends at the saved source transaction's immediate predecessor
- **THEN** its last-leaf ALH SHALL equal the saved source header's authenticated `prevAlh`
- **AND** a mismatch SHALL fail verification without any supplemental request

#### Scenario: Malformed dual proof cannot trigger supplemental reads
- **WHEN** any header, endpoint, inclusion, tree-consistency, linear or required advance section fails verification
- **THEN** the client SHALL return that failure without requesting a supplemental proof
- **AND** SHALL NOT persist state or acknowledge the batch

#### Scenario: Inclusion proof mismatch rejected
- **WHEN** a returned transaction entry does not match the requested key and value, or its recomputed inclusion path does not reach the transaction's `eh`
- **THEN** the verifier SHALL return failure
- **AND** the exporter SHALL halt with `audit_export_proof_failure code = -EBADE`

#### Scenario: Missing pubkey fingerprint refuses to start
- **WHEN** `[exporter] enabled = true` and either required fingerprint is empty
- **THEN** boot of the exporter SHALL fail with a fatal log line
- **AND** no network connection SHALL be attempted

#### Scenario: TLS trust does not authorize a different signing key
- **WHEN** a server presents a valid TLS chain but its state-signing key does not match `verification.state_signing_pubkey_fingerprint`
- **THEN** state verification SHALL fail with a signing-key fingerprint mismatch
- **AND** no new state SHALL be persisted

### Requirement: Re-authentication after a transport failure

After an RPC fails without a complete response, the exporter SHALL NOT send any record until it has fetched `currentState` again and authenticated it as at startup: a valid signature by the pinned key, and a state equal to the saved state or a verified extension of it. The records still pending SHALL then be sent with unchanged keys and values, and `proveSinceTx` from the saved state. If the failed request was in fact committed, the server stores a second, identical revision under the same keys.

#### Scenario: Reply lost after commit
- **WHEN** the server commits a batch but the connection is lost before its reply arrives
- **THEN** the exporter SHALL authenticate the server's newer state against the saved state before it sends any record
- **AND** SHALL resend the pending records with unchanged keys and values
- **AND** SHALL acknowledge them only after the retry's own reply is verified and its state saved

### Requirement: Rollback check on re-authentication after a transport failure

A server state older than the newest one already authenticated in this process SHALL be treated as a suspected rollback.

#### Scenario: Server lost history during the outage
- **WHEN** the first `currentState` after a transport failure reports a lower `txId` than the saved state
- **THEN** the exporter SHALL halt with `audit_export_rollback_suspected`
- **AND** SHALL NOT send any record to that server

### Requirement: Cold-start rollback detection

On startup the exporter SHALL load `last_state.bin`, then issue `currentState` against the configured endpoint. If the server's reported `txId` is strictly less than the locally stored `txId`, the exporter SHALL treat the situation as a tampering signal: emit `audit_export_rollback_suspected` to the audit ring, refuse to ship further records, and stay halted until operator intervention as defined in "Inclusion + dual consistency + signed-state verification".

#### Scenario: Server txId behind local txId halts exporter
- **WHEN** `last_state.bin` records `txId = 1000` and the server replies with `currentState.txId = 500`
- **THEN** the exporter SHALL emit `audit_export_rollback_suspected`
- **AND** SHALL not issue any subsequent `VerifiableSet`
- **AND** buffered records SHALL stay in the in-memory reservoir, subject to its drop-oldest limit, until operator intervention; a process restart discards them, while their local audit records remain

#### Scenario: Server txId equal or ahead accepted
- **WHEN** `last_state.bin` records `txId = 1000` and the server replies with `currentState.txId = 1042`
- **THEN** the exporter SHALL request a consistency proof from txId 1000 to 1042
- **AND** SHALL proceed once that proof verifies

### Requirement: Bounded protobuf aggregate messages

Top-level and nested aggregate messages SHALL be bounded to 4 MiB, so a
valid transaction containing many entries is not mistaken for one oversized
individual field. Individual byte/string fields and skipped unknown fields
SHALL retain their 64 KiB cap. Located errors SHALL identify a real offset
relative to the root protobuf body, including offsets inside nested messages.

#### Scenario: Large bounded transaction retains field limits
- **WHEN** a transaction exceeds 64 KiB in aggregate but fits within 4 MiB
- **AND** each individual field satisfies its own limit
- **THEN** decoding SHALL accept its aggregate size
- **AND** an oversized individual field SHALL still be rejected
- **AND** an aggregate exceeding 4 MiB SHALL fail before unbounded allocation

### Requirement: Shared allocation budget for nested protobuf collections

All nested repeated collections SHALL share a finite allocation-item budget,
charged before collection growth, so tiny malformed messages cannot bypass
the aggregate bound through decoded metadata amplification.

#### Scenario: Empty repeated messages cannot amplify allocations without bound
- **WHEN** an otherwise bounded root message contains repeated empty entries or proofs that exhaust the shared item budget
- **THEN** decoding SHALL reject the next item before growing its collection
- **AND** the error offset SHALL identify that item's field key in the root body
- **AND** nested messages SHALL NOT reset the shared budget

### Requirement: Protobuf decoder fuzz target

The protobuf decoder for the immudb message subset SHALL ship with a `cargo-fuzz` target at `fuzz/fuzz_targets/fuzz_audit_export_immudb_decode.rs`. The target SHALL execute under the existing CI fuzz job for at least 60 seconds per PR. Decoder panics, out-of-bounds reads, or unbounded allocations SHALL fail the CI fuzz job.

#### Scenario: Decoder rejects oversized field
- **WHEN** a crafted input declares a length-prefixed field larger than the remaining buffer
- **THEN** the decoder SHALL return an error
- **AND** SHALL NOT panic or allocate beyond the input length
