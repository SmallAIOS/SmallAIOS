# Where every constant comes from

Rules:

- A GPU, power controller or launch constant enters the code only with a row here. A script compares the two in both directions (task 1.1).
- A row gives the primary source as file and line, its licence, and who else uses the same value. "Seen" means somebody read it on a board, and says which board. "Seen on our board" is the Orin NX 16 GB with firmware 36.4.7, on 2026-12-28: steps 1 and 2 on the bare board, and L4T where the cell says so. An empty cell there was not checked.
- EwokOS follows NVIDIA's driver closely, so it is not an independent witness for a register's address. It is a witness that the value worked on a board.
- We take addresses, bit positions and order. We copy no code, no comments and no tables of values. SLM-OS's traced set-up table is not used at all.
- If two sources differ, the row says so and the code follows neither until it is settled.
- The column "In code" gives each constant's name and value in `kernel/src/tegra234/gpu.rs` or `arch/nvidia/src/tegra234/regs.rs`. The test `sources` in the latter's directory fails if a name is missing on either side, if a value differs between code, this column and the row's own text, or if a row says nothing there. "None" needs a reason. Tables without this column are for steps not written yet.

## Sources

| Short name | What | Licence | How used |
|---|---|---|---|
| `nvgpu` | NVIDIA's kernel driver in L4T r36.4.4 `public_sources.tbz2` (SHA-256 begins `cd4fa3bd`); in OE4T's mirror `linux-nvgpu` this is `8a0a5345705e`, which also carries the tag for 36.4.7. (Corrected on 2026-12-31: `a4145c7b`, named here before, is release r36.5.) Paths below start at `drivers/gpu/nvgpu/`; `hw/` means `include/nvgpu/hw/ga10b/` | MIT, checked per file. All 33 `hw/` headers carry the MIT text | Primary for registers. Files with a GPL header are used for facts only |
| `open-gpu-doc` | NVIDIA `open-gpu-doc` `9fdf5c40`, `classes/compute/clc7c0.h`, `clc7c0qmd.h` | MIT | Primary for launch methods |
| `linux` | Linux v6.12: `bpmp-abi.h`, `dt-bindings/{clock,power,reset,memory}/tegra234-*.h` | GPL-2.0 | Numbers and message layout only |
| `t23x-dts` | OE4T `t23x-public-dts`, l4t-r36.4.4: `tegra234-soc-overlay.dtsi`, `tegra234-p3767-0000.dtsi` | GPL-2.0 | Facts only |
| `edk2-nvidia` | r36.4.0, .4 and .5; there is no r36.4.7 tag | BSD-2-Clause-Patent | What UEFI does |
| `ewokos` | `ewokos.hardwares` `c0a6ec46` | Apache-2.0 | Order, traps, boards |
| `slm-os` | `7d639d1b` | MIT | Order, traps, boards |

## Power controller (steps 1 and 2)

Layout from `linux` `bpmp-abi.h`: message numbers 317 to 342, clock commands 1099 to 1106, power commands 1500 to 1530, states 1555 to 1560, request 1622.

| Constant | Value | Primary | Also | Seen on our board | In code |
|---|---|---|---|---|---|
| Message "power domain" | 66 | `bpmp-abi.h:326` | both projects | answers | `MRQ_PG` 66 |
| Set state, get state | 1, 2 | `bpmp-abi.h:1519`, `:1530` | both | set accepted; get answered | `PG_SET_STATE` 1, `PG_GET_STATE` 2 |
| State on | 1 | `bpmp-abi.h:1559` | both | 1 already before our request, so no proof of power | `PG_STATE_ON` 1 |
| Power request layout | words: command, domain, state | `bpmp-abi.h:1622` | both |  | None: tested word by word in `bpmp.rs` |
| Power domain GPU | 35 | `tegra234-powergate.h:36` | both | accepted | `PG_DOMAIN_GPU` 35 |
| Clock "round rate", "is enabled" | 3, 6 | `bpmp-abi.h:1101`, `:1104` | 306 MHz asked, 306 MHz answered; is-enabled answers | | `CLK_ROUND_RATE` 3, `CLK_IS_ENABLED` 6 |
| Clock GPUSYS | 304 | `tegra234-clock.h:560` | both | off, 918 MHz, before; enable accepted | `CLK_GPUSYS` 304 |
| Clock GPC0 | 41 | `tegra234-clock.h:100` | both | off, 918 MHz, before; enable accepted | `CLK_GPC0` 41 |
| Clock GPC1 | 236 | `tegra234-clock.h:449` | both; only if fuses show a second GPC | state and rate refused, error -22: this module has one GPC | `CLK_GPC1` 236 |
| Clock FUSE | 40 | `tegra234-clock.h:98` | `ewokos` enables it. `slm-os` reads the same GPU fuse without it. The device tree node does not list it | on already, 38.4 MHz; enable accepted | `CLK_FUSE` 40 |
| Clock EMC (memory), read only | 31 | `tegra234-clock.h:80` | 204 MHz, "enabled" answers 0 although memory runs. L4T: 2133 MHz | | `CLK_EMC` 31 |
| Reset GPU: **not used** | 19 | `tegra234-reset.h:31` | see design decision 5 |  | None: not used |
| Clock "get rate", "set rate", "enable" | 1, 2, 7 | `bpmp-abi.h:1099` to `:1106` | accepted for GPC0 | | None: in the kernel since the fan control, `kernel/src/tegra234.rs` |
| Highest GPC rate asked for | 408 MHz | our choice, design decision 3 |  | | `GPC_MAX_MHZ` 408 |
| First GPC rate | 306 MHz | design decision 4 | idle rate of `slm-os` | 306 MHz read back. L4T idles there too | `GPC_FIRST_MHZ` 306 |

## Device tree (step 1)

| Fact | Value | Primary | Seen on our board | In code |
|---|---|---|---|---|
| Node, compatible | `gpu@17000000`, `nvidia,ga10b` | `tegra234-soc-overlay.dtsi:311` | found | None: text, in `node.rs` |
| Register window | 0x17000000, 16 MB | same, `:313` | as given; UEFI had it mapped | `WINDOW_BASE` 0x17000000, `WINDOW_MIB` 16 |
| Second window: not used | 0x18000000, 16 MB | same |  | None: not used |
| Third window: purpose unknown, not touched | 0x03b41000, 4 KB | same |  | None: not used |
| Interrupts: not enabled | SPI 67, 68, 70, 71 | same, `:317` |  | None: not used |
| No `iommus` entry; `dma-coherent` present | | same, `:311` to `:334` |  | None: not read |
| Enabled for the NX 16 GB | `status = "okay"` | `tegra234-p3767-0000.dtsi:18` | yes | None: text, in the kernel's `fdt.rs` |

## GPU registers, step 2

Offsets from 0x17000000. "Early" registers are read by NVIDIA's driver before it starts the register ring (`hal/init/hal_ga10b.c:1990` for the fuses).

| Constant | Offset | Expect | Primary | Seen | Seen on our board | In code |
|---|---|---|---|---|---|---|
| Chip identity | 0x000000 | (value >> 20) & 0x1ff = 0x17b | `hw/hw_mc_ga10b.h:62` to `:64` | 0xb7b000a1, Nano, `slm-os` | 0xb7b000a1 | `IDENTITY` 0x000000, `CHIP_SHIFT` 20, `CHIP_MASK` 0x1ff, `CHIP_GA10B` 0x17b |
| Secure mode on | 0x820434 | not 0 | `hw/hw_fuse_ga10b.h:86` | 1, Nano | 1 | `FUSE_SECURE_MODE` 0x820434 |
| Source isolation | 0x820410 | not 0 | `hw/hw_fuse_ga10b.h:88` | passed `ewokos` check, Nano | 1 | `FUSE_SOURCE_ISOLATION` 0x820410 |
| Protected memory allowed | 0x8205ec | bit 0 = 1 | `hw/hw_fuse_ga10b.h:83` | same | 1 | `FUSE_PROTECTED_MEMORY` 0x8205ec, `PROTECTED_MEMORY_BIT` 0 |
| Video memory auto-fetch off | 0x820684 | bit 0 = 0 | `hw/hw_fuse_ga10b.h:81` | same | 0 | `FUSE_AUTO_FETCH_OFF` 0x820684, `AUTO_FETCH_OFF_BIT` 0 |
| Debug mode | 0x821040 | reported, not judged | `hw/hw_fuse_ga10b.h:85` | 0 | | `FUSE_DEBUG_MODE` 0x821040 |
| GPCs switched off | 0x820c1c | reported | `hw/hw_fuse_ga10b.h:62` | 0x2, Nano: one GPC | 0x2: one GPC | `FUSE_GPCS_OFF` 0x820c1c |
| TPCs of GPC 0 switched off | 0x820c38 | reported with `orin-rates` at stage T0, not judged; never read otherwise | `hw/hw_fuse_ga10b.h:63`, OE4T `linux-nvgpu`, branch `l4t/l4t-r36.4` |  | not read yet | `FUSE_TPCS_OFF` 0x820c38 |
| FBPs switched off | 0x820d38 | reported with `orin-rates` at stage T0, not judged; never read otherwise | `hw/hw_fuse_ga10b.h:76`, same branch |  | not read yet | `FUSE_FBPS_OFF` 0x820d38 |
| Interrupt master, clear | 0xb80000 + 0x1610 = 0xb81610 | written all ones | `hw/hw_func_ga10b.h:62`, `:67` | `ewokos` | written, no complaint | `INTERRUPTS_OFF` 0xb81610 |
| Ring command | 0x12004c | write 4, wait for 0 | `hw/hw_pri_ringmaster_ga10b.h:62`, `:67` | both | read 0 within the wait | `RING_COMMAND` 0x12004c, `RING_START` 4 |
| Ring result | 0x120050 | bit 0 = 1 | same, `:68`, `:69` | both | 0x1 | `RING_RESULT` 0x120050, `RING_CONNECTED_BIT` 0 |
| Ring error status | 0x120058 | read on failure | same, `:70` |  | | `RING_ERROR` 0x120058 |
| Ring wait | 60 times 500 µs | | `hal/priv_ring/priv_ring_gm20b_fusa.c:41`, `:42` |  | | `RING_ROUNDS` 60, `RING_ROUND_US` 500 |
| TPCs in GPC 0 | 0x502608 | reported: value & 0x1f | `hw/hw_gr_ga10b.h:694`, `:695` | 4, Nano, read after the graphics engine reset (`slm-os`, `ewokos`). Before it: nobody; no answer is reported, not a failure | 0x440004: 4. **Answers before the graphics engine reset** | `GPC0_UNITS` 0x502608, `TPCS_MASK` 0x1f |
| Protected memory (WPR1) start, end | 0x1fa81c, 0x1fa820 | address = ((value >> 4) & 0xfffffff) << 12 | `hw/hw_fb_ga10b.h:305` to `:310`; `hal/fb/fb_ga10b_fusa.c`, `ga10b_fb_read_wpr_info` | differs per board; 0x7e0000 long, Nano | 0x47d000000 to 0x47d7e0000, 0x7e0000 long | `WPR1_START` 0x1fa81c, `WPR1_END` 0x1fa820, `WPR_SHIFT` 4, `WPR_MASK` 0xfffffff, `WPR_UNIT_SHIFT` 12 |
| "No register here" answer | 0xbadfxxxx | treated as an error | `slm-os`, `ga10b_cold.h` | Nano |  | `NO_REGISTER` 0xbadf |

The addresses and bits of this table, the 0xbadf answer apart, were compared again with the cited lines on 2026-12-28, in OE4T `linux-nvgpu`, branch rel-36. All agreed.

L4T 36.4.7 on the same board, the same day, reported `gpc_fs_mask` 1 and `tpc_fs_mask` 0x3 with `tpc_pg_mask` 252, and 612 MHz as its highest GPU rate although 918 MHz is available. So L4T ran two of the four TPCs, most likely because of its power mode (inferred: the mode itself was not recorded). The chip has four, and the bare board shows all four.

## Memory for the GPU, from step 3

| Constant | Value | Primary | Seen on our board | In code |
|---|---|---|---|---|
| Size of the region | 64 MiB | our choice, design decision 7 | at 0x27be00000 | `REGION_MIB` 64 |
| Its alignment | 2 MiB | our choice, design decision 7 | | `REGION_ALIGN_MIB` 2 |
| Guard band on each side, at least | 1 MiB | our choice, design decision 7 | 0x27bc01000 to 0x280000000 with the guards, both unchanged | `GUARD_MIB` 1 |
| Address that nothing of it reaches | 0x280000000 | our choice, design decision 7: nobody has shown the GPU above it | | `REGION_BELOW` 0x280000000 |
| Memory behind the last piece that is checked to be still zero after signed firmware ran | 4 MiB | our choice | | `WATCHED_MIB` 4 |

## GPU registers, step 3

Checked on 2026-12-28 against the cited lines. "Ours" marks a limit we chose. "Seen on our board" is the first run, on 2026-12-28. The codes and addresses of a refused write were not needed. "both" are the two projects, on Nano boards.

| Constant | Value | Primary | Also | Seen on our board | In code |
|---|---|---|---|---|---|
| Error answer of the ring | 0xbad0xxxx: 0xbad001, 0xbad002, 0xbad00f, 0xbad0b0 at the top | `hal/priv_ring/priv_ring_ga10b_fusa.c:97`, `:107`, `:116` | treated like "no register here", everywhere | | `NO_ANSWER` 0xbad0 |
| Device table, size | 0x224fc: version in the bits 0xf, must be 2; rows from bit 20 on. At most 256 rows: ours | `hw/hw_top_ga10b.h:80` to `:83`; `hal/top/top_ga10b_fusa.c:139` | `ewokos` | version accepted, 20 rows | `DEVICE_TABLE` 0x224fc, `TABLE_VERSION_MASK` 0xf, `TABLE_VERSION` 2, `TABLE_ROWS_SHIFT` 20, `TABLE_ROWS_MOST` 256 |
| Device table, rows | 0x22800 + 4 i. Bit 31: another row of this device follows. At most 3 | `hw/hw_top_ga10b.h:84` to `:87`; `hal/top/top_ga10b_fusa.c:153` to `:181` | `ewokos` | every device complete: two of type 0, four of type 19, one of type 20 | `DEVICE_ROWS` 0x22800, `ROW_MORE_BIT` 31, `DEVICE_ROWS_MOST` 3 |
| First row: type, number | type from bit 24, 0x7f, graphics is 0; number from bit 16, 0xff | `hw/hw_top_ga10b.h:91`, `:90`; `include/nvgpu/device.h:49` | | | `DEVICE_TYPE_SHIFT` 24, `DEVICE_TYPE_MASK` 0x7f, `DEVICE_GRAPHICS` 0, `DEVICE_NUMBER_SHIFT` 16, `DEVICE_NUMBER_MASK` 0xff |
| Second row: is an engine, reset number | bit 30; bits 0xff, must be 12 | `hw/hw_top_ga10b.h:95`, `:92` | `slm-os` demands 12, too | an engine, 12 | `DEVICE_IS_ENGINE_BIT` 30, `DEVICE_RESET_MASK` 0xff, `GRAPHICS_RESET` 12 |
| Refused write, by GPC | 0x12005c; GPC 0 is bit 0 | `hw/hw_pri_ringmaster_ga10b.h:82` | | 0 throughout | `RING_ERROR_GPCS` 0x12005c, `REFUSED_GPC0_BIT` 0 |
| Bits of the ring's error status | faults of the ring itself 0x1f; refused write in the system part, bit 8 | `hw/hw_pri_ringmaster_ga10b.h:71` to `:81`; `hal/priv_ring/priv_ring_ga10b_fusa.c:623` | that a refused write shows here is inferred from NVIDIA's error handler | 0 throughout | `RING_FAULTS` 0x1f, `REFUSED_SYS_BIT` 8 |
| Acknowledge both | command 2 in the bits 0x3f, wait for 0, 100 times 20 µs | `hw/hw_pri_ringmaster_ga10b.h:63`, `:65`, `:66`; `hal/priv_ring/priv_ring_gp10b_fusa.c:40`, `:208` | | | `RING_ACKNOWLEDGE` 2, `RING_COMMAND_MASK` 0x3f, `ACKNOWLEDGE_ROUNDS` 100, `ACKNOWLEDGE_ROUND_US` 20 |
| Fences: wait for all writes before | 0x1221fc for the system part, 0x1241fc for the GPCs. Read only, value unused | `hw/hw_pri_sys_ga10b.h:70`, `hw/hw_pri_gpc_ga10b.h:70` | NVIDIA reads a third, for the memory partitions, where no list writes | answer | `FENCE_SYS` 0x1221fc, `FENCE_GPCS` 0x1241fc |
| Refused write, system part | address 0x122120, code 0x12212c | `hw/hw_pri_sys_ga10b.h:62`, `:69` | | | `REFUSED_SYS_ADDRESS` 0x122120, `REFUSED_SYS_CODE` 0x12212c |
| Refused write, GPC 0 | address 0x124120, code 0x12412c | `hw/hw_pri_gpc_ga10b.h:62`, `:69` | | | `REFUSED_GPC0_ADDRESS` 0x124120, `REFUSED_GPC0_CODE` 0x12412c |
| Bus errors | 0x1100; written back to clear them | `hw/hw_bus_ga10b.h:87`; `hal/bus/bus_ga10b.c:96`, `:161` | | 0 throughout | `BUS_ERRORS` 0x1100 |
| Bus errors to record | 0x1140 := 0x9c0001fc | `hw/hw_bus_ga10b.h:99` to `:110`; `hal/bus/bus_ga10b.c:69` | both | reads back right | `BUS_ERRORS_ON` 0x1140, `BUS_ERROR_KINDS` 0x9c0001fc |
| Unit enables, read only | 0x200 | `hw/hw_mc_ga10b.h:67` | | 0x40000000 | `UNITS_ON` 0x200 |
| Engine enables | 0x600, one bit for each reset number. Not 0x20c: that one is the power controller's | `hw/hw_mc_ga10b.h:73` to `:76`; `hal/mc/mc_ga10b_fusa.c:43`, `:72` | both | 0 as UEFI leaves it; 0x1000 after step 3 | `ENGINES_ON` 0x600 |
| Engine clock control, read only | 0x20200 + 4 i. We look at the first 6: ours. Bits 3: 0 runs, 1 by itself, 2 stopped. That slot 0 is the graphics engine is **inferred**: NVIDIA counts by engine number | `hw/hw_therm_ga10b.h:77` to `:82`; `hal/therm/therm_gv11b_fusa.c:114` | `ewokos` prints and writes 0 and 1 | 0x22040044 in all six: runs | `ENGINE_CLOCKS` 0x20200, `ENGINE_CLOCK_SLOTS` 6, `GRAPHICS_CLOCK_SLOT` 0, `ENGINE_CLOCK_MASK` 3, `ENGINE_CLOCK_STOPPED` 2 |
| Count of cache slices, three places, read only | 0x12006c, 0x100ec0, 0x100800; bits 0x1f | `hw/hw_pri_ringmaster_ga10b.h:87`; `hw/hw_fb_ga10b.h:280`, `:62`, `:67`; `hal/fb/fb_ga10b_fusa.c:109` | NVIDIA checks that they agree | 0x2, 0x41001402, 0x2: they agree | `RING_SLICES` 0x12006c, `MMU_SLICES` 0x100ec0, `HUB_SLICES` 0x100800, `SLICES_MASK` 0x1f |
| Flush page | 0x100c10 := address >> 8 | `hw/hw_fb_ga10b.h:202`; `hal/fb/fb_gm20b_fusa.c:43` | both; nobody reads it back | 0 before; **reads back right** | `FLUSH_PAGE` 0x100c10, `FLUSH_PAGE_SHIFT` 8 |
| Debug pages of the memory unit | 0x100cc8, 0x100ccc := (address >> 12) << 4, and 3: system memory, not through the CPU's caches | `hw/hw_fb_ga10b.h:87` to `:98`; `hal/fb/fb_gm20b_fusa.c:50` to `:73` | both; nobody reads them back | 0 before; **read back right** | `DEBUG_WRITE_PAGE` 0x100cc8, `DEBUG_READ_PAGE` 0x100ccc, `DEBUG_PAGE_SHIFT` 12, `DEBUG_PAGE_FIELD` 4, `DEBUG_PAGE_IN_MEMORY` 3 |
| Reset of all GPCs | 0x41a610: 0 holds, 1 releases; 20 µs between | `hw/hw_gr_ga10b.h:1248` to `:1250`; `hal/gr/init/gr_init_ga10b_fusa.c:42`, `:384` to `:438` | `slm-os`: 10 µs | works; the whole reset took 28 µs | `GPCS_RESET` 0x41a610, `GPCS_HOLD` 0, `GPCS_RELEASE` 1, `GPCS_HOLD_US` 20 |
| Reset of GPC 0, read only | 0x502610, 1: runs | `hw/hw_gr_ga10b.h:1251` to `:1255` | `slm-os` | runs after the reset | `GPC0_RESET` 0x502610, `GPC_RUNS` 1 |
| FECS and GPCCS memory state | 0x40910c, 0x41a10c; both bits of 6 are 0 when cleared | `hw/hw_gr_ga10b.h:473` to `:476`, `:760` to `:762`; GPCCS bit 1 only in `include/nvgpu/hw/gm20b/hw_gr_gm20b.h:695` | both | answer; cleared at the first look | `FECS_MEMORY` 0x40910c, `GPCCS_MEMORY` 0x41a10c, `MEMORY_CLEARING` 6 |
| Channel access | 0x400500, sets 0x10001 | `hw/hw_gr_ga10b.h:118` to `:122`; `hal/gr/init/gr_init_gm20b_fusa.c:91` | both | reads back right | `GR_CHANNEL_ACCESS` 0x400500, `CHANNEL_ACCESS` 0x10001 |
| Graphics engine status | 0x400700, busy: 1 | `hw/hw_gr_ga10b.h:134` to `:136`; `hal/gr/init/gr_init_ga10b_fusa.c:331` | both | idle after 2 µs | `GR_STATUS` 0x400700, `GRAPHICS_BUSY` 1 |
| Waits, ours | looks 100 µs apart: engine reset 100 times, GPC 10, memory clearing 500; idle 1000 ms | NVIDIA: 500 µs, one look, 1 ms, 3 s, at higher clock rates | | | `ROUND_US` 100, `ENGINE_ROUNDS` 100, `GPC_ROUNDS` 10, `CLEARING_ROUNDS` 500, `IDLE_MS` 1000 |

## The netlist file, step 3

Measured on the file with the checksum below. Its layout is that of `common/netlist/netlist_priv.h:34` to `:116`; the names of the regions are there, too.

| Constant | Value | Source | In code |
|---|---|---|---|
| Length, version, regions | 136048 bytes, version 0, 49 regions | the file | `NETLIST_BYTES` 136048, `NETLIST_VERSION` 0, `NETLIST_REGIONS` 49 |
| Which regions, by bit | 0x6ff3ffdf7f7f8bf. NVIDIA knows more; 6, 8, 9, 10, 19, 27 and 33 are not in this file, so a file that has one is another file | the file | `NETLIST_IDS` 0x6ff3ffdf7f7f8bf |
| Regions of single words, of pairs; all others of three words | 0x7800f, 0xf000010000090 | the file; `common/netlist/netlist.c` | `NETLIST_WORD_IDS` 0x7800f, `NETLIST_PAIR_IDS` 0xf000010000090 |
| Header, table row, list entry, alignment of a region | 8, 12, 8 and 8 bytes | `common/netlist/netlist_priv.h:103` to `:116`; alignment: the file | `NETLIST_HEADER` 8, `NETLIST_ROW` 12, `NETLIST_ENTRY` 8, `NETLIST_ALIGN` 8 |

Bytes of each region, by number: 0: 5632, 1: 35072, 2: 4096, 3: 20224, 4: 7480, 5: 6732, 7: 13608, 11: 684, 12: 492, 13: 240, 14: 72, 15: 4, 16: 4, 17: 4, 18: 4, 20: 48, 21: 9372, 22: 3912, 23: 12492, 24: 96, 25: 96, 26: 72, 28: 176, 29: 96, 30: 672, 31: 48, 32: 48, 34: 804, 35: 192, 36: 1836, 37: 1068, 38: 96, 39: 1788, 40: 660, 41: 48, 42: 0, 43: 720, 44: 1440, 45: 0, 48: 1064, 49: 2960, 50: 600, 51: 32, 52: 156, 53: 72, 54: 204, 55: 36, 57: 60, 58: 60.

### Register lists

