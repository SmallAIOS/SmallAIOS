# Design: temperature monitoring and fan control on the Orin

## Context

Facts, and how sure we are:

| Fact | Basis |
|---|---|
| The fan stood still while our kernel ran; the kernel reads no temperature | Seen on the board, 2026-12-27 |
| UEFI sets the fan to 50 %, and at `ExitBootServices` disables the PWM's clock and resets it | NVIDIA's public UEFI source, r36.4.4 and r36.4.5 (identical files). The board runs 36.4.7, which has no public branch |
| Fan output is PWM3 at `0x032A0000`, clock 107, reset 70 | Linux and Seeed device trees |
| More duty means a faster fan | Inferred: a stopped PWM gives a still fan, and NVIDIA's names agree. Must be seen on the board |
| Temperature comes only from the power controller (BPMP): message `MRQ_THERMAL` 27, `GET_TEMP` 1, zone 8 = hottest point, answer in thousandths of a degree | Linux ABI header |
| Shared memory `0x40070000` (to BPMP) and `0x40071000` (from BPMP), 4 KiB each, Device memory, aligned access only | Linux device tree and commit messages. Older sources give `0x4004E000`, which is wrong for this chip |
| The doorbell is inside the block at `0x03C00000`; its place is computed from register `0x380` | Linux and UEFI. Published for the previous chip as `0x03C90000`; confirmed here, see below |
| Fan speed signal: `0x039C0000`, clock 152, reset 95, 1,010,526 Hz counter, 2 pulses per turn | NVIDIA's kernel driver for this chip |
| Orin NX limits: software slow-down 99.0, hardware slow-down 103.0, software shutdown 104.5, hardware cut-off 105.0 °C | NVIDIA developer guide. The software limits need an operating system, so they do not apply to our kernel. The boot log shows the cut-off being enabled; that it works under our kernel is untested, and whether it resets or switches off is not known |
| The firmware's 5-minute boot watchdog does not run after the handover | UEFI source. Our longest run was 355 s |
| A still fan on a cold board is normal under L4T (quiet profile: 0 at 35 °C) | NVIDIA developer guide |

**Measured on the board, 2026-12-27** (firmware 36.4.7, read-only probe, task 1.5):

| Question | Answer |
|---|---|
| Does the fan stop at the handover? | Yes. Someone watched it: still about 40 s after our kernel took over, picture on the screen unchanged. Before the handover the PWM register held `0x80800000`, UEFI's half speed |
| Shared memory | `0x40070000` and `0x40071000`, from the board's own device tree |
| Doorbell | `0x03C90300`, as computed from register `0x380` = `0x8A228`; the enable register `0xC0060002` lets the CPU ring |
| Mapped as Device memory, before and at EL1 | both BPMP pages, the doorbell block, PWM3 |
| **Not mapped** | fan speed signal `0x039C0000`, both pin-setting registers |
| Channel state after the handover | established, all four counters `0x2AA`, no unread reply |
| Checksum needed? | Not through UEFI's service, which sends none |
| Temperature zones, zone 8, cut-off, fan clock | 9; 40.25 °C; 105.0 °C; 19.2 MHz |

**Measured with the fan driver, same day and board:**

| Question | Answer |
|---|---|
| Round trip to the BPMP | 0.075 ms on average, 0.27 ms at most over 1,000 pings; none failed |
| Does more duty mean a faster fan? | Yes: seen to slow down at 50 % |
| Handover to full speed | 244 ms by the log, the same in five boots |
| Does PSCI `SYSTEM_OFF` switch the board off? | Yes |
| Screen memory after the handover | mapped as Device memory at `0x47DE00000`, first, middle and last page |

