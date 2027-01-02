# Design

## Context

See `proposal.md` for why and for what exists. Facts that shape the design:

| Fact | Source |
|------|--------|
| A byte takes about 87 µs on the board's serial port. 100 characters take about 8.7 ms | comment in `tegra234_uart.rs`; the second number is calculated |
| Serial output is written in the caller, at once. That is what makes a hang findable: the last line names the step | `arch/aarch64/src/tick.rs`, `gpu_test.rs` |
| Scripts match exact text, for example `[tick] heartbeat 1 ticks=...`, `[exc] FATAL`, `[onnx] CPU inference OK` | `scripts/check-aarch64-irq-boot.sh` and the other readers listed in task 4.1, `ci.yml` |
| A model's answer already goes to the serial port with control characters replaced, and `scripts/test-llm.sh` already tries to forge a `[tick]` line | `uart::answer` |
| `security` depends on no other crate; `kernel` depends on `security`; almost everything depends on `kernel` | `Cargo.toml` files |
| **Operator budgets are not checked in normal runs.** The check (`record_budget_measurement`) runs only under `Session::run_with_profile`, which only tests call. `Session::run` passes no profile and a clock that always says 0. `SessionConfig::enable_profiling` is read nowhere outside tests. The check logs nothing | `onnx-rt/src/executor.rs`, `session.rs` |
| The CPU session for Granite, in the container and on the board, walks its graph itself and has no budget check. Nor have the hybrid CUDA path, the Metal path and `If`/`Loop`/`Scan` | `onnx-rt/src/model_loader/cpu_decoder.rs`, `executor_hybrid.rs`, `executor.rs` |
| The heartbeat line has 7 values, and 11 on the Orin. Turns per minute appear only when known, the cooling part only on boards that have one, and the temperature may be a reason such as `unknown:timeout` | `arch/aarch64/src/tick.rs`, `heat.rs`, `contained.rs` |
| The Ethernet branch has a transmit queue with classes (`Echo`, `Tcp`, `Control`), a private function that sends UDP for DHCP only, and a network file `smallaios-net.txt` of at most 1 KiB. That file is refused as a whole at the first unknown key or bad value; the board then uses DHCP | branch `change/orin-ethernet-v1`, read on 2027-01-01, not merged |
| `tls-client` speaks TLS 1.3 only. Its blocking stream needs `std`; client certificates are a stub | `tls-client/src` |

Rules taken from the standards (read on 2027-01-01):

