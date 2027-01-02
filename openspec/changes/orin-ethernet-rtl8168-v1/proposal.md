# Ethernet on the bare Orin NX

> **Stage: planning.** No code yet. The first two steps only read: one visit under the board's own Linux, one boot of a probe image. What they find decides how large the rest is.

## Why

On the bare Orin NX, SmallAIOS can answer a prompt but nobody can reach it: there is no network driver. The answer appears on the serial port and the screen only. The comparison with llama.cpp therefore has no client-side times for SmallAIOS ("none: no network driver"), and the chat endpoints that the container build serves do not exist on the board.

A network cable is now plugged into the board. The owner wants the driver written by us, in Rust, with no C and, if possible, no vendor blob.

Reading the code and the sources for this plan turned up three things the owner should know before anything else:

1. **The network chip is on NVIDIA's module, not on the Seeed carrier.** It is a Realtek gigabit chip behind one of the Tegra234's PCIe root ports (controller 8). The carrier only holds the socket. No MAC of the SoC itself is wired to a socket on this carrier, so there is no second way to the cable.
2. **NVIDIA's UEFI switches that root port off when we leave it, if it switched it on at all.** Its source says so for a device-tree boot, which is how the board boots today. So after `ExitBootServices` the chip is most likely unreachable until the root port is powered and trained again. It is also not known whether the firmware starts this port on a boot from the USB stick (its build has "quick boot" on). Whether either is true on this board, and whether it can be avoided, is the first thing to read.
3. **The repository already has a file called `net/src/rtl8169.rs` and a network "stack", and neither works as it stands.** The driver was written for the Jetson Nano in February 2026 and never met hardware; its descriptor ring layout is wrong for the chip. The stack has packet parsers and state machines but nothing that connects a device to them, no TCP data transfer and no UDP sockets. Nothing in the tree uses the device interface.

## When

Decided by the owner on 2026-12-31: this change is part of release 0.4.0. Nothing of it is built before release 0.3.0 is out.

Changed by the owner on 2027-01-01: the work that needs only a PC may start now, on its own branch. Nothing of it is merged into `develop` before release 0.3.0 is tagged, and nothing of it goes into 0.3.0.

## What Changes

- **Read first.** One attended visit under Linux (commands typed by the owner) for the chip version, its PCIe capabilities and how Linux drives it. One probe image that prints, before and after leaving UEFI, what the firmware set up and what is left of it. Neither writes anything to the board.
- **Reach the chip.** If the root port can be kept alive across the handover, use it as the firmware left it. The one known way to keep it alive also stops the firmware from powering down everything else it used (USB, display and more), so it is a bench step, tried on an attended visit, not the final answer. If it does not work, bring the port up ourselves through the power controller (BPMP) and the port's registers; that is larger than the driver and the TCP work together and becomes its own change, written when the probe has shown it is needed.
- **A new driver for the Realtek chip**, written from the public facts about its registers, over a small register interface so that it runs against a model of the chip on a PC. It replaces `net/src/rtl8169.rs`. It reads the MAC address and never writes it; register writes that could change anything stored in the chip do not exist in the code.
- **No firmware patch.** Linux loads an optional patch file for this chip's cable-side circuit (PHY). Realtek's own driver, which the board's Linux uses, carries the same kind of patch inside its source as long tables of numbers. We use neither: no file is loaded and no such table is copied. We run without the patch and measure what that costs, starting from a cold power-on, because a patch loaded by Linux or by the firmware may still be in the chip after a warm restart. If it turns out to be needed, that is a decision for the owner, and the file is never committed.
- **A network interface layer** that connects a device to the existing parsers: it answers ARP and neighbour discovery, answers ping over IPv4 and IPv6, gets an address (IPv6 link-local with no setup; IPv4 by DHCP, or from a file on the USB stick).
- **TCP that carries data**, and a small HTTP server on it: first the health endpoint, then the chat endpoint with Granite.
- **Polling first, interrupts later.** The driver is polled from the idle loop and between operators. Every wait has a limit, so the tick and the cooling loop keep running.
- **Client-side times in the comparison**, taken over HTTP exactly as for llama.cpp.

