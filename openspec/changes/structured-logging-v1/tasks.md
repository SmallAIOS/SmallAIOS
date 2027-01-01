# Tasks

Nothing starts before the owner has said "apply". Groups 1 to 4 need no network and no board. The tasks marked **[board]** need the Orin NX with someone present from power-on to power-off; nothing in them writes to storage on the board. Each group is one pull request and leaves a working system behind.

"The log readers" are the scripts that search the serial text: `check-aarch64-irq-boot.sh`, `check-riscv-boot.sh`, `qemu-boot-inference-test.sh`, `test-aavmf-boot.sh`, `test-boot-screen.sh`, `test-llm.sh`, `test-model-files.sh`, `test-orin-cooling.sh`, `test-orin-gpu.sh`, and the checks in `ci.yml`.

## 1. Record, ring and formats

- [ ] 1.1 Add the crate `log` (`smallaios-log`, Layer 0, `no_std`, no dependencies) to the workspace, `ci/test-matrix.toml`, the layer table in `docs/architecture.md` and the crate table in `README.md`; verify `just test-matrix`, `scripts/check_docs_counts.py` and `scripts/check-cycles.sh` pass
- [ ] 1.2 Add severity, facility, the field name list, the value types and the event description, with the compile-time check that a template names only given fields; verify with tests, and with a compile-fail test for a wrong name and for a `Display` value
- [ ] 1.3 Write the ring as in `design.md` D3; verify with host tests (overflow, two readers of different speed, a writer interrupted for a whole round, four writing threads) and run these under Miri
- [ ] 1.4 Add the TLA+ model of writers, interrupting writer and reader to `formal/tla` and the CI list; verify it passes, and fails when the reader's second look at the number is removed
- [ ] 1.5 Add the limit per event, the `log.suppressed` and `log.stats` records and the counters by reason; verify with a test clock: flood, recovery, `crit` during a flood, no more than one `log.stats` a minute
- [ ] 1.6 Add the time interface (uptime source, wall time with quality, `time.set`) with "not known" as the initial state; verify with tests for unknown, synchronised, lost and jumping time
- [ ] 1.7 Write the text and JSON renderers with the escaping of D8; verify with tests for every row of its table, for numbers above 2^53 and for shortening
- [ ] 1.8 Write the RFC 5424 renderer; verify against example messages written out by hand from the RFC, with a grammar check in the tests, and at the size limits 480 and 1,180
- [ ] 1.9 Add a fuzz target that puts arbitrary text through all three renderers and reads it back with a syslog and a JSON parser that share no code with them; verify it runs in the `Fuzz Testing` job, finds an escape removed on purpose in a scratch build, and finds nothing in a 10-minute local run
- [ ] 1.10 Add a script that fails on event names used twice and when the number of direct console calls in a directory rises; verify with its own tests and run it in CI
- [ ] 1.11 Write `docs/logging.md`: how to log, severities with examples, what must never be logged, the formats; verify it is in the docs index and the docs build has no warnings

## 2. First users without visible output

- [ ] 2.1 Make `security::audit::syslog` use the shared time and escaping code: at most six digits, `-` when the time is not known, no enterprise number 0, operation text escaped; verify with tests for each of the four, and that the facility is still `local4`
- [ ] 2.2 Emit `onnx.budget_exceeded` and `onnx.operator_timeout` in `record_budget_measurement`; verify with tests at just below, at and above each limit, and with an operator name that contains a line break
- [ ] 2.3 Verify that the audit log and the log ring do not touch: overflow the log ring while audit records are written, then check the audit chain; verify the test fails when audit records are counted against the log ring in a scratch build

## 3. Container

- [ ] 3.1 Add the output thread, text by default, and move the messages of `main.rs`, `model_manager.rs` and the audit hooks to records; verify a byte comparison of the start-up output before and after, and that `container/tests/honest_service.rs` passes unchanged
- [ ] 3.2 Add `SMALLAIOS_LOG_FORMAT` and make `SMALLAIOS_LOG_LEVEL` work, refusing unknown values; verify by running the binary with each value, and that with `json` every line of standard output parses
- [ ] 3.3 Replace complete paths in messages by the last component; verify with a model directory whose path holds a marker. This changes some lines on purpose; list them in the pull request
- [ ] 3.4 Show the loss counters on the metrics page; verify with a test that forces each kind of loss
- [ ] 3.5 Add the test with planted markers from `design.md` D10 (prompt, answer, token, password, key file, path) over all formats at level `debug`; verify it fails when a prompt is logged on purpose in a scratch build
- [ ] 3.6 Add the conversion to `mgmt`'s log record; verify the level table with tests, and that a record without known time is refused and counted
- [ ] 3.7 Describe the settings in `docs/logging.md` and `CLAUDE.md`; verify the documented commands by running them

## 4. Board and other processors

