# `audit-export` CI flow

This document describes how the `verifiable-audit-log-v1`
test suite is staged across the existing SmallAIOS CI
pipeline.

The nightly immudb E2E workflow and its isolated runners are implemented,
qualified locally and passed on hosted Linux runners (see "Hosted runs"). Failures use native GitHub Actions notifications, as selected
by the operator, without external delivery secrets. The schema pin-check,
feature-off exclusion check and feature-on disabled-startup check run on every
PR; they are in change-gates, not required checks, so a failure fails the
workflow run but cannot block a merge. The first two have offline regression
tests; the former compares exact upstream bytes and the latter checks
normal/build dependencies plus symbols in the built binary. The `audit-export`
85% line-coverage floor is enforced by the required Code Coverage job, which also
measures `smallaios-container` with its `audit-export` feature on.
Other planned gates below are not evidence of execution.
`audit-export/tests/e2e_immudb.rs` is only an offline configuration check. The
live tests are in `container/tests/e2e_immudb.rs` and run through the lifecycle,
soak and tamper runners described below. See `tasks.md` for implementation
status.

## Per-PR jobs

Run on every PR via `.github/workflows/ci.yml`. Only the checks that branch
protection on `develop` lists as required can block a merge. The others fail the
workflow run and, when listed in its `needs`, the `Change Gates` job, which is
not itself a required check. Re-derive the required list with
`gh api repos/SmallAIOS/SmallAIOS/branches/develop/protection --jq '.required_status_checks.contexts[]'`.

| Job                              | Merge effect      | What it does                                                    |
|----------------------------------|-------------------|-----------------------------------------------------------------|
| Format Check                     | required          | `cargo fmt --check` over the workspace, including `audit-export/`. |
| Clippy Lint                      | required          | `cargo clippy -- -D warnings` over the matrix-derived crates, including `smallaios-audit-export` (bearer) and the container with `audit-export`. |
| Unit Tests                       | required          | The `default` test group, which excludes `audit-export`.        |
| Code Coverage                    | required          | Per-crate `cargo llvm-cov`. The `audit-export` pass (unit and offline proof/codec replay) runs with `--fail-under-lines 85`; a miss fails the job after every report is uploaded (task 12.4). |
| Unit Tests (audit-export)        | in change-gates, not a required check | The `audit-export` group: `smallaios-audit-export` (bearer) plus the container with `audit-export`, with a `min_tests` floor. |
| Coverage Threshold (93%)         | in change-gates, not a required check | Aggregate workspace line floor; unchanged.     |
| Fuzz Testing                     | not required      | 60 s each of `fuzz_audit_export_immudb_decode`, `fuzz_net_http2_frame`, `fuzz_net_http2_hpack`, `fuzz_net_http2_grpc`. |
| Cyclic Dependency Check          | in change-gates, not a required check | `cargo-depgraph` rejects any cycle introduced via `audit-export`. |
| Supply Chain Security            | in change-gates, not a required check | `cargo-deny` advisory + license + ban over the new deps (none added). |
| Dependency Audit                 | advisory (`continue-on-error`) | `cargo-vet` audit trail.                          |
| **Container Audit Export Feature Off** | in change-gates, not a required check | Build with `--no-default-features`; check the normal/build dependency graph and `nm` output for excluded exporter/HTTP2 code, then run the boot tests, failing below five passed (D10 Layer 1 zero-overhead invariant). |
| **Container Audit Export Runtime Off** | in change-gates, not a required check | Build with `--no-default-features --features audit-export`; exercise real missing/disabled-config startup and lifecycle resource gates. Measure zero allocations/reallocations/frees after inputs exist; verify no tap and no credential/state/trust/identity setup. The bounded config read is allowed (D10/D21). Each `--exact` step fails unless it reports exactly `test result: ok. 1 passed`. Separately verify that `--health-check` fails without a server and passes beside a running one, without starting anything itself. |
| **ImmuDB Schema Pin**            | in change-gates, not a required check | Verify `audit-export/vendor/schema.proto` matches the upstream content at the SHA recorded in `audit-export/vendor/IMMUDB_SCHEMA_SHA`; fails on drift. |