A second test compares these two tables with `LISTS` and `DENIED`. The four lists hold 133, 370, 75 and 4 writes, 582 in all, to 429 different registers. NVIDIA's public headers name at least 40 of the 429. What the others do nobody outside can say. NVIDIA and both projects write the same lists in the same order (`common/gr/gr.c:1272`, `:1279`, `:1299`, `:1306`), and the checksum pins them. The blocks are the second fence and not the first. They are ours: the smallest neat ranges around what the file holds.

| Region | Bytes | Blocks it may write |
|---|---|---|
| 48 | 1064 | 0x400080 to 0x40009f, 0x400120 to 0x40014f, 0x404000 to 0x4041ff, 0x404490 to 0x4046ff, 0x405b00 to 0x405bff, 0x407000 to 0x4070ff, 0x40a200 to 0x40a2ff, 0x40a700 to 0x40a8ff, 0x418c00 to 0x418cff, 0x419000 to 0x4190ff, 0x419a00 to 0x419cff, 0x419e00 to 0x419eff |
| 49 | 2960 | 0x405800 to 0x405aff, 0x406000 to 0x4060ff, 0x406400 to 0x4064ff, 0x407800 to 0x4078ff, 0x408000 to 0x4080ff, 0x418000 to 0x4181ff, 0x418380 to 0x4184ff, 0x418600 to 0x41887f, 0x4188c0 to 0x4189ff, 0x418b00 to 0x418fff, 0x419800 to 0x4198ff, 0x41bc00 to 0x41bcff, 0x41be00 to 0x41bfff |
| 50 | 600 | 0x400100 to 0x400103, 0x400144 to 0x400147, 0x404500 to 0x4045ff, 0x40a200 to 0x40a2ff, 0x40a800 to 0x40a8ff, 0x419900 to 0x4199ff, 0x419b00 to 0x419bff, 0x481b00 to 0x481bff |
| 51 | 32 | 0x418100 to 0x4181ff, 0x418900 to 0x4189ff, 0x419800 to 0x4198ff |

Never, whatever the blocks say. The single registers are **the address registers that NVIDIA's header names**, and the sizes that belong to two of them (0x4181dc, 0x419e04). There may be other addresses without a name. The header also names more sizes of memory inside the permitted blocks, such as 0x408008 or 0x419008; they are not refused, and the lists do not hold the eight we looked up. A name for one GPC, TPC or PPC counts for the address that reaches all of them, too: 0x500000 is 0x418000, a TPC at 0x504000 is 0x419800, a PPC at 0x503000 is 0x41be00 (`hw/hw_proj_ga10b.h`). None of these registers is in the four lists.

| First | Last | Why |
|---|---|---|
| 0x000000 | 0x3fffff | everything below the graphics engine |
| 0x500000 | 0xffffff | everything above it, single GPCs too |
| 0x400200 | 0x40020f | not in the lists; the port that sends bundles to the graphics engine (`hw/hw_gr_ga10b.h:379`) |
| 0x400500 | 0x400507 | channel access: step 3 writes it itself |
| 0x404488 | 0x40448f | index and data port of a RAM in the front end (`hw/hw_gr_ga10b.h:453`, `:456`), between two permitted blocks |
| 0x409000 | 0x409fff | FECS |
| 0x4182c0 | 0x41833f | between two permitted blocks, not in the lists |
| 0x418880 | 0x4188bf | the GPCs' memory unit: ACR and step 5 own it |
| 0x41a000 | 0x41afff | GPCCS and the reset of the GPCs |
| 0x408004 | 0x408007 | `hw/hw_gr_ga10b.h:637` |
| 0x40800c | 0x40800f | `hw/hw_gr_ga10b.h:645` |
| 0x408070 | 0x408073 | `hw/hw_gr_ga10b.h:654` |
| 0x4181d8 | 0x4181db | address, named for GPC 0 as 0x5001d8 |
| 0x4181dc | 0x4181df | size, named for GPC 0 as 0x5001dc |
| 0x418810 | 0x418813 | `hw/hw_gr_ga10b.h:823` |
| 0x418e24 | 0x418e27 | `hw/hw_gr_ga10b.h:789` |
| 0x419004 | 0x419007 | `hw/hw_gr_ga10b.h:849` |
| 0x419034 | 0x419037 | `hw/hw_gr_ga10b.h:663` |
| 0x419848 | 0x41984b | `hw/hw_gr_ga10b.h:858` |
| 0x419c2c | 0x419c2f | `hw/hw_gr_ga10b.h:862` |
| 0x419e00 | 0x419e03 | `hw/hw_gr_ga10b.h:751` |
| 0x419e04 | 0x419e07 | `hw/hw_gr_ga10b.h:754` |

## The files and the image for the signed loader, step 4

"ACR" is NVIDIA's signed loader. "The file" means measured on the files with the checksums below. `acr/` is `common/acr/`. All numbers are little-endian. `slm-os` hands the same layout to the same firmware release on a Nano, 266496 bytes long there, too.

| Constant | Value | Source | In code |
|---|---|---|---|
| Programs in the netlist file: FECS data and code, GPCCS data and code | regions 0 to 3: 5632, 35072, 4096, 20224 bytes | `common/netlist/netlist_priv.h:34` to `:37`; the file | `FECS_DATA_BYTES` 5632, `FECS_CODE_BYTES` 35072, `GPCCS_DATA_BYTES` 4096, `GPCCS_CODE_BYTES` 20224 |
| ACR's three files | text 28672, data 9472, manifest 2048 bytes; no header | `acr/acr_bootstrap.c:320` to `:358`; the files | `ACR_TEXT_BYTES` 28672, `ACR_DATA_BYTES` 9472, `ACR_MANIFEST_BYTES` 2048 |
| PMU's image and descriptor | 155648 and 76 bytes. Of the descriptor ACR gets 60 bytes; the other 16 are 0 in the file, so nobody could tell a mistake there from the real files | `include/nvgpu/pmu.h:381` to `:400`; `acr/acr_sw_ga10b.c:286` to `:301`; the files | `PMU_IMAGE_BYTES` 155648, `PMU_DESCRIPTOR_BYTES` 76, `PMU_DESCRIPTOR_USED` 60 |
| PMU's descriptor | version 4; the monitor's flag at byte 56 is 1. Words 1 and 2 loader, 3 and 4 its parameters, 5 and 6 program, 8 and 9 manifest, 10 to 13 monitor: offset and size each | same | `PMU_DESCRIPTOR_VERSION` 4, `PMU_MONITOR_AT` 56 |
| Numbers of the programs | PMU 13, GPCCS 3, FECS 2; the end of the list is 0xffffffff | `include/nvgpu/falcon.h:120` to `:141` | `ID_PMU` 13, `ID_GPCCS` 3, `ID_FECS` 2, `ID_END` 0xffffffff |
| Signature file | 2248 bytes; kind 1, version 2 in its first word, size at byte 4 | `acr/nvgpu_acr_interface.h:289` to `:334`; the files | `SIGNATURE_BYTES` 2248, `SIGNATURE_KIND` 1, `SIGNATURE_VERSION` 2, `SIGNATURE_SIZE_AT` 4 |
| Its fields | at 8 the program's number, at 12 one byte: there is a signature for production chips, at 16 the signatures' length, at 2168 how many programs it depends on (0), at 2176 the program's version, at 2184 encrypted (1) | same | `SIGNATURE_ID_AT` 8, `SIGNATURE_PRODUCTION_AT` 12, `SIGNATURE_LENGTH_AT` 16, `SIGNATURE_DEPENDENCIES_AT` 2168, `SIGNATURE_PROGRAM_VERSION_AT` 2176, `SIGNATURE_ENCRYPTED_AT` 2184 |
| The signatures in it | from byte 20 on 4 of 512 bytes (code and data, for production and for debug chips); 384 bytes of each are used, the rest is 0 | same | `SIGNATURES_AT` 20, `SIGNATURE_COUNT` 4, `SIGNATURE_LENGTH` 512, `SIGNATURE_USED` 384 |
| Boot file of FECS and GPCCS | 272 bytes: 16 of header (0, size, place, start), then the loader, 0x100 bytes | `common/gr/gr_falcon_priv.h:135` to `:144`; the files | `BOOT_FILE_BYTES` 272, `BOOT_HEADER_BYTES` 16, `LOADER_BYTES` 0x100 |
| Place of the loader, also its start | GPCCS 0x3800, FECS 0x9e00. GPCCS's code of 0x4f00 bytes reaches over its loader's place: not refused, NVIDIA uses the same numbers | the files | `GPCCS_LOADER_PLACE` 0x3800, `FECS_LOADER_PLACE` 0x9e00 |
| Sizes in the image | an entry of its list 24 bytes, a header 2296, a slot 256, a reserve of 0x8000 behind the PMU's slot, all of it 0x41100 | `acr/nvgpu_acr_interface.h:152` to `:194`, `:444` to `:528`; `acr/acr_blob_construct.c:711` to `:730`, `:919` to `:1025`; `acr/acr_blob_construct.h:49` | `IMAGE_ENTRY_BYTES` 24, `IMAGE_HEADER_BYTES` 2296, `IMAGE_SLOT_BYTES` 256, `IMAGE_PMU_RESERVE` 0x8000, `IMAGE_BYTES` 0x41100 |
| Alignment in the image | 256 bytes, programs 4096 | `acr/acr_blob_construct.c:919` to `:945` | `IMAGE_ALIGN` 256, `IMAGE_PROGRAM_ALIGN` 4096 |
| Values in the image | started by 1, the GSP; state 1, "to be copied"; loading flag 8, through registers; one argument for a loader: 1 | `include/nvgpu/falcon.h:122`; `acr/nvgpu_acr_interface.h:133` to `:146`, `:356`; `acr/acr_sw_ga10b.c:379` to `:449`; `acr/acr_blob_construct.h:40` to `:45` | `IMAGE_OWNER_GSP` 1, `IMAGE_STATE_COPY` 1, `IMAGE_LOAD_BY_REGISTERS` 8, `LOADER_ARGUMENTS` 1 |
| Regions named in ACR's descriptor | 1, although all their fields are 0: ACR takes the bounds from the hardware | `acr/acr_sw_ga10b.c:304` to `:342` | `ACR_REGIONS` 1 |
| The same numbers in the check | the tables below | | None: `acr_walk.rs` states them again in decimal, on purpose apart from the builder |

**Image.** Every byte that is not named is 0.

| Offset | Length | What |
|---|---|---|
| 0x0 | 4 x 24 | list: PMU, GPCCS, FECS, end |
| 0x100 | 2296 | header, PMU |
| 0x1000 | 0x26000 | the PMU's image, the whole file |
| 0x27000 | 0x100 | the PMU's slot, 0 |
| 0x27100 | 0x8000 | reserve, 0 |
| 0x2f100 | 2296 | header, GPCCS |
| 0x30000 | 0x6000 | GPCCS: loader 0x100, code 0x4f00, data 0x1000 |
| 0x36000 | 0x100 | descriptor for GPCCS's loader, 84 bytes |
| 0x36100 | 2296 | header, FECS |
| 0x37000 | 0xa000 | FECS: loader 0x100, code 0x8900, data 0x1600 |
| 0x41000 | 0x100 | descriptor for FECS's loader, 84 bytes |

| Entry of the list, byte | Field | PMU | GPCCS | FECS | End |
|---|---|---|---|---|---|
| 0 | number | 13 | 3 | 2 | 0xffffffff |
| 4 | its header | 0x100 | 0x2f100 | 0x36100 | 0 |
| 8 | started by | 1 | 1 | 1 | 0 |
| 12 | left for the PMU to start | 0 | 1 | 1 | 0 |
| 16 | version, from the signature file | 1 | 0 | 0 | 0 |
| 20 | state | 1 | 1 | 1 | 0 |

| Header, byte | Field | PMU | GPCCS | FECS |
|---|---|---|---|---|
| 0 | the signature file | | | |
| 2248 | its program | 0x1000 | 0x30000 | 0x37000 |
| 2252 | size of code, loader included | 0x8000 | 0x5000 | 0x8a00 |
| 2256 | size of data | 0x1e000 | 0x1000 | 0x1600 |
| 2260 | size of loader | 0 | 0x100 | 0x100 |
| 2264 | place of loader | 0 | 0x3800 | 0x9e00 |
| 2268 | its slot | 0x27000 | 0x36000 | 0x41000 |
| 2272 | size of slot | 0x100 | 0x100 | 0x100 |
| 2276 | code, from the program's start | 0 | 0x100 | 0x100 |
| 2280 | size of code without loader | 0 | 0x4f00 | 0x8900 |
| 2284 | data, from the program's start | 0 | 0x5000 | 0x8a00 |
| 2288 | size of data | 0 | 0x1000 | 0x1600 |
| 2292 | loading flag | 0 | 8 | 0 |

The PMU's slot is set to 0 at `acr/acr_blob_construct.c:688` and to the values above later, at `:935`.

| Descriptor for a loader, byte | Field | GPCCS | FECS |
|---|---|---|---|
| 0 to 35 | reserved, no signature, memory access 0 | 0 | 0 |
| 36 | address of code, 64 bits | WPR1 + 0x30100 | WPR1 + 0x37100 |
| 48 | size of code | 0x4f00 | 0x8900 |
| 64 | address of data, 64 bits | WPR1 + 0x35000 | WPR1 + 0x3fa00 |
| 72 | size of data | 0x1000 | 0x1600 |
| 76 | arguments | 1 | 1 |

All other words of it are 0 (`acr/nvgpu_acr_interface.h:544` to `:616`, `acr/acr_blob_construct.c:1051` to `:1125`). NVIDIA gives FECS's loader the exact sizes and GPCCS's sizes rounded up to 256 (`acr/acr_blob_construct.c:262`, `:265` against `:413`, `:421`). With these files it is the same, so only a test of the builder shows it.

| ACR's descriptor, byte | Field | Value |
|---|---|---|
| 0, 4 | region, offset in it | 0, 0 |
| 8 | number of regions | 1 |
| 12 to 67 | two regions | 0 |
| 68 | size of the image | 0x41100, not rounded up to pages |
| 72 | address of the image, 64 bits | ours |
| 80 | address of the PMU's descriptor, 64 bits | ours |
| 88, 92 | mode, padding | 0 |

Plain addresses, not shifted and without extra bits (`acr/nvgpu_acr_interface.h:653` to `:688`, `:752` to `:792`; `acr/acr_sw_ga10b.c:205` to `:350`; `hal/mm/gmmu/gmmu_gv11b_fusa.c:35`).

## GPU registers, step 4

Checked on 2026-12-28 against the cited lines. "Ours" marks a limit we chose; NVIDIA's own is beside it. What our board answered is in "Seen in the first run" below. "both" are the two projects, on Nano boards. No register of the PMU is written, and none of clocks, fuses or voltage.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Fuses: the GSP has a RISC-V core; it has no falcon core | 0x820afc, must not be 0; 0x820b1c, only printed | `hw/hw_fuse_ga10b.h:133`, `:131` | | `GSP_RISCV_ON` 0x820afc, `GSP_FALCON_OFF` 0x820b1c |
| PMU reset | 0x10a3c0, bit 0: held. Read only | `hw/hw_pwr_ga10b.h:264` to `:266`; `hal/pmu/pmu_gv11b_fusa.c:262` to `:276` | see "The PMU before ACR" below | `PMU_RESET` 0x10a3c0, `PMU_HELD_BIT` 0 |
| PMU state | 0x10a0f4 | `hw/hw_pwr_ga10b.h:115` to `:117` | `ewokos` | `PMU_STATE` 0x10a0f4 |
| PMU core, boot ROM result | 0x10b388, 0x10b65c: the PMU's RISC-V base 0x10b000 and the offsets of the GSP. A pass counts also while the PMU is locked: NVIDIA waits for the pass first and for the lock to go after it (`common/pmu/pmu_rtos_init.c:476`, `:484`) | `hw/hw_pwr_ga10b.h:62`; `hw/hw_priscv_ga10b.h:62`, `:65` | `ewokos` | `PMU_CPU` 0x10b388, `PMU_BOOT_RESULT` 0x10b65c |
| PMU bus error | 0x10a7b0. Six bits have a name (0 to 3, 30, 31), but NVIDIA's check after ACR fails on any value that is not 0, and so do we on any bit that was not set before | `hw/hw_pwr_ga10b.h:214` to `:220`; `hal/pmu/pmu_gv11b_fusa.c:100` to `:151`; `common/acr/acr_bootstrap.c:116` | | `PMU_BUS_ERROR` 0x10a7b0 |
| PMU bus error by the ring, by the host | 0x10a988, 0x10a990. Only for the report | `hw/hw_pwr_ga10b.h:212`, `:213` | | `PMU_BUS_ERROR_FECS` 0x10a988, `PMU_BUS_ERROR_HOST` 0x10a990 |
| Memory flush: the GPU's writes reach its cache | 0x70000 := 1, done when the bits 3 are 0 | `hw/hw_flush_ga10b.h:80` to `:85`; `hal/mm/cache/flush_gk20a_fusa.c:34` to `:104` | `slm-os` after launches: below 10 µs | `MEMORY_FLUSH` 0x70000, `FLUSH_GO` 1, `FLUSH_BUSY` 3 |
| Flush of the GPU's cache to memory | 0x70010, the same bits. Between two memory flushes | `hw/hw_flush_ga10b.h:68` to `:73`; `hal/mm/cache/flush_gk20a_fusa.c:163` to `:211`; order: `hal/mm/cache/flush_gv11b_fusa.c:30` | | `CACHE_FLUSH` 0x70010 |
| Limit of both, ours | 2000 times 5 µs. NVIDIA: 100 and 2000 times 5 µs | same | | `FLUSH_ROUNDS` 2000, `FLUSH_ROUND_US` 5 |
| GSP reset | 0x1103c0: 1 holds, 0 releases, 10 µs between. NVIDIA then sets the GSP's clock gating (`hal/gsp/gsp_ga10b.c:63`), we do not: design decision 17, "Left out" | `hw/hw_pgsp_ga10b.h:64` to `:66`; `hal/gsp/gsp_ga10b.c:54` to `:59` | both | `GSP_RESET` 0x1103c0, `GSP_HOLD` 1, `GSP_RELEASE` 0, `GSP_HOLD_US` 10 |
| GSP state | 0x1100f4: bit 3 chip for debugging, bit 12 memories being cleared, bit 13 locked. The PMU's has the same bits | `hw/hw_pgsp_ga10b.h:127`; `hw/hw_falcon_ga10b.h:120` to `:124`; `hw/hw_pwr_ga10b.h:115` to `:117` | both | `GSP_STATE` 0x1100f4, `CORE_DEBUG_BIT` 3, `CORE_CLEARING_BIT` 12, `CORE_LOCKED_BIT` 13 |
| Limit until its memories are cleared, ours | 100 ms. NVIDIA 1 ms | `common/falcon/falcon.c:149` to `:185` | `slm-os` 100 ms | `GSP_CLEARING_MS` 100 |
| Sizes of its memories | 0x110108: code bits 0x1ff, data the same from bit 9 on, in units of 256 bytes | `hw/hw_falcon_ga10b.h:95` to `:97`; `hal/falcon/falcon_gk20a_fusa.c:98` to `:115` | `slm-os` | `GSP_SIZES` 0x110108, `CORE_SIZE_MASK` 0x1ff, `CORE_DATA_SIZE_SHIFT` 9, `CORE_SIZE_UNIT` 256 |
| Mailboxes: address of ACR's descriptor, low and high half; then ACR's report | 0x110040, 0x110044 | `hw/hw_falcon_ga10b.h:70`, `:71`; `common/riscv/riscv.c:78` to `:82` | both | `GSP_MAILBOX_0` 0x110040, `GSP_MAILBOX_1` 0x110044 |
| Boot configuration | 0x111668 := 0x11 | `hw/hw_priscv_ga10b.h:69`; `hal/falcon/falcon_ga10b_fusa.c:54` to `:56` | both | `GSP_BOOT_CONFIG` 0x111668, `BOOT_LOADED` 0x11 |
| Port to the memory for code | place 0x110180, words 0x110184 | `hw/hw_falcon_ga10b.h:80` to `:86`; `hal/falcon/falcon_gk20a_fusa.c:311` to `:341` | both | `GSP_CODE_PLACE` 0x110180, `GSP_CODE` 0x110184 |
| Port to the memory for data | place 0x1101c0, words 0x1101c4 | `hw/hw_falcon_ga10b.h:110` to `:116`; `hal/falcon/falcon_gk20a_fusa.c:185` to `:219` | both | `GSP_DATA_PLACE` 0x1101c0, `GSP_DATA` 0x1101c4 |
| Bits of a place | go on after each word 0x1000000, signed code 0x10000000, the place itself 0xfffffc. Data from 0, the manifest at the end of the memory | same; `common/riscv/riscv.c:101` | both | `PLACE_GOES_ON` 0x1000000, `PLACE_SIGNED` 0x10000000, `PLACE_MASK` 0xfffffc |
| GSP core | 0x111388: write 1 to start, bit 4 halted | `hw/hw_priscv_ga10b.h:62` to `:64`; `hal/falcon/falcon_ga10b_fusa.c:59` to `:72` | both | `GSP_CPU` 0x111388, `CORE_START` 1, `CORE_HALTED_BIT` 4 |
| Boot ROM result | 0x11165c, bits 3: 2 failed, 3 passed, else not yet | `hw/hw_priscv_ga10b.h:65` to `:68`; `common/falcon/falcon.c:187` to `:236` | both | `GSP_BOOT_RESULT` 0x11165c, `BOOT_RESULT_MASK` 3, `BOOT_FAILED` 2, `BOOT_PASSED` 3 |
| Limits for boot ROM and halt, ours | 1000 ms and 3000 ms. NVIDIA 100 ms each | `common/falcon/falcon.c:90` to `:117`, `:187` to `:236`; `common/acr/acr_priv.h:113` | `slm-os` 5 s and 10 s | `GSP_BOOT_MS` 1000, `GSP_HALT_MS` 3000 |
| ACR's error codes in mailbox 0; 0 is success | 0x0b signature refused, then mailbox 1 has the program's number; 0x1b a register it could not reach; 0x66 its time ran out; 0x84 exception | `common/acr/acr_priv.h:113` to `:121`; `common/acr/acr_bootstrap.c:62` to `:85` | `ewokos` saw 0x1b when ACR ran twice | `ACR_SIGNATURE` 0x0b, `ACR_REGISTER` 0x1b, `ACR_WATCHDOG` 0x66, `ACR_EXCEPTION` 0x84 |
| Memory errors of the GSP | 0x110878, bits 0x3b00: code, data, lockstep, registers, exchange memory | `hw/hw_pgsp_ga10b.h:176` to `:181`; `hal/gsp/gsp_ga10b.c:115` to `:123` | | `GSP_ECC` 0x110878, `GSP_ECC_ERRORS` 0x3b00 |
| How the GSP reaches memory, chosen by ACR | 0x110600 + 4 i, i below 5: bits 3 which memory, bit 2 physical. Printed, never judged | `hw/hw_pgsp_ga10b.h:108` to `:118` | | `GSP_DMA` 0x110600, `GSP_DMA_SLOTS` 5, `DMA_TARGET_MASK` 3, `DMA_PHYSICAL_BIT` 2 |
| Only for the report: GSP interrupts, mask, target | 0x110008, 0x111528, 0x11152c | `hw/hw_pgsp_ga10b.h:67`, `:97`, `:98` | | `GSP_INTERRUPTS` 0x110008, `GSP_INTERRUPT_MASK` 0x111528, `GSP_INTERRUPT_TARGET` 0x11152c |
| Only for the report: GSP bus error | 0x110168 address, 0x11016c state, valid if bit 31 is set | `hw/hw_pgsp_ga10b.h:171` to `:175` | | `GSP_BUS_ERROR_ADDRESS` 0x110168, `GSP_BUS_ERROR_STATE` 0x11016c, `ERROR_VALID_BIT` 31 |
| Only for the report: memory fault | address 0x100e4c, 0x100e50; source 0x100e54, 0x100e58, engine in the bits 0x1ff; information 0x100e5c, valid if bit 31 is set; state 0x100e60 | `hw/hw_fb_ga10b.h:228` to `:260` | | `FAULT_ADDRESS_LOW` 0x100e4c, `FAULT_ADDRESS_HIGH` 0x100e50, `FAULT_SOURCE_LOW` 0x100e54, `FAULT_SOURCE_HIGH` 0x100e58, `FAULT_ENGINE_MASK` 0x1ff, `FAULT_INFO` 0x100e5c, `FAULT_STATE` 0x100e60 |
| Only for the report: cache settings, time stamp control. NVIDIA writes both before ACR, we do not | 0x17e39c, 0xcc8c | `hw/hw_ltc_ga10b.h:343`; `hw/hw_smcarb_ga10b.h:85` | | `CACHE_SETTINGS` 0x17e39c, `TIME_STAMPS` 0xcc8c |

