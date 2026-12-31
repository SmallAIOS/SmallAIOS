# Design

## Context

See `proposal.md` for why. This section holds the facts the plan rests on. Each is marked:

- **source** — read in a named public source (list at the end);
- **board** — read on the project's board under its own Linux on 2026-12-31;
- **code** — read in this repository at `ed9249c`;
- **assumed** — not yet confirmed; the visit or probe that settles it is named.

Reading rule (clean-room): Linux's `r8169`, Realtek's GPL `r8168`, EDK2, device trees and NVIDIA's guides were read for facts: register addresses, bit meanings, orders of steps, numbers. No code was copied or translated, and none will be. Every constant in the code gets its source beside it, as the BPMP client does.

### The chip and where it sits

| Fact | Mark |
|------|------|
| `lspci`: Realtek `10ec:8168` rev 15 at `0008:01:00.0`, behind NVIDIA bridge `10de:229c` at `0008:00:00.0`; I/O region of 256 bytes, 64-bit memory regions of 4 KiB (region 2) and 16 KiB (region 4); interrupt pin A; legacy interrupt disabled (so Linux uses MSI or MSI-X); IOMMU group 51; driver `r8168`; link at 1000 Mb/s | board |
| The device hangs under `140a0000.pcie`, PCI domain 8. The NVMe drive is on another root port, domain 4 | board |
| The Realtek chip is on the Orin NX module, not on the carrier. NVIDIA staff: "the PHY is built-in inside the module", "it is a PCIe based card from Realtek", "on PCIe controller #8". The carrier supplies only the transformer and the socket | source: NVIDIA forum; design guide DG-10931 (found by search, the PDF itself did not load: confirm on a second read) |
| Controller 8 in the device tree: `pcie@140a0000`, two lanes (`p2u_gbe_2`, `p2u_gbe_3`), commented "C8 - Ethernet" | source: Linux v6.12 `tegra234-p3768-0000+p3767.dtsi` |
| Its register blocks: control ("appl") at `0x140a0000` (128 KiB); configuration window at `0x2a000000`; address translation at `0x2a040000`; port registers ("dbi") at `0x2a080000`; ECAM at `0x35_3000_0000` (256 MiB) | source: `tegra234.dtsi` |
| Device memory window: PCI addresses from `0x4000_0000` appear to the CPU at `0x35_2800_0000` (128 MiB, not prefetchable) | source: `tegra234.dtsi` |
| Clock `PEX2_C8_CORE` = 172; resets `PEX2_CORE_8` = 25 and `PEX2_CORE_8_APB` = 26; power domain `PCIEX4CA` = 13; BPMP controller number 8; interrupts SPI 356 (port, also carries the legacy pin) and SPI 357 (MSI) | source: `tegra234.dtsi` and the three `dt-bindings` headers |
| SMMU: the port's traffic is tagged with stream ID `0x09` (`TEGRA234_SID_PCIE8`) on the SMMU at `0x8000000`. The node is marked `dma-coherent` and has no `dma-ranges` | source: `tegra234.dtsi`, `tegra234-mc.h` |
| Revision 15 with ID `10ec:8168` is the RTL8168H / RTL8111H, which Linux calls version 46 (XID `541`) and Realtek's driver calls method 30 | assumed; widely reported, and one other hobby kernel reports exactly this on an Orin Nano. Settled by the Linux visit |
| Linux decides the version from bits 20 to 31 of the transmit configuration register, not from the PCI revision | source: `r8169_main.c` |
| For version 46 Linux asks for the file `rtl_nic/rtl8168h-2.fw`. It holds writes to the PHY. If the file is missing Linux carries on | source: `r8169_main.c`, `r8169_firmware.c` |
| Realtek's own driver, which the board uses, names the same kind of file for this chip | source: `r8168_n.c` |
| Without the file, reports differ: one board links at 1000 Mb/s, another only at 100 Mb/s | source: two user reports; weak evidence. Settled on our board |
| The chip can take 64-bit memory addresses (Linux enables them from version 18 on) | source: `r8169_main.c` |
| Descriptors are 16 bytes; a ring's start address must be a multiple of 256; the last entry carries an end mark | source: `r8169_main.c` |

### What the firmware does with the port

| Fact | Mark |
|------|------|
| NVIDIA's UEFI contains a driver for these root ports, the standard PCI bus driver, a Realtek network driver (a binary from Realtek, built in when `CONFIG_NETWORKING_DEVICE_REALTEK=y`, which the Jetson build sets), and network boot | source: edk2-nvidia `r36.4.5`, `Jetson.defconfig`, `NVIDIA.fvmain.fdf.inc` |
| On a Tegra234 that driver switches on hardware ECAM for each port it starts, at the address the device tree gives | source: `PcieDWControllerDxe/PcieControllerDxe.c` |
| **At `ExitBootServices` the driver shuts each port down unless an ACPI table is installed:** it sends the link-off message, puts both resets on, stops the clock, tells the BPMP the controller is off, and switches the power domain off | source: same file, functions `OnExitBootServices` and `UninitializeController` |
| The board boots with a device tree: the kernel finds one in UEFI's table | code: `arch/aarch64/src/boot_uefi.rs` |
| Whether an ACPI table is installed as well | assumed not; the probe prints it |
| The board's firmware is L4T 36.4.7; the nearest published source is tag `r36.4.5` | board; source. The probe confirms the behaviour, not the tag |
| Whether UEFI really starts port 8 and the Realtek chip on every boot (it boots from NVMe on port 4), and whether it gives the chip its memory addresses | assumed yes, because network boot is offered; the probe prints it |
| UEFI has no SMMU driver in that source tree, and its Realtek driver still works. So at that moment the SMMU lets the chip's memory traffic through | source (inference). The probe reads the SMMU's control register |
| A different hobby kernel reports this chip working after a UEFI boot on an Orin Nano, with region 2 at `0x35_2800_4000`, at 941 Mbit/s | source: an issue in another project. Shows it can be done; nothing else is taken from it |

