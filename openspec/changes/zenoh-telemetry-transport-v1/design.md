# Design

## Context

See [proposal.md](proposal.md) for motivation and the six capability deltas for
the behavior contract. This is implementation planning, not a claim that the
native transport or private-key hardening already passes qualification.

At baseline `39748f63`, `ipc/src/tcp_transport.rs` implements private framing,
`ipc/src/tls.rs` contains handshake scaffolding, and the management publication
sink does not prove network delivery. The usable starting point for TLS is the
separate `tls-client` crate, which has a real client handshake but lacks production
server/client-certificate support. Its existing Ed25519 signer, certificate
validation and long-lived stream behavior require hardening before this use.

Management surfaces also own separate configuration snapshots today. The loader
does not parse the Zenoh file into typed transport fields, and accepted audit
appends can advance the ring head before durable flush. The audit-export worktree
contains reusable local management/replay infrastructure, but this prerequisite
must neither require the exporter feature nor create a second audit ring.

The user approved shared native transport implementation and, on 2026-09-22,
explicitly limited the Ed25519 exclusion to legacy management tokens. Classical
certificate authentication does not replace the mandatory hybrid key agreement.

## Goals / Non-Goals

**Goals:**

- Supply one production lifecycle with direct authenticated administration and
  externally routed telemetry, with bounded resource use and truthful status.
- Keep protocol, certificate and policy validation in testable `no_std` cores;
  place files, sockets, clocks and thread ownership in the container adapter.
- Make security, durability, cancellation and independent interoperability gates
  explicit enough to produce implementation tasks without further policy choices.

**Non-Goals:**

- General-purpose Zenoh routing, discovery, every transport/plugin, bare-metal
  networking integration, or completing the inference-bus placeholder.
- TLS PSK authentication, resumption, 0-RTT or post-handshake authentication in
  this management profile. Reject unsupported modes rather than ignore settings.
- New admin verbs, new CPU/inference collectors or OTLP export. The immudb
  verified-state snapshot stays in `verifiable-audit-log-v1`; this change only
  publishes it (D8).
  Existing admin verbs must work; registration alone is not completion.
- Claiming cryptographic certification, post-quantum certificate authentication,
  exactly-once telemetry delivery, or subscriber acknowledgement from a socket
  write.

## Decisions

### D1 — Separate protocol, security and platform ownership

Extend `tls-client` in place with an opt-in `server` feature and implement its
existing `mtls` feature. Share record protection, transcript/key schedule,
certificate validation and authenticated identity types between client/server
drivers. Keep platform I/O behind `std`; add a bounded server adapter beside the
client adapter. Do not use the IPC TLS scaffold or the QUIC handshake as a
production authentication source.

Add the upstream-compatible codec/session state machine inside `ipc`, behind a
dedicated external-Zenoh feature. Its transport interface consumes authenticated
byte streams supplied by the container and cannot manufacture authenticated peer
identities from wire metadata. Keep private framing available only for its
existing explicitly private uses; never auto-detect it on the management port.

Expose the specified `Mgmt::serve(&Session)` integration under
`mgmt/bus-zenoh`, using an optional dependency on the IPC session API. IPC must
not depend on management, and TLS must not depend on either. The container owns
the concrete shared management/configuration/audit service and platform adapter.
Add a separate default-off `container/mgmt-zenoh` feature selecting these pieces;
do not make the inference `bus-zenoh` setting implicitly start administration.

Extract/reconcile common console/auth/configuration/local-audit ownership from
the approved audit work into feature-independent container management code.
Audit-export and Zenoh borrow this owner; neither constructs a second `Ring`,
file lock, replay state or mutable configuration authority. A build with Zenoh
but without audit-export is an acceptance configuration.

Alternative: a new TLS implementation/crate would duplicate security machinery;
a third-party production client violates scope. Merely sharing type definitions
while leaving separate mutable owners would preserve the current divergence.

### D2 — Pin a real, bounded Zenoh unicast profile

