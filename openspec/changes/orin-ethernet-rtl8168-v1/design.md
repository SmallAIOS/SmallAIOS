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
| The Realtek chip is on the Orin NX module, not on the carrier. NVIDIA staff: "the PHY is built-in inside the module and it is a PCIe based card from Realtek", "that one is on PCIe controller #8", and "There is only PCIe/USB interface you can use for ethernet card on Orin NX/Nano" (so no MAC of the SoC reaches the module's connector) | source: NVIDIA forum (read) |
| The carrier supplies only the transformer and the socket | assumed: design guide DG-10931 and the J401 schematic were found by search but did not load. Task 1.4 reads them |
| Controller 8 in the device tree: `pcie@140a0000`, two lanes (`p2u_gbe_2`, `p2u_gbe_3`), commented "C8 - Ethernet" | source: Linux v6.12 `tegra234-p3768-0000+p3767.dtsi`. That file is for NVIDIA's own carrier; that the J401 carrier matches it is assumed (visit 1 lists the node) |
| The same node names two supplies for the port: a 1.8 V control supply (`vdd_1v8_ao`), and a 3.3 V supply `vdd_3v3_pcie` that is a regulator switched by a pin (always-on GPIO AA.05, active high) | source: same file. Whether this board switches the chip's supply the same way, and what state the firmware leaves the pin in, is not known (visit 1 reads the regulator and the pin) |
| Its register blocks: control ("appl") at `0x140a0000` (128 KiB); configuration window at `0x2a000000`; address translation at `0x2a040000`; port registers ("dbi") at `0x2a080000`; ECAM at `0x35_3000_0000` (256 MiB) | source: `tegra234.dtsi` |
| Device memory window: PCI addresses from `0x4000_0000` appear to the CPU at `0x35_2800_0000` (128 MiB, not prefetchable) | source: `tegra234.dtsi` |
| Clock `PEX2_C8_CORE` = 172; resets `PEX2_CORE_8` = 25 and `PEX2_CORE_8_APB` = 26; power domain `PCIEX4CA` = 13; BPMP controller number 8; interrupts SPI 356 (port, also carries the legacy pin) and SPI 357 (MSI) | source: `tegra234.dtsi` and the three `dt-bindings` headers |
| SMMU: the port's traffic is tagged with stream ID `0x09` (`TEGRA234_SID_PCIE8`) on the SMMU at `0x8000000`. The node is marked `dma-coherent` and has no `dma-ranges` | source: `tegra234.dtsi`, `tegra234-mc.h` |
| Neither driver chooses the chip version from the PCI revision. Linux takes bits 20 to 31 of the transmit configuration register, keeps them under the mask `0xfcf` (the "XID"), and compares under `0x7cf` with a table | source: `r8169_main.c` |
| Revision 15 with ID `10ec:8168` is a chip of the RTL8168H / RTL8111H family | assumed: user reports only, among them another hobby kernel on an Orin Nano ("10ec:8168 rev 15, RTL8168H/8111H"). No source read ties the revision to the family. Settled by the Linux visit |
| Within that family Linux v6.12 knows two XIDs, `541` (RTL8168H) and `6c0` (which Realtek calls RTL8168M), and treats both as its version 46. XID `540` is in the table but switched off; such a chip is refused as unknown | source: `r8169_main.c` |
| Realtek's driver tells five variants apart: methods 29 and 30 by the version bits, methods 35 and 36 by a further register (MAC OCP `0xD006`) on what would otherwise be method 30, and method 37 for the RTL8168M | source: `r8168_n.c` (a mirror of Realtek's release; the board's copy may be a different release) |
| Which variant is on the board | not known. Assumed XID `541` until visit 1 |
| For version 46 Linux asks for the file `rtl_nic/rtl8168h-2.fw`. It holds writes to the PHY. If the file is missing Linux carries on | source: `r8169_main.c`, `r8169_firmware.c` |
| Realtek's own driver, which the board uses, names files `rtl8168h-1.fw` to `rtl8168h-4.fw` for methods 29, 30, 35 and 36, but only uses files when built with a special option. Built the usual way it carries the PHY patch inside its source as tables of register writes, one routine per variant (none for method 36), and writes them at start-up unless the PHY already reports the patch's version number | source: `r8168_n.c` |
| So under the board's Linux the chip most likely runs with a patch, loaded without any file and without a kernel message | assumed, from the row above. Visit 1 reads the driver's own status (`hw_ram_code_ver`, `sw_ram_code_ver`) |
| The patch lives in the PHY until the PHY loses power; a warm restart from Linux, or the firmware's own Realtek driver, may leave one in place | assumed: inferred from the driver's "already has this version" test. No source states how long it lasts |
| After the patch file, Linux writes about ten further PHY settings for this version that are plain register facts (tuning parameters, two calibration values read from the chip and written back, power-saving modes off) | source: `r8169_phy_config.c` |
| Without the file, reports differ: one board links at 1000 Mb/s, another only at 100 Mb/s | source: two user reports; weak evidence. Settled on our board |
| The chip can take 64-bit memory addresses: Linux allows them from version 18 on, and writes both halves of each ring address. v6.12 defines a "dual address" bit in the C+ command register but never sets it | source: `r8169_main.c`. That no further switch is needed is assumed until the pattern test of visit 4 |
| Descriptors are 16 bytes; a ring's start address must be a multiple of 256; the last entry carries an end mark | source: `r8169_main.c` |
| The address registers at `0x00` hold the address after a reset | assumed. For this version Linux first reads the copy in the extended registers and falls back to `0x00` only if that is unusable (`r8169_main.c`, `rtl_init_mac_address`). Our driver reads `0x00` only and stops if it is unusable. Visit 4 |
| A PHY without a patch gives `0` as its patch word | assumed; no source says so. The driver always prints the word. Visit 4, cold boot |
| The chip does not say how many frames it lost when no buffer was free; it only raises a status bit (`0x3e`, bits 4 and 6) | source: `r8169_main.c`. It also keeps totals that it writes to memory on request; the driver does not ask for them. Its "overruns" count polls that saw the bit. Task 3.15 adds the number of frames |

### What the firmware does with the port

| Fact | Mark |
|------|------|
| NVIDIA's UEFI contains a driver for these root ports, the standard PCI bus driver, a Realtek network driver (`RtkUndiDxe`, built in when `CONFIG_NETWORKING_DEVICE_REALTEK=y`, which the Jetson build sets), and network boot | source: edk2-nvidia `r36.4.5`, `Jetson.defconfig`, `NVIDIA.fvmain.fdf.inc` |
| That Realtek driver is a binary from Realtek | assumed: the build names it by a path (`Drivers/Realtek/…`) that is not in the open tree |
| On a Tegra234 that driver switches on hardware ECAM for each port it starts, at the address the device tree gives | source: `PcieDWControllerDxe/PcieControllerDxe.c` |
| **At `ExitBootServices` the driver shuts each port down unless an ACPI table is installed:** it sends the link-off message, puts both resets on, stops the clock, tells the BPMP the controller is off, and switches the power domain off. The test is only "does the system table hold an entry with the ACPI 2.0 identifier"; the entry's content is not looked at | source: same file, functions `OnExitBootServices` and `UninitializeController` |
| The same test decides other things at the handover: the exit step shared by NVIDIA's controller drivers (which otherwise switches their power domains off, stops their clocks and resets them), the USB host controller driver ("Leave USB active for ACPI boot"), the USB device controller driver, and the display driver's rule for leaving the screen running | source: `r36.4.5`: `DeviceDiscoveryDriverLib.c`, `XhciControllerDxe.c`, `XusbControllerDxe.c`, `NvDisplayControllerDxe.c` |
| The shutdown code does not touch the port's 3.3 V supply | source: `UninitializeController` has no regulator call. What state the supply is in afterwards is not known |
| The BPMP can be asked whether a clock is on and what state a power domain is in. It cannot be asked whether a reset is on: its reset request knows "put on", "release", "pulse" and "highest number" only | source: `bpmp-abi.h` |
| The board boots with a device tree: the kernel finds one in UEFI's table | code: `arch/aarch64/src/boot_uefi.rs` |
| Whether an ACPI table is installed as well | assumed not; the probe prints it |
| The board's firmware is L4T 36.4.7; the nearest published source is tag `r36.4.5` | board; source. The probe confirms the behaviour, not the tag |
| Whether UEFI starts port 8 and the Realtek chip on a boot from the USB stick, and whether it gives the chip its memory addresses | not known. The port is started when the firmware connects its driver to it, and the Jetson build has "quick boot" on (`CONFIG_BOOT_QUICK_BOOT_ENABLED=y`), which is assumed to connect only what the chosen boot entry needs. The probe asks the firmware and prints the answer |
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
| The board build masks the CPU's asynchronous abort (SError) when it takes over from UEFI, "nothing can handle one yet". A bus error on a register read may arrive as exactly that, and would then stay pending and unseen | code: `arch/aarch64/src/uefi_el1.rs` |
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

1. Before leaving UEFI, ask the firmware and not the hardware: is an ACPI table installed; does the firmware list a PCI device in segment 8 (its PCI service gives the location, the IDs and the six regions, and reads configuration space for us); is a network service bound to it. If the firmware lists no device there, it has not started the port. That is a finding, and step 2 is skipped: a port nobody started may be without clock, and a raw read of it may hang.
2. Before leaving UEFI, only if step 1 found the chip and the blocks are mapped as device memory: through ECAM, the port's and the chip's IDs, class, command and status, bus numbers, the six address registers, the capability lists (power management, MSI, MSI-X, PCI Express with link speed, width and "link active"). The chip's own registers through region 2 are read only if its command register shows memory access switched on (otherwise the port answers such a read with a bus error): the transmit configuration register (the version), the command register, the PHY status byte. The MAC address registers are read only to say "set" or "all zero"; the address itself is not printed. Separately, with its own mapping check: the SMMU's global control register.
3. After leaving UEFI, **without touching the port's registers**: ask the BPMP whether clock 172 is on and what state power domain 13 is in. Two more permitted requests, read-only.
4. Only if the BPMP says power on and clock on: one read of the port's control block first; then the same ECAM fields of the port; then, only if the port says "link active", those of the chip; then, only if the chip's memory access is on, its command register, to print whether the firmware left the receiver or transmitter running.

Why step 3 comes before step 4: a register read in a block whose clock is stopped or which is held in reset may never return, or may raise a fault. The source says the block will be exactly so. So the kernel asks the one party that knows, and reads only when the answer allows it.

What the BPMP's answer does not cover: the two resets, which it cannot be asked about (facts table). In the firmware's shutdown, resets, clock and power go off together, so "power on, clock on" stands in for "not in reset". That is an inference, so step 4 is guarded twice more:

- Every probe read is a *marked read*: if the CPU takes a synchronous fault on it, the fault handler returns "no answer" to the probe instead of stopping the kernel, and the probe prints that and ends.
- The board build masks the asynchronous abort (facts table). After each first read of a block the probe reads the CPU's "abort pending" flag (`ISR_EL1`, bit A; from the Arm architecture manual, to be confirmed in QEMU) and prints it. A pending abort ends the probe: the value just read is not trusted.

A read that simply never returns cannot be caught. That is why each first access prints a `>>` line beforehand, as elsewhere in the board code, so a hang names its cause, and why the visit is attended.

*Alternative:* skip the probe and write the bring-up code straight away. Rejected: it is the large branch, and the probe may show a cheaper one.

### D2. Three ways to a live port; the probe picks

| | Way | Size | Depends on |
|---|-----|------|-----------|
| A | **Found alive.** The probe finds the port powered, linked and configured after the handover (the firmware on the board differs from the source, or an ACPI table is installed) | small | nothing |
| B | **Kept alive.** As its last step before leaving UEFI the loader installs a small, valid, empty ACPI root table in memory. The firmware's shutdown step looks only for that entry and then leaves the ports alone. Nothing is stored; a power cycle undoes it | small to write; one visit to try; wide in effect (below) | the firmware having started the port at all; a detail of NVIDIA's source that a firmware update may change; every other firmware driver that makes the same test |
| C | **Brought up by us.** After the handover: power domain on, controller enabled at the BPMP, clock on, resets released, the two lane PHYs set up, port registers programmed, ECAM and one memory window configured, link training started, the chip's reset line released, wait for the link, give the chip bus numbers and addresses | large: its own change | the BPMP's permitted list grows by writes (power, clock, reset, lane controller); lane PHY registers; the chip's supply rail |

Decision:

- Visit 2 answers A. If A holds, go on.
- If not, visit 3 tries B, with the probe's step 4 as the test, and compares everything that already works (fan, tick, BPMP, screen, files read from the stick, GPU build, idle temperature) with and without the table entry. B is acceptable for reaching the first milestones because it is not permanent and is one small, well-marked piece of loader code. It is not acceptable as the final answer for a board that must be containable: a later firmware may behave otherwise, and a contained guest does not own the port anyway.

**What B changes besides port 8** (source: `r36.4.5`, facts table). The firmware makes the same "is there an ACPI entry" test in the exit step shared by its controller drivers, in the USB host and USB device controller drivers and in the display driver. With the entry present:

- every block those drivers used stays powered, clocked and out of reset, not only port 8. Today they are switched off and SmallAIOS switches on what it needs;
- the USB host controller is left active on purpose;
- the screen is left running if a display mode is active, instead of by the device-tree rule used today. The boot screen may behave differently.

Not known, and the reason B needs its own attended visit: whether the drivers above those (USB, NVMe, the Realtek network driver) still stop their devices' memory traffic at the handover when the power-down is skipped. A device left running would go on writing into memory that then belongs to the kernel. Upstream EDK2's drivers are believed to stop their devices themselves at the handover (from memory, not read for this build). So in visit 3 the probe also prints, after the handover, whether the chip's receiver and transmitter are still enabled, and it lays a pattern over a block of free memory right after the handover and checks it again before it ends.

Other firmware code tests for the entry earlier (device-tree fix-ups made for the operating system at "ready to boot"). Installing the entry as the very last step before the handover leaves those as they are today. The installation itself may allocate memory, so it comes before the final memory-map read.

**If the firmware never started the port** (probe step 1), B has nothing to keep alive. The loader would then first ask the firmware to connect its drivers to that port (a standard UEFI call; nothing is stored), let it train the link and assign the regions, and then apply B. This is "B2". It makes the firmware's Realtek driver touch the chip, which may leave a PHY patch in it (D7).
- C is written as a separate change, `tegra234-pcie-root-port-v1`, when visit 2 or 3 shows it is needed or when the owner wants B replaced. This change's board stages then wait for it; all PC-side work goes on.

**Estimate for C, honestly.** Measured: Linux's driver for this port is 2,510 lines on top of a shared DesignWare layer and a separate lane-PHY driver; EDK2's is 2,607 lines plus 469 for the lane PHYs and 284 for the lane-group set-up. Estimated, not measured: our subset (one port, one device, no hot-plug, no power saving, no MSI, lowest link speed is enough for a gigabit chip) is 1,500 to 2,500 lines of Rust with a register model and tests, and four to eight board visits. It is the largest and least certain item in the whole plan. Its risks: the device tree names a pin-switched 3.3 V supply for this port, so we may have to drive a GPIO (facts table); the chip's reset line and the reference clock are pins and settings the firmware sets up and we have not traced; the lane PHY set-up has many board-specific bits; the BPMP's permitted list grows from questions to changes (power, clock, resets, lane controller), and a wrong one of those can disturb other ports, among them the NVMe drive's. None of it is permanent, but a mistake can hang a boot. C gets its own proposal, its own safety list and its own owner decision.

*Alternative for B:* change the firmware's setting from device tree to ACPI in its menu. Rejected: it is stored on the board, and the board's own Linux may not boot with it.

*Alternative:* use UEFI's own network service. Rejected: it ends at the handover, and it is Realtek's binary, not our driver.

### D3. Layers: the chip driver in `net`, the SoC in `arch/aarch64`

- `net::rtl8168` (new; Layer 1): the driver, generic over a small trait for "read or write a register of 8, 16 or 32 bits", "memory barrier", "now" and DMA memory handed in by the caller. No addresses of this SoC, no `unsafe` register access. The same pattern as `kernel/src/tegra234/bpmp.rs` and its `Channel` trait. It runs unchanged against the register model on a PC.
- `net::netif` (new; Layer 1): the interface layer (D10).
- `arch/aarch64` (Layer 2): the probe, the question to the firmware, mapping checks, the marked read, the ECAM reader, the real register access, DMA memory, the polling hooks, the board features `pcie-probe` and `orin-net`. It gains a dependency on `net`. Downward, so allowed by `docs/architecture.md`.
- `kernel/src/tegra234` (Layer 0): the two read-only BPMP questions for the port's clock and power domain, on the permitted list for builds with `pcie-probe` or `orin-net`.

The old `net/src/rtl8169.rs`, its feature and its test file are removed in the same pull request that adds the new driver, so there is never a time with two.

*Alternative:* a new crate for PCI. Rejected for now: one device behind one port does not need a bus framework. The ECAM reader is a small module with a hard limit (bus 0 and bus 1, device 0, function 0).

### D4. Configuration space: read through ECAM, write almost nothing

The reader takes (bus, device, function, offset) and refuses anything but the port (0:0.0) and the chip (1:0.0), any offset beyond 4 KiB, and any access before the mapping check passed. Capability lists are walked with a step limit and a visited set, because a list read from a device may loop.

Writes in ways A and B are limited to the chip's command register, in two steps. First: memory access on, legacy interrupt off, **bus mastering off**. Then the driver stops and resets the chip and gives it its own rings (D5, steps 2 to 5). Only then: bus mastering on. So the chip can never write to memory through addresses the firmware gave it. The address registers are used as found; they are checked to lie inside the port's device memory window and not to overlap, and the kernel refuses to go on otherwise. Nothing else in configuration space is written: no address sizing (which writes all-ones to the address registers), no power-state change, no vital-product-data access.

### D5. The driver's start-up, from facts

All register names and numbers below are from `r8169_main.c` (Linux v6.12) unless marked.

1. **Identify.** Read the transmit configuration register, take bits 20 to 31 under the mask `0xfcf`, look the version up in a table. Unknown version: say so with the number, and stop. First table entry: XID `541` (RTL8168H), plus whatever visit 1 shows. The further register that Realtek's driver uses to tell newer variants apart (facts table) is read and printed, so the log names the variant even where the settings are the same.
2. **Stop.** Mask all interrupts, acknowledge any pending, clear receiver and transmitter enable. Then set the reset bit in the command register (`0x37`, bit 4) and wait until the chip clears it. Linux allows 100 tries of 100 µs; our limit is 100 ms by the counter that always runs.
3. **MAC address.** Read six bytes from the address registers at `0x00` to `0x05`. Reject all-zero, all-ones and multicast addresses. It is never written (D8).
4. **Rings.** One receive ring and one transmit ring of 256 entries of 16 bytes, each ring starting on a 256-byte boundary; one buffer of 2,048 bytes per entry. The last entry carries the end mark (bit 30). Receive entries are handed to the chip (bit 31) with the buffer size in the low bits.
5. **Program.** Unlock the configuration registers (`0x50` = `0xC0`); set the largest receive size (`0xDA`) to the buffer size and the largest transmit size (`0xEC`); write both ring addresses, high half first (`0x24`/`0x20`, `0xE8`/`0xE4`); set the C+ command register (`0xE0`) without checksum or VLAN handling (Linux sets no extra bit there for 64-bit addresses; see the facts table); set receive configuration (`0x44`) to accept frames for our address and broadcast, plus multicast for IPv6 neighbour discovery, never all frames; set transmit configuration (`0x40`); lock again (`0x50` = `0x00`).
6. **Version settings.** Linux writes about thirty further values for this chip version (to the PCIe-side PHY, to extended registers and to "MAC OCP" registers) before it enables traffic. They are facts about the chip, and several look necessary (buffer thresholds, clearing a receive gate). They go into one table per version, each row with its source line and a word on what it is for where known. Rows that are power saving only (ASPM, EEE) are left out and the features stay off.
7. **PHY.** Through the chip's PHY access register (`0xB8`: write address and data, wait for the ready bit with a limit; Linux allows 25 tries of 10 µs): read the ID; read and print the patch version word the PHY reports (D7); apply the plain PHY settings Linux lists for this version after its patch step (`r8169_phy_config.c`; each row with its source line, power-saving rows left out); start auto-negotiation advertising 10, 100 and 1000 Mb/s. No patch is loaded (D7).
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

### D7. No firmware patch, in either form

The driver has no code to load a patch file, and it contains no patch written out as tables. Realtek's driver carries the patch as routines of several hundred PHY writes; those are the blob in another spelling, and copying them would break both the clean-room rule and the owner's "no blob" wish. They are not read further than to know they exist. What is taken from the sources is the small set of plain settings in D5.

What may be lost: the patch adjusts the PHY (signal parameters and fixes Realtek does not describe). The likely effects of its absence are a link that settles lower than 1000 Mb/s on some cables, or more receive errors. Evidence is thin: one user report of 1000 Mb/s without the file on one boot, one of 100 Mb/s. Linux itself carries on when the file is missing.

How it is measured, so the result means what it says:

- The patch may survive a warm restart, and the firmware's own driver may load one (facts table; both assumed). So the measuring boot of visit 4 starts from **power off**, with the boot order such that the firmware does not use the network.
- The driver prints the PHY's patch version word at start-up. "No patch present" in the log is part of the evidence. Reading that word means writing an index register in the PHY; that changes nothing lasting.
- Visit 4 records the negotiated speed and the error counters over a fixed transfer, on the cable that is in the board, once cold and once after a warm restart from Linux, and says which is which.

If 1000 Mb/s cannot be had without it, the owner decides between: live with 100 Mb/s (the chat endpoint needs a few kilobytes per second); or allow the file to be read from the USB stick at boot, like the GPU firmware, never committed, with a parser that treats it as untrusted input. The second is a new decision and a new task group, not part of this plan. A third thing must be said plainly: on a warm restart from Linux the chip may simply still carry Realtek's patch. That is not our driver's doing, but it is not "no blob in the chip" either, and the report states which case each number comes from.

Which variants this plan can serve without a patch is open until visit 1. For XID `541` and `6c0` Linux's settings are public and listed. For a variant Linux v6.12 does not know, there is no clean source for the settings yet, and task 1.3 stops to look for one.

### D8. Nothing permanent, by construction

The register interface the driver is given is not "write any offset". It is a set of named operations, and the following do not exist in it:

- any write to the MAC address registers `0x00` to `0x05`, or to the second copy Linux writes for one older version in the extended register space (`0xE0`, `0xE4` there). As far as the sources show, these hold the working address and lose a written value at the next power-on; they are forbidden all the same, by the owner's rule and because we do not need them;
- any value for register `0x50` other than "lock" (`0x00`) and "unlock configuration" (`0xC0`). The other modes of that register drive the EEPROM's pins;
- any access to the eFuse register (`0xDC`), the flash register (`0x30`) or the vital-product-data capability;
- writing the PHY's ID or its one-time-programmable pages.

A test goes through every operation the interface offers and checks the offset and value sets against this list; the model on the PC also panics if such a write ever arrives, so every driver test checks it again. In configuration space the same holds through D4.

What is not covered: a chip fault, or a register whose side effect is not public. The version settings of D5 step 6 write registers whose purpose Linux's source does not always state; each row is taken only if Linux writes it for this version at every start, which is the evidence that it is not a one-time programming step. The chip's reset bit and a power cycle undo everything this driver sets.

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
2. **Health endpoint (M2).** `GET /health` over HTTP/1.1 on TCP. This needs TCP with data, which `net` does not have: delivery of received bytes in order, a send buffer, retransmission with a timer, the maximum segment size option, window handling, a listener that accepts a small fixed number of connections, and timeouts for idle and half-open connections. Deliberately simple: no congestion control beyond a fixed small window, no selective acknowledgement, no window scaling. A bench link at 1 Gb/s with a request of a few kilobytes does not need them, and each is a place for bugs. The existing header code is kept (2027-01-01: the state machine was replaced, because it had no place for data, windows or time). The HTTP server is new, `no_std`, with fixed limits on line, header and body sizes.
3. **Chat endpoint (M3).** `POST /v1/chat/completions` with streaming, served by the board's Granite session. The request and reply formats come from `llm-api-translation-v1`; the parts of them that live in `container` and need the standard library (JSON, the chat API glue) are moved to a `no_std` place first. Generation yields between tokens, and each yield polls the network.

**Addresses:**

- IPv6 link-local, derived from the MAC, always on. It needs no set-up and no server, so it is how M1 is first reached. The board also answers echo requests sent to the all-nodes group, so the other machine finds it with `ping -6 ff02::1%<its interface>` without anyone reading an address off the screen.
- The duplicate check of that address asks twice and waits a second after each question has gone to the device. It ends only in a poll that has read every waiting frame, so an objection cannot be overlooked; the price is that a link which fills the receive budget in every poll delays the address. The check is repeated each time the link comes up, since the cable may then end in another network. An address already in use stays in use during the repetition (RFC 4862 would pause it), so that connections survive a short loss of the link; it is given up if a neighbour objects.
- IPv4: DHCP when a file on the USB stick says so or when there is no file; a static address when the file gives one. The file (`smallaios-net.txt`, a few `key=value` lines) is read through UEFI before the handover, like the model files. Addresses never live in the repository or in a build. Logs show addresses shortened; the line `show-addresses=yes` in the file prints them in full for that boot.
- The DHCP client state machine exists; its messages are sent as hand-built UDP frames by the interface layer. General UDP sockets are not part of this change.

**How the parts are joined (2027-01-01):**

- The device interface (`NetworkDevice`) has one more call, `upkeep`, made at the start of every poll. The driver does its own poll in it, so nobody has to remember a second call. Start-up stays outside: the interface needs the MAC address, and only the board can switch bus mastering on. So the board polls the driver until it runs and builds the interface then.
- "No data" from a device means that no frame is waiting. The RTL8168 driver hands out a fixed number of frames per poll and counts bad ones too, so it says "not ready" when it stops for that reason. Without the difference, a neighbour could hide an objection to our IPv6 address behind 64 bad frames.
- `netif::PortService` puts a `TcpListener` or the `HttpServer` behind the interface layer's hand-off. It drops segments whose destination is not an address of ours, and counts them. A segment that cannot go out now is lost, as on the wire, and TCP sends it again. If our address is gone or the peer has no route, the connections between the two addresses are ended without a word, so they do not hold slots until a time limit.
- The first answer to a client behind a router is lost when the router's link-layer address is not known yet, and follows half a second later. The bench link has no router in between, so nothing is held back for this.

**Firewall:** default drop. Allowed in: ARP, neighbour discovery, echo requests (rate-limited), DHCP replies while a request is open, TCP to the server's port. The board starts no connection of its own.

**What the comparison gains:** the same client script that times llama.cpp over HTTP can time SmallAIOS. The table's "none: no network driver" cells get numbers, and "at least" hosts and SmallAIOS are measured the same way. The engine times printed by the kernel stay, so the HTTP overhead on the board becomes visible too.

**Exposure:** the endpoints are plain HTTP without login. That is acceptable on a bench network only, and the board guide says so before the run instructions.

### D11. Input from the chip and the cable is untrusted

- **From the chip:** a receive descriptor's length is checked against the buffer size and the minimum frame size; first-and-last-segment bits must both be set (a frame spread over several buffers is dropped, since buffers are larger than any frame we accept); error bits drop the frame and count it; ring indices are kept by the driver and never taken from the chip; the PHY's answers are range-checked; a register that reads all-ones (device gone) stops the driver with a message instead of being parsed.
- **From the cable:** every frame goes through the parsers with its length. Parsers must not panic, read out of bounds, or allocate in proportion to a length field. Tables have fixed sizes and replace old entries. Replies are rate-limited, so the board cannot be made to flood the network. In TCP this covers answers to segments that do not fit a connection (20 per second and connection) and resets to segments that belong to none (20 per second and port). Ordinary acknowledgements and the first answer to each connection request are not limited there; a limit on those would have to sit in the interface layer. ARP requests and neighbour solicitations are limited separately, each to 100 answers per second in all and 10 per second and station (by the source address of the frame), so that one station cannot make the board unfindable for the others, nor an ARP flood over IPv6. What remains: a station that invents a new source address for every frame can use up the 100, and then a machine that does not know the board yet may wait many seconds for it over that IP version.
- **Between the layers:** what TCP gets as its own address is checked twice, by the interface layer when the packet comes in and by the adapter that hands the segment to TCP (D10).
- **Fuzzing:** new targets for (a) the receive path of the driver against the model, with descriptor contents and frame bytes from the fuzzer; (b) the interface layer's whole input function, frame in, frames out; (c) the TCP data path with segment sequences; (d) the HTTP request parser. The existing `fuzz_tcp_packet` and `fuzz_udp_packet` cover header parsing only.
- **Time limits and unread frames:** after a long gap between polls, what a peer sent in time may be in the ring behind more frames than one poll takes. TCP and HTTP time limits and resends therefore wait until a poll has read every frame, but for at most eight polls in a row (512 frames, twice the ring), so that a lasting flood cannot hold slots for ever.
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
| **QEMU: marked read and the question to the firmware.** A read that faults on purpose; QEMU's UEFI asked for its PCI devices with and without a network device attached | That a fault on a probe read is caught and reported, and that "the firmware lists nothing" leads to no raw read | That a dead Tegra block faults rather than hangs, or that NVIDIA's firmware answers like QEMU's |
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
| gate | A, B or C (D2) | **3**, only if A failed and the owner agreed to B | the same lines with the table entry installed; whether the chip was left running; screen, fan, temperature and stick files as before | probe's last line; one more boot without the entry to compare |
| 1 | Driver, model, fuzz targets, QEMU tests (PC only; may start before visit 1) | — | CI results | — |
| 2 | Chip start-up on the board, first boot from power off | **4** | chip version and variant, the PHY's patch word, link speed, MAC shown as "set", counters; a pattern test sent to and from a machine on the cable; the same once more after a warm restart from Linux | link and pattern results printed for both boots |
| 3 | Interface layer | **5 — M1** | `ping` from the other machine is answered, IPv6 first, then IPv4 | 1,000 pings each, loss and times recorded |
| 4 | TCP data and HTTP | **6 — M2** | `curl` to `/health` answers; 1,000 requests; the cable pulled and put back | all answered or the failures explained |
| 5 | Chat endpoint | **7 — M3** | a chat request from the other machine streams Granite's answer; the comparison script runs | the script's runs are done |
| 6 | Soak | with 7 or separate | 30 minutes of mixed traffic beside an inference run: tick gaps, temperature, counters | 30 minutes or any stop condition |

Stage 1 does not wait for the board. Stages 2 to 6 wait for the gate.

## Linux visit

Typed by the owner on the board under its own Linux. All read-only: nothing here changes a setting, takes the interface down or touches stored data. The output contains the MAC address in several spellings, and a device serial number built from it, so **it is kept outside the repository**; only the facts go into this file. The `hide` filter removes the address on the way; look before sharing anyway.

Run it as one block and keep the output in a file outside any repository, for example by pasting the block into `bash 2>&1 | tee /tmp/eth-visit1.txt`.

```sh
# 0. The interface, its address (used only to hide it), and the hiding filter
IF=$(basename /sys/bus/pci/devices/0008:01:00.0/net/*)
MAC=$(cat "/sys/class/net/$IF/address"); MACSP=$(echo "$MAC" | tr ':' ' ')
hide() { sed -E -e "s/$MAC/MAC-HIDDEN/Ig" -e "s/$MACSP/MAC-HIDDEN/Ig" \
  -e 's/([0-9a-f]{2}[:-]){5}[0-9a-f]{2}/MAC-HIDDEN/Ig' \
  -e 's/(Serial Number) .*/\1 hidden/'; }

# 1. What the kernel said about the chip, the port and the SMMU
sudo dmesg | grep -i -E 'r8168|r8169|140a0000|pci 0008|pcieport 0008|arm-smmu|iommu' | hide

# 2. Port and chip: every capability in words, and the first 256 bytes raw
#    (-xxx, not -xxxx: the serial number sits above 256 bytes and stays out of the hex)
sudo lspci -s 0008:00:00.0 -vvv -xxx | hide
sudo lspci -s 0008:01:00.0 -vvv -xxx | hide
lspci -s 0008:01:00.0 -nn -k

# 3. The driver and the chip as it sees it
ethtool -i "$IF"
modinfo r8168 | grep -i -E '^(version|firmware|license|filename|vermagic|parm)'
ethtool "$IF" | grep -i -E 'speed|duplex|auto|link|advertised|port'
ethtool -k "$IF" | grep -E 'checksum|segmentation|scatter'
ethtool -g "$IF"; ethtool -c "$IF"; ethtool --show-eee "$IF"
ethtool -S "$IF"
#    Register dump as hex, without the line that starts with the MAC address.
#    Offset 0x40 to 0x43 in it is the transmit configuration register: the chip version.
sudo ethtool -d "$IF" hex on | awk '$1 != "0x0000:"' | hide
#    Realtek's driver's own status, if this build has it: variant ("chipset"),
#    and whether it wrote its PHY patch (the *ram_code* lines). Address lines left out.
P="/proc/net/r8168/$IF/driver_var"
if sudo test -e "$P"; then sudo grep -v -i 'addr' "$P" | hide; else echo "no $P"; fi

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
ls /sys/firmware/efi/efivars 2>/dev/null | grep -i -E 'quickboot|hardwaredescription|pxe|ipv[46]|bootorder'
#    (names of firmware settings only; their values are not read)

# 6. Clock, power domain, supply, pins and SMMU while the port works
sudo grep -i -E 'pex2_c8|pex.*c8|plle|uphy' /sys/kernel/debug/clk/clk_summary
sudo grep -i -E 'pcie|pex' /sys/kernel/debug/pm_genpd/pm_genpd_summary
sudo grep -i -E 'pcie|pex|3v3' /sys/kernel/debug/regulator/regulator_summary
sudo grep -i -E 'pcie|pex|regulator|AA\.0?5' /sys/kernel/debug/gpio
cat /sys/kernel/iommu_groups/51/type
```

Not to be run: `ethtool -e`, `-E`, `-f`, `-s`, `-t` or `-r` (they read through or write the EEPROM, flash, change settings, run an offline test or restart negotiation); `setpci`; Realtek's own tools; writing to anything under `/proc/net/r8168`; anything that takes the interface down.

Assumed about these commands until they have run once: that `ethtool -d … hex on` prints 16 bytes per line with the offset first, and that Realtek's driver puts the chip's first 256 register bytes at the start of its dump (its dump is longer than Linux's and may repeat the address further down, which is why `hide` also matches the address written with spaces). If the dump looks different, keep it out of anything shared and read only the four bytes at `0x40`.

What we want out of it: the chip name and variant as Realtek's driver gives it; the version bits; whether a PHY patch was written; link capability and state of port and chip; MSI or MSI-X; the device serial number capability present or not; the six address registers; the status of the SoC's own Ethernet nodes; the clock rate; the state of the port's 3.3 V supply and its pin; the IOMMU group type; whether the firmware has a quick-boot setting.

## Risks / Trade-offs

- [The port is off after the handover and B does not work] → C, as its own change; this change's PC work is not lost, its board stages wait.
- [B changes something else at the handover] → it does, by the source: more blocks stay powered, USB stays active, the screen rule changes (D2). Visit 3 compares the working features with and without it and checks that no device is left writing to memory; any difference we cannot explain ends B.
- [The firmware never starts the port on our boot] → the probe asks the firmware before any raw read; B2 or C follows (D2).
- [A firmware device is still writing to memory after the handover] → bus mastering stays off until our driver has reset the chip (D4); the probe reports a running receiver and checks a memory pattern.
- [A patch from Linux or the firmware is still in the chip, and we credit the result to our driver] → cold boot for the measurement; the patch word is printed; the report says which boot each number is from (D7).
- [A read of a dead block hangs the kernel or raises a fault] → the firmware is asked before the handover and the BPMP after it; each first access is announced; faults on probe reads are caught and pending aborts are looked for (D1); the probe is its own image. A read that never returns ends the visit by hand.
- [The chip is not the variant we plan for] → the version table is keyed by what the chip says; an unknown version stops with its number; visit 1 tells us before any driver code is written for the wrong one. For a variant Linux v6.12 does not know, the settings have no clean source yet (D7).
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

- `net/src/rtl8169.rs` and the `rtl8169` feature are removed when the new driver lands; no build references the driver. The `tegra-net` feature stays, because `ci/test-matrix.toml` uses it to switch on the DHCP and static-address tests: it then names the new driver instead. `net/tests/integration_tegra_net.rs` is rewritten against the new driver and the model in the same pull request, so the test count of that group does not fall. Done on 2027-01-01. The spec `rtl8169-ethernet` described the old driver; this change removes it when it is archived.
- Board images get the driver only with the feature `orin-net`. Without it nothing in this change is built in and the image behaves as today. Rollback is building without the feature.
- The probe is its own feature and its own image, never the normal one.

## Open Questions

Decisions for the owner. Work can start on stage 0 and stage 1 without them; each is needed by the stage named.

1. **May we try way B (keep the port alive with a temporary table entry in memory), and B2 (first ask the firmware to start the port) if the firmware did not start it?** Needed after visit 2 if the port is found off. *Recommendation: yes, on one attended visit, as a step to the first milestones, with C planned as its own change afterwards.* It writes nothing to the board, but it also keeps USB and every other block the firmware used powered, and may change how the screen is handed over (D2). If visit 3 shows any device still writing to memory, B is dropped.
2. **If C is needed, is it wanted now or after M1 via B?** *Recommendation: after M1 if B works; at once if B fails, since nothing on the board can go on without a live port.* C is the largest item (1,500 to 2,500 lines and four to eight visits, estimated) and needs the BPMP list opened to power, clock and reset changes for this port.
3. **If the link will not reach 1000 Mb/s without Realtek's PHY patch: accept 100 Mb/s, or allow the file on the USB stick?** Needed after visit 4. *Recommendation: accept 100 Mb/s; it is far more than the chat endpoint needs, and it keeps the board free of blobs for networking.*
4. **Is the board's network a bench network where plain HTTP without login is acceptable?** Needed before visit 6. *Recommendation: yes for the bench; nothing else until TLS and login exist on the board.*
5. **Should TCP with data and the HTTP server stay in this change, or move to their own?** *Recommendation: keep them here up to the health endpoint, because a driver is not proven until TCP has run over it; if stage 4 grows past its estimate, split the chat endpoint off.*
6. **Is a test-only front end for QEMU's `rtl8139` worth a day or two, to get the stack and the ring code tested end to end in CI?** *Recommendation: yes.* Without it nothing in CI sends a frame through code that will run on the board.
7. **Realtek chip or the SoC's own MAC?** Looked up: NVIDIA staff say the module's Ethernet is the Realtek chip and that the Orin NX offers Ethernet only through PCIe or USB (visit 1 reads the device-tree status of the SoC's MAC nodes). *Recommendation: the Realtek chip; there is no alternative on this hardware short of a USB adapter, which would need a USB host stack we do not have.*
8. **IPv4 address: DHCP or static?** *Recommendation: IPv6 link-local for the first ping (no set-up), DHCP by default for IPv4, a static address from the stick file when wanted.*
9. **Is a result taken after a warm restart from Linux, where Realtek's patch may still be in the chip, acceptable for everyday bench use?** *Recommendation: yes for convenience, as long as every published number comes from a cold boot and says so.*
10. **May the first Linux visit include Realtek's driver's own status file and the register dump (`ethtool -d`)?** Both are reads, but the dump is produced by Realtek's driver walking the chip's registers while the link is up. *Recommendation: yes; it is the only way under Linux to get the version bits and the patch state.*

## Sources

- [Linux v6.12 `r8169_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_main.c), [`r8169_phy_config.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_phy_config.c), [`r8169_firmware.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_firmware.c) — registers, version table, firmware names, start-up order
- [Realtek `r8168` (GPL), mirror, `r8168_n.c`](https://github.com/mtorromeo/r8168/blob/master/src/r8168_n.c) — Realtek's names for the chip variants and firmware files, how it tells variants apart, that it carries the PHY patch in its source and skips it when the PHY reports it present, and what its status file shows. Read for those facts only; its patch tables are not read
- [Linux v6.12 `tegra234.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234.dtsi) and [`tegra234-p3768-0000+p3767.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234-p3768-0000%2Bp3767.dtsi) — port 8, its blocks, windows, lanes, interrupts, stream ID
- Linux v6.12 headers: [`tegra234-clock.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/clock/tegra234-clock.h), [`tegra234-reset.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/reset/tegra234-reset.h), [`tegra234-powergate.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/power/tegra234-powergate.h), [`tegra234-mc.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/memory/tegra234-mc.h), [`bpmp-abi.h`](https://github.com/torvalds/linux/blob/v6.12/include/soc/tegra/bpmp-abi.h)
- [Linux v6.12 `pcie-tegra194.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/pci/controller/dwc/pcie-tegra194.c) — order of the port's bring-up, supplies, pins and reference clock, for sizing way C
- [edk2-nvidia `r36.4.5`, `PcieDWControllerDxe/PcieControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/PcieDWControllerDxe/PcieControllerDxe.c) — ECAM set-up, shutdown at the handover; [`Jetson.defconfig`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/Jetson/Jetson.defconfig) and [`NVIDIA.fvmain.fdf.inc`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/NVIDIA.fvmain.fdf.inc) — which drivers the firmware contains
- edk2-nvidia `r36.4.5`, the other places that test for an ACPI entry at the handover: [`DeviceDiscoveryDriverLib.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Library/DeviceDiscoveryDriverLib/DeviceDiscoveryDriverLib.c), [`XhciControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/XhciControllerDxe/XhciControllerDxe.c), [`XusbControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/XusbControllerDxe/XusbControllerDxe.c), [`NvDisplayControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/NvDisplayControllerDxe/NvDisplayControllerDxe.c); lane PHY and lane-group drivers for sizing: [`TegraP2UDxe`](https://github.com/NVIDIA/edk2-nvidia/tree/r36.4.5/Silicon/NVIDIA/Drivers/TegraP2UDxe), [`UphyConfigurationDxe`](https://github.com/NVIDIA/edk2-nvidia/tree/r36.4.5/Silicon/NVIDIA/Drivers/UphyConfigurationDxe); [`NVIDIA.common.dsc.inc`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/NVIDIA.common.dsc.inc) — the quick-boot setting
- [NVIDIA forum: "Enable Ethernet Controller in Orin NX 8GB Devicetree"](https://forums.developer.nvidia.com/t/enable-ethernet-controller-in-orin-nx-8gb-devicetree/286982) — the chip is on the module, on controller 8
- [Jetson Orin NX and Orin Nano Design Guide DG-10931-001](https://www.mouser.com/pdfDocs/Jetson_Orin_NX_Series_and_Orin_Nano_Series_Design_Guide_DG-10931-001_v11.pdf) — Ethernet pins of the module (search result only)
- [Jetson Linux Developer Guide r36.4, Orin NX and Nano adaptation](https://docs.nvidia.com/jetson/archives/r36.4/DeveloperGuide/HR/JetsonModuleAdaptationAndBringUp/JetsonOrinNxNanoSeries.html) — lane configurations
- [QEMU v10.2.1 `hw/net`](https://github.com/qemu/qemu/tree/v10.2.1/hw/net) and [`rtl8139.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/rtl8139.c) — which network chips QEMU models; C+ mode registers
- [Seeed reComputer J401 schematic](https://files.seeedstudio.com/wiki/J401/reComputer_J401_SCH_V1.0.pdf) — one "RJ45 GbE" block on the carrier (search result only)
- User reports on running without the PHY patch: [NanoPi R4S image without the file, link at 1 Gb/s](https://github.com/oemaix/janus-os/issues/5); [Debian note, link at 100 Mb/s](http://www.maibun.org/~nt/technicalnote/debian11/A68N.html) (search result only)
- [Issue in another hobby kernel reporting this chip after a UEFI boot on an Orin Nano](https://github.com/SLM-OS/SLM-Operating-System/issues/1347) — chip naming and the address of region 2; no code read
