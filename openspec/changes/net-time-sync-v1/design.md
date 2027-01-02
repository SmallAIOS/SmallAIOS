# Design

## Context

Why and what: `proposal.md`. Time in cars, aircraft and plants, with sources for each fact: `profiles.md`.

Facts that shape the design:

| Fact | Source |
|------|--------|
| The processor's counter is read by `Timestamp::now()`: TSC on x86-64, `CNTPCT_EL0` on ARM64, the tick count elsewhere. Only the ARM64 start code sets the frequency | `kernel/src/sched/timer.rs`, `arch/aarch64/src/tick.rs` |
| Orin: 31.25 MHz, so one count is 32 ns | board log in `docs/jetson-orin-uefi-boot.md` |
| Capability expiry and `sys_time` share the counter's own unit after the fix on the branch `fix/capability-expiry` (commit `1d5ecdb`, not merged) | that branch |
| The network interface layer is polled from the idle loop and at operator boundaries. It has one UDP path, for DHCP, and lets in no other UDP. It has IPv4 from DHCP or a file, IPv6 only on the link, and no name lookup | `net::netif` on `change/orin-ethernet-v1`, read 2027-01-01, not merged |
| `UdpSocket::send_to` in `net/src/udp.rs` is a stub | code |
| RFC 5905 is the standard in force. It has replaced RFC 4330, which still has the clearest advice for small clients and is cited for that only | header of RFC 5905 |
| NTP servers must not be asked more often than every 15 s; a refusal code should be obeyed; the time field of a request need not hold the time | RFC 4330, 5 and 10 |
| The network file is refused as a whole at the first unknown key; the board then uses DHCP | `net/src/netif/file.rs` on `change/orin-ethernet-v1`, not merged |
| One session table in the kernel is read and written by the login calls, the sweeper, the Zenoh administration in `mgmt` and the container's console, each with a plain number of UNIX seconds | code, see D8 |
| Source ports should be random | RFC 9109 |
| NTP's own limits: root distance 1 s, panic limit 1,000 s, drift figure 15 ppm | RFC 5905 |
| Four servers are advised where accuracy matters; with two, nobody can tell which is wrong | RFC 8633, 3.2 |
| UTC is 37 s behind TAI since 2017; no leap second in December 2026 | IERS Bulletin C 72 |

## Goals / Non-Goals

**Goals:** a date good enough for logs and certificate checks (tens of milliseconds on a local network, estimated), always with an honest bound; one interface that later sources can use unchanged.

**Non-goals:** microseconds; estimating the oscillator's drift; being a server; adjusting any hardware clock; a new system call.

## Decisions

### D1. Two clocks, in `kernel`

`kernel::time`, Layer 0, no heap. `net`, `bus`, `posix` and `arch` already depend on `kernel`.

```rust
/// Nanoseconds from the counter. None while the frequency is unknown.
pub fn monotonic() -> Option<MonoNs>;

pub struct WallReading {
    pub state: WallState,          // Unknown, Synchronised, Holdover, Disputed, Host
    pub utc: Option<UtcTime>,      // None exactly in state Unknown
    pub error_bound_ns: Option<u64>,
    pub source: SourceKind,        // None, Host, Ntp; later Ptp, Bus, Pulse, BoardClock
    pub trust: Trust,              // None, Unauthenticated, Authenticated, Host
    pub sources_agreeing: u8,
}
pub fn wall() -> WallReading;
```

`Host` is the state in a container: there is a date, but we do not know whether the host is synchronised, and there is no bound. It is not called `Synchronised`, because a log line would then claim more than we know.

The conversion uses 128-bit arithmetic: counts times 10^9 divided by the frequency, without rounding twice. 64 bits of nanoseconds last 584 years (calculated).

*Rejected:* a new crate (there is a fitting Layer 0 home); a system call for the wall clock (no caller yet); changing `sys_time` to nanoseconds. The last looks tidy, but capability expiry is given in the same unit, x86-64 has no measured frequency, and both would change meaning silently for existing callers.

On x86-64 and RISC-V bare metal the frequency is not passed on today, so the clock reports "not available". RISC-V knows its value (10 MHz in `clint.rs`) but reads ticks; both are left for later and documented.

### D2. One sample type, and a steered clock that can exist more than once

