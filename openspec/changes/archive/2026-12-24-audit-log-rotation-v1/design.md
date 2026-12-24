# Design

## Context

See [proposal.md](proposal.md) for motivation. `mgmt/src/audit/rotation.rs` has a
policy engine (`evaluate`) with no storage behind it. The container owns the log
in `container/src/audit_export_runtime/local_audit.rs`: `DiskFlusher` writes one
line per call and cuts a failed write back; `open` takes an exclusive `flock` on
the file and replays it through `Ring::restore_record`, starting from a zero head
and count. Export keys contain the record's number (audit design D19), so
numbers must never restart. Production code appends in five places (`events.rs`,
`http_audit.rs`, and three in `management.rs`), each followed by a flush.

## Goals / Non-Goals

**Goals:**
- Start-up work bounded by one file, not by the history.
- One owner of rotation, behind the existing ring lock. Requests never touch it.
- Recovery that follows from which files exist, with no separate state file.

**Non-Goals:**
- Reading `audit.*` from `mgmt/policy.toml` in the container. No container code
  loads that file today; the built-in defaults apply.
- Compression, and a verifier tool for archives.
- Holding back deletion until immudb has the records. The failsafe has to win,
  and records can be excluded from export on purpose.
- The kernel's own log writer and signed checkpoints.

## Decisions

### D1. The rotation record is the starting point
The new file's first line is a normal chained record that states the count before
it. Its `prev_hash` is the old head. `mgmt` gains one operation that seeds an
*empty* ring with a head and count; `open` uses it only when the first record is
`audit_log_rotated`, then restores that record normally, so its hash is still
checked. `previous_records` must be at least 1. If `log.1.jsonl` is present, its
last record must match; only the end of that file is read. A rotation record
anywhere but on the first line is refused.

*Alternatives:* a side file with head and count (a second file to keep
consistent across crashes); a non-record header line (breaks every JSONL reader
and is outside the chain).

*Trust:* the first record vouches for itself, as the zero start did before.
Someone who can rewrite the directory can rebuild the chain either way. The
exported copy in immudb is what detects that.

### D2. Switch-over order
Everything runs under the ring lock, after a flushed group of records:

1. Delete a leftover `log.jsonl.new`, then create it (0600) and lock it.
2. Append `audit_log_rotated` through the ring. While a rotation is pending the
   flusher sends that line to the new file and syncs it.
3. Shift archives from the highest number down, dropping any beyond
   `keep_archives`; sync the directory.
4. Rename `log.jsonl` to `log.1.jsonl`; sync the directory.
5. Rename `log.jsonl.new` to `log.jsonl`; sync the directory.
6. The flusher switches to the new file. Only now does the write return
   success, so the ring commits the record and offers it for export.
7. Apply the size failsafe.

| On disk at start | Meaning | Action |
|---|---|---|
| `log.jsonl` and `.new` | stopped in steps 1–3 | delete `.new`, continue with `log.jsonl` |
| no `log.jsonl`, valid `.new` | stopped between 4 and 5 | finish step 5 |
| no `log.jsonl`, no valid `.new`, archives exist | not a crash state | refuse |
| none | first start | create |

"Valid" means that its first record is a rotation record that continues
`log.1.jsonl`. A gap in archive numbers after step 3 is harmless; only an
unbroken run from 1 is shifted. The
directory syncs between renames stop a later rename from becoming durable first.

*Alternative:* hard-link the old file so `log.jsonl` always exists. The log's
safety checks refuse files with more than one link, and the crash states are no
simpler.

### D3. Failure handling
A failure in steps 1–3 deletes the new file and keeps the old one. So does a
failed step 4, but only if `log.jsonl` is still the same file: a network
filesystem can report an error for a rename it carried out. Archives are listed
again before each shift, because a rename replaces its target. If step 4
succeeded and step 5 failed, rename back and sync the directory. If either of
those fails, set the existing `torn` latch: the old handle now points at an archive, so nothing more may be
written. The ring has not committed the rotation record in any of these cases. A failure
of the last directory sync is ignored: a restart would find the state between
steps 4 and 5 and complete it.
The caller treats a failed rotation as "try again in 10 minutes", prints one
line per distinct failure, and does not report the finished append as failed.

### D4. When it runs
One function, `local_audit::maintain(ring, now)`, checks the policy and rotates.
The five append sites call it after their flush. The exporter worker calls it
once a minute, which covers age with no traffic. A disabled exporter has no
worker, so a console-only log is checked when it is written.

The age counts from the timestamp of the file's first record, so it survives
restarts and copying. If the clock steps back, the age is zero and the size
limit still applies.

### D5. Ownership lock in its own file
The current lock belongs to the log file, and step 5 replaces that file. `open`
locks `/data/audit/log.lock` (0600, empty, never removed) before looking at any
other name, and holds it for the life of the log. It still locks the active
file, and a new file before it becomes visible, which keeps an older build out
except between the two renames of a rotation, when `log.jsonl` does not exist
and such a build would create one. Recovery therefore checks that an existing
`log.jsonl` continues `log.1.jsonl` before it deletes `log.jsonl.new`, and
refuses otherwise. The guide says not to run two versions on one volume.

*Alternative:* lock the directory itself. An exclusive lock on NFS needs a
descriptor open for writing, which a directory cannot give, so volumes that work
today would be refused.

### D6. Policy engine
`rotation::evaluate` picks the oldest archive by file time, which copying or a
clock change can reorder. `ArchiveEntry` gets the archive number, and the
highest is the oldest. It also rotates only after *more than* 24 whole hours,
which means at 25; it will rotate at 24. `Storage` keeps only the queries that
`evaluate` uses: moving files needs the ring, so that is up to the log's owner.
Nothing outside `mgmt` uses these types.

### D7. Defaults follow the code
`AuditConfig` and its validation use 16 MiB × (8 + 1) ≤ 256 MiB.
`RotationPolicy::v1_defaults` and the spec say 64 and 512 MiB, which gives 576
MiB and breaks that same rule. The smaller values also bound start-up better, so
`RotationPolicy` is changed to match and a test keeps the two equal.

### D8. The log's directory is reserved
Rotation deletes and renames files by fixed names, and a configuration could
name one of them as its token, state or trust file. Any such path in
`/data/audit` is refused: before the log is opened, and when a console command
would set it.

## Risks / Trade-offs

- [Renames and syncs run under the ring lock] → Appends wait, requests do not:
  they only touch counters. At most ten renames and four syncs, about once a day.
- [Records deleted before export, for example in a long immudb outage] → With
  the defaults 144 MiB of history remains. The guide says so.
- [The old spec said the writer never blocks on "no space"] → Dropped: other
  data can fill the volume. What is promised instead is bounded use by this log
  and no loss of the active file when a rotation cannot get space.
- [Downgrade] → An older build refuses a rotated log at start. The feature is
  unreleased; the guide names the limit.
- [An existing log above 256 MiB would be archived and evicted at once] → Only
  pre-release volumes can have one. The guide says to copy it away first.
- [Extra record per rotation in immudb] → One a day, and it lets an auditor see
  that a file boundary was intended.

## Migration Plan

No migration step. An existing log starts from zero, opens as before, and
rotates at its first check over a limit. Rollback after a rotation needs the
rotated files moved away, which starts a new chain; the exporter then needs a
new immudb database, because record numbers would repeat.