**Seen in the first run,** 2026-12-29, Orin NX 16 GB with firmware 36.4.7, from a cold start. It passed at the first try.

| What | Value |
|---|---|
| GSP: RISC-V core, no falcon core | 1, 1 |
| GSP before our reset: state, core, boot ROM | 0x1b733, 0x10, 0: halted, never started, bit 12 set. Bit 13 (locked) is set as well, and the registers answered nevertheless |
| GSP after our reset: state | 0x1a733, bit 12 clear after 103 µs |
| Its memories | 65536 bytes for code, 65536 for data, no errors |
| Boot ROM | 0x3, pass, 1106 µs after the start |
| ACR | halted 18.4 ms after that, with the memory at 204 MHz and the GPC at 306 MHz |
| Mailboxes | 0 and 0x2. The second still holds the high half of our address |
| Error flags left by ACR; memory errors; PMU bus error | none; none; 0 |
| How the GSP reaches memory, 0x110600 to 0x110610 | 0xbadf5620: closed to us after ACR. Our reads set bit 2 of the bus errors, which the kernel cleared |
| PMU before: reset, state, core, boot ROM | 0, 0x1b733, 0x10, 0. Bit 13 (locked) set, and they answered |
| PMU after: state, core, boot ROM | 0x1a733, 0x10, 0: not started. Only bit 12 of the state changed, bit 13 is still set |
| Our copy of the image, the 4 MiB behind it, the guards | unchanged |

So ACR did **not** start the PMU's program: its core is halted as before and its boot ROM has no result. Only bit 12 of its state went away, "memories being cleared". That ACR reset the PMU, and so had them cleared, is inferred.

**The PMU before ACR.** NVIDIA's driver does nothing to it on this path. `nvgpu_pmu_early_init` (`common/pmu/pmu.c:234`) only sets up memory of the driver. The reset, `nvgpu_pmu_reset` (`common/pmu/pmu.c:175`), writes 0x10a3c0 and is reached from two places: the start of an unsigned PMU program (`common/pmu/fw/fw_ns_bootstrap.c:59`), and the start of a signed one on discrete GPUs, after ACR (`common/pmu/pmu_rtos_init.c:388`). So no source asks for a write to the PMU before ACR, and ours has none. NVIDIA takes for granted that the PMU is out of reset and does not say so. We look, and do not start ACR if it is not.

**The PMU after ACR.** The sources disagree on whether ACR starts the PMU's program. NVIDIA's driver starts it itself, after ACR (`common/pmu/pmu_rtos_init.c:455`). `ewokos` says that ACR starts it, because its entry in the image is not left for later (`ga10b_acr.c`, `ga10b_acr_done`). So step 4 reads core, boot ROM result and state of the PMU again and compares the first two with those from before.

## The GPU's page tables

Checked on 2026-12-29 against the cited lines. The format is NVIDIA's "version 2". `gmmu` is `hal/mm/gmmu/gmmu_ga10b_fusa.c`, `manual` is `manuals/turing/tu104/dev_mmu.ref.txt` in `open-gpu-doc` (MIT; for another chip with the same format), `slm` is SLM-OS's `kernel/gpu/nvidia/ga10b_chan.h`. Both projects ran with these values on Nano boards; nothing of it has run on ours. The walker (`page_walk.rs`) states the format a second time and takes no value from here.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Bits of the GPU's address that the directories look at | from bit 47, 38, 29 and 21 up to the level before | `gmmu:353` to `:373` | `slm:103` to `:106` | `ROOT_SHIFT` 47, `SECOND_SHIFT` 38, `THIRD_SHIFT` 29, `LAST_DIRECTORY_SHIFT` 21 |
| Pages of 4 KiB | from bit 12; addresses in entries are shifted by 12, too | `gmmu:374`, `hw/hw_gmmu_ga10b.h:67`, `:92` | `slm:107` | `PAGE_SHIFT` 12 |
| Bits of the GPU's addresses | 49 | `hal/mm/mm_gp10b_fusa.c:88` | `manual` has none | `PLACE_BITS` 49 |
| Bits of memory addresses in an entry | 37: bit number 37 is a switch for the CPU's L3 cache | `gmmu:69` to `:73`, `hal/mm/gmmu/gmmu_gv11b_fusa.c:28` | | `MEMORY_BITS` 37 |
| Lowest addresses that stay empty | 64 KiB, as NVIDIA does for the PMU | `common/mm/mm.c:212` | | `LOWEST_PLACE_KIB` 64 |
| Size of an entry, and in the last directory | 8 and 16 bytes there. Its half for small pages starts at byte 8 | `gmmu:37`, `:51`, `:62`, `:142` to `:149` | `slm:99` to `:101` | `ENTRY_BYTES` 8, `LAST_DIRECTORY_ENTRY_BYTES` 16, `SMALL_PAGES_HALF` 8 |
| Address in an entry | from bit 8 | `hw/hw_gmmu_ga10b.h:65`, `:77`, `:83` | `manual:58`, `:97`, `:125` | `ENTRY_ADDRESS_SHIFT` 8 |
| System memory, not coherent | 6 in all entries | `hw/hw_gmmu_ga10b.h:64`, `:75`, `:88` | `slm:120`, EwokOS | `ENTRY_IN_MEMORY` 6 |
| Volatile: not kept in the GPU's cache | 8 in all entries. NVIDIA always sets it in directories | `hw/hw_gmmu_ga10b.h:66`, `:76`, `:85`; `gmmu:101`, `:240` | `slm:161` | `ENTRY_UNCACHED` 8 |
| Page: valid, privileged, read only | 1, 0x20, 0x40 | `hw/hw_gmmu_ga10b.h:80`, `:82`, `:89` | `slm:122` to `:124` | `PAGE_VALID` 1, `PAGE_PRIVILEGED` 0x20, `PAGE_READ_ONLY` 0x40 |
| Bit 0 in an entry of a directory | makes it a large page | `manual:38`, `:65`. NVIDIA's driver neither sets nor names it | | None: never set, and the walker refuses it |
| Larger pages, compression, kinds of memory other than 0, "sparse" entries | exist | `gmmu:153` to `:163`, `:218` to `:225`, `:246` | | None: not used, and the walker refuses them |

## GPU registers and structures, step 5

Checked on 2026-12-29 against the cited lines. "both" are the two projects, on Nano boards; nothing of this has run on ours. "Ours" marks a choice of ours. The walker (`pmu_walk.rs`) states the structures again in decimal and takes nothing from here.

**Nothing is written** to the PMU's reset 0x10a3c0, its boot configuration 0x10b668, the binding of an instance block 0x10a480, its other command queue 0x10a800, or any interrupt enable: on this path NVIDIA's driver does not either, or the program does it itself. Nor to its clock gating, and there NVIDIA's driver does: on this path it writes 0x10a134, 0x10aa74, 0x10ae74 and 0x10aa70 right before the start values and the start (`common/pmu/pmu_rtos_init.c:399` to `:403`; `hal/power_features/cg/ga10b_gating_reglist.c:144` to `:146`, `:311`), with its two switches for that on (`os/linux/platform_ga10b_tegra.c:772`, `:773`). We leave it out on purpose: it saves power, and `slm-os` starts the PMU without it. If the boot ROM fails, it is a suspect (design decision 19). No message about power gating, load sampling or clocks is ever sent. The two commands are the whole of `Command` in `pmu.rs`.

**PMU, before the start and its start**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Mailboxes 0 and 1 of the PMU: address of the start values | 0x10a040, 0x10a044, low and high half | `hw/hw_falcon_ga10b.h:70`, `:71`; `hw/hw_pwr_ga10b.h:108`; `common/pmu/pmu_rtos_init.c:298` to `:306` | both | `PMU_MAILBOX_0` 0x10a040, `PMU_MAILBOX_1` 0x10a044 |
| PMU core, to start it | 0x10b388 := 1, not read back. The register of `PMU_CPU` | `hal/falcon/falcon_ga10b_fusa.c:59` to `:73` | both | `PMU_START` 0x10b388 |
| Limits for its boot ROM and for all other answers, ours but the second | 1000 ms (NVIDIA 100, `ewokos` 2000) and 3000 ms, as NVIDIA. A round every 1000 µs | `common/falcon/falcon.c:187` to `:236`; `common/pmu/pmu_rtos_init.c:342` to `:367`, `:395` to `:492` | both | `PMU_BOOT_MS` 1000, `ANSWER_MS` 3000, `PMU_ROUND_US` 1000 |
| Cache management, after ACR | 0x17e2b4, set the bits 0xa00000 | `hw/hw_ltc_ga10b.h:124`; `hal/ltc/ltc_ga10b_fusa.c:80` to `:95`; order `common/init/nvgpu_init.c:979` | `slm-os` | `CACHE_MANAGEMENT` 0x17e2b4, `CACHE_MANAGEMENT_ON` 0xa00000 |
| Memory unit control: atomic mode | 0x100c80: of the bits 0xb000000 only 0x2000000 set | `hw/hw_fb_ga10b.h:68`; `hal/fb/fb_ga10b_fusa.c:40` to `:57` | `slm-os` | `MMU_CONTROL` 0x100c80, `ATOMIC_MASK` 0xb000000, `ATOMIC_MODE` 0x2000000 |
| The same for the hub, and the copy in each hub | 0x100800, bit 0x2000000 set and the others kept; 0x4c20 + 8192 i gets the same. We have one hub | `hw/hw_fb_ga10b.h:62`, `:385`; `hal/fb/fb_ga10b_fusa.c:59` to `:90` | `slm-os` | `HUB_ATOMIC` 0x100800, `HUB_ATOMIC_COPY` 0x4c20 |
| Number of hubs | 0x4c7c, from bit 1 on, bits 3. Wanted 1, else a note | `hw/hw_fb_ga10b.h:382`; `hal/fb/fb_ga10b_fusa.c:67` |  | `HUBS` 0x4c7c, `HUBS_SHIFT` 1, `HUBS_MASK` 3 |
| Forget page tables: wait for room, name the root, start, wait for the end | 0x100c80: bits 0xff0000 not 0, later bit 0x8000 set. 0x100cb8 := address >> 12 << 4, with 2 for system memory. 0x100cbc := 0x80000001, not read back. Limit of each wait, ours, 50 ms; NVIDIA 2 ms | `hal/fb/fb_gm20b_fusa.c:76` to `:154`; `hw/hw_fb_ga10b.h:68` to `:86` | `slm-os` | `MMU_ROOM` 0xff0000, `MMU_DONE` 0x8000, `TABLES_ROOT` 0x100cb8, `TABLES_ROOT_IN_MEMORY` 2, `TABLES_FORGET` 0x100cbc, `TABLES_FORGET_ALL` 0x80000001, `MMU_MS` 50 |
| Which TPCs a PES has | 0x500c30 + 4 i, bits 0xff. We know only 2 PES and 4 TPCs | `hw/hw_gr_ga10b.h:719` to `:721`; `hal/gr/config/gr_config_gm20b_fusa.c` | `ewokos` | `PES_TPCS` 0x500c30, `PES_TPCS_MASK` 0xff, `PES_COUNT` 2, `TPC_COUNT` 4 |
| PES that are there, and the PES in use | 0x500c50, bits 0xf; 0x5001d0 gets them | `hw/hw_gr_ga10b.h:747`, `:748`; `hal/gr/config/gr_config_gv11b_fusa.c:47` to `:75` | `slm-os` | `PES_LIVE` 0x500c50, `PES_LIVE_MASK` 0xf, `PES_MASK` 0x5001d0 |
| Number of the TPC at place t. Both SMs of a TPC share it | 0x504608 + 0x800 t and 0x500c10 + 4 t. Which number: the rule of `hal/gr/config/gr_config_gv100_fusa.c`, and the place as in `hal/gr/init/gr_init_gv11b_fusa.c:339` to `:365` | `hw/hw_gr_ga10b.h:716`, `:722`; `hal/gr/init/gr_init_ga10b_fusa.c:154` to `:196` | both; the order 3, 1, 2, 0 for the masks 3 and 0xc is `slm-os`'s, too | `TPC_NUMBER` 0x504608, `TPC_STRIDE` 0x800, `TPC_NUMBER_IN_GPC` 0x500c10 |

**PMU, while it runs**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Interrupts of the PMU: raised, mask, target; clear | 0x10a008, 0x10b528, 0x10b52c; 0x10a004 gets what is set in all three | `hw/hw_pwr_ga10b.h:65`, `:66`, `:267`, `:268`; `hal/pmu/pmu_ga10b.c:483` to `:517` | `ewokos` read the target 0x14000d0 | `PMU_INTERRUPTS` 0x10a008, `PMU_INTERRUPT_MASK` 0x10b528, `PMU_INTERRUPT_TARGET` 0x10b52c, `PMU_INTERRUPTS_CLEAR` 0x10a004 |
| Those that mean an error: watchdog, access outside, memory error, memory that does not answer, forbidden access | bits 1, 5, 10, 18, 23, so 0x840422. In no target, so read as they are | `hal/pmu/pmu_ga10b.c:483` to `:517`; `hal/pmu/pmu_gk20a.c:512` to `:521` |  | `PMU_ERROR_INTERRUPTS` 0x840422 |
| An access of ours was refused | 0x1100, bit 4 (number 2): while the PMU is closed | `hw/hw_bus_ga10b.h:88` | seen on our board | `BUS_REFUSED` 4 |
| Sizes of the PMU's memories, place and port of its data memory | 0x10a108, the fields of `GSP_SIZES`; 0x10a1c0, with 0x2000000 it goes on after each word read; 0x10a1c4 | `hw/hw_falcon_ga10b.h:95`; `hw/hw_pwr_ga10b.h:133` to `:138`; `hal/falcon/falcon_gk20a_fusa.c:98` to `:183` | `ewokos` | `PMU_SIZES` 0x10a108, `PMU_DATA_PLACE` 0x10a1c0, `DATA_READ_ON` 0x2000000, `PMU_DATA` 0x10a1c4 |
| Log of the PMU: what tells of it | the last 16 bytes of its data memory: read, written, size, 0xf007ba11. The size is below 0x1000. The ring lies right before | `common/falcon/falcon_debug.c:32`, `:60` to `:420` | `ewokos` saw a size of 0x3f0 | `LOG_ABOUT_BYTES` 16, `LOG_MAGIC` 0xf007ba11, `LOG_BELOW` 0x1000 |
| Its positions: where the PMU writes, up to where we have read | 0x10a81c, 0x10a83c: queue 7 of 0x10a800 and 0x10a820. A line ends with a zero byte | `hw/hw_pwr_ga10b.h:157` to `:166`; `common/falcon/falcon_debug.c` | `ewokos`: the PMU stops when nobody writes the second | `PMU_LOG_WRITTEN` 0x10a81c, `PMU_LOG_READ` 0x10a83c |
| Commands: the next one sent, the next one taken | 0x10a804, 0x10a824: queue 1 | `hw/hw_pwr_ga10b.h:157` to `:166` | both | `PMU_COMMAND_HEAD` 0x10a804, `PMU_COMMAND_TAIL` 0x10a824 |
| Messages: the next one sent, the next one taken | 0x10a4c8, 0x10a4cc | `hw/hw_pwr_ga10b.h:167` to `:172` | both | `PMU_MESSAGE_HEAD` 0x10a4c8, `PMU_MESSAGE_TAIL` 0x10a4cc |
| Pauses after "set region" and "load" | 2000 and 5000 µs without touching the PMU, which closes itself | `common/pmu/lsfm/lsfm_sw_gv100.c:41` to `:126` |  | `REGION_PAUSE_US` 2000, `LOAD_PAUSE_US` 5000 |

**FECS and GPCCS**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Signed mark of FECS, and three words behind it | 0x409280 + 4 i. Reads 0xaf88 once it was loaded. Printed, never judged | `ewokos` only |  | `FECS_SIGNED` 0x409280 |
| Cores of FECS and GPCCS | 0x409100, 0x41a100 | `hw/hw_gr_ga10b.h:470`, `:758` |  | `FECS_CPU` 0x409100, `GPCCS_CPU` 0x41a100 |
| Their start | 0x409130, 0x41a130 := 2, GPCCS first | `hw/hw_gr_ga10b.h:472`; `hal/gr/falcon/gr_falcon_gm20b_fusa.c:83` to `:112` | both | `FECS_START` 0x409130, `GPCCS_START` 0x41a130, `FALCON_START` 2 |
| FECS ready word, mailbox 0 | 0x409800: 0 before the start, then 1 means ready. Any other value but 0 is a failure: 2 is one | `hw/hw_gr_ga10b.h:571` to `:577`; `hal/gr/falcon/gr_falcon_gm20b_fusa.c:484` to `:535` | both | `FECS_READY` 0x409800, `FECS_IS_READY` 1 |
| FECS mailbox 1, and its error word, mailbox 6 | 0x409804 := 1; 0x409818 := 0. NVIDIA looks at the second only after an interrupt; 0x21 there is a wrong checksum, 0x32 a full trace. So we print it and do not judge it | `hal/gr/falcon/gr_falcon_gm20b_fusa.c:83`; `common/gr/gr_intr.c:437`, `:459` to `:482` | `ewokos` saw 0x98 without the PMU | `FECS_MAILBOX_1` 0x409804, `FECS_ERROR` 0x409818 |
| FECS current context | 0x409b00 := 0 | `hw/hw_gr_ga10b.h:510`; `hal/gr/falcon/gr_falcon_gm20b_fusa.c:484` to `:535` | both | `FECS_CONTEXT` 0x409b00 |
| Methods of FECS: data, then number | 0x409500, 0x409504 | `hw/hw_gr_ga10b.h:518`, `:519` | both | `FECS_DATA` 0x409500, `FECS_METHOD` 0x409504 |
| Its watchdog | method 0x21 with 0x3fffffff. NVIDIA waits for no answer; we pause 100 µs like `slm-os` | `hal/gr/falcon/gr_falcon_ga100.c:52` to `:61` | `slm-os` | `METHOD_WATCHDOG` 0x21, `WATCHDOG_LONGEST` 0x3fffffff, `WATCHDOG_PAUSE_US` 100 |
| Size of a context's image | method 0x10 with 0. Ours: the answer is from 0x10000 to 0x200000, and a multiple of 256 or a note | `hal/gr/falcon/gr_falcon_gm20b_fusa.c:682` to `:732` | `slm-os` got 0x7d500 on a Nano | `METHOD_IMAGE_SIZE` 0x10, `IMAGE_SIZE_LEAST` 0x10000, `IMAGE_SIZE_MOST` 0x200000, `IMAGE_SIZE_UNIT` 256 |

**Only for the report,** and what the watch reads once a second: the cores of FECS and GPCCS (above), and the graphics engine's interrupts. A change there is only told

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| PMU: memory errors, bound instance block | 0x10a6b0; 0x10a480. The first is printed after a pass, too | `hw/hw_pwr_ga10b.h:234`, `:139` |  | `PMU_ECC` 0x10a6b0, `PMU_INSTANCE` 0x10a480 |
| PMU bus access that failed: address, data, time limit, control | 0x10a7a0, 0x10a7a4, 0x10a7a8, 0x10a7ac | `hw/hw_pwr_ga10b.h:208` to `:211`; `hal/pmu/pmu_gk20a.c:54` to `:68` |  | `PMU_BUS_ADDRESS` 0x10a7a0, `PMU_BUS_DATA` 0x10a7a4, `PMU_BUS_LIMIT` 0x10a7a8, `PMU_BUS_CONTROL` 0x10a7ac |
| PMU mailboxes and debug words | 0x10a450 + 4 i, 12; 0x10a5c0 + 4 i, 4 | `hw/hw_pwr_ga10b.h:202` to `:207`; `hal/pmu/pmu_gk20a.c:44` to `:52` |  | `PMU_WORDS` 0x10a450, `PMU_MAILBOXES` 12, `PMU_DEBUG` 0x10a5c0, `PMU_DEBUG_WORDS` 4 |
| Mailboxes of FECS and GPCCS | 0x409800 and 0x502800 + 4 i, 18 | `hw/hw_gr_ga10b.h:571` to `:573`, `:784` | `ewokos` | `FECS_WORDS` 0x409800, `GPCCS_WORDS` 0x502800, `FECS_MAILBOXES` 18 |
| Their trace words | 0x4098c0 and 0x5028c0 + 4 i, 6 | `hw/hw_gr_ga10b.h:578` to `:580`, `:786` | `ewokos` | `FECS_TRACE` 0x4098c0, `GPCCS_TRACE` 0x5028c0, `FECS_TRACES` 6 |
| FECS interrupts for the host, status, idle state | 0x409c18, 0x409400, 0x409420 | `hw/hw_gr_ga10b.h:538`, `:583`, `:588` | `ewokos` | `FECS_INTERRUPTS` 0x409c18, `FECS_STATUS` 0x409400, `FECS_IDLE` 0x409420 |
| FECS and GPCCS: place in their code | 0x40914c, 0x41a14c: base + 0x14c | `hw/hw_falcon_ga10b.h:101` to `:104` | `ewokos` read that of FECS | `FECS_PLACE` 0x40914c, `GPCCS_PLACE` 0x41a14c |
| Graphics engine interrupts | 0x400100 | `hw/hw_gr_ga10b.h:66` | `ewokos` | `GR_INTERRUPTS` 0x400100 |

**Not read:** "access outside" of the PMU, FECS and GPCCS, 0x10a168, 0x10a16c, 0x409168, 0x40916c, 0x41a168 and 0x41a16c (`hw/hw_pwr_ga10b.h:127`, `:128`; `hw/hw_falcon_ga10b.h`). On the board, 2026-12-29, all six gave error answers after the programs had started (0xbadf5720 and 0xbadf5040), those of the PMU also while it was open. The first run of step 5 failed only because its last look at the PMU read two of them.