### What SmallAIOS has

| Fact | Mark |
|------|------|
| `net/src/rtl8169.rs` (1,614 lines, feature `rtl8169`, written for the Jetson Nano, never run on hardware). Each descriptor is declared with 256-byte alignment, so ring entries are 256 bytes apart where the chip expects 16. It passes virtual addresses as bus addresses, has no chip version, no PHY access, no register unlock, and waits by counting loop turns | code |
| `arch/aarch64/src/tegra_pcie.rs` is for the Tegra X1 (Jetson Nano): a different controller. Nothing exists for the Tegra234 ports | code |
| `net` has a device trait (`NetworkDevice`: send, receive, MAC, link). Nothing implements a loop over it; nothing outside `rtl8169.rs` uses it | code |
| `net` parses and builds Ethernet, ARP, IPv4, IPv6, ICMP, NDP, UDP and TCP headers; has ARP and neighbour tables, a firewall, a DHCP client state machine, a static address holder, and link-local address derivation | code |
| TCP is a connection state machine. It counts received bytes and acknowledges them, but hands no data to anyone, has no send buffer, no retransmission and no timers. UDP sockets return "not implemented" | code: `net/src/tcp.rs`, `net/src/udp.rs` |
| The HTTP server and the chat endpoints are in `container` and use the host's sockets (`std::net`). They do not run on the board | code |
| The board build has: a BPMP client with a list of permitted requests and a time limit on every call; a 1000 Hz tick; a cooling loop that runs in the idle loop and between operators; a check that an address is mapped as device memory before first use; cache maintenance by address; a way to add a mapping (`gpu_window.rs`); a heap in the largest free region | code |
| The BPMP client can already ask "is this clock on" and "what state is this power domain in", but only for the GPU's numbers and only in GPU builds | code: `kernel/src/tegra234/bpmp.rs` |
| QEMU 10.2.1 has no model of this chip. It has `rtl8139` (whose "C+" mode uses the same descriptor format and ring registers, with a different transmit-poll register), `e1000e`, `igb`, `virtio-net` | source: QEMU `hw/net` at `v10.2.1` |

## Goals / Non-Goals

**Goals:**

- First milestone: **the board answers a ping**, sent from another machine on the same cable or switch, with the kernel's own driver and no vendor blob.
- Then the health endpoint over our own TCP, then the chat endpoint with Granite, then client-side times in the comparison.
- Nothing is written to the board that survives a power cycle.
- Every number that comes from the chip or the cable is checked before it is used as a length, an index or an address.
- All logic is tested on a PC before it meets the board; each board visit has one question and a stated end.

**Non-Goals:**

- Speed records. One receive copy and one transmit copy per frame are accepted.
- Confinement of the chip by the SMMU (other changes own that).
- Any other network chip, and the SoC's own MACs.
- TLS on the board's server, and anything a bench network does not need.

## Decisions

### D1. Read before any write: one Linux visit, one probe image

Two things are unknown and decide everything else: which chip version this is, and what state the port is in after the handover.

**Linux visit (visit 1).** The owner logs in and types the commands in "Linux visit" below. Read-only. It yields the chip version as both drivers name it, whether Realtek's driver loaded a patch, the PCIe capabilities of port and chip, the interrupt kind, the link settings, and the clock and power-domain state of a working port.

**Probe image (visit 2).** A build with a new feature `pcie-probe`, in the manner of `thermal-probe`: it reads and prints, and changes nothing. In order:

1. Before leaving UEFI: is an ACPI table installed; are the control block, the ECAM block, the device memory window and the SMMU block mapped, and how.
2. Before leaving UEFI, through ECAM, only if step 1 says the port's blocks are mapped: the port's and the chip's IDs, class, command and status, bus numbers, the six address registers, the capability lists (power management, MSI, MSI-X, PCI Express with link speed, width and "link active"), and the SMMU's global control register. From the chip's own registers, through region 2: the transmit configuration register (the version), the command register, the PHY status byte. It reads the MAC address registers only to say "set" or "all zero"; the address itself is not printed.
3. After leaving UEFI, **without touching the port's registers**: ask the BPMP whether clock 172 is on and what state power domain 13 is in. Two more permitted requests, read-only.
4. Only if the BPMP says power on and clock on: read the same ECAM fields again and print whether they still answer and whether the link is still active.

Why step 3 comes before step 4: a register read in a block whose clock is stopped or which is held in reset may never return, or may raise a fault. The source says the block will be exactly so. So the kernel asks the one party that knows, and reads only when the answer allows it.