API Semver Check does not cover `audit-export`, which is not in its package list.

## Nightly jobs (advisory)

`.github/workflows/audit-export-nightly.yml` runs daily at 04:17 UTC and supports
manual dispatch. It is not part of the PR merge gate, but failures fail the
workflow rather than being hidden with `continue-on-error`. Notification
delivery has not been checked. The workflow runs:

| Step                 | What it does                                                                 |
|----------------------|------------------------------------------------------------------------------|
| Runner self-test     | `test_immudb_soak_runner.sh`: offline cleanup regressions, plus a static check that every `docker run` or `docker create` in the soak, tamper and lifecycle runners passes `--user`. |
| Lifecycle runner     | `run_immudb_lifecycle.sh`: a new owned pinned `immudb` v1.11.0 server runs the `container/tests/e2e_immudb.rs` lifecycle test, the two entry-limit tests, the HTTP service test, the log-rotation test and the server-restart test. |
| Soak runner          | `run_immudb_soak.sh`: 10,000 production records over five minutes, checked by the Rust test and by the pinned upstream `immuclient audit-mode --audit-databases smallaios_audit`, which must verify advancing states. |

TLA+ verification and package coverage use their existing CI jobs; this workflow
does not duplicate them. No Slack webhook or email-delivery secret is needed.
Failure visibility uses the normal Actions run status and native GitHub
notifications; delivery follows repository/account notification settings.

### Hosted runs

All four runs were started manually on 2026-12-24 (`workflow_dispatch`, GitHub-hosted
Linux, rootful Docker) and passed:

| Run | Commit | Covered |
|-----|--------|---------|
| [51512493961](https://github.com/SmallAIOS/SmallAIOS/actions/runs/51512493961) | `d3ec3fd` | Runner self-test, lifecycle test, both entry-limit tests, 10,000-record soak with the upstream auditor |
| [51515403812](https://github.com/SmallAIOS/SmallAIOS/actions/runs/51515403812) | `5f6023c` | The same, plus the HTTP service test |
| [51532051659](https://github.com/SmallAIOS/SmallAIOS/actions/runs/51532051659) | `f917a83` | The same, plus the server-restart test |
| [51625429867](https://github.com/SmallAIOS/SmallAIOS/actions/runs/51625429867) | `5dde2f2` | The same, plus the log-rotation test |

The tamper test is not part of the workflow.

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
auditing, locally and in the hosted runs above. No production deployment is
claimed.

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

### Lifecycle runner and the immudb entry limit

```sh
bash container/tests/scripts/run_immudb_lifecycle.sh
```

The runner follows the tamper runner's pattern: a private temporary directory,
generated PKI, a new pinned-image container on a loopback-only port, verified
TLS readiness, and cleanup traps that stop only its own process group and
containers. It runs six ignored tests, one exact test per Cargo invocation,
and requires each to report exactly one passed test and its sanitized marker:

- `production_lifecycle_exports_and_resumes` (in `defaultdb`, as above);
- `production_batches_respect_server_entry_limit`: in a new database, with
  `batch_size = 10000` and a 60 s interval, 2,048 records must commit as
  exactly two verified 1,024-entry transactions in FIFO order, without a halt;
- `immudb_default_entry_limit_controls`: in another new database, a
  `VerifiableSet` of 1,024 entries commits and 1,025 entries fail with gRPC
  status UNKNOWN (2), which the client classifies as a hard failure, without
  committing anything or changing the saved anchor;
- `http_service_records_reach_immudb_across_restart`: the HTTP service test
  below;
- `rotated_log_exports_every_record_once`: with a test-only size limit of
  40 KiB, the local log rotates several times while 500 logins are exported, with
  an exporter restart in between. Every login and every rotation record must
  reach a new database once, with the number and value of the local files;
- `production_export_survives_server_restart`: the server-restart test below,
  last because the server's published port can change.

immudb v1.11.0 creates each database with a 1,024-entry transaction limit,
fixed at creation, and the exporter therefore never sends more than 1,024
records per request (design D23 addendum). The entry-limit tests create
databases named `smallaios_entry_split_<hex>` and `smallaios_entry_limit_<hex>`
without `ifNotExists`, so they always start empty. The runner is a nightly step
before the soak. All six tests passed locally on 2026-12-24 (macOS, emulated
linux/amd64 containers), and in the latest hosted run above.

### HTTP service records

`http_service_records_reach_immudb_across_restart` does not run the service in
the test process. The runner builds the real
`smallaios-container` binary (`x86_64-unknown-linux-musl`, debug profile) and
creates a second owned container for it, with a private `/data` and no
capabilities. It shares the immudb server's network namespace. The test enables
export with the default filters and batching and a new `smallaios_http_service_<hex>`
database, then runs the service twice over the same `/data`, stopping it with
SIGTERM each time. It sends real requests: inference on a loaded model, an
unknown model, and unknown paths.

After each stop, the database must hold exactly the local `container_start`,
`model_load`, `container_ready`, `http_request_summary` and `container_stop`
records. The test rebuilds every key and wrapped value itself, checks them
against each authenticated transaction, and reads the stored values back. The
prompt, header, path, query and unknown-model sentinels it sent must be absent
from the local log and from every stored key and value.

The binary has no clock override, so the first run waits for one real 60 s
summary window. The second run is stopped at once and covers the partial window
written at shutdown.

### Server restart during export

`production_export_survives_server_restart` exports a steady stream of records
in small batches, stops the runner's own immudb container, keeps producing, and
starts the container again. It refuses any container that does not carry this
run's name, label and pinned image. The exporter connects through a loopback TCP
relay in the test process. During the outage the relay accepts connections and
closes them, so every attempt fails inside the TLS handshake.

immudb v1.11.0 refuses a token from before its restart with gRPC status 2, or 13
once the same user has logged in again; the test checks both separately. When the relay lets connections through again, the
exporter reaches the restarted server with that token and must halt. The test
then produces records for 2.5 more seconds and requires that the exporter makes
no attempt with the unchanged token. Finally it logs in again and renames a new
0600 token file over the same path, as the operator guide describes. There is no
configuration change and no process restart.

It passes only if the exporter halts exactly once (`grpc_status` 2) and never
overflows, at least three retries are recorded, the saved state does not move
until the new token is in place, and every transaction read back afterwards is a
gap-free FIFO run of this test's records with exact keys and values, with none
missing. The marker line reports `redelivered_entries`: entries that immudb had
committed although their reply was lost, stored again under the same keys (0 in
the local runs).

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

On Linux, every runner container runs as the invoking user
(`--user "$(id -u):$(id -g)"`). The runners create their keys and data under
`umask 077`, so on rootful Docker the immudb image's own user (uid 3322) could
not read the 0600 keys or write the 0700 data directory, and a root container
would leave root-owned files behind. The server also runs with `-w /native`,
a working directory that user can write. A build cache populated by an earlier
root-run builder holds read-only, root-owned Go module files; clear it once,
with `sudo` if needed, before reusing it. Docker Desktop on macOS maps
bind-mount ownership, so a macOS pass does not prove the Linux behaviour; the
hosted runs above are the Linux evidence. `test_immudb_soak_runner.sh` fails if any
`docker run` or `docker create` in the soak, tamper or lifecycle runner lacks `--user`, or if the
soak starts `immuclient` without `USER`: the static binary cannot look up a uid
that the image's passwd file lacks, and exits.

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
constructed after the permitted bounded config read. The
`container-audit-runtime-off` CI job (in change-gates, not a required check)
runs these startup/resource/allocation regressions, a disabled HTTP service that
must record nothing, and the feature-on health probe. The 10,000-record E2E and local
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