**Memory for the PMU's program**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Start values: 184 bytes, version 1 | 184 bytes from 0; the word 0x4e56524d first; at 4 the size with 0x10000 for the version | `common/pmu/pmu_rtos_init.c:240` to `:306`; `include/nvgpu/pmu/pmuif/init.h:74` | `slm-os` | `TOLD_BYTES` 184, `TOLD_MAGIC` 0x4e56524d, `TOLD_SIZE_AT` 4, `TOLD_VERSION` 0x10000 |
| In them: the crash dump | at 8 its address in memory, at 0x10 its bytes, 8192 | same | `slm-os` | `TOLD_DUMP_AT` 8, `TOLD_DUMP_BYTES_AT` 0x10, `PMU_DUMP_BYTES` 8192 |
| In them: a clock's rate, told and not set | at 0x78, 204000000 | same | `slm-os` | `TOLD_CLOCK_AT` 0x78, `TOLD_CLOCK_HZ` 204000000 |
| In them: trace and surface, each as address and size | at 0x7c the trace, 0x4000 bytes; at 0xa4 the surface, 0x100000 bytes. 0x1000000 with a size means "through page tables" | same | `slm-os` | `TOLD_TRACE_AT` 0x7c, `PMU_TRACE_BYTES` 0x4000, `TOLD_SURFACE_AT` 0xa4, `PMU_SURFACE_BYTES` 0x100000, `TOLD_THROUGH_TABLES` 0x1000000 |
| In them: the instance block | at 0xb4 its page number with 0x70000000: valid, beside the CPU's caches | same | `slm-os` | `TOLD_INSTANCE_AT` 0xb4, `TOLD_INSTANCE` 0x70000000 |
| Added to their address in the mailboxes | 0x8060000000000000 | `common/pmu/pmu_rtos_init.c:298` to `:306` | both | `TOLD_PREFIX` 0x8060000000000000 |
| Where the PMU sees surface and trace, ours | 0x200000 and 0x310000, so that 5 pages of tables are enough | `ewokos` tested that the place does not matter |  | `PMU_SURFACE_PLACE` 0x200000, `PMU_TRACE_PLACE` 0x310000, `PMU_TABLE_PAGES` 5 |
| Surface: commands, messages, its own address | at 0x8200 the 16 commands of 2048 bytes, at 0x10200 the 16 messages of 64 bytes, at 0x10600 the address | `common/pmu/super_surface/super_surface_priv.h:36` to `:98`; `include/nvgpu/pmu/pmuif/nvgpu_cmdif.h:62` to `:81` | `slm-os` | `COMMANDS_AT` 0x8200, `COMMAND_BYTES` 2048, `MESSAGES_AT` 0x10200, `MESSAGE_BYTES` 64, `QUEUE_LENGTH` 16, `SURFACE_SELF_AT` 0x10600 |
| Instance block: root of the page tables | at 0x200 its address with 0xc07: not through the CPU's caches 3, volatile 4, format 2 0x400, big pages of 64 KiB 0x800 | `hal/fifo/ramin_ga10b_fusa.c:32` to `:60`; `hw/hw_ram_ga10b.h:62` to `:75` | `slm-os` | `INSTANCE_ROOT_AT` 0x200, `INSTANCE_ROOT_FORM` 0xc07 |
| Instance block: its mark | at 0x20c, 0xcafeca11 | `hw/hw_ram_ga10b.h:76`; `hal/fifo/ramin_ga10b_fusa.c:54` | `slm-os` | `INSTANCE_MARK_AT` 0x20c, `INSTANCE_MARK` 0xcafeca11 |
| Instance block: address spaces | at 0x298 a bit for each in use; from 0x2a0 on 64 of 16 bytes: the first is as at 0x200, the others 1, none | `hal/fifo/ramin_gv11b_fusa.c:48` to `:130`; `hw/hw_ram_ga10b.h:93` to `:116` | `slm-os` | `INSTANCE_IN_USE_AT` 0x298, `INSTANCE_SPACES_AT` 0x2a0, `INSTANCE_SPACES` 64, `INSTANCE_SPACE_BYTES` 16, `INSTANCE_NO_SPACE` 1 |
| A message: unit, size, flags, number | at 4, 5, 6 and 7, behind 4 bytes of the queue's | `include/nvgpu/pmu/msg.h`; `common/pmu/ipc/pmu_msg.c` | both | `MESSAGE_BEFORE` 4, `MESSAGE_UNIT_AT` 4, `MESSAGE_SIZE_AT` 5, `MESSAGE_FLAGS_AT` 6, `MESSAGE_NUMBER_AT` 7 |
| What it is | of the flags the bits 0xf: 4 or 8 is an event. Unit 0 begins the queue again, unit 0x1f answers a command that is not known (`slm-os`) | `include/nvgpu/pmu/pmuif/nvgpu_cmdif.h:30`, `:39`; `common/pmu/ipc/pmu_msg.c` | `slm-os` | `MESSAGE_FLAGS_MASK` 0xf, `MESSAGE_EVENT` 4, `MESSAGE_EVENT_TOO` 8, `UNIT_REWIND` 0, `UNIT_REFUSES` 0x1f |
| The first message, INIT | unit 1 or 0xf, at least 38 bytes; at 9 the function, 0; at 20 a status, only printed; at 22 the queue for us, 1; at 36 start and size of the heap | `common/pmu/ipc/pmu_msg.c:305` to `:360`; `include/nvgpu/pmu/pmuif/init.h` | `slm-os` | `UNIT_INIT` 1, `UNIT_INIT_TOO` 0xf, `INIT_LEAST` 38, `INIT_FUNCTION_AT` 9, `INIT_STATUS_AT` 20, `INIT_QUEUE_AT` 22, `INIT_QUEUE` 1, `INIT_HEAP_AT` 36 |
| Our part of the heap begins at | a multiple of 32, and never at 0 | `common/pmu/allocator.c:40` | both | `HEAP_ALIGN` 32 |
| A command: what comes before its content | 20 bytes: its place in the queue; bytes on the heap and where; 0x30c0a with our number above it, so unit 0x0a, 12 bytes, flags 3; 0x80 with the content's bytes above it; where the content is on the heap | `common/pmu/ipc/pmu_cmd.c:229` to `:290`; `common/engine_queues/engine_fb_queue.c:335` to `:405` | `ewokos` | `COMMAND_BEFORE` 20, `COMMAND_HEADER` 0x30c0a, `COMMAND_KIND` 0x80 |
| Its content | at 20 unit 0x0a and function, at 23 the result that comes back, from 32 on what the function needs | `include/nvgpu/pmu/pmuif/acr.h:117` to `:160`; `common/pmu/ipc/pmu_msg.c:37` to `:79` | `ewokos` | `COMMAND_CONTENT_AT` 20, `COMMAND_UNIT` 0xa, `COMMAND_RESULT_AT` 23, `COMMAND_WORDS_AT` 32 |
| "Set region" | function 0, 20 bytes, region 1 | `include/nvgpu/pmu/pmuif/acr.h:117`; `common/pmu/lsfm/lsfm_sw_gv100.c:41` to `:70` | both | `REGION_FUNCTION` 0, `REGION_BYTES` 20, `REGION_NUMBER` 1 |
| "Load" | function 3, 32 bytes, programs 0xc: FECS and GPCCS | `include/nvgpu/pmu/pmuif/acr.h:120`; `common/pmu/lsfm/lsfm_sw_gv100.c:72` to `:126` | both | `LOAD_FUNCTION` 3, `LOAD_BYTES` 32, `LOAD_PROGRAMS` 0xc |

## GPU registers, step 6

Checked on 2026-12-29 against the cited lines. `E` is EwokOS's `ga10b_fifo.c`, `ga10b_ce.c` or `ga10b_regs.h`, whose copy ran on an Orin Nano; `S` is SLM-OS, which has run only compute. `runlist.ref`, `pbdma.ref`, `ram.ref` and `ce.ref` are NVIDIA's manuals `open-gpu-doc` `manuals/ampere/ga100/dev_runlist.ref.txt`, `dev_pbdma.ref.txt`, `dev_ram.ref.txt` and `ga102/dev_ce.ref.txt` (MIT): sister chips, so they say what a name means and not that it is so here. **Of the runlist, PBDMA, channel, copy engine, doorbell and BAR2 registers none was ever read on our board.** What is copied, the way we do it, was not seen on any board: design decision 20 lists the differences from EwokOS's copy.

A register with several of a kind is given with the first; the code computes the others and permits only those of the engine that it has chosen. The walker (`channel_walk.rs`) states every structure again in decimal and takes nothing from here.

**Nothing is written** to any interrupt enable or vector (runlist 0x120 to 0x160, PBDMA 0x170 to 0x1a8, copy engine 0x10440c, 0x104424, 0x10442c): we look and take no interrupts. Nor to the clock gating of runlists and copy engines, which NVIDIA's driver does set (`hal/power_features/cg/ga10b_gating_reglist.c:63`, `:239`): it saves power. Nor to the limit for a context switch.

**Which engine**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Type of a copy engine in the device table; how many there are | type 19; 0x22444, bits 0x1f. A difference is only a note | `include/nvgpu/device.h:108`; `hw/hw_top_ga10b.h:74`, `:75` |  | `DEVICE_COPY` 19, `COPY_COUNT` 0x22444, `COPY_COUNT_MASK` 0x1f |
| Which one: the first from instance 2 on, with a runlist of its own | 2 and 3 have one on the boards of both projects; 0 and 1 share the graphics engine's. Registers for 4, one every 0x80 | `hal/fifo/ramfc_ga10b_fusa.c:52` to `:60`; `hw/hw_ce_ga10b.h:75` | both | `COPY_FIRST` 2, `COPY_ENGINES` 4, `COPY_STRIDE` 0x80 |
| In a device's third row: its runlist's registers, and its place there | bits 0x3fffc00, in place; bits 3 | `hw/hw_top_ga10b.h:97` to `:99` | `E` | `DEVICE_RUNLIST_MASK` 0x3fffc00, `DEVICE_PLACE_MASK` 3 |
| Runlists that we have registers for | 4 from 0xc00000 on, one every 0x400. Seen from the table and from `E`; the number for the doorbell does not follow the place | `hw/hw_top_ga10b.h:98` | both | `RUNLISTS` 4, `RUNLIST_STRIDE` 0x400 |

**Two graphics engines.** Our board's device table (2026-12-29) has two devices of type 0: number 0 with reset 12 and runlist 0xc00000, number 1 with reset 1 and runlist 0xc00c00. Only number 0 is used, as step 3 has always done, and there must be exactly one.

**Engines and what may be left over**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Engine enables, the register of `ENGINES_ON` | 0x600, 32 bits. The copy engines' bits off, then on, each read back whole; the graphics bit stays. 0x1000 after step 3 on our board. Limit, ours: 100 times 100 µs, NVIDIA 500 µs. No time is asked for between the two: NVIDIA's driver for this chip writes, reads until the value is there, and writes the next. The 500 µs that it holds a copy engine in reset are for older chips only (`hal/mc/mc_gm20b_fusa.c:247`) | `hal/mc/mc_ga10b_fusa.c:72`, `:181`; `common/ce/ce.c:34`; `common/mc/mc.c:71` | both | `ENGINES_SWITCH` 0x600, `ENGINES_BITS` 32, `ENGINES_ROUNDS` 100 |
| Parts of the copy engines. Each needs room in the method buffer | 0x104028, one bit for each. Up to 9 fit into 4 pages: 135 × (13 × 9 + 2) bytes | `hw/hw_ce_ga10b.h:92`; `hal/ce/ce_ga10b_fusa.c:249`; `hal/fifo/tsg_gv11b_fusa.c:112` to `:134` |  | `COPY_PARTS` 0x104028, `COPY_PARTS_MOST` 9 |
| Copy engine options: writes in order without waiting for another | 0x104414 + 0x80 i, the value 8, so bit 3. Set only if it is not | `hw/hw_ce_ga10b.h:93` to `:95` |  | `COPY_OPTIONS` 0x104414, `COPY_BARRIERS` 8 |
| Memory fault, state: to clear | 0x100e60, the register of `FAULT_STATE`. The bits 0x800000ff are written back: a recorded fault, and eight kinds of dropped ones, which NVIDIA reports, too, before the recorded one | `hw/hw_fb_ga10b.h:249` to `:270`; `hal/fb/fb_mmu_fault_gv11b_fusa.c:486` to `:503` | `S` | `FAULT_CLEAR` 0x100e60, `FAULTS_CLEARABLE` 0x800000ff |
| The same: errors of the fault buffers, which we do not have | bits 0x1fc00 | `hw/hw_fb_ga10b.h:258` to `:266` |  | `FAULT_BUFFER_ERRORS` 0x1fc00 |
| A fault's kind | of 0x100e5c the bits 0x1f | `hw/hw_fb_ga10b.h:240`; `hal/mm/mmu_fault/mmu_fault_gv11b_fusa.c:64` to `:80` |  | `FAULT_KIND_MASK` 0x1f |

**Runlist**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Configuration, only looked at: subchannel 4 is for a copy engine | 0xc00000, bit 10 | `runlist.ref:22` to `:35` |  | `RUNLIST_CONFIG` 0xc00000, `SUBCHANNEL_4_BIT` 10 |
| Its channel table: how many channels, and where | 0xc00004: bits 0xf must say 11, 2048 channels; the rest is the address in place | `hw/hw_runlist_ga10b.h:62` to `:65` | `E` | `RUNLIST_CHANNELS` 0xc00004, `CHANNELS_MASK` 0xf, `CHANNELS_2048` 11 |
| Its number for the doorbell | 0xc00008, from bit 16 on. Ours: below 0x80 | `hw/hw_runlist_ga10b.h:66`, `:67` | `E` | `RUNLIST_DOORBELL` 0xc00008, `DOORBELL_SHIFT` 16, `DOORBELL_END` 0x80 |
| Its two PBDMAs. The first is ours: the runlist's entry asks for it | 0xc00010 and 0xc00014: bit 31 valid, bits 0xff its number, bits 0x3fffc00 its address in place | `hw/hw_runlist_ga10b.h:70` to `:76` | `E` | `RUNLIST_PBDMA` 0xc00010, `RUNLIST_PBDMA_2` 0xc00014, `PBDMA_VALID_BIT` 31, `PBDMA_NUMBER_MASK` 0xff, `PBDMA_ADDRESS_MASK` 0x3fffc00 |
| How often the chip writes a channel's page back | 0xc00028 := 0x64, 100 µs | `hw/hw_runlist_ga10b.h:77` to `:79` | both | `RUNLIST_WRITE_BACK` 0xc00028, `WRITE_BACK_100_US` 0x64 |
| What the doorbell may do | 0xc00300, set the bits 0x800007ff | `hw/hw_runlist_ga10b.h:161` to `:164`; `hal/fifo/usermode_ga10b_fusa.c:89` | both. `E`: without it the doorbell does nothing | `RUNLIST_PERMIT` 0xc00300, `RUNLIST_PERMIT_ALL` 0x800007ff |
| Submit: address low and high, then the number of entries | 0xc00080 with 3 for memory beside the CPU's caches, 0xc00084, 0xc00088 | `hw/hw_runlist_ga10b.h:138` to `:149`; `hal/fifo/runlist_fifo_ga10b_fusa.c:53` | both | `RUNLIST_LOW` 0xc00080, `RUNLIST_IN_MEMORY` 3, `RUNLIST_HIGH` 0xc00084, `RUNLIST_SUBMIT` 0xc00088 |
| Submit, not done yet | 0xc0008c, bit 15. Limit, ours, 500 ms; NVIDIA 3000 | `hw/hw_runlist_ga10b.h:150`, `:151` | both | `RUNLIST_SUBMITTED` 0xc0008c, `SUBMIT_PENDING_BIT` 15, `SUBMIT_MS` 500 |
| Off | 0xc00094, 1 | `hw/hw_runlist_ga10b.h:152` to `:154` |  | `RUNLIST_OFF` 0xc00094, `RUNLIST_IS_OFF` 1 |
| Take a group off, or all of the runlist | 0xc00098 := 0x1000001, our group 1, after a pass; := 0, all, after a failure. Limit, ours, 200 ms for each part | `hw/hw_runlist_ga10b.h:155` to `:160`; `hal/fifo/preempt_gv11b_fusa.c:64` to `:361` |  | `RUNLIST_PREEMPT` 0xc00098, `PREEMPT_GROUP` 0x1000001, `PREEMPT_ALL` 0, `PREEMPT_MS` 200 |
| Events; those that mean an error | 0xc00100. The bits 0x51007: 0 to 2 a switch took too long, 12 a bad group, 16 and 18 events of the first PBDMA, which is ours. The bits 0xa0000, 17 and 19, are events of the second one, and only a note. 16 to 19 cannot be written: they follow the PBDMAs' own registers. The others tell "idle" and "taken off" | `hw/hw_runlist_ga10b.h:174` to `:182` | `runlist.ref:167` to `:230` | `RUNLIST_EVENTS` 0xc00100, `RUNLIST_ERRORS` 0x51007, `RUNLIST_SECOND_PBDMA` 0xa0000, `RUNLIST_BAD_GROUP_BIT` 12 |
| State: the list could not be fetched | 0xc00108, bit 13. Printed, and a note after a pass | `runlist.ref:374` |  | `RUNLIST_STATE` 0xc00108, `RUNLIST_REFUSED_BIT` 13 |
| State of its engine: which group, which state, which comes next | 0xc00200: bits 0xfff, from bit 13 on 7, from bit 16 on; bit 30 it had a fault. `PBDMA_SCHEDULE` has the same fields | `hw/hw_runlist_ga10b.h:80` to `:93`; `hw/hw_pbdma_ga10b.h:227` to `:235` |  | `ENGINE_STATUS` 0xc00200, `GROUP_MASK` 0xfff, `STATE_SHIFT` 13, `STATE_MASK` 7, `NEXT_GROUP_SHIFT` 16, `ENGINE_FAULTED_BIT` 30 |
| The states | 0 empty, 1 has a group, 5 saves it, 6 loads the next, 7 switches. In 7 an engine may not have begun to save. Any other counts as "not gone" | `hw/hw_runlist_ga10b.h:84` to `:87`; `hal/fifo/preempt_gv11b_fusa.c:64` to `:361` |  | `STATE_EMPTY` 0, `STATE_LOADED` 1, `STATE_SAVING` 5, `STATE_LOADING` 6, `STATE_SWITCHING` 7 |
| Only printed: clock gating, bad group, second status, instance block, limit for a switch and the late one | 0xc00050, 0xc00054, 0xc00174, 0xc00204, 0xc00210, 0xc00214, 0xc00220, 0xc00224 | `hal/power_features/cg/ga10b_gating_reglist.c:239`; `hw/hw_runlist_ga10b.h:94`, `:183`, `:198`, `:213` | `runlist.ref:569`, `:610`, `:620` | `RUNLIST_GATING` 0xc00050, `RUNLIST_GATING_2` 0xc00054, `RUNLIST_BAD_GROUP` 0xc00174, `ENGINE_STATUS_1` 0xc00204, `ENGINE_INSTANCE_LOW` 0xc00210, `ENGINE_INSTANCE_HIGH` 0xc00214, `RUNLIST_LIMIT` 0xc00220, `RUNLIST_LIMIT_INFO` 0xc00224 |

**Channel and doorbell**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Our channel in the runlist's table; tables that we have registers for | 0xc20004: channel 1, 4 bytes for each. The chip says itself where a runlist's table is. No source says which places there are. Accepted, ours: 64 places from 0xc20000 on, one every 0x2000 bytes, which is the size of a table for 2048 channels, but not the one of the graphics engine's runlist. A place after the first 4 is told | `hw/hw_runlist_ga10b.h:100`, `:101` | `E` | `CHANNEL_1` 0xc20004, `CHANNEL_BYTES` 4, `CHANNEL_TABLES` 64, `CHANNEL_TABLE_BYTES` 0x2000 |
| How long a status may lag that the chip works out itself: that a channel is busy or on its engine, and the bits 16 to 19 of the runlist's events | ours: 10 times 100 µs. NVIDIA reads them without a look at how they got there | none | `runlist.ref:85` to `:125`, `:213` to `:230`: these fields can only be read | `STATUS_ROUNDS` 10 |
| Read there: enabled; in use | 2; 0xca: enabled, busy, on a PBDMA, on an engine | `hw/hw_runlist_ga10b.h:102` to `:115` |  | `CHANNEL_ENABLED` 2, `CHANNEL_IN_USE` 0xca |
| Read there: its PBDMA had a fault, its engine had one | 0x10, 0x20. The first has no name for reading in NVIDIA's driver | `hw/hw_runlist_ga10b.h:108`, `:135` | `runlist.ref:662` to `:742` | `CHANNEL_PBDMA_FAULTED` 0x10, `CHANNEL_ENGINE_FAULTED` 0x20 |
| Written there: enable, disable, forget the two faults, clear all | 2, 3, 0x11, 0x21, 0xffffffff | `hw/hw_runlist_ga10b.h:131` to `:137`; `hal/fifo/channel_ga10b_fusa.c:59` to `:131` | both | `CHANNEL_ENABLE` 2, `CHANNEL_DISABLE` 3, `CHANNEL_FORGET_PBDMA_FAULT` 0x11, `CHANNEL_FORGET_ENGINE_FAULT` 0x21, `CHANNEL_CLEAR` 0xffffffff |
| Doorbell | 0xbb0090, which is 0xb80000 + 0x30090, := the channel and the runlist's number above bit 16 | `hw/hw_func_ga10b.h:62`, `:63`; `hal/fifo/usermode_tu104.c:58` | both | `DOORBELL` 0xbb0090 |
| Limits, ours: each of the two marks | 1000 ms, looked for every 100 µs |  |  | `MARK_MS` 1000 |

**PBDMA**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Registers for | 6, one every 0x800 | `hw/hw_pbdma_ga10b.h:141`, `:65` | both | `PBDMAS` 6, `PBDMA_STRIDE` 0x800 |
| Events. Any bit is an error. Written back to clear | 0x40108 and 0x40148. Bit 24 of the first comes from an engine's reset, so they are cleared after it | `hw/hw_pbdma_ga10b.h:139` to `:159` | `E` saw bit 24 with the engine in reset; `pbdma.ref:2724` to `:3188` | `PBDMA_EVENTS_0` 0x40108, `PBDMA_EVENTS_1` 0x40148 |
| Its state | 0x4015c | `hw/hw_pbdma_ga10b.h:227` |  | `PBDMA_SCHEDULE` 0x4015c |
| "Context not valid" keeps a channel from leaving. If a method waits for subchannel 4 and there is none: throw the methods away | bit 31 of the second events. 0x400c0, 0x400c8, 0x400d0, 0x400d8: from bit 16 on 7 is the subchannel; bit 31 clear, so with 0x7fffffff, throws it away. Only after a failure | `pbdma.ref:3130` to `:3170`; `hw/hw_pbdma_ga10b.h:105` to `:117`, `:159` |  | `CONTEXT_NOT_VALID_BIT` 31, `PBDMA_METHOD_0` 0x400c0, `PBDMA_METHOD_1` 0x400c8, `PBDMA_METHOD_2` 0x400d0, `PBDMA_METHOD_3` 0x400d8, `METHOD_SUBCHANNEL_SHIFT` 16, `METHOD_SUBCHANNEL_MASK` 7, `METHOD_NOT_VALID` 0x7fffffff |
| Else say that there are contexts | 0x400ac, the bits 0x30000. The same word is in the instance block | same; `hw/hw_pbdma_ga10b.h:218` to `:222` | both | `PBDMA_TARGET` 0x400ac, `CONTEXTS_VALID` 0x30000 |
| Only printed: ring, put, get, fetched; commands, get and put; header; first word; configuration; channel; signature | 0x40048, 0x4004c, 0x40000, 0x40014, 0x40050; 0x40018, 0x4001c, 0x4005c, 0x40060; 0x40084; 0x400c4; 0x400f4; 0x400fc; 0x40010 | `hw/hw_pbdma_ga10b.h:64` to `:87`, `:128`, `:131`, `:223` | `pbdma.ref:1147` | `PBDMA_RING_LOW` 0x40048, `PBDMA_RING_HIGH` 0x4004c, `PBDMA_PUT` 0x40000, `PBDMA_GET` 0x40014, `PBDMA_FETCHED` 0x40050, `PBDMA_COMMANDS_GET` 0x40018, `PBDMA_COMMANDS_GET_HIGH` 0x4001c, `PBDMA_COMMANDS_PUT` 0x4005c, `PBDMA_COMMANDS_PUT_HIGH` 0x40060, `PBDMA_HEADER` 0x40084, `PBDMA_DATA_0` 0x400c4, `PBDMA_CONFIG` 0x400f4, `PBDMA_CHANNEL` 0x400fc, `PBDMA_SIGNATURE` 0x40010 |

**Copy engine**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Which copy engine each of the 6 parts works for. Only in the report when mark A came and mark B did not. NVIDIA's driver for this chip has no such register, so it may not answer | 0x104100, 4 bytes for each: a number, 0xf for none | none | `ce.ref:29` to `:38` | `COPY_MAP` 0x104100, `COPY_MAPS` 6, `REGISTER_BYTES` 4 |
| Only printed, and none ends the step without an answer: status, bit 0 busy; bound, events, launch error. The last is a note after a pass | 0x104400, 0x104404, 0x104410, 0x104418 with the number in the bits 0xf | `hw/hw_ce_ga10b.h:74` to `:88`, `:104` to `:113` | `ce.ref:107`, `:149` to `:177`, `:204` to `:219` | `COPY_STATUS` 0x104400, `COPY_BOUND` 0x104404, `COPY_EVENTS` 0x104410, `COPY_ERROR` 0x104418, `COPY_ERROR_MASK` 0xf |
| Hold still, after a failure: asked for, and done | 0x10441c, 0x100 is set and the rest kept; 0x200. Limit, ours: 100 times 100 µs | `hw/hw_ce_ga10b.h:121` to `:124`; `hal/ce/ce_gv11b_fusa.c:160` to `:166` | `ce.ref:220` to `:227` | `COPY_CONTROL` 0x10441c, `COPY_HOLD` 0x100, `COPY_HOLDS` 0x200, `HOLD_ROUNDS` 100 |
| What the bits and numbers of the events and errors mean | the tables of `copy_report.rs`, in decimal | the lines named above; `runlist.ref:167` to `:230`, `pbdma.ref:2724` to `:3188` | `ce.ref:149` to `:219` | None: text for the report; nothing is decided by it |

**BAR2 and the memory unit**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| State of the memory unit, the register of `MMU_CONTROL` | 0x100c80. With `MMU_ROOM` and `MMU_DONE` of step 5. 0x2018001 on our board after step 5 | `hal/fb/fb_gm20b_fusa.c:76` to `:154` | `E` | `MMU_STATE` 0x100c80 |
| BAR2's instance block: virtual, beside the CPU's caches | 0x1714 := address >> 12 with 0xb0000000 | `hw/hw_bus_ga10b.h:74` to `:81`; `hal/bus/bus_gp10b_fusa.c:33` | `E` | `BAR2_BLOCK` 0x1714, `BAR2_FORM` 0xb0000000 |
| Still working on it | 0x1710, bits 0xc. Limit, ours: 10 ms; NVIDIA 5 ms | `hw/hw_bus_ga10b.h:82` to `:86` | `E` | `BAR_STATE` 0x1710, `BAR2_BUSY` 0xc, `BAR2_MS` 10 |

