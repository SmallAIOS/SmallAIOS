# Design

## Context

See `proposal.md` for why. This section holds the facts the plan rests on. Each is marked:

- **source** — read in a named public source (list at the end);
- **board** — read on the project's board under its own Linux on 2026-12-31;
- **visit 2** — printed by the probe on that board on 2027-01-01 (log outside the repository, SHA-256 `b987e5444b88…0112fb`); all answers are under "What visit 2 showed" in D1;
- **visit 3** — printed by the two images of way B on that board on 2027-01-01 (logs outside the repository, SHA-256 `db2002c80f0f…899d14` and `4edceb494373…51aa74`); see "What visit 3 showed" in D2;
- **visit 1** — read on that board under its own Linux on 2027-01-01, after visits 2 and 3, with the commands of "Linux visit" (output outside the repository, SHA-256 `986e67686ce0…f16c33`); see "What the Linux visit showed" in D1;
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
| Controller 8 in the device tree: `pcie@140a0000`, two lanes (`p2u_gbe_2`, `p2u_gbe_3`), commented "C8 - Ethernet" | source: Linux v6.12 `tegra234-p3768-0000+p3767.dtsi`. That file is for NVIDIA's own carrier; visit 1: on this board the node is switched on, and marked `dma-coherent`. Visit 2: the device tree the firmware hands over has the port, enabled, with the addresses, clock, power domain and window of this table |
| The same node names two supplies for the port: a 1.8 V control supply (`vdd_1v8_ao`), and a 3.3 V supply `vdd_3v3_pcie` that is a regulator switched by a pin (always-on GPIO AA.05, active high) | source: same file. Visit 1: the same on this board. The regulator `VDD_3V3_PCIE` is on, and its pin AA.05 is an output at high. What state the firmware leaves the pin in is not known; the chip answered after the handover in visit 3, so it had power |
| Its register blocks: control ("appl") at `0x140a0000` (128 KiB); configuration window at `0x2a000000`; address translation at `0x2a040000`; port registers ("dbi") at `0x2a080000`; ECAM at `0x35_3000_0000` (256 MiB) | source: `tegra234.dtsi` |
| Device memory window: PCI addresses from `0x4000_0000` appear to the CPU at `0x35_2800_0000` (128 MiB, not prefetchable) | source: `tegra234.dtsi` |
| Clock `PEX2_C8_CORE` = 172; resets `PEX2_CORE_8` = 25 and `PEX2_CORE_8_APB` = 26; power domain `PCIEX4CA` = 13; BPMP controller number 8; interrupts SPI 356 (port, also carries the legacy pin) and SPI 357 (MSI) | source: `tegra234.dtsi` and the three `dt-bindings` headers |
| SMMU: the port's traffic is tagged with stream ID `0x09` (`TEGRA234_SID_PCIE8`) on the SMMU at `0x8000000`. The node is marked `dma-coherent` and has no `dma-ranges` | source: `tegra234.dtsi`, `tegra234-mc.h` |
| Neither driver chooses the chip version from the PCI revision. Linux takes bits 20 to 31 of the transmit configuration register, keeps them under the mask `0xfcf` (the "XID"), and compares under `0x7cf` with a table | source: `r8169_main.c` |
| Revision 15 with ID `10ec:8168` is a chip of the RTL8168H / RTL8111H family | assumed: user reports only, among them another hobby kernel on an Orin Nano ("10ec:8168 rev 15, RTL8168H/8111H"). No source read ties the revision to the family. **Visit 2 settles it:** the transmit configuration register reads `0x57100f80`, which is XID `541`, and Linux calls that RTL8168H |
| Within that family Linux v6.12 knows two XIDs, `541` (RTL8168H) and `6c0` (which Realtek calls RTL8168M), and treats both as its version 46. XID `540` is in the table but switched off; such a chip is refused as unknown | source: `r8169_main.c` |
| Realtek's driver tells five variants apart: methods 29 and 30 by the version bits, methods 35 and 36 by a further register (MAC OCP `0xD006`) on what would otherwise be method 30, and method 37 for the RTL8168M | source: `r8168_n.c` (a mirror of Realtek's release). Release 8.053.00, which NVIDIA ships with L4T 36.4.4, decides the same way |
| Which variant is on the board | **XID `541`, Realtek's method 30.** XID: visit 2. Method: visit 1. The driver reports `chipset` 29, which is a position in its table of chips, counted from 0. Position 29 is method 30 (`rtl_chip_info`, `n4.c:355`; position n holds method n + 1 all the way). `HwIcVerUnknown` is 0, so the driver did not guess. This is the chip Linux v6.12 calls version 46 |
| For version 46 Linux asks for the file `rtl_nic/rtl8168h-2.fw`. It holds writes to the PHY. If the file is missing Linux carries on | source: `r8169_main.c`, `r8169_firmware.c` |
| Realtek's own driver, which the board uses, names files `rtl8168h-1.fw` to `rtl8168h-4.fw` for methods 29, 30, 35 and 36, but only uses files when built with a special option. Built the usual way it carries the PHY patch inside its source as tables of register writes, one routine per variant (none for method 36), and writes them at start-up unless the PHY already reports the patch's version number | source: `r8168_n.c` |
| So under the board's Linux the chip most likely runs with a patch, loaded without any file and without a kernel message | visit 1: confirmed that the code is in the PHY. Both version words are `0x83`. Who put it there cannot be told from this (D7) |
| The patch lives in the PHY until the PHY loses power; a warm restart from Linux, or the firmware's own Realtek driver, may leave one in place | assumed: inferred from the driver's "already has this version" test. No source states how long it lasts |
| After the patch file, Linux writes about ten further PHY settings for this version that are plain register facts (tuning parameters, two calibration values read from the chip and written back, power-saving modes off) | source: `r8169_phy_config.c` |
| Without the patch, reports differ: one board links at 1000 Mb/s, another only at 100 Mb/s | source: two user reports; weak evidence. Settled on our board |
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
| **At `ExitBootServices` the driver shuts each port down unless an ACPI table is installed:** it sends the link-off message, puts both resets on, stops the clock, tells the BPMP the controller is off, and switches the power domain off. The test is only "does the system table hold an entry with the ACPI 2.0 identifier"; the entry's content is not looked at | source: same file, functions `OnExitBootServices` and `UninitializeController`. **Visit 3:** without the entry port 8 is off after the handover, with it on |
| The same test decides other things at the handover: the exit step shared by NVIDIA's controller drivers (which otherwise switches their power domains off, stops their clocks and resets them), the USB host controller driver ("Leave USB active for ACPI boot"), the USB device controller driver, and the display driver's rule for leaving the screen running | source: `r36.4.5`: `DeviceDiscoveryDriverLib.c`, `XhciControllerDxe.c`, `XusbControllerDxe.c`, `NvDisplayControllerDxe.c` |
| The shutdown code does not touch the port's 3.3 V supply | source: `UninitializeController` has no regulator call. What state the supply is in afterwards is not known |
| The BPMP can be asked whether a clock is on and what state a power domain is in. It cannot be asked whether a reset is on: its reset request knows "put on", "release", "pulse" and "highest number" only | source: `bpmp-abi.h` |
| The board boots with a device tree: the kernel finds one in UEFI's table | code: `arch/aarch64/src/boot_uefi.rs` |
| No ACPI table is installed on a boot from the USB stick | visit 2 |
| The board's firmware is L4T 36.4.7; the nearest published source is tag `r36.4.5` | board; source. Visit 2: the firmware names itself 36.4.7 and did at the handover what that source says (port 8 off) |
| On a boot from the USB stick UEFI starts the ports of segments 1, 4, 7 and 8 and the Realtek chip, gives the chip its memory addresses, and binds three network services to it | visit 2. So the quick boot of the Jetson build (`CONFIG_BOOT_QUICK_BOOT_ENABLED=y`) does not skip them, at least on that boot |
| UEFI has no SMMU driver in that source tree, and its Realtek driver still works. So at that moment the SMMU lets the chip's memory traffic through | source (inference). Visit 2 could **not** confirm it: the page is not mapped for writing (most likely not mapped at all), so the register was not read (D12) |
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

**Linux visit (visit 1).** The owner logs in and types the commands in "Linux visit" below. Read-only. It yields the chip variant as Realtek's driver names it, whether that driver loaded a patch, the interrupt kind, the chip's settings while it works, and the clock, power-domain and supply state of a working port. (The PCIe capabilities came from the probe instead: visit 2.)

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

**As built (tasks 2.1 to 2.7).**

- The reader, the decisions and the numbers are in `kernel/src/tegra234/pcie.rs` behind the kernel feature `orin-pcie`, so that they are tested on a PC. `pcie-probe` switches it on; `orin-net` is to do the same. Register access is in `arch/aarch64/src/pcie_probe.rs`, the questions to UEFI in `pcie_firmware.rs`, the marked read in `marked_read.rs`.
- The marked read does not change the kernel's fault handler. For one load, with all interrupts masked, the CPU uses a small vector table of its own, before the handover at UEFI's exception level as well. So any other fault ends as it always did. Right after the load it looks at the abort flag and, if one is pending, takes it there.
- `ISR_EL1` bit A is confirmed in QEMU with a virtual abort at EL1 (`HCR_EL2.VSE`): the flag shows, the abort is taken, and the boot goes on. A physical abort of the Orin's bus has not been tried.
- Tighter than step 4 above: if UEFI did not list the chip, or if the device tree does not give this kernel's addresses, clock, power domain and window, no register is read after the handover either, whatever the power controller says. The questions to it are still asked.
- Between the control block and configuration space the probe also checks that the control block still points to ECAM. Without that, nobody knows what would answer there.
- The first read without an answer is the last one of the whole boot. The SMMU is another block: it is read even if the port or the chip turned out not to be usable, but not after a read without an answer.
- A `>>` line also comes before each further group of reads in a block, so that a hang is named to within a few reads.
- The result after the handover is one of these. Only the first is way A of D2.

| `RESULT:` line | Meaning |
|---|---|
| the port answers …, and the chip is configured | power, clock and link are up, the chip is the one we know, its regions are in the window and reach it, its memory access is on and it is awake |
| the port answers …, but NOT configured: *reason* | the reason decides. "memory access is off in the chip" is said only if nothing else is missing; the driver may switch that on by itself (D4), so it does not rule out A |
| the port is NOT usable | an answer forbids to go on, or there was none; the `STOP` line says which |
| the port is OFF, *reason* | the power controller said so |
| UNKNOWN, *reason* | the power controller gave no clear answer, no register could be read for a reason given before the handover, or a page is not mapped as this kernel needs it. Says nothing for or against A |

- The memory pattern is 16 MiB that UEFI gave to the probe, written right after the handover and compared ten or more seconds later from memory, not from the cache.

**What the gate cannot catch:**

- A load that never ends. The `>>` line names it, and someone has to cut the power.
- An error that the firmware at EL3 takes for itself. Trusted Firmware-A v2.10 does so on the chip before this one (`HANDLE_EA_EL3_FIRST_NS` in `plat/nvidia/tegra/soc/t194/platform_t194.mk`); for the Orin's this is not known.
- A port held in reset with power and clock on. The resets cannot be asked about, and the power controller's answers say what was last asked for, not what is measured.
- UEFI's own reads in step 1. To show the IDs and regions, the probe asks UEFI for the first 64 bytes of each function in segment 8, and UEFI gets them with ordinary loads. They are not marked reads, not in the count of registers read, and also happen if the device tree differs. A `>>` line comes before each. UEFI made the same reads when it listed the device.
- Before the handover the only gate for our own reads is that UEFI lists the chip. The power controller is not asked then, because UEFI's service for it has no time limit.
- The SMMU's register has no clock or power question of its own, only the mapping check. It is read last before the handover.
- A device that writes to memory outside the pattern. UEFI's old network buffers are elsewhere, so "intact" is no proof; "DAMAGED" is one.

