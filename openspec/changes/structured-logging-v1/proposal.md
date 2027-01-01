# One log record, common formats, and syslog over the network

> **Stage: planning.** No code yet. Most of it needs only a PC; one board visit is planned.

## Why

SmallAIOS writes log messages as free text, each place in its own way. An operator reads them on a serial cable, and test scripts search them for fixed phrases. No log collector can take them: there is no severity, no machine-readable field, no time and no way to send them.

The specifications already promise more than the code does. In the main specs three places require a message "to syslog" when an operator takes too long (`kernel-core` twice, `onnx-runtime` once). But nothing logs it, and normal inference does not even measure it. Two planned changes ask for syslog as well (`watchdog-lockstep-v1`, `deterministic-scheduling-v1`), and the contingency plan promises audit logs on a remote syslog server. The owner asked for syslog and other common formats.

The Ethernet work planned for 0.4.0 gives the bare board a network, so logs can leave it for the first time. The format, the limits and the rules on secrets should exist before that happens in an ad hoc way.

## What exists today

| Part | State |
|------|-------|
| Kernel and board code | About 830 console calls (counted by pattern on 2027-01-01, so approximate), 754 of them in `arch/aarch64`. Plain text with tags such as `[irq]`, `[gpu]`, `[fan]`. Lines are put together from several calls |
| Container | 76 `println!`/`eprintln!` calls. `SMALLAIOS_LOG_LEVEL` is parsed, but nothing reads the value |
| Operator time budgets | Checked only in `Session::run_with_profile`, which only tests call. `Session::run` and the CPU session for Granite measure nothing |
| `security::audit::syslog` | **An RFC 5424 writer already exists**, for audit entries only. Nothing outside its own tests calls it. It breaks the RFC in two ways (nine digits after the second where six are allowed, and the reserved number 0 as enterprise number), does not escape the operation text, and prints 1970 when the time is not known |
| `mgmt` | A log record for Zenoh (`ts, level, target, msg, fields`), with five levels. No running service fills or sends it |
| Audit log | Separate: a hash chain in `mgmt::audit`, stored as JSON lines, exported to immudb. Works in the container |

## What Changes

- **One record type** in a small new crate without dependencies: time since start, wall time if known, severity, facility, module, event name, message, and named fields. Messages are fixed texts in the source; everything variable is a field.
- **A ring of fixed size**, without heap use, that any core and any interrupt may write to without waiting. Every record that is lost is counted, with the reason.
- **Three renderers:** the readable serial text of today, syslog according to RFC 5424, and JSON lines. Text that comes from outside (a model, a file, the network) is escaped, so it cannot forge a record.
- **Time that may be unknown.** Until the clock is set, syslog gets `-` as the time (the "NILVALUE" of RFC 5424) together with the time since start. No invented date.
- **Sending:** syslog over UDP (RFC 5426) from the board and the container, on a trusted bench network only; syslog over TLS (RFC 5425 framing and port) from the container through our own `tls-client`.
- **Limits:** per event and for the network, with a count of what was held back.
- **Operator budgets that can be switched on.** Without a check in normal runs, the budget records would never appear. The container gets a switch; it is off by default, because the built-in limits end an inference that is too slow.
- **No secrets:** no prompts, answers, tokens, keys, passwords or personal data. Field names come from one reviewed list, and a test looks for planted secrets in every output.
- **Logging stays out of time-critical work.** A 100-character line takes about 9 ms on the serial port (calculated). On a Time-Sensitive Networking (TSN) port that is longer than a typical 1 ms window. In such a section nothing is printed, the heartbeat included, except for critical records and crashes; the rest follows later. Log frames never use a scheduled traffic class.
- **Small steps.** Serial lines that scripts read keep their exact text. Modules move over one at a time.
- **The audit log stays separate.** It never passes through this ring, and nothing here counts as audit evidence. The existing audit writer is corrected by using the shared code.