## Channel structures, step 6

In memory, made by `channel.rs`, `instance.rs` and `commands.rs`. `both`, `E` and `S` as above.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Our channel, and our group | 1 and 1, so that 0 stays "nothing" |  | `S` 1, `E` 0 | `CHANNEL_NUMBER` 1 |
| Instance block, word 4: signature | at 0x10, 0xc76f, the class of the channel | `hw/hw_ram_ga10b.h:118`; `include/nvgpu/class.h:103`; `hal/fifo/ramfc_ga10b_fusa.c` | `E` ran with it | `HOST_SIGNATURE_AT` 0x10, `HOST_SIGNATURE` 0xc76f |
| Word 12: how long to try for a semaphore | at 0x30, 0x102 | `hw/hw_ram_ga10b.h:123`; `hw/hw_pbdma_ga10b.h:121`, `:122` | `S` | `HOST_ACQUIRE_AT` 0x30, `HOST_ACQUIRE` 0x102 |
| Words 18, 19: the ring's place, and its size as a power of 2 | at 0x48; from bit 16 of the next word on. 2 to the power of 9 is 512 entries, one page | `hw/hw_ram_ga10b.h:129`, `:130`; `hw/hw_pbdma_ga10b.h:66` to `:71` | both | `HOST_RING_AT` 0x48, `HOST_RING_SIZE_SHIFT` 16, `RING_ENTRIES_LOG2` 9 |
| Word 33: header | at 0x84, 0x20400000 | `hw/hw_ram_ga10b.h:133`; `hw/hw_pbdma_ga10b.h:88` to `:92` | both | `HOST_HEADER_AT` 0x84, `HOST_HEADER` 0x20400000 |
| Word 37: subdevice | at 0x94, 0x30000001 | `hw/hw_ram_ga10b.h:135`; `hw/hw_pbdma_ga10b.h:102` to `:104` | both | `HOST_DEVICE_AT` 0x94, `HOST_DEVICE` 0x30000001 |
| Word 43: target, `CONTEXTS_VALID` and engine 0 of the runlist | at 0xac | `hw/hw_ram_ga10b.h:136`; `hw/hw_pbdma_ga10b.h:220` to `:222` | both | `HOST_TARGET_AT` 0xac |
| Word 61: write the channel's page back. **Not** privileged, which would be 256 more | at 0xf4, 0x1000 | `hw/hw_ram_ga10b.h:138`; `hw/hw_pbdma_ga10b.h:133`, `:135` | `S`. `E` is privileged | `HOST_CONFIG_AT` 0xf4, `HOST_CONFIG` 0x1000 |
| Word 57: 32 would let the copy engine use addresses of memory | 0 | `hw/hw_ram_ga10b.h:137`; `hw/hw_pbdma_ga10b.h:138` | `S`. `E` has 32 | None: never set, and the walker refuses it |
| Word 62: where events go | at 0xf8, 0x80000000 | `hw/hw_ram_ga10b.h:140`; `hal/fifo/ramfc_ga10b_fusa.c` | both, with vector 0 | `HOST_EVENTS_AT` 0xf8, `HOST_EVENTS` 0x80000000 |
| Word 63: the channel's number | at 0xfc, from bit 16 on | `hw/hw_ram_ga10b.h:139`; `hw/hw_pbdma_ga10b.h:225`, `:226` | both | `HOST_CHANNEL_AT` 0xfc, `HOST_CHANNEL_SHIFT` 16 |
| Words 136, 137: the method buffer, as BAR2 sees it | at 0x220. 4 pages at 0x200000, a place of our choice | `hw/hw_ram_ga10b.h:90`, `:91`; `hal/fifo/tsg_gv11b_fusa.c:112` to `:134` | `E`. `ram.ref:267`: for the methods of an engine that had a fault. Its first word counts them (`tsg_gv11b_fusa.c:76`) | `METHOD_BUFFER_AT` 0x220, `METHOD_BUFFER_PAGES` 4, `METHOD_BUFFER_PLACE` 0x200000 |
| Words 128 to 422: the page tables | as in step 5 | above | both | None: shared with step 5, `instance.rs` |
| The channel's own page (USERD): 512 bytes. Word 35, how far the ring is filled, is ours; word 34 and the rest are the chip's | bytes 140 and 136 | `hw/hw_ram_ga10b.h:141` to `:150` | `ram.ref:535` to `:600` | None: `channel_walk.rs` alone writes and reads it, in decimal |
| Runlist: a group with one channel, 2 entries of 16 bytes | 0x80030001, then 1 channel, group 1 | `hw/hw_ram_ga10b.h:151` to `:153`, `:168` to `:172`; `hal/fifo/runlist_ram_gv11b_fusa.c:46` to `:114` | both | `RUNLIST_GROUP` 0x80030001, `RUNLIST_ENTRIES` 2 |
| Its channel: added to the address of the page and of the instance block | 0xf0, both beside the CPU's caches; 1, the channel's number | `hw/hw_ram_ga10b.h:154` to `:166` | both | `RUNLIST_USERD_FORM` 0xf0, `RUNLIST_CHANNEL_FORM` 1 |
| An entry of the ring | the address of commands; in the second word how many, from bit 10 on | `hw/hw_pbdma_ga10b.h:62`, `:63` | both | `RING_WORDS_SHIFT` 10 |
| Where the GPU sees ring, commands, marks, source and target, ours | 0x400000, 0x410000, 0x420000, 0x440000, 0x480000. 5 pages of tables are enough |  |  | `RING_PLACE` 0x400000, `COMMANDS_PLACE` 0x410000, `MARKS_PLACE` 0x420000, `SOURCE_PLACE` 0x440000, `TARGET_PLACE` 0x480000, `CHANNEL_TABLE_PAGES` 5 |
| What is copied, ours; where mark B and the second list of commands are | 0x10000 bytes with as much before and behind; at 0x40, another line of the caches; at 0x100 |  |  | `COPY_BYTES` 0x10000, `MARK_B_AT` 0x40, `COMMANDS_B_AT` 0x100 |
| Guards of the high memory, ours | 64 KiB on each side | design decision 9 |  | `HIGH_GUARD_KIB` 64 |
| A command: methods in a row; how many; subchannel | 0x20000000, from bit 16 on, from bit 13 on. 4 is for copy engines | `common/ce/ce_app.c:252` to `:335`; `pbdma.ref:1042` to `:1110` | both | `COMMAND_IN_A_ROW` 0x20000000, `COMMAND_COUNT_SHIFT` 16, `COMMAND_SUBCHANNEL_SHIFT` 13, `COPY_SUBCHANNEL` 4 |
| The host's semaphore: address, number and release | methods 0x5c to 0x6c. Release 1; with 0x100001 only when the engine is idle and has written all | `hal/sync/sema_cmdbuf_gv11b.c:41` to `:99`; `pbdma.ref:3849` | `S` | `METHOD_MARK` 0x5c, `MARK_NOW` 1, `MARK_WHEN_IDLE` 0x100001 |
| Class of the copy engine | method 0 with 0xc7b5 | `include/nvgpu/class.h:99`; `common/ce/ce_app.c:350` | `E` | `METHOD_CLASS` 0, `COPY_CLASS` 0xc7b5 |
| Source; target, distances of lines, bytes and lines | methods 0x400 and 0x408 on | `common/ce/ce_app.c:252` to `:335` | `E` | `METHOD_SOURCE` 0x400, `METHOD_TARGET` 0x408 |
| Launch, form 1: NVIDIA's 0x3185 without its two bits for addresses of memory | method 0x300 with 0x185 | `common/ce/ce_app.c:252` to `:335`. What the bits mean is a conclusion from their use | not seen on any board without these bits | `METHOD_LAUNCH` 0x300, `LAUNCH_HOST_MARK` 0x185 |
| Launch, form 2: EwokOS's, with the engine's own semaphore | 0x18e; methods 0x240 to 0x248 address, high half first, and number | `ewokos` only | `E` ran it, on a privileged channel | `LAUNCH_OWN_MARK` 0x18e, `METHOD_COPY_MARK` 0x240 |

## GPU registers, the probe after step 6

Checked on 2026-12-29 against the cited lines. Only read, once each, after step 6 has passed and was watched, and only if `\gpu\probe.txt` asks for it: which of them answer on our board? Step 7 needs them. A row here says what the register is called, not that it answers or what its value means.

**No side effect of a read is known for any of them.** NVIDIA's driver reads all but three itself, in its error handlers, its dumps or its setup, and clears an error only by a write (`hal/gr/intr/gr_intr_gm20b_fusa.c:121` to `:257`, `hal/gr/intr/gr_intr_gv11b_fusa.c:1852` to `:1884`). None is a data port that counts on. The three are the enables 0x40013c, 0x400130 and 0x400138, which it only writes. 0x409614 and 0x41a614 it reads only to let a write arrive (`hal/gr/init/gr_init_ga10b_fusa.c:47` to `:76`), so they stand last. This is no proof: no document says so in words.

Never read, since they do not answer: 0x10a168, 0x10a16c, 0x409168, 0x40916c, 0x41a168, 0x41a16c, and 0x110600 to 0x110610.

The registers of the graphics engine's runlist, its PBDMA and channel 1 that the probe also reads have their rows under step 6.

**Chip**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Number of GPCs | 0x22430 | `hw/hw_top_ga10b.h:62` |  | `GPCS_THERE` 0x22430 |
| TPCs in a GPC | 0x22434 | `hw/hw_top_ga10b.h:64` |  | `TPCS_THERE` 0x22434 |
| Memory unit debug control | 0x100cc4 | `hw/hw_fb_ga10b.h:99` |  | `MMU_DEBUG` 0x100cc4 |

**Needed before the first write of step 7**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Front end power mode | 0x404170 | `hw/hw_gr_ga10b.h:1046` |  | `FE_POWER_MODE` 0x404170 |
| Graphics debug 2 | 0x400088 | `hw/hw_gr_ga10b.h:1092` |  | `GR_DEBUG_2` 0x400088 |
| Graphics debug 0 | 0x400080 | `hw/hw_gr_ga10b.h:1089` |  | `GR_DEBUG_0` 0x400080 |
| PD distribution | 0x4064c0 | `hw/hw_gr_ga10b.h:609` |  | `PD_DISTRIBUTION` 0x4064c0 |
| PE, attributes | 0x41980c | `hw/hw_gr_ga10b.h:853` |  | `PE_VAF` 0x41980c |
| PES, VSC | 0x41be08 | `hw/hw_gr_ga10b.h:998` |  | `PES_VSC` 0x41be08 |
| SM texture and memory control | 0x419bd8 | `hw/hw_gr_ga10b.h:1080` |  | `SM_TEXIO` 0x419bd8 |
| SM dispatch control | 0x419ba4 | `hw/hw_gr_ga10b.h:1084` |  | `SM_DISPATCH` 0x419ba4 |
| MPC debug | 0x419c04 | `hw/hw_gr_ga10b.h:855` |  | `MPC_DEBUG` 0x419c04 |
| SM warp errors, reported ones | 0x504728 | `hw/hw_gr_ga10b.h:867` |  | `WARP_ERRORS_ON` 0x504728 |
| SM global errors, reported ones | 0x50472c | `hw/hw_gr_ga10b.h:425` |  | `SM_ERRORS_ON` 0x50472c |

**Error words**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Graphics exceptions | 0x400108 | `hw/hw_gr_ga10b.h:94` |  | `GR_EXCEPTIONS` 0x400108 |
| Front end error | 0x404000 | `hw/hw_gr_ga10b.h:414` |  | `FE_ERROR` 0x404000 |
| SKED error | 0x407020 | `hw/hw_gr_ga10b.h:671` |  | `SKED_ERROR` 0x407020 |
| GPC exceptions | 0x502c90 | `hw/hw_gr_ga10b.h:148` |  | `GPC_EXCEPTIONS` 0x502c90 |
| TPC exceptions | 0x504508, one every 0x800 for 4 TPCs | `hw/hw_gr_ga10b.h:150` |  | `TPC_EXCEPTIONS` 0x504508 |
| SM warp error | 0x504730, 0x5047b0, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:974` |  | `WARP_ERROR_0` 0x504730, `WARP_ERROR_1` 0x5047b0 |
| SM global error | 0x504734, 0x5047b4, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:437` |  | `SM_ERROR_0` 0x504734, `SM_ERROR_1` 0x5047b4 |

**Report, graphics engine**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Graphics status 1 | 0x400604 | `hw/hw_gr_ga10b.h:141` |  | `GR_STATUS_1` 0x400604 |
| Graphics engine status word | 0x40060c | `hw/hw_gr_ga10b.h:147` |  | `GR_ENGINE_STATUS` 0x40060c |
| Graphics activity 0 | 0x400380 | `hw/hw_gr_ga10b.h:152` |  | `GR_ACTIVITY_0` 0x400380 |
| Graphics activity 1 | 0x400384 | `hw/hw_gr_ga10b.h:153` |  | `GR_ACTIVITY_1` 0x400384 |
| Graphics activity 4 | 0x400390 | `hw/hw_gr_ga10b.h:155` |  | `GR_ACTIVITY_4` 0x400390 |
| Class error | 0x400110 | `hw/hw_gr_ga10b.h:78` |  | `GR_CLASS_ERROR` 0x400110 |
| Graphics exceptions 1 | 0x400118 | `hw/hw_gr_ga10b.h:105` |  | `GR_EXCEPTIONS_1` 0x400118 |
| FECS interrupts | 0x400144 | `hw/hw_gr_ga10b.h:77` |  | `GR_FECS_INTERRUPTS` 0x400144 |
| Graphics interrupts, enabled | 0x40013c | `hw/hw_gr_ga10b.h:80` |  | `GR_INTERRUPTS_ON` 0x40013c |
| Graphics exceptions 1, enabled | 0x400130 | `hw/hw_gr_ga10b.h:117` |  | `GR_EXCEPTIONS_1_ON` 0x400130 |
| Graphics exceptions, enabled | 0x400138 | `hw/hw_gr_ga10b.h:106` |  | `GR_EXCEPTIONS_ON` 0x400138 |
| Trapped method | 0x400704 | `hw/hw_gr_ga10b.h:124` |  | `TRAPPED_ADDRESS` 0x400704 |
| Trapped data, low | 0x400708 | `hw/hw_gr_ga10b.h:130` |  | `TRAPPED_LOW` 0x400708 |
| Trapped data, high | 0x40070c | `hw/hw_gr_ga10b.h:131` |  | `TRAPPED_HIGH` 0x40070c |
| Trapped data, macro | 0x400710 | `hw/hw_gr_ga10b.h:132` |  | `TRAPPED_MACRO` 0x400710 |
| Front end error, more | 0x4041b0 | `hw/hw_gr_ga10b.h:417` |  | `FE_ERROR_INFO` 0x4041b0 |
| Front end, waiting for idle | 0x404194 | `hw/hw_gr_ga10b.h:180` |  | `FE_IDLE_INFO` 0x404194 |
| Macro engine error | 0x404490 | `hw/hw_gr_ga10b.h:463` |  | `MACRO_ERROR` 0x404490 |
| Macro engine error, more | 0x404494 | `hw/hw_gr_ga10b.h:466` |  | `MACRO_ERROR_INFO` 0x404494 |
| MEMFMT error | 0x404600 | `hw/hw_gr_ga10b.h:467` |  | `MEMFMT_ERROR` 0x404600 |
| DS error | 0x405840 | `hw/hw_gr_ga10b.h:632` |  | `DS_ERROR` 0x405840 |
| SSYNC error | 0x405a14 | `hw/hw_gr_ga10b.h:673` |  | `SSYNC_ERROR` 0x405a14 |
| PD error | 0x406018 | `hw/hw_gr_ga10b.h:595` |  | `PD_ERROR` 0x406018 |
| SKED activity | 0x407054 | `hw/hw_gr_ga10b.h:166` |  | `SKED_ACTIVITY` 0x407054 |
| SCC error | 0x408030 | `hw/hw_gr_ga10b.h:668` |  | `SCC_ERROR` 0x408030 |

**Report, GPC**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| GPC memory unit error | 0x501424 | `hw/hw_gr_ga10b.h:1222` |  | `GPC_MMU_ERROR` 0x501424 |
| GPC activity 0 | 0x502c80 | `hw/hw_gr_ga10b.h:167` |  | `GPC_ACTIVITY_0` 0x502c80 |
| GPC activity 1 | 0x502c84 | `hw/hw_gr_ga10b.h:168` |  | `GPC_ACTIVITY_1` 0x502c84 |
| GPC activity 2 | 0x502c88 | `hw/hw_gr_ga10b.h:169` |  | `GPC_ACTIVITY_2` 0x502c88 |
| GPC activity 3 | 0x502c8c | `hw/hw_gr_ga10b.h:170` |  | `GPC_ACTIVITY_3` 0x502c8c |
| GPCCS error | 0x502c98 | `hw/hw_gr_ga10b.h:406` |  | `GPCCS_ERROR` 0x502c98 |
| GPC activity 4 | 0x502c9c | `hw/hw_gr_ga10b.h:171` |  | `GPC_ACTIVITY_4` 0x502c9c |
| TPC activity | 0x504500, one every 0x800 for 4 TPCs | `hw/hw_gr_ga10b.h:172` |  | `TPC_ACTIVITY` 0x504500 |

**Report, SM**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| SM debugger status | 0x504700, 0x504780, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:971` |  | `SM_STATUS_0` 0x504700, `SM_STATUS_1` 0x504780 |
| SM valid warps, low | 0x504708, 0x504788, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:962` |  | `WARPS_VALID_0_0` 0x504708, `WARPS_VALID_0_1` 0x504788 |
| SM valid warps, high | 0x50470c, 0x50478c, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:963` |  | `WARPS_VALID_1_0` 0x50470c, `WARPS_VALID_1_1` 0x50478c |
| SM warp error, address low | 0x504738, 0x5047b8, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:996` |  | `WARP_ERROR_LOW_0` 0x504738, `WARP_ERROR_LOW_1` 0x5047b8 |
| SM warp error, address high | 0x50473c, 0x5047bc, one every 0x800 for 4 TPCs, two SMs 0x80 apart | `hw/hw_gr_ga10b.h:997` |  | `WARP_ERROR_HIGH_0` 0x50473c, `WARP_ERROR_HIGH_1` 0x5047bc |

**Doubtful, so read last**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| SM level 1 tags, control | 0x5043f0 | `hw/hw_gr_ga10b.h:1265` |  | `SM_L1_TAGS` 0x5043f0 |
| FECS context switch reset | 0x409614 | `hw/hw_gr_ga10b.h:558` |  | `FECS_CONTEXT_RESET` 0x409614 |
| GPCCS context switch reset | 0x41a614 | `hw/hw_gr_ga10b.h:563` |  | `GPCCS_CONTEXT_RESET` 0x41a614 |

## GPU registers, steps 7 to 8

Known now, each to be checked again when the code for its step is written. The rest of a step's registers get their rows then; this is part of each step's tasks.

| Constant | Value | Primary | Step |
|---|---|---|---|
| Graphics engine interrupts, exceptions | 0x400100, 0x400108 | `hw/hw_gr_ga10b.h:66`, `:94` | 7 |
| Shader fault and its address | 0x504730, 0x504738 | `hw/hw_gr_ga10b.h:974`, `:996` | 8 |
| Launch: descriptor address, start | 0x02b4, 0x02c0 | `clc7c0.h:441`, `:456` | 8 |
| Wait for idle, invalidate caches, report | 0x0110, 0x021c, 0x0168 | `clc7c0.h:52`, `:299`, `:121` | 8 |

## First context, step 7

The parts that need no register access. Checked on 2026-12-29 against the cited lines. `gi`x.c means `hal/gr/init/gr_init_`x.c, `oc` is `common/gr/obj_ctx.c`, `cl` is `classes/compute/clc7c0.h` of `open-gpu-doc`. "Both" are `ewokos` and `slm-os`, which ran compute on an Orin Nano; nobody has shown this combination, nor an Orin NX.

**Places and sizes, ours.** All in small pages, not kept in the GPU's own cache. Those from the header to the access map are `privileged`: FECS and the engine reach them, a kernel does not.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Pages: tables of the private set, tables of the channel (one more with step 8), commands, marks | 7, 8, 8, 4 | ours; a page of tables for each 2 MiB in use, and four |  | `PRIVATE_TABLE_PAGES` 7, `GRAPHICS_TABLE_PAGES` 8, `GRAPHICS_COMMANDS_PAGES` 8, `GRAPHICS_MARKS_PAGES` 4 |
| Header of the context; patches, one page each | 0x8000000, 0x8010000 | ours |  | `HEADER_PLACE` 0x08000000, `PATCHES_PLACE` 0x08010000 |
| Bundle buffer: 0x30 blocks of 256 bytes | 0x8020000, 3 pages | size: `hg:642`, `:643` | both | `BUNDLES_PLACE` 0x08020000, `BUNDLES_PAGES` 3 |
| Page pool: 0x200 blocks of 256 bytes | 0x8040000, 32 pages | size: `hg:651`, `:652` | both | `POOL_PLACE` 0x08040000, `POOL_PAGES` 32 |
| Image of the context, as many pages as FECS's answer needs; the largest that we take, as the next buffer follows | 0x8100000, 0x100000 bytes | ours. Our board said 0x7d500 in step 5 |  | `CONTEXT_IMAGE_PLACE` 0x08100000, `CONTEXT_IMAGE_MOST` 0x100000 |
| Attribute buffer: (0x800 + 0x800) x 32 x 8 bytes | 0x8200000, 256 pages | size: `gi`gv11b_fusa.c:692 | both | `ATTRIBUTES_PLACE` 0x08200000, `ATTRIBUTES_PAGES` 256 |
| RTV buffer: 0x800 blocks of 256 bytes | 0x8400000, 128 pages | size: `hg:660` | both | `TARGETS_PLACE` 0x08400000, `TARGETS_PAGES` 128 |
| Access map, one bit for each register, all 0: a program can change none | 0x8500000, 128 pages | size: `common/gr/gr.c`, 512 KiB | `ewokos` zero; `nvgpu`, `slm-os` 35 bits | `ACCESS_MAP_PLACE` 0x08500000, `ACCESS_MAP_PAGES` 128 |
| The windows for shared and for local memory, and their end. **Seen on boards only** | 0xfe000000, 0xff000000, 0x100000000 | `slm-os`: `ga10b_bringup.c:297`, `:298` | `ewokos` has them one word higher | `SHARED_WINDOW` 0xfe000000, `LOCAL_WINDOW` 0xff000000, `WINDOWS_END` 0x100000000 |