**What visit 2 showed (2027-01-01, probe image `d0e3b158…`).** 55 registers read, 0 written. No read went without an answer, and no abort was pending.

| The probe asks | Answer |
|---|---|
| Device tree | the port is there, enabled; addresses, clock, power domain and window as this design has them |
| ACPI table installed | no |
| Ports UEFI started | segments 1, 4, 7 and 8 |
| PCI devices | 8 in all segments. In segment 8 the port `8:0:0.0` (`10DE:229C`, class `060400`) and the chip `8:1:0.0` (`10EC:8168`, class `020000`) |
| Network services | 3, all on the chip |
| Port, before the handover | revision `A1`, command `0x0107`: memory access and bus mastering on. Buses 0, 1, 1; passes on the megabyte from `0x4000_0000` |
| Port, capabilities | power management at `0x40`, MSI at `0x50`, PCI Express at `0x70`, MSI-X at `0xB0`. Extended: `01`@`100` `19`@`148` `26`@`168` `27`@`18C` `1E`@`1AC` `0B`@`1BC` `0B`@`2BC` `25`@`2F4` `1F`@`300` `0B`@`30C` `0B`@`374` |
| Chip, before the handover | revision `15`, command `0x0007`: I/O, memory access and bus mastering on; power state D0 |
| Chip, regions | I/O at `0x2A10_0000`; region 2 at `0x4000_4000` and region 4 at `0x4000_0000`, both 64-bit. Region 2 appears to the CPU at `0x35_2800_4000` and answers there |
| Chip, capabilities | power management at `0x40`, MSI at `0x50`, PCI Express at `0x70`, MSI-X at `0xB0`, vital product data at `0xD0`. Extended: error reporting `0x100`, virtual channel `0x140`, device serial number `0x160` (there; not read, because it holds the MAC address), latency tolerance `0x170`, L1 substates `0x178` |
| PCIe link | active, generation 1, one lane. At best: port generation 4 and two lanes, chip generation 1 and one lane |
| Chip version | transmit configuration `0x57100f80`: XID `541`, RTL8168H |
| Receiver and transmitter, before the handover | both on |
| Cable | link at 1000 Mb/s (PHY status `0x93`) |
| MAC address | set |
| SMMU's control register | **not read.** The probe's mapping check said "not mapped for writing" (D12) |
| After the handover: power domain 13 | `0x0`, off |
| After the handover: clock 172 | `0x0`, off |
| `RESULT` | the port is OFF after leaving UEFI, its power domain is off |
| Port and chip after the handover, control block | not read, because the port is off |
| 16 MiB pattern after 10 s | intact |

The rest was as in a normal boot: fan at full speed 249 ms after the handover and turning at 6,219 to 6,311 rpm, 90 heartbeats with `unexpected=0`, work accepted, 37.8 to 38.3 °C, live panel on, no `FATAL`.

The PHY patch word and Realtek's name for the variant are not among the probe's questions. They stay open until visit 1 or visit 4.

*Alternative:* skip the probe and write the bring-up code straight away. Rejected: it is the large branch, and the probe may show a cheaper one.

#### What the Linux visit showed

Visit 1, on 2027-01-01, after visits 2 and 3. Every command gave an answer, except one that looked for a quick-boot setting and printed nothing: no setting with such a name was found. That does not prove there is none.

| Question | Answer |
|----------|--------|
| Driver | Realtek's `r8168`, release 8.053.00-NAPI. Linux's own `r8169` was not in use |
| Variant | position 29 of its table, which is its method 30; name "RTL8168H/8111H"; not a guess |
| PHY patch | version `0x83` in the PHY and in the driver; who wrote it is not known (D7) |
| Further marks | `RequireAdcBiasPatch` 1, `RequireAdjustUpsTxLinkPulseTiming` 1 (D7); ASPM and EEE switched on in the driver; eFuse kind 3 |
| Interrupt | MSI-X, one vector |
| Clock 172 | on, 62,500,000 Hz |
| Power domain 13 (`pciex4ca`) | on |
| 3.3 V supply | on; its pin AA.05 is an output at high. The wake pin L.02 is an input at high |
| SMMU | the port has its own group, of the kind that **translates**. The ring addresses in the chip were translated ones, just below 4 GiB. The unit at `0x8000000` is an SMMUv2 with 128 stream entries and 128 translation contexts |
| Coherence | the port's node carries `dma-coherent` |
| Window | `0x35_2800_0000` appears on the bus as `0x4000_0000`, as in our table. The chip's two regions are at the addresses UEFI gave them in visits 2 and 3 |
| MAC blocks of the SoC | all five `disabled` |
| Link | up at 1000 Mb/s full duplex, about 7 s after the driver was loaded |

**What this means for the SMMU.** Under Linux the chip's traffic is translated, and the SMMU is known to work for it. After UEFI it is not known what the SMMU does with it (D12). Linux's state says nothing about that.

#### The chip's registers under Linux, beside what we write

Read while the link was up. Our values are those of D5.

| Register | Under Linux | Ours | Why they differ |
|----------|-------------|------|-----------------|
| `0x40` transmit settings | `0x57100f80` | `0x03000780` | they do not: the rest is the chip's version and bit 11, "nothing waiting to be sent" |
| `0x44` receive settings | `0x0002cf4e` | `0x0000cf0e` | same settings and same filter (our address, multicast, broadcast). Bit 6 says which kind of EEPROM is fitted; the driver never sets it. Bit 17 is not named in either driver. Realtek's driver keeps it as found; we write 0, as Linux's own driver does |
| `0x50` lock | `0x10` | `0x00` written | locked. Bit 4 is the chip's own |
| `0x53`, `0x56` stored settings | `0x1c`, `0x02` | not written | both say that the energy saving of the PCIe link was off at that moment. Realtek's driver switches it with the load |
| `0x6c` PHY status | `0xf3` | read only | link up, 1000 Mb/s, full duplex. Bits 5 and 6: pause frames agreed in both directions. We offer no pause frames |
| `0xd0` | `0xe1` | bits 6 and 7 off | both are energy saving (PHY power-down, 10 Mb/s transmitter). Linux's own driver switches them off for this chip, Realtek's leaves them on. We follow Linux |
| `0xd3` | `0x32` | bit 7 off | queues empty, buffer list ready, "out of band" mode off: where our start-up wants to get |
| `0xda` largest frame | `0x05f2` (1522) | `0x0800` (2048) | our buffers are 2048 bytes; longer frames than 1522 are dropped by the driver |
| `0xe0` C+ | `0x2061` | `0x2001` expected | bits 5 and 6 are checksum and VLAN help, which we do not use |
| `0xe2` interrupt timing | `0x5f51` | not written | groups interrupts. We use none |
| `0xe4`, `0xe8`, `0x20`, `0x24` rings | translated addresses | our block's | see D6 |
| `0xec` largest sent frame | `0x3f` | `0x27` | unit 128 bytes: 8064 against 4992. Linux's own driver writes `0x27` for this chip. Both are above our 1518 |

Our choices rest on Linux v6.12 alone. This table only shows that the chip on the board takes the same values in the places where both drivers agree.

### D2. Three ways to a live port; the probe picks

| | Way | Size | Depends on |
|---|-----|------|-----------|
| A | **Found alive.** The probe finds the port powered, linked and configured after the handover (the firmware on the board differs from the source, or an ACPI table is installed) | small | nothing |
| B | **Kept alive.** As its last step before leaving UEFI the loader installs a small, valid, empty ACPI root table in memory. The firmware's shutdown step looks only for that entry and then leaves the ports alone. Nothing is stored; a power cycle undoes it | small to write; one visit to try; wide in effect (below) | the firmware having started the port at all; a detail of NVIDIA's source that a firmware update may change; every other firmware driver that makes the same test |
| C | **Brought up by us.** After the handover: power domain on, controller enabled at the BPMP, clock on, resets released, the two lane PHYs set up, port registers programmed, ECAM and one memory window configured, link training started, the chip's reset line released, wait for the link, give the chip bus numbers and addresses | large: its own change | the BPMP's permitted list grows by writes (power, clock, reset, lane controller); lane PHY registers; the chip's supply rail |

Decision:

- Visit 2 answers A. If A holds, go on. **Answered 2027-01-01: A is out.** The power controller reports the port's power domain and its clock as off after the handover.
- **Chosen now: B.** Reason: it is small, it is undone by a power cycle, and UEFI had started port and chip by itself, so there is something to keep alive. For the same reason **B2 is not needed**. The owner approved B on 2027-01-01 for one attended visit, and nothing else: no write to a register of the port or the chip. **After visit 3, on the same day, the owner agreed to keep using B in attended bench tests** (open question 11). The ban on register writes is unchanged.
- **C follows as its own change** (`tegra234-pcie-root-port-v1`) for the final product, whatever visit 3 shows.
- Visit 3 tries B, with the probe's step 4 as the test, and compares everything that already works (fan, tick, BPMP, screen, files read from the stick, GPU build, idle temperature) with and without the table entry. B is acceptable for reaching the first milestones because it is not permanent and is one small, well-marked piece of loader code. It is not acceptable as the final answer for a board that must be containable: a later firmware may behave otherwise, and a contained guest does not own the port anyway.

**What B changes besides port 8** (source: `r36.4.5`, facts table). The firmware makes the same "is there an ACPI entry" test in the exit step shared by its controller drivers, in the USB host and USB device controller drivers and in the display driver. With the entry present:

- every block those drivers used stays powered, clocked and out of reset, not only port 8. Today they are switched off and SmallAIOS switches on what it needs;
- the USB host controller is left active on purpose;
- the screen is left running if a display mode is active, instead of by the device-tree rule used today. The boot screen may behave differently.

The reason B needs its own attended visit: a device left running would go on writing into memory that then belongs to the kernel. What the sources say about each is under "Who may still write to memory" below; whether it holds on the board is open. So in visit 3 the probe also prints, after the handover, whether the chip's receiver and transmitter are still enabled, and it lays a pattern over a block of free memory right after the handover and checks it again before it ends.

Other firmware code tests for the entry earlier (device-tree fix-ups made for the operating system at "ready to boot"). Installing the entry as the very last step before the handover leaves those as they are today. The installation itself may allocate memory, so it comes before the final memory-map read.

**B as built (task 2.10).** Two features of `arch/aarch64`, each with its own image (`just build-kernel-uefi-pcie-keep` builds both):

- `pcie-keep`: the probe of D1, plus the entry (`pcie_keep.rs`), plus a watch over memory (below).
- `memory-watch`: the same without the entry. It is the comparison, and its log says so.

The normal image and the plain probe image hold none of it, and the comparison image nothing of the entry. CI checks that by symbols and texts.

What is installed (`kernel/src/tegra234/empty_acpi.rs`, tested on a PC): a root pointer of revision 2 with both checksums, and an extended system table with a header and no entry (ACPI 6.5, §5.2.5.3 and §5.2.8). NVIDIA's test does not look at the content; it is valid because someone else may follow the pointer. It lies in one page of type "ACPI reclaim", which the kernel never uses. It is the last thing done before the final memory map is read.