| Rule | Source |
|------|--------|
| At most six digits after the second. `-` if the system cannot obtain the time | RFC 5424, 6.2.3 |
| `"`, `\` and `]` in a field value must be escaped. Control characters are allowed but risky | RFC 5424, 6.3.3 and 8.2 |
| An own block of fields is named `name@<number>` with a number registered at IANA. 32473 is only for documents | RFC 5424, 6.3.2 and 7.2.2 |
| Every receiver takes 480 bytes, and should take 2,048 | RFC 5424, 6.1 |
| A message text (MSG) in UTF-8 must start with the byte order mark EF BB BF | RFC 5424, 6.4 |
| `sequenceId` starts at 1 and goes back to 1 after 2147483647 | RFC 5424, 7.3.1 |
| Over UDP: one message per datagram, port 514, 480 bytes (IPv4) or 1,180 bytes (IPv6) when the path is not known. Plain UDP only on managed networks | RFC 5426, 3 and 4.3 |
| Over TLS: port 6514, each message preceded by its length, `close_notify` at the end | RFC 5425, 4 |
| TLS 1.2 stays mandatory for a conforming implementation; TLS 1.3 is preferred; no early data | RFC 9662, 4 and 6 |

## Goals / Non-Goals

**Goals:**

- One way to log, usable from early boot, interrupts, every core and the container.
- A missing, slow or hostile collector never slows or stops the kernel.
- A reader of the log can tell what is missing.

**Non-Goals:**

- Guaranteed delivery. Who needs that uses the audit log.
- Replacing counters and metrics. What happens a thousand times a second is counted, not logged.
- Structured output for programs people run by hand (`model`, `--health-check`, the management console). That is their user interface, not a log.

## Decisions

### D1. A new crate at the bottom

`smallaios-log`, Layer 0, `no_std`, no dependencies, no `alloc`. It holds the record, the ring, the limits and the renderers. It must lie below `security`, whose audit writer shall use the same timestamp and escaping code.

*Rejected:* a module in `kernel` (`security` could not use it without a cycle); the `log` or `tracing` crates (free text formatting lets anything into a message; an extra dependency to audit); growing `mgmt`'s `LogRecord` (it needs a heap, and `mgmt` is Layer 1).

### D2. The record

| Part | Content |
|------|---------|
| sequence | counts every record since start, from 1 |
| uptime | microseconds since start, from the monotonic counter |
| wall time | UTC and its quality at the moment of writing, or "not known" |
| severity | the eight of RFC 5424 |
| event | fixed description in the source: name (`tick.armed`, at most 32 characters, becomes the MSGID), module, facility, message template (ASCII, at most 200 bytes) |
| fields | at most 8: a name from the reviewed list and a typed value; at most 320 bytes of outside text in all |

A call names the event and its fields:

```rust
log!(Info, TICK_ARMED, hz = freq, tick_hz = 1000);
// template: "4/5 virtual timer ... armed: counter {hz} Hz, tick {tick_hz} Hz"
```

Value types: whole numbers, hexadecimal numbers, decimals with fixed digits, booleans, fixed texts from the source, and `Untrusted` text. There is no way to pass a `Display` or `Debug` value. That keeps the heap out, and it stops a whole structure with a secret in it from being logged by accident.

**Too much outside text.** Each `Untrusted` text is first cut to 128 bytes, counted after invalid bytes were replaced. Then the texts take their share of the 320 bytes in the order of the call: a text that no longer fits is cut to what is left, which may be nothing. Every cut is on a character boundary. Field names, numbers and fixed texts are always kept. The record is marked as shortened and counted once. So the caller puts the most important text first.

**Values that may be missing.** A field may be given as "not known"; then it is left out. This is allowed only for fields that the template does not name.

**Lines with more than 8 values** are not forced into a record. Task 4.1 finds them; each becomes two records or stays a direct line (D4).

Every `{name}` in a template must be one of the fields; this is checked when compiling. Event names must be unique; a script checks that.

Facility: `kern` (0) for the kernel, `daemon` (3) for the container. The audit writer keeps `local4` (20), so a collector can tell them apart.

### D3. The ring

256 places of 512 bytes, 128 KiB, statically reserved. The oldest record is overwritten.

One place (calculated): 48 bytes for state, times, event and flags, 8 fields of 16 bytes (name, type, length, value or pointer to a fixed text), 320 bytes for outside text. That is 496; 16 are spare. A check when compiling holds the sum.

- **Claim.** A writer takes the next number N with one atomic step. It then reads the state of its place, which holds a record number and a "being written" mark. Only if the place is not being written *and* its number is lower than N does the writer set it to "N, being written", with one compare-and-swap. In every other case, also when the swap fails, it drops its record and counts it. It never tries again, so it never waits or loops.
- **Why the number is compared.** A writer may be interrupted after taking N and before the claim. If a whole round passes meanwhile, the place holds the complete record N+256. The late writer must not overwrite it with the older one.
- **Finish.** The writer stores the words and then sets the state to "N, complete". If it is interrupted here for a whole round, the newer record finds the place being written and is dropped and counted.
- **Read.** A reader copies a record and then checks that the state has not changed. A reader that was overtaken knows from the numbers how many it missed.
- **Holes.** A dropped record leaves its number unused, and the reader must not wait for it for ever. If the next number is missing although later ones are complete, the reader waits until its next call. If it is still missing then, the reader passes over it and counts it as not delivered. A record completed after that is not delivered to this output.
- Each output has its own read position. A slow network sender does not hold back serial text.
- The words are atomics, so a record that is read while being written is discarded, never undefined behaviour. Stored pointers lead only to static event descriptions and fixed texts; turning them back is the only `unsafe` code.

A TLA+ model covers writers, an interrupting writer, a writer that resumes after a whole round, and a reader that meets a hole. It joins the others in CI.

*Rejected:* a lock (an interrupt could wait for the code it interrupted); dropping new records when full (after a long time without a network the newest matter most); `security`'s `AuditRingBuffer` (needs exclusive access to write, and has its own entry type).

### D4. Serial text stays as it is

The text output writes at once, in the caller, as today. Each module has its exact prefix (`[irq]  `, `[tick] `), and the template carries the exact words, so migrated lines do not change by a byte.

- **Steps that may hang** print their name before they start and the result after. These lines keep writing directly to the console. The record follows when the result is known and is marked "already shown", so it is not printed twice.
- **The heartbeat** stays a direct line, written by today's code. It has up to 11 values and parts that come and go, which neither 8 fields nor a fixed template can hold. Once a minute, two records follow, marked "already shown": `tick.status` (beat, ticks, irqs, early, spurious, unexpected) and, on a board with cooling, `cooling.status` (temp_c, or temp_unknown with the reason; fan, rotation, rpm if known, work). One pair a second would fill the ring in about two minutes (calculated).
- **Fatal errors** write to the console first, without using the ring, then add a record if that is still possible. After a fatal error the machine stops or powers off, so **a collector will usually not get that record**. Keeping the last records across a reset would be a separate change.
- **A model's answer** on the serial port stays console output. It never becomes a record.

### D5. Time-critical sections, and TSN

TSN is a set of Ethernet standards that give certain frames a fixed time window. `tsn-integration-v1` plans it for SmallAIOS as a controller in a plant or vehicle. Logging meets it in four places:

1. **Processor time.** One serial line of 100 characters takes longer than the 1 ms window in that plan's example. So code can open a *quiet section* on its core; the rules are below. It is also useful without TSN, for measuring and for interrupts.
2. **The wire.** Log frames are always best effort. They get the lowest class of the transmit queue. On a port with a gate schedule they may only use a class that the schedule marks as best effort; if it names none, network logging stays off on that port. If frames carry a VLAN tag, its priority is that class's.
3. **Repeated warnings.** That plan logs every missed deadline. At its 5 ms cycle, a system that always misses would log 200 times a second (calculated). The limit in D6 turns that into 20 lines and a count.
4. **Time.** TSN's clock (gPTP) counts in TAI, which has been 37 s ahead of UTC since 2017 (the number can change), and can be accurate to less than a microsecond. Logs take UTC from `net-time-sync-v1` only, and never a raw gPTP value. Syslog cannot show less than a microsecond, so finer comparisons belong into TSN's own counters.

**In a quiet section, its core writes nothing to the serial port,** with one exception in the last row:

| Output | Within the section | After it |
|--------|--------------------|----------|
| record below `crit` | ring only | the text is printed, in order |
| heartbeat that falls due | not printed, stays due | one line at once, with the numbers of that moment. If several seconds passed, only the newest is printed; today's code does the same when it is called late |
| name of a step that may hang | not printed; the name goes to the ring | printed with the other records. Such a step does not belong in a quiet section: if it hangs, its name is not on the cable |
| a model's answer | withheld and counted, never put in the ring | one line says how many bytes were withheld. The caller writes answers between sections, so this shows a programming error |
| record of `crit` or above, panic, exception | written at once: the window no longer matters | – |

The printing afterwards is done by the idle loop and between operators, one line per turn. A later record waits in the ring behind the earlier ones, so order is kept and no caller prints the backlog. A full ring would take about 2.3 s of serial time (calculated, 100 characters a line). Sections are meant to last milliseconds. One of more than a second delays a heartbeat noticeably and is reported afterwards as `log.quiet_long`.

On today's bench none of this is active. The board's network socket is served by a Realtek chip on the module, not by the Tegra's own Ethernet unit (finding of the Ethernet change), and no gate schedule exists for it. The cost of preparing is the quiet section and one queue class.

### D6. Limits and loss

| Limit | Default | Applies to |
|-------|---------|------------|
| per event | 20 a second, burst 50 | ring and serial text |
| network | 100 messages a second, burst 200 | each sender |
| UDP message size, container | 480 bytes (IPv4), 1,180 bytes (IPv6) | can be set from 480 to 1,180 |
| UDP message size, board | 1,180 bytes | can be set from 480 to 1,180 |

The sizes follow RFC 5426, 3.2. The container may send through routers and tunnels whose packet size it does not know, so it takes the RFC's safe values. The board sends only on its own link, whose packet size is known (1,500 bytes). There a receiver need only *accept* 480 bytes over IPv4; the bench collector must take 1,180, and the guide says so. **No fragments:** IPv4 messages carry the don't-fragment flag. The board's IPv4 output sets it already; the container sets it on its socket. If the packet is then too large for the first link, the send fails and is counted. Over IPv6 routers never fragment, and 1,180 bytes fit its smallest packet size of 1,280.

The rate limits are chosen, not measured. 100 messages of 1,180 bytes a second are about 1 Mbit/s with all headers (calculated), 0.1 % of a gigabit link.

`crit` and above are not limited per event. When an event is let through again, a `log.suppressed` record says how many were held back. An event that prints more than 50 lines in a burst today gets a higher limit at its description, so that no line vanishes through migration.

Counted separately: not delivered because overwritten or missing (per output), dropped because the place was busy or already newer, held back by a limit, shortened, failed to send. Changed counters are logged at most once a minute as `log.stats`; the container also shows them on its metrics page.

**The log path never logs about itself per message.** A failed send only raises a counter. Otherwise a broken network would create the very traffic that fails.

### D7. Formats

**Text:** as D4. Fields not named in the template follow as ` name=value`.

**RFC 5424:**

```text
<6>1 2027-04-01T09:30:00.123456Z orin-1 smallaios - tick.armed [meta sequenceId="17" sysUpTime="102"][timeQuality tzKnown="0" isSynced="1"] 4/5 virtual timer ... armed: ...
<6>1 - - smallaios - tick.armed [meta sequenceId="17" sysUpTime="102"][timeQuality tzKnown="0" isSynced="0"] 4/5 virtual timer ... armed: ...
```

- The second line is a boot without known time. `sysUpTime` counts hundredths of a second, as the RFC says; it starts again at 0 after 2^32 of them, about 497 days (calculated).
- **The message text is plain ASCII.** RFC 5424 demands a byte order mark before a UTF-8 text. Templates are ASCII, and outside text in the message has every other character escaped, such as `\u{e9}`. So there is no mark to write, and none that a collector could store as part of the text. The price: names in other scripts are hard to read in syslog; JSON shows them as they are. In a field block (below), where the RFC wants UTF-8 without a mark, they stay as they are.
- **Wall time is fixed when the record is made.** Records from before the clock was set keep `-`. When the clock is set or jumps, a `time.set` record gives uptime and UTC together, so a reader can work out the earlier times. *Rejected:* working them out on the board; the same record would then look different in two outputs, and a wrong first time would spread backwards.
- `isSynced` and `syncAccuracy` say only what `net-time-sync-v1` reports. Of its states, only `Synchronised` gives `1`; `Holdover` and `Disputed` give `0`. Without a known bound, no accuracy is given.
- `sequenceId` is counted per sender and starts at 1, as the RFC demands. After 2147483647 comes 1 again. Any other gap at the collector is a lost message.
- Host name: the configured name, at most 63 characters, or `-`. Never an address or a hardware address.
- **Own fields need an enterprise number.** Until the project has one, no own block is written; the fields stand in the message as `name=value`. Once a number exists, a block `[smallaios@<number> …]` is added. The number 0 in the audit writer goes away at the same time.

**JSON lines:** one object per line with `time` (RFC 3339 text or `null`), `uptime_us`, `seq`, `severity`, `level`, `facility`, `target`, `event`, `msg`, `fields`. `level`, `target`, `msg` and `fields` have the names already used by `mgmt-zenoh-telemetry`. Numbers above 2^53 are written as text, because many JSON readers round them.

`mgmt`'s record gets one conversion function from ours, so that the later Zenoh sender needs no second scale: `emerg` to `err` become `error`, `warning` becomes `warn`, `notice` and `info` become `info`. Its time is a plain number that cannot say "not known", so records without wall time are refused and counted there.

### D8. Text from outside

Outside text is never part of a template, only a field. Each output escapes for itself:

| Characters | Text and syslog | JSON |
|------------|-----------------|------|
| line breaks, other control characters, the control range 0x80–0x9F | `\u{1b}` | `\u001b` |
| direction marks, line and paragraph separators, byte order mark | `\u{202e}` | `\u202e` |
| `"` and `\` | `\"`, `\\` | `\"`, `\\` |
| invalid UTF-8 | replaced by U+FFFD when stored | same |
| other characters outside ASCII | text: as they are; syslog message: `\u{e9}`; syslog field block: as they are | as they are |