**Instance block, header and image.** `hc` is `hw/hw_ctxsw_prog_ga10b.h`.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Words 132 and 133: the header, bit 2 "virtual"; bit 3, how the state was saved, may be set by the engine | at 0x210, 4 | `hw/hw_ram_ga10b.h:82` to `:87`; `hal/fifo/ramin_gv11b_fusa.c` | both | `INSTANCE_CONTEXT_AT` 0x210, `INSTANCE_CONTEXT_FORM` 4 |
| Kind of header | at 0xc, 0x21 | `hc:66`, `:67`; `common/gr/subctx.c:131` to `:159` | `slm-os` | `HEADER_KIND_AT` 0xc, `HEADER_KIND` 0x21 |
| Address of the image: high half, low half | at 0x78, at 0x7c | `hc:111`, `:112` | `slm-os` | `IMAGE_HIGH_AT` 0x78, `IMAGE_LOW_AT` 0x7c |
| Patches: how many, only in the image; address, low half, then high at 0x18 | at 0x10, at 0x14 | `hc:68` to `:71` | `slm-os` | `PATCH_COUNT_AT` 0x10, `PATCH_PLACE_AT` 0x14 |
| Access map: use it; address, low half, then high at 0xa8 | at 0xa0, 2, at 0xa4 | `hc:162` to `:166` | both | `MAP_USE_AT` 0xa0, `MAP_USE` 2, `MAP_PLACE_AT` 0xa4 |
| Depth buffer (zcull): not kept; its address, low, high | at 0x1c, 1, at 0x20, at 0x60 | `hc:72` to `:74`, `:105`; `oc:877` | `ewokos` | `DEPTH_AT` 0x1c, `DEPTH_NOT_KEPT` 1, `DEPTH_LOW_AT` 0x20, `DEPTH_HIGH_AT` 0x60 |
| Performance counters: which, bits 2:0; address, low, high | at 0x28, 7, at 0x2c, at 0x94 | `hc:75`, `:76`, `:83`, `:106`; `common/gr/ctx.c:419`, `:420` | `slm-os` | `COUNTERS_AT` 0x28, `COUNTERS_MASK` 7, `COUNTERS_LOW_AT` 0x2c, `COUNTERS_HIGH_AT` 0x94 |
| Options: bit 3, "verif features", is cleared | at 0x3c, 8 | `hc:167`, `:168`; `common/gr/ctx.c:394` |  | `OPTIONS_AT` 0x3c, `OPTION_VERIFY` 8 |
| Counts of saves (WFI, CTA, GFXP, CILP, all) and of loads | at 0xd0, 0xd4, 0xd8, 0xdc, 0xf4, 0xf8 | `hc:84` to `:89` |  | `SAVES_IDLE_AT` 0xd0, `SAVES_BLOCK_AT` 0xd4, `SAVES_GRAPHICS_AT` 0xd8, `SAVES_INSTRUCTION_AT` 0xdc, `SAVES_AT` 0xf4, `LOADS_AT` 0xf8 |
| Magic values 1 to 5 of a saved image | at 0xfc 0x600dc0de, at 0x100 0xdeadce11, at 0x1fc 0xfaceb00c, at 0x200 0x0baff1ed, at 0x2fc 0xca5caded | `hc:95` to `:104` |  | `SAVED_1_AT` 0xfc, `SAVED_1` 0x600dc0de, `SAVED_2_AT` 0x100, `SAVED_2` 0xdeadce11, `SAVED_3_AT` 0x1fc, `SAVED_3` 0xfaceb00c, `SAVED_4_AT` 0x200, `SAVED_4` 0x0baff1ed, `SAVED_5_AT` 0x2fc, `SAVED_5` 0xca5caded |
| Bytes of the image's own header | 0x300 | `hc:62` |  | `IMAGE_HEAD_BYTES` 0x300 |

**The 34 writes that tell the engine its buffers.** `hg` is `hw/hw_gr_ga10b.h`. The same pairs are the patches. None has answered on our board, and none is read for a pass.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Page pool: address >> 8, blocks; the same for the GPCs | 0x40800c, 0x408010, 0x419004, 0x419008 | `hg:645`, `:648`, `:849`, `:851`; `gi`gp10b_fusa.c:155 | `slm-os` | `POOL_ADDRESS` 0x40800c, `POOL_SIZE` 0x408010, `POOL_ADDRESS_GPCS` 0x419004, `POOL_SIZE_GPCS` 0x419008 |
| Bundles: address >> 8, blocks; the same for the GPCs; limits of tokens and states | 0x408004, 0x408008, 0x418e24, 0x418e28, 0x4064c8 | `hg:637`, `:640`, `:789`, `:792`, `:615`; `gi`ga10b_fusa.c:198 | `slm-os` | `BUNDLES_ADDRESS` 0x408004, `BUNDLES_SIZE` 0x408008, `BUNDLES_ADDRESS_GPCS` 0x418e24, `BUNDLES_SIZE_GPCS` 0x418e28, `BUNDLES_LIMITS` 0x4064c8 |
| Attributes: address >> 12 for setup, PE, MPC (NVIDIA writes this one twice), TEX; size for TEX | 0x418810, 0x419848, 0x419c2c, 0x419e00, 0x419e04 | `hg:823`, `:858`, `:862`, `:751`, `:754`; `gi`gm20b_fusa.c:413, `gi`gv11b_fusa.c:714 | `slm-os` | `ATTRIBUTES_SETUP` 0x418810, `ATTRIBUTES_PE` 0x419848, `ATTRIBUTES_MPC` 0x419c2c, `ATTRIBUTES_TEX` 0x419e00, `ATTRIBUTES_TEX_SIZE` 0x419e04 |
| Shares of beta and alpha; limits of output and batches | 0x405830, 0x40585c, 0x4064c4 | `hg:628`, `:630`, `:611`; `gi`gp10b_fusa.c:191 | `slm-os` | `BETA_SHARE` 0x405830, `ALPHA_SHARE` 0x40585c, `OUTPUT_LIMITS` 0x4064c4 |
| For each PES, 0x200 apart: beta size, offset, steady size, alpha size, offset. For each PES, 4 apart: beta size once more | 0x5030c0, 0x5030f4, 0x5030f0, 0x5030e4, 0x5030f8; 0x418ea0 | `hg:731` to `:744`, `:811`; `gi`gp10b_fusa.c:191; stride: `hw/hw_proj_ga10b.h` | `slm-os` | `PES_BETA_SIZE` 0x5030c0, `PES_BETA_AT` 0x5030f4, `PES_BETA_STEADY` 0x5030f0, `PES_ALPHA_SIZE` 0x5030e4, `PES_ALPHA_AT` 0x5030f8, `PES_STRIDE` 0x200, `PES_BETA_SIZE_GPCS` 0x418ea0 |
| RTV buffer: address >> 8, blocks; address for the GPCs; what graphics preemption adds, 0 | 0x408070, 0x408074, 0x419034, 0x408078 | `hg:654`, `:657`, `:663`, `:665`; `gi`tu104.c:167 | `slm-os` | `TARGETS_ADDRESS` 0x408070, `TARGETS_SIZE` 0x408074, `TARGETS_ADDRESS_GPCS` 0x419034, `TARGETS_EXTRA` 0x408078 |
| "Valid", for PE and MPC; an address without 8 bits, without 12 | 0x80000000, 0x10000000, 8, 12 | `hg:644`, `:861`, `:639`, `:826` |  | `BUFFER_VALID` 0x80000000, `ATTRIBUTES_VALID` 0x10000000, `BLOCK_SHIFT` 8, `ATTRIBUTES_SHIFT` 12 |
| A page pool of 0x200 blocks is written as 0 | 0x200 | `hg:650`, `:651`; `gi`gp10b_fusa.c:168 |  | `POOL_FULL` 0x200 |
| States: bytes of the bundle buffer / 0x20, at most 0x480, from bit 16 on; tokens 0x480 | 0x20, 0x480, 16 | `hg:616` to `:620` |  | `STATE_BYTES` 0x20, `STATES_MOST` 0x480, `TOKENS` 0x480, `STATES_SHIFT` 16 |
| Beta and alpha, for each TPC: 0x800 units of 0x20 bytes. The buffer has room for 8 TPCs, the most of this chip type, not for our 4 | 0x800, 0x20, 8 | `hg:734`, `:736`, `:741`; `hw/hw_top_ga10b.h:62`, `:64` | `slm-os` | `SHARE` 0x800, `SHARE_BYTES` 0x20, `TPCS_OF_THE_TYPE` 8 |
| Output: alpha bytes / 0x80, from bit 16 on; batches | 0x80, 16, 0xffff | `hg:612` to `:614` |  | `OUTPUT_BYTES` 0x80, `OUTPUT_SHIFT` 16, `BATCHES_ALL` 0xffff |
| Size for TEX in units of | 0x80 | `hg:756` |  | `TEX_BYTES` 0x80 |
| Size of the buffer for spilled graphics registers, for all GPCs. **Not among the 34:** region 5 sets it to 0, "none", and it stays so | 0x4181dc | `hg:795` names it for GPC 0, 0x5001dc |  | `SPILL_SIZE` 0x4181dc |

**Which units there are** (NVIDIA calls it floorsweeping). `common/gr/fs_state.c:52` to `:140`.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| In 0x419bd8: check of addresses, "63 to 48 match" | 0x700, 0x100 | `hg:1081`, `:1083`; `gi`ga10b_fusa.c:267 | `slm-os` | `RANGE_CHECK_MASK` 0x700, `RANGE_CHECK` 0x100 |
| In 0x419ba4: "re suppress" off | 0x1800, 0x1000 | `hg:1085`, `:1086`; same :273 | `slm-os` | `SUPPRESS_MASK` 0x1800, `SUPPRESS_OFF` 0x1000 |
| In 0x400080: slow drain, set. In 0x419c04: skew, cleared | 0x800, 0x2000 | `hg:1090`, `:856`; same :285, :296 | `slm-os` | `SLOW_DRAIN` 0x800, `SKEW` 0x2000 |
| TPCs of each GPC, for PD and for DS | 0x406028, 0x405870, 4 words | `hg:599`, `:601`, `:636`; `gi`gm20b_fusa.c:110 | `slm-os` | `PD_COUNTS` 0x406028, `DS_COUNTS` 0x405870, `COUNTS_WORDS` 4 |
| Maps of tiles (CRSTR, WWDX, RSTR2D) and their forms. 6 TPCs in a word, so 2 words for 8 | 0x418b08, 0x418bb8, 0x41bf00, 0x41bfd0, 0x40780c, 0x4078bc | `hg:829`, `:836`, `:1001`, `:1002`, `:591`, `:592`; `gi`gv11b_fusa.c:1121 | `slm-os` | `SETUP_MAP` 0x418b08, `SETUP_MAP_FORM` 0x418bb8, `PES_MAP` 0x41bf00, `PES_MAP_FORM` 0x41bfd0, `RASTER_MAP` 0x40780c, `RASTER_MAP_FORM` 0x4078bc, `MAP_WORDS` 2 |
| Form: distance of the rows, for 4 TPCs; from bit 8 on the number of TPCs | 3, 8 | `common/gr/gr_config.c:802` to `:815`; `hg:837`, `:838` | `slm-os` | `MAP_ROW_OFFSET` 3, `MAP_ENTRIES_SHIFT` 8 |
| Powers of 2, from the first on, modulo the number of TPCs, 8 bits each | 0x41bfb0, 5 words | `hg:1009`, `:1011`; `gi`gv11b_fusa.c:1193 | `slm-os` | `PES_MAP_POWERS` 0x41bfb0, `POWERS_WORDS` 5 |
| Table of TPCs to skip, all 0 | 0x4064d0, 8 words | `hg:622`, `:624`; `gi`gm20b_fusa.c:152 | `slm-os` | `SKIP_TABLE` 0x4064d0, `SKIP_WORDS` 8 |
| GPCs, and TPCs from bit 8 on; the TPC of each number; the number of each TPC, 8 bits each | 0x405b00, 0x405b60, 0x405ba0, 16 words | `hg:682`, `:684`, `:686`, `:692`, `:693`; `gi`gv11b_fusa.c:446 | `slm-os` | `CWD_COUNTS` 0x405b00, `CWD_TPCS_SHIFT` 8, `CWD_TPCS` 0x405b60, `CWD_NUMBERS` 0x405ba0, `CWD_NUMBERS_WORDS` 16 |
| PES in use; TPCs of PES 0 and of PES 1, by bit | 0x3, 0x5, 0xa | our board, step 5 |  | `KNOWN_PES` 3, `KNOWN_TPCS_0` 5, `KNOWN_TPCS_1` 0xa |

**Commands of step 7.** Subchannel 1 for both lists. The rest is that of steps 6 and 8.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| The compute class | 0xc7c0 | `cl:34` | both | `COMPUTE_CLASS` 0xc7c0 |
| Windows: upper word, then lower | methods 0x2a0, 0x7b0 | `cl:424`, `:603` | both | `METHOD_SHARED_WINDOW` 0x2a0, `METHOD_LOCAL_WINDOW` 0x7b0 |
| Shader caches: bits 0, 4, 12. Report: release, one word, with a flush | 0x1011, 8 | `cl:299` to `:310`; `:121` to `:135` | `slm-os` | `DROP_ALL` 0x1011, `REPORT_ONE_WORD` 8 |

**Lists of the netlist file for step 7.** Measured on the file with the checksum below; numbers of entries and yes or no only.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Bundles: region, entries of two words | 4, 935 | the file; `common/netlist/netlist_priv.h` |  | `BUNDLES_REGION` 4, `BUNDLES_COUNT` 935 |
| Registers of a context: region, entries of three words, the second always 0 | 5, 561 | the file |  | `REGISTERS_REGION` 5, `REGISTERS_COUNT` 561 |
| Methods: region, entries of two words | 7, 1701 | the file |  | `METHODS_REGION` 7, `METHODS_COUNT` 1701 |
| Bundles for each subcontext: region, entries of two words | 28, 22 | the file; `netlist_priv.h:66` |  | `EACH_BUNDLES_REGION` 28, `EACH_BUNDLES_COUNT` 22 |
| Bundles with 64 bits: region, entries of three words | 34, 67 | the file; `netlist_priv.h:74` |  | `LONG_BUNDLES_REGION` 34, `LONG_BUNDLES_COUNT` 67 |
| Region 5: first and last address; entries that would be refused in steps 3's lists, all with value 0: 11 of the 34 above, and 0x4181dc | 0x404000, 0x41bfff, 12 | the file |  | `CONTEXT_FIRST` 0x404000, `CONTEXT_LAST` 0x41bfff, `CONTEXT_ZEROS` 12 |
| Bundle: which one, "go idle", which subcontext (bits 25:20) | 0xffff, 0xe100, 0x3f00000 | `hg:380`, `:381`; `hal/gr/init/gr_init_gm20b.h:29` |  | `BUNDLE_MASK` 0xffff, `BUNDLE_GO_IDLE` 0xe100, `SUBCONTEXT_BITS` 0x3f00000 |
| Method: class in bits 15:0, trigger. The classes in region 7: graphics, 2D, compute | 0xffff, 0x80000000, 0xc797, 0x902d | `hg:454`, `:455`; `include/nvgpu/class.h`; the file |  | `METHOD_CLASS_MASK` 0xffff, `METHOD_TRIGGER` 0x80000000, `CLASS_GRAPHICS` 0xc797, `CLASS_2D` 0x902d |

## GPU registers, step 7

Checked on 2026-12-29 against the cited lines. `hg` is `hw/hw_gr_ga10b.h`, `gi`x.c means `hal/gr/init/gr_init_`x.c, `gf`x.c means `hal/gr/falcon/gr_falcon_`x.c, `oc` is `common/gr/obj_ctx.c`. "Both" are `ewokos` and `slm-os`. "Read on our board" is the probe of 2026-12-29: all 140 registers answered, with the engine idle.

**Registers that step 7 writes, or looks at under a name of its own.** The same register can have a row above, where an earlier step or the probe uses it.

| Register | Value | Primary | Also | In code |
|---|---|---|---|---|
| Engines out of reset; only read. Graphics engine 0 is bit 12; graphics engine 1, which is in reset and which nobody uses, bit 1 | 0x600 | `hw/hw_mc_ga10b.h:74` | as in step 6 | `ENGINES_SEEN` 0x600 |
| BAR2's instance block; only read | 0x1714 | as in step 6 | seen on our board | `BAR2_SEEN` 0x1714 |
| The hub's debug pages, only compared with what step 3 wrote: for writes, for reads. Without an answer nothing depends on them | 0x100cc8, 0x100ccc | as in step 3 | read back on our board in step 3, before ACR; not asked since | `DEBUG_WRITE_SEEN` 0x100cc8, `DEBUG_READ_SEEN` 0x100ccc |
| FECS's error word, only read | 0x409818 | `hg:572`, word 6 | seen on our board | `FECS_ERROR_SEEN` 0x409818 |
| Kinds of work of the engine | 0x400614 | `hg:142`; `gi`ga10b_fusa.c:369 | both | `ENGINE_KINDS` 0x400614 |
| GPCs' copy of the hub's memory unit control | 0x418880 | `hg:1052`; `gi`ga10b_fusa.c:126 to :152 | both | `GPCS_MMU` 0x418880 |
| GPCs' copies: of 0x100cc4; of the pages that step 3 gave to 0x100cc8 and 0x100ccc; of 0x100ec0, which has answered on our board in step 3 only | 0x4188b0, 0x4188b4, 0x4188b8, 0x4188ac | `hg:1063`, `:1067`, `:1068`, `:1069`; the same function | both | `GPCS_MMU_DEBUG` 0x4188b0, `GPCS_DEBUG_WRITE` 0x4188b4, `GPCS_DEBUG_READ` 0x4188b8, `GPCS_SLICES` 0x4188ac |
| Two masks of what the GPCs' memory unit counts, both 0 | 0x418890, 0x418894 | `hg:1061`, `:1062`; the same function | both | `GPCS_COUNT_UNITS` 0x418890, `GPCS_COUNT_REQUESTS` 0x418894 |
| Which events FECS shows to the host | 0x409c24 | `hg:548` to `:557`; `gf`gv11b_fusa.c:164 | both | `FECS_EVENTS_ON` 0x409c24 |
| Front end's power | 0x404170 | `hg:1046`; `gi`gm20b_fusa.c:271 | both; read on our board: 0 | `FE_POWER` 0x404170 |
| Reset of the engine's context state, system part and GPCs | 0x409614, 0x41a614 | `hg:558`, `:563`; `gi`ga10b_fusa.c:45 to :77 | both; read on our board: 0x110, 0xa20 | `FECS_CONTEXT_HOLD` 0x409614, `GPCCS_CONTEXT_HOLD` 0x41a614 |
| FECS's answer to a method; the method's value and number | 0x409800, 0x409500, 0x409504 | `hg:572`, `:518`, `:519`; `gf`gm20b_fusa.c:682 to :731 | written on our board in step 5 | `FECS_ANSWER` 0x409800, `FECS_ARGUMENT` 0x409500, `FECS_CALL` 0x409504 |
| FECS's current context, set to none | 0x409b00 | `hg:510`; `gf`gm20b_fusa.c:672 | written on our board in step 5 | `FECS_NO_CONTEXT` 0x409b00 |
| All SMs: clear global errors; warp and global errors to report | 0x419eb4, 0x419ea8, 0x419eac | `hg:436`, `:866`, `:424`; `hal/gr/intr/gr_intr_ga10b_fusa.c:284` | both | `SM_ERRORS_CLEAR` 0x419eb4, `WARP_ERRORS_SET` 0x419ea8, `SM_ERRORS_SET` 0x419eac |
| Debug 2, debug 0 | 0x400088, 0x400080 | `hg:1092`, `:1089` | read on our board: 0xfe06bfe7, 0x3003d2 | `GR_DEBUG_2_SET` 0x400088, `GR_DEBUG_0_SET` 0x400080 |
| PD, PE, PES | 0x4064c0, 0x41980c, 0x41be08 | `hg:609`, `:853`, `:998`; `gi`ga10b_fusa.c:304 | read on our board: 0x80400280, 0x10, 0x24 | `PD_SET` 0x4064c0, `PE_VAF_SET` 0x41980c, `PES_VSC_SET` 0x41be08 |
| SM texture and memory, SM dispatch, MPC | 0x419bd8, 0x419ba4, 0x419c04 | `hg:1080`, `:1084`, `:855` | read on our board: 0x33f, 0x3d07eb, 0x6f0 | `SM_TEXIO_SET` 0x419bd8, `SM_DISPATCH_SET` 0x419ba4, `MPC_DEBUG_SET` 0x419c04 |
| Limits for going idle: graphics, compute | 0x404154, 0x404160 | `hg:442`, `:445`; `gi`ga10b_fusa.c:79 | both | `GO_IDLE_LIMIT` 0x404154, `GO_IDLE_LIMIT_COMPUTE` 0x404160 |
| Bundles: address, value, high value, how they go | 0x400200, 0x400204, 0x40020c, 0x400208 | `hg:379` to `:384`; `gi`gm20b_fusa.c:487; `gi`tu104.c:107 to :154 | both | `BUNDLE_ADDRESS` 0x400200, `BUNDLE_VALUE` 0x400204, `BUNDLE_VALUE_HIGH` 0x40020c, `BUNDLE_CONFIG` 0x400208 |
| Start values of methods: class and method, value | 0x404488, 0x40448c | `hg:453`, `:456`; `gi`gm20b_fusa.c:357 | both | `METHOD_ADDRESS` 0x404488, `METHOD_VALUE` 0x40448c |

**Values, bits and limits.**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Number of GPCs, and of TPCs in one: bits 4:0. Their product is the 8 TPCs of the chip's type | 0x1f | `hw/hw_top_ga10b.h:62`, `:64` | read on our board: 2 and 4 | `THERE_MASK` 0x1f |
| Errors in the engine's interrupts: refused method, bits 4 and 5; FECS, 19; class, 20; exception, 21. Bit 5 has no name in this header | 0x380030 | `hg:66` to `:76` | `ewokos` for bit 5 | `GRAPHICS_ERRORS` 0x380030 |
| Of the class error, its number | 0xffff | `hg:79` |  | `CLASS_ERROR_MASK` 0xffff |
| Of the trapped method: the method, the subchannel | bits 0x3ffc, from bit 16 on 7 | `hg:125`, `:126` |  | `TRAPPED_METHOD_MASK` 0x3ffc, `TRAPPED_SUBCHANNEL_SHIFT` 16, `TRAPPED_SUBCHANNEL_MASK` 7 |
| The error words of most units have an enable in bit 31, which is no error; so do 0x404000, 0x404490, 0x404600, 0x405840, 0x405a14, 0x406018, 0x408030. SKED's word has none | 0x80000000 | `hg:416`, `:465`, `:469`, `:634`, `:675`, `:597`, `:670` | read on our board: all seven are 0x80000000 | `ERROR_WORD_ENABLED` 0x80000000 |
| FECS has corrected a memory error by itself: bit 21 | 0x200000 | `hg:544` |  | `FECS_CORRECTED` 0x200000 |
| Both cores run and wait: bits 5 and 6. Only bit 4, halted, ends the step | 0x60 | [seen on our board in step 5] |  | `CORES_WAIT` 0x60 |
| The engine's status: busy; a bundle is under way | bits 1 and 4 | `hg:135` to `:140` | both | `GR_BUSY` 1, `GR_BUNDLE_BUSY` 4 |
| Our limits: idle and each entry of a list; an answer of FECS (NVIDIA: 3 s) | 500 ms, 2000 ms | ours |  | `LIST_MS` 500, `FECS_METHOD_MS` 2000 |
| 3D, compute, copies in line, 2D | 0xf | `hg:143` to `:146`; `gi`ga10b_fusa.c:369 | both | `ENGINE_ALL` 0xf |
| What of the hub's control goes to the GPCs | 0x0b00087d | `gi`ga10b_fusa.c:126 to :152; the bits from `hg:1053` on | both | `GPCS_MMU_MASK` 0x0b00087d |
| Events that FECS shows | 0x7f0003 | `hg:549` to `:557` | both | `FECS_EVENTS` 0x7f0003 |
| Front end's power: on for good, by itself; asked, and gone when done; our limit (NVIDIA: 2 ms) | 0x12, 0x10, 0x10; 10 ms | `hg:1047` to `:1051` | both | `FE_POWER_ON` 0x12, `FE_POWER_AUTO` 0x10, `FE_POWER_ASKED` 0x10, `FE_POWER_MS` 10 |
| Context state held in reset, and free; between them 10 us | 0x10, 0x110; 0x20, 0xa20 | `hg:558` to `:569`; `gi`ga10b_fusa.c:45 to :77 | both | `FECS_CONTEXT_HELD` 0x10, `FECS_CONTEXT_FREE` 0x110, `GPCCS_CONTEXT_HELD` 0x20, `GPCCS_CONTEXT_FREE` 0xa20, `CONTEXT_RESET_US` 10 |
| A context for FECS: address in units of 4 KiB, system memory, valid | 0xb0000000 | `gf`gm20b_fusa.c:908; `hg:511` to `:517` | both | `CONTEXT_FORM` 0xb0000000 |
| Method "bind": number; bits to clear, done, refused | 3; 0x30, 0x10, 0x20 | `gf`gm20b_fusa.c:817; `gf`ga10b_fusa.c:78 | both | `METHOD_BIND` 3, `BIND_BITS` 0x30, `BIND_DONE` 0x10, `BIND_REFUSED` 0x20 |
| Method "save": number; bits to clear, done, refused | 9; 3, 1, 2 | `oc:772`; `gf`gm20b_fusa.c; `hg:575`, `:576` | both | `METHOD_SAVE` 9, `SAVE_BITS` 3, `SAVE_DONE` 1, `SAVE_REFUSED` 2 |
| SM errors to report beside those that are set: warp, global | 0x0f85eb64, 0x1174 | `hal/gr/intr/gr_intr_ga10b_fusa.c:284` | both | `WARP_ERRORS_MORE` 0x0f85eb64, `SM_ERRORS_MORE` 0x1174 |
| Debug 2: unit of a limit, bit 27; graphics and compute go idle by themselves, bits 17 and 18 | 0x8000000, 0x60000 | `hg:1093` to `:1101` | `slm-os` | `LIMIT_UNIT` 0x8000000, `AUTO_IDLE` 0x60000 |
| Limits for going idle at the end | 0x1800, 0x40 | `hg:444`, `:447` | both | `IDLE_LIMIT` 0x1800, `IDLE_LIMIT_COMPUTE` 0x40 |
| Bits that are set in PE, PES and PD | 0x10, 4, 0x80000000 | `hg:854`, `:999`, `:610` | both | `PE_VAF_MORE` 0x10, `PES_VSC_MORE` 4, `PD_MORE` 0x80000000 |
| Bundles without the pipe's own mode | 0x80000000 | `hg:386` | both | `BUNDLES_DIRECT` 0x80000000 |
| Number of the subcontext in a bundle's address, and how many there are | from bit 20 on; 64 | `hg:381`; `gi`gv11b_fusa.c:803 to :868 | both | `SUBCONTEXT_SHIFT` 20, `SUBCONTEXTS` 64 |

