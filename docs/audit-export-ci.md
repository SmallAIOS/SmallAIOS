# `audit-export` CI flow

This document describes how the `verifiable-audit-log-v1`
test suite is staged across the existing SmallAIOS CI
pipeline.

The nightly immudb E2E workflow and its isolated runner are implemented and
locally qualified. Failures use native GitHub Actions notifications, as selected
by the operator, without external delivery secrets. The schema pin-check,
feature-off exclusion check and feature-on
disabled-startup check are blocking jobs in this branch. The first two have
offline regression tests; the former compares exact upstream bytes and the
latter checks normal/build dependencies plus symbols in the built binary.
Other planned gates below are not evidence of execution.
The audit-export crate's older ignored E2E test is a configuration contract.
The container's ignored E2E target now exercises the live production pipeline;
the short lifecycle test passes locally. See `tasks.md` for implementation status.

## Per-PR jobs (blocking)

Run on every PR via `.github/workflows/ci.yml`:

| Job                              | What it does                                                                  |
|----------------------------------|-------------------------------------------------------------------------------|
| Format Check                     | `cargo fmt --check` over the workspace, including `audit-export/`.            |
| Clippy Lint                      | `cargo clippy -- -D warnings` against `smallaios-audit-export`.               |
| Unit Tests                       | `cargo test -p smallaios-audit-export` (unit and offline proof/codec replay). |
| Fuzz Testing                     | 60 s each of `fuzz_audit_export_immudb_decode`, `fuzz_net_http2_frame`,       |
|                                  | `fuzz_net_http2_hpack`, `fuzz_net_http2_grpc`.                                |
| Cyclic Dependency Check          | `cargo-depgraph` rejects any cycle introduced via `audit-export`.             |
| API Semver Check                 | `cargo-semver-checks` against `audit-export`.                                 |
| Supply Chain Security            | `cargo-deny` advisory + license + ban over the new deps (none added).         |
| Dependency Audit                 | `cargo-vet` audit trail.                                                      |
| Audit-export coverage           | Dedicated package line-coverage floor of 85%; aggregate 93% unchanged.      |
| **Container — feature OFF**      | Build with `--no-default-features`; check the normal/build dependency graph  |
|                                  | and `nm` output for excluded exporter/HTTP2 code, then run boot tests (D10    |
|                                  | Layer 1 zero-overhead invariant).                                             |
| **Container — runtime OFF**      | Build with `--no-default-features --features audit-export`; exercise real   |
|                                  | missing/disabled-config startup and lifecycle resource gates. Measure zero |
|                                  | allocations/reallocations/frees after inputs exist; verify no tap and no   |
|                                  | credential/state/trust/identity setup. The bounded config read is allowed |
|                                  | (D10/D21). Separately verify the binary's health-check startup bypass.     |
| **Schema pin-check**             | Verify `audit-export/vendor/schema.proto` matches the upstream content at    |
|                                  | the SHA recorded in `audit-export/vendor/IMMUDB_SCHEMA_SHA`. Fails the build  |
|                                  | on drift.                                                                     |

## Nightly jobs (advisory, locally qualified)

`.github/workflows/audit-export-nightly.yml` runs daily at 04:17 UTC and supports
manual dispatch. It is not part of the PR merge gate, but failures fail the
workflow rather than being hidden with `continue-on-error`. No hosted nightly
execution or notification delivery is claimed. The sidecar qualification is:

| Job                  | What it does                                                                 |
|----------------------|------------------------------------------------------------------------------|
| Immudb E2E sidecar   | Spins up `immudb:1.11.0` in a Docker sidecar, runs `tests/e2e_immudb.rs`,    |
|                      | asserts that the local verifier accepts the real proof traffic and that     |
|                      | `immuclient audit-mode --audit-databases smallaios_audit` verifies advancing states. |

TLA+ verification and package coverage use their existing CI jobs; this workflow
does not duplicate them. No Slack webhook or email-delivery secret is needed.
Failure visibility uses the normal Actions run status and native GitHub
notifications; delivery follows repository/account notification settings.

## Why E2E is nightly, not per-PR

The immudb sidecar adds ~30 s of pull + ~10 s of startup
to every PR. Per-PR runs already cover the wire-format
contract via fixture-replay (unit tests + fuzz targets),
and the schema-pin-check catches upstream drift on every
PR. The E2E workflow exercises the complete production pipeline once
per day and on manual dispatch. A separate local
native-client probe already confirms transport interoperability; it does
not replace that worker/pipeline test.