Each first access prints a `>>` line beforehand, as elsewhere in the board code, so a hang names its cause.

*Alternative:* skip the probe and write the bring-up code straight away. Rejected: it is the large branch, and the probe may show a cheaper one.

### D2. Three ways to a live port; the probe picks

| | Way | Size | Depends on |
|---|-----|------|-----------|
| A | **Found alive.** The probe finds the port powered, linked and configured after the handover (the firmware on the board differs from the source, or an ACPI table is installed) | small | nothing |
| B | **Kept alive.** Before leaving UEFI the loader installs a small, valid, empty ACPI root table in memory. The firmware's shutdown step looks only for that entry and then leaves the ports alone. Nothing is stored; a power cycle undoes it | small, one visit to try | a detail of NVIDIA's source that a firmware update may change; other firmware drivers may also act differently at the handover when they see the entry |
| C | **Brought up by us.** After the handover: power domain on, controller enabled at the BPMP, clock on, resets released, the two lane PHYs set up, port registers programmed, ECAM and one memory window configured, link training started, the chip's reset line released, wait for the link, give the chip bus numbers and addresses | large: its own change | the BPMP's permitted list grows by writes (power, clock, reset, lane controller); lane PHY registers; the chip's supply rail |

Decision:

- Visit 2 answers A. If A holds, go on.
- If not, visit 3 tries B, with the probe's step 4 as the test, and compares everything that already works (fan, tick, BPMP, screen, files read from the stick, GPU build) with and without the table entry. B is acceptable for reaching the first milestones because it is not permanent and is one small, well-marked piece of loader code. It is not acceptable as the final answer for a board that must be containable: a later firmware may behave otherwise, and a contained guest does not own the port anyway.
- C is written as a separate change, `tegra234-pcie-root-port-v1`, when visit 2 or 3 shows it is needed or when the owner wants B replaced. This change's board stages then wait for it; all PC-side work goes on.

**Estimate for C, honestly:** Linux's driver for this port is about 2,500 lines on top of a shared DesignWare layer; EDK2's is about 2,600. Our subset (one port, one device, no hot-plug, no power saving, no MSI, lowest link speed is enough for a gigabit chip) is perhaps 1,200 to 1,800 lines of Rust with a register model and tests, and three to five board visits. Its risks: the chip's 3.3 V rail may be switched by a pin we would have to drive (assumed always-on on the module; not known); the lane PHY set-up and the reference clock have many board-specific bits; a wrong BPMP power or reset request can disturb other ports, among them the NVMe drive's. None of it is permanent.

*Alternative for B:* change the firmware's setting from device tree to ACPI in its menu. Rejected: it is stored on the board, and the board's own Linux may not boot with it.

*Alternative:* use UEFI's own network service. Rejected: it ends at the handover, and it is Realtek's binary, not our driver.

### D3. Layers: the chip driver in `net`, the SoC in `arch/aarch64`

- `net::rtl8168` (new; Layer 1): the driver, generic over a small trait for "read or write a register of 8, 16 or 32 bits", "memory barrier", "now" and DMA memory handed in by the caller. No addresses of this SoC, no `unsafe` register access. The same pattern as `kernel/src/tegra234/bpmp.rs` and its `Channel` trait. It runs unchanged against the register model on a PC.
- `net::netif` (new; Layer 1): the interface layer (D10).
- `arch/aarch64` (Layer 2): the probe, mapping checks, the ECAM reader, the real register access, DMA memory, the polling hooks, the board features `pcie-probe` and `orin-net`. It gains a dependency on `net`. Downward, so allowed by `docs/architecture.md`.
- `kernel/src/tegra234` (Layer 0): the two read-only BPMP questions for the port's clock and power domain, on the permitted list for builds with `pcie-probe` or `orin-net`.

The old `net/src/rtl8169.rs`, its feature and its test file are removed in the same pull request that adds the new driver, so there is never a time with two.

*Alternative:* a new crate for PCI. Rejected for now: one device behind one port does not need a bus framework. The ECAM reader is a small module with a hard limit (bus 0 and bus 1, device 0, function 0).

### D4. Configuration space: read through ECAM, write almost nothing

The reader takes (bus, device, function, offset) and refuses anything but the port (0:0.0) and the chip (1:0.0), any offset beyond 4 KiB, and any access before the mapping check passed. Capability lists are walked with a step limit and a visited set, because a list read from a device may loop.

Writes in ways A and B are limited to the chip's command register: memory access on, bus mastering on, legacy interrupt off. The address registers are used as found; they are checked to lie inside the port's device memory window and not to overlap, and the kernel refuses to go on otherwise. Nothing else in configuration space is written: no address sizing (which writes all-ones to the address registers), no power-state change, no vital-product-data access.

### D5. The driver's start-up, from facts

All register names and numbers below are from `r8169_main.c` (Linux v6.12) unless marked.

