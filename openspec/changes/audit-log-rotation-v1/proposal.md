# Proposal

## Why

The container's `/data/audit/log.jsonl` grows without limit, and every enabled
start reads and verifies all of it. Disk use and start-up time therefore grow
for as long as a container runs. `mgmt-audit-log` already requires rotation; the
container runtime records its absence as a known limitation because a new file
must not break the hash chain or the record numbers used in immudb keys.

## What Changes

- Rotate the container's active log by size or age, keep a fixed number of older
  files, and enforce the total-disk failsafe.
- Start every rotated file with an `audit_log_rotated` record that carries the
  chain head and the record count forward. Start-up then verifies only the
  active file, and export keys never repeat.
- Make rotation safe against a crash at any step, and against a full disk: a
  rotation that cannot complete never loses a record or stops auditing.
- Store older files as plain `log.<n>.jsonl` instead of gzip (user decision,
  2026-12-24). SmallAIOS has no compressor, and the default limits already
  budget for uncompressed files.
- Correct the specified defaults to the values the code has always used: 16 MiB
  per file and 256 MiB in total, instead of 64 MiB and 512 MiB.
- Refuse to start when the active log is missing but older files exist, instead
  of silently starting a new chain at record 1.
- **BREAKING** (unreleased feature): a build without this change refuses a log
  that has been rotated, because the first record does not start from zero.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `mgmt-audit-log`: rotation defaults, plain archives, chain and numbering
  across files, crash safety, and removal of the container's known limitation.

## Impact

- `mgmt/src/audit/`: resume an empty ring from a verified starting point; pick
  the oldest archive by number instead of by file time; align defaults.
- `container/src/audit_export_runtime/`: rotation in the local log owner, one
  scheduled check in the exporter worker, an ownership lock that outlives each file.
- `docs/verifiable-audit-log.md`, `docs/audit-export-ci.md`, and the live
  lifecycle and soak runners.
- No new dependency. Builds without `audit-export`, and disabled exporters, are
  unaffected.
- Older files are deleted by count and size whether or not immudb received
  their records. Operators who need them longer must copy them off the volume.
