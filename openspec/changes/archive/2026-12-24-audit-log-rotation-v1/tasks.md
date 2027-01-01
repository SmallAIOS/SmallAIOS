# Tasks

## 1. Policy and ring support in `mgmt`

- [x] 1.1 Set `RotationPolicy::v1_defaults` to 16 MiB / 24 h / 8 / 256 MiB (D7). Verify: a test asserts equality with `AuditConfig::v1_defaults` and that the defaults pass `validate`
- [x] 1.2 Evict by archive number, rotate at 24 whole hours, and reduce `Storage` to queries (D6). Verify: tests for eviction in any listing order and for 23 and 24 hours
- [x] 1.3 Add a `Ring` operation that seeds an empty ring with a head and count (D1). Verify: tests for continuing count and chain, refusal on a non-empty ring, and refusal of a first record that does not match the seed
- [x] 1.4 Update the `audit/` module docs to plain archives. Verify: `git grep 'jsonl.gz' mgmt` is empty and `cargo test -p smallaios-mgmt` passes

## 2. Opening rotated logs

- [x] 2.1 Lock `log.lock` before reading any other name in the directory and hold it with the log (D5). Verify: a second open is refused while `log.jsonl` is absent and creates no file; the existing single-owner test still passes
- [x] 2.2 Resolve leftover rotation files by the table in D2. Verify: one test per row, including an invalid `.new` with archives present
- [x] 2.3 Seed the ring from a leading `audit_log_rotated` record and compare it with the last line of `log.1.jsonl` when that file exists. Verify: tests for restart numbering, archives moved away, mismatched archive, tampered count, and a rotation record that is not first in the file
- [x] 2.4 Show that start-up reads only the active file. Verify: a test with an unreadable `log.2.jsonl` opens successfully

## 3. Rotating

- [x] 3.1 Add the pending-rotation path to `DiskFlusher` and `local_audit::maintain` with the order in D2. Verify: a test rotates by size and by age, checks file names, modes (0600), contents and `keep_archives`, and walks the chain across all files
- [x] 3.2 Handle failures as in D3. Verify: inject a failure at every step; the previous records stay readable, the ring head and count match the disk, appends continue, and only a failed rename back latches the log
- [x] 3.3 Prove crash recovery. Verify: a test copies the directory after every step of a rotation, opens each copy, and checks that no durable record is lost, repeated or renumbered
- [x] 3.4 Apply the total-size failsafe at every check, including right after a rotation and after the first record of a new process. Verify: tests with oversized archives, and with no archives left to evict
- [x] 3.5 Skip age rotation when the file holds only its rotation record, and handle a clock that steps back. Verify: tests with an injected clock

## 4. Wiring

- [x] 4.1 Call `maintain` after the flush at the five append sites and once a minute from the exporter worker (D4). Verify: tests for an idle enabled exporter rotating by age, and for a failed rotation leaving the preceding append successful and logging one line
- [x] 4.2 Keep export correct across a rotation. Verify: a test rotates while a batch is unfinished and records are queued, and the repeated write has the same keys and values; 5.1 reads every key back from immudb
- [x] 4.3 Keep requests and disabled builds untouched. Verify: the allocation, runtime-off and feature-off checks pass unchanged, and a request completes while a rotation holds the ring lock

- [x] 4.4 Refuse token, state and trust-store paths in the log's directory (D8). Verify: tests for the check, for the console command, and for a start that leaves such a file untouched

## 5. Live evidence and documentation

- [x] 5.1 Add a live test, wired into `run_immudb_lifecycle.sh`, that rotates several times during export (small limits through a test-only policy), restarts the exporter, and reads every key back from immudb. Verify: the lifecycle runner passes locally and prints a `ROTATION_VERIFIED` line
- [x] 5.2 Rewrite the log section of `docs/verifiable-audit-log.md`: limits, file names, copying archives away, deletion before export, moved or missing files, downgrade. Update `docs/audit-export-ci.md`. Verify: the text matches the messages the code prints
- [x] 5.3 Run the full local set: `just test`, `just test-group audit-export`, `just clippy`, `just fmt-check`, the four runtime-off steps, and the lifecycle, soak and tamper runners. Verify: all pass; counts recorded here *(2026-12-24 at 01737e3, macOS arm64 with emulated linux/amd64 immudb v1.11.0: default group 6,978; audit-export group 1,201; four runtime-off steps, one test each; feature-off check; clippy and fmt clean. Lifecycle runner: six tests, `ROTATION_VERIFIED logins=500 rotations=3 local_records=588 exported=503 transactions=42 restarts=1`; the test limit was then lowered from 48 to 40 KiB for more rotations. Soak: 10,000 records, 282 batches, 312 s, 64 consistent upstream cycles. Tamper: passed. An independent review found seven gaps, all fixed before this run.)*
- [x] 5.4 After merge, run `audit-export-nightly.yml` on `develop`. Verify: green, with `ROTATION_VERIFIED` in its log; URL recorded here *(2026-12-24, develop 5dde2f2 (#282), hosted Linux: https://github.com/SmallAIOS/SmallAIOS/actions/runs/51625429867. `ROTATION_VERIFIED logins=500 rotations=4 local_records=569 exported=504 transactions=32 restarts=1`; the other lifecycle tests and the soak passed too.)*