1. **Identify.** Read the transmit configuration register, take bits 20 to 31, look the version up in a table. Unknown version: say so with the number, and stop. First table entry: XID `541` (RTL8168H), plus whatever visit 1 shows.
2. **Stop.** Mask all interrupts, acknowledge any pending, clear receiver and transmitter enable. Then set the reset bit in the command register (`0x37`, bit 4) and wait until the chip clears it. Linux allows 100 tries of 100 µs; our limit is 100 ms by the counter that always runs.
3. **MAC address.** Read six bytes from the address registers at `0x00` to `0x05`. Reject all-zero, all-ones and multicast addresses. It is never written (D8).
4. **Rings.** One receive ring and one transmit ring of 256 entries of 16 bytes, each ring starting on a 256-byte boundary; one buffer of 2,048 bytes per entry. The last entry carries the end mark (bit 30). Receive entries are handed to the chip (bit 31) with the buffer size in the low bits.
5. **Program.** Unlock the configuration registers (`0x50` = `0xC0`); set the largest receive size (`0xDA`) to the buffer size and the largest transmit size (`0xEC`); write both ring addresses, high half first (`0x24`/`0x20`, `0xE8`/`0xE4`); set the C+ command register (`0xE0`) for 64-bit addresses without checksum or VLAN handling; set receive configuration (`0x44`) to accept frames for our address and broadcast, plus multicast for IPv6 neighbour discovery, never all frames; set transmit configuration (`0x40`); lock again (`0x50` = `0x00`).
6. **Version settings.** Linux writes about thirty further values for this chip version (to the PCIe-side PHY, to extended registers and to "MAC OCP" registers) before it enables traffic. They are facts about the chip, and several look necessary (buffer thresholds, clearing a receive gate). They go into one table per version, each row with its source line and a word on what it is for where known. Rows that are power saving only (ASPM, EEE) are left out and the features stay off.
7. **PHY.** Through the chip's PHY access register (`0xB8`: write address and data, wait for the ready bit with a limit): read the ID, start auto-negotiation advertising 10, 100 and 1000 Mb/s, leave energy-saving modes off. No patch is loaded (D7).
8. **Enable** receiver and transmitter (`0x37`, bits 3 and 2). Interrupts stay masked while polling (D9).
9. **Link.** The PHY status byte (`0x6C`) gives link, speed and duplex. No link is not an error: the driver reports "down" and keeps polling it once a second.

Every wait in these steps has a limit in time, and a limit that is reached returns an error that names the step. Between steps that may take long (reset, PHY, negotiation, which can take three seconds) control returns to the caller, so start-up is a small state machine driven by the poll, not one long call.

In way B the firmware's own driver has used the chip before us. We do not rely on anything it left: step 2 resets the chip.

### D6. DMA memory

- **Where from:** one block from the board's heap region, allocated once at start-up and never freed: 2 rings of 4 KiB and 512 buffers of 2 KiB, about 1.1 MiB, in whole pages, aligned to 4 KiB. A build-time check ties ring size, entry size and alignment together, so the old file's mistake cannot come back.
- **Addresses:** the kernel runs on UEFI's tables, which map memory at its physical address; the port has no `dma-ranges`; so with the SMMU letting traffic through, the address the chip must be given equals the physical address. The driver does not compute it: the board layer hands it "CPU pointer, bus address, length" triples, so a later SMMU mapping changes one place. The board's memory reaches above 4 GiB, so 64-bit addressing is switched on.
- **Cache:** the device tree marks the port `dma-coherent`, so no cache flushing is planned. This is checked rather than believed: a board test sends and receives known patterns and compares them (visit 4). If it fails, `cache.rs` already has the two operations needed.
- **Ordering:** descriptor words are read and written with volatile accesses, in the order "address, then length and flags, then ownership last", with a memory barrier before the transmit-poll register is written and after ownership is read.
- **Copies:** receive copies each frame out of its DMA buffer into a buffer of the interface layer before any parsing, and hands the DMA buffer back at once. So the parsers never look at memory the chip can still change. Transmit copies in. No zero-copy in this change.

### D7. No firmware patch

The driver has no code to load one. What may be lost, from the sources: the patch adjusts the PHY (signal parameters and fixes Realtek does not describe). The likely effects of its absence are a link that settles lower than 1000 Mb/s on some cables, or more receive errors. Both are measured: visit 4 records the negotiated speed and the error counters over a fixed transfer, on the cable that is in the board.

If 1000 Mb/s cannot be had without it, the owner decides between: live with 100 Mb/s (the chat endpoint needs a few kilobytes per second); or allow the file to be read from the USB stick at boot, like the GPU firmware, never committed, with a parser that treats it as untrusted input. The second is a new decision and a new task group, not part of this plan.

Note for the comparison: under Linux the board uses Realtek's driver, which may apply its own PHY settings. Visit 1 records whether it loaded a file.

### D8. Nothing permanent, by construction

The register interface the driver is given is not "write any offset". It is a set of named operations, and the following do not exist in it:

- any write to the MAC address registers `0x00` to `0x05`, or to the extended registers that hold the stored copy (`0xE0`, `0xE4` in that space);
- any value for register `0x50` other than "lock" (`0x00`) and "unlock configuration" (`0xC0`). The other modes of that register drive the EEPROM's pins;
- any access to the eFuse register, the flash register (`0x30`) or the vital-product-data capability;
- writing the PHY's ID or its one-time-programmable pages.

A test goes through every operation the interface offers and checks the offset and value sets against this list; the model on the PC also panics if such a write ever arrives, so every driver test checks it again. In configuration space the same holds through D4.