| Question | Answer |
|---|---|
| Who in UEFI is told when the entry is installed? | The core signals the event group that carries the entry's identifier (`InstallConfigurationTable.c`). In the open tree only `EqosDeviceDxe` listens, once per started MAC of the SoC. It would put the MAC's address into an ACPI table, looks for that table in the firmware's own list and not behind our pointer, finds none and returns. In visit 2 all network services were on the Realtek chip, so most likely it is not even registered. Upstream's `PcatRealTimeClock` listens too, but is for PCs and not in this firmware's file list. Binary drivers (Realtek, display) cannot be checked |
| And an entry that is there already? | It is left alone, nothing is installed, and the log says so. It does the same work |
| `ExitBootServices` may fail once and be repeated | The entry is installed once, outside that loop. Between the tries only the memory map is read again. Tested in QEMU with a wrong map key |
| The installation fails | `NOT INSTALLED` with the reason; the boot goes on as an ordinary probe |
| Does UEFI code that stores settings see the entry? | The code that tests for the entry and may store something (platform configuration in `PlatformBm.c`, `NvidiaConfigDxe`, boot managers) runs before our image is started. After the installation the kernel calls only `GetMemoryMap` and `ExitBootServices`, and it never returns to UEFI: if the handover fails for good, it stops with `FATAL`. No runtime service is called; the field that leads to them is private to `uefi.rs` and read nowhere, which the check script tests |
| Does our kernel look for ACPI? | No. It takes everything from the device tree. Only the probe asks whether the entry is there |

