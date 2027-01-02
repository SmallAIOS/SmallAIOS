# Proposal

> Planning only, no code yet. Facts and sources per field: `profiles.md`.

## Why

SmallAIOS on bare metal does not know what time it is. Logs cannot be compared with those of other machines, certificates cannot be checked against a date, and nothing says how wrong a shown time may be. The owner asked for a network time client, and for room for automotive, aviation and industrial time sources and TSN later.

What exists today (read on 2027-01-01):

| Place | State |
|-------|-------|
| NTP, PTP, gPTP | **No code.** The `networking` spec and a comment in `net/src/lib.rs` name an NTP client; `tsn-integration-v1` plans gPTP |
| `sys_time` | Returns counts of the processor's timer, not nanoseconds. The Orin's counter runs at 31.25 MHz |
| `now_unix_time` in the kernel | Divides those counts by 1,000 and calls the result seconds, so on the Orin it would run 31,250 times too fast (calculated). Its start value is never set. Only comments refer to it |
| `posix::clock_gettime` | Always "not implemented" |
| Certificate check in `tls-client` | Takes the time as a number. Before 2026-01-01 counts as "not known", and then the dates are skipped unless the caller asks for strictness |
| Container | Uses the host's clock. Works |

The Ethernet work planned for 0.4.0 makes a small client possible for the first time.

## What Changes

**This change (the first phase, kept small):**

- **Two clocks.** A monotonic clock in nanoseconds that nobody can move, and a wall clock: an offset on top of it, with a state, a stated error bound, a limit on how long the last source is trusted, and a note of whether that source was authenticated. Until a source has set it, the wall clock says "not known" and gives no date.
- **One way in for all time sources.** NTP hands the clock a time sample. PTP profiles, a bus time message or a GNSS pulse would later hand over the same kind of sample. Only NTP is written now.
- **A small NTP client** (the simple client of NTP version 4, RFC 5905; RFC 5905 has replaced RFC 4330, which is used here only for its advice to small clients): one to four servers named by the operator, IPv4, a matching check for every answer, agreement between servers, limits on what is believed, and gentle correction after the first setting. Off unless configured. No built-in server.
- **Rules on trust.** Capability expiry, session idle times, time limits and leases run on the monotonic clock only. One-time codes, signed login tokens and stored lockout dates need the wall clock, and accept it only from an authenticated source or the host. Each user of the wall clock can see that plain NTP is not authenticated.
- **Container:** reads the host's clock, never sets it, runs no client.

**Later phases, each its own change:** authenticated time (NTS, RFC 8915), the board's battery-backed clock, PTP with hardware timestamps, bus time messages. `tsn-integration-v1` stays the home of gPTP and all other TSN work. It gets a pointer to the clock interface and corrections of facts that were wrong.

**Not included:** an NTP server, broadcast mode, name lookup (DNS), IPv6 servers, setting any hardware clock, time zones. Nothing here claims conformance to a standard or is a step of a certification.

## Capabilities

### New Capabilities

- `system-time`: the two clocks, states and error bounds, the sample that every source delivers, correction rules, what may not depend on network time, and the container's behaviour.
- `ntp-client`: configuration, requests, checks of answers, agreement between servers, polling behaviour, and the year 2036.

### Modified Capabilities

None. `networking` already requires UDP for an NTP client. `tls-client-cert-chain` is not touched: this change makes no connection from the board. What such a connection must do about time is written down in design D9 for the change that adds it. `auth-roles` and `kernel-syscalls` already ask for idle times without naming a clock; `system-time` names it.

## Dependencies

| Change | What is needed from it | Without it |
|--------|------------------------|------------|
| `orin-ethernet-rtl8168-v1` (0.4.0, not merged) | The interface layer `net::netif`, the way files are read from the USB stick, a working port | Clock and client can be written and tested on the PC (groups 1 to 3). Groups 4 and 5 wait |
| capability expiry fix (branch, not merged) | Expiry compared with the running timer instead of 0 | This change only adds a test that network time cannot reach it; that test waits |
| `structured-logging-v1` (planned beside this one) | Nothing. It reads the wall clock, its state and its bound. Both need a general UDP path in the interface layer; the first to arrive builds it | Time appears on the heartbeat line only |
| `tsn-integration-v1` (later) | Nothing. It will use the clock interface | No effect |

## Release

Proposed for **v0.5.0**, early in that cycle; the owner decides. 0.4.0 is full and brings the Ethernet port this needs. A new feature is a minor version by our rules, so 0.4.1 would not fit. Groups 1 to 3 may be merged at any time, since nothing uses them yet.

## Impact

- **Code, later:** `kernel` (new `time` module; `now_unix_time` removed), `net` (new `ntp` module; a UDP path and a small time file on the USB stick), `mgmt` and `container` (login sessions share the kernel's table; signed tokens), `auth` (lockouts), `posix` (two clocks answer), `arch/aarch64` (wiring, heartbeat line), `fuzz`, `formal/tla` (one small model), `ci/test-matrix.toml`, docs.
- **Size (estimated, not measured):** 800 to 1,200 lines without tests, no heap in the clock, no new third-party crate.
- **Interfaces:** `sys_time` keeps its unit. No new system call.
- **Operators:** nothing changes without the file `smallaios-time.txt` on the stick.