Pin qualification to upstream Zenoh `1.10.1`, commit
`1211779c3647f5a96713dade452c546a07823580`, protocol version `0x09`.
Use its TLS/TCP unicast framing: a two-byte little-endian batch length, not the
private four-byte big-endian IPC framing. Implement both initiator and acceptor
Init/Open exchanges, Close, KeepAlive, reliable Frame/Fragment transport, and
the network operations needed for declaration/undeclaration, interests,
publications and queries with replies/final replies. Scope and full-key forms,
JSON encoding metadata, identifiers and extension lengths are decoded with
bounds before allocation. [Upstream profile](https://github.com/eclipse-zenoh/zenoh/blob/1211779c3647f5a96713dade452c546a07823580/commons/zenoh-protocol/src/transport/init.rs),
[version constant](https://github.com/eclipse-zenoh/zenoh/blob/1211779c3647f5a96713dade452c546a07823580/commons/zenoh-protocol/src/lib.rs).

Use one random 16-byte session ZID per enable generation. Connect as a client to
one selected configured router; accept direct client connections in peer mode.
Offer 32-bit sequence/request identifiers, negotiate supported smaller
resolutions, and implement wrap-safe protocol sequence comparison. Do not reuse
an outstanding request ID. Support fragmentation patch 1 and baseline patch 0
with their actual negotiated semantics. Disable compression, shared memory,
multilink, low-latency mode, discovery and QoS negotiation in this profile.
Unknown optional extensions are skipped within limits; unknown mandatory
extensions and unsupported required operations close the affected link with a
sanitized compatibility error. Do not reject ordinary compatible upstream
traffic just because it contains an optional extension.

The implementation records an operation/extension compatibility matrix and
upstream-generated positive/negative codec fixtures. The independent oracle
must exercise both sides of negotiation, fragmentation and request termination;
a SmallAIOS codec round trip is not compatibility proof. No entire third-party
codec is copied into production.

Only locally originated metric publications can go to the router. Do not
advertise usable admin queryables on routed links; reject routed admin requests
before dispatch even if they contain a token, ZID or claimed source identity.
Direct peers receive admin declarations and can subscribe to metric keys. This
is an edge endpoint, not a router forwarding messages between arbitrary peers.

Alternative: retaining the simplified codec would not satisfy upstream
interoperability. Supporting all upstream modes would unnecessarily expand the
security and resource surface.

### D3 — One mandatory TLS profile, with operative feature gates

The management profile offers only TLS 1.3, `TLS_AES_256_GCM_SHA384` and
`X25519MLKEM768` (`0x11ec`). Require the standardized ML-KEM-first share and
shared-secret order, input validation and X25519 all-zero rejection; do not use
the obsolete `0x6399` group. [RFC 10024 §§4, 7](https://www.rfc-editor.org/rfc/rfc10024.html).

Direct administration requires Ed25519 mutual TLS. Router connections always
verify the server identity; the shared local certificate can additionally supply
router mTLS, enabled by default. There is no independent telemetry credential
set, system-root fallback, name-verification bypass or weaker retry policy.
Certificate possession authenticates a transport principal, not an account role.
Account login and existing opaque-token authorization remain mandatory.

Add a typed TLS policy argument instead of weakening generic client behavior.
Keep any audit-export `h2`/empty-client-certificate behavior separate: it cannot
satisfy this admin profile. Do not require HTTP ALPN on raw Zenoh TLS links.
An unsupported ALPN requirement fails explicitly.

Complete client Certificate/CertificateVerify handling and implement server
CertificateRequest, certificate verification and Finished processing. The two
CertificateVerify roles use distinct context strings. Client Finished includes
the client-auth messages in its transcript, and handshake record sequence numbers
continue across all encrypted handshake messages without nonce reuse. Preserve
correctness across fragmented and coalesced records. Identity remains provisional
until the peer's CertificateVerify and Finished succeed; the client API returns a
usable stream only after writing its complete authenticated flight.

Handle TLS KeyUpdate with correct directional key/sequence transitions and a
bounded control-message rate. Enforce conservative per-direction, per-key caps
of 2^20 records or 1 GiB of ciphertext, whichever comes first; sequence-number
wrap is not the AES-GCM security limit. Initiate an outgoing update, or request
a peer update for the receiving direction, at three quarters of either cap.
Close before the hard cap if an update cannot complete; reserve capacity for
the update itself. Reset usage counters only when that direction installs its
new key. Close on invalid updates, sequence exhaustion,
certificate expiry or failed revalidation; never ignore key changes. No early
application data, resumed identity or post-handshake authentication is accepted
in v1. A generic client may discard unsupported session tickets within explicit
limits but must not use them to resume this profile. Conformance follows
[TLS 1.3](https://www.rfc-editor.org/rfc/rfc8446.html).

Make `server`/`mtls` meaningful gates. Feature-off production binaries must not
contain the new listener/private-certificate signing path. Reject management
build/policy combinations requesting `pqc-only` or `classical-only`; neither
describes this mandatory hybrid-plus-Ed25519 profile. Do not treat currently
empty feature labels as enforcement. Disabling `mgmt-token-ed25519-legacy`
excludes its token module and acceptance path, not shared TLS primitives.

Alternative: anonymous TLS plus a token cannot provide the existing peer-binding
contract. PSK and certificate-resumption modes add identity lifecycle work and
are explicitly unsupported, rather than nominally configured but inert.

### D4 — Harden certificate and private-key handling before use

Use an explicit private management trust bundle, Ed25519 leaf identities and
strict role-aware certificate validation. Require non-CA leaves, digitalSignature
key usage, serverAuth for servers and clientAuth for clients; a shared local
identity used in both roles needs both EKUs. Enforce issuer constraints, path
length, CA signing usage, validity and configured trust-anchor constraints.
Reject duplicate extensions, unknown critical extensions, inconsistent signature
algorithms, noncanonical encodings and unsupported critical name constraints.
Do not silently discard constraints when loading trust anchors.

Server validation compares a typed expected DNS name or IP SAN independently of
SNI. Require a valid wall clock; absence of one prevents activation. Recheck
validity while connected, not only at handshake. V1 has no online revocation
fetcher: explicit trust changes and certificate expiry close the relevant trust
window; document this operational limitation.

Use the existing peer identity definition: SHA-256 of the authenticated leaf's
exact DER SubjectPublicKeyInfo. Preserve those bytes during parsing. Neither a
CA fingerprint, decoded public key alone, router identity nor sender-supplied
Zenoh metadata is the admin principal. Export the identity through a sealed
authenticated-connection result carrying the policy and link generations.

Accept a deliberately narrow unencrypted PKCS#8 DER or single-object PEM format
for the 32-byte Ed25519 seed. Require absent Ed25519 AlgorithmIdentifier
parameters and derive/check the public key against the selected certificate.
Reject extra objects, trailing data, unsupported attributes/encodings and
unchecked seed/public-key tuples. [RFC 8410 §§3, 6–7](https://www.rfc-editor.org/rfc/rfc8410.html).

Container file access requires owned regular files, no symlink traversal,
no-follow opens and descriptor-based size/mode/owner checks. Private keys are
at most 4 KiB and mode 0600 or stricter; public identity/trust files are at most
64 KiB each, at most 8 certificates per identity chain and 32 trust anchors.
Public files are at most 0640 and are not group-writable. Configuration contains
paths and public-material hashes only, never private keys. Bound paths to 4096
bytes and reject embedded NULs. Do not log raw parsing input or key objects.

Harden the complete Ed25519 seed derivation/signing path, including scalar and
field arithmetic, against secret-dependent branches and memory indexing. Secret
owners are non-`Copy`, avoid implicit `Clone` and debug formatting, and clear
loader buffers, temporary copies, expanded scalars/nonces and session secrets on
all completion/error/cancellation paths. Use compiler-resistant clearing and
review the generated release code; this does not claim erasure of arbitrary OS
swap, crash dumps or historical allocator copies. Avoid making such copies in
the first place. Clear loaded private material on disable and shutdown.

Strict Ed25519 verification rejects malformed/noncanonical encodings and
identity/small-order public keys; length checks and a successful equation alone
are insufficient. Qualification includes RFC 8032 vectors, a pinned independent
negative corpus, wrong-key/message/signature cases, secret-flow and release
assembly review on supported container targets, statistical timing checks and
cleanup instrumentation. Timing tests alone do not prove constant-time behavior.
No network-facing private signing is enabled before these gates pass.

Alternative: reusing the signer and X.509 parser unchanged would leave known
secret-dependent execution and certificate-validation gaps. Broad key-format
support is not necessary for locally provisioned v1 identities.

### D5 — Typed fields, fixed ownership and explicit credential generations

Add `Config.zenoh` and map the complete `zenoh.*` namespace to
`/data/mgmt/zenoh.toml`. Make that namespace typed rather than opaque. Do not
place it under `mgmt.*`, which currently maps to `policy.toml`. Keep existing
token/session controls and metric cadence in their current file. Every new field
gets registry ownership, reload annotation, range validation and redaction rules.

| Field in `zenoh.*` | Default / constraint | Reload |
| --- | --- | --- |
| `enabled` | `false` | live |
| `listen` | empty; explicit literal IPv4/IPv6 socket address when enabled | boot |
| `routers` | empty; 1–4 ordered `{address, server_name}` entries when enabled | boot |
| `credential_mode` | `ed25519-mtls`; reject other modes | boot |
| `trust_path`, `certificate_path`, `private_key_path` | empty; explicit safe files when enabled | boot |
| `trust_sha256`, `certificate_sha256` | empty; required SHA-256 of the exact public file bytes when enabled | boot |
| `router_mtls` | `true`; reuse the shared identity | boot |
| `queue_bytes`, `queue_items` | 1 MiB / 256; ranges 64 KiB–16 MiB / 8–4096 | boot |
| `publication_bytes` | 16 KiB; range 1–16 KiB | boot |
| `direct_links` | 8; range 1–16 | boot |
| `connect_timeout_ms`, `io_timeout_ms` | 5000 / 5000; each 100–30000 | boot |
| `retry_min_ms`, `retry_max_ms` | 1000 / 30000; 100–300000, min ≤ max | boot |

`routers.address` is a literal socket address; `server_name` is the separately
validated expected DNS name or IP identity. This deliberately avoids unbounded
platform DNS calls in v1 while retaining name verification. No implicit port,
discovery, environment override or fallback host is used. Document the need to
update explicit addresses when infrastructure changes. Try one route at a time
in configured order; one authenticated configured route suffices for readiness.

The public-file hashes bind credential contents, not just paths, to effective
boot configuration. Load and verify bytes only when enabled. A first live enable
must match the effective hashes; changed files cannot activate pending boot
values. Reconnect uses the current immutable loaded bundle. Disable clears it;
re-enable reloads only bytes matching the same effective hashes and certificate
key. Rotation changes paths/hashes as a cumulative boot-time update and requires
restart. Do not hash or expose private-key file bytes in status/audit records.

Validate both the proposed cumulative desired configuration and its proposed
effective projection. Allow incomplete endpoints/credential fields while
disabled so operators can provision them; enabling requires a complete effective
profile, safe material and sufficient resource limits. Require queue capacity
for `2 * publication_bytes + (direct_links + 1) * 20 KiB`: two snapshot
reservations plus a send-progress reservation for every possible destination.
Each 20 KiB reservation covers one in-place TLS ciphertext record (including
record/tag overhead) and at most 2 KiB of framing/header staging. Stream larger
batches across records; do not allocate an additional full plaintext/frame copy.
All actual payload-bearing staging bytes remain charged. Also require the
publication limit to fit the maximum supported fingerprint encoding. Reject
inconsistent limits before mutation; the 64 KiB field minimum is not valid with
every link/payload combination. A valid
pending-reboot profile cannot make an invalid effective profile usable.

Alternative: treating endpoints/security as live greatly complicates migration
of sessions and queued data. Boot-only values plus live enablement have explicit
semantics. Paths without content binding would still silently rotate credentials.

### D6 — One owner and a durable activation gate

The common management owner keeps cumulative desired configuration, effective
configuration, a bounded map of current pending-reboot differences, and a checked
monotonic configuration revision. Update desired state from desired state, not
from the older effective snapshot. Reverting a field removes its pending
difference. TTY, TOML and Zenoh surfaces delegate to this owner rather than
maintaining writable copies. Reload classification and file ownership are
registry-driven, not inferred separately by each surface.

For a transport mutation:

1. Authorize and validate the typed desired/effective candidates; preflight safe
   effective credentials when enabling, without opening any network connection.
2. Stage the complete desired file beside its target, set its declared mode,
   fsync, rename atomically and fsync the directory.
3. Enqueue the revision notification with its activation gate still closed.
4. Append and flush the redacted actor/surface/before/after audit record.
5. Commit that revision's effective live projection and release only its gate.
   Acknowledgement distinguishes applied/connecting from network readiness.

Notifications are bounded hints: lagging consumers reconcile from the owner's
committed revision. An old notification cannot authorize a newer candidate, and
a later successful audit cannot authorize an earlier failed write. Boot-only
changes persist desired values without modifying active security or endpoints.
Revision exhaustion fails closed instead of wrapping.

Persistence and audit are not one atomic transaction. After rename, audit or
directory-durability uncertainty returns a persisted-or-uncertain/not-activated
diagnostic, retains the last committed effective view and seals external
transport activation; do not report rollback. Reconcile disk state locally and
require a new successful audited adoption before reopening links. Rejected
pre-persistence validation leaves desired and effective state untouched.

At startup, validate the selected persisted configuration and durably record
its adoption before external activation. This adoption is a new boot event, not
an acknowledgement of a previous failed request. Invalid local configuration,
credentials or audit durability prevents management activation and is visible
locally. Network outages degrade management without stopping inference or local
auditing. Preserve any stricter already-approved audit-export startup policy
when that independent feature is enabled.

Alternative: acting on notification enqueue races ahead of audit durability;
pretending configuration and audit share an atomic commit hides recovery states.

### D7 — Bounded lifecycle and direct-admin dispatch

One lifecycle exposes Disabled, Starting, Ready, Degraded/Retrying, Fault and
Stopping states, plus independent listener/direct-link/router/source status.
Ready requires the authenticated-capable listener, local registration of both
keyspaces and an authenticated registered router link. No connected admin client
is required merely to report listener readiness. Router failure leaves existing
authenticated direct administration usable and changes overall state to Degraded.

Use cancellable, nonblocking socket I/O driven by one container transport
supervisor. A fixed two-worker admission pool handles handshakes and expensive
admin authentication; never spawn a thread per packet or retry. Bound accept
rate globally to 10/s with burst 10, partial handshakes to two, and admitted
handshakes/admin authentication work to the fixed pool. Bound each turn's parsed
frames/control messages so a malicious link cannot starve other links.

| Resource | Hard bound / behavior |
| --- | --- |
| Live links | configured direct-link cap plus one router, including pending connection slots |
| Zenoh batch | 65535 bytes plus two-byte stream prefix; negotiate downward |
| Reassembled network message | 64 KiB per link; one partial assembly per link |
| TLS handshake accumulation | 128 KiB per handshake, with D4 chain/file limits |
| Declarations / key expressions | 128 per link; each expanded key ≤1024 bytes |
| Incoming admin request | min(existing request cap, 16 KiB), depth ≤16, ≤256 JSON members/elements |
| Pending requests | 2 per direct link, 16 total; excess gets bounded busy response |
| Supervisor work | at most 32 frames per link per turn; control traffic 64/s with burst 64 per link |
| Admin response | 16 KiB; explicit size error, never truncate a successful result |
| Frame/handshake/write wait | absolute deadlines; partial progress does not reset them |
| Request execution | 30 s admission/execution deadline with cooperative cancellation |
| Lease | 30 s offered; periodic keepalive and expiry use negotiated bounded values |
| Shutdown | 5 s total; no indefinite response or queue drain |

An I/O deadline starts with a partial incoming frame or a pending write, not
with an idle read. Idle connections follow the negotiated lease; receiving an
initial byte cannot reset an already-running partial-frame deadline. The
connect deadline covers TCP, TLS and Zenoh opening together, not a fresh budget
for each stage.

Protocol scratch, TLS record buffers, key-expression tables and worker stacks
have separate fixed bounds; they are not an escape hatch for queued payload
copies. Tests account for aggregate memory at maximum simultaneous admissions.
Admin backends must check cancellation before committing a mutation. A committed
operation is not undone by a response timeout, and clients must not automatically
retry non-idempotent admin operations after an ambiguous disconnect.

The 30 s request deadline is not a 30 s cancellation allowance. Transport workers
must reach cancellation checkpoints and release borrowed secrets within 100 ms
under a schedulable host; split cryptographic work into bounded steps where
necessary and test worst-case quiescence. Do not run blocking filesystem calls
on those workers. Shared management storage operations run under their own owner,
without borrowing transport sockets, publication buffers or loaded TLS keys;
their completion cannot reopen a sealed generation. Credential preflight must
finish or cancel before transferring an owned bundle into the transport. Clear
temporary credential buffers on cancellation, including a cancelled preflight.

Qualification must reject a platform/backend that cannot meet these cancellation
bounds; generation tagging alone is insufficient. If an unexpected noncancellable
operation prevents quiescence at runtime, keep the listener and sockets closed,
report a shutdown fault rather than Disabled, and invoke the container's fatal
shutdown path instead of retaining an active or restartable worker. Normal
disable returns only after workers quiesce and owned secrets are cleared. A
forced process termination is fault containment, not evidence that normal
zeroization or the five-second graceful-disable acceptance gate passed; host
kernel/storage failure is outside that timing guarantee.

Retry the configured router set indefinitely while enabled, with exponential
delay capped at `retry_max_ms`, never below `retry_min_ms`; use capped jitter
without violating those limits. No parallel dial storm or lifetime attempt
limit. Reset backoff only after authentication and declaration succeed. Recover
only the affected link; do not erase other authenticated direct peers or their
tokens when the router reconnects.

Each enable gets a checked monotonically increasing network generation distinct
from configuration revisions. Seal it before cancellation/disable; every late
I/O result, registration and publication completion checks its generation before
acting. Stop accepting work, cancel timers, close sockets, release pending data
and clear secrets within the deadline. Re-enable starts a new generation using
effective boot values. Disable invalidates Zenoh sessions but not console
sessions. Direct reconnect with the same authenticated SPKI and unchanged policy
generation can reuse an unexpired token; a different SPKI cannot. Rotate policy
or restart and old network sessions are invalid.

Self-disable over Zenoh must not join its own worker. After the audited commit,
permit only the already-authorized final reply `committed; disabling` to drain
within the remaining deadline, then close. That reply is not a claim that
disable has finished. Use one bounded shutdown-response ticket; sealing the
generation still rejects all ordinary work. Retain only the state needed for
that final write until its deadline, then clear it. Once local status reports
Disabled there are no further
transmissions, including late final replies.

Wire the existing login/logout/whoami/passwd/users/add/users/list/heartbeat and
configuration contracts to real shared backends, roles, token expiry and durable
audit. Remove production ENOSYS/empty-success placeholders for these contracts;
do not add new verbs. Enforce existing 4-per-identity and 16-total Zenoh session
defaults, preserving console capacity. A peer mismatch produces the specified
durable denial event; it never dispatches the requested action.

Alternative: per-link unbounded workers or blocking stream timeouts would make
resource/deadline claims depend on hostile peers. Closing all direct sessions on
every router retry would unnecessarily destroy authenticated administration.

### D8 — Durable snapshots, bounded fan-out and retry obligations

The shared audit owner publishes a small immutable
`DurableSnapshot { revision, head, record_count, flushed_at }` only after a
successful flush. Login/config operations retain their synchronous durability
requirements; ordinary appends use the existing periodic flush path. Do not
read `Ring::chain_head()` and `record_count()` independently or label an accepted
unflushed append as durable. On flush failure retain the previous snapshot and
report stale/unavailable durability. Preserve the established local-ring-before-
optional-remote-state lock order; never hold those locks during network I/O.

Extend the production source interface to report availability instead of
returning healthy-looking stub zeros. Supported JSON schemas and additive fields
pass through unchanged. This change supplies the real audit source; other
collectors remain explicitly unavailable until wired. In builds with
`audit-export`, the container also supplies the exporter's in-process
verified-state snapshot as the optional `immudb_state` provider (moved from
audit task 9.2 by audit design D25, 2026-12-20). The exporter changes that state
after flushing its `immudb_state` audit record, while still holding the ring
lock, so a `DurableSnapshot` captured at flush time pairs the new head with the
old remote state. Either republish the snapshot with its remote state after the
exporter's state update, or sample head and state together in
local-ring-then-remote-state order; never pair a head with an older state, and
let a remote-state change make the fingerprint due without another append. The
provider must follow exporter restarts, because each start builds a new state
holder and disabling seals the old one, and it is compiled only with
`audit-export` so feature-off builds link none of it.

Sampling/serialization runs off the audit producer path. The producer only
updates bounded local durable state; no queue backpressure or socket wait reaches
it. The supervisor observes revision changes without a growable notification
history. Use one budget covering all pending and in-flight publication payload
allocations across direct and routed fan-out, including serialized/framed/TLS
copies while retained. Reserve before allocation; reference-counted shared bytes
are charged once, additional copies are charged separately, and per-link cursors
have bounded slots. Keep the original charge until all references are released.
The D5 per-link progress reservations cannot be consumed by queued logs or by
another link's staged record. Use bounded streaming/in-place framing and
encryption so each link can finish or time out its current record without
requesting unreserved memory.

Snapshot keys coalesce by revision. Audit state retains a latest-wanted revision
even when no payload reservation is available; stream records evict oldest
pending records on overload and count drops, preserving retained FIFO order.
Never evict or reuse bytes still in flight. If pinned in-flight data prevents
admission, reject/drop the incoming stream record visibly, keep snapshot intent,
and reclaim stalled links through their write deadline. Oversized payloads fail
explicitly. Reserve space for a maximum audit snapshot so log load cannot
permanently starve fingerprint recovery.

Track wanted/submitted revision per current destination link, plus its generation
and attempt ID. A successful complete local write advances only that attempt's
revision; a newer wanted revision remains pending. A failed/partial write closes
the affected stream and preserves latest intent even without another append.
Every newly authenticated link is due the current snapshot after registration,
subject to cadence. No unbounded history is replayed.

Apply per-key enablement and cadence to event-driven as well as periodic paths.
The next retry is no earlier than both the key's next eligible time and its retry
deadline. One failing key cannot abort all other due keys. Cadence bounds and
adaptive configuration remain in policy; tests use virtual time for ±50 ms
scheduling assertions, while disconnected intervals are reported as unavailable.

Local status distinguishes observed durable source, connection/registration,
queued, in-flight, locally submitted and failed/stale states. Counters saturate;
local revision/generation/attempt identifiers never wrap (wire sequence numbers
follow D2's negotiated protocol rules). A socket write is not an application
acknowledgement.
Publication failures are sanitized/rate-limited and do not generate recursive
unbounded telemetry logs or synthetic audit appends.

Alternative: clearing `audit_dirty` before send loses updates on failure; a FIFO
of every fingerprint wastes memory on superseded state. Uncharged fan-out copies
would violate the single retained-payload budget.

### D9 — Independent qualification, not self-confirming mocks

Create a separate locked test-oracle project outside production dependencies,
using the pinned unmodified Zenoh release and rustls `0.23.31` at commit
`647ece13463bbb6eaf756146596fe182644424b1`. Its router/client/subscriber programs
install an AWS-LC-backed rustls provider restricted to the required group and
cipher before opening any Zenoh session. Upstream Zenoh attempts to install a
ring provider; a preinstalled provider is therefore necessary. Verify the resolved
single rustls instance and actual negotiated profile in tests rather than assume
feature unification works. [Zenoh TLS setup](https://github.com/eclipse-zenoh/zenoh/blob/1211779c3647f5a96713dade452c546a07823580/io/zenoh-links/zenoh-link-tls/src/utils.rs),
[provider support](https://github.com/rustls/rustls/blob/647ece13463bbb6eaf756146596fe182644424b1/rustls/src/crypto/aws_lc_rs/mod.rs).

This is a planned independent oracle, not an already validated stock `zenohd`
PQC path. First qualify native TLS in both directions, then codec/session
interop, then the complete production container path. If the pinned oracle
cannot negotiate the mandatory profile, qualification fails; never relax the
profile or substitute a local sink to obtain a pass.

Use disposable loopback-only fixtures, private generated credentials and exact
owned cleanup. Pin the oracle lockfile/provenance and record sanitized negotiation
and subscriber evidence. Do not upload keys, tokens, raw request logs or full
fixture directories. Do not contact production endpoints.

Acceptance includes:

- Feature-off and runtime-disabled no-listener/no-queue/no-credential-read tests;
  `no_std` core builds; Zenoh with and without audit-export; acyclic dependencies.
- Hardening gates from D4; client/server handshake vectors, fragmented/coalesced
  flights, wrong context/sequence/Finished, absent client certificates, invalid
  trust/name/EKU/key usage/critical extensions/peer keys, and KeyUpdate/expiry.
  Test per-key record/byte thresholds, proactive updates, failed updates and
  directional counter/sequence reset with reduced test limits.
- External direct login → whoami with the actual account/role; every existing
  admin verb's backend semantics; replay from another authenticated identity;
  routed-token rejection regardless of claimed sender metadata.
- Independent routed subscriber receipt after a real audited management action,
  compared with the successfully flushed local head/count; optional additive
  payload fields preserved. No stub or merely captured local payload qualifies.
- With `audit-export` built and enabled against a disposable pinned immudb
  fixture: routed subscriber receipt of `immudb_state.tx_id` equal to the
  exporter's saved verified state without another audit append; `null` with the
  feature off, export disabled, and after disable despite a late reply.
- Paused/failed audit flush, notify lag, two pending boot writes followed by a
  live write, reverted pending values, post-rename failure/restart adoption and
  same-path credential replacement without updated effective hashes.
- Router-only outages, failed send without another append, an older completion
  racing a newer snapshot, partial writes, cadence under failure, slow readers,
  flood/oversize input, maximum fan-out byte accounting and retained stream order.
  Verify the minimum valid budget can send a maximum-size snapshot while an
  older one remains pinned; reject undersized link/payload/budget combinations.
  Test a healthy quiet link across I/O-timeout ticks but within its lease.
- Self-disable, shutdown during a handshake, old enable notifications arriving
  after disable/re-enable, counter exhaustion and no post-disable transmission.
  Include worker quiescence, cancelled credential preflight and a deliberately
  noncancellable backend that exercises shutdown-fault containment without
  falsely reporting a successful graceful disable.
- Fuzz bounded codecs/certificate/key loaders, deterministic virtual-time lifecycle
  tests, sanitizer/Miri checks where supported, strict formatting/lint/tests and
  a release dependency/symbol audit excluding production oracle libraries and
  the disabled legacy token implementation.

Alternative: local round trips and passing unit tests alone cannot establish
wire compatibility, peer authentication or receipt by an independent subscriber.

## Risks / Trade-offs

- Native TLS server and signer work is security-sensitive → keep private-key
  use behind explicit hardening and independent handshake gates; do not claim
  a complete cryptographic audit from this bounded design review.
- Upstream internal protocol/provider details can change → immutable pins,
  a compatibility matrix and deliberate requalification for upgrades.
- Ed25519 authentication is classical → accurately describe hybrid key agreement,
  not end-to-end post-quantum authentication or a `pqc-only` deployment.
- Boot-only credential/address rotation and literal dial addresses increase
  operator work → provide generation/hash provisioning examples and restart
  guidance; never silently adopt changed trust files on reconnect.
- No online revocation → explicit private trust provisioning, bounded certificate
  lifetimes, expiry enforcement and documented restart-based trust rotation.
- Finite queues lose event history during outages → expose drops/staleness,
  retain latest audit snapshot intent, keep the durable local audit as authority.
- Configuration and audit persistence can diverge on failure → explicit
  not-activated status and durable startup/retry adoption, not fictitious rollback.
- Fixed worker/memory budgets need measurement → qualify worst-case admitted
  concurrency on x86-64 and AArch64 container targets before declaring release
  readiness; fail admission rather than allocate outside the bounds.

## Migration Plan

1. Land the approved token-only spec clarification and record the six deltas.
   Keep external management disabled by default throughout implementation.
2. Implement/harden native credentials and TLS behind default-off features, then
   qualify the independent oracle and real wire profile before enabling runtime
   private signing. Preserve existing client/audit TLS regression coverage.
3. Reconcile the shared management owner with the audit worktree, introduce typed
   Zenoh configuration and durability gates, then connect lifecycle/publishing.
   Do not merge unrelated worktree changes. `verifiable-audit-log-v1` archives
   first (its D25); archive this change only after its own gates pass.
4. Provide migration examples for explicit endpoints, public-material hashes,
   Ed25519 credentials and filesystem modes. Existing opaque/unsupported Zenoh
   settings must produce actionable validation errors, not silent acceptance.
   Incomplete disabled defaults remain usable without reading credential files.
5. Run the acceptance matrix with disposable fixtures. Enable first in an
   operator-controlled deployment only after validation; remote enrollment,
   credential generation and production activation are not automatic tasks.
6. Roll back operationally by audited disable and bounded shutdown. Binary/config
   downgrade requires a compatible disabled configuration; preserve the audit
   log and report unsupported fields rather than discard them. Do not promise
   older binaries understand the new schema.
7. Wire the exporter's in-process verified-state snapshot into the real audit
   source and prove the `immudb_state` binding through an external subscriber in
   this change (moved from audit task 9.2 by audit design D25). Audit task 12.5
   was dropped; nothing here depends on it.