What is not covered: a chip fault, or a register whose side effect is not public. The chip's reset bit and a power cycle undo everything this driver sets.

### D9. Polling now, interrupts later

**Now:** interrupts stay masked at the chip. `poll()` is called from the idle loop and at operator boundaries, the two places where the cooling loop already runs. One call: read the interrupt status register and acknowledge it; take at most 64 received frames; reclaim finished transmit entries; send what the interface layer has queued, at most 64 frames; once a second read the link. Each call has a fixed upper bound of work and no waiting.

Cost: a frame waits until the next poll. Idle, that is the next tick or sooner (at most 1 ms). During inference it is one operator, which the thermal design already limits; the chat endpoint streams one piece per token, so a poll per token is enough. If nothing polls for a long time the ring fills (256 frames), the chip drops further frames and TCP repeats them. Nothing breaks; it is slow. The driver counts drops and overruns and shows them.

**Later, if measured latency asks for it:**

| Step | Gain | Cost |
|------|------|------|
| Drain the receive ring from the tick handler, bounded | at most 1 ms latency even during an operator | driver code in interrupt context; the ring and the queue need a lock-free hand-over |
| Legacy interrupt through the port (SPI 356) | wake from idle at once; no polling when idle | set up the port's interrupt registers; a handler shared with the port's own events |
| MSI (SPI 357) | what Linux uses; one cause per interrupt | program the port's MSI block and the chip's MSI capability; more configuration-space writes |

None of these is in the task list. They are named so the owner knows the price.

**The tick and the cooling loop** are not touched. The driver never disables interrupts, never waits in a loop without a limit, and is never called from the tick handler in this change.

### D10. The interface layer and what it serves

New module `net::netif`. One interface, one device. It owns: the device, our MAC, our addresses, the ARP and neighbour tables, the firewall, a small pool of frame buffers, and a clock value passed in on each poll.

Order of service, each a milestone the owner can see from another machine:

1. **Ping (M1).** ARP reply; ICMP echo reply over IPv4; neighbour advertisement and ICMPv6 echo reply over IPv6. All from parsers and builders that exist. New: the loop, the demultiplexing, checks that a frame is for us, rate limits.
2. **Health endpoint (M2).** `GET /health` over HTTP/1.1 on TCP. This needs TCP with data, which `net` does not have: delivery of received bytes in order, a send buffer, retransmission with a timer, the maximum segment size option, window handling, a listener that accepts a small fixed number of connections, and timeouts for idle and half-open connections. Deliberately simple: no congestion control beyond a fixed small window, no selective acknowledgement, no window scaling. A bench link at 1 Gb/s with a request of a few kilobytes does not need them, and each is a place for bugs. The existing state machine and header code are extended, not replaced. The HTTP server is new, `no_std`, with fixed limits on line, header and body sizes.
3. **Chat endpoint (M3).** `POST /v1/chat/completions` with streaming, served by the board's Granite session. The request and reply formats come from `llm-api-translation-v1`; the parts of them that live in `container` and need the standard library (JSON, the chat API glue) are moved to a `no_std` place first. Generation yields between tokens, and each yield polls the network.

**Addresses:**

- IPv6 link-local, derived from the MAC, always on. It needs no set-up and no server, so it is how M1 is first reached. The board also answers echo requests sent to the all-nodes group, so the other machine finds it with `ping -6 ff02::1%<its interface>` without anyone reading an address off the screen.
- IPv4: DHCP when a file on the USB stick says so or when there is no file; a static address when the file gives one. The file (`smallaios-net.txt`, a few `key=value` lines) is read through UEFI before the handover, like the model files. Addresses never live in the repository or in a build. Logs show addresses shortened; the line `show-addresses=yes` in the file prints them in full for that boot.
- The DHCP client state machine exists; its messages are sent as hand-built UDP frames by the interface layer. General UDP sockets are not part of this change.

**Firewall:** default drop. Allowed in: ARP, neighbour discovery, echo requests (rate-limited), DHCP replies while a request is open, TCP to the server's port. The board starts no connection of its own.

**What the comparison gains:** the same client script that times llama.cpp over HTTP can time SmallAIOS. The table's "none: no network driver" cells get numbers, and "at least" hosts and SmallAIOS are measured the same way. The engine times printed by the kernel stay, so the HTTP overhead on the board becomes visible too.

**Exposure:** the endpoints are plain HTTP without login. That is acceptable on a bench network only, and the board guide says so before the run instructions.

### D11. Input from the chip and the cable is untrusted

- **From the chip:** a receive descriptor's length is checked against the buffer size and the minimum frame size; first-and-last-segment bits must both be set (a frame spread over several buffers is dropped, since buffers are larger than any frame we accept); error bits drop the frame and count it; ring indices are kept by the driver and never taken from the chip; the PHY's answers are range-checked; a register that reads all-ones (device gone) stops the driver with a message instead of being parsed.
- **From the cable:** every frame goes through the parsers with its length. Parsers must not panic, read out of bounds, or allocate in proportion to a length field. Tables have fixed sizes and replace old entries. Replies are rate-limited, so the board cannot be made to flood the network.
- **Fuzzing:** new targets for (a) the receive path of the driver against the model, with descriptor contents and frame bytes from the fuzzer; (b) the interface layer's whole input function, frame in, frames out; (c) the TCP data path with segment sequences; (d) the HTTP request parser. The existing `fuzz_tcp_packet` and `fuzz_udp_packet` cover header parsing only.
- **Time:** every loop over device or network data has a count limit; every wait has a time limit.

