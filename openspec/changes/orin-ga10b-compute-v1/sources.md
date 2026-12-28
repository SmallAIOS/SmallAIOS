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
| `nvgpu` | NVIDIA's kernel driver in L4T r36.4.4 `public_sources.tbz2` (SHA-256 begins `cd4fa3bd`); same as OE4T `linux-nvgpu`, branch rel-36, `a4145c7b`. Paths below start at `drivers/gpu/nvgpu/`; `hw/` means `include/nvgpu/hw/ga10b/` | MIT, checked per file. All 33 `hw/` headers carry the MIT text | Primary for registers. Files with a GPL header are used for facts only |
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
| Size of the region | 64 MiB | our choice, design decision 7 | | `REGION_MIB` 64 |
| Its alignment | 2 MiB | our choice, design decision 7 | | `REGION_ALIGN_MIB` 2 |
| Guard band on each side, at least | 1 MiB | our choice, design decision 7 | | `GUARD_MIB` 1 |
| Address that nothing of it reaches | 0x280000000 | our choice, design decision 7: nobody has shown the GPU above it | | `REGION_BELOW` 0x280000000 |

## GPU registers, steps 3 to 8

Known now, each to be checked again when the code for its step is written. The rest of a step's registers get their rows then; this is part of each step's tasks.

| Constant | Value | Primary | Step |
|---|---|---|---|
| Bus error interrupts | 0x1140 | `hw/hw_bus_ga10b.h:99`; value 0x9c0001fc in both projects | 3 |
| Block enable, device enable | 0x200, 0x600 | `hw/hw_mc_ga10b.h:67`, `:73` | 3 |
| Memory flush page | 0x100c10 | `hw/hw_fb_ga10b.h:202` | 3 |
| Memory unit debug pages | 0x100cc8, 0x100ccc | `hw/hw_fb_ga10b.h:87`, `:94` | 3 |
| GSP core base, RISC-V base, reset | 0x110000, 0x111000, 0x1103c0 | `hw/hw_pgsp_ga10b.h:63`, `:62`, `:64` | 4 |
| GSP lockdown state | 0x1100f4 bit 13 | `hw/hw_pgsp_ga10b.h:127`; `hw/hw_falcon_ga10b.h:123` | 4 |
| Mailboxes 0 and 1 | base + 0x40, + 0x44 | `hw/hw_falcon_ga10b.h:70`, `:71` | 4, 5 |
| RISC-V control, boot result, boot configuration | base + 0x388, + 0x65c, + 0x668 | `hw/hw_priscv_ga10b.h:62`, `:65`, `:69` | 4, 5 |
| Boot result: pass, fail | low bits 3, 2 | `hw/hw_priscv_ga10b.h:68`, `:67` | 4 |
| PMU mailbox 1, lockdown state, reset | 0x10a044, 0x10a0f4, 0x10a3c0 | `hw/hw_pwr_ga10b.h:108`, `:115`, `:264` | 5 |
| PMU log ring read position | 0x10a83c | `hw/hw_pwr_ga10b.h:162`, queue 7; `ewokos` notes | 5 |
| PMU address prefix | 0x8060000000000000 | both projects | 5 |
| FECS signed mark | 0x409280 reads 0xaf88 | `ewokos` only | 5 |
| FECS control, mailbox | 0x409130, 0x409800 | `hw/hw_gr_ga10b.h:472`, `:571` | 5 |
| Page table entry bits: valid 1, memory type 6, volatile 8, read-only 0x40 | | `hw/hw_gmmu_ga10b.h` | 6 |
| Page table invalidate | 0x100cb8, 0x100cbc | `hw/hw_fb_ga10b.h:77`, `:81` | 6 |
| GPU cache: flush, invalidate, flush dirty | 0x70000, 0x70004, 0x70010 | `hw/hw_flush_ga10b.h:80`, `:62`, `:68` | 6 |
| Device table size, rows | 0x224fc, 0x22800 | `hw/hw_top_ga10b.h:80`, `:84` | 6 |
| Channel memory: instance block 4 KB, fixed part 512 B | | `hw/hw_ram_ga10b.h:116`, `:117` | 6 |
| Doorbell | 0xb80000 + 0x30090 | `hw/hw_func_ga10b.h:62`, `:63` | 6 |
| Runlist submit, preempt, disable | runlist base + 0x80 to 0x88, 0x98, 0x94 | `hw/hw_runlist_ga10b.h:138` to `:155` | 6 |
| Memory fault: address, information, status | 0x100e4c to 0x100e60 | `hw/hw_fb_ga10b.h:228` to `:249` | 6 |
| Graphics engine status, interrupts, exceptions | 0x400700, 0x400100, 0x400108 | `hw/hw_gr_ga10b.h:134`, `:66`, `:94` | 7 |
| Shader fault and its address | 0x504730, 0x504738 | `hw/hw_gr_ga10b.h:974`, `:996` | 8 |
| Launch: descriptor address, start | 0x02b4, 0x02c0 | `clc7c0.h:441`, `:456` | 8 |
| Wait for idle, invalidate caches, report | 0x0110, 0x021c, 0x0168 | `clc7c0.h:52`, `:299`, `:121` | 8 |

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