Not included: writing the chip's EEPROM, eFuse or MAC address; any firmware flashing; the SoC's own Ethernet MACs; Wi-Fi; TLS on the board's server; link speeds other than what the chip negotiates; jumbo frames; checksum or segmentation offload; wake-on-LAN and power saving; making the SMMU confine the chip (that stays with `tegra-smmu-isolation-v1` and `smallaios-guest-containment-v1`; this change only reads the SMMU's state and keeps its own memory use checkable).

## Capabilities

### New Capabilities
- `tegra234-pcie-access`: reaching a device behind a Tegra234 PCIe root port safely: what is checked before any access, what may be written, and what the kernel does when the port is off.
- `rtl8168-ethernet`: the Realtek gigabit driver: start-up, link, sending and receiving frames, what it never writes, and how it treats everything the chip tells it as untrusted.
- `bare-metal-network-interface`: the layer between a network device and the protocol code on a board without an operating system below us: addresses, ARP and neighbour discovery, ping, TCP with data, the HTTP endpoints, and the time it may take from other work.

### Modified Capabilities

- `network-complexity`: it names the old place of the TCP code and the old TCP tests, and forbids every change to a public signature in `net`. TCP that carries data moves the code to `net/src/tcp/connection.rs`, replaces the tests, gives `TcpConnection` a new interface and removes `TcpAction` (nothing else in the repository used either). The complexity limit itself stays; the rule about signatures is limited to refactoring, for which it was written.
- `rtl8169-ethernet`: removed as a whole together with the driver it describes. `rtl8168-ethernet` takes its place; the "Migration" line of each removed requirement names where it went.

`networking` in `openspec/specs/` describes the protocol code; its requirements stay as they are. Where the code falls short of them (TCP data transfer, UDP sockets), this change adds the missing parts under the new interface capability and says so in `design.md`.

## Impact

- **Code, later:** `net` (new driver module, register model, interface layer, TCP data path, HTTP server; the old `rtl8169.rs` is removed; the `tegra-net` feature and its entry in `ci/test-matrix.toml` stay and point at the new driver), `arch/aarch64` (probe, register access with mapping checks, DMA memory, polling hooks, a `pcie-probe` feature and an `orin-net` feature), `kernel/src/tegra234` (read-only BPMP questions about the port's clock and power domain), `fuzz` (frame and descriptor targets), `docs/jetson-orin-uefi-boot.md`, `docs/benchmarks/llm-hosts-orin-nx.md`.
- **Layering:** the chip driver has no SoC knowledge and stays in `net` (Layer 1) behind a register trait, like the BPMP client stays in `kernel`. The Tegra234 root port, the mappings and the DMA memory are in `arch/aarch64` (Layer 2), which gains a dependency on `net`. That is downward, so no new exception to `docs/architecture.md`.
- **Depends on:** `unikernel-orin-bringup-v1` (EL1, tick), `orin-thermal-fan-v1` (BPMP client, cooling loop, the rule that every wait has a limit). The chat endpoint also needs `orin-baremetal-llm-cpu-v1` and the text pieces of `llm-api-translation-v1`.
- **Unblocks:** client-side times for SmallAIOS in `docs/benchmarks/llm-hosts-orin-nx.md`; `network-management-v1` on real hardware; later, remote update and telemetry on the board.
- **Containment:** the chip can write to any memory address it is given, and nothing confines it today. Under `smallaios-guest-containment-v1` the layer below SmallAIOS owns the SMMU and confines it. Until then a board with this driver is a bench device on a bench network.
- **Hardware:** seven attended visits if the port can be used as the firmware leaves it or can be kept alive; four to eight more if we must bring the port up ourselves (an estimate, in its own change). Nothing permanent is written in any of them.
- **Honest size:** the driver is the small part. The root port (if we must bring it up) and TCP with data are each larger than the driver. Of everything here, only the root-port branch can stop the board milestones; all PC-side work goes on without it.