Outside text is always in quotation marks, so `model="x [tick] heartbeat"` cannot pass for a heartbeat, neither for a person nor for a script that looks at the beginning of a line. In a syslog field block, `"`, `\` and `]` are escaped once more as the RFC demands. A message that gets too long is marked and loses whole values from the end: first fields that the template does not name, then values within the template, shown as `?`. It is never cut in the middle of an escape. This always ends within 480 bytes (calculated): at most 262 for everything before the text, 200 for the template, 12 for the mark ` (shortened)`.

A fuzz target feeds arbitrary text through all three renderers and reads the result with independent parsers.

### D9. Sending

**UDP.** Off unless a collector is configured. The container reads `SMALLAIOS_SYSLOG=udp://192.0.2.10:514` and, for another message size, `SMALLAIOS_SYSLOG_SIZE`. Only a literal address is accepted. The board sends only to an address on its own link, not through a router. The container accepts only loopback, private and link-local addresses. That does not make the network trusted, but it stops the plain text from being sent across the internet by a typing mistake.

**The board's settings have their own file** on the USB stick, `smallaios-log.txt`, with `collector`, `port` (default 514), `name`, `level` and `size`. It is read before the handover, like the network file, and follows its rules: at most 1 KiB, `key=value`, refused as a whole at the first mistake. Then the line number and the reason are printed, nothing is sent, and the boot goes on. *Rejected:* keys in `smallaios-net.txt`. That file is refused as a whole too, so a typing mistake in a log line would cost the board its fixed address, and an older image, which does not know the keys, would refuse the file as well.