## Generating proof-vector fixtures

The verifier includes independent unit vectors and captured live immudb
v1.11.0 fixtures in `audit-export/tests/proof_vectors/`.
`PROVENANCE.txt` identifies the pinned image, signing key and transport;
`SHA256SUMS` records fixture digests. The
harness in `audit-export/tests/scripts/gen_fixtures.rs` is
the canonical generator — a Rust binary that uses this
crate's own gRPC client against a live immudb instance and
writes the response blobs to disk. **SmallAIOS itself and its fixture generator
are Rust-only.** Building the separately pinned upstream `immuclient` oracle
may require an isolated Go toolchain; it is not a SmallAIOS dependency. The harness
produces:

- `inclusion_v1_*.bin` — 28 inclusion proofs across
  widths 1–1024.
- `dual_v1_*.bin` — 12 wide-gap dual-consistency proofs.
- `state_v1_*.bin` — 28 signed states and 10 explicitly
  derived tampered variants.
- `tx_w*.pb` — 28 complete transaction responses for hash checks.

`audit-export/tests/proof_replay.rs` runs without a server as part of
`cargo test -p smallaios-audit-export`. Twelve replay tests verify 114
complete dual proofs, including long-linear and nonempty linear-advance
cases, against separately authenticated source and target states. Mutations
of every section assert specific verification failures. Synthetic regression
tests additionally challenge partially indexed histories and supplemental
bridges (D13). `codec_roundtrip.rs` cross-validates all 13 original
message types and structured LinearAdvanceProof using independent
test-only reverse codecs. The unsigned CurrentState fields 5/6 are
explicitly outside the represented subset, not claimed as byte-preserved.

Two supplemental captures use separate manifests and provenance:

- `codec_vectors/`: nine request/response/state files covering absent,
  empty and non-indexable KV metadata. Nonempty metadata remains unsupported
  by the transaction hash verifier; these are codec tests only.
- `advance_vectors/`: 47 server responses, including 30 signed transaction
  anchors and five nonempty linear-advance proofs. The source data is the
  pinned upstream long-linear-proof regression dataset, loaded only in
  temporary storage. No database files or Go implementation code are vendored.

The original checked-in captures used the generator's explicitly selected
OpenSSL TLS 1.3 adapter, with CA/hostname verification and ALPN `h2`, beneath
SmallAIOS's Rust gRPC client. Their bytes, checksums, and provenance remain
unchanged; they are not relabeled as native TLS captures.

## Native TLS interoperability verified

The D15 native TLS extension is implemented and separately live-probed.
The native fixture generator negotiated TLS 1.3 with ALPN `h2` and answered
immudb's valid initial CertificateRequest with an empty Certificate, without
loading a client key or claiming a client identity. A server requiring a
client certificate would still reject that connection. The handshake
validates the negotiated ALPN before HTTP/2 application bytes; CA, hostname,
TLS 1.3, and configured PQC requirements remain enforced.

The probe used immudb `v1.11.0`, upstream commit
`f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`, from cached image digest
`sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf`.
It completed 28 native writes at widths 1–1024; every recomputed transaction
ALH matched an independently signed CurrentState, and all 106 generated
capture checksums validated. CA trust, the `localhost` certificate name,
and the configured TLS certificate pin were checked. The native-only
`IMMUDB_FIXTURE_CA_PIN` option pins trust-anchor certificate DER; a wrong
pin returned `ChainUntrusted` before any RPC.

This probe verifies the native client and fixture generator. The separate
production lifecycle test below verifies the connected exporter. The
10,000-record soak has passed its Rust-side checks and independent upstream
auditing. No production deployment or nightly E2E pass is claimed.

## Production lifecycle E2E

`container/tests/e2e_immudb.rs` includes the production runtime and management
command handler, with only the data-directory path injected for isolation.
The named ignored test `production_lifecycle_exports_and_resumes` passed
against the pinned v1.11.0 sidecar above. Five authenticated-session audit
records reached three verified batches (1, 2, 2); live Root configuration
changes updated batch size, interval and backoff without restarting.
Two restarts preserved the host UUID, replayed audit ordinal and signed saved
anchor. The test checks exact remote entry commitments, durable local success
events and Viewer status through the real command handler.