**Who may still write to memory** (source: `r36.4.5` of edk2-nvidia and of NVIDIA's EDK2, unless marked). The danger of B: with the power on, a device that nobody stops goes on writing.

| Device | At the handover, with the entry |
|---|---|
| Network chip | EDK2's network layer (`SnpDxe/Snp.c`) shuts the driver below it down and stops it at the handover. That helps only if Realtek's driver is of that kind; its name `RtkUndiDxe` says so, the binary cannot be read. The image prints before the handover how many drivers on the chip are under that layer (visit 3: one). What the chip then does is the binary's affair, so after the handover the image prints whether **receiver and transmitter are still on** (visit 3: both off) |
| USB host | `XhciDxe` halts the controller itself |
| NVMe (port 4) | `NvmExpressDxe` does nothing at the handover. The controller stays on, with no command open, so it has nothing to write |
| Display | reads memory, does not write it |
| Ports 1 and 7 | what sits there is not known. EDK2's PCI driver switches bus mastering on only for devices whose driver asks, and does not switch it off at the handover |

What limits the damage without touching a register:

- EDK2 gives PCI devices shared memory only as types 4 and 6 (`PciRootBridgeIo.c`). In the map our kernel gets at the handover, that memory is not free, even where a driver frees it during the exit. The kernel's heap takes only memory that this last map calls free. So leftover writes land in old buffers that nobody uses, as long as the device keeps to them.
- A receiver left on stops by itself when its ring is used up, because nobody hands the entries back.
- Neither is certain. To be certain, bus mastering would have to be switched off: one register write, which is **not approved and not built in**.

So the image looks. Right after the handover it takes a sum of every page UEFI did not leave free (types 2 to 6, 9 and 10), and compares when the kernel is up, after the probe's ten seconds, and after five minutes. It prints how many pages changed and where, never what is in them. An abort that arrives during such a pass is printed with its syndrome, and the page is read again, so it is neither lost nor taken for a change. A `>>` line comes right after the handover and before each pass, so that a stop there is not blamed on UEFI's exit. It **cannot see**: writes before the first sum; the pages it leaves out because the kernel writes there (page tables, the stack and its surroundings); free memory, with the heap in it, outside the 16 MiB pattern; the kernel's own image; memory UEFI calls reserved.

**What else stays on** (source; the board has to show it):

- *Power and heat.* Ports 1, 4, 7 and 8, USB, the fan's PWM, I2C, SD, pin control, display and the SoC's MACs keep power, clock and reset as UEFI had them. The module may idle warmer. Our cooling limits apply unchanged. Visit 3: warmer by 4.2 °C after five minutes, cause not known, accepted by the owner for attended bench tests (below).
- *Fan.* Without the entry UEFI stops the PWM at the handover; with it the fan goes on turning until our driver sets it to full speed. Visit 3 fits: at heartbeat 2 the fan turned at 4,983 rpm without the entry and at 6,256 with it.
- *Screen.* In the firmware's automatic mode, with an ACPI entry, the display is kept if a display mode is set, else it is reset. We expect it to stay on. If it is reset the screen is dark, and our live panel writes only to memory.
- *Our drivers.* Clock, reset and rate of the fan are set again from scratch by ours, as today.

**What visit 3 must compare, with and without the entry:** port, link, regions and `RESULT`; receiver and transmitter; the 16 MiB pattern and the three looks at UEFI's old memory; time of the fan's start and its speed; tick; the power controller's answers; temperature, also after five idle minutes; screen and live panel; the model files read from the stick, which stay in watched memory. The log of visit 2 is a third comparison, but it lacks the five minutes, the looks at memory and the model files. The GPU build is **not** compared in this visit: it is another image.

**What visit 3 showed (2027-01-01, attended, images built from `6a68882`).** Boot 1 was the comparison image `e9a01a7e…`, boot 2 the keep image `0508d243…`. Judged from the two serial logs, against the conditions written down before the visit.

**Way B missed one condition of the visit's sheet, the temperature: 4.2 °C more at heartbeat 300, where 3 °C was the limit for going on without talking about it. The owner then accepted this on 2027-01-01, for attended bench tests, and agreed to keep using way B** (open question 11). So way B is in use by the owner's decision, not because it met every condition. Every other condition that the logs can show is met. One is not in the logs: whether the picture stayed on the screen (the owner, asked afterwards: "I think so"). Where the extra heat comes from is not known.

The sheet also says that any difference we cannot explain ends way B. The temperature is such a difference. The owner's decision sets that rule aside for this one difference, and for no other.

| Condition for each boot | Boot 1, without the entry | Boot 2, with it | |
|---|---|---|---|
| `[watch] done` is there | yes | yes | met |
| `written: 0`, both times | 55 registers read, 0 written | 111 read, 0 written | met |
| `no room for: 0` | 0 | 0 | met |
| A heartbeat each second with `fan=full`, `unexpected=0`, `work=accepted` | 1,583, none missing, 963 to 1,030 ms apart | 315, none missing, 961 to 1,039 ms apart | met |
| No `FATAL`, no `[watch] NOTE`, no warning in a `[fan]` or `[temp]` line | none | none | met |

| Condition for way B | Boot 1 | Boot 2 | |
|---|---|---|---|
| The entry was installed, and was there after the handover | 0 entries | `INSTALLED`; 1 entry, valid | met |
| The port answers and the chip is configured | power domain 13 and clock 172 `0x0`: the port is off, not read | both `0x1`; `RESULT: the port answers after leaving UEFI, and the chip is configured` | met |
| Link active, same IDs and regions as before the handover | – | control block: link up, training state `0x11`; port and chip line by line as before the handover, chip awake (D0), command `0x0007` | met |
| Same number of pages not readable | 1 | 1 | met |
| Memory pattern and all three looks at UEFI's old memory | `intact`, 4 of 4 | `intact`, 4 of 4 | met |
| Receiver and transmitter off | not read | chip command `0x0`: both off. Before the handover `0xC`: both on | met |
| Model files | 3 files, checksums right, 8,211 ms | the same, 8,230 ms | met |
| Fan start, less the time of the sums | 2,439 − 2,170 = 269 ms | 2,434 − 2,165 = 269 ms | met |
| Fan speed, heartbeats 4 to 303 | 6,192 to 6,303 rpm | 6,195 to 6,294 rpm | met |
| Screen and live panel | first drawing 2,455 µs | 2,484 µs | met **as far as the log goes**. Whether the picture stayed on the screen is in no log; the owner, asked afterwards, said "I think so" |
| **Temperature at heartbeat 300 at most 3 °C above boot 1** | 36.6 °C | 40.8 °C | **not met: 4.2 °C more.** Accepted afterwards by the owner, 2027-01-01 |

The cable was in, in both boots: before the handover the chip reported a link at 1000 Mb/s. After it nobody looked at the cable side.

Other differences between the logs:

- UEFI's last memory map had 12 free regions in boot 2 and 11 in boot 1, and 16 more pages were watched. That fits the one page for the entry, if UEFI rounds such memory up to 64 KiB. Not checked.
- Addresses inside the image, and one page-table entry less to change: the two images are not the same size.

**The temperature.** Hottest sensor, °C:

| Heartbeat | 1 | 30 | 60 | 90 | 120 | 180 | 240 | 300 |
|---|---|---|---|---|---|---|---|---|
| Visit 2, no entry | 38.0 | 38.1 | 38.0 | 38.3 | ended | | | |
| Visit 3, boot 1, no entry | 36.0 | 36.0 | 36.2 | 36.0 | 36.2 | 36.3 | 36.4 | 36.6 |
| Visit 3, boot 2, with the entry | 37.7 | 38.5 | 39.0 | 39.5 | 39.9 | 40.3 | 40.7 | 40.8 |
| Boot 2 less boot 1 | 1.7 | 2.5 | 2.8 | 3.5 | 3.7 | 4.0 | 4.3 | 4.2 |

What this says for certain:

- Over the first 300 heartbeats boot 1 rose by 0.6 °C and boot 2 by 3.1 °C. So the warmer start alone does not make up the difference.
- Boot 1 stayed on for 26 minutes. Its highest reading in all that time was 37.6 °C, so it did not just need longer.
- Boot 2 ended after 315 s. In its last minute it lay between 40.7 and 41.0 °C. Whether it would have gone higher is not known.
- NVIDIA's first boot stage read 26 °C at each power-on (boot 2: 26 and 27). So the modules were about equally cold, as far as whole degrees tell.
- Two boots without the entry already differ by 2 °C at the start: visit 2 against boot 1. Visit 2 began with a warmer module (29 °C at power-on).
- 40.8 °C is far from our limits: no new work from 85 °C, power off from 100 °C. The question is not whether this is dangerous now, but that we cannot say where it comes from.

What could explain it. **None of these is shown:**

1. Ports 1, 4, 7 and 8, USB and the other blocks stay powered with the entry. Expected by the design, but nobody has a figure for how much heat that is.
2. One block among them that does more than idle, for example a device whose driver UEFI did not stop. The looks at memory say that it changed nothing in the watched pages; they say nothing about power.
3. The room, the time the power was off before each boot, or what the board stood next to. The log does not hold them.
4. The spread between boots. One pair of boots cannot show it.

How to find out, cheapest first. None of it writes to a register:

1. Ask the owner for what the logs lack: room temperature, how long the power was off before each boot, how long the firmware's menu stood, what was plugged into USB, and whether the picture stayed on the screen.
2. Repeat the pair in the other order, keep image first, with the same two images: the power off for the same time before each, a thermometer beside the board, both boots equally long, 15 minutes at least. If the difference follows the image, it is the entry. If it follows the order, it is not.
3. In the same visit read a power meter at the plug in both boots at the same heartbeat. It tells at once whether boot 2 takes more power, which the temperature tells only slowly.
4. Only if it is the entry and the owner wants to know which block: questions to the power controller about the other ports' domains and clocks. They only read, but the list of permitted requests would grow, so that is a decision of its own.

**What the decision of 2027-01-01 allows:** images that use way B, on the bench, with someone beside the board from power-on to power-off. Our own limits stay as they are: no new work from 85 °C, power off from 100 °C. An unattended board, or an image for others, needs a new decision or way C. The next visit with way B notes the room temperature and the time the power was off, and compares its temperatures with the table above, so that the cause is not forgotten. Way C stays the plan for the final product.

Task 2.11 stays open for one thing only, the screen. Asked on 2027-01-01 whether picture and live panel stayed on in both boots, the owner said "I think so": a recollection, not an observation made at the time. In visit 4 the owner watches both for the whole boot.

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

The write side is smaller still: `Space::grant` takes one of two values for one register, the chip's command register at offset `0x04`, and there is no other write. First `0x0402`: memory access on, legacy interrupt off, **bus mastering off**. Then the driver stops and resets the chip and gives it its own rings (D5). Only then `0x0406`: bus mastering on. Each write is read back. Visit 3 showed why the first write matters: after the handover the chip has bus mastering **on** (command `0x0007`). So the chip can never write to memory through addresses the firmware gave it. The register shares its word with the status register, whose bits are cleared by writing ones; we write zeros there, which changes nothing.

The address registers are used as found; they are checked to lie inside the port's device memory window and not to overlap, and the kernel refuses to go on otherwise. Nothing else in configuration space is written: no address sizing (which writes all-ones to the address registers), no power-state change, no link setting, no vital-product-data access. If the port or the chip has the energy saving of the PCIe link switched on, **or if that is not known** (no PCI Express capability, or a capability list that does not hold together), the driver does not start: Linux switches it off before some of the settings below, and we have no write for it. QEMU's stand-in chip has no such capability. The exception for it is built in only with `pcie-probe-test`, names that one chip's IDs, and a build with both `pcie-probe-test` and `tegra234` does not compile.

### D5. The driver's start-up, and every write it makes

Names of sources: `main.c` is `r8169_main.c` and `phy_config.c` is `r8169_phy_config.c`, both of Linux v6.12; the rest as in `regs.rs`.

1. **Identify.** Read the transmit configuration register, take bits 20 to 31 under the mask `0xfcf`, look the version up in a table. Unknown version: say so with the number, and stop, with nothing written to the chip's own registers. The only entry is XID `541` (RTL8168H). The register that Realtek's driver uses to name the variant is read and printed.
2. **Quiet.** Mask and acknowledge interrupts. Close the receive gate, wait until nothing is being sent and both queues are empty, then receiver and transmitter off. Take the queues from the chip's own controller, and let it set up its buffer list. These waits are 5 ms at most, and go on with a count in the log when they run out, as Linux does.
3. **Reset**, and wait until the chip clears the bit; 100 ms at most, then the driver stops.
4. **MAC address.** Read six bytes. Reject all-zero, all-ones and multicast addresses. It is never written (D8).
5. **Rings** in our memory: one receive ring and one transmit ring of 256 entries of 16 bytes, one buffer of 2,048 bytes per entry.
6. **PHY on the cable side.** Read its ID and the patch version word (D7), apply the plain settings, restart it (600 ms at most), say what we offer.
7. **Settings of the chip**, with the configuration lock open.
8. **Ring addresses**, high half first, and the lock closed. Start negotiation.
9. **Bus mastering on**, by the board side, only when the driver asks for it here.
10. **Enable** the receiver, and in the second image the transmitter; then filter and settings. Interrupts stay masked while polling (D9).
11. **Link.** The PHY status byte (`0x6C`) gives link, speed and duplex. No link is not an error: the driver reports "down" and keeps polling it once a second.

Every wait has a limit in time, and a limit that is reached returns an error that names the step, or for a setting its source line. Start-up is a state machine of 37 steps driven by the poll, not one long call. Nothing the firmware's own driver left is relied on.

#### The write table

**For the owner's approval. Not approved yet.** These are all writes that reach the chip, in the order in which they are made. The code cannot make another one: the lists are closed types (D8), and the tests compare what the driver sends with them.

- Registers named "MAC OCP", "extended", "PCIe PHY" and "PHY" are behind windows in the chip: `0xb0`, `0x70` with `0x74`, `0x80`, and `0xb8`. Each access is a write of a request to the window, also when the register is only read.
- "clear, then set" keeps all other bits as they are.
- "Gone after" says what undoes the write. **None is meant to last, and we know of none that does.** "reset": a reset of the chip is enough, as far as the sources show; Linux does one at every start. "power": we only rely on removing the power, and a warm restart may leave such a value in place. The evidence that none is kept without power: Linux v6.12 writes each of these registers at every start of this chip. The index value `0x801e` is the exception; Realtek's driver writes that one at every start.

| # | Register | Value | Why | Source | Gone after |
|---|----------|-------|-----|--------|------------|
| 1 | **PCI** `0x04` | `0x0402` | the chip answers register accesses, no legacy interrupt, **bus mastering off**: it cannot touch memory. It is on when we get the chip | PCI standard | power |
| 1a | chip `0xb0`, `0xb8`, `0x74`, `0x80` | the number of a register behind that window, without the write bit | asks for a value that is then only read, before and between the rows below. The first is `0xb0` for MAC OCP `0xd006`, before row 2. Changes nothing but the window itself | main.c:314, main.c:324, main.c:297, main.c:260 | the next request |
| 2 | chip `0x3c` | `0` | no interrupts | main.c:186 | reset |
| 3 | chip `0x3e` | the bits just read; also while running | acknowledge events | main.c:187 | reset |
| 4 | chip `0xf0` | set `0x80000` | nothing from the cable gets in | main.c:2709 | power |
| 5 | chip `0x37` | `0x00`; also when the driver stops | receiver and transmitter off | main.c:184 | reset |
| 6 | chip `0xd3` | clear `0x80` | the chip's own controller gives the queues to us | main.c:5267 | power |
| 7 | MAC OCP `0xe8de` | clear `0x4000` | the chip sets up its buffer list | main.c:5269 | power |
| 8 | MAC OCP `0xe8de` | set `0x8000` | the chip sets up its buffer list | main.c:5272 | power |
| 9 | chip `0x37` | `0x10` | reset; ends by itself | main.c:380 | reset |
| 10 | PHY `0xa436` | `0x801e` | index register: choose the word with the patch version, which is then only read | r8168_n.c:11380 | power |
| 11 | PHY `0xa436` | `0x808a` | index register: choose the next row's word | phy_config.c | power |
| 12 | PHY word `0x808a` | clear `0x3f`, then set `0xa` | channel estimation | phy_config.c:805 | power |
| 13 | PHY `0xa436` | `0x0811` | index register: choose the next row's word | phy_config.c | power |
| 14 | PHY word `0x0811` | set `0x800` | self-tuning of resistors and amplifier | phy_config.c:808 | power |
| 15 | PHY `0xa42c` | set `0x2` | the same | phy_config.c:809 | power |
| 16 | PHY `0xa442` | set `0x800` | 10 Mb/s works | phy_config.c:730 | power |
| 17 | PHY `0xbcde` | `0x1111` times (level read from `0xbcdc`, less 3) | transmit filter, from a level the PHY gives | phy_config.c:817 | power |
| 18 | PHY `0xa442` | clear `0x80` | a PHY power saving mode off | phy_config.c:827 | power |
| 19 | PHY `0xa430` | clear `0x5` | no dozing without a cable, no stopped clock at 10 Mb/s | phy_config.c:830, phy_config.c:725 | power |
| 20 | PHY `0xa400` | `0x9200` | restart the PHY with these settings. A standard register | main.c:2452 | power |
| 21 | PHY `0xa5d0` | `0` | offer no Energy-Efficient Ethernet | phy/realtek.c:738 | power |
| 22 | PHY `0xa408` | `0x01e1` | offer 10 and 100 Mb/s. A standard register | mii.h | power |
| 23 | PHY `0xa412` | `0x0200` | offer 1000 Mb/s. A standard register | mii.h | power |
| 24 | chip `0x50` | `0xc0` | open the lock of the configuration registers, in the chip's working registers only | main.c:391 | reset |
| 25 | chip `0xe0` | what it holds, and `0x2003` | no checksum or VLAN help | main.c:460 | reset |
| 26 | chip `0xec` | `0x27` | largest frame to send | main.c:3902 | reset |
| 27 | PCIe PHY `0x1e` | clear `0x800`, then set `0x1` | tuning of the PCIe side; Linux does not say what each is for | main.c:3396 | power |
| 28 | PCIe PHY `0x1d` | set `0x800` | tuning of the PCIe side; Linux does not say what each is for | main.c:3397 | power |
| 29 | PCIe PHY `0x05` | `0x2089` | tuning of the PCIe side; Linux does not say what each is for | main.c:3398 | power |
| 30 | PCIe PHY `0x06` | `0x5881` | tuning of the PCIe side; Linux does not say what each is for | main.c:3399 | power |
| 31 | PCIe PHY `0x04` | `0x854a` | tuning of the PCIe side; Linux does not say what each is for | main.c:3400 | power |
| 32 | PCIe PHY `0x01` | `0x68b` | tuning of the PCIe side; Linux does not say what each is for | main.c:3401 | power |
| 33 | extended `0xc8` | `0x80002` | sizes of the receive queue | main.c:3026 | power |
| 34 | extended `0xe8` | `0x100006` | sizes of the transmit queue | main.c:3027 | power |
| 35 | extended `0xcc` | `0x38` (low byte) | queue level at which a pause ends | main.c:3034 | power |
| 36 | extended `0xd0` | `0x48` (low byte) | queue level at which a pause begins | main.c:3035 | power |
| 37 | extended `0xdc` | clear `0x1` | restart of the packet filter, first half | main.c:1471 | power |
| 38 | extended `0xdc` | set `0x1` | restart of the packet filter, second half | main.c:1472 | power |
| 39 | extended `0xdc` | set `0x1c` | Linux does not say | main.c:3414 | power |
| 40 | extended `0x5f0` | `0x4f87` (low 2 bytes) | Linux does not say | main.c:3416 | power |
| 41 | chip `0xf0` | clear `0x80000` | the receive gate opens; the receiver is still off | main.c:3418, main.c:2704 | power |
| 42 | extended `0xc0` | `0x0` (low 2 bytes) | Linux does not say | main.c:3420 | power |
| 43 | extended `0xb8` | `0x0` (low 2 bytes) | Linux does not say | main.c:3421 | power |
| 44 | chip `0xd0` | clear `0xc0` | PHY power-down and 10 Mb/s transmitter saving off | main.c:3425, main.c:3428 | power |
| 45 | extended `0x1b0` | clear `0x1000` | Linux does not say | main.c:3430 | power |
| 46 | MAC OCP `0xd412` | low 12 bits: 16,000,000 / (count read from PHY `0xc426`) | the chip's millisecond; not written if the count is 0 | main.c:3434 | power |
| 47 | MAC OCP `0xe056` | clear `0xf0`, then set `0x70` | Linux does not say | main.c:3443 | power |
| 48 | MAC OCP `0xe052` | clear `0x6000`, then set `0x8008` | Linux does not say | main.c:3444 | power |
| 49 | MAC OCP `0xe0d6` | clear `0x1ff`, then set `0x17f` | Linux does not say | main.c:3445 | power |
| 50 | MAC OCP `0xd420` | clear `0xfff`, then set `0x47f` | Linux does not say | main.c:3446 | power |
| 51 | MAC OCP `0xe63e` | `0x1` | a pulse: on | main.c:3448 | power |
| 52 | MAC OCP `0xe63e` | `0x0` | and off | main.c:3449 | power |
| 53 | MAC OCP `0xc094` | `0x0` | Linux does not say | main.c:3450 | power |
| 54 | MAC OCP `0xc09e` | `0x0` | Linux does not say | main.c:3451 | power |
| 55 | chip `0xda` | `0x0800` | largest frame to accept: 2048, the size of a buffer | main.c:216 | reset |
| 56 | chip `0x24`, `0x20` | address of our transmit ring | the chip reads entries here | main.c:178 | reset |
| 57 | chip `0xe8`, `0xe4` | address of our receive ring | the chip reads entries here | main.c:228 | reset |
| 58 | chip `0x50` | `0x00` | close the lock | main.c:391 | reset |
| 59 | PHY `0xa400` | `0x1200` | negotiate. A standard register | mii.h | power |
| 60 | **PCI** `0x04` | `0x0406` | **bus mastering on.** From here the chip can use memory | PCI standard | power |
| 61 | chip `0x37` | `0x08` in the first image, `0x0c` in the second | receiver on; the second also turns the transmitter on | main.c:380 | reset |
| 62 | chip `0x08`, `0x0c` | all ones | let multicast groups through | main.c:2789 | reset |
| 63 | chip `0x40` | `0x03000780` | transmit settings | main.c:2739 | reset |
| 64 | chip `0x44` | `0x0000cf0e` | receive settings; our address, multicast, broadcast | main.c:2497, main.c:398 | reset |
| 65 | chip `0x38` | `0x40` | look at the transmit ring. Second image only, per frame sent | main.c:387 | reset |
| 66 | **PCI** `0x04` | `0x0402` | bus mastering off again, whenever the driver stops for any reason. If it does not read back: up to ten more times, 10 ms apart or more. Once more, without reading back, when the kernel ends by a panic or a fatal exception: if the fan runs, or if the board could not switch itself off | PCI standard | power |

Besides these, three things in the board's **memory** are written, and none is a register: the ACPI entry of way B (D2), in UEFI's memory before the handover; the block with rings and buffers (D6); and a pattern before and behind it. All are gone without power.

Nothing is written to the port, to its control block, to the SMMU, or to the power controller beyond its two read-only questions.

**Rows of Linux's that we leave out:**

| What | Source | Why |
|------|--------|-----|
| the PHY patch | phy_config.c:802 | no vendor code (D7) |
| receiver calibration, PHY `0xbcf6` | phy_config.c:813, main.c:2412 | its value is fetched by *writing* to MAC OCP `0xdd02`, which looks like a door to the chip's fuses. The first thing to try if the link is poor, and the owner's decision |
| Energy-Efficient Ethernet: PHY `0xa432`, chip `0x1b`, extended `0x1b0` bits 0 and 1, MAC OCP `0xe048` | phy_config.c:833, main.c:3423, main.c:2099 | power saving |
| energy saving of the PCIe link: `0x70f` in configuration space, MAC OCP `0xc0ac`, `0xe092`, `0xe094` | main.c:3410, main.c:2918, main.c:2957 | power saving; the first is configuration space |
| chip `0xf2` bit 6 | main.c:3426 | a sleep state for when the computer is off |
| chip `0x53`, `0x54`, `0x56` | main.c:2957, main.c:3432 | the chip loads them from its storage at power-on; not written at all |
| chip `0xe2` | main.c:3909 | groups interrupts; we use none |

### D6. DMA memory

- **Where from:** one block from the board's heap region, allocated once at start-up and never freed: 2 rings of 4 KiB and 512 buffers of 2 KiB, about 1.1 MiB, in whole pages, aligned to 4 KiB. A build-time check ties ring size, entry size and alignment together, so the old file's mistake cannot come back.
- **Addresses:** the kernel runs on UEFI's tables, which map memory at its physical address; the port has no `dma-ranges`; so with the SMMU letting traffic through, the address the chip must be given equals the physical address. The driver does not compute it: the board layer hands it "CPU pointer, bus address, length" triples, so a later SMMU mapping changes one place. The board's memory reaches above 4 GiB, so 64-bit addressing is switched on.
- **Cache:** the driver does not count on the chip seeing the CPU's caches. The device tree marks the port `dma-coherent`, and it works that way under Linux with the SMMU translating; whether it holds after UEFI is not known. *(Changed on 2027-01-01 after an independent review. Before, nothing was written back, and a chip that does not see the caches could have taken old memory for a ring entry, and its content for an address.)* So:
  - The whole block is filled with zeros and written to memory before the chip is given any address. A chip that reads too early finds entries that are not its own.
  - Every buffer and ring entry that changes hands is written to memory before, or read from memory after. The order for handing over: buffer to memory, barrier, entry to memory with the ownership bit last, barrier, then the chip is told. For taking back: entry from memory, ownership, barrier, then the buffer from memory.
  - Four entries share a line of the cache, and only whole lines go to memory. So the CPU never writes to a line in which the chip still owns an entry. Received entries go back four at a time; an entry to send waits until the chip has finished with the others in its line. At most three receive entries are held back by this.
  - The driver does not start if the CPU's cache type register reports lines longer than 64 bytes, or does not say.
  - If the port is coherent after all, this costs a little time and changes nothing else. The model on the PC has both kinds of chip, and one whose changed cache lines also go to memory by themselves, at each barrier of the driver and not in between. The driver's tests run with the non-coherent one. The model assumes lines of 64 bytes and that `to_memory` does what it says; the real cache instruction is tested by nothing on the PC.
  - Task 5.4 still compares known patterns on the board. It now checks this handling, no longer the assumption of coherence.
- **Ordering:** descriptor words are read and written with volatile accesses, in the order "address, then length and flags, then ownership last", with a memory barrier before the transmit-poll register is written and after ownership is read.
- **What keeps the chip inside the block:** only the driver. All addresses it is given point into this block, and the largest frame it may store is the size of one buffer. Nothing in hardware enforces it (D12). On each side of the block lie 64 KiB with a pattern that is checked once a second.
- **Copies:** receive copies each frame out of its DMA buffer into a buffer of the interface layer before any parsing, and hands the DMA buffer back at once. So the parsers never look at memory the chip can still change. Transmit copies in. No zero-copy in this change.

### D7. No firmware patch, in either form

The driver has no code to load a patch file, and it contains no patch written out as tables. Realtek's driver carries the patch as routines of several hundred PHY writes; those are the blob in another spelling, and copying them would break both the clean-room rule and the owner's "no blob" wish. They are not read further than to know they exist. What is taken from the sources is the small set of plain settings in D5.

What may be lost: the patch adjusts the PHY (signal parameters and fixes Realtek does not describe). The likely effects of its absence are a link that settles lower than 1000 Mb/s on some cables, or more receive errors. Evidence is thin: one user report of 1000 Mb/s without the file on one boot, one of 100 Mb/s. Linux itself carries on when the file is missing.

How it is measured, so the result means what it says:

- The patch may survive a warm restart, and the firmware's own driver may load one (facts table; both assumed). So the measuring boot of visit 4 starts from **power off**, with the boot order such that the firmware does not use the network.
- The driver prints the PHY's patch version word at start-up. "No patch present" in the log is part of the evidence. Reading that word means writing an index register in the PHY; that changes nothing lasting.
- Visit 4 records the negotiated speed and the error counters over a fixed transfer, on the cable that is in the board, once cold and once after a warm restart from Linux, and says which is which.

If 1000 Mb/s cannot be had without it, the owner decides between: live with 100 Mb/s (the chat endpoint needs a few kilobytes per second); or allow the file to be read from the USB stick at boot, like the GPU firmware, never committed, with a parser that treats it as untrusted input. The second is a new decision and a new task group, not part of this plan. A third thing must be said plainly: on a warm restart from Linux the chip may simply still carry Realtek's patch. That is not our driver's doing, but it is not "no blob in the chip" either, and the report states which case each number comes from.

The board's chip is the variant whose settings Linux v6.12 lists (visit 1), so there is a clean source for everything but the patch.

**Was the patch in the PHY before Linux?** Not known, and visit 1 could not tell. At start Realtek's driver reads the version word from the PHY. If it is `0x83` already, it writes nothing and notes "patched". If not, it writes its tables, sets the word to `0x83` and notes the same. Afterwards all three values look alike (`rtl8168_check_hw_phy_mcu_code_ver` and `rtl8168_init_hw_phy_mcu`, `n4.c:11129` and `23055`). So:

- *Known:* while Linux ran, patch `0x83` was in the PHY, and that is the version this driver carries for this chip.
- *Not known:* whether Linux wrote it, or the firmware's own Realtek driver did before, or whether it was left from an earlier start. Both drivers load it again at every start, so they expect it to be lost with the power. No source states how long it lasts.
- *What tells us:* the word our driver reads in visit 4, in a boot from power off in which Linux never ran. `0x0083` then means that the firmware loaded it. Another value means that it did not. Our driver changes nothing in either case.

**What running without the patch means for us.** Said plainly: we know of no proof that this chip works well without it, and some signs against.

- Realtek's driver says that this chip needs two corrections besides the patch: a timing value (`RequireAdjustUpsTxLinkPulseTiming` 1), and a per-chip calibration value for the receiver (`RequireAdcBiasPatch` 1). Linux's own driver writes both for this chip, and so neither is vendor code. We write the first. The second we leave out for now, because its value has to be fetched through registers that look like a door to the chip's fuses (D5, rows left out). So our receiver runs on its default calibration. If the link is poor, that row is the first thing to try, before any patch, and it is the owner's decision.
- So the link may settle at 100 Mb/s instead of 1000, drop now and then, or show receive errors, more so on a long or poor cable. It may also be fine. Visit 4 measures it on one cable.
- The fallback needs no vendor code: 100 Mb/s is enough for everything planned here.

### D8. Nothing permanent, by construction

The register interface the driver is given is not "write any offset". It is a set of named operations, and the following do not exist in it:

- any write to the MAC address registers `0x00` to `0x05`, or to the second copy Linux writes for one older version in the extended register space (`0xE0`, `0xE4` there). As far as the sources show, these hold the working address and lose a written value at the next power-on; they are forbidden all the same, by the owner's rule and because we do not need them;
- any value for register `0x50` other than "lock" (`0x00`) and "unlock configuration" (`0xC0`). The other modes of that register drive the EEPROM's pins;
- any access to the eFuse register (`0xDC`), the flash register (`0x30`) or the vital-product-data capability;
- writing the PHY's ID or its one-time-programmable pages.

The values of D5's settings are of a type that can only be made from a row of the table in `settings.rs`, and each register behind a window is named by a closed list.

A test goes through every operation the interface offers and checks the offset and value sets against this list, and against the addresses behind each window; the model on the PC also panics if such a write ever arrives, so every driver test checks it again. In configuration space the same holds through D4.

What is not covered: a chip fault, or a register whose side effect is not public. The settings of D5 write registers whose purpose Linux's source does not always state; each row is taken only if Linux writes it for this version at every start, which is the evidence that it is not a one-time programming step. Removing the power undoes everything this driver sets; the chip's reset alone may not (last column of the write table).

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
- **Visit 2: not read.** The probe stopped at "not mapped for writing". Most likely the page is not mapped at all: UEFI maps the devices named in `T234ResourceConfig.c` and those its drivers ask for, the SMMU is not in that list, and this firmware has no driver for it (source: edk2-nvidia `r36.4.5`). The check asks the MMU about a write, because all device pages the kernel uses are also written. For a pure read that is stricter than needed, and it cannot tell "read-only" from "not mapped".
- The check is **left as it is**. Asking about a read instead would not help, as there is most likely nothing mapped to read. What would help is a page-table entry of our own after the handover. `one_page::map_like` can add one, but only once per boot, and the fan's speed signal uses that. Proposal for a later image, not for visit 3: let it take its one spare table only when it needs one (on the board the fan's page needed none), then make one marked read as the last act of the probe. Linux reads this register at every start and its device tree gives the SMMU no clock or power domain of its own, so the read should be safe.
- Until then it is **open** whether the SMMU lets stream `0x09` pass without set-up. That UEFI's network driver works speaks for it, but is no proof for the time after the handover.
- If it passes through (expected): we say plainly in the guide that the chip is not confined.
- If it blocks stream `0x09`: receive would fail silently. Then this change stops at the board stage until `tegra-smmu-isolation-v1` can attach that stream, and the SMMU work is pulled forward.
- `tegra-smmu-isolation-v1` lists the PCIe stream IDs as `0x10` to `0x17`. The device tree says `0x09` for this port and `0x13` for the NVMe port. A task corrects that text.
- Under `smallaios-guest-containment-v1` the layer below SmallAIOS owns the second translation stage, and the DMA block of D6 is the only memory it has to open to this chip. That is why D6 keeps it in one block with its addresses handed in.

