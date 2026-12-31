# Verifiable Audit Log — Operator Setup Guide

Status: prototype (`verifiable-audit-log-v1`).
The container startup, authenticated console, audit tap and verified worker
are connected. The short production-pipeline live E2E passes, including live
configuration reload and restarts. The five-minute 10,000-record soak also passes
with independent pinned-upstream-client auditing. The hosted nightly workflow
passed on Linux in two manually started runs on 2026-12-24; [the CI
guide](audit-export-ci.md) says what each covered. The explicitly authorized
disposable-tree corruption test passes: a signed but inconsistent proof halts
export without advancing the saved state. Production Zenoh fingerprint publication
is owned by `zenoh-telemetry-transport-v1` (not yet implemented); this change
keeps an in-process snapshot. Complete dual-proof walkers pass
live fixture replay, including long linear tails. Partially indexed histories
require a supplemental authenticated
linear proof under design D13, never implicit acceptance. Native TLS
interoperability under D15 is implemented and live-probed against pinned
immudb v1.11.0: TLS 1.3, ALPN `h2`, and an empty client Certificate response
to a valid initial CertificateRequest all succeeded. CA, hostname and
configured TLS certificate-pin checks remained enforced; a wrong pin failed
before any RPC. The original OpenSSL-captured fixtures retain their original
provenance. Native fixture generation is separate from the production-pipeline
qualification described in [the CI guide](audit-export-ci.md).