On the board the sender runs in the network poll, at most 8 messages a call. Log frames may use at most 8 of the 32 transmit buffers. If the link is down or the neighbour's address is not known yet, nothing is taken from the ring; the records wait there and the oldest may be overwritten and counted.

**TLS, container only.** `SMALLAIOS_SYSLOG=tls://collector.example:6514` with the trust store file in `SMALLAIOS_SYSLOG_CA`. One thread, one connection, messages framed by length, no early data, `close_notify` at the end. Reconnecting starts at 1 s and doubles up to 5 minutes. A wrong certificate, name or expired certificate stops sending and is reported on the local output. **There is no fall-back to UDP.**

We do not claim full RFC 5425 conformance: TLS 1.2, which it demands, and client certificates do not exist in `tls-client`. A collector must offer TLS 1.3. This is tested against rsyslog.

**TLS from the board** is left to a follow-up change (`board-syslog-tls-v1`, proposed for v0.6.0). It needs a client connection in the interface layer (the TCP code can open one, the layer above only listens), a loop around the handshake code without `std`, a random source, a trust store on the stick, known time to check certificates, and a measured stack size. The same pieces serve remote update and OTLP. Until then the board sends logs on a bench network only, like everything else it sends.

### D10. Nothing secret

1. Never logged, at any severity: prompts, answers, token numbers, request and response bodies, passwords, keys, session tokens, authorisation headers, user names, client addresses, hardware addresses, and complete paths. A file is logged by its last name only.
2. Field names come from one list in the crate. A new one needs an edit there, so a reviewer sees it.
3. No `Display` or `Debug` values (D2).
4. A test runs the container with planted markers in the prompt, the answer, the token, the password, the key file and the directory name, at level `debug`, and searches text, JSON and syslog output.