**How the chip's access to memory is confined, stated plainly: it is not, by any hardware.** Once bus mastering is on, a fault in the chip, or a wrong address from us, could overwrite any memory. What stands against it:

1. Bus mastering is off from our first write until the chip was reset and has our addresses.
2. All addresses come from one block that is checked page by page to have the same address for the CPU and on the bus; the code that makes them cannot name another.
3. Bus mastering goes off when the driver stops for any reason. If the chip's command register does not read back as written, the driver tries up to ten more times, at least 10 ms apart. If that fails, it prints **"THE CHIP MAY STILL USE MEMORY. Switch the board off"**, and the heartbeat says `net=SWITCH-OFF` from then on.
   A panic or a fatal exception of the kernel takes it away, too: one write, which takes no lock, is made at most once, and is not read back, because a read could fault again. On a port that is dead this write could stop the CPU for good, so nothing the board needs waits for it. If the fan runs, it is told to run at full speed first. If it does not, the board switches itself off after ten seconds, as without a network chip, and that ends the chip's access too; until then the chip keeps it. The write is then made only if the power-off failed. Two gaps stay: a kernel that hangs without an error makes no such write, and a write that stops the CPU may not have reached the chip. In both cases the board has to be switched off by hand.
4. What is left is noticing. It does not prevent anything.