## Launch of a kernel, step 8

Written and checked on 2026-12-29, not yet used on a board. In memory, made by `launch.rs` and `launch_commands.rs`, and read by `image.rs`. `qmd` is `clc7c0qmd.h`, `cl` is `clc7c0.h`, both of `open-gpu-doc`. "Our build" is the image that `scripts/build_gpu_kernels.py` makes with `ptxas` 12.6.85, read by us and compared with what NVIDIA's `cuobjdump -elf` 12.6 prints about it.

**The file with our compiled kernels.** NVIDIA documents its parts nowhere. The numbers with a name in the ELF standard mean what the standard says; the rest is what our build has, and anything else is refused. The names of the attributes are those that `cuobjdump` prints, without `EIATTR_`.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| First 16 bytes: ELF, 64 bit, little endian, version 1, system 0x33, its version 7 | 0x33010102464c457f, 7 | ELF; our build | `ewokos` tells version 7 from 8, which has other flags | `KERNELS_MAGIC` 0x33010102464c457f, `KERNELS_ABI` 7 |
| Kind of file, machine, version of the tools | 2, 190, 0x7e for 12.6 | ELF; our build; `cuobjdump`: "toolkit=126" | | `KERNELS_KIND` 2, `KERNELS_MACHINE` 190, `KERNELS_VERSION` 0x7e |
| Flags for `sm_87` | 0x570557 | our build; `cuobjdump`: "sm=87" | the image for `sm_86` has 0x560556 | `KERNELS_FLAGS` 0x570557 |
| Bytes of header, segment, section, symbol, relocation | 64, 56, 64, 24, 16 | ELF | | `ELF_HEADER_BYTES` 64, `ELF_SEGMENT_BYTES` 56, `ELF_SECTION_BYTES` 64, `ELF_SYMBOL_BYTES` 24, `ELF_RELOCATION_BYTES` 16 |
| Kinds of sections: program, symbols, strings, no bytes, relocations | 1, 2, 3, 8, 9 | ELF | | `SECTION_PROGRAM` 1, `SECTION_SYMBOLS` 2, `SECTION_STRINGS` 3, `SECTION_NO_BYTES` 8, `SECTION_RELOCATIONS` 9 |
| NVIDIA's kinds: CUDA_INFO, CUDA_CALLGRAPH, CUDA_RELOCINFO | 0x70000000, 0x70000001, 0x7000000b | our build; `cuobjdump` | `ewokos` has the first | `SECTION_ATTRIBUTES` 0x70000000, `SECTION_CALLS` 0x70000001, `SECTION_ACTIONS` 0x7000000b |
| Flags: 1 write, 2 in memory, 4 code, 0x40 "info" is a section | 0x40, 0x42, 0x43, 6 | ELF; our build | | `FLAGS_OF_SECTION` 0x40, `FLAGS_BANK` 0x42, `FLAGS_SHARED` 0x43, `FLAGS_CODE` 6 |
| Of a code section: barriers in the flags, registers in "info", on 128 bytes | from bit 20; from bit 24 | our build; `cuobjdump`: "bar", "reg"; `nvdisasm`: SHF_BARRIERS, SHI_REGISTERS | the registers also stand in REGCOUNT, and the barriers in our manifest | `CODE_BARRIERS_SHIFT` 20, `CODE_REGISTERS_SHIFT` 24, `CODE_ALIGN` 128 |
| Symbols: kind, and visibility 8 bits higher: a section, a kernel (0x10 is STO_CUDA_ENTRY), a function inside of one | 3, 0x1012, 0x22 | ELF; our build; `nvdisasm` | | `SYMBOL_SECTION` 3, `SYMBOL_KERNEL` 0x1012, `SYMBOL_INNER` 0x22 |
| Segments: to load, the table itself; read and run, read and write | 1, 6; 5, 6 | ELF; our build | | `SEGMENT_LOAD` 1, `SEGMENT_TABLE` 6, `SEGMENT_READ` 5, `SEGMENT_WRITE` 6 |
| Content of `.nv.rel.action`, 16 bytes. It describes one kind of relocation. Ours use none | 0x73, 0x3605002511000000 | our build; `cuobjdump`: R_CUDA_CONST_FIELD22_37 | | `ACTIONS_FIRST` 0x73, `ACTIONS_SECOND` 0x3605002511000000 |
| How an attribute is stored: NVAL no value, HVAL in the header, SVAL behind it | 1, 3, 4 | our build; `cuobjdump`: EIFMT | `ewokos` | `STORED_NOWHERE` 1, `STORED_IN_HEADER` 3, `STORED_BEHIND` 4 |
| PARAM_CBANK, FRAME_SIZE, MIN_STACK_SIZE | 0x0a, 0x11, 0x12 | our build; `cuobjdump` | `ewokos` | `ATTRIBUTE_BANK` 0x0a, `ATTRIBUTE_FRAME` 0x11, `ATTRIBUTE_STACK` 0x12 |
| KPARAM_INFO, CBANK_PARAM_SIZE, MAXREG_COUNT | 0x17, 0x19, 0x1b | our build; `cuobjdump` | `ewokos` has the first two | `ATTRIBUTE_PARAMETER` 0x17, `ATTRIBUTE_PARAMETERS_BYTES` 0x19, `ATTRIBUTE_MOST_REGISTERS` 0x1b |
| EXIT_INSTR_OFFSETS, CRS_STACK_SIZE, REGCOUNT | 0x1c, 0x1e, 0x2f | our build; `cuobjdump` | `ewokos` | `ATTRIBUTE_ENDS` 0x1c, `ATTRIBUTE_CALL_STACK` 0x1e, `ATTRIBUTE_REGISTERS` 0x2f |
| SW2861232_WAR, SW_WAR, CUDA_API_VERSION | 0x35, 0x36, 0x37 | our build; `cuobjdump` | | `ATTRIBUTE_SPARSE_FIX` 0x35, `ATTRIBUTE_FIXES` 0x36, `ATTRIBUTE_VERSION` 0x37 |
| Their only values: MAXREG_COUNT, SW_WAR. An instruction has 16 bytes | 0xff, 2, 16 | our build; `nvdisasm` | | `MOST_REGISTERS` 0xff, `KNOWN_FIXES` 2, `INSTRUCTION_BYTES` 16 |
| Last word of KPARAM_INFO: an address of 8 bytes, a number of 4. The size is in the bits from 18 on, "space" 5 or 0 in those from 8 on. That 5 means an address is inferred from our five kernels | 0x21f500, 0x11f000 | our build; `cuobjdump`: Size, Space | | `PARAMETER_ADDRESS` 0x21f500, `PARAMETER_NUMBER` 0x11f000 |

**Bank 0.** Blocks and grid are what our kernels' code reads. What is marked "inferred" no document says.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Threads of a block, then blocks, three words each | at 0; at 0xc | our code uses the word at 0 as the number of threads in x (`nvdisasm`). **The other five are inferred** from `ewokos`; no kernel of step 8 reads them | `ewokos`: `ga10b_compute.c:28`, `:29`. `slm-os` leaves all 0 | `BANK_THREADS_AT` 0, `BANK_BLOCKS_AT` 0xc |
| **Inferred:** first value of the stack pointer | at 0x28, we write 0 | our code copies it to R1, and uses R1 for nothing | `ewokos`: `ga10b_compute.c:10`, the size of the stack. `slm-os` leaves it 0 | `BANK_STACK_AT` 0x28 |
| **Inferred:** 64-bit number that is added to every address | at 0x118, we write 0 | our code loads it before its accesses to memory | `ewokos`: `ga10b_compute.c:11`, 0 as well | `BANK_BASE_AT` 0x118 |
| Parameters | from 0x160 on | PARAM_CBANK in our build | both | `BANK_PARAMETERS_AT` 0x160 |

**Commands.**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Subchannel of the compute class | 1 | | both projects. On 0 `ewokos` saw the class refused | `COMPUTE_SUBCHANNEL` 1 |
| Address of the descriptor without 8 bits (SEND_PCAS_A) | method 0x2b4, 8 | `cl:441`, `:442` | both | `METHOD_DESCRIPTOR` 0x2b4, `DESCRIPTOR_SHIFT` 8 |
| Start it (SEND_SIGNALING_PCAS2_B): drop, copy, schedule | method 0x2c0, 3 | `cl:456` to `:461` | `ewokos` 3; `slm-os` 0xa | `METHOD_START` 0x2c0, `START_FRESH` 3 |
| Wait for idle | method 0x110 | `cl:52` | `slm-os` | `METHOD_WAIT` 0x110 |
| Shader caches (INVALIDATE_SHADER_CACHES): bit 4 data, bit 2 write back | method 0x21c, 0x14 | `cl:299` to `:314` | `slm-os` | `METHOD_SHADER_CACHES` 0x21c, `WRITE_BACK_AND_DROP` 0x14 |
| Report: number, address, each low half first, then release, four words, with a flush. That words 2 and 3 are a time in nanoseconds is not in the header | methods 0x158 to 0x168, 0 | `cl:109` to `:159` | `slm-os`, with the time | `METHOD_REPORT` 0x158, `REPORT_FOUR_WORDS` 0 |

**Places, ours.**

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| Code: 16 pages, each kernel at a multiple of 0x400 | 0x10000000 | needed: 128 | | `CODE_PLACE` 0x10000000, `CODE_PAGES` 16, `PROGRAM_ALIGN` 0x400 |
| Constant banks: 32 pages, 512 bytes each | 0x10010000 | needed: 256 | | `BANKS_PLACE` 0x10010000, `BANK_PAGES` 32, `BANK_BYTES` 512 |
| Descriptors: 18 pages, the first and last of them bands, 256 bytes each | 0x10030000, the first descriptor at 0x1000 in there | needed: 256, from the shift of 8 | | `DESCRIPTORS_PLACE` 0x10030000, `DESCRIPTOR_PAGES` 18, `DESCRIPTORS_AT` 0x1000, `DESCRIPTOR_BYTES` 256 |
| A launch's commands | at 0x400 of the commands, 128 bytes each | | | `LAUNCH_COMMANDS_AT` 0x400, `LAUNCH_COMMANDS_BYTES` 128 |
| Its mark, and its entry in the ring | at 0x80 of the marks, 64 bytes each; entry 2 | | | `LAUNCH_MARK_AT` 0x80, `LAUNCH_MARK_BYTES` 64, `LAUNCH_ENTRY` 2 |
| The most launches in a boot, as 8 pages of commands have room for. The most threads in a block | 248; 1024 | our choice | CUDA's limit for a block is 1024 as well | `MOST_LAUNCHES` 248, `MOST_THREADS` 1024 |
| What the kernels of step 8 read: 32 pages, and where they write: 64 pages, both with bands | 0x10060000, 0x10090000 | needed: 4, as the kernels load single numbers | | `INPUTS_PLACE` 0x10060000, `INPUT_PAGES` 32, `RESULTS_PLACE` 0x10090000, `RESULT_PAGES` 64 |
| The ring goes round: behind entry 511 comes entry 0, and the put pointer is the entry behind the last one that is ready. Launch n, counted from 0, has entry (n + 2) % 512 and the place n % 248 | 512, 248 | `common/fifo/submit.c:245`: `(put + 1) & (entry_num - 1)`, the same at `:364` | what the CPU has written is never more than one entry ahead of the GPU | None: made of `RING_ENTRIES_LOG2` and `MOST_LAUNCHES` |
| Step 9: the weights, 3136 pages for 6272 rows and 1024 columns of 2 bytes | 0x10200000 | needed: 8 as the kernel loads words of 64 bits, wanted: 256 | | `WEIGHTS_PLACE` 0x10200000, `WEIGHT_PAGES` 3136 |
| Step 9: the vectors: 16 pages, 4 vectors of 2048 numbers in the first 8 | 0x100e0000 | needed: 16, PTX manual, `ld` of a vector of four | | `FACTORS_PLACE` 0x100e0000, `FACTOR_PAGES` 16 |
| Step 9: the products: 20 pages, 2 places of 8 pages, each with a band page before and behind | 0x10100000 | needed: 4 | | `PRODUCTS_PLACE` 0x10100000, `PRODUCT_PAGES` 20 |
| Step 9: pages that the channel's tables need more, one for each 2 MiB of the weights that is touched | 7 | our count | | `MATRIX_TABLE_PAGES` 7 |
| Step 9, case 3: the window with weights, 172800 pages for 45 matrices of 7680 rows and 1024 columns of 2 bytes, below 4 GiB. Granite's matrices have 704643072 bytes | 0x40000000 | our choice | | `WINDOW_PLACE` 0x40000000, `WINDOW_PAGES` 172800 |
| Step 9, case 3: pages that the channel's tables need more: 338 tables for 2 MiB each and 2 directories, 340 in all | 340 | our count | | `WINDOW_TABLE_PAGES` 340 |
| Step 9: made-up weights, four BF16 (sign, 8 bits of exponent, 7 of fraction) in a word: random bits that stay, and what is added: exponents 118 to 125 | 0x83ff83ff83ff83ff, 0x3b003b003b003b00 | our choice, so that the CPU's sums are exact | | `WEIGHT_BITS` 0x83ff83ff83ff83ff, `WEIGHT_BASE` 0x3b003b003b003b00 |
| Step 9: made-up vectors, the same for an `f32`: exponents 126 and 127 | 0x80ffffff, 0x3f000000 | our choice, as above | | `FACTOR_BITS` 0x80ffffff, `FACTOR_BASE` 0x3f000000 |
| Step 10: what is where a result comes before the launch, a number that is none and that no arithmetic gives (IEEE 754: exponent all ones, bit 22 clear, another bit set): random bits that stay, and what is added | 0x1fffff, 0x7fa00000 | our choice, so that a row without a result shows | | `UNWRITTEN_BITS` 0x1fffff, `UNWRITTEN_BASE` 0x7fa00000 |
| Marks of step 8: the number of the launch from 1 on, added to this | 0x5a080000 | | | `LAUNCH_MARKS` 0x5a080000 |
| `write_last`: in each round x becomes x times this, plus 1 | 0x9e3779b1 | our kernel, `gpu-kernels/src` | | `LAST_FACTOR` 0x9e3779b1 |

**What an SM says about a kernel that it stopped, step 8.** `hg` is `hw/hw_gr_ga10b.h`. Only for the text of a report; the register is that of the row "SM warp error". None was seen on our board.

| Constant | Value | Primary | Also | In code |
|---|---|---|---|---|
| The error in the register's low half | mask 0xffff | `hg:975` | | `WARP_ERROR_MASK` 0xffff |
| An error of the stack | 0x2 | `hg:977` | | `WARP_STACK` 0x2 |
| The program counter is no place of an instruction | 0x5 | `hg:978` | | `WARP_COUNTER_ODD` 0x5 |
| The program counter went too far | 0x6 | `hg:979` | | `WARP_COUNTER_FAR` 0x6 |
| Registers that do not fit together | 0x8 | `hg:980` | | `WARP_PAIR` 0x8 |
| An instruction that it does not know or may not run | 0x9 | `hg:981` | | `WARP_INSTRUCTION` 0x9 |
| A wrong parameter of an instruction | 0xb | `hg:982` | | `WARP_PARAMETER` 0xb |
| A register that the kernel does not have | 0xd | `hg:983` | | `WARP_REGISTER` 0xd |
| An address out of range | 0xe | `hg:984` | | `WARP_ADDRESS` 0xe |
| An address that is not a multiple of its size | 0xf | `hg:985` | | `WARP_ADDRESS_ODD` 0xf |
| A wrong address space | 0x10 | `hg:986` | | `WARP_SPACE` 0x10 |
| An address beyond a constant bank | 0x12 | `hg:987` | | `WARP_BANK` 0x12 |
| A memory fault | 0x17 | `hg:988` | | `WARP_MEMORY_FAULT` 0x17 |
| A wrong format of a texture | 0x18 | `hg:989` | | `WARP_FORMAT` 0x18 |
| A wrong layout of a texture | 0x19 | `hg:990` | | `WARP_LAYOUT` 0x19 |
| Refused by the memory unit | 0x20 | `hg:991` | | `WARP_REFUSED` 0x20 |

### Fields of the launch descriptor

256 bytes, version 3.0 (`QMDV03_00`). Every field that a launch of ours sets, with NVIDIA's name; all other bits are 0. The test `launch_tests` compares this table with the code, and what is written with all 144 fields of the header. "Seen on boards only": that REGISTER_COUNT_V takes the compiler's number as it is.

| Field | First bit | Last bit | Value | `qmd` | Constant |
|---|---|---|---|---|---|
| SM_GLOBAL_CACHING_ENABLE | 134 | 134 | 1 | :493 | `FIELD_SM_CACHING` |
| INVALIDATE_TEXTURE_HEADER_CACHE | 186 | 186 | 1 | :515 | `FIELD_DROP_TEXTURE_HEADERS` |
| INVALIDATE_TEXTURE_SAMPLER_CACHE | 187 | 187 | 1 | :518 | `FIELD_DROP_SAMPLERS` |
| INVALIDATE_TEXTURE_DATA_CACHE | 188 | 188 | 1 | :521 | `FIELD_DROP_TEXTURES` |
| INVALIDATE_SHADER_DATA_CACHE | 189 | 189 | 1 | :524 | `FIELD_DROP_DATA` |
| INVALIDATE_INSTRUCTION_CACHE | 190 | 190 | 1 | :527 | `FIELD_DROP_CODE` |
| INVALIDATE_SHADER_CONSTANT_CACHE | 191 | 191 | 1 | :530 | `FIELD_DROP_CONSTANTS` |
| CWD_MEMBAR_TYPE | 368 | 369 | 1, system memory | :546 | `FIELD_BARRIER_BEFORE` |
| API_VISIBLE_CALL_LIMIT | 378 | 378 | 1, no check | :557 | `FIELD_CALL_LIMIT` |
| CTA_RASTER_WIDTH | 384 | 415 | blocks in x | :567 | `FIELD_BLOCKS_X` |
| CTA_RASTER_HEIGHT | 416 | 431 | blocks in y | :568 | `FIELD_BLOCKS_Y` |
| CTA_RASTER_DEPTH | 448 | 463 | blocks in z | :569 | `FIELD_BLOCKS_Z` |
| QMD_MAJOR_VERSION | 580 | 583 | 3 | :603 | `FIELD_VERSION` |
| CTA_THREAD_DIMENSION0 | 592 | 607 | threads in x | :605 | `FIELD_THREADS_X` |
| CTA_THREAD_DIMENSION1 | 608 | 623 | threads in y | :606 | `FIELD_THREADS_Y` |
| CTA_THREAD_DIMENSION2 | 624 | 639 | threads in z | :607 | `FIELD_THREADS_Z` |
| CONSTANT_BUFFER_VALID(i) | 640 | 640 | 1 | :608 | `FIELD_BANK_VALID` |
| REGISTER_COUNT_V | 648 | 656 | registers of the kernel | :611 | `FIELD_REGISTERS` |
| BARRIER_COUNT | 763 | 767 | barriers of the kernel | :620 | `FIELD_BARRIERS` |
| CONSTANT_BUFFER_ADDR_LOWER(i) | 1024 | 1055 | address of bank 0 | :697 | `FIELD_BANK_LOW` |
| CONSTANT_BUFFER_ADDR_UPPER(i) | 1056 | 1072 | address of bank 0 | :698 | `FIELD_BANK_HIGH` |
| CONSTANT_BUFFER_INVALIDATE(i) | 1074 | 1074 | 1 | :702 | `FIELD_BANK_DROP` |
| CONSTANT_BUFFER_SIZE_SHIFTED4(i) | 1075 | 1087 | bytes of bank 0 / 16 | :705 | `FIELD_BANK_SIZE` |
| PROGRAM_ADDRESS_LOWER | 1536 | 1567 | address of the code | :706 | `FIELD_CODE_LOW` |
| PROGRAM_ADDRESS_UPPER | 1568 | 1584 | address of the code | :707 | `FIELD_CODE_HIGH` |

## Our own numbers for Granite, step 10

None of these is a fact about the chip. Checked with the model's file on 2026-12-30.

| Number | Value | From | Our name |
|---|---|---|---|
| Rows of a panel | 32 | layout of our kernel `mv_panel` | `PANEL` in `onnx-rt/src/model_loader/panels.rs` |
| Threads of a block, a row for each | 128 | our choice, as in step 9 | `BLOCK` |
| Most rows of one launch | 6272 | our choice, 100352 / 16, the largest of step 9 | `MOST_ROWS` |
| Bytes of all weights in panels | 704,643,072 | shapes in the model's file, 169 matrices | in the test only |
| Products and launches of the reference answer, and of the second pass over it | 7,400 and 7,520 each | 37 tokens of the prompt, 7 steps, the head for 8 of them | none: the kernel counts them from the layout |
| Of these, products that reach no logit | 171 | our count, tested: 4 matrices of the last layer for 36 tokens, and the first token's query in 27 layers | `products_without_a_logit` in `cpu_decoder.rs` |
| Limit for the second pass | 240 s | our choice: 173 s at the pace of the CPU in step 9, case 3, on the board | `CHECKED_MS` in `answer_run.rs` |
| Between two looks after the PMU, at least | 1 ms | our choice; it wants one every 100 ms | `SOON_US` |
| Step of a rounding, `f32` and `f64` | 2^-24, 2^-53 | IEEE 754, to nearest; `fma.rn.f32` in NVIDIA's PTX manual rounds once | `limit` in `products.rs` |

## Firmware files

From `nvidia-l4t-firmware` 36.4.7-20250918154033, SHA-256 of the package `38dc5a85b4519a6ba1ff2792ae1e00baabbf12e1b7438b9aefdce424da154acb`, directory `/lib/firmware/nvidia/ga10b/`. Computed on 2026-12-28 from that package. The files themselves are not in this repository.

| File | Bytes | SHA-256 | Step |
|---|---|---|---|
| `NETC_img_prod_encrypted.bin` | 136048 | `2a6abd45ac9a3e3045fb311edcb4f85d140716a4c3d4633586370ce06723cf05` | 3 |
| `acr-gsp.manifest.encrypt.bin.out.bin.prod` | 2048 | `03f3ecc6c1fa2be3a1f5c1ca4d13442a17c9f69958eb3fba492990626dee2320` | 4 |
| `acr-gsp.text.encrypt.bin.prod` | 28672 | `ceeae9ec72ef80f24c70473f9fff02588d1ab56a30d18b688469c331370ce12a` | 4 |
| `acr-gsp.data.encrypt.bin.prod` | 9472 | `e5cd6c6af29929e2944c3a63e4074b6c94d5c2345103566253450d6fa0cb2492` | 4 |
| `gpmu_ucode_next_prod_image.bin` | 155648 | `98a233c71c6cb3191bff1c269850d3040654841830ce3a8952ee7a485f9ae77a` | 4 |
| `gpmu_ucode_next_prod_desc.bin` | 76 | `aedb7b8db0ad98ac55f6c593075babb245299a56663e57fc85fd7410fdd38e93` | 4 |
| `pmu_pkc_prod_sig.bin` | 2248 | `70e611a1b4be49c96a1c5d9311b485388057421576bd76fe5466816c2b0fdd82` | 4 |
| `fecs_encrypt_prod.bin` | 272 | `95243fbddb9cbc0a26528210cbd8676784d2fa87c4f34c3547373cddc62ceefe` | 4 |
| `fecs_pkc_sig_encrypt.bin` | 2248 | `2a42546ea510744d8a8df87116ba3b05ccb5eaf7dfadcaf66d6eee528ba33416` | 4 |
| `gpccs_encrypt_prod.bin` | 272 | `800c86ab37a64f2ab246d15239e8b24f292618a7c978c9504cb8165f38ef526b` | 4 |
| `gpccs_pkc_sig_encrypt.bin` | 2248 | `09f1f52493b53bae4fa61cfb409e3ae7e92b60ad69192a9f44f861f390f27a51` | 4 |