Not included: OTLP (stays with `telemetry-otel-export-v1`), Zenoh delivery (`zenoh-telemetry-transport-v1`), a log viewer on the console, storing logs on disk, keeping logs across a reset, receiving syslog, sending the audit log as syslog, and **TLS from the bare board**. The last needs a TCP client path in the interface layer, a random source, a trust store and set time on the board; it is proposed as a follow-up change (`design.md` D9).

## Capabilities

### New Capabilities
- `structured-logging`: the record, the ring, limits, loss counters, time-critical sections, what may never be logged, and the separation from the audit log.
- `log-output-formats`: serial text, RFC 5424 and JSON lines, unknown time, and escaping.
- `syslog-transport`: sending over UDP and TLS, its settings and limits, and what happens when the collector is away.

### Modified Capabilities
- `kernel-core`: "log to syslog" in "Per-Operator Time Budgets" becomes "emit a structured log record", because the kernel cannot promise that a network collector exists.
- `onnx-runtime`: the same in "Operator-Level Scheduler Integration", and the record is also required for the hard timeout. A new requirement says how budgets are switched on in normal runs.

**Not fully met after this change:** both requirements demand measuring and the record without any condition. With budgets off, which is the default, on the board, and on GPU paths, they stay unmet, as today. Both also name an error `OperatorTimeout` that does not exist in the code; the hard limit returns `SessionError::ExecutionFailed`, as `onnx-cpu-execution` demands. `onnx-cpu-execution` also says that nothing is measured unless asked for, so the main specs contradict each other. The owner decides (`design.md` D12).

## Dependencies

| Change | What this one needs | Without it |
|--------|---------------------|------------|
| `orin-ethernet-rtl8168-v1` (0.4.0, not merged) | The interface layer `net::netif` and its way of reading a settings file from the USB stick. It sends UDP for DHCP only, so a general UDP send path is added here | Board sending waits; everything else goes on |
| `net-time-sync-v1` (planned beside this one) | UTC time, whether it is synchronised, and its error bound | Every board record has `-` as its time, which is valid syslog |
| `watchdog-lockstep-v1`, `deterministic-scheduling-v1` (planned) | Nothing. Their specs say "to syslog" too. Task 7.1 changes that wording to a log record, so that it does not come back when they are archived. The first wants a record before the machine halts; a collector will usually not get it, so the console must come first | The old wording returns |
| `tsn-integration-v1` (proposal stage) | Nothing. It is a future user: its clock source, its time windows and its traffic classes are respected | No effect |
| `tls-client` (done) | The client that works today in audit export | – |

## Release

Proposed for **v0.5.0**; the owner decides. 0.4.0 is full, and board sending builds on the Ethernet code that arrives in it. If 0.5.0 gets too large, groups 1 to 4 of `tasks.md` are useful without the network part, which then moves to a change of its own.

## Impact

- **Code, later:** new crate `log` (package `smallaios-log`, Layer 0); `security` (audit writer uses the shared code), `onnx-rt` (budget check in normal runs, its records), `arch/aarch64`, `arch/riscv64`, `arch/x86_64`, `net` (UDP send path, lowest-priority queue class, parser of the log settings file), `container` (output format, level, sender), `mgmt` (conversion to its log record), `fuzz`, `formal/tla`, `ci/test-matrix.toml`, docs.
- **Scripts:** the boot and board test scripts and the CI workflow search the serial text. They must pass unchanged after every step.
- **Operators:** new settings `SMALLAIOS_LOG_FORMAT`, `SMALLAIOS_OPERATOR_BUDGETS`, `SMALLAIOS_SYSLOG`, `SMALLAIOS_SYSLOG_SIZE` and `SMALLAIOS_SYSLOG_CA`, a file `smallaios-log.txt` on the board's USB stick, and `SMALLAIOS_LOG_LEVEL` starts to work. Defaults keep today's output. Nothing is sent anywhere unless configured.
- **Size:** 128 KiB of memory for the ring (calculated), no new third-party crate.