| If | What happens | What is seen |
|----|--------------|--------------|
| the SMMU **blocks** the chip | no frame arrives and nothing is written anywhere. The chip, the bus, or neither may report it | "the chip reports a failed memory access" or "the bus reports that an access of the chip was refused": the driver stops and bus mastering goes off. If nobody reports it: link up, and the counter of received frames stays 0. Both mean: stop, and pull the SMMU work forward |
| the chip **does not see our rings**, for whatever reason | it finds entries that are not its own and stores nothing | `overruns` rises and `rx` stays 0. No second boot |
| the SMMU **translates** with something left from UEFI | the chip's writes may land elsewhere | as in the next two rows, or as above |
| the chip writes **just beside** its block | the pattern changes | within a second "MEMORY BESIDE THE CHIP'S BLOCK CHANGED. Switch the board off"; the driver stops and bus mastering goes off |
| the chip writes **far away** | may go unseen. UEFI's old memory is compared for five minutes; the kernel's own memory is not | possibly a crash or wrong results. The reason why this image is for attended tests, and why every session ends by switching the board off |

What is at stake in the worst case is the content of memory, which is gone with the power. We know of no way for the chip to reach the board's storage by itself. That is an inference: no source we found says whether a write from this port could reach the registers of another device. And a kernel with overwritten memory is not predictable. After the handover this image has no code that writes to any storage.

#### Open item: let the SMMU confine this one chip

**Planning only. Nothing of this is built, and no write to the SMMU is approved.** The aim: the chip reaches its block of 1.1 MiB and nothing else, and everything else on the board stays as UEFI leaves it.

What the sources say:

- The port's traffic (stream `0x09`) goes through the unit that the device tree calls `smmu_niso1`. It is an SMMU-500 with **two** instances, at `0x8000000` and `0x7000000`, which have to be given the same settings (`tegra234.dtsi`; Linux `arm-smmu-nvidia.c`).
- Two bits of its global control register decide about everybody: bit 0 lets all traffic pass unchecked, bit 10 blocks streams without an entry (Linux `arm-smmu.h`).

What it would take:

| Step | Content | Effort (estimate) |
|------|---------|-------------------|
| 1. Look | Map the two instances' pages after the handover (needs a second page-table entry of our own, or a small table for them), then read: the global control register, the ID registers, and which stream entries and contexts are in use. Reading only | small: about 150 lines, one attended boot |
| 2. Decide | If UEFI left bit 0 set, the unit is off for all. Switching it on for one stream then also touches the others: they pass only if bit 10 is clear, no old entry matches them, and nothing else is left over. That is a change for every device behind the unit, and the owner's decision | none in code |
| 3. Table | A table that maps only the block, each page to itself, readable and writable, not executable. Three levels of 4 KiB pages: 4 or 5 pages of memory. Written to memory like the rings, as the unit's own view of the caches is not known either | small: about 150 lines, tested on the PC |
| 4. Attach | In both instances: one context with that table, old translations dropped with a limited wait, then one stream entry for `0x09`, and last the switch for that stream. All **before** bus mastering goes on. Read back each. If the kernel has no free entry, or a value does not read back: do not start the driver | medium: 300 to 500 lines |
| 5. Faults | Poll the fault registers of the context once a second, as we do with the guards; on a fault stop the driver and print the address. No interrupt needed | small: about 100 lines |
| 6. Test | QEMU's `virt` machine has only an SMMUv3 (version 10.2.1: "Valid values are none, smmuv3"), so the writes can be tested only against a register model of our own on the PC. Board: one boot with the block mapped, and one in which a single page of it is left out on purpose, to see the fault | medium, two attended boots |