## Reading stage and power sensor

For `orin-llm-speed-v1`, stages T0 and T1 (its design decisions 13 and 14). The constants are in `kernel/src/tegra234/rates.rs`, `i2c.rs` and `ina3221.rs`, and exist only with the feature `orin-rates`; the test `every_constant_of_the_reading_stage_has_its_row` compares this section with them. All sources are Linux v6.12 (GPL-2.0), read for numbers and layouts only; no code was copied. `abi` means `include/soc/tegra/bpmp-abi.h`, `cpufreq` means `drivers/cpufreq/tegra194-cpufreq.c`, `i2c` means `drivers/i2c/busses/i2c-tegra.c`, `ina` means `drivers/hwmon/ina3221.c`, `pins` means `drivers/pinctrl/tegra/pinctrl-tegra234.c`, `soc-dts` means `arch/arm64/boot/dts/nvidia/tegra234.dtsi`. T0 ran on our board on 2027-01-01 (`docs/benchmarks/granite-orin-speed.md`): every question was answered, one of them with a refusal (clock 31, highest rate at the lowest voltage, error -22), and the two registers of the CPU and the two of the pins gave values that fit their rows. What T1 uses beyond them, the controller and the sensor, has not been touched on our board yet.

### Questions to the BPMP (T0)

All are reads. The two "never sent" rows are numbers the kernel must know in order to ask whether the firmware knows them; the test `nothing_that_changes_a_rate_a_state_or_a_limit_can_be_asked` shows they cannot be sent.

| Constant | Value | Primary | Also | In code, with `orin-rates` |
|---|---|---|---|---|
| Message: does the firmware know a message | 23 | `abi:320`; request and answer `:1458` to `:1473` | answer 0, or -19 for "not known" | `MRQ_QUERY_ABI` 23 |
| Message: memory rate table | 31 | `abi:324`; pairs of kHz and ns `:2085` to `:2101` | | `MRQ_EMC_DVFS_LATENCY` 31 |
| Rows in that table at most | 14 | `abi:2092` | | `EMC_TABLE_ROWS` 14 |
| Message: limits of the CPU number N | 67 | `abi:327`; request `:2659`, answer `:2667` to `:2678` | `cpufreq:237` to `:241` for the rate from N | `MRQ_CPU_NDIV_LIMITS` 67 |
| CPU cluster asked about | 0 | `abi:2659`; `cpufreq:699`, cluster from the core's number | the Orin NX's first four cores | `CPU_CLUSTER` 0 |
| Message: the strap, only asked whether known, never sent | 68 | `abi:328` | design decision 9: a later stage | `MRQ_STRAP` 68 |
| Message: memory rate manager | 83 | `abi:342` | | `MRQ_BWMGR_INT` 83 |
| Its command "is this command known" | 1 | `abi:2328`; request `:2359` | | `BWMGR_QUERY_ABI` 1 |
| Its command that sets a rate: only asked whether known, never sent | 2 | `abi:2342` | | `BWMGR_CALC_AND_SET` 2 |
| Its command that sets a cap: only asked whether known, never sent | 3 | `abi:2351` | | `BWMGR_CAP_SET` 3 |
| Message: over-current alarms | 84 | `abi:343`; answer `:1931` to `:1934` | | `MRQ_OC_STATUS` 84 |
| Alarms in the answer | 24 | `abi:1919` | | `OC_ALARMS` 24 |
| Clock command: everything about a clock | 14 | `abi:1114`; answer `:1275` to `:1281` | | `CLK_GET_ALL_INFO` 14 |
| Bytes of a clock's name | 40 | `abi:1140` | | `CLK_NAME_BYTES` 40 |
| Parents listed at most | 16 | `abi:1141` | | `CLK_PARENTS` 16 |
| Flag: a change of the clock's rate or of its parent is denied | bit 30 | `abi:1124` to `:1130` | | `CLK_RATE_CHANGE_DENIED_BIT` 30 |
| Flag: a change of state is denied | bit 31 | `abi:1138` | | `CLK_STATE_CHANGE_DENIED_BIT` 31 |
| Clock command: highest rate at the lowest voltage | 16 | `abi:1116`; answer `:1297` | | `CLK_GET_FMAX_AT_VMIN` 16 |
| Rates asked with "round rate", GPU clock | 408, 510 and 612 MHz | design decision 13 of `orin-llm-speed-v1`: 612 MHz is what L4T ran | asked, never set here | `ROUND_FIRST_MHZ` 408, `ROUND_SECOND_MHZ` 510, `ROUND_THIRD_MHZ` 612 |
| Clock of the sensor's I2C controller | 49 | `dt-bindings/clock/tegra234-clock.h:111` | `soc-dts:3852` to `:3869`. T1 asks for it to be switched on whatever "is enabled" answers: that is only what was asked for earlier, and our board answered 0 on 2027-01-01 | `CLK_I2C2` 49 |
| Its reset | 29 | `dt-bindings/reset/tegra234-reset.h:41` | `soc-dts:3865` | `RESET_I2C2` 29 |

### The CPU's rate (T0)

Two reads of registers; nothing is written.

| Constant | Value | Primary | Also | In code, with `orin-rates` |
|---|---|---|---|---|
| CPU complex | 0x0e000000 | `soc-dts:4004` | | `CCPLEX_BASE` 0x0e000000 |
| Number N of a core: offset 0x2000, then 8 for each core counted through all clusters (cluster times 4, plus the core) | 0x2000 | `cpufreq:31`, `:30` | `:699` to `:703`: no step per cluster here | `CPU_N_OFFSET` 0x2000, `CPU_CORE_STRIDE` 8 |
| N is the low 9 bits | 0x1ff | `cpufreq:28` | | `CPU_N_MASK` 0x1ff |
| Counters of a core: 0x39000, then 0x10000 per cluster and 8 per core of it | 0x30000 + 0x9000 = 0x39000 | `cpufreq:34` to `:37`, `:193` | bits 63 to 32 count the reference, 31 to 0 the core, `:143` to `:148` | `CPU_COUNTERS_OFFSET` 0x39000, `CPU_CLUSTER_STRIDE` 0x10000 |
| Cores in a cluster | 4 | `cpufreq:194` | | `CPU_CORES_IN_CLUSTER` 4 |
| Reference the counters use | 408 MHz | `cpufreq:22`, `:354` | | `CPU_REFERENCE_MHZ` 408 |
| Reference counts between the two reads at least | 16000 | `cpufreq:196` | | `CPU_REFERENCE_COUNTS` 16000 |
| Step of the rate table | 50 MHz | `cpufreq:23`, `:650` to `:651` | | `CPU_STEP_MHZ` 50 |

### The pins and the I2C controller (T1)

The kernel reads the two pin registers and writes none. The controller is the variant `nvidia,tegra194-i2c`.

| Constant | Value | Primary | Also | In code, with `orin-rates` |
|---|---|---|---|---|
| Controller | 0x0c240000 | `soc-dts:3852` | | `I2C2_BASE` 0x0c240000 |
| Pin register of the clock line | 0x0c300000 + 0x2030 = 0x0c302030 | `pins:1893`; pin controller `soc-dts:3935` | | `PIN_I2C2_SCL` 0x0c302030 |
| Pin register of the data line | 0x0c300000 + 0x2040 = 0x0c302040 | `pins:1895` | | `PIN_I2C2_SDA` 0x0c302040 |
| Pin: function, 0 is I2C2 | bits 1 to 0, mask 0x3 | `pins:1893`, first function; `drivers/pinctrl/tegra/pinctrl-tegra.c:270` to `:273` | | `PIN_FUNCTION_MASK` 0x3 |
| Pin: output off (tristate) | bit 4 | `pins:1425` to `:1444` | | `PIN_TRISTATE_BIT` 4 |
| Pin: input on | bit 6 | same | | `PIN_INPUT_BIT` 6 |
| Pin: used by its function, not as a plain pin | bit 10 | `pins:1893`, the column before last; `drivers/pinctrl/tegra/pinctrl-tegra.c:316` to `:347` | | `PIN_FUNCTION_BIT` 10 |
| Registers | 0x00, 0x20, 0x2c, 0x30 | `i2c:33`, `:39`, `:42`, `:43` | | `I2C_CNFG` 0x00, `I2C_SL_CNFG` 0x20, `I2C_SL_ADDR1` 0x2c, `I2C_SL_ADDR2` 0x30 |
| Registers | 0x50, 0x54, 0x64, 0x68, 0x6c | `i2c:45`, `:46`, `:56`, `:57`, `:64` | | `I2C_TX_FIFO` 0x50, `I2C_RX_FIFO` 0x54, `I2C_INT_MASK` 0x64, `I2C_INT_STATUS` 0x68, `I2C_CLK_DIVISOR` 0x6c |
| Registers | 0x8c, 0x94, 0x98, 0xb4, 0xb8 | `i2c:104`, `:110`, `:113`, `:127`, `:133` | | `I2C_CONFIG_LOAD` 0x8c, `I2C_TIMING_0` 0x94, `I2C_TIMING_1` 0x98, `I2C_MST_FIFO_CONTROL` 0xb4, `I2C_MST_FIFO_STATUS` 0xb8 |
| Configuration written | 0x22c00: packets, new state machine, debounce 2, more than one master | `i2c:34` to `:37`, `:607` to `:700` | | `I2C_CNFG_VALUE` 0x22c00 |
| Own address answering switched off | bits 0x6, address 0xfc | `i2c:40`, `:41`, `:607` to `:700` | | `I2C_SL_CNFG_BITS` 0x6, `I2C_SL_ADDR1_VALUE` 0xfc |
| Divisor written | 0x4f0001: 0x4f above, 1 below | `i2c:65`, `:66`, `:1603` to `:1625` | | `I2C_CLK_DIVISOR_VALUE` 0x4f0001 |
| Timing written | 0x708: low 8, high 7; and 0x8080808 | `i2c:1603` to `:1625` | | `I2C_TIMING_0_VALUE` 0x708, `I2C_TIMING_1_VALUE` 0x8080808 |
| Clock periods per bit | 1360 = (low 8 + high 7 + 2 = 17) times (0x4f + 1 = 80) | `i2c:684` to `:687`, with the numbers of `:1603` to `:1625` | the kernel does not set the clock's rate: it reads it and refuses a bus faster than the limit below | `I2C_CLOCK_PER_BIT` 1360 |
| Fastest bus the sensor is read at | 360000 Hz | TI INA3221 data sheet (SBOS576), timing table: in fast mode (up to 400 kHz) the clock line must stay low for 1300 ns at least | our own choice below the sensor's 400 kHz: the timings written are the standard mode's, with the clock low for 8 of a bit's 17 periods, which is 1300 ns or more only up to 361 kHz. Whether the controller counts 8 or 9 periods was not found, so 8 is assumed. At the 100 kHz expected on the board this never matters | `I2C_FASTEST_HZ` 360000 |
| Empty both queues | bits 0x3 | `i2c:128`, `:129`, `:560` to `:586` | | `I2C_FLUSH_BITS` 0x3 |
| Load the configuration | bit 0, value 0x1 | `i2c:105`, `:588` to `:605` | | `I2C_LOAD_BIT` 0x1 |
| Status: packet done, no answer, bus lost | 0x80, 0x8, 0x4 | `i2c:59`, `:60`, `:61` | | `I2C_INT_DONE` 0x80, `I2C_INT_NO_ACK` 0x8, `I2C_INT_LOST` 0x4 |
| Interrupt of the controller, switched off by the kernel at the interrupt controller before the set-up | shared interrupt 26, which is number 58 | `soc-dts:3855` | UEFI's driver for the interrupt controller switches every shared interrupt off when it ends; the kernel makes sure | `I2C2_SPI` 26 |
| Status, all bits cleared before each packet | 0xffffffff | NVIDIA's UEFI driver does so, `TegraI2cDxe.c:333` in `edk2-nvidia` r36.4.0 | a set bit is cleared by writing it; Linux writes back the bits it saw | `I2C_INT_ALL` 0xffffffff |
| First word of a packet | 0x1f010: packet 1, controller 0xf, protocol 1 | `i2c:83` to `:86`, `:1136` to `:1185` | the controller number is the platform device's, `:1759`, which is -1 for a controller made from the device tree, so its four bits are 0xf: the word Linux sends on this board | `I2C_HEAD_0` 0x1f010 |
| Third word: signal at the end, repeated start, read | 0x20000, 0x10000, 0x80000 | `i2c:91`, `:92`, `:89` | | `I2C_HEAD_SIGNAL_END` 0x20000, `I2C_HEAD_REPEAT_START` 0x10000, `I2C_HEAD_READ` 0x80000 |
| Words of 32 bits waiting to be read | mask 0xff | `i2c:135`; counted in words, `:757` to `:766` | | `I2C_RX_WAITING_MASK` 0xff |
| After a message that got no answer, lost the bus or did not end | two bit times of waiting, the controller's reset, the whole set-up again | `i2c:1187` to `:1211`, with the set-up at `:1193` and the reset inside it at `:625`; the wait `:720` to `:726` | the kernel does the same after a message that ended without data, and waits in all four cases. The reset is message 20 for reset 29, as at the start. (Corrected on 2026-12-31: until the second read the reset was left out) | None: tested in `i2c.rs`, `after_a_failed_message_the_controller_is_reset_and_set_up_again` and `a_done_that_comes_late_is_not_taken_for_the_next_messages` |

**No bus clear.** After a lost bus Linux does one thing more than the row above: once the controller is reset and set up again, and only if the device tree does not name the bus as one with several masters (`soc-dts:3852` to `:3869` does not), it has the controller send 9 clock pulses and a stop condition, so that a device that holds the data line lets go (`i2c:1195` to `:1198`, `:1099` to `:1135`; the variant supports it, `i2c:1615`); our kernel does not do this, so if a device holds the line every look stays "unknown", after ten of them in a row the sensor is given up for that boot, and no rate is raised. The INA3221 lets go of the bus by itself when the clock line stays low for more than 28 ms (35 ms at most; TI data sheet SBOS576, electrical characteristics, "SMBus timeout", and section 7.5.1); that does not help if the clock line is high, and it was not seen on our board.

### The power sensor (T1)

The kernel only reads registers 0 to 8. It writes none, so the sensor keeps the settings it started with.

| Constant | Value | Primary | Also | In code, with `orin-rates` |
|---|---|---|---|---|
| Address | 0x40 | `arch/arm64/boot/dts/nvidia/tegra234-p3767.dtsi:86` to `:112`, channel 1 is `VDD_IN` | | `INA_ADDRESS` 0x40 |
| Configuration after power on | 0x7127 | `ina:58` | TI data sheet, register 0 | `INA_CONFIGURATION_AT_START` 0x7127 |
| Limit registers after power on | 0x7ff8 | TI data sheet, registers 7 and 8 | `ina:29`, `:30` | `INA_LIMIT_AT_START` 0x7ff8 |
| A value is the register shifted right by | 3 | `ina:242` | | `INA_VALUE_SHIFT` 3 |
| One step across the shunt | 40 µV | TI data sheet; `ina:311` to `:314` | | `INA_SHUNT_MICROVOLTS` 40 |
| One step of the supply | 8 mV | same | | `INA_BUS_MILLIVOLTS` 8 |
| Shunt | 5 mΩ | `tegra234-p3767.dtsi:98` | | `INA_SHUNT_MILLIOHMS` 5 |
| Register that is never read: reading it clears the alarm flags | 0x0f | `ina:37`; TI data sheet, register 0x0F | cannot be named in `ina3221::Register` | `INA_MASK_ENABLE_NEVER_READ` 0x0f |

## Target stages

For `orin-llm-speed-v1`, stages T2 to T5 (its design decisions 13 and 15): the few requests that change something. The constants are in `kernel/src/tegra234/raise.rs` and exist only with the feature `orin-rates`; the test `every_constant_of_the_target_stages_has_its_row` compares this section with them. `abi`, `cpufreq` and `soc-dts` are the Linux v6.12 files named in the section before (GPL-2.0), read for numbers and layouts only. `driver` means NVIDIA's open GPU driver, `os/linux/platform_ga10b_tegra.c` (GPL-2.0 header; OE4T's mirror of `linux-nvgpu`, branch `l4t/l4t-r36.4`), read for facts only. `nvpmodel` means the copy of `/etc/nvpmodel.conf` from our board, as `orin-llm-speed-v1`'s design.md quotes it. `slm` means SLM-OS, another bare-metal kernel for the Orin (`SLM-OS/SLM-Operating-System` at `7d639d1b883e1bc5e067c9f46d5a099a743feaf4`, MIT), read on 2027-01-01 for facts only. No code was copied. Nothing in this section has been sent to our board: every row is a board task still, and no kernel for the board holds a stage that sends one of them.

| Constant | Value | Primary | Also | In code, with `orin-rates` |
|---|---|---|---|---|
| Strap command "set a strap" | 1 | `abi:2936`; the request is three words, command, id and value, `abi:2942` to `:2949` | `driver:449`, with the id at `:450` | `STRAP_SET` 1 |
| Strap of the TPCs of GPC 0 | 3 | `driver:60` to `:61` | sent in `driver:446` to `:458` | `STRAP_TPCS_OF_GPC0` 3 |
| Its value in Linux's 15W mode: TPCs 2 and 3 off | 0xc | `nvpmodel`: `TPC_PG_MASK 252`, which is 0xfc; the low four bits are GPC 0's, `driver:651` to `:656` | the GPU showed two TPCs under Linux on our board (measured, L-units) | `STRAP_TWO_TPCS_OFF` 0xc |
| Units the GPU must show before its clock goes above 306 MHz | 2 | measured under Linux on our board in the 15W mode | none of NVIDIA's modes with a power budget runs four TPCs above 408 MHz | `GPC_UNITS_WHEN_RAISED` 2 |
| GPU core clock, the step between | 408 MHz | design decision 15 of `orin-llm-speed-v1`: a rate seen under Linux | asked with "round rate" at stage T0 | `GPC_STEP_MHZ` 408 |
| GPU core clock, the target | 612 MHz | measured under Linux on our board; `nvpmodel`: `GPU MAX_FREQ 612000000` | | `GPC_TARGET_MHZ` 612 |
| Memory, the target | 2133000 kHz | measured under Linux on our board, and on the bare board once by the power controller's own choice | the unit of the table of message 31, `abi:2085` to `:2101` | `MEMORY_TARGET_KHZ` 2133000 |
| CPU, the target | 1420800 kHz | `nvpmodel`: `CPU_A78_0 MAX_FREQ 1420800`; measured under Linux on our board | | `CPU_TARGET_KHZ` 1420800 |
| Unit of a memory floor: kB/s | 0 | `abi:2370` | what Linux sends, `drivers/memory/tegra/tegra234.c:1070` | `BWMGR_UNIT_KBPS` 0 |
| Unit of a memory floor: kHz | 1 | `abi:2372` | sent by `slm`, `kernel/drivers/emc_hold.c`, comment above `bpmp_emc_request` | `BWMGR_UNIT_KHZ` 1 |
| Client of a memory floor: the CPU's cluster 0 | 2 | Linux v6.12 `include/linux/tegra-icc.h:20`, `TEGRA_ICC_BPMP_CPU_CLUSTER0` (1 is "debug", 5 the GPU) | sent by `slm`, `kernel/include/bpmp.h:99` and `emc_hold.c`; measured there on an Orin Nano: the floor held through the boot | `BWMGR_CLIENT_CPU_CLUSTER0` 2 |
| Memory request "calculate and set", layout | command 2, then client, two bandwidths, the floor, and the floor's unit in one byte: 21 bytes | `abi:2379` to `:2399`, inside `abi:2425` to `:2432`; the answer is the memory's rate in Hz, `abi:2409` to `:2412` | `drivers/memory/tegra/tegra234.c:1038` to `:1097` | None: tested word by word in `raise.rs`. Client 2, unit kHz and the figure 2133000 are `Floor::CHOSEN`, task 8.6 of `orin-llm-speed-v1` |
| CPU rate, time to get to a new number | 300 µs | `cpufreq:41` | our kernel waits three times as long after each write before it believes the counters | `CPU_SETTLE_MICROSECONDS` 300 |
| CPU rate, the write | the rate number alone, as the whole 32-bit register of each core of the cluster | `cpufreq:133` to `:140` | the register's place: the section before | None: `raise::CpuPlan`, tested there |
| Strap, the answers a sender must expect | -22 wrong parameters, -19 not known, -13 not permitted | `driver:360` to `:367`; the numbers `abi:3937` to `:3947` | the driver goes on after the last two, `driver:484` to `:502` | None: printed as answered |

**What the files say beyond the numbers** (for the independent reader of task 12.1 of `orin-llm-speed-v1`, who has not read this yet):

- Linux's driver does not send one strap but four in a row: id 1 (the GPCs), id 2 (the FBPs), id 3 and id 4 (the TPCs of GPC 0 and of GPC 1), `driver:424` to `:458`, each with the mask it has computed, also when that mask is 0. Our kernel sends id 3 alone, as the owner's answer of 2026-12-31 permits: one message, one id, one value. So the FBP mask stays what the board starts with, where Linux had one FBP off.
- It sends them at the start of its "unrailgate" routine and switches the GPU's clocks on after them (`driver:484`, then `:507`). That routine is called from the driver's own resume path (`os/linux/module.c:1263`, reached from `:1377` on, same mirror and branch). Linux's framework for power domains switches a device's domain on before it calls the driver's resume: `drivers/base/power/domain.c`, `genpd_runtime_resume` (`:942`) calls `genpd_power_on` (`:969`), which reaches `drivers/soc/tegra/powergate-bpmp.c:149`, and only then the driver's resume (`:987`). So at each resume the straps go out **with the power domain on, and before the GPU's clocks**. (Read on 2026-12-31 in kernel 5.15.148, OE4T `linux-jammy-nvidia-tegra` `1a9075adac17`, GPL-2.0, facts only; this point was from memory before.)
- **That domain was off just before.** At suspend the framework switches the clocks off through the driver (`domain.c:897`) and then the domain (`:928`); the GPU's driver allows this by default (`platform_ga10b_tegra.c:744` to `:745`) and its probe ends by letting the GPU sleep (`driver_common.c:526` to `:536`). So Linux's strap normally meets a GPU whose power has just come back. On our board the domain has read "on" since the boot firmware.
- **Linux has a second path, with the domain normally off.** A write to `tpc_pg_mask` in sysfs (`os/linux/sysfs.c:1091`, `:1131`), which `nvpmodel` makes, sends the straps at once (`platform_ga10b_tegra.c:627`) and does not wake the GPU. The file of `nvpmodel` lists the GPU's `power/control` "on" after that write, not before. So the strap is sent in both states, and the files do not say at which of the two it takes effect.
- Not found: who releases the GPU's reset when its domain goes on. The driver's own reset routines for this chip have no caller in the files read.
- What the power controller answers for a domain's state is "the state of the power partition that has been successfully requested by the master earlier", and it "may not reflect the physical state" (`abi:1582` to `:1590`). On our board that answer has been "on" before our own request at every start (the row "State on" above): the boot firmware asked for it.
- **Our rule is stricter than Linux's order, and on today's board it does not let the strap go.** The owner's yes of 2026-12-31 holds "only before the GPU's power is on". The kernel asks for the domain's state before anything of a stage with the strap is changed, and again right before the strap; the client refuses the strap unless its last answer in this boot was "off" (`bpmp.rs`, `Client::change`; tests `the_strap_is_not_sent_while_the_gpus_power_reads_on_or_was_not_read`, QEMU boots `t4-power-on`, `t5-power-on`, `t4-power-later`). With the answer "on" the stage ends with nothing changed. Whether the strap may go while the domain reads "on", as Linux does at each resume, or whether the domain may be asked off first, is the owner's to decide (owner decision 22 of `orin-llm-speed-v1`); neither is built.
- What is not known either way: whether the boot firmware left the GPU's clocks on or its reset released. A strap is taken when the unit starts (next point), so that decides whether a strap sent then has any effect. The kernel reads the GPU's mask afterwards and does not use the GPU unless it shows exactly two TPCs.
- A strap "is sampled by a hardware unit during the unit's startup process" and holds "until the unit is restarted" (`abi:2921` to `:2924`). Nothing in the two files says that it is stored anywhere.