A fault record contains register values, so addresses in memory. They are needed for diagnosis and reveal the layout of the kernel; one more reason for the bench-network rule.

### D11. The audit log

- Audit records go straight into the audit ring and never through this one. Losing log records never loses audit records.
- A log record may say *that* an audit write failed, never what it contained.
- `security::audit::syslog` keeps its interface and its facility. It gets time and escaping from the new crate, and prints `-` when it is given no time. It still has no caller and this change adds none.
- `telemetry-otel-export-v1` sends audit records only and says so on purpose. That stays.

### D12. Budget overruns

Records alone would change nothing, because no normal run checks a budget (Context). So this change also connects the check:

- **A session can be given budgets and a clock** in its configuration. The unused `enable_profiling` is replaced by this. Then `Session::run` and the CPU decoder session measure every operator they dispatch and use the same check. `If`, `Loop` and `Scan` count as one operator; operators inside them are not checked one by one.
- **The check keeps no list.** `run_with_profile` still collects its report. The cost of a normal run is two clock readings and a comparison per operator, without heap use; task 2.5 measures it.
- **Records:** `onnx.budget_exceeded` (warning) above the budget, `onnx.operator_timeout` (error) above the hard limit, with node name, operator type, time and budget. The names come from the model, so they are outside text. A model that overruns everywhere is held back by the limit in D6.
- **The hard limit works after the fact.** An operator that never returns is not ended by it; that is the watchdog's job.
- **Paths that cannot measure** (hybrid CUDA, the GPU session for Gemma, Metal) refuse a configuration with budgets, so nobody believes in a check that does not happen.
- **Switch:** `SMALLAIOS_OPERATOR_BUDGETS=on` in the container, with the built-in limits. Off by default. On the board no image switches budgets on in this change.