### D12. The SMMU: read it, do not rely on it, do not claim it

A device that masters the bus can write wherever its addresses point. Today nothing stands between this chip and all of memory except the driver giving it the right addresses.

- The probe reads the SMMU's global control register and reports whether it translates, passes through or blocks unknown streams. The driver does not program it.
- If it passes through (expected): we say plainly in the guide that the chip is not confined.
- If it blocks stream `0x09`: receive would fail silently. Then this change stops at the board stage until `tegra-smmu-isolation-v1` can attach that stream, and the SMMU work is pulled forward.
- `tegra-smmu-isolation-v1` lists the PCIe stream IDs as `0x10` to `0x17`. The device tree says `0x09` for this port and `0x13` for the NVMe port. A task corrects that text.
- Under `smallaios-guest-containment-v1` the layer below SmallAIOS owns the second translation stage, and the DMA block of D6 is the only memory it has to open to this chip. That is why D6 keeps it in one block with its addresses handed in.

### D13. Testing without the board, and what each test proves

| Test | Proves | Does not prove |
|------|--------|----------------|
| **Register model on the PC.** A model of the chip as the facts describe it: reset bit, lock register, ring registers, descriptor ownership, PHY access with its ready bit, PHY status, receive filter. It has faults that can be switched on: reset never completes, PHY never ready, all-ones reads, bad lengths, ownership never returned, link flapping | Our logic against our reading of the facts: order of steps, limits, bounds, the never-written list, recovery | That the facts are right or complete. The model is written from the same sources as the driver, by us |
| **Interface layer and TCP on the PC**, with a loop-back device and with the model, including loss, reordering and duplication | Protocol behaviour, limits, timeouts | Timing on the board |
| **Fuzzing** (D11) | No panic or out-of-bounds access on hostile input | Correct protocol behaviour |
| **QEMU: ECAM reader** against the `virt` machine's own host bridge with any PCI device attached | The reader, capability walk and limits on a second, independent implementation of configuration space | Anything about the Tegra port |
| **QEMU: the stack end to end** through `rtl8139` in C+ mode, driven by a small test-only front end that shares the ring code (same descriptor format; ring address and command registers at the same offsets; transmit-poll at `0xD9` instead of `0x38`) | Ring handling, 64-bit addresses, barriers and DMA against QEMU's implementation; ARP, ping, TCP and HTTP from a real client (the test runner) in CI | The 8168's start-up, its PHY, its version settings. It is a relative, not the chip. The front end is test-only and is never built into a board image |
| **The board** | Everything else | — |

`e1000e`, `igb` and `virtio-net` would test the stack but none of the driver; `rtl8139` C+ tests the stack and the shared ring code, which is why it is chosen. If the front end turns out to cost more than a day or two, a `virtio-net` driver is the fallback for the end-to-end test, and the table above is corrected.

### D14. Stages and attended visits

Every visit is attended from power-on to power-off. Each ends at once on: a missing heartbeat, a temperature warning, a `FATAL` line, or the owner's word.

| Stage | Work | Visit | The owner sees | Ends when |
|-------|------|-------|----------------|-----------|
| 0a | Facts under Linux | **1** (Linux, owner types) | command output on the terminal | all commands have run; output kept outside the repository |
| 0b | Probe image | **2** | lines `[pcie]` before and after the handover: port up or down, IDs, link, chip version, SMMU state | the probe's last line, or 60 s |
| gate | A, B or C (D2) | **3**, only if A failed | the same lines with the table entry installed, and everything else still working | probe's last line; one more boot without the entry to compare |
| 1 | Driver, model, fuzz targets, QEMU tests (PC only; may start before visit 1) | — | CI results | — |
| 2 | Chip start-up on the board | **4** | chip version, link speed, MAC shown as "set", counters; a pattern test sent to and from a machine on the cable | link and pattern results printed |
| 3 | Interface layer | **5 — M1** | `ping` from the other machine is answered, IPv6 first, then IPv4 | 1,000 pings each, loss and times recorded |
| 4 | TCP data and HTTP | **6 — M2** | `curl` to `/health` answers; 1,000 requests; the cable pulled and put back | all answered or the failures explained |
| 5 | Chat endpoint | **7 — M3** | a chat request from the other machine streams Granite's answer; the comparison script runs | the script's runs are done |
| 6 | Soak | with 7 or separate | 30 minutes of mixed traffic beside an inference run: tick gaps, temperature, counters | 30 minutes or any stop condition |

Stage 1 does not wait for the board. Stages 2 to 6 wait for the gate.

## Linux visit

Typed by the owner on the board under its own Linux. All read-only. The output contains the MAC address, and may contain a device serial number built from it, so **it is kept outside the repository**; only the facts go into this file. The `sed` parts hide addresses on the way; look before saving anyway.