**Facts for the rotation check** (from NVIDIA's public driver, checked a second time by an independent reader; not yet tried on our board):

| Question | Answer |
|---|---|
| Result register | offset 0: bits 18:0 length of the measurement in ticks minus one, bit 24 overflow (write 1 to clear), bits 26:25 pulses per measurement (1, 2, 4, 8). Agrees with raw values an Orin NX owner published |
| No signal | expected: overflow set or length at its maximum. Nobody published such a value, so zero, maximum and overflow all count as "no pulses". Because the length might keep its last good value, nothing is believed for 0.7 s after the flag was cleared |
| Order | clock on, rate, reset, then the register. What an access without the clock does is not documented |
| Can the speed be trusted? | No. Owners see up to twice the real speed, sometimes in half of all samples. All known errors read too high; a still fan sends no pulses |
| Threshold and interrupt registers | switched off in NVIDIA's own driver for this chip; not used |

Still not known: the pin settings (UEFI drives the fan through them, so they are right for output), the fan's lowest working speed, and how hot the board gets with the fan stopped.

## Goals / Non-Goals

**Goals**
- The fan runs whenever this kernel runs on an Orin.
- The kernel knows the temperature or says plainly that it does not.
- Heat leads to an orderly stop before the firmware's sudden one.
- Every wait has a time limit, and no failure slows a running fan. (A bus error can still stop the chip; see Risks.)

**Non-Goals**
- Quiet operation, or a hardware watchdog. Both are later changes.
- Replacing the firmware's hardware protection, or testing it on purpose.
- Clock and power management beyond what the fan needs.

## Decisions

### 1. Fan first, then temperature
Full speed needs only a ping, one clock, one reset and one register write. It needs no temperature, and it makes every later session on the board safer.

*Alternative:* temperature first, since it only reads. Rejected: it leaves the fan still during the riskier work.

### 2. One client for the power controller
The fan's clock and the temperature both go through the BPMP, and the GPU work will need it too. One module owns channel 0, handles one request at a time, never runs in an interrupt handler, and limits every wait (100 ms in total for a request and its reset at first, then set from measurements with a margin of at least 10 times the longest seen, still at most 100 ms).

It resets the channel with the documented three-state handshake before first use and after every timeout. Replies carry no request number, so after a timeout a late reply could otherwise be taken as the next answer.

The TLA+ model (`formal/tla/BpmpChannel.tla`) showed that the handshake alone is not enough. An "ack" can answer an older reset, and the BPMP would then still take the message we gave up on, and its reply would pass for the next one. So the client clears its own write count right after announcing the reset, before it looks for the "ack". The model assumes that the BPMP finishes one request before it looks at the channel state again; NVIDIA does not document this.

*Alternatives:* direct sensor registers (not publicly documented for this chip); UEFI's own BPMP service (gone after the handover, and it can wait forever).

### 3. "Full speed" is only a fallback once the fan has started
If the BPMP does not answer at boot, the fan clock cannot be turned on. Touching the PWM registers without a clock may hang the chip. A `fan ready` flag, set only after the register reads back correctly, separates the cases:

| Situation | Answer |
|---|---|
| Still inside UEFI (our console was not usable) | UEFI owns the BPMP and the fan: touch neither, accept no work |
| Left UEFI, fan does not start | retry during a 60 s countdown, then power off |
| Left UEFI, no exception handlers (stayed at EL2) or no periodic timer | no work, 60 s countdown, power off |
| Fatal error, fan ready | serial report, one write of full speed, sleep |
| Fatal error, fan not ready | serial report, up to 10 s to read it, power off; PWM never touched |

Countdowns use the hardware counter, because the timer interrupt may not be running yet. Power-off is a firmware call (PSCI) that needs neither the BPMP client nor the fan.

"Is the clock enabled?" is not used as proof: the BPMP answers with what we last asked for, not with the real state. Proof is a successful enable call, a sensible clock rate, a register that reads back, and a turning fan.

### 4. Full speed, always
If the kernel hangs, the fan keeps its last speed and nothing resets the board. So this change never goes below full speed. A quieter curve needs a hardware watchdog, which no current change provides for the Orin (`watchdog-lockstep-v1` leaves it out), so it is left to a follow-up.

### 5. A temperature is a type, not a number
`Known(value, time)` or `Unknown(reason)`. One failed reading makes the state Unknown at once, on every output. A known value also becomes Unknown after 3 seconds. The 3 and 30 second limits below count from the last known reading. Error -14 on the GPU and vision zones only means they are switched off; on zone 8 it means Unknown.

### 6. One decision table, below the firmware's limits

| Temperature | Fan turning, or not checked | Fan known not to turn |
|---|---|---|
| below 85 °C | normal | stop work |
| 85 °C or more | refuse new work, warn | stop work |
| 95 °C or more | stop work | stop work |
| 100 °C or more, 3 known readings | power off | power off |
| Unknown for 3 s | refuse new work | stop work |
| Unknown for 30 s, last known below 95 °C | stop work, stay idle, fan full | power off |
| Unknown for 30 s, last known 95 °C or more, or never known | power off | power off |

Work is accepted again only on a known reading below 80 °C with no rotation alarm. Stopped inference is reported as failed; it does not resume by itself. A failed reading does not reset the count of critical readings.

Staying on after a long Unknown is chosen only when the board was cool and the fan is not known to be stopped: an idle board with a full-speed fan is then safer than an unexpected power loss beside other equipment. "Fan ready" proves a register, not a turning fan, so this row is weaker where rotation is not checked. The soak test must show how warm an idle board gets.

The decision is a pure function of readings and time, so every boundary can be tested. The numbers are a proposal; measurements in task group 6 may lower them, not raise them.

### 7. Heat must be handled while inference runs
The scheduler only switches at operator boundaries, so a check in the idle loop alone would never run under load. The monitor therefore runs in the idle loop **and** at operator boundaries. The timer interrupt watches, using memory only, for work that does not stop within 10 seconds or a monitor that has not run for 30 seconds, and then powers off. It never talks to the BPMP.

The "work allowed" check is `work_gate` in `sched-types`, which both the kernel and the ONNX runtime may use; the runtime must not link the kernel, because that would also link the kernel's memory allocator into the container. Every operator loop asks it before each operator, and that call also runs the monitor. A stop marks all work in progress for good, so opening the gate again cannot revive it. One generated text is one piece of work: at 85 °C it may finish, at 95 °C it fails.

If the firmware refuses the power-off that the timer interrupt asked for, the interrupt returns, so that the stuck code may still reach a boundary, and asks again every 10 seconds.

An operator that legitimately runs longer than 30 seconds would trigger this. `orin-baremetal-llm-cpu-v1` must keep operators shorter or add yield points.

Safety power-offs share one path: refuse work, fan full if ready, at most 1 second for an audit record (the code uses half a second, so that a power-off from the interrupt stays within 31 seconds), then PSCI `SYSTEM_OFF`, which works on this board (tried 2026-12-27). If the call returns, say so, keep refusing work and keep monitoring. `system-power-control-v1` limits *requested* shutdowns to Root users; this one has no requester, so that rule does not apply. When that change lands, both use the same firmware call.

### 8. Check every address before touching it, and announce it
As with the serial console: ask the MMU whether each page is mapped to its own address as writable Device memory, print a `>>` line, then make the first access. The MMU cannot predict a firewall error, which goes to EL3 and kills the boot silently; the last `>>` line then names the culprit. UEFI itself uses the BPMP pages, the doorbell and the PWM from the same security state, so those should be allowed. The fan speed signal has no such precedent and is not mapped, so it is a separate step that can fail without affecting the fan. The kernel adds that one page to UEFI's tables itself: only where there is no entry yet, with the attributes of the PWM's page, and after the fan runs and the monitor has looked at the temperature once.

### 9. Logic in `kernel`, registers in `arch/aarch64`
The aarch64 crate has no host tests. As with `fdt.rs`, message encoding, the handshake, divider arithmetic, limits and freshness live in `kernel` over a small register interface, and are tested against a simulated BPMP. QEMU has no BPMP; it is used only to test wiring, with a fake one in ordinary memory.

### 10. Clean-room sources
The Linux and NVIDIA kernel drivers are GPL. Only facts (addresses, numbers, message layout, state sequence) are taken; code is written from the description in this change. The source of every constant is recorded beside it.

## Risks / Trade-offs

- **A wrong address or unclocked block hangs the board, possibly before the fan starts** → read-only probe build first; one step per `>>` line. **This hazard remains after this change:** nothing but a person or a hardware watchdog recovers a hung board, so unattended use and use near other equipment stay forbidden.
- **One slow reply at boot powers the board off** → retries during the countdown.
- **Duty is inverted on this carrier** → full duty would stop the fan. Watch by eye, first during UEFI (50 %), then in our own test, before trusting any fallback.
- **A confused BPMP** affects the whole board → documented messages only, one at a time, and only fan and temperature IDs. The client rejects any other clock or reset ID.
- **Full speed is noisy and wears the fan** → accepted until a watchdog exists.
- **The speed signal can be noisy** → median of five; used only for "is it turning?". Errors read too high, so noise cannot raise a false alarm; interference on a still fan's wire could hide one, which speeds outside 500 to 30,000 turns per minute partly catch.
- **The first access to the speed signal could hang the board** → the last `>>` line names it, and the fan already runs at full speed.
- **False alarm powers the board off** → three readings in a row, and only on known values.
- **Waiting blocks the core** → one attempt, including the channel reset, has a total budget of 100 ms.
- **A firmware update changes behaviour** → every step checks its answers and falls back as in decision 3.

## Migration Plan

1. Read-only probe build; its results fix the constants.
2. BPMP client and fan at full. The "do not leave it unattended" warning stays.
3. Temperature and limits.
4. Speed check, telemetry, soak test. Then longer attended runs are allowed. Unattended runs wait for a hardware watchdog.

Until step 2 is proven: short, attended runs only, ideally with a desk fan on the heatsink. To undo, boot without the USB stick; nothing is stored on the board.

## Open Questions

- Should "fan cannot start" power off after 60 seconds, as planned, or wait idle for someone? It can be changed until task 3.2.
- Which change will provide a hardware watchdog for the Orin? Not needed to finish this change, but needed before unattended use.