This is one short live test, not the five-minute soak or tamper test. Its
test-only loopback endpoint and independent TLS/state-signing pins are supplied
by the fixture; no production credentials or deployment are involved.

## Five-minute production soak and independent auditor

The separate ignored test `production_soak_10000_records_over_five_minutes`
paces 10,000 source records across at least 300 real monotonic seconds. It
checks every committed key/value digest, every transaction's hash linkage from
the authenticated initial state to the final saved anchor, durable local events,
absence of overflow/proof failures, and a real runtime restart.

Retained local evidence passed with 294 batches from initial tx295 to final
tx589, finishing exhaustive verification after 328 seconds. The unmodified
upstream v1.11.0 `immuclient audit-mode --audit-databases smallaios_audit`, built
from the pinned source with Go 1.25.0 in an isolated builder, independently
verified 60 advancing cycles during that retained run and seven final-head
cycles with no errors or warnings. A separate wrong-static-signing-key control
rejected three cycles and accepted none. Success is established by signature
and consistency checks, not by the auditor merely running or exiting: this
upstream foreground mode loops indefinitely and was terminated by its supervisor
with exit143 after verification.

The CLI's TLS interface requires its own client certificate. The disposable
fixture trusts its generated CA for optional client certificates, while the
production Rust client still sends an empty Certificate. Both clients verify
the CA and hostname, and state signing is pinned independently. No production
TLS behavior is changed for this oracle.

Run the isolated qualification with:

```sh
bash container/tests/scripts/run_immudb_soak.sh
```

The runner checks the upstream archive checksum, pins server/builder images,
uses loopback-only endpoints, starts the auditor before the five-minute soak,
requires advancing and final-head checks, and stops only its owned containers
and process group. Failure/cancellation cleanup has five offline regressions,
including TERM-ignoring descendants and an unrelated process that must survive;
these pass on macOS and Linux. Private fixtures are retained for inspection,
never uploaded. The final unchanged runner passed end to end: baseline tx1,
10,000 records in 294 batches, final tx295 after 331 seconds, 69 upstream
consistency cycles including 61 advancing cycles and seven final-head checks.
Its final stopped logs were clean, the runner exited 0, and all owned containers
stopped. Runner/helper hashes were unchanged before, during and after that run.
This supersedes the earlier mutable-shell attempt as runner qualification.

The host needs OpenSSL with hostname verification. On macOS, select a suitable
installed executable using `SMALLAIOS_SOAK_OPENSSL`; unsupported system LibreSSL
fails the capability preflight. The optional `SMALLAIOS_IMMUCLIENT_BUILD_CACHE`
stores compiler/modules only: the pinned CLI is always rebuilt from the verified
archive. Neither setting changes the production exporter configuration.

## Explicitly authorized disposable-tree corruption test

The separate ignored test `production_detects_disposable_tree_tamper` passed in
two newly created local fixtures; the final-source run completed in 3.24 seconds.
This is a manual, opt-in defensive test, not part of the nightly workflow:

```sh
bash container/tests/scripts/run_immudb_tamper.sh --authorized-disposable-fixture
```

The runner creates its own private temporary directory, labeled pinned-image
container and loopback-only port. It accepts no existing database path. The
test refuses a nonempty initial database, mismatched ownership marker, image,
mount or non-loopback port. The production runtime exports transactions 1 and 2;
a separate verified fixture write creates transaction 3 while the saved client
anchor remains at transaction 2.

After stopping the owned server, the test checks the complete tiny three-leaf
tree against independently authenticated transaction hashes, retains a synced
0600 backup, and flips exactly one bit of the first tree digest. It verifies
that no other stored byte changed. On restart, the server still returns a signed
transaction and proof with unchanged transaction/header bytes: only the selected
node's proof terms differ. SmallAIOS rejects the proof as a consistency mismatch,
not a decoding, transport or server-storage error.

The real production startup then emits exactly one durable
`audit_export_proof_failure` with `failure_reason=consistency` and `code=-74`.
The saved transaction-2 state remains byte-identical, status stays halted beyond
the retry cap, a later audit record remains local, and the independently signed
server head remains at transaction 3. Both qualification fixtures are stopped;
private tree/state backups are retained. Existing databases and production
endpoints were untouched. Independent read-only review found no material issues.