```sh
# 1. What the kernel said about the chip and the port
sudo dmesg | grep -i -E 'r8168|r8169|140a0000|pcie|smmu|firmware' \
  | sed -E 's/([0-9a-f]{2}[:-]){5}[0-9a-f]{2}/xx:xx:xx:xx:xx:xx/Ig'

# 2. Port and chip: every capability, and the raw configuration space
sudo lspci -s 0008:00:00.0 -vvv -xxxx | sed -E 's/(Serial Number) .*/\1 hidden/'
sudo lspci -s 0008:01:00.0 -vvv -xxxx | sed -E 's/(Serial Number) .*/\1 hidden/'
#    (the hex part may still hold the serial number: do not commit it)

# 3. The driver and the chip as it sees it
IF=$(basename /sys/bus/pci/devices/0008:01:00.0/net/*)
ethtool -i "$IF"
modinfo r8168 | grep -i -E '^(version|firmware|license|filename)'
ethtool "$IF" | grep -i -E 'speed|duplex|auto|link|advertised|port'
ethtool -k "$IF" | grep -E 'checksum|segmentation|scatter'
ethtool -g "$IF"; ethtool -c "$IF"; ethtool --show-eee "$IF"
ethtool -S "$IF"
sudo ethtool -d "$IF" | sed -E 's/([0-9a-f]{2}[:-]){5}[0-9a-f]{2}/xx:xx:xx:xx:xx:xx/Ig'
#    (the first six register bytes are the MAC address: hide them by hand)

# 4. Interrupt kind
grep -i -E "$IF|r8168|pcie|PCI-MSI" /proc/interrupts

# 5. Where things are mapped, and how the firmware described the hardware
sudo grep -i -E '140a0000|2a0[0-9a-f]0000|35[23][0-9a-f]{7}' /proc/iomem
ls /sys/firmware/acpi 2>/dev/null || echo "no ACPI tables: device-tree boot"
for n in pcie@140a0000 ethernet@2310000 ethernet@6800000 ethernet@6900000 \
         ethernet@6a00000 ethernet@6b00000; do
  printf '%s: ' "$n"; tr -d '\0' < "/sys/firmware/devicetree/base/bus@0/$n/status"; echo
done
ls /sys/firmware/devicetree/base/bus@0/pcie@140a0000/

# 6. Clock, power domain and SMMU while the port works
sudo grep -i -E 'pex2_c8|pex.*c8|plle|uphy' /sys/kernel/debug/clk/clk_summary
sudo grep -i -E 'pcie|pex' /sys/kernel/debug/pm_genpd/pm_genpd_summary
cat /sys/kernel/iommu_groups/51/type
sudo dmesg | grep -i -E 'iommu|smmu' | head -40
```

Not to be run: `ethtool -e`, `-E`, `-f`, `-s`, `-t` or `-r` (they read through or write the EEPROM, flash, change settings, run an offline test or restart negotiation); `setpci`; Realtek's own tools; anything that takes the interface down.

What we want out of it: the driver's version line with the chip name and number; whether a firmware file was loaded; link capability and state of port and chip; MSI or MSI-X; the device serial number capability present or not; the six address registers; the status of the SoC's own Ethernet nodes; the clock rate; the IOMMU group type.

## Risks / Trade-offs

