## Context

`mgmt-audit-log` already gives SmallAIOS a tamper-evident audit
trail on-box: a SHA-3-256 hash chain, optional ML-DSA-65
signed checkpoints, periodic flush to `/data/audit/log.jsonl`,
hybrid size+age rotation with a hard failsafe, and a live
chain-head published on `smallaios/metrics/audit_fingerprint`.
`telemetry-otel-export-v1` (pending) ships those records off-
box as OTLP/Logs over HTTPS for fleet observability.

What is still missing is a **verifiable external system of
record** — an off-box log a third party can inspect, demand
inclusion proofs against, and walk for consistency
without trusting the SmallAIOS box that produced the
records. The leading off-the-shelf answer is **immudb**: a
SHA-256 Merkle-tree-backed immutable store with signed
state and well-defined inclusion + dual-consistency proofs.

The hard constraint, set by the user, is **do not run the
immudb server binary on SmallAIOS**. Immudb's server is
Go + BadgerDB-backed, ~50 MiB stripped, and would dwarf
the entire SmallAIOS image. The viable shape is therefore
an immudb **client** that runs on-box, plus immudb
**server(s)** the operator runs on their own
infrastructure.

The proposal evaluated three design families and the
maintainer accepted **Option A1**: a clean-room
`#![no_std]` immudb client speaking gRPC over our existing
HTTP/2 + TLS 1.3 + protobuf stack. This design document
captures every decision needed to go from that direction
to spec deltas, tasks, and implementation crates.

## Goals / Non-Goals

**Goals:**
- New `audit-export/` Layer 1 crate (~1,200 LOC) that
  batches audit records, ships them to a configured immudb
  endpoint as `verifiableSet` requests, parses the signed
  state response, verifies inclusion / dual-consistency
  proofs, and records both successes and failures back
  into the audit ring.
- Reuse every transport pattern already in the workspace:
  bounded in-memory ring buffer, drop-oldest on overflow,
  exponential backoff identical to the OTLP exporter,
  role-gated `0600` keyfile separate from a viewer-readable
  TOML, and the universal `ConfigSurface` trait.
- A clean-room `#![no_std]` HTTP/2 client in `net/`,
  scoped to exactly the gRPC subset we need (length-
  prefixed protobuf frames, server-streaming for
  `currentState`, client-streaming for batched `setAll`,
  unary for everything else).
- Cross-validated proof verifier: every Merkle inclusion
  and dual-consistency proof verifier path covered by
  golden fixtures emitted by a small Rust binary that
  talks to a live immudb sidecar via this same
  `audit-export` client. SmallAIOS stays Rust-only —
  no Go anywhere in the repo.
  checked into the repo so CI does not depend on a live
  immudb server.
- Strict opt-in: default off, no embedded endpoint, no
  embedded credentials, no default DNS lookups, no
  out-of-the-box traffic.
- Two integrity fingerprints paired on every box:
  the local SHA-3-256 chain head and the remote
  immudb signed state, in one in-process snapshot.
  `zenoh-telemetry-transport-v1` is to publish it (D25);
  `console-monitor-v1` can later display both side-by-side.
- **Immudb is optional in two independent layers.**
  See D10 below.

**Non-Goals (deferred to follow-on changes):**
- On-box Merkle tree (Option B from the proposal) —
  the local audit chain stays linear SHA-3-256 for v1.
  Revisit as `verifiable-audit-log-v2`.
- Immudb SQL surface, PostgreSQL wire protocol,
  embedded BadgerDB. Pure bloat for our use case.
- Backfill of pre-existing rotated `*.jsonl.gz`
  archives. The exporter ships only records produced
  after `enabled = true`.
- Sigstore Rekor / Google Trillian / AWS QLDB sinks.
  A future generic `VerifiableLogSink` trait can be
  retrofitted; v1 hardcodes immudb to keep the
  proof-vector test surface tractable.
- A bespoke `smallaios-audit-verify` CLI. v1 documents
  `immuclient audit-mode` (immudb's first-party verifier)
  as the canonical off-box tool.
- Mutual TLS to immudb. Static-token auth in v1; mTLS
  retrofits cleanly once `management-login-v1`'s
  client-cert path is generally available.

## Decisions

### D1. The transport is HTTP/2 + gRPC, not REST gateway

Immudb's REST gateway (`immugw`) is convenient but
deprecated as the recommended production path. Direct
gRPC against `immudb:3322` keeps SmallAIOS aligned with
the way every other immudb client speaks to the server.
Cost: a new HTTP/2 framing layer in `net/`. Mitigation:
restrict it to the gRPC subset (no server push, no stream
priority, no trailers-only optimization, fixed-size frame
defaults). The same HTTP/2 layer becomes reusable for any
future gRPC service we choose to integrate.

*Note (2026-12-24):* the client itself uses no trailers-only
optimization, but it accepts a trailers-only *response*,
because servers and proxies report errors that way. Its
`grpc-status` follows the "Error handling" rules below.

Open Question 1 from the proposal: **resolved A1**.

### D2. Hash algorithms stay split — SHA-3-256 local, SHA-256 remote

Both algorithms run side-by-side. The on-box chain is
unchanged (SHA-3-256, ML-DSA-65 checkpoints). The off-box
chain follows immudb's wire requirement (SHA-256, ECDSA-P256
signed state). Records carry both digests when written
into the export pipeline:
- `local_sha3` — copied directly from the source audit
  record's existing `hash` field.
- `remote_sha256` — computed by the worker over the same
  canonical audit-chain bytes as the local digest (D18).

Both digests appear in the immudb value (so an auditor
walking the immudb log can later assert the local chain
head from the SHA-3 values), but the immudb tree itself
is built over SHA-256 as the protocol requires.

Open Question 2 from the proposal: **resolved option (b)**,
dual-hash per record. The JSON envelope carries two
64-character hex digests plus field names and punctuation;
its wire overhead is not merely a raw 32-byte digest.

### D3. Authentication is static token in v1, mTLS deferred