```rust
pub struct TimeSample {
    pub at: MonoNs,                // when it was measured
    pub value: ScaleTime,          // seconds and nanoseconds on `scale`
    pub scale: TimeScale,          // Utc, Tai, Arbitrary
    pub error_bound_ns: u64,
    pub valid_for_ns: u64,         // from `at`: after this, without a newer sample, holdover
    pub source: SourceKind,
    pub domain: u8,                // 0 for NTP; gPTP domain number later
    pub trust: Trust,
    pub leap: LeapNotice,          // None, Insert, Delete
}

pub struct SteeredClock { /* scale, base, rate, rest of correction, uncertainty, valid until */ }
impl SteeredClock {
    pub const fn new(scale: TimeScale) -> Self;
    pub fn submit(&mut self, sample: &TimeSample) -> Result<Applied, Refused>;
    pub fn read(&self, now: MonoNs) -> Reading;
}
```

Sources push samples; the clock never calls a source. So a source can be a poll loop, an interrupt or a bus frame.

**How long a sample holds** is said by the source, since only it knows its own rhythm: NTP asks every minute or every 17 minutes, gPTP several times a second. The clock compares `at + valid_for_ns` with the time of the reading, so `holdover` needs no timer and is right even if the source has died. The event for the loss is raised by the owner of the clock at its next regular poll.

**Scale.** A `SteeredClock` is created for one scale and refuses samples in any other. The limits of a believable date (image date, 20 years) make sense for UTC only and belong to the wall clock around it, not to `SteeredClock`.

The wall clock is one `SteeredClock` on UTC. A TSN endpoint needs a second time, the *working clock* of its plant, which may have nothing to do with the date. It gets its own `SteeredClock` per gPTP domain, held by the TSN code. The two are never mixed: a gPTP sample reaches the wall clock only if the grandmaster says its time is traceable and gives a valid distance to UTC, and the operator allowed it.

How each later source fits:

| Source | Sample | What must be added then |
|--------|--------|-------------------------|
| NTP with NTS | as NTP, `Authenticated` | nothing in the clock |
| gPTP, PTP profiles | `Tai` or `Arbitrary`, with domain, to their own `SteeredClock`. For the wall clock: the source converts to `Utc` with the offset the grandmaster announces | nothing in the clock. In the source: that conversion; the network chip's own clock is read together with the monotonic clock, and that pair is the sample |
| AUTOSAR time over CAN | `Arbitrary` or UTC by configuration, domain 0 to 15 | the decoder; capture of the frame's time |
| ARINC 429 labels 125, 150, 260 | UTC; date and time of day come in separate words | the decoder joins the words before it makes a sample |
| MIL-STD-1553 mode code 17 | 16 bits whose meaning the system designer chooses | the decoder needs that meaning from configuration |
| IRIG-B | UTC or local, by configuration | capture hardware |
| GNSS pulse | says when a second starts, not which one | a second form of sample: "phase only", used once the date is known |

In this phase the only clock in the image is the wall clock, on `Utc`. Clocks on `Tai` and `Arbitrary` are covered by host tests, since the code is the same and TSN depends on it. `SourceKind` and `TimeScale` are marked as open for extension, so readers must handle unknown values.

*Rejected:* a trait that sources implement (the clock would have to call them, and each has its own timing); writing the other sources now (dead code); a fixed limit in the clock for the loss of the source (it would fit one source only).

### D3. Setting and correcting