- [The port is off after the handover and B does not work] → C, as its own change; this change's PC work is not lost, its board stages wait.
- [B changes something else at the handover] → visit 3 compares the working features with and without it; any difference ends B.
- [A read of a dead block hangs the kernel] → BPMP is asked first; each first access is announced; the probe is its own image.
- [The chip version is not 8168H] → the version table is keyed by what the chip says; an unknown version stops with its number; visit 1 tells us before any driver code is written for the wrong one.
- [The link stays at 100 Mb/s without the patch] → measured in visit 4; owner decision (D7).
- [The SMMU blocks the chip's stream] → read by the probe; stop and pull the SMMU work forward (D12).
- [The chip writes outside its buffers] → not preventable here. One fixed block, correct sizes checked at build time, and a canary pattern around the block that the soak test checks.
- [Frames from the cable crash a parser] → fuzzing before the cable is used; copy-out before parsing; fixed-size tables.
- [Polling starves during a long operator] → drops are counted and shown; the measured numbers decide about D9's later steps.
- [TCP is more work than it looks] → it is the largest software item in the plan and is cut down on purpose (D10). M1 does not need it.
- [The comparison is not like for like] → the board has a simpler TCP and no patch; the report says so beside the numbers.
- [Private data in logs] → MAC and addresses are masked by the kernel's own printing except on request; raw visit output stays outside the repository; a task checks the diff for address patterns before each commit.
- [The model and the driver share a misreading] → the QEMU relative and the board are the independent checks; the first board visit for the driver has a narrow question for that reason.

## Migration Plan

- `net/src/rtl8169.rs` and the `rtl8169` feature are removed when the new driver lands; no build references the driver. The `tegra-net` feature stays, because `ci/test-matrix.toml` uses it to switch on the DHCP and static-address tests: it then names the new driver instead. `net/tests/integration_tegra_net.rs` is rewritten against the new driver and the model in the same pull request, so the test count of that group does not fall.
- Board images get the driver only with the feature `orin-net`. Without it nothing in this change is built in and the image behaves as today. Rollback is building without the feature.
- The probe is its own feature and its own image, never the normal one.

## Open Questions

Decisions for the owner. Work can start on stage 0 and stage 1 without them; each is needed by the stage named.

1. **May we try way B (keep the port alive with a temporary table entry in memory)?** Needed after visit 2 if the port is found off. *Recommendation: yes, as a step to the first milestones, and plan C as its own change afterwards.* It writes nothing to the board.
2. **If C is needed, is it wanted now or after M1 via B?** *Recommendation: after M1.* The driver and the stack can be proven first; C is then the only unknown in its own change.
3. **If the link will not reach 1000 Mb/s without Realtek's PHY patch: accept 100 Mb/s, or allow the file on the USB stick?** Needed after visit 4. *Recommendation: accept 100 Mb/s; it is far more than the chat endpoint needs, and it keeps the board free of blobs for networking.*
4. **Is the board's network a bench network where plain HTTP without login is acceptable?** Needed before visit 6. *Recommendation: yes for the bench; nothing else until TLS and login exist on the board.*
5. **Should TCP with data and the HTTP server stay in this change, or move to their own?** *Recommendation: keep them here up to the health endpoint, because a driver is not proven until TCP has run over it; if stage 4 grows past its estimate, split the chat endpoint off.*
6. **Is a test-only front end for QEMU's `rtl8139` worth a day or two, to get the stack and the ring code tested end to end in CI?** *Recommendation: yes.* Without it nothing in CI sends a frame through code that will run on the board.
7. **Realtek chip or the SoC's own MAC?** Looked up: on this module the socket is wired to the Realtek chip; the SoC's MACs are not brought to a socket on this carrier (visit 1 confirms their device-tree status). *Recommendation: the Realtek chip; there is no alternative on this hardware.*
8. **IPv4 address: DHCP or static?** *Recommendation: IPv6 link-local for the first ping (no set-up), DHCP by default for IPv4, a static address from the stick file when wanted.*

## Sources

- [Linux v6.12 `r8169_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_main.c), [`r8169_phy_config.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_phy_config.c), [`r8169_firmware.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_firmware.c) — registers, version table, firmware names, start-up order
- [Realtek `r8168` (GPL), mirror, `r8168_n.c`](https://github.com/mtorromeo/r8168/blob/master/src/r8168_n.c) — Realtek's names for the chip versions and firmware files
- [Linux v6.12 `tegra234.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234.dtsi) and [`tegra234-p3768-0000+p3767.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234-p3768-0000%2Bp3767.dtsi) — port 8, its blocks, windows, lanes, interrupts, stream ID
- Linux v6.12 headers: [`tegra234-clock.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/clock/tegra234-clock.h), [`tegra234-reset.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/reset/tegra234-reset.h), [`tegra234-powergate.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/power/tegra234-powergate.h), [`tegra234-mc.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/memory/tegra234-mc.h), [`bpmp-abi.h`](https://github.com/torvalds/linux/blob/v6.12/include/soc/tegra/bpmp-abi.h)
- [Linux v6.12 `pcie-tegra194.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/pci/controller/dwc/pcie-tegra194.c) — order of the port's bring-up, for sizing way C
- [edk2-nvidia `r36.4.5`, `PcieDWControllerDxe/PcieControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/PcieDWControllerDxe/PcieControllerDxe.c) — ECAM set-up, shutdown at the handover; [`Jetson.defconfig`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/Jetson/Jetson.defconfig) and [`NVIDIA.fvmain.fdf.inc`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/NVIDIA.fvmain.fdf.inc) — which drivers the firmware contains
- [NVIDIA forum: "Enable Ethernet Controller in Orin NX 8GB Devicetree"](https://forums.developer.nvidia.com/t/enable-ethernet-controller-in-orin-nx-8gb-devicetree/286982) — the chip is on the module, on controller 8
- [Jetson Orin NX and Orin Nano Design Guide DG-10931-001](https://www.mouser.com/pdfDocs/Jetson_Orin_NX_Series_and_Orin_Nano_Series_Design_Guide_DG-10931-001_v11.pdf) — Ethernet pins of the module (search result only)
- [Jetson Linux Developer Guide r36.4, Orin NX and Nano adaptation](https://docs.nvidia.com/jetson/archives/r36.4/DeveloperGuide/HR/JetsonModuleAdaptationAndBringUp/JetsonOrinNxNanoSeries.html) — lane configurations
- [QEMU v10.2.1 `hw/net`](https://github.com/qemu/qemu/tree/v10.2.1/hw/net) and [`rtl8139.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/rtl8139.c) — which network chips QEMU models; C+ mode registers
- [Seeed reComputer J401 schematic](https://files.seeedstudio.com/wiki/J401/reComputer_J401_SCH_V1.0.pdf) — one "RJ45 GbE" block on the carrier (search result only)
- User reports on running without the PHY patch: [NanoPi R4S image without the file, link at 1 Gb/s](https://github.com/oemaix/janus-os/issues/5); [Debian note, link at 100 Mb/s](http://www.maibun.org/~nt/technicalnote/debian11/A68N.html) (search result only)
- [Issue in another hobby kernel reporting this chip after a UEFI boot on an Orin Nano](https://github.com/SLM-OS/SLM-Operating-System/issues/1347) — chip naming and the address of region 2; no code read