- [ ] 4.1 Add a test that holds today's text of every line the log readers look for; verify it covers each pattern in those scripts
- [ ] 4.2 Connect the ring to the consoles of AArch64, RISC-V and x86 with the uptime source of each; verify records written before the heap exists and from the timer interrupt appear in QEMU
- [ ] 4.3 Add the quiet section and the printing afterwards in the idle loop and between operators; verify in QEMU that no byte leaves within the section, that order is kept, and that a `crit` record is printed at once
- [ ] 4.4 Move tick, temperature, fan, power and boot messages; only one heartbeat in 60 enters the ring; verify byte-equal lines and run all log readers
- [ ] 4.5 Add a record after the direct console report in the panic and exception paths; verify with the deliberate-fault builds, including a fault in the middle of writing a record
- [ ] 4.6 Move the model and GPU messages, with "already shown" for steps that may hang; verify byte-equal lines, no line printed twice, and run all log readers
- [ ] 4.7 Move the RISC-V and x86 messages; verify `check-riscv-boot.sh` and the x86 kernel build
- [ ] 4.8 Measure the size of the kernel images before and after and the time of one log call in QEMU and on the host; verify the numbers are in `docs/logging.md` and the image size check passes
- [ ] 4.9 **[board]** Run the normal Granite image with the migrated messages, on a visit that is planned for another reason if possible; verify the log readers accept the serial log, heartbeats have no gap, and the token rate is within the spread of earlier runs

## 5. Syslog over UDP

- [ ] 5.1 Write the sender (read position, limit per second, `sequenceId`, counters) against a small "send one datagram" interface; verify with host tests: link down, send failure, flood, no record about a failed send
- [ ] 5.2 Connect it in the container with `SMALLAIOS_SYSLOG=udp://…` and the address rules; verify tests for public, private, loopback, broadcast and multicast addresses, and that without the setting no socket is opened
- [ ] 5.3 Add a test with an unmodified rsyslog in a container, pinned by digest; verify severity, event name, sequence number, unknown time and a forged field arrive as sent, and run it in CI
- [ ] 5.4 After `orin-ethernet-rtl8168-v1` is merged: read its interface layer again, correct `design.md` D9 where it changed, and add a UDP send path with its own lowest queue class of at most 8 buffers; verify with host tests that ping and TCP still get through during a flood of log records
- [ ] 5.5 Make the queue class refuse a port whose gate schedule marks no best-effort class, behind a small interface that `tsn-integration-v1` can fill; verify with a test double for both cases, and add a note to `tsn-integration-v1` that names this rule
- [ ] 5.6 Add `log-host`, `log-port`, `log-name` and `log-level` to the network file; verify the parser with good, unknown, repeated and oversized input, a collector outside the own network, and that no complete address is printed
- [ ] 5.7 Connect the sender to the network poll, at most 8 messages a call; verify in the QEMU network job that the runner's collector receives the boot records, and that the boot continues when there is no collector
- [ ] 5.8 After `net-time-sync-v1` offers a clock: connect it; verify in QEMU that early records have `-`, a `time.set` record follows, and later ones have UTC with the reported quality. If that change is not done, leave this task open and say so in the pull request
- [ ] 5.9 Document the setup of a collector and its limits in `docs/logging.md` and the board guide; verify the text states before the steps that UDP can be read and forged and belongs on a bench network
- [ ] 5.10 **[board]** Send to a collector on the same link for 30 minutes while Granite answers, and pull the cable once for a minute; verify no heartbeat gap, temperature readings on schedule, every gap in `sequenceId` explained by the counters, and the token rate with and without sending written down

## 6. Syslog over TLS from the container

- [ ] 6.1 Write the framing with the message length and the connection loop with growing pauses over an in-memory stream; verify tests for a partial write, a collector that stops reading, a close by the peer, and `close_notify` at the end
- [ ] 6.2 Connect `tls-client` with `SMALLAIOS_SYSLOG=tls://…` and `SMALLAIOS_SYSLOG_CA`; verify that an expired certificate, a wrong name and an unknown issuer each send nothing, are reported once locally, and never lead to UDP
- [ ] 6.3 Extend the rsyslog test of 5.3 by TLS 1.3; verify all records arrive once and in order, and that sending resumes after a restart of the collector
- [ ] 6.4 Run the HTTP service under load with a collector that accepts and never reads; verify response times stay within the spread of a run without a collector
- [ ] 6.5 Document the TLS setup and say what is missing for full RFC 5425 conformance (TLS 1.2, client certificates); verify the documented commands by running them

## 7. Completion

- [ ] 7.1 Add notes to the neighbours: `telemetry-otel-export-v1` (log records exist, the audit-only rule stays), `zenoh-telemetry-transport-v1` (the conversion of 3.6), `console-monitor-v1` (the ring can feed a log view); verify each note names this change
- [ ] 7.2 If the owner wants TLS from the board, write the proposal `board-syslog-tls-v1` with the missing parts from `design.md` D9; verify it validates. Otherwise record the decision here
- [ ] 7.3 Run formatting, lints, `just test-all` and all QEMU boots; verify all pass and that, without the new settings, a capture of the container's traffic shows no log message
- [ ] 7.4 Search the whole diff for addresses outside the documentation ranges, host names, user names and home paths; verify the search finds a planted sample and nothing in the diff
- [ ] 7.5 Run `openspec validate structured-logging-v1 --strict`; verify it reports valid