An enabled HTTP container exports its own service records: start, model loads,
ready, per-minute request summaries and stop (see "What the HTTP service
records"). It does not record individual requests. The management console adds
logins, password changes and configuration writes while it runs.

This guide assumes you have a SmallAIOS image built with
`--features audit-export` and an immudb server running off-box.

## What you get

Every audit record that a SmallAIOS component produces is appended to
the local SHA-3-256 hash chain (`mgmt-audit-log` does this
unconditionally). The enabled-exporter path also ships
records to an external immudb instance as a `verifiableSet`.
The immudb server signs the returned state; the SmallAIOS
client verifies the signature against a fingerprint you
pinned, and persists the new state to
`/data/audit_export/last_state.bin`. Setting `enabled=true` through the console
starts the worker after local preflight succeeds. Normal container startup
also starts it when the build feature and TOML enablement are both present.
Invalid local configuration, credentials, saved state or trust storage refuses
normal startup before HTTP binds; the authenticated console remains available
to repair an activation failure. Remote connection errors use backoff, while
proof, authorization and protocol failures halt exporting (see "Which failures
are retried").

Console repair requires readable, syntactically valid TOML and a usable local
audit log; repair those prerequisites offline if they prevent authentication.
Only one process may own the local audit log: each runtime takes an exclusive,
non-blocking `flock` on `/data/audit/log.lock` for its whole lifetime. While a
normal container with an enabled exporter is running, `--management-console`
on the same data volume exits with a message that names the log and says to
stop the process that owns it. While the console runs, an enabled normal
container refuses to start before HTTP binds for the same reason. Stop the
normal service before launching the console, and stop the console before
restarting the service.

If a record cannot be written to the local log, the partial line is removed and
the log stays usable once the storage problem is fixed. If the partial line
cannot be removed, or a sync to disk fails, the process refuses every later
audit write until it is restarted, because it can no longer know what is on
disk.

### Log files and rotation

The container starts a new `/data/audit/log.jsonl` when the current one exceeds
16 MiB or is 24 hours old, and renames the old one to `log.1.jsonl`. Older files
move up to `log.2.jsonl` and so on. It keeps 8 of them, and deletes the oldest
earlier if all files together exceed 256 MiB. These limits are fixed in this
version.

- Each new file begins with an `audit_log_rotated` record that links to the last
  record of the file before it and states how many records came before. The hash
  chain and the record numbers in the export keys therefore continue, and a
  start reads only `log.jsonl` and the end of `log.1.jsonl`.
- **Old files are deleted even if immudb never received their records**, for
  example after a long outage. Copy or move `log.<n>.jsonl` files elsewhere if
  you need them for longer. Do that while the service is stopped, or copy, so
  that a rotation does not rename a file under you.
- To check the whole history, read the files from the highest number down, then
  `log.jsonl`.
- Leave `log.jsonl` alone. Do not edit, truncate, move or rotate it with other
  tools. If it is missing or does not continue `log.1.jsonl`, the container
  refuses to start and names the file, because a new chain would repeat record
  numbers that immudb already has.
- If a rotation fails, for example on a full disk, stderr shows one
  `audit log rotation failed: …` line, records keep going to the current file,
  and it is tried again after 10 minutes. The current file can grow past the
  limits for as long as that lasts.
- If that line says that no further audit record can be written until a restart,
  waiting does not help: fix the storage problem and restart the service.
- An interrupted rotation is completed or undone at the next start. A rotation
  record completed that way is in the local log but is not sent to immudb.
- `/data/audit` belongs to the log. The container refuses a token, state or
  trust-store path in it.
- `log.lock` marks the running owner. It is empty; leave it in place.
- A build without rotation refuses a log that has been rotated. Do not run two
  versions on one data volume. Before going back to such a build, stop this one
  cleanly; if it was killed, start and stop it once more first.
- **Before upgrading** a volume whose `log.jsonl` is larger than 256 MiB, copy
  the file elsewhere. The first rotation archives it, and the total limit then
  deletes it.

To begin a new chain on purpose, stop the service, move every `log*.jsonl` file
and `log.jsonl.new`, if present, out of `/data/audit`, and point the exporter at a new immudb database with a new
`state_path`.

### What the HTTP service records

With export enabled, the normal HTTP container appends these records itself, as
`who = "kernel"` and `surface = "kernel"`:

| Action | When | Content |
|--------|------|---------|
| `container_start` | Before HTTP binds | `extra`: version, GPU and bus backend (`other` when not a known value) |
| `model_load` | Once per discovered model, after bind | `model`; `code` 0 serving, -22 (`EINVAL`) rejected at discovery, -8 (`ENOEXEC`) accepted but not loadable |
| `container_ready` | After the last `model_load` | `extra`: `models_discovered`, `models_serving`, `port` (0 when `SMALLAIOS_PORT` is not a port number) |
| `http_request_summary` | Every 60 seconds, and once more at shutdown for the partial last window, per route and model that had requests | `extra`: `route`, `model`, `window_start_ns`, `window_end_ns`, `ok`, `client_error`, `server_error`, `aborted`, `latency_us_total`, `latency_us_max` |
| `container_stop` | On SIGTERM or SIGINT, or when HTTP cannot bind | `extra.reason`: `signal` or `bind_failed`; `code` is the negated bind errno |

- Requests are counted, not recorded one by one. The four outcome counts are
  exclusive, so their sum is the number of requests; `aborted` means the client
  left before the whole response was written.
- `route` is the registered method and path prefix, for example
  `POST /v1/inference`. `unmatched` covers unknown paths and unparsable
  requests. `/healthz`, `/readyz` and `/metrics` are not counted.
- Use `window_start_ns` and `window_end_ns` for rates, not a fixed 60 seconds:
  the window written at shutdown is shorter.
- `model` is recorded for `POST /v1/inference`, `POST /v1/chat/completions` and
  `POST /v1/messages` requests that name a model accepted at boot (`model_load`
  code 0 or -8). A streamed chat response counts as `ok` once it was written in
  full, even if generation failed part-way and the stream ended with an error
  event. Requests that name a rejected
  (-22) or unknown model, or none, and all `/v1/models` requests are recorded
  as `-`.
- Request and response bodies, prompts, headers, raw paths, client addresses
  and error messages are never recorded.
- The default filters export all of these records. If you set
  `include_actions`, list the ones you want shipped.
- Inference over the CAN, Zenoh or DDS runners is not summarised.

If `container_start` cannot be written, the container exits before HTTP binds;
if `model_load` or `container_ready` cannot, it exits before serving. After
that, the first failed local append stops HTTP service auditing until the
container is restarted: stderr shows one `audit-export HALT: local audit append
failed` line and inference keeps running. Restart the container once the
storage problem is fixed.

Exporter state changes are also logged to stderr, as `audit-export status: …`
lines. On shutdown the container waits up to 5 seconds for immudb to acknowledge
`container_stop`; it does not wait when the exporter is halted or retrying, or
when the filters exclude the record. Those 5 seconds cover only that wait. An
exporter blocked on the network, for example by an unreachable endpoint, can
delay the exit further, until its current call times out (10 seconds to connect,
30 seconds for a read or write). By then `container_stop` is already in the local
log, so killing the container does not lose it. A `container_start` with no `container_stop`
since the previous one means the container was killed, crashed, or stopped
auditing after a local failure.

Two integrity fingerprints are paired in one in-process snapshot on every box:

- **Local**: SHA-3-256 chain head of the audit ring.
- **Remote**: SHA-256 signed state from immudb.

Production Zenoh publication is owned by `zenoh-telemetry-transport-v1`, which
is not yet implemented. Until it lands, the exporter keeps both fingerprints in
an in-process snapshot; that change is to publish them on
`smallaios/metrics/audit_fingerprint`, and console-monitor is to surface them
in the `top` header line.

## Threat model in one paragraph

Each exported value wraps the original record and two audit-content digests.
Both cover the existing canonical audit-chain bytes, excluding the record's
own hash and signature; `local_sha3` must match its existing chain hash.
`remote_sha256` is SHA-256 of that same byte sequence, not the JSON text or
immudb's tree digest. Immudb separately commits the complete wrapped value,
and the verified writer checks that it matches the exact requested key/value.
Keys are `audit/{host_uuid}/{timestamp_ns:020}/{ordinal:016x}`. The ordinal is
the local chain's one-based u64 count, restored by complete verified log replay;
clock rollback and queue replacement do not reuse it. The shared UUID is
created once in `/data/system.toml`; malformed existing identity fails closed.
Exporter events carry typed, hash-covered `extra` metadata. Existing records'
canonical bytes and hashes are unchanged.

An attacker with on-box read/write access can tamper with
`/data/audit/log.jsonl`, but the local SHA-3 chain detects
that. They cannot retroactively change what immudb already
holds — every record shipped pre-tampering remains
SHA-256-Merkle-anchored in the off-box ledger. The signed
state response is verified against a pubkey **fingerprint
pinned in the TOML**, so an attacker who substitutes a
different immudb server cannot pass verification. Historic
CVEs in immudb's first-party SDKs were verifier bugs; the
SmallAIOS verifier returns a hard error on every mismatch
class and refuses to advance silently.

## Prerequisites

1. An immudb server, version 1.11.x recommended.
   The vendored proto in `audit-export/vendor/schema.proto`
   pins this protocol version (commit
   `f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`,
   tag `v1.11.0`).
2. A bearer token for the database. Create it on the
   immudb side:
   ```
   immuadmin user create <username> readwrite smallaios_audit
   ```
3. A TLS trust anchor for the server's certificate chain —
   see "TLS prerequisites" below. The SHA-256 of that anchor's
   DER goes into `tls.server_pubkey_fingerprint`.
4. Configure immudb with an ECDSA-P256 state-signing key.
   Obtain its public key from the administrator out of band.
   Set `verification.state_signing_pubkey_fingerprint` to SHA-256
   of the **65-byte uncompressed SEC1 key** (`04 || X || Y`),
   not PEM, SPKI DER, or a TLS certificate. The signature uses
   SHA-256 and DER-encoded `(r, s)`. The TLS and signing keys
   are separate trust decisions; neither pin replaces the other.

If you run immudb from the official image on Linux with bind-mounted keys and
data, note that the image runs as uid 3322. Private keys (mode 0600) and a
data directory (0700) owned by your account are unreadable to that uid on
rootful Docker. Either give them to uid 3322 or run the container as their
owner with `--user "$(id -u):$(id -g)"` and a writable working directory such as
`-w /native`; the repository's fixture runners do the latter.

## TLS prerequisites

The exporter's transport is the clean-room TLS 1.3 client
(`tls-tcp-client-v1`); the connection will not open until its
requirements are met. **Full guide: `docs/tls-client.md`.** The
checklist:

1. The immudb endpoint must terminate **TLS 1.3** — the client
   refuses TLS 1.2 and below by design. Plain-gRPC immudb behind
   a TLS 1.3 proxy is fine.
2. A PEM trust-anchor bundle installed at
   `tls.trust_store_path`, file mode **0640 or stricter** (the
   transport refuses laxer modes, same as the token loader).
   There is no baked-in CA list; an empty store refuses every
   chain.
3. `tls.server_pubkey_fingerprint` set to the SHA-256 of the
   chosen anchor's DER:
   ```
   openssl x509 -in anchors.pem -outform DER | sha256sum
   ```
4. The server certificate's SAN must cover the host in
   `endpoint` (DNS name or IP literal, RFC 6125 rules), and the
   chain must be Ed25519 / ECDSA-P256 / RSA-PSS signed —
   PKCS#1 v1.5 and SHA-1 are refused.
5. Keep `tls.require_pqc = false`. The hybrid key exchange works
   only with our own test server until `pqc-fips-conformance-v1`
   repairs ML-KEM-768. With `true`, classical fallback is refused
   and the export stops.

The native transport offers and requires ALPN `h2` before sending HTTP/2
bytes. A valid initial CertificateRequest receives an empty Certificate;
no client key is loaded and no client identity is asserted. This supports
immudb's optional certificate request, not mandatory mutual TLS.

## Step 1 — Drop the token on the box

```
ssh root@orin-01
install -d -m 0700 /data/audit_export
umask 077
IFS= read -r -s -p 'immudb token: ' audit_token
printf '%s' "$audit_token" > /data/audit_export/immudb.token
unset audit_token
chmod 0600 /data/audit_export/immudb.token
```

Use Bash for this no-echo prompt; the token is not entered as a shell
command or retained in shell history. The loader requires an owned regular
file, refuses symlinks/hard links and modes laxer than 0600, and rejects
leading/trailing whitespace or newlines rather than trimming them.

## Step 2 — Configure the TOML

Copy `examples/immudb.toml` to `/data/audit_export/immudb.toml`:

```toml
[exporter]
enabled  = true
endpoint = "https://immudb.example.com:3322"
database = "smallaios_audit"

[tls]
require_pqc = false
server_pubkey_fingerprint = "<64 hex chars — SHA-256 of anchor DER>"
trust_store_path = "/data/audit_export/anchors.pem"

[verification]
state_signing_pubkey_fingerprint = "<64 hex chars — SHA-256 of uncompressed SEC1 signing key>"
```

The validator rejects:

- `enabled = true && endpoint = ""`
- `enabled = true && server_pubkey_fingerprint = ""`
- `enabled = true && trust_store_path = ""`
- `enabled = true && state_signing_pubkey_fingerprint = ""`
- `endpoint` not starting with `https://`
- Fingerprint that isn't 64 hex chars
- `buffer_bytes` outside [1 MiB, 64 MiB]
- `batch_size` outside [1, 10000]
- `backoff_cap_ms < backoff_initial_ms`
- `auth_mode = "mtls"` (v2 deferred — D3 in design.md)

## Step 3 — Inspect the authenticated console

Launch the standalone console from a real input/output TTY:

```sh
cargo run -p smallaios-container --features audit-export -- --management-console
```

An installed feature-enabled binary accepts the same
`smallaios-container --management-console` argument. This mode starts no
HTTP listener or inference workers. Builds without `audit-export` refuse
the argument, and redirected input or output is refused.

Authentication uses `/data/auth/shadow` and the existing login/lockout
flow. A missing shadow file starts initial Root password setup. Password
input stays hidden, including between prompts. Every command checks a
live session and its role/idle deadline; `passwd` changes the current
account's password. If the console exits with "the new password may already be
active", the new password file is in place but its write was not confirmed on
disk: try the new password first, then the old one. A forced-password-change
session permits only `passwd`, `whoami`, and logout until the change succeeds.
`logout`, `exit`, or Ctrl-D revokes the session.

Root, Operator, and Viewer can inspect status; only Root can write
exporter configuration:

```text
audit-export status
audit-export config exporter.batch_size 100
```

Configuration values use TOML syntax, for example
`audit-export config exporter.database 'smallaios_audit'`. Accepted writes
are validated, persisted, and locally audited. A change whose old and new values
together do not fit one 4 KiB audit record is refused before the file changes;
use a shorter value. Status reports `endpoint`,
`enabled`, and the actual worker's `last_result` without reading the bearer-token
file. A successful transaction ID is reported only after verification and
durable state save. Batch size, interval, backoff and filters update without
replacing the pending reservoir. Credential/session reloads authenticate the
saved anchor again and preserve the outgoing writer's freshness floor.
`batch_size` is an upper record-count limit (1–10,000): large batches cut
earlier at a conservative encoded-size bound so the complete request stays
within 4 MiB, and a request never carries more than 1,024 records. immudb
v1.11.0 commits each request as one transaction and creates every database
with a limit of 1,024 entries per transaction, fixed when the database is
created; a larger request fails with gRPC status 2 and halts the exporter (see
below). With `batch_size` above 1,024, a batch is sent as soon as 1,024 records
are pending. If your database was created with a smaller limit, set
`batch_size` at or below it.

`record_filter.exclude_actions` excludes the exporter's own seven record types
by default. **Warning:** removing any of them makes the exporter ship records
about itself. Without `audit_export_attempt` or `immudb_state` in the list,
every batch creates new records to export, which can produce unbounded export
traffic, especially during sustained failures.

Accounts requiring TOTP fail closed because this console supports
password authentication only. It provides no physical-presence recovery
override. Authority comes from the authenticated session, never an
environment variable or a caller-supplied role string.

After the separate console-monitor integration, the intended `top` header states are:

- `IMMUDB off` — exporter disabled
- `IMMUDB pending` — enabled, no successful export yet
- `IMMUDB ok tx=NNN last 4s` — healthy
- `IMMUDB stale tx=NNN last 120s` — enabled but not making
  progress (network outage, transient endpoint failure)
- `IMMUDB HALT proof_failure` — verifier rejected a proof.
  Pipeline is stopped; operator must investigate.

### Known limit: a configuration change without its audit record

The console replaces `immudb.toml` first and appends the `config_write` record
second. If that append fails (for example, the disk is full), the console does
not activate the change; it reports `configuration commit/audit I/O failure`
and exits. The new file stays, and the next start reads and activates it like
any other valid configuration, without a local record of the change. Only an
authenticated Root change can get into this state.

After that message, fix the storage problem, start the console and set the
field again. The new record's `before` value then shows the value that was
never recorded. Edits made directly to `immudb.toml` are not audited either;
protect the file and the data volume accordingly.

## Step 4 — Verify off-box with `immuclient`

Use immudb's own CLI, built from the same v1.11.0 release, as an independent
auditor. v1.11.0 provides `audit-mode`, not an `audit` subcommand. This is the
form the soak runner (`container/tests/scripts/run_immudb_soak.sh`) uses:

```sh
read -r -p 'immudb audit user: ' IMMUCLIENT_AUDIT_USERNAME
read -r -s -p 'immudb audit password: ' IMMUCLIENT_AUDIT_PASSWORD; echo
export IMMUCLIENT_AUDIT_USERNAME IMMUCLIENT_AUDIT_PASSWORD
immuclient audit-mode --immudb-address immudb.example.com --immudb-port 3322 \
  --mtls --servername immudb.example.com \
  --certificate client.pem --pkey client-key.pem --clientcas ca.pem \
  --server-signing-pub-key signing-public.pem \
  --audit-databases smallaios_audit \
  --audit-monitoring-host 127.0.0.1 --audit-monitoring-port 0 \
  --audit-notification-url '' --dir ./immuclient-audit
```

- Credentials come from the environment, not argv or shell history.
- The CLI uses TLS only through `--mtls`, so it needs its own client
  certificate from a CA the server accepts (`--clientcas` on the server). The
  SmallAIOS exporter itself sends no client certificate.
- `--server-signing-pub-key` is the PEM public key of the server's state-signing
  key, the same key whose SEC1 SHA-256 is pinned in the TOML.
- `--audit-monitoring-host 127.0.0.1` keeps the auditor's monitoring endpoint
  off the network; its default is `0.0.0.0:9477`.

The auditor runs until stopped, re-checking the database at every interval and
keeping its own last verified state under `--dir`. Each healthy cycle logs
`db: smallaios_audit, consistent: true`; any error, warning, `consistent: false`
or tampering report is a failure, and stopping it is not one. It checks that
immudb's signed history stays consistent with the state it last verified. It
does not read the SmallAIOS local audit ring; that chain is checked separately by
the box (every enabled start replays and verifies it). Investigate any failure
immediately.

## Which failures are retried

A failure of the connection is retried on a new connection after a backoff that
starts at `backoff_initial_ms`, doubles with every consecutive failure and stops
at `backoff_cap_ms`. Records keep waiting in the in-memory reservoir, which
drops the oldest ones only when it is full. Everything else halts export,
because repeating the request cannot help or would hide tampering.

| Failure | Reaction | Source |
|---|---|---|
| DNS, TCP connect, read, write or timeout failure; the server closes the connection, also during the TLS handshake or in the middle of a response | Retry | `verifiable-audit-log-v1` D22 |
| HTTP/2 GOAWAY with any error code, also one that arrived while the connection was idle between batches | Retry | D22 |
| HTTP/2 RST_STREAM on the request's stream | Retry | D22 |
| TLS error | By class: see the table in [the TLS guide](tls-client.md#troubleshooting). Untrusted or expired certificates, name and pin mismatches, TLS 1.2, a PQC downgrade, a wrong Finished MAC and forged records halt with `audit_export_proof_failure`. | `tls-tcp-client-v1` D9 |
| gRPC status 14 (UNAVAILABLE), 4 (DEADLINE_EXCEEDED), 8 (RESOURCE_EXHAUSTED) | Retry | `verifiable-audit-log-v1` "Error handling" |
| gRPC status 16 (UNAUTHENTICATED), 7 (PERMISSION_DENIED) | Halt until the token file changes, `audit_export_attempt` once per minute | "Error handling" |
| Any other gRPC status, including 2 (UNKNOWN) and 13 (INTERNAL) for a login that a restarted immudb no longer knows | Halt until the token file changes, `audit_export_decode_failure` once | D23 addendum |
| Malformed HTTP/2, server push, a response without a status and a message | Halt until the token file changes, `audit_export_decode_failure` once | D22 covers only transport failures; `audit-export-immudb-client` spec |
| A signature, proof or rollback check fails | Halt; a new token does not clear it | "Failure modes" |

The gRPC status counts wherever the server puts it, including a response that
is only one HEADERS frame ("trailers-only") and one that arrives before a large
request is completely sent.

A retry never acknowledges a record. It sends the same keys and values. After a
lost connection it first repeats the startup check on the new connection: the
server's signed state must extend the last saved state, otherwise export halts
and the server receives no records. A retry after gRPC status 4, 8 or 14 reuses
the open connection and does not repeat that check; the reply to the write is
verified against the saved state in any case. If the failed request was in fact
committed, immudb stores a second, identical revision under the same keys.

### After a restart of immudb

**Every restart of immudb v1.11.0 invalidates all login tokens.** The server
forgets its login sessions when it stops. It refuses an older token with gRPC
status 2, or 13 once the same user has logged in again, not with 16. The exporter
therefore backs off during the outage and then halts at its first request to the
restarted server, with one `audit_export_decode_failure` record that has
`extra.grpc_status` 2 or 13. It does not try the old token again.

To resume, get a new token and replace the token file (see "Rotating the
token"). Do not restart the service: that discards the records waiting for
export. The exporter notices the new file within about a second, authenticates
the saved state against the server and sends the waiting records under their
original keys. Records stay pending only while they fit in `buffer_bytes`, so
replace the token soon, and plan a new token as part of every immudb restart.

Tokens also expire without a restart, by default 24 hours after login (immudb's
`--token-expiry-time`, in minutes). The exporter cannot renew a token: set the
lifetime to fit your rotation and replace the file before or soon after it ends.

## Halt-class failures: what they mean

| Verb in audit ring          | Reason                                                                  |
|-----------------------------|-------------------------------------------------------------------------|
| `audit_export_attempt`      | gRPC PERMISSION_DENIED (7) or UNAUTHENTICATED (16). Rotate the token.   |
| `audit_export_proof_failure`| Verifier rejected the server's response. Investigate immediately.       |
| `audit_export_rollback_suspected` | Server's `txId` regressed below our local value. Tampering signal.|
| `audit_export_decode_failure` | A server response, HTTP/2 frame or saved state failed to decode (likely a version mismatch); or the server returned a non-retryable gRPC status, recorded as `extra.grpc_status` (2, UNKNOWN, or 13, INTERNAL, can mean that the server restarted and no longer knows the token; 2 can also mean that a request exceeded the database's per-transaction entry limit); or a request could not be encoded within the wire budget; or the exporter could not be prepared (invalid configuration, endpoint, paths or ownership). The server's error message is never recorded. |

Halt-class failures stop the exporter; inference and the local audit chain
keep running, and records waiting for export stay in the in-memory reservoir
(subject to its drop-oldest overflow). To recover:

1. Investigate the cause from the halt record's verb, `code` and `extra`.
2. Fix it, then resume:
   - **Token rejected** (`audit_export_attempt` with gRPC 7 or 16, or
     `audit_export_decode_failure` with gRPC 2 or 13 after a restart of immudb):
     replace the token file (see "Rotating the token"). The exporter notices the
     new file within about a second, reconnects and keeps the records that were
     waiting; no restart is needed. A new token file starts one new attempt
     after any `audit_export_decode_failure`; if the cause was not the token,
     that attempt halts again, and if the reason is now a different one, a new
     `audit-export status:` line on stderr names it. A new token never clears a
     halt with `audit_export_proof_failure` or `audit_export_rollback_suspected`.
   - **Any other halt in the normal service:** stop the service, correct the
     setting as Root in the console (for an entry-limit halt,
     `audit-export config exporter.batch_size 500` or another value at or below
     the database's limit), leave the console and start the service again.
     **Stopping the service discards the records that were waiting for export.**
     They remain in the local audit log, but nothing sends them to immudb
     later. The console cannot take them over: it can only run while the
     service is stopped, and it starts with an empty reservoir. Restarting the
     service without a correction discards them too.
   - **Any other halt while the console itself is exporting:** make an accepted
     `audit-export config` write, normally the corrected setting. While halted,
     every accepted write rebuilds the exporter session: it re-reads the token
     and trust store, authenticates the saved state against the server again
     and resumes from the reservoir that this console process still holds.
3. If the server's history no longer extends the saved state, the rebuilt
   session halts again (`audit_export_rollback_suspected` when the server is
   behind it, `audit_export_proof_failure` when its proof does not verify).
   Treat that as tampering or a database swap, not as a stale cache.

There is no `audit-export reset` command.

## Rotating the token

1. Create a new token on the immudb side.
2. On the box, in Bash, create the replacement privately and then rename it
   into place. `umask 077` comes first, so the file is never readable by
   others and the loader accepts its mode:

   ```
   (
     set -e
     umask 077
     cd /data/audit_export
     rm -f immudb.token.new
     IFS= read -r -s -p 'new immudb token: ' audit_token
     printf '%s' "$audit_token" > immudb.token.new
     mv -f immudb.token.new immudb.token
   )
   ```

The token must be valid for the configured database. In immudb terms: `Login`,
then `UseDatabase`; the exporter sends the token as it is and selects no
database itself.

The exporter reads the token file only when it builds a session:

- when it starts;
- while it is halted because the token was refused or unusable, or with
  `audit_export_decode_failure`: it checks once per second whether the file was
  replaced, and reads it when it was;
- after an accepted `audit-export config` write that changes the connection,
  database, credentials or trust settings, or any accepted write while halted
  or still connecting for the first time.

A running session, including its reconnects, keeps the token it loaded. Replacing
the file while export works therefore changes nothing until the server refuses
the old token; the exporter then halts, finds the new file and resumes within
about a second.

Replacing the file writes no audit record. Token contents never enter the audit
log: no command reads or accepts them, and a `config_write` record for
`exporter.token_path` holds only the old and new path.

## Disabling the exporter

```toml
[exporter]
enabled = false
```

Applying this setting through the console detaches the tap, stops new dispatch,
and joins the worker. An already-issued operation may finish; a server that
keeps the connection busy without answering is cut off two minutes after the
request started, so the command can take that long. Remaining
in-memory export records are discarded; their durable local log is retained.
Change `buffer_bytes` only while disabled, then re-enable with the new capacity.

At normal disabled startup, one bounded TOML read is allowed to discover this
setting. No exporter queue, tap, worker, timer, host identity, token/state/trust
load, socket, or HTTP service record follows. Health-check mode bypasses even that read.

## Removing the feature entirely

Build the container or unikernel image without
`--features audit-export`. Zero exporter code is linked,
zero size delta versus a build that never knew the feature
existed. See design.md D10 for the two-layer opt-in
matrix.

## Local live checks

Three runners in `container/tests/scripts/` start their own pinned immudb
v1.11.0 server on a loopback port with throwaway keys, and never touch an
existing server or database (details in [the CI guide](audit-export-ci.md)):

- `run_immudb_lifecycle.sh`: export, live reconfiguration and restarts, plus
  the entry-limit checks (2,048 records as two 1,024-entry transactions; a
  1,025-entry request rejected with gRPC status 2), the HTTP service records
  and a server restart during export, which needs only a new token file.
- `run_immudb_soak.sh`: 10,000 records over five minutes with the upstream
  `immuclient audit-mode` auditor.
- `run_immudb_tamper.sh --authorized-disposable-fixture`: a deliberate
  one-bit tree corruption that must halt export.

On macOS, set `SMALLAIOS_SOAK_OPENSSL` to an OpenSSL 3 binary. The runners pass
`--user "$(id -u):$(id -g)"` to every container so they also work on rootful
Linux Docker.

## See also

- `openspec/changes/archive/2026-12-24-verifiable-audit-log-v1/` — full design + specs.
- `docs/audit-export-ci.md` — CI fixture-replay + nightly E2E flow.
- `audit-export/vendor/IMMUDB_SCHEMA_SHA` — pinned upstream commit.