- **First sample:** one step. Before it there is no date, so nothing can run backwards.
- **Later:** rate change of at most 500 ppm: 1 s takes 2,000 s (calculated).
- **Error bound of a reading:** two parts, kept apart. The *uncertainty* comes from the sample and grows with the assumed drift; without a new accepted sample it never gets smaller. The *pending correction* is what has not been worked off yet; it falls at most at 500 ppm, and only by what was really corrected. The bound is their sum, so it may fall while a correction is running, and rightly so. Example (calculated): 1 s pending and 1 ms uncertainty give 1.001 s at the start, 0.761 s after 600 s and 0.201 s after 2,000 s; from then on it grows. This also holds when the source is lost in the middle.
- **Believing a sample:** its range must overlap our own: the best estimate (the reading plus the pending correction) with the uncertainty on both sides. The pending part is not added, or a running correction would widen the door for a false sample. Our range grows by the assumed drift, **100 ppm (assumed)**, which is 8.6 s a day (calculated). The figure for the Orin's oscillator was not found in a public source. It is measured on the board before release. Together with the 1,000 s limit this replaces NTP's 125 ms step threshold: we never step again.
- **No overlap three times:** `disputed`. The clock goes on alone. Way out: samples that overlap again, or a restart. *Rejected:* stepping after some time as NTP does. An attacker on the network would only need patience.
- **Leap second:** if announced, at that moment the pending correction changes by 1 s and is worked off in about 33 minutes; the bound rises by 1 s and falls with it. An unannounced one ends in `disputed`, which is visible. None is scheduled.
- **Bound of a sample:** half the round trip, plus half the root delay, plus root dispersion, plus the precision of both clocks. Receiving late because the processor was busy makes the round trip longer, so the bound stays true without special care.

### D4. Reading from interrupts and other cores

The clock's numbers do not fit into one atomic word. A lock, or a counter on which readers wait, would hang if an interrupt reads while the interrupted code writes. So there are two copies and one atomic running number whose lowest bit names the valid copy. The writer fills the other copy, then adds one. A reader takes the copy the number names and reads again if the number changed meanwhile. (A bare index of 0 or 1 would not do: after two updates it has its old value again.) In an interrupt on the writer's core the number cannot change, so the first try succeeds.

On another core a reader could in theory be overtaken again and again; updates are at least seconds apart, so three tries are allowed and then the answer is "unknown" for this reading. Holdover needs no update, since it follows from the numbers in the copy (D2). There is one writer, the core that polls the network; a second is refused at compile time by holding the write side in one owned value.

**TLA+:** one small model of exactly this hand-over (writer, interrupt on the same core, reader on another core). Interrupt timing cannot be tested reliably, and a mistake would show as a rare wrong date. No model for NTP itself: request and answer are one short sequence in one thread, and tests with a made-up server cover it better.

### D5. The client

`net::ntp`, no heap, in three parts: packet (48 bytes, pure functions), client (state per server, a clock passed in), agreement (at most four ranges).

- **Request:** first byte `0x23` (version 4, client), then zeros, then 64 random bits in the transmit field. The true sending time stays in the client. This hides our clock and makes the field a better key than a time would be.
- **Random bits** come from the kernel's generator. Where it has no source, as is expected on the Orin's Cortex-A78AE cores (no random instruction, to be confirmed in the boot log), the value is hashed from the network layer's seed, the counter and a running number. That stops someone who cannot see the traffic only as far as the seed is hard to guess. Against someone on the cable, plain NTP has no defence in any case.
- **Agreement.** Let *n* be the configured servers, *m* the smallest number that is more than half of them, *f = n − m* the number that may be wrong, and *k* the answers that still count. Two steps:
  1. Some point must lie in at least *m* ranges. Otherwise there is no sample. So two servers need both, three need two, four need three.
  2. The result is the span from the lowest to the highest point that lies in at least *k − f* ranges.

  | Configured *n* | May be wrong *f* | Answers *k* | Ranges a point needs (*k − f*) |
  |---|---|---|---|
  | 1 | 0 | 1 | 1 |
  | 2 | 0 | 2 | 2 |
  | 3 | 1 | 2 / 3 | 1 / 2 |
  | 4 | 1 | 3 / 4 | 2 / 3 |

  Why it holds: at most *f* answers are wrong, so at least *k − f* ranges contain the true time, and the span cannot miss it. The price is a wider range when a server is silent or lies. The parser warns when exactly two are given.
- **What an answer counts for:** each server's newest good answer, moved to the present with the assumed drift, for three of its pauses plus the time limit of a request. So two lost answers in a row do no harm. The sample is valid until fewer than *m* of the answers used still count. At a leap second the stored answers are dropped, since they are one second off afterwards.
- **Start:** first request a random 0 to 10 s after the address is there. RFC 4330 advises 1 to 5 minutes to protect servers from thousands of clients. Here the operator names the servers and the board count is small; documented as a deviation, and public servers are advised against.
- **Pauses:** 16 s until set, then 64 s, doubling with each good answer to 1,024 s. After a missing answer the pause stays; from the third in a row it doubles too. Loss of the source is therefore noticed after about 3 minutes at 64 s and after about 51 minutes at 1,024 s (calculated). That is late for the state, but not for the reader: the bound is right all the time. At 1,024 s the clock may drift by 0.1 s between samples (calculated from the assumed 100 ppm).