**Why off by default.** `onnx-cpu-execution` says that no time is measured unless asked for. And the built-in limits end an inference when, for example, one addition takes more than 10 ms. Which of today's models that would break is not measured.

**What therefore stays unmet.** `kernel-core` and `onnx-runtime` demand measuring and the record without any condition. With budgets off, which is the default, and on the board and GPU paths, these requirements are **not met, as today**. This change does not weaken their text to hide that. The main specs contradict each other here; the owner decides (Open Questions).

**The error has another name.** Both requirements demand `OperatorTimeout`. No such error exists in the Rust code: the hard limit returns `SessionError::ExecutionFailed`, which `onnx-cpu-execution` demands. This is older than this change and is not solved here.

## Risks / Trade-offs

- **A migrated line changes and a script fails, or worse, no longer checks anything** → a test compares each migrated line byte by byte with the old one. All readers run after every group; those with a self-test run it too.
- **Budgets switched on end inferences that run today** → off by default; the documentation names the limits, and the error names operator and time.
- **Duplicate lines from step-by-step output** → the "already shown" mark, and a test that counts them in the boot log.
- **Two styles side by side for a long time** → accepted. A script counts direct console calls per directory and fails when the number rises.
- **Serial output still blocks** → as today. The quiet section is the way out where it matters.
- **Plain UDP can be read and forged by anyone on the cable** → bench network only, address rules, no secrets, and the documentation says so before the setup steps.
- **The Ethernet code changes before it is merged** → group 5 starts only after that, and reads the interface again first.
- **No enterprise number** → fields are in the message; collectors get them with a key-value parser.

## Migration Plan

Groups of `tasks.md`, each a pull request of its own that can stay forever:

1. The crate, used by nobody.
2. `security`'s audit writer, and the ONNX budget check with its records.
3. The container: same text by default, JSON as an option.
4. The board: tick, temperature, fan and boot lines first, then GPU and model steps. Then RISC-V and x86.
5. UDP from container and board (board part after the Ethernet change is merged).
6. TLS from the container.

Going back: each step is a revert of its pull request. With no collector configured and the format left at `text`, an operator sees what 0.3.0 shows.

## Open Questions

Questions for the owner, of which only the last touches groups 1 to 4, and only in one default:

1. Which release? **Decided on 2027-01-01: v0.5.0.**
2. May the project register an enterprise number at IANA? It is free, but the organisation and a contact are public. Recommended: yes, in the project's name. Until then D7's form without it is used.
3. Is plain UDP from the board acceptable on the bench network, and which machine is the collector there? **Decided on 2027-01-01: yes, unencrypted for bench use, and the PC on the same cable or switch collects.**
4. Shall the container check operator budgets by default? The main specs contradict each other. Recommended: off for now, decide with the numbers of task 2.5. If it stays off, the two unconditional requirements should get the words "when budgets are switched on" in a change of their own.