OpenSSL requirements and the macOS `SMALLAIOS_SOAK_OPENSSL` override are the same
as for the soak runner. Keep retained fixtures private; do not upload their
credentials, keys or raw logs. This demonstrates one controlled corruption case,
not exhaustive corruption detection or physical power-loss durability.

## Authenticated console coverage

The feature-enabled container now exposes an explicit
`--management-console` mode; see the [operator guide](verifiable-audit-log.md)
for usage. Its tests cover TTY-only input/output, password echo suppression
through prompt gaps, login and password-change gates, idle/session expiry,
Root-only configuration changes, and status access for Operator and Viewer.
TOTP-required accounts are refused by this password-only mode. These
management checks exercise durable local configuration/audit handling;
they do not imply that a production export worker is running.

```sh
cargo test -p smallaios-container --features audit-export management
```

## Atomic state proof

The container's filesystem adapter calls the same `commit_state` function
as `audit-export/src/immudb/atomic_state.rs`'s bounded Kani harness. Run with
Kani **0.68.0** (CBMC **6.11.0**):

```sh
cargo kani -p smallaios-audit-export --harness atomic_state_commit_crash_safety
```

Local verification passed with no failed checks and all nine reachability
properties satisfied: success, initially absent/present destination, and
each of six terminal crash boundaries. Old/new payloads are bounded to four
symbolic bytes, including partial stage persistence and I/O failures before
or after effects. The proof assumes same-filesystem atomic rename, successful
file/directory sync durability, trusted initial ancestry and an exclusive
writer. It proves the Rust ordering against those assumptions, not physical
storage behavior. Real filesystem tests separately cover descriptor-relative
operations, mode/ownership checks, orphan cleanup and bounded canonical reads.
Boot cleanup is called by enabled session preparation; this proof is not a full exporter
or power-loss E2E pass and is not yet a dedicated CI gate.

Production startup now connects the audit-ring tap, worker, verified writes
and durable state, and feeds worker status into management commands. Disabled
startup tests call the real gate with hostile credential/state/trust paths and
malformed host identity, confirming that none is opened and no runtime is
constructed after the permitted bounded config read. The dedicated blocking
`container-audit-runtime-off` CI entry runs these startup/resource/allocation
regressions and the feature-on health probe. The 10,000-record E2E and local
nightly-runner qualification and controlled disposable-tree corruption test pass
locally. Production Zenoh publication belongs to `zenoh-telemetry-transport-v1`
(not yet implemented).

## Response decoder fuzzing

The response-decoder fuzz target additionally covers `LinearAdvanceProof` and
checks that located errors stay within the supplied root body. A local
AddressSanitizer run completed 1,608,683 executions in 61 seconds with no crash
(seed 2734219034, seeded from the captured plain transaction response). This is
bounded fuzz evidence, not exhaustive verification or a production memory
measurement; the fuzz process's peak RSS includes sanitizer overhead.

## SPSC handoff checks

The D16 handoff uses one preallocated byte reservoir for pending records,
including originals whose RPC copies are in flight. Producer allocation
instrumentation, bounded FIFO-oracle histories, paused-consumer overwrite,
concurrent coherent-copy and exhaustion tests run with the audit-export tests.
The container tests exercise the real local audit ring, filtering, shared-budget
batch scheduling, and retry without resurrecting evicted records.

`formal/tla/AuditExport.tla` is included in the local and CI model lists.
TLC v1.8.0 checked 74,616 distinct states (230,537 generated), depth 31,
with no invariant failures for six records, weighted payloads 1–3, framing
cost 1, capacity 4 and batch size 2. It models verification and persistence
before acknowledgement, disabled admission, and in-flight overflow/retry.
This is an abstract ownership/outcome model, not a Rust memory-model proof
or a guarantee of exactly-once remote execution after a lost response.
Overflow counters describe local reservoir eviction: an already-issued RPC
may still successfully deliver a copy of an evicted original.

## Fixture isolation and secrets

No production credentials or repository secrets are needed for the sidecar.
The runner uses pinned images and creates throwaway TLS/signing material,
credentials and tokens in private temporary storage. Raw upstream logs, keys,
tokens and auditor caches must never be uploaded as workflow artifacts. Only
sanitized test evidence is printed. Native GitHub Actions notifications require
no separate webhook or email-delivery secret.