*Rejected:* **the largest overlap as the result.** One lying server can narrow it until it misses the truth: honest ranges [−10, 10] and [−5, 20], a lie of [8, 9], true value 0, result [8, 9]. Our rule gives [−5, 10]. In a simulation with random ranges the overlap missed the truth in 11 % of cases with three servers and 8 % with four (100,000 runs each, one server lying at random or not at all). **Points shared by *m* ranges as the result:** right when all answer, but with 30 % of answers lost it missed the truth in about 6 % of cases. The rule above missed it in none. **RFC 5905, 11.2.1:** it also counts the middle points of the ranges, and gives no such promise for the ends of its result either.

*Also rejected:* full NTP with its filter and loop (much code for an accuracy nobody asked for here); one server with "majority" left out (a wrong server would go unnoticed when several are configured); broadcast mode (RFC 4330 names its weakness).

### D6. UDP in the interface layer

The layer sends and accepts UDP for DHCP only. It gets a small general path in both directions: a handler with a fixed list of open questions (own port, asked address, port 123), for which the filter opens exactly that hole until the answer or the time limit. Requests use the `Control` class like DHCP; one client sends at most four small frames in 16 seconds.

`structured-logging-v1` (task 5.4) needs the sending half. Whoever comes first builds it; the other uses it.

### D7. Configuration

A file of its own on the stick, `smallaios-time.txt`: `ntp=<address>` up to four times, or `ntp=dhcp` alone, which asks DHCP for option 42. Nothing else. It is read like the network file and follows its rules: at most 1 KiB, plain `key=value`, refused as a whole at the first mistake. Then the line number and reason are printed, no time request is sent, and the board keeps its address. `structured-logging-v1` does the same with `smallaios-log.txt`.

*Rejected:* keys in `smallaios-net.txt`. A typing mistake in a time line, or an older image that does not know the key, would make the board refuse the whole file and lose its fixed address. Using DHCP's servers without being told (a date from whoever answers first on the cable should be a choice); a built-in public server (RFC 4330 allows that only with the operator's permission, and the board would call out unasked).

### D8. Who uses which clock

| User | Clock | Why |
|------|-------|-----|
| Capability expiry | raw counter, as in the pending fix | must not move; nothing to change, a test guards it |
| Session idle limit | monotonic | see below |
| DHCP leases, TCP, cooling, watchdog, budgets | monotonic or counter | unchanged |
| The file system's 5-second commit timer | monotonic | it takes a number of seconds and is not called by the boot code yet; its comments say UNIX time and get corrected |
| One-time codes (TOTP) | wall, trust `Authenticated` or `Host` | someone who sets the clock back could replay an old code |
| Signed login tokens (`exp` in `mgmt`, off by default) | wall, trust `Authenticated` or `Host`; otherwise refused as expired | someone who sets the clock back could go on using an old token. Opaque tokens, the default, only have the idle limit and are not affected |
| Lockout after wrong passwords, in memory | monotonic | a moved clock must not end it early |
| Lockout date stored with the account | wall, trust `Authenticated` or `Host`; otherwise it still counts | same. No code writes such a date today, all write 0 |
| DDS certificates (`bus`) | wall, as D9 | the caller passes the time; nobody does on the board yet |
| Log lines, heartbeat | wall, with state and bound | wrong is bad, unknown is fine |
| Audit records | wall | the record format demands a UNIX time; the board writes none yet. Open until then |
| Certificate dates | wall, see D9 | |

**One session table, many hands.** The idle field is written or read in all these places, so they change together in one pull request:

| Place | What it does with the time |
|-------|----------------------------|
| `kernel/src/auth/session_table.rs`, `sweeper.rs` | hold the field, reset it, end old sessions |
| `kernel/src/syscall/auth.rs` | stamps at login, touches, idle seconds of `whoami`, stored lockout date |
| `mgmt/src/surface_zenoh/session.rs` | stamps at login, idle check and reset in `resolve` |
| `mgmt/src/surface_zenoh/admin.rs` | `whoami` and `heartbeat` |
| `container/src/management_console/mod.rs` | idle check, stamp after login |

