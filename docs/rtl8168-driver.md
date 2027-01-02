# RTL8168 Ethernet Driver

`net/src/rtl8168/` drives Realtek's RTL8168 gigabit Ethernet chips. It is
written for the one on NVIDIA's Orin NX module, in Rust, from public facts
about the chip, and loads no vendor code.

**State:** the driver runs against a model of the chip on a PC. It has not met
hardware; only a read-only probe has. On a real chip it stops before its first
write, because the start-up settings of that chip version are not in the driver
yet (see "Add a chip version" at the end of this page).

Design decisions and open board work are in
`openspec/changes/orin-ethernet-rtl8168-v1/`.

## What it supports

| Item | Supported |
|---|---|
| Chip version | RTL8168H, version number ("XID") `541`. The read-only probe found this number on the Orin NX on 2027-01-01. Any other number is reported and refused |
| Link | 10, 100 and 1000 Mb/s by negotiation; speed and duplex as the chip reports them, read once a second |
| Frames | 60 to 1518 bytes without the check bytes: 1500 bytes of content and one VLAN tag. Shorter ones are filled up with zeros before sending |
| Receive filter | Our address, broadcast and multicast. Never every frame |
| Memory | One block of about 1 MiB that the caller hands over: two rings of 256 entries, one 2 KiB buffer per entry. It may lie above 4 GiB |
| Work per poll | One start-up step, or 64 frames each way. No call waits |

Left out: interrupts (they stay masked), jumbo frames, checksum and
segmentation offload, VLAN handling, pause frames, Energy-Efficient Ethernet
and other power saving, wake-on-LAN.

**The chip is not confined.** It can write to any memory address it is given.
The driver gives it only its own block, but no hardware enforces that.

## How to use it

1. Hand `Rtl8168::new` an implementation of the `Registers` trait and a
   `DmaBlock`.
2. Call `poll` until it returns `NeedsBusMaster`. The chip is now reset and
   knows only the driver's memory.
3. Switch bus mastering on, call `bus_mastering_is_on`, and go on polling until
   it returns `Running`. No cable is not an error: the link is then "down".
4. Give the driver to `netif::Interface`, which polls it from then on.

Every wait has a time limit: 100 ms for the reset, 1 ms for one access to the
cable-side circuit (the PHY). After an error the driver stays stopped, and
`status()` says why. The status line shows the chip, the link, the counters and
the first half of the MAC address.

What the chip writes is not trusted. The length and flags of each received
frame are checked, bad frames are dropped and counted by cause, and good ones
are copied out before anyone reads them.

The counter "overruns" counts polls in which the chip reported lost frames. It
does not say how many were lost.

## What it never writes

The driver has no "write this value to that register". `regs::Write` lists
every write it can ask for, and none of them reaches:

- the MAC address, in either of its two places;
- the EEPROM, the eFuse, the flash, or the configuration bytes stored there;
- the chip's own view of PCI configuration space, and so its vital product data;
- the PHY's ID, or any PHY register outside a list of six;
- a "MAC OCP" register (an inner register set; the driver only reads one of
  them, to name the chip variant).

The lock register can take only the values "locked" and "configuration
unlocked". Its other values drive the EEPROM's pins.

Two checks hold this in place. A test walks through every operation and
compares it with the list. The chip model also panics on such a write, so every
driver test checks it again.

The driver also loads no patch into the PHY and holds none as a table. It reads
the PHY's patch word and prints it, so the log shows whether Linux or the
firmware has left a patch behind.

## Where the facts come from

Each constant in the code names its source and line. The short names are
explained at the top of `net/src/rtl8168/regs.rs`:

| Source | Used for |
|---|---|
| Linux v6.12, `r8169_main.c` | registers, bits, ring layout, order of start-up, version numbers |
| Linux v6.12, `r8169_phy_config.c` and `drivers/net/phy/realtek.c` | plain PHY settings, the vendor part of the PHY's ID |
| Linux v6.12, `mii.h` (IEEE 802.3) | standard PHY registers |
| Realtek's GPL driver `r8168_n.c`, as mirrored in `mtorromeo/r8168` | names of the variants, where the patch word is |

These were read for facts: addresses, bits, numbers, order. No code was copied
or translated. What no source states is marked "assumed" in the code or in the
change's `design.md`.

## How it is tested

- **The chip model** (`net/src/rtl8168/model.rs`, built on a PC only) has the
  registers, rings, PHY and cable, and faults that tests switch on: a reset that
  never ends, a silent PHY, a missing chip, wrong lengths, entries that never
  come back.
- **The fuzz target** `fuzz_net_rtl8168_rings` lets the chip write anything into
  its descriptors and buffers. It compares each result with its own reading of
  the descriptors.

The model is written by the same people from the same sources as the driver. It
shows that the driver follows our reading of the facts, not that the facts are
right. Only the board can show that.

## Add a chip version

1. **Read the number.** On the board, `Rtl8168` stops with "unknown chip
   version" and the number. Under Linux it is the "XID" in the kernel log.
2. **Find the version in Linux's `r8169_main.c`.** If Linux does not know it,
   stop: there is no clean source for its settings yet.
3. **Add an entry to `VERSIONS`** in `net/src/rtl8168/version.rs`, with name,
   number, source lines and `settings_known: false`. The driver then names the
   chip and still refuses it.
4. **Add the version's settings**, each with its source line and what it is for.
   Leave out rows that only save power. Take no row from a patch file or from a
   vendor driver's patch routine.
   - The driver has no step for such settings yet; the places are marked in
     `Step::next` in `mod.rs`. The first version to get its settings adds it
     (task 3.7 of the change).
   - Each register they need becomes a named operation in `regs::Write`. The
     test there does not compile until the new operation is on its list, and it
     fails if the operation reaches a forbidden register. Some settings lie in
     the extended registers, which also hold the second copy of the MAC address:
     name the one register, never a range.
5. **Teach the model the new registers**, and add a test that compares the
   values after start-up with the expected list.
6. **Set `settings_known: true`.** From here on the driver writes to a real chip
   of this version.
7. **Check that the ring layout and the receive settings hold for it.** They are
   those of RTL8168H (Linux versions 40 to 53).