- **Stage 1 or stage 2?** Either can do it. Recommended is **stage 1**: stage 2 belongs to the layer below us once SmallAIOS runs contained, and a stage-1 table then still works on top of it.
- **What can go wrong:** a wrong write here can cut off devices that work now (by NVIDIA's device tree the screen goes through another unit, `smmu_iso`; USB and storage would have to be checked), or the secure firmware may not let us write at all. Everything is gone without power.
- **Relation to `tegra-smmu-isolation-v1`:** that change takes over the units as a whole and denies every stream that is not attached. This item is its smallest first piece: one stream, a fixed table, no allocator of addresses. The code belongs in that change's `smmu/` module, and steps 1 and 4 would be its first tasks on hardware. That change has to be corrected first: stream `0x09` instead of `0x10` to `0x17`, the two instances, which it does not mention, and its QEMU test, which asks for an SMMUv2 that QEMU's `virt` does not offer.
- **When:** not needed for the first packet under supervision, if the owner accepts an unconfined chip (open question 12). **Recommended before** any boot that is unattended, runs for long, or runs beside something that matters.

### D13. Testing without the board, and what each test proves

| Test | Proves | Does not prove |
|------|--------|----------------|
| **Register model on the PC.** A model of the chip as the facts describe it: reset bit, lock register, ring registers, descriptor ownership, PHY access with its ready bit, PHY status, receive filter. It has faults that can be switched on: reset never completes, PHY never ready, all-ones reads, bad lengths, ownership never returned, link flapping | Our logic against our reading of the facts: order of steps, limits, bounds, the never-written list, recovery | That the facts are right or complete. The model is written from the same sources as the driver, by us |
| **Interface layer and TCP on the PC**, with a loop-back device and with the model, including loss, reordering and duplication | Protocol behaviour, limits, timeouts | Timing on the board |
| **Fuzzing** (D11) | No panic or out-of-bounds access on hostile input | Correct protocol behaviour |
| **QEMU: marked read and the question to the firmware.** A read that faults on purpose; QEMU's UEFI asked for its PCI devices with and without a network device attached | That a fault on a probe read is caught and reported, and that "the firmware lists nothing" leads to no raw read | That a dead Tegra block faults rather than hangs, or that NVIDIA's firmware answers like QEMU's |
| **QEMU: way B.** The entry installed for real in QEMU's UEFI; also refused, already there, a failed first `ExitBootServices`, a chip left running, and old memory changed on purpose | That the entry is at the handover and is valid, that every failure leaves an ordinary probe, and that the watch finds a changed page | That NVIDIA's firmware then leaves the port on: QEMU's has no such code. That the watch finds a device's write: the test changes the page with the CPU |
| **QEMU: ECAM reader** against the `virt` machine's own host bridge with any PCI device attached | The reader, capability walk and limits on a second, independent implementation of configuration space | Anything about the Tegra port |
| **QEMU: the stack end to end** through `rtl8139` in C+ mode, driven by a small test-only front end that shares the ring code (same descriptor format; ring address and command registers at the same offsets; transmit-poll at `0xD9` instead of `0x38`) | Ring handling, 64-bit addresses, barriers and DMA against QEMU's implementation; ARP, ping, TCP and HTTP from a real client (the test runner) in CI | The 8168's start-up, its PHY, its version settings. It is a relative, not the chip. The front end is test-only and is never built into a board image |
| **QEMU: the network image** (`orin-net`), with an `rtl8139` behind the port, and with the port off, asleep, dead, empty or on another machine | That probe, command register, chip registers, marked reads, heartbeat and poll work together; that the chip is kept off memory first; that an unknown chip is refused; that without a usable port, or if nothing is known of the link's power saving, one line says why and nothing is written; that a chip whose access cannot be taken away leads to the alarm; that a panic and a fatal exception take it away | The start-up itself: QEMU has no chip of our version, so the driver stops after reading the version |
| **The board** | Everything else | — |

`e1000e`, `igb` and `virtio-net` would test the stack but none of the driver; `rtl8139` C+ tests the stack and the shared ring code, which is why it is chosen. If the front end turns out to cost more than a day or two, a `virtio-net` driver is the fallback for the end-to-end test, and the table above is corrected.

### D14. Stages and attended visits

Every visit is attended from power-on to power-off. Each ends at once on: a missing heartbeat, a temperature warning, a `FATAL` line, or the owner's word.

| Stage | Work | Visit | The owner sees | Ends when |
|-------|------|-------|----------------|-----------|
| 0a | Facts under Linux. Done 2027-01-01, after visits 2 and 3 | **1** (Linux, owner types) | command output on the terminal | all commands have run; output kept outside the repository |
| 0b | Probe image | **2** | lines `[pcie]` before and after the handover: port up or down, IDs, link, chip version, SMMU state | the probe's last line, or 60 s |
| gate | A, B or C (D2) | **3**, only if A failed and the owner agreed to B. Done 2027-01-01: B, by the owner's decision, for attended bench tests | the same lines with the table entry installed; whether the chip was left running; whether UEFI's old memory changes; screen, fan, temperature and stick files as before | the watch's last line, after five minutes; before it one boot without the entry to compare |
| 1 | Driver, model, fuzz targets, QEMU tests (PC only; may start before visit 1) | — | CI results | — |
| 2 | Chip start-up on the board, first boot from power off | **4** | chip version and variant, the PHY's patch word, link speed, MAC shown as "set", counters; a pattern test sent to and from a machine on the cable; the same once more after a warm restart from Linux | link and pattern results printed for both boots |
| 3 | Interface layer | **5 — M1** | `ping` from the other machine is answered, IPv6 first, then IPv4 | 1,000 pings each, loss and times recorded |
| 4 | TCP data and HTTP | **6 — M2** | `curl` to `/health` answers; 1,000 requests; the cable pulled and put back | all answered or the failures explained |
| 5 | Chat endpoint | **7 — M3** | a chat request from the other machine streams Granite's answer; the comparison script runs | the script's runs are done |
| 6 | Soak | with 7 or separate | 30 minutes of mixed traffic beside an inference run: tick gaps, temperature, counters | 30 minutes or any stop condition |

Stage 1 does not wait for the board. Stages 2 to 6 wait for the gate.

## Linux visit

Typed by the owner on the board under its own Linux. **Nothing here writes to a register or takes the interface down**, and only one file is written, in the owner's home directory (beside it `sudo` keeps its own log and time stamp, as always). The output goes through a filter that removes the MAC address and network addresses before anything is shown or saved. It is still kept outside the repository; only the facts go into this file.

**Changed on 2027-01-01.** The first version of this list held commands that look like reading and are not. **The row `0x60` of the register list needs care, too** (found 2027-01-01): its bytes 4 to 7 hold the last value the driver read through an index register, and its regular self-check reads the PCIe serial number that way, which is built from the MAC address. Written backwards, so no filter for the address finds it. The command prints dashes there, and for the last eFuse value in row `0xd0`.

Found in the sources: Realtek's driver 8.053.00 as NVIDIA ships it with L4T 36.4.4 (and 36.5; the board has 36.4.7), and Linux v5.15, which that L4T is based on:

| Left out | Why | Where the fact comes from now |
|---|---|---|
| `ethtool -d` | writes the PHY's page register and the index registers of three inner register sets (`rtl8168_get_regs`) | `debug/registers` for the first 256 bytes; version bits also from visit 2 |
| `ethtool <interface>`, and `speed` in `/sys/class/net` | writes the PHY's page register (`rtl8168_gset_xmii`) | the PHY status byte (`0x6C`) in `debug/registers` |
| `ethtool -S` | writes the address of a buffer into the chip and lets the chip write there (`rtl8168_dump_tally_counter`) | not needed |
| `ethtool --show-eee` | writes the PHY's page register and an index register (`rtl_ethtool_get_eee`) | `eee_enable` in `debug/driver_var` |
| `lspci` in every form | `-vv` reads the vital product data, which writes an address into configuration space first (`pci_vpd_read`), and it holds private numbers. And each look at a device behind this kind of port makes Linux set the port's address window first | IDs, regions, capabilities, link and power state: visit 2. Interrupt kind: `msi_irqs` |
| `clk_summary` | asks the power controller about every clock | the one clock's own files, which show what Linux remembers |
| `regulator_summary` | measures supplies over I2C | name and state of the one supply |

All of these are usual and harmless on a desktop. They are out because the rule for this visit is "no write".

```sh
# 0. First, alone: sudo -v   (else pasted lines are taken for the password)
# 1. The filter. Reads the address from Linux's memory, only to remove it.
IF=$(basename /sys/bus/pci/devices/0008:01:00.0/net/*); P=/proc/net/r8168/$IF/debug
MAC=$(cat /sys/class/net/$IF/address); OUT=~/eth-facts.txt; echo ${#MAC}   # must print 17, else stop
say() { [ ${#MAC} = 17 ] || { echo "STOP: no filter"; return 1; }
  sed -u -E -e "s/$MAC/HIDDEN/Ig" -e "s/${MAC//:/ }/HIDDEN/Ig" -e "s/${MAC//:/}/HIDDEN/Ig" \
  -e 's/([0-9a-f]{2}[:-]){5}[0-9a-f]{2}/HIDDEN/Ig' -e 's/([0-9a-f]{0,4}:){4,}[0-9a-f]{0,4}/HIDDEN/Ig' \
  -e 's/[0-9a-f:]*::[0-9a-f:]*/HIDDEN/Ig' -e 's/([0-9]{1,3}\.){3}[0-9]{1,3}/HIDDEN/g' \
  -e 's/(pci_sn_[lh] = ).*/\1HIDDEN/' | tee -a "$OUT"; }

# 2. The driver, and what it says about the chip
cat /sys/module/r8168/version 2>&1 | say
ls $P 2>&1 | say
cat $P/driver_var 2>&1 | grep -E '^(driver version|chipset|chipset_name|sw_ram_code_ver|hw_ram_code_ver|HwHasWrRamCodeToMicroP|NotWrRamCodeToMicroP|HwIcVerUnknown|HwPkgDet|efuse_ver|rtl8168_rx_config|cp_cmd|rx_buf_sz|aspm|eee_enable|RequireAdcBiasPatch|RequireAdjustUpsTxLinkPulseTiming|irq_nvecs)[[:space:]]' | say
cat $P/registers 2>&1 | sed -nE -e '/^0x(40|50|e0):/p' \
  -e 's/^(0x60:\s+(\S+ ){4})(\S+ ){4}(.*)/\1-- -- -- -- \4/p' -e 's/^(0xd0:\s+(\S+ ){12})(\S+ ){4}.*/\1-- -- -- --/p' | say

# 3. What the kernel said at start, and the interrupt kind
sudo dmesg 2>&1 | grep -iE 'r8168|140a0000|arm-smmu' | say
grep -E "$IF|r8168" /proc/interrupts 2>&1 | say
cat /sys/bus/pci/devices/0008:01:00.0/msi_irqs/* 2>&1 | say

# 4. The working port: clock, power domain, supply, SMMU group, places
sudo sh -c 'cd /sys/kernel/debug/clk/pex2_c8_core && grep . clk_rate clk_enable_count' 2>&1 | say
sudo cat /sys/kernel/debug/pm_genpd/pm_genpd_summary 2>&1 | grep -iE 'pcie|pex' | say
grep -liE '3v3.?pcie' /sys/class/regulator/*/name | while read -r f; do case $(readlink -f "${f%/name}") in
''|*i2c*|*spi*) echo "$f: not read, on I2C or SPI";; *) grep -H . "$f" "${f%name}state";; esac; done 2>&1 | say
cat /sys/bus/pci/devices/0008:01:00.0/iommu_group/type 2>&1 | say
sudo grep -iE '140a0000|2a0[0-9a-f]{5}|35[23][0-9a-f]{7}' /proc/iomem 2>&1 | say
G=$(readlink -f /sys/bus/gpio/devices/gpiochip*)
case "$G" in ''|*'*'*|*i2c*|*spi*) echo "gpio: not read, a pin chip sits on I2C or SPI, or the list is missing";;
*) sudo cat /sys/kernel/debug/gpio | grep -iE 'pcie|pex|regulator|AA\.0?5';; esac 2>&1 | say

# 5. How the firmware described the hardware
D=/sys/firmware/devicetree/base/bus@0
for n in pcie@140a0000 ethernet@2310000 ethernet@6800000 ethernet@6900000 ethernet@6a00000 ethernet@6b00000
do if [ ! -d $D/$n ]; then echo "$n: no such node"; elif [ ! -e $D/$n/status ]; then echo "$n: no status, which means on"
else echo "$n: $(tr -d '\0' < $D/$n/status)"; fi; done 2>&1 | say
ls $D/pcie@140a0000 2>&1 | say
ls /sys/firmware/efi/efivars 2>&1 | sed -E 's/-[0-9a-f]{8}-.*//' | grep -iE 'quickboot|hardwaredescription' | say

# 6. Nothing private in the file? Must print 0
grep -ciE "$MAC|${MAC//:/ }|${MAC//:/}|$(uname -n)" "$OUT"
```

**Never** read the other files in `debug/`, and nothing in `test/` beside it: `eth_phy`, `pcie_phy`, `ext_regs`, `tally` and `mac_mcu_bp` write registers, and `test/cdt` starts a cable test that interrupts the link. So no `cat *`. Also not: `ethtool` with any option, `lspci`, `setpci`, Realtek's own tools, `modprobe`, `ip link set`, `nmcli`.

Assumed before it ran (and true): that the board's driver is release 8.053.00, like the L4T releases before and after the board's. If `debug/` is missing or the version is another one, stop after the two `ls`-and-version lines of block 2, go on with block 3, and read the source of that release first.

**Done on 2027-01-01**, blocks 1 to 6 with 2b and 2c. What it gave is in D1, "What the Linux visit showed". The driver was release 8.053.00, as assumed.

What we wanted out of it: the variant (`chipset` in release 8.053.00: 28 is Realtek's method 29, 29 is 30, 34 is 35, 35 is 36); whether a PHY patch was written and which (`hw_ram_code_ver`, `sw_ram_code_ver`); the chip's working settings to compare with D5; MSI or MSI-X; the clock rate; the state of the port's 3.3 V supply and its pin; the IOMMU group type; the status of the SoC's own Ethernet nodes; whether the firmware has a quick-boot setting.

## Risks / Trade-offs

- [The port is off after the handover and B does not work] → C, as its own change; this change's PC work is not lost, its board stages wait.
- [B changes something else at the handover] → it does, by the source: more blocks stay powered, USB stays active, the screen rule changes (D2). Visit 3 compares the working features with and without it and checks that no device is left writing to memory; any difference we cannot explain ends B. Visit 3 found no writer, and one difference that is not explained: 4.2 °C more after five minutes. By the rule just named that would end B; the owner accepted it on 2027-01-01 for attended bench tests (D2, open question 11). The cause stays open.
- [The firmware never starts the port on our boot] → the probe asks the firmware before any raw read; B2 or C follows (D2).
- [A firmware device is still writing to memory after the handover] → bus mastering stays off until our driver has reset the chip (D4); the probe reports a running receiver and checks a memory pattern.
- [A patch from Linux or the firmware is still in the chip, and we credit the result to our driver] → cold boot for the measurement; the patch word is printed; the report says which boot each number is from (D7).
- [A read of a dead block hangs the kernel or raises a fault] → the firmware is asked before the handover and the BPMP after it; each first access is announced; faults on probe reads are caught and pending aborts are looked for (D1); the probe is its own image. A read that never returns ends the visit by hand.
- [The chip is not the variant we plan for] → the version table is keyed by what the chip says; an unknown version stops with its number; visit 1 tells us before any driver code is written for the wrong one. For a variant Linux v6.12 does not know, the settings have no clean source yet (D7).
- [The link stays at 100 Mb/s without the patch] → measured in visit 4; owner decision (D7).
- [The SMMU blocks the chip's stream] → still open, visit 2 could not read its register (D12); if it does, stop and pull the SMMU work forward.
- [The chip writes outside its buffers] → not preventable here. One fixed block, correct sizes checked at build time, and a pattern around the block that is checked once a second (D12). What the SMMU could do about it is an open item there.
- [The chip does not see the CPU's caches] → every hand-over goes through memory (D6).
- [The chip's access to memory cannot be taken away] → tried again, then an alarm that asks for the power to be cut (D12).
- [A setting does harm on this board] → each is written by Linux at every start of this chip version; the PCIe side's six rows matter most, because they tune the link that we reach the chip through. The worst case seen from here is a chip that stops answering until the power is removed: reads give all ones, the driver says so and stops.
- [Settings survive a warm restart, and Linux or UEFI then behaves differently] → every session ends with the power removed, not with a restart.
- [Energy saving of the PCIe link is on after the handover] → the driver does not start, and says so; then a write for it has to be proposed to the owner.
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

1. **May we try way B (keep the port alive with a temporary table entry in memory), and B2 (first ask the firmware to start the port) if the firmware did not start it?** **Answered 2027-01-01: B yes, on one attended visit. B2 is not needed, because the firmware had started the port. No write to a register of the port or the chip is approved.** *Recommendation was: yes, on one attended visit, as a step to the first milestones, with C planned as its own change afterwards.* It writes nothing to the board, but it also keeps USB and every other block the firmware used powered, and may change how the screen is handed over (D2). If visit 3 shows any device still writing to memory, B is dropped. *(Visit 3 showed none in the watched memory.)*
2. **If C is needed, is it wanted now or after M1 via B?** *Recommendation: after M1 if B works; at once if B fails, since nothing on the board can go on without a live port.* C is the largest item (1,500 to 2,500 lines and four to eight visits, estimated) and needs the BPMP list opened to power, clock and reset changes for this port.
3. **If the link will not reach 1000 Mb/s without Realtek's PHY patch: accept 100 Mb/s, or allow the file on the USB stick?** Needed after visit 4. *Recommendation: accept 100 Mb/s; it is far more than the chat endpoint needs, and it keeps the board free of blobs for networking.*
4. **Is the board's network a bench network where plain HTTP without login is acceptable?** Needed before visit 6. *Recommendation: yes for the bench; nothing else until TLS and login exist on the board.*
5. **Should TCP with data and the HTTP server stay in this change, or move to their own?** *Recommendation: keep them here up to the health endpoint, because a driver is not proven until TCP has run over it; if stage 4 grows past its estimate, split the chat endpoint off.*
6. **Is a test-only front end for QEMU's `rtl8139` worth a day or two, to get the stack and the ring code tested end to end in CI?** *Recommendation: yes.* Without it nothing in CI sends a frame through code that will run on the board.
7. **Realtek chip or the SoC's own MAC?** Looked up: NVIDIA staff say the module's Ethernet is the Realtek chip and that the Orin NX offers Ethernet only through PCIe or USB. Visit 1: all five MAC nodes of the SoC are `disabled` in the board's device tree. *Recommendation: the Realtek chip; there is no alternative on this hardware short of a USB adapter, which would need a USB host stack we do not have.*
8. **IPv4 address: DHCP or static?** *Recommendation: IPv6 link-local for the first ping (no set-up), DHCP by default for IPv4, a static address from the stick file when wanted.*
9. **Is a result taken after a warm restart from Linux, where Realtek's patch may still be in the chip, acceptable for everyday bench use?** *Recommendation: yes for convenience, as long as every published number comes from a cold boot and says so.*
10. **May the first Linux visit include Realtek's driver's own status file and its plain register list?** Corrected 2027-01-01: `ethtool -d`, which stood here, is **not** only reading. Realtek's driver writes index registers and the PHY's page register for it. It is out, and so are the other commands that write (see "Linux visit"). What is left: `debug/driver_var`, which prints the driver's variables and touches no register, and `debug/registers`, which reads the chip's first 256 bytes one by one and writes nothing. **Answered 2027-01-01: yes. The owner ran both, as blocks 2b and 2c.** *Recommendation was: yes to both; the first is the only way under Linux to get the variant and the patch state.*
11. **The board was 4.2 °C warmer with the entry than without, and 3 °C was our limit for going on without talking about it. What now?** **Answered 2027-01-01: the owner accepts the extra heat for attended bench tests and agrees to go on with way B.** The choices were (a) repeat the two boots in the other order, equally long, with a room thermometer and a power meter, and decide then; (b) accept the warmth for bench use, without knowing its cause; (c) drop way B and go to way C now. The recommendation had been (a); the owner chose (b). The condition itself stays missed. Not covered by the answer: a board that runs unattended, and any image given to others. The cause is still open; (a) remains the way to find it.

12. **May the kernel make the writes of "The write table" (D5) in attended bench tests?** Open. Until the owner says yes, the image is a candidate and does not go on the board. What is asked: two values for one register of the chip's configuration space; about sixty writes to the chip's own registers, each also made by Linux at every start; and, in between, permission for the chip to use memory with nothing in hardware that confines it (D12). Nothing in the list is kept without power, as far as any source shows. Of 17 settings Linux does not say what they do; six of them tune the PCIe side. *Recommendation: yes, in two steps, each with its own yes: first the image that only listens, then, if that boot was clean, the one that answers one ping. An independent review of the code and the table comes before both.* *The review of 2027-01-01 said no to the images of that day, for four reasons: old memory in place of rings, power saving "not known" taken for "off", no alarm if the access cannot be taken away, and no switch-off on a panic. All four are changed (D4, D6, D12). Somebody else has to look at the changes before the question is put.*
13. **Is it right to leave out the receiver calibration (`0xbcf6`) at first?** Linux writes it for this chip. To get its value we would have to write to a register that looks like a door to the chip's fuses; Linux does just that at every start, so it most likely only selects what is read. *Recommendation: leave it out. Ask again only if the link is poor.*

## Sources

- [Linux v6.12 `r8169_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_main.c), [`r8169_phy_config.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_phy_config.c), [`r8169_firmware.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_firmware.c) — registers, version table, firmware names, start-up order
- [Realtek `r8168` (GPL), mirror, `r8168_n.c`](https://github.com/mtorromeo/r8168/blob/master/src/r8168_n.c) — Realtek's names for the chip variants and firmware files, how it tells variants apart, that it carries the PHY patch in its source and skips it when the PHY reports it present, and what its status file shows. Read for those facts only; its patch tables are not read
- Realtek's driver 8.053.00 as NVIDIA ships it, mirror [`OE4T/linux-nv-oot`, tag branch `l4t/l4t-r36.4.4`](https://github.com/OE4T/linux-nv-oot/tree/l4t/l4t-r36.4.4/drivers/net/ethernet/realtek/r8168), and Linux v5.15.148 (`drivers/pci/vpd.c`, `pcie-designware-host.c`, `drivers/clk/clk.c`, `drivers/regulator/core.c`, `drivers/gpio/gpiolib.c`) — which commands of the Linux visit write registers and which do not. Read for that only
- [Linux v6.12 `tegra234.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234.dtsi) and [`tegra234-p3768-0000+p3767.dtsi`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/boot/dts/nvidia/tegra234-p3768-0000%2Bp3767.dtsi) — port 8, its blocks, windows, lanes, interrupts, stream ID
- Linux v6.12 headers: [`tegra234-clock.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/clock/tegra234-clock.h), [`tegra234-reset.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/reset/tegra234-reset.h), [`tegra234-powergate.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/power/tegra234-powergate.h), [`tegra234-mc.h`](https://github.com/torvalds/linux/blob/v6.12/include/dt-bindings/memory/tegra234-mc.h), [`bpmp-abi.h`](https://github.com/torvalds/linux/blob/v6.12/include/soc/tegra/bpmp-abi.h)
- [Linux v6.12 `pcie-tegra194.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/pci/controller/dwc/pcie-tegra194.c) — order of the port's bring-up, supplies, pins and reference clock, for sizing way C
- [edk2-nvidia `r36.4.5`, `PcieDWControllerDxe/PcieControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/PcieDWControllerDxe/PcieControllerDxe.c) — ECAM set-up, shutdown at the handover; [`Jetson.defconfig`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/Jetson/Jetson.defconfig) and [`NVIDIA.fvmain.fdf.inc`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/NVIDIA.fvmain.fdf.inc) — which drivers the firmware contains
- edk2-nvidia `r36.4.5`, the other places that test for an ACPI entry at the handover: [`DeviceDiscoveryDriverLib.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Library/DeviceDiscoveryDriverLib/DeviceDiscoveryDriverLib.c), [`XhciControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/XhciControllerDxe/XhciControllerDxe.c), [`XusbControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/XusbControllerDxe/XusbControllerDxe.c), [`NvDisplayControllerDxe.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Drivers/NvDisplayControllerDxe/NvDisplayControllerDxe.c); lane PHY and lane-group drivers for sizing: [`TegraP2UDxe`](https://github.com/NVIDIA/edk2-nvidia/tree/r36.4.5/Silicon/NVIDIA/Drivers/TegraP2UDxe), [`UphyConfigurationDxe`](https://github.com/NVIDIA/edk2-nvidia/tree/r36.4.5/Silicon/NVIDIA/Drivers/UphyConfigurationDxe); [`NVIDIA.common.dsc.inc`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Platform/NVIDIA/NVIDIA.common.dsc.inc) — the quick-boot setting
- edk2-nvidia `r36.4.5`, for way B: [`EqosDeviceDxe`](https://github.com/NVIDIA/edk2-nvidia/tree/r36.4.5/Silicon/NVIDIA/Drivers/EqosDeviceDxe) — the one listener to the ACPI entry; [`PlatformBm.c`](https://github.com/NVIDIA/edk2-nvidia/blob/r36.4.5/Silicon/NVIDIA/Library/PlatformBootManagerLib/PlatformBm.c) — who tests for it and stores settings, and when; `T234ResourceConfig.c` and `SystemResourceLib.c` — which device pages are mapped
- NVIDIA's EDK2 [`r36.4.5`](https://github.com/NVIDIA/edk2/tree/r36.4.5): `MdeModulePkg/Core/Dxe` (`InstallConfigurationTable.c`, `DxeMain.c`, `Event.c`), `NetworkPkg/SnpDxe/Snp.c`, `MdeModulePkg/Bus/Pci` (`XhciDxe`, `NvmExpressDxe`, `PciBusDxe`, `PciHostBridgeDxe/PciRootBridgeIo.c`) — what happens when the entry is installed and at the handover
- ACPI specification 6.5, §5.2.5.3, §5.2.6 and §5.2.8 — root pointer, table header, extended system table
- [NVIDIA forum: "Enable Ethernet Controller in Orin NX 8GB Devicetree"](https://forums.developer.nvidia.com/t/enable-ethernet-controller-in-orin-nx-8gb-devicetree/286982) — the chip is on the module, on controller 8
- [Jetson Orin NX and Orin Nano Design Guide DG-10931-001](https://www.mouser.com/pdfDocs/Jetson_Orin_NX_Series_and_Orin_Nano_Series_Design_Guide_DG-10931-001_v11.pdf) — Ethernet pins of the module (search result only)
- [Jetson Linux Developer Guide r36.4, Orin NX and Nano adaptation](https://docs.nvidia.com/jetson/archives/r36.4/DeveloperGuide/HR/JetsonModuleAdaptationAndBringUp/JetsonOrinNxNanoSeries.html) — lane configurations
- [QEMU v10.2.1 `hw/net`](https://github.com/qemu/qemu/tree/v10.2.1/hw/net) and [`rtl8139.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/rtl8139.c) — which network chips QEMU models; C+ mode registers
- [Seeed reComputer J401 schematic](https://files.seeedstudio.com/wiki/J401/reComputer_J401_SCH_V1.0.pdf) — one "RJ45 GbE" block on the carrier (search result only)
- User reports on running without the PHY patch: [NanoPi R4S image without the file, link at 1 Gb/s](https://github.com/oemaix/janus-os/issues/5); [Debian note, link at 100 Mb/s](http://www.maibun.org/~nt/technicalnote/debian11/A68N.html) (search result only)
- [Issue in another hobby kernel reporting this chip after a UEFI boot on an Orin Nano](https://github.com/SLM-OS/SLM-Operating-System/issues/1347) — chip naming and the address of region 2; no code read