If only some changed, UNIX seconds and seconds since start would meet in one table: sessions would end at once, or never, because the subtraction stops at 0. So that this cannot happen silently, the field gets its own type, `MonoSecs`, and a new name, `last_activity`. A plain number then no longer compiles. Callers get one value with both clocks (`mono`, `wall`) in place of `now_unix`.

The login time shown by `whoami` stays a UNIX time. Its place in the system call is fixed, so 0 there means "not known", and the documentation says so.

The container's console already takes the host's date once at start and then counts monotonically; it gets the two values from the same start.

### D9. Certificates

This change makes no connection from the board and changes nothing in `tls-client`. The table is the rule for the change that adds the first one; task 6.4 hands it over.

| Situation | What happens |
|-----------|--------------|
| Container | As today: host's clock. Before 2026 it counts as unknown; then the dates are skipped unless strictness is asked for |
| Board, time unknown or disputed | Refused. The caller passes `require_synced_clock = true` and, in both states, 0 as the time. `tls-client` then answers `Expired`, as its spec demands today. That does not tell a missing time from an old certificate; the caller knows the clock's state and can log it. An error of its own would need a change of `tls-client-cert-chain` |
| Board, plain NTP, attacker sets the clock **back** | An expired certificate could pass, but the attacker also needs its private key. The date cannot go below the image's date, and after the first setting only by samples that overlap |
| Board, plain NTP, attacker sets the clock **forward** | Good certificates look expired: connections fail, nothing is revealed. One not valid yet could pass |
| Attacker only delays answers | The round trip grows, so the bound grows; above 1 s the answer is dropped |

**The first connection for authenticated time** (phase B) has a circle: the certificate check needs time, and time needs the connection. RFC 8915, 8.5 gives ways out. Ours: if time is unknown, check everything except the dates; refuse a certificate that ended before the image's date; then demand that the time received lies inside the certificate's dates.

### D10. Later phases

Each becomes its own change when its condition is met. Nothing of them is built here.

| Phase | Content | Condition |
|-------|---------|-----------|
| **A** (this change) | Two clocks, NTP client | Ethernet merged |
| **B** `net-time-nts-v1` | NTS: key exchange over TLS 1.3 on port 4460, then authenticated NTP. Needs: a TCP client and a handshake loop without `std` on the board, a settable protocol name and the key exporter in `tls-client` (neither found in the code), AES-SIV-CMAC-256 in our own Rust (RFC 8915 makes it mandatory; not present), and a real random source on the Orin | those parts exist; shared with TLS logging from the board |
| **C** board clock | See D11 | owner's decision |
| **D** PTP with hardware timestamps | See D12 | a board with such a port is supported |
| **E** TSN | `tsn-integration-v1` | its own triggers |
| **F** bus time | ARINC 429, MIL-STD-1553, CAN, GNSS pulse | a project that uses the bus with real hardware; each is a decoder plus configuration |

### D11. The Orin's battery-backed clock: not now

Facts from public sources:

- The module has a power chip with a clock and battery backup (NVIDIA VRS-10). Linux reads four seconds registers, at address 0x3c on an I2C bus that belongs to the power controller (BPMP).
- The J401 carrier has a holder for a coin cell (J19) and a header (J14). The seller ships the J4012 without a battery, so the clock forgets the date when power is pulled.
- The same chip has control bits for a forced shutdown.
- **Asking UEFI for the time is not a pure read.** In NVIDIA's published firmware, `GetTime` *sets* the clock when it holds 0, and when an offset is stored. It then returns the firmware's build date plus running time as if it were the date, without any mark.

So neither way is wanted now: one may write, the other opens a path to a chip that can switch the board off, and without a battery there is nothing to read. If wanted later: fit a cell, read only the four registers through the BPMP with exactly those messages on its permitted list, compare with NTP, and treat the result as not authenticated. We would never write to the clock.

### D12. PTP: not on the J4012