A single bearer token, written to
`/data/audit_export/immudb.token` at 0600 mode and owned
by `Role::Root`, is presented in the gRPC metadata as
`authorization: Bearer <token>`. mTLS requires a client
cert + key on disk plus a renewal path; that work belongs
in `management-login-v1` follow-on if/when client-cert
auth lands fleet-wide. The TOML config has a forward-
compatible `auth_mode = "bearer" | "mtls"` knob.

Open Question 3 from the proposal: **resolved bearer-v1,
mTLS-v2**.

### D4. Static endpoint URL, no service discovery

A single `endpoint = "https://immudb.example.com:3322"`
in the TOML. Auto-discovery via the local Zenoh ring is a
security footgun for an audit pipeline (an adversary that
can publish a Zenoh announcement could redirect the
audit stream). If multiple immudb backends are needed,
the operator configures a primary + zero or more
fallbacks; the exporter rotates round-robin on connect
failure.

Open Question 4 from the proposal: **resolved static**.

### D5. One immudb database per fleet, keys prefixed with `host_id`

The TOML carries `database = "smallaios_audit"` (default).
Per-record keys are
`audit/{host_id}/{ts_ns:020}/{ordinal:016x}`, where:
- `host_id` is the per-host UUID established by
  `telemetry-otel-export-v1` (do not re-roll for this
  change).
- `ts_ns` is the UNIX nanosecond timestamp from the
  source audit record, zero-padded to 20 digits so
  lexicographic ordering equals chronological ordering.
- `ordinal` is the 16-hex-digit, one-based u64 local audit
  record count restored by complete verified log replay (D19).
  It disambiguates co-timestamped records without retaining
  an unbounded map of previously observed timestamps.

A single database keeps admin objects bounded; the
`host_id` prefix gives the operator per-host range scans
for free.

Open Question 5 from the proposal: **resolved one DB,
host-prefixed keys**.

### D6. Failsafe: drop-oldest in v1, optional disk spool in v2

When the exporter cannot reach immudb, records pile up
in the in-memory ring buffer. The buffer is bounded
(default 4 MiB, range 1 MiB – 64 MiB, configurable).
On overflow the oldest record is evicted, **never** the
audit producer's call path. This matches the OTLP
exporter's behavior and keeps the audit-write path
non-blocking under sustained outage.

A persistent on-disk spool at `/data/audit_export/
spool/*.bin` is deliberately deferred. It is the right
v2 answer for vehicles and air-gapped edge boxes that
re-uplink on a schedule; v1 keeps the durability story
simple — what's lost is lost, and operators are warned
in `console-monitor-v1`.

Open Question 6 from the proposal: **resolved
drop-oldest-v1, spool-v2**.

### D7. Verifier story off-box uses immudb's `immuclient audit-mode`

We do not ship a SmallAIOS-branded verifier CLI in v1.
The first-party tool `immuclient audit-mode
--audit-databases smallaios_audit` is the documented path
(v1.11.0 has no `audit` subcommand). The CI test
suite invokes this command against a real immudb
sidecar to assert zero divergence after each
end-to-end run.

If customer feedback later demands a single-binary
verifier, the proposal-then-design path for
`smallaios-audit-verify` reuses every chunk of the
clean-room verifier already living in
`audit-export/immudb/verify.rs`.

Open Question 7 from the proposal: **resolved use
`immuclient`**.

### D8. Other immutable stores evaluated, immudb wins for v1

Briefly, for the design.md record:

| Store | Self-hostable? | Wire | Footprint | Rust SDK | Verdict |
|-------|----------------|------|-----------|----------|---------|
| immudb | Yes | gRPC | medium server, tiny client | none (we write it) | **Chosen** — covers all four requirements. |
| Sigstore Rekor | Yes (federated by design) | REST + JSON | small server | partial | Strong runner-up; v2 sink. |
| Google Trillian | Yes | gRPC | medium | none | Equally credible; immudb's tighter scope wins for audit. |
| AWS QLDB | No (AWS-managed) | Proprietary | n/a | none | Out — cloud-only contradicts on-prem story. |

The design records this trade so a future reader does
not re-litigate it from scratch.

Open Question 8 from the proposal: **resolved as above**.

### D10. Immudb is optional in two independent layers

The `audit-export` crate, the `immudb` client wire layer, and
every line of code involved in shipping records off-box can
be removed from a SmallAIOS image at **compile time** and,
separately, the runtime exporter can be turned off without
rebuilding.

**Layer 1 — Cargo feature (compile-time).** The integration
crate (`container/`) gains a non-default cargo feature
`audit-export`. When it is **not** enabled:

- `audit-export/` is not in the dependency graph of the
  binary being built. No HTTP/2 code is linked, no
  immudb protobuf code or state-signature verification glue is
  linked. Other features may independently use the crypto primitives.
- `net::http2` is also unreachable (it's gated by its own
  `http2` feature, which is enabled transitively by
  `audit-export`).
- Image size delta: zero relative to a build that never
  knew the feature existed. Verified by the
  `container-size-check` job and by `tasks.md` task 1.6.

**Layer 2 — TOML runtime config.** Even on an image built
**with** the feature enabled, the default `immudb.toml`
ships `[exporter] enabled = false`. In that state:

- The exporter never registers as a tap on the audit ring
  (per `audit-export-pipeline` spec, "exporter disabled =
  zero overhead" scenario).
- Startup may perform one bounded read and parse of `immudb.toml` to
  discover whether exporting is enabled (approved D21). It does not open
  the keyfile, saved state, trust store, or persistent host identity when
  disabled.
- After that configuration check, no exporter queue, worker, tap, timer,
  or network socket is created. There is no per-record exporter cost.

**Default posture.** Containers and unikernel images ship
with the `audit-export` cargo feature **off** by default;
operators who want the verifiable-log feature enable both
layers (`--features audit-export` at build time **and**
`enabled = true` in the TOML at runtime). This matches the
`telemetry-otel-export-v1` opt-in pattern and the
"first-party, no embedded endpoint" stance of D9.

**Operationally:**

| Build feature | TOML `enabled` | Behavior                            |
|---------------|----------------|-------------------------------------|
| off (default) | (irrelevant)   | No exporter code linked. Zero cost. |
| on            | `false`        | Code linked, exporter idle. Near-zero cost. |
| on            | `true`         | Active export to the configured endpoint. |

The CI matrix runs both `--no-default-features` (Layer 1
off) and `--features audit-export` (Layer 1 on, Layer 2
default off + Layer 2 enabled) to guarantee both paths
stay green.

### D11. Upstream proto vendoring + pin-check

The vendored `audit-export/vendor/schema.proto` is the complete,
byte-for-byte upstream snapshot. It is provenance only and is never
built or linked. `audit-export/src/immudb/schema.rs` independently
implements the required message subset. The pin file
`audit-export/vendor/IMMUDB_SCHEMA_SHA` is the single
source of truth for the upstream commit; CI verifies that
the vendored proto matches the SHA's content in
`codenotary/immudb`. The hand-written Rust translation is
the authority for what bytes go on the wire, but every
field tag in `schema.rs` must match a tag in the
vendored proto. The CI pin-check verifies the upstream snapshot;
codec tests separately check the Rust field-tag mappings.

The v0.2.1 vendoring is pinned at immudb **v1.11.0**
(commit `f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`).

A regression test
`upstream_proto_field_tags_pinned` in
`audit-export/src/immudb/schema.rs` explicitly encodes
the upstream field-tag layout of `Signature` and
`TxEntry`, two messages whose internal layout is easy
to get wrong (the human-readable names do not match
their tag order).

### D9. This is operator data, not project telemetry

Re-affirmed for the record: audit logs are first-party
operator data. They never flow to a SmallAIOS-project-
owned endpoint. The pending `project-usage-telemetry-v1`
change is the place anonymous usage data is designed —
not here. The exporter has no default endpoint, no
embedded credentials, and refuses to start without an
operator-provided endpoint and token.

Open Question 9 from the proposal: **resolved**.

## Architecture

```
                ┌──────────────────────────┐
                │  mgmt-audit-log ring     │
                │  (in-memory, 16 MiB)     │
                └────────────┬─────────────┘
                             │  fan-out
              ┌──────────────┼────────────────┐
              ▼              ▼                ▼
        /data/audit/   OTLP exporter     audit-export
        log.jsonl      (telemetry/)      (this change)
                                                │
                                       ┌────────┴────────┐
                                       │ batcher         │  100 records
                                       │ (1 s | 100 rec) │  or 1 s
                                       └────────┬────────┘
                                                │
                                       ┌────────┴────────┐
                                       │ ring buffer     │  drop-oldest
                                       │ (4 MiB default) │  never blocks
                                       └────────┬────────┘
                                                │
                                       ┌────────┴────────┐
                                       │ immudb client   │
                                       │ gRPC / HTTP2    │
                                       │ TLS 1.3 + PQC   │
                                       └────────┬────────┘
                                                ▼
                                         immudb server
                                         (off-box)
                                                │ signed state
                                                │ + proofs
                                                ▼
                                       ┌─────────────────┐
                                       │ verifier        │  inclusion
                                       │ (on-box)        │  + consistency
                                       └────────┬────────┘
                                                │
                                                ▼
                                       audit ring re-entry
                                       action="immudb_state"
                                       or "audit_export_attempt"
```

### Crate layout

```
audit-export/
├── Cargo.toml          # depends on: security (ECDSA-P256 + SHA-256)
├── src/
│   ├── lib.rs          # public API surface
│   ├── pipeline.rs     # shared policy/outcome types + reference model
│   ├── handoff.rs      # single D16 reservoir shared by tap and batcher
│   ├── config.rs       # TOML schema, ConfigSurface impl
│   └── immudb/
│       ├── mod.rs      # wire budgets, incl. the 1,024-entry cap (D23)
│       ├── schema.rs   # clean-room protobuf encoder/decoder
│       ├── client.rs   # gRPC over HTTP/2 client
│       └── verify.rs   # inclusion + dual consistency + signed state
└── tests/
    ├── proof_vectors/  # checked-in fixtures (binary blobs)
    └── e2e_immudb.rs   # config smoke; live E2E is container/tests/e2e_immudb.rs
```

### `net/` additions

```
net/
└── src/
    └── http2/          # new module, ~600 LOC
        ├── mod.rs
        ├── framing.rs  # HPACK-lite + frame layout
        ├── client.rs   # connection pool, stream multiplexing
        └── grpc.rs     # length-prefixed protobuf framing
```

Only the gRPC subset is implemented. Server push, stream
priority and dynamic-table HPACK are out;
static-table HPACK is enough for the headers immudb
requires (`:method POST`, `:path /immudb.schema.ImmuService/...`,
`content-type application/grpc+proto`, `te trailers`,
`authorization Bearer ...`).

### Immudb protobuf subset

We hand-write `audit-export/src/immudb/schema.rs` for
exactly these messages (field tags pinned to immudb 1.11.0):

- `KeyValue { key, value, metadata }`
- `SetRequest { kvs[], preconditions[] }`
- `VerifiableSetRequest { setRequest, proveSinceTx }`
- `TxHeader { id, prevAlh, ts, eh, blTxId, blRoot, ... }`
- `TxEntry { key, kvDigest, hValue, ... }`
- `LinearProof { sourceTxId, targetTxId, terms[] }`
- `LinearAdvanceProof { linearProofTerms[], inclusionProofs[] }`
- `InclusionProof { leaf, width, terms[] }`
- `DualProof { sourceTxHeader, targetTxHeader,
              inclusionProof, consistencyProof,
              targetBlTxAlh, lastInclusionProof,
              linearProof, linearAdvanceProof }`
- `ImmutableState { db, txId, txHash, signature }`
- `VerifiableTx { tx, dualProof, signature }`

Tag values are documented in immudb's `schema.proto`
([repo link](https://github.com/codenotary/immudb/tree/master/pkg/api/schema)).
We pin to a specific commit SHA so unexpected
field-tag drift is a CI failure, not a silent serialization
break.

### D12. Upstream signed states and separate trust pins (2026-09-20)

Approved during implementation after checking the pinned server:
immudb v1.11.0 uses ECDSA-P256, not Ed25519, for signed states.
Protocol references at the pinned commit are
[`pkg/api/schema/state.go`](https://github.com/codenotary/immudb/blob/f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc/pkg/api/schema/state.go)
and [`pkg/signer/ecdsa.go`](https://github.com/codenotary/immudb/blob/f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc/pkg/signer/ecdsa.go).
The implementation reuses the clean-room `security::crypto::ecdsa_p256`
verifier; no upstream implementation code is incorporated.

The payload is `u32_be(db_utf8_length) || db_utf8 || u64_be(txId)
|| txHash`, where `txHash` must be exactly 32 bytes. It is hashed
once with SHA-256. Signatures use strict DER `(r, s)`; public keys
use exactly 65-byte uncompressed P-256 SEC1 (`04 || X || Y`).
Malformed lengths, unsupported keys, invalid points/scalars,
noncanonical DER and signature mismatches fail closed.

`verification.state_signing_pubkey_fingerprint` pins SHA-256 of
the SEC1 key, obtained out of band. `tls.server_pubkey_fingerprint`
retains the TLS-client meaning: SHA-256 of the trust-anchor certificate
DER. These pins are independent, required when enabled, and never
TOFU-initialized or implicitly substituted for one another. Existing
enabled configurations must explicitly add the state-signing pin.
Disabled default configurations remain valid and network-free.

### D13. Bind partially indexed history with a supplemental proof (2026-09-20)

Approved during implementation after independent adversarial tests
demonstrated that a dual proof can contain internally consistent Merkle
and linear sections which do not establish the same history. Both
expected transaction IDs and ALHs are supplied from authenticated states;
they are never initialized from proof headers alone.

Let `S` be the saved source transaction, `B_old` its binary-link ID,
and `B_new` the target transaction's binary-link ID. Verify both header
ALHs, tree consistency, source/last-leaf inclusion, the remaining linear
chain, and every required linear-advance term. A linear step is
`SHA256(u64_be(txId) || previousAlh || innerHash)`; its first proof term
is the source ALH. Nested advance inclusion indices are derived from
the authenticated context (the pinned server omits their metadata).

When indexing advances into the saved state's old linear tail:

- `B_new == S.id`: bind the last indexed ALH directly to `S.alh`.
- `B_new == S.id - 1`: bind it to the authenticated `S.prevAlh`.
- `B_old < B_new < S.id - 1`: require an additional linear proof
  from `B_new` to `S.id`, with both endpoints checked independently.

For the last case, after every other dual-proof check succeeds, request
`VerifiableTxById(tx = S.id, proveSinceTx = B_new)` and verify its linear
section against the newly indexed ALH and saved source ALH. Only one
supplemental read is permitted per verification attempt. Missing,
malformed, mismatched or extraneous bridges fail closed; no state is
persisted or batch acknowledged before full verification. A missing
bridge has a distinct verifier error, so malformed input cannot trigger
speculative reads. This does not add another write RPC or a trust pin.

No bridge is needed when the binary tree has not grown or when source
inclusion already connects it to the target tree. The regression suite
includes three forged partial-catchup histories and valid counterparts;
requiring a nonempty advance section alone is insufficient.

### D14. Explicit authenticated container console (2026-09-20)

The user approved adding the missing production console entry point. An
explicit `--management-console` mode, compiled with `audit-export`, runs
the existing console-login and session machinery on a local TTY. Normal
HTTP-serving and health-check modes remain unchanged; feature-off builds
do not link the console's management/exporter dependencies. There is no
new unauthenticated remote command endpoint or password environment variable.

The console must suppress password echo, honor bounded input and abort/EOF,
restore terminal settings, initialize/load the protected shadow file using
existing authentication helpers, and enforce lockout, session generation,
idle expiry and required password changes. Command identities come from a
live session lookup, never from an untrusted role argument. Every role may
inspect secret-free `audit-export status`; only Root may mutate configuration.
Denied mutations append `DENY:audit_export_config` to the local audit chain.
Durable validated ConfigSurface writes, startup auditing and verified export
remain required; the console entry point alone does not complete those tasks.

### D15. Native HTTP/2 TLS interoperability without client credentials (2026-09-20)

The user approved ALPN negotiation and an empty client Certificate response
to an initial TLS 1.3 CertificateRequest. The immudb adapter offers and
requires `h2`; absence, malformed or unoffered selection aborts before any
HTTP/2 bytes. Generic TLS consumers may retain an explicit no-ALPN policy.

A valid initial CertificateRequest is accepted only at the proper handshake
position, with an empty request context and required signature-algorithm
extension. It is included in the transcript. After authenticating the server,
the client sends an empty Certificate list, then Finished computed over the
updated transcript. Duplicate, malformed or post-handshake requests remain
errors. No client private key is loaded and no client CertificateVerify is
sent. Servers requiring client credentials may reject the connection; that
failure is not bypassed. `auth_mode = mtls` remains unsupported.

CA-chain, hostname, TLS certificate pin, TLS 1.3 and configured PQC policy
remain mandatory and unchanged. The separate immudb signing-key pin from
D12 is still checked independently. Native handshake tests and live sidecar
validation are required before claiming native interoperability is complete.

### D16. Single-producer/single-consumer export handoff (2026-09-20)

The user approved replacing the planned MPMC handoff with a non-blocking
SPSC handoff for v1. One serialized local audit ring owns the producer;
one exporter worker owns batching, transport and verified-state updates.
Multiple callers must enter through that existing ring serialization, not
clone the handoff producer. This change does not add multiple concurrent
immudb writers or relax record ordering.

The tap performs no waits for locks, a consumer, disk or network. Storage
is allocated when enabling export, not on each enqueue. There is one
`buffer_bytes` budget for pending records across the handoff and batcher,
not a separate full-sized queue in each stage. Overflow evicts the oldest
pending records and contributes to the existing throttled overflow count.
Retry must not restore records outside that budget. A paused consumer
must not prevent the producer from accepting newer records within capacity.
Disabled export still installs no tap or worker. Concurrency, mixed-size
overflow, retry and disabled-path tests are required before task 6.1 closes.

### D17. Bring forward the shared persistent host identity (2026-09-20)

The user approved implementing the prerequisite host UUID now, ahead of the
remaining `telemetry-otel-export-v1` work. It is the same identity specified
there: generated once, atomically persisted in `/data/system.toml`, and reused
for audit key prefixes and future OTLP `host.id`/`service.instance.id`.
Existing system settings must survive initialization. A malformed identity
is an error, never permission to silently generate a replacement. Ordinary
configuration writes must preserve it; there is no new unauthenticated reset
path. Export must wait for durable identity initialization. Disabled export
does not load or create the identity merely because exporter code is linked.

### D18. Explicit non-circular dual-digest domain (2026-09-20)

The user approved defining both embedded digests over the existing
`mgmt::audit::serialize_for_hash(record)` byte sequence. That domain excludes
the record's own `hash` and `signature`, includes its previous chain hash and
action-specific fields, and is not the JSONL serialization. `local_sha3` must
equal the source record's existing chain hash; `remote_sha256` is SHA-256 of
those same canonical bytes. The original record JSON remains in the envelope.

The embedded SHA-256 is an audit-content digest, not immudb's entry/tree digest.
Immudb independently hashes its encoded value containing the entire envelope
and commits the key, metadata and value digest according to the pinned wire
protocol. The client must verify that commitment against the exact requested
key and wrapped value. This avoids a self-referential digest while preserving
both the original local chain and verifiable off-box storage.

### D19. Stable 64-bit local audit ordinal in remote keys (2026-09-20)

The user approved replacing the proposed per-timestamp 32-bit counter with
the local ring's one-based u64 committed-record ordinal. Complete verified
history replay restores the count before new production. The subscriber
receives that ordinal after the local commit and copies it as an eight-byte
little-endian prefix ahead of the unchanged JSONL in the handoff. Both parts
count against the same reservoir budget; the wire key renders the ordinal
as 16 lowercase hexadecimal digits. It is not a queue byte offset, current
wall-clock reading, new retry identifier or newly generated UUID.

Retries and queue recreation therefore retain a record's key; repeated or
regressing timestamps do not reuse keys. Count exhaustion fails before the
next local flush rather than wrapping or saturating into a duplicate ordinal.
An incomplete/truncated local history must not be treated as a fresh chain;
future log-rotation integration must preserve the cumulative ordinal and
verified chain origin, not reset them to the active file's line count.

## Wire protocol decisions

### gRPC framing rules

- Unary RPC: client sends one HEADERS frame + one DATA
  frame (length-prefixed protobuf) + END_STREAM. Server
  replies with one HEADERS + one DATA + one trailing
  HEADERS (`grpc-status`). No server streaming for v1
  except `currentState`.
- `CurrentState` is a unary RPC with an empty protobuf
  message (still carried in a five-byte gRPC frame).
- `VerifiableSet` is the only RPC we issue for write
  paths. Each invocation receives back a `VerifiableTx`
  containing the new signed state and the dual proof
  from the previous-known state to the new one.
- `VerifiableTxById` supplies the read-only supplemental linear proof
  required by D13 when indexing has only partially consumed the old tail.
- The exporter holds the last-known state in memory and
  on disk (`/data/audit_export/last_state.bin`) so a
  cold start can request a consistency proof from the
  last-shipped state forward.

### TLS rules

- TLS 1.3 mandatory. TLS 1.2 and below rejected at
  handshake.
- PQC hybrid (`X25519+ML-KEM-768`) available; offered as
  the first ciphersuite. Pure-classical
  ciphersuites fall back at the operator's existing
  TLS-policy knob.
- HTTP/1.x / h2c / cleartext gRPC all refused.

### TLS sub-plan and trait boundary

A full clean-room TLS 1.3 over TCP client is a substantial
crate (~2000 LOC: record framing, ClientHello + ServerHello
+ EncryptedExtensions + Certificate + CertificateVerify
+ Finished, HKDF over SHA-256 + SHA-384, AEAD record
protection, certificate-chain parser, plus optional
ML-KEM-768 hybrid key share). The workspace already ships
`net::quic::tls` with the *cryptographic* pieces of TLS 1.3
(key schedule, hybrid key share, AEAD) targeted at QUIC's
CRYPTO-frame transport.

For the verifiable-audit-log-v1 change we **abstract over
the TLS layer** rather than reimplement it inline:

- `container::audit_export_runtime` defines a
  `TlsStreamLike` trait that captures the post-handshake
  read/write contract (`std::io::Read + Write + close`).
- `TlsGrpcTransport<S: TlsStreamLike>` implements the
  `audit_export::immudb::transport::GrpcTransport` trait
  on top of `net::http2` framing and an arbitrary
  `TlsStreamLike` stream.
- The actual TLS 1.3 client lands in a follow-on
  (`tls-tcp-client-v1`) reusing the QUIC TLS primitives.
  Until that lands, the audit-export pipeline can be
  exercised against a mock `TlsStreamLike` or — for
  development environments only — against a cleartext
  `TcpStream` adapter (`enabled = true` is gated by
  `Config::validate` to require `https://` schemes, so
  production wiring cannot start without TLS).

This boundary keeps the present change focused on the
audit-export feature itself while still landing a working
GrpcTransport ready for the moment TLS arrives.

### Error handling

- gRPC status `OK (0)` → record success in the audit
  ring (`action = "audit_export_attempt", code = 0`).
- `UNAVAILABLE (14)`, `DEADLINE_EXCEEDED (4)`,
  `RESOURCE_EXHAUSTED (8)` → backoff, retry.
- `UNAUTHENTICATED (16)`, `PERMISSION_DENIED (7)` →
  do **not** retry; record once per minute as
  `audit_export_attempt` with `code = -EACCES` (the first
  record also has `extra.grpc_status`); raise on
  `console-monitor-v1`.
- Any other gRPC status → record
  `audit_export_decode_failure` with `extra.grpc_status`
  and halt. This includes the statuses immudb v1.11.0
  returns for a token from before its last restart: 2, or
  13 once the same user has logged in again (D23 addendum,
  2026-12-24).
- HTTP status → not evaluated. A response without a gRPC
  status, such as a proxy's 4xx page, is a decode failure
  and halts, because it carries no valid gRPC message. (If
  only the status is missing, a complete message is decoded
  and verified like any other reply.)
- Connection lost → backoff, retry. The pipeline delta
  lists these errors: connect failure, socket error or
  timeout, peer close, failed TLS handshake exchange, TLS
  alert, HTTP/2 GOAWAY, reset of the request stream. TLS
  version, certificate, pin, PQC policy, key exchange,
  record framing and record or Finished authentication
  failures halt with `audit_export_proof_failure` instead.
- Verifier failure (proof did not validate) → record
  `audit_export_proof_failure` and stop the exporter
  until the operator intervenes: an accepted config
  write in the owning console, or a restart; both
  re-authenticate the saved state. This is the loudest
  failure mode because it implies either bug or
  tampering.

## Verifier design

The verifier mirrors what a correct immudb client does on
`verifiedSet`. Steps:

1. Decode `VerifiableTx` from the gRPC reply.
2. Recompute versioned entry digests and `TxHeader.eh`: SHA-256
   leaves have a `0x00` prefix, branches a `0x01` prefix, and
   unpaired right nodes are promoted unchanged. Unsupported
   nonempty metadata is rejected, never hashed with a guessed layout.
3. Recompute `Alh` from `id`, `prevAlh` and the inner hash of
   timestamp, version, version-specific metadata/count, `eh`,
   binary-link ID and root. Genesis `prevAlh` is SHA-256(empty).
4. Walk the inclusion proof — for each `term` in
   `inclusionProof.terms`, hash the running node up
   the tree, applying left/right at the bit indicated
   by `leaf` and `width`.
5. Verify the dual / linear proof from the last-known
   state to the new state — bridging the Merkle and
   linear sections of immudb's commit log, including consumed-tail
   linear-advance evidence and the D13 supplemental bridge when required.
6. Verify the ECDSA-P256/SHA-256 signature over
   `(db, txId, txHash)` against the pinned server
   public key. The key fingerprint is configured in
   the TOML, **not** TOFU-trusted.

Each step has a checked-in fixture set:
- `proof_vectors/inclusion_v1_*.bin` — N=20 transactions
  inserting 1..1024 keys each, varying tree depths.
- `proof_vectors/dual_v1_*.bin` — N=10 jumps over
  arbitrary `sourceTxId → targetTxId` gaps.
- `proof_vectors/state_v1_*.bin` — N=5 ECDSA-P256 signed
  states with known good and known tampered variants.

Fixtures are produced by a deterministic harness in
`audit-export/tests/scripts/gen_fixtures.rs` — a Rust
binary built from the workspace, never linked into any
SmallAIOS image. It uses the same `audit-export::immudb`
client this crate ships, points at a developer-controlled
immudb sidecar, and writes the resulting `VerifiableTx`
bytes to `audit-export/tests/proof_vectors/*.bin`. The
binary blobs (not the generator) are what the per-PR
fixture-replay tests consume. SmallAIOS itself is
Rust-only; nothing in the repo or the production image
links a Go toolchain.

## Configuration

`/data/audit_export/immudb.toml`:

```toml
[exporter]
enabled        = false                       # default off
endpoint       = ""                          # required if enabled
fallback_endpoints = []                      # optional list
auth_mode      = "bearer"                    # "bearer" | (v2) "mtls"
token_path     = "/data/audit_export/immudb.token"
state_path     = "/data/audit_export/last_state.bin"
database       = "smallaios_audit"
batch_size     = 100                         # records
batch_interval_ms = 1000
buffer_bytes   = 4194304                     # 4 MiB
backoff_initial_ms = 10000
backoff_cap_ms     = 300000

[tls]
require_pqc    = false                       # opt-in PQC hybrid
server_pubkey_fingerprint = ""               # SHA-256 of TLS trust-anchor certificate DER
trust_store_path = ""                        # PEM bundle, required when enabled

[verification]
state_signing_pubkey_fingerprint = ""        # SHA-256 of 65-byte uncompressed P-256 SEC1 key

[record_filter]
include_actions = []                         # empty = include all
exclude_actions = ["audit_export_attempt", "audit_export_overflow",
                   "audit_export_proof_failure", "audit_export_rollback_suspected",
                   "audit_export_decode_failure", "audit_export_state_init",
                   "immudb_state"]
```

The `exclude_actions` default breaks the
exporter-self-feedback loop flagged in
`telemetry-otel-export-v1`'s Open Question 6 — we do
not ship records *about* the export itself to the
remote log. Local `mgmt-audit-log` still records them.

Loader rules inherit from `mgmt-config-layout`:
- TOML readable by `Role::Viewer` and above.
- Keyfile readable only by `Role::Root`; mode laxer
  than 0600 is a boot-time fatal.
- All writes go through `ConfigSurface::write` with
  atomic-rewrite + audit entry.

### D20. Buffer capacity changes require disabled export

Approved by the user: `buffer_bytes` may change only while the exporter
is disabled. Disabling detaches its tap, stops further dispatch, lets an
already-issued operation finish (each RPC is cut off after two minutes, so a
peer that keeps the connection busy cannot block the join), and discards the remaining in-memory
export backlog; the durable local audit log is retained. Re-enabling creates
one reservoir of the new capacity. This never creates a second pending queue
or pauses audit producers to copy a live reservoir. Batch size, interval and
backoff policy continue to reload live without replacing the queue.

### D21. Disabled startup may read its enablement configuration

Approved by the user: the runtime feature gate permits one bounded
configuration-file read/parse. It cannot discover `enabled = true` without
reading that file. Disabled startup otherwise performs no exporter resource
setup: no tap, queue, worker, timer, host-identity initialization, token/state/
trust loading, or network connection. Feature-off and health-check modes
continue to bypass the entire integration.

### D22. Opt-in normal startup and local failure posture

The user explicitly approved the normal container startup hook: only a build
with `audit-export` AND validated `enabled = true` may start the worker, read
configured credentials and export audit records to the configured endpoint.
Invalid local startup configuration or audit storage refuses container startup
before HTTP/inference service begins. Once local setup is safe, remote transport
failures follow backoff, and authenticated remote failures halt export as
specified. The health-check path bypasses all exporter setup.

### D23. Record-count limits are also bounded by wire size

Approved by the user: `batch_size` is an upper record-count limit. A batch
may be cut earlier to keep its complete encoded gRPC request within the 4 MiB
message limit. The count, interval and wire-size conditions all trigger cutting;
splitting SHALL preserve order, retry identities and exact prefix acknowledgement.
The receiver must bound copying before encoding, not build an oversized batch
and acknowledge a smaller subset with the original ticket. This retains one
pending-record reservoir. Aggregate protobuf messages may use the bounded
4 MiB response limit, while individual byte/string fields keep their 64 KiB
limit. Message and field error diagnostics retain real byte offsets.

*Addendum (2026-12-20, gap fix):* immudb v1.11.0 also caps each transaction at
1,024 entries by default (`store.DefaultMaxTxEntries`), fixed per database when
it is created. A larger `VerifiableSet` fails with gRPC status UNKNOWN (2),
which this client classifies as `audit_export_decode_failure` and halts on. The
batcher therefore sends at most `min(batch_size, 1024)` records per request, and
`request_fits` rejects any request with more than 1,024 entries. `batch_size`
keeps its 1–10,000 range; for a database created with a smaller limit, set
`batch_size` at or below that limit.

The decoder also shares one 262,144-item budget across every nested repeated
collection, charged before reserving a slot or decoding its item. This limits
amplification from malformed empty messages without imposing an arbitrary
10,000-entry limit on historical transactions from other writers. Every valid
digest/transaction entry contains at least 32 bytes; a linear-advance inclusion
wrapper is paired with a digest, allowing at most two slots per digest.
Explicit geometric reservations request fewer than twice the charged slots.
On current 64-bit targets the largest slot is an 80-byte transaction entry:
the resulting conservative bound is less than 40 MiB of repeated metadata
requests plus at most 4 MiB of copied fields. Input buffers, fixed structures,
allocator overhead and later verification work are additional. This is a
bounded worst-case decoder allocation estimate, not a 4 MiB heap claim or a
measurement of normal live memory; the original default-memory target below
must not be interpreted as this worst-case bound.

*Addendum (2026-12-24, gap fix):* immudb v1.11.0 forgets its login sessions
when it restarts and answers the old token with gRPC status 2 ("not logged
in"), or 13 once the same user has logged in again, not 16. Both statuses keep
their class: export halts with `audit_export_decode_failure`. The client never
parses the server's message to tell this case from an entry-limit rejection,
and never retries by itself with the same token. Instead, a changed token file
resumes export after an `Unauthenticated` or a `DecodeFailure` halt, so an
operator can log in again and replace the file without restarting the service
and losing the pending records. The queue, record keys and values are retained,
and the saved state is authenticated against the server again before any record
is sent. If the cause was not the token, export halts again. A token change
never clears a `ProofFailure` or `RollbackSuspected` halt: a new credential
says nothing about a failed proof or lost history, so those keep requiring
operator intervention.

### D24. Native workflow notifications and a tracked transport prerequisite (amended 2026-12-20 by D25)

Approved by the user: nightly immudb failures use native GitHub Actions
notifications. The workflow fails normally on test errors and uses no Slack
webhook or email-delivery integration. Delivery follows the user's GitHub
notification settings; local qualification is not a claim of hosted delivery.

The user also approved a separate `zenoh-telemetry-transport-v1` change for the
missing production Zenoh connection. *Amended 2026-12-20 (D25, user-approved):*
network publication of the audit fingerprint, including its `immudb_state`
binding, now belongs to that change. Task 9.2 covers only the in-process
verified-state population implemented here and no longer waits for the
transport. The in-process fingerprint snapshot is still not network publication.

### D25. Fingerprint network publication moves to the transport change (2026-12-20)

Approved by the user on 2026-12-20, amending D24. `zenoh-telemetry-transport-v1`
owns external publication of `smallaios/metrics/audit_fingerprint` with
`immudb_state`, including its external-subscriber acceptance test. This change
keeps what it implements and tests: the optional five-field schema (task 9.1)
and the in-process verified-state snapshot (task 9.2). The worker exposes a
state only after `VerifiedWriter` verifies and saves it and the matching
`immudb_state` audit record is durably flushed, all under the local ring lock.
Readers take the ring lock before the remote-state lock and so see a coherent
head, count and state. Each exporter generation starts empty; disabling seals it
so a late reply cannot repopulate it. A generation is one exporter start, so
after a container restart the snapshot stays `null` until that generation's
first verified save, even when `last_state.bin` holds an earlier state; neither
the boot anchor nor ring replay seeds it. This narrows the original "has never
succeeded" wording to the implemented behaviour.

The `audit-export-fingerprint-cross-binding` delta therefore specifies the
snapshot, not publication. The transport change adds a separate
network-publication requirement to that capability instead of modifying this
one, so neither change copies the other's scenarios. This change archives first.
The generic `mgmt` crate still never depends on `audit-export`; the container
supplies the binding.

The user also approved dropping task 12.5. Its 4,143 → ≥4,310 workspace total
predates the CI test matrix and waited on `telemetry-otel-export-v1`, which has
no tasks. Per-group `min_tests` floors in `ci/test-matrix.toml` replace it. The
`audit-export` group's floor is checked by the `Unit Tests (audit-export)` job,
which is not a required status check.

### D26. Service audit events from the normal HTTP container (2026-12-20)

The user made two decisions on 2026-12-20. First, an enabled HTTP/inference
container produces audit records that the exporter ships. Second, requests are
recorded as per-minute summaries, not one record each, and inference continues
after a local append failure instead of stopping. With `audit-export` built and
`enabled = true`, the container appends, as `who = "kernel"` and
`surface = kernel`: `container_start` (version and allowlisted backends) before
HTTP binds; one built-in `model_load` per discovered model after bind (`code` 0
serving, `-EINVAL` rejected at discovery, `-ENOEXEC` not loadable);
`container_ready`; one `http_request_summary` per (route, model) slot per fixed
60 s window, counting ok, client-error, server-error and aborted requests with
total and maximum latency; and `container_stop` (`signal`, or `bind_failed` with
the negated bind errno). If `container_start` cannot be appended and flushed,
startup is refused (D22); if a later boot record fails, the process exits before
serving. Requests never take the ring lock or touch disk or network: they update
preallocated atomic counters, and one summary thread appends and flushes once
per window. Shutdown writes the partial last window. The first local append
failure stops HTTP-mode auditing for the
process with one stderr line while inference keeps serving, because a retry
could extend a torn line and make the log unreplayable at boot. Shutdown waits
at most 5 s, without the ring lock, for the worker to acknowledge
`container_stop`. Bodies, prompts, headers, raw paths, client addresses, error
strings and unknown model names are never recorded. Status goes to stderr only,
debounced. Disabled and feature-off builds keep D10/D21: no ring, thread,
observer or allocation. These verbs are not exporter self-records, so the
default `exclude_actions` keeps them.

Each record and its newline are written with one call, so a process killed
between two writes cannot leave an unterminated line. A write that fails is
truncated back to the previous log length, because the ring does not commit it
and a leftover fragment would stop the next boot replay. If the truncation
fails, the log accepts no further writes.

Follow-up, outside this change: the OpenAI and Anthropic chat endpoints of
PR #271 are not on `develop` yet. Their routes will be counted without further
work, but until their handlers call `note_model` those requests carry the model
name `-`. A model served only through chat must also count as serving in
`model_load`, and an SSE client disconnect needs a test that it counts as
aborted.

## Resource budget

| Resource | Budget |
|----------|--------|
| Code | ~1,200 LOC in `audit-export/` + ~600 LOC in `net/http2/` |
| Live memory (default config) | ~5 MiB (4 MiB buffer + 1 MiB working) |
| Boot time | <50 ms additional when enabled (one TLS handshake; lazy until first batch) |
| Steady-state CPU | <0.1 % of one core at 10 rec/s |
| Network out | ~17 MiB / day per host at 10 rec/s and default batch policy |
| On-disk | `last_state.bin` <1 KiB; no other persistent state |
| HTTP-mode audit records | boot and stop records plus at most one summary per (route, model) per 60 s; one fsync per window |
| Test floor | per-group `min_tests` in `ci/test-matrix.toml` (`audit-export` group); the original 4,143 → ≥4,310 workspace target was dropped (D25) |

## Failure modes

| Failure | Detection | Response |
|---------|-----------|----------|
| Endpoint unreachable or connection lost | connect failure, socket error or timeout, peer close, failed TLS handshake exchange, TLS alert, GOAWAY, request stream reset | exponential backoff, buffer fills, drop-oldest at cap; saved state authenticated again before the resend |
| TLS policy or authentication failure | version, certificate, pin, PQC policy, key exchange, record framing, record or Finished authentication | record `audit_export_proof_failure`, stop exporter |
| `UNAUTHENTICATED` | gRPC status 16 | stop retrying, raise in monitor, audit once/min; a changed token file resumes |
| `PERMISSION_DENIED` | gRPC status 7 | same |
| Schema drift (unknown protobuf tag) | decode error | record `audit_export_decode_failure`, stop exporter |
| immudb restarted, login session forgotten | gRPC status 2, or 13 once the same user has logged in again | record `audit_export_decode_failure`, stop exporter; a changed token file resumes (D23 addendum, 2026-12-24) |
| Server signature mismatch | ECDSA-P256 verify fail | record `audit_export_proof_failure`, stop exporter, **loud** |
| Inclusion proof fails | verifier returns false | same |
| Consistency proof fails | verifier returns false | same |
| Cold start, no `last_state.bin` | file missing | request fresh `currentState`, log as `audit_export_state_init` |
| Cold start, stale `last_state.bin` | server `txId` < stored `txId` | record `audit_export_rollback_suspected`, stop exporter, require operator intervention |

Verification failures, including suspected rollback, are not transient transport
errors. They halt export without advancing the saved state and require explicit
operator intervention; automatic retry must not bypass a failed proof. A remote
log that goes backwards is one such tampering signal, not the only one.

## Test strategy

1. **Unit** — protobuf encode/decode round-trips for
   every message, key formatter property tests, ring
   buffer drop-oldest under pressure, exponential
   backoff curve matches OTLP exporter, keyfile mode
   rejection, TOML schema validation.
2. **Vector-replay** — verifier validates every fixture
   in `proof_vectors/`; tampered fixtures fail with the
   right error variant.
3. **Fuzz** — `cargo-fuzz` target on the protobuf
   decoder (the largest attacker-controlled surface).
4. **End-to-end** — CI runs immudb 1.11.0 as a Docker
   sidecar, exporter writes 10 K records over 5
   minutes, with pinned upstream
   `immuclient audit-mode --audit-databases smallaios_audit`
   independently checking advancing states and the final head. A separate,
   explicitly authorized local test creates a new disposable fixture, backs up
   its stopped server's authenticated tree, changes exactly one bit and verifies
   that the resulting signed consistency proof halts production export without
   changing the saved state. It is opt-in, not part of the nightly workflow;
   see `docs/audit-export-ci.md` for isolation and retained-backup details.
5. **Formal** — TLA+ model `audit_export.tla` covers
   the producer / batcher / exporter handoff invariants
   (producer never blocks, no record produced before
   `enabled = true` is shipped, no record is shipped
   twice).

## Open questions resolved

All nine open questions from the proposal are
resolved in the **Decisions** section above. Any
question that needs maintainer attention before
implementation begins is flagged inline; none are
left open.

## What this design does not commit to

- The exact field-tag values for immudb's schema —
  these are read from a pinned-commit copy of
  `schema.proto` in `audit-export/vendor/`; the
  pinned SHA is part of the implementation tasks.
- The ECDSA-P256 server public key for any specific
  deployment — operators provide their own.
- Whether the Docker-sidecar end-to-end test runs on
  every PR or nightly only — CI cost vs coverage
  decision is in `tasks.md`.