- The port is a Realtek RTL8168H (version 0x541) on PCIe. Linux v6.12's `r8169` has no PTP clock or hardware timestamps, and Realtek's own `r8168` driver has no PTP code, while its `r8125` for the next chip family does. Users report `none` for hardware timestamps on Orin Nano and NX modules. Realtek's data sheet was not read.
- With software timestamps only, published measurements on Linux give roughly 5 to 100 µs. SmallAIOS looks at the port by polling, at operator boundaries while it computes, so ours would be worse, up to the length of an operator (reasoned, not measured). PTP would gain nothing over NTP here.
- The KR260 is the better place. Its two processor-side ports have a timestamp unit, and AMD publishes a PTP and GNSS example for that board. Its two FPGA-side ports can carry AMD's TSN block, which is licensed separately. But SmallAIOS does not run on the KR260; `fpga-manager-v1` only plans parts of that. Details in `profiles.md`.

**No doubling with `tsn-integration-v1`:** that change owns gPTP messages, state machine, schedules and the TSN driver interface. This one owns `TimeSample`, `SteeredClock` and the rules for the wall clock. If another PTP profile is wanted later, it uses the message code of the TSN change, which should therefore live in `net/src/ptp/` and not under `tsn/`.

### D13. What demanding fields need, and where it goes

Automotive, aviation and industry ask for more than a good offset:

| Need | In this phase | Later |
|------|---------------|-------|
| Several time domains at once | `domain` in the sample, one `SteeredClock` each | TSN |
| Moving to another domain or grandmaster | – | The TSN code decides which domain feeds its clock. The clock sees a new domain as a new source: the overlap rule applies, so there is no silent jump. A clock that was lost for long has a wide bound and so accepts the new source |
| Redundant grandmasters (hot standby) | the same idea for NTP: agreement of several servers | TSN, IEEE 802.1ASdm |
| Holdover | each sample says how long it holds; state, growing uncertainty | better with measured drift or a better oscillator |
| A wrong source | agreement, overlap, `disputed`, counters | comparing domains; the application decides what a dispute means |

### D14. Tests

- **Made-up server** in the host tests: correct, silent, late, off by hours, refusing, repeating, answering from a wrong address, changing its mind. Loss of 0 to 50 %, delays and reordering from a seeded generator. Main check in every run: **the true time lies inside the stated range** while at most *f* servers (D5) are wrong, whatever is lost.
- **Property tests** of the clock: never backwards, never faster than allowed; without a sample the uncertainty never shrinks, and the bound falls by no more than what was corrected.
- **Fuzz target** for the answer parser and client state, with the same checks.
- **QEMU:** the network job of the Ethernet change gets a small time server on the runner.
- **Board:** group 5 of `tasks.md`; the steps can share a visit with other work.

## Risks / Trade-offs

- **Plain NTP can be forged by anyone on the cable** → said in the documentation before the setup steps; marked in every reading; no security decision rests on it alone.
- **Assumed drift of 100 ppm may be wrong** → too small gives false disputes, too large weakens the overlap check. Measured on the board over at least 12 hours before release.
- **A board off for years with an old image** → dates more than 20 years after the image are refused; a new image fixes it.
- **No way out of `disputed` but agreement or a restart** → accepted; a command can come with the board's login.
- **Ethernet interface may change before it is merged** → group 4 starts by reading it again.
- **The interface for other sources is checked on paper only** → D2's table; the first real second source may still need a change. Better than code nobody runs.

## Migration Plan

Three pull requests: clock (group 1 and 2), client (group 3), board (groups 4 and 5). Without `smallaios-time.txt` nothing changes except one field on the heartbeat line. Going back: remove that file, or start an older image. An older image does not look for the file and keeps its network settings, so the order does not matter.

## Open Questions

For the owner; none blocks groups 1 to 3.

1. **Release?** Decided on 2027-01-01: v0.5.0, early, after the port works. 0.4.0 is full.
2. **Which time server on the bench?** Decided on 2027-01-01: the PC on the same cable or switch, as the only server. The reading says "one source", and it needs no internet access.
3. **May `ntp=dhcp` exist, as an explicit choice?** Recommended: yes.
4. **Coin cell for the J4012?** Recommended: not now (D11).
5. **Which field comes first after this: industrial, automotive or aviation?** It decides the next time source and the hardware. Recommended: none until a project needs it; if the KR260 is brought up anyway, start with PTP on its processor-side ports.
6. **Should a dispute ever stop work?** Recommended: no, report only. A control application would decide for itself.
