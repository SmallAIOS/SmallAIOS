# Sources

Read on 2027-01-01 for facts only. Nothing is copied. "Excerpt" means that only a search result or a copy was read, not the original; such a number must be read again before something is built on it.

| # | Fact | Source |
|---|---|---|
| S1 | K26: 117,120 CLB LUTs, 234,240 flip-flops, 144 block RAMs of 36 Kb, 64 UltraRAMs of 288 Kb, 1,248 DSP slices. "256,200" is the number of system logic cells, a marketing unit, not LUTs | AMD DS987, table of fabric resources, copy: https://mm.digikey.com/Volume0/opasdata/d220001/medias/docus/7161/SM-K26-XCL2GI.pdf |
| S2 | K26 memory: 4 GB, 64 bit, 2400 Mb/s; 19.2 GB/s peak (calculated) | DS987 |
| S3 | K26 commercial grade: 0 to 85 °C, measured inside the chip | DS987 |
| S4 | Fabric memory ports run at up to 333 MHz | AMD DS925, copy |
| S5 | HP1 and HP2 share one port of the memory controller; HP0 and HP3 do not share with them | https://pure.manchester.ac.uk/ws/files/137731499/FPT19_paper_14.pdf ; AMD UG1085 (excerpt) |
| S6 | On a ZCU102, same chip family, other memory: 13.7 GB/s with three ports at 300 MHz and long bursts, far less with random access | same paper |
| S7 | A third party has ported CVA6 to the KR260 and reports Linux on it. Open draft, not merged; commit `ca8b3cafd2d12116a3bf0f47a3a39b548555de85`. We have not run it. It gives no LUT number | https://github.com/openhwfoundation/cva6/pull/3912 |
| S8 | That port: 66.667 MHz with 0.373 ns to spare; 13 ns closes with 0.09 ns; 12 ns misses by 0.08 ns and 11 ns by 0.52 ns, mostly on paths from the PMP address registers. Clock is a whole fraction of 1,000 MHz. Tested with Vivado 2022.2 only | S7 and https://github.com/planvtech/cva6/blob/kr260/corev_apu/fpga/kr260/README.md |
| S9 | That port: UART at 0x10000000 with registers 4 bytes apart, 32-bit access only; CLINT 0x02000000; PLIC 0x0C000000; memory from 0x80000000, 2 GiB, which the ARM side sees at 0x8_0000_0000; time counter at half the clock; Sv39 | same tree, `cv64a6_kr260.dts.in`, `ariane_soc_pkg.sv` |
| S10 | That port: one 64-bit port HP0; write-through data cache of 32 KiB; **only the first 1 GiB of memory is marked cacheable and executable** | same tree, `bd.tcl`, `rtl_cfg_pkg.sv` |
| S11 | That port loads over JTAG: ARM side to JTAG boot and reset, bitstream, PMU firmware, clocks and memory, program, release. No flash or SD card is used. A review notes that a too large image can wrap around and overwrite the ARM program | S7, README |
| S12 | That port's constraints file has no fan pin | same tree, `kr260.xdc` |
| S13 | The KR260's fan is driven through the fabric, package pin A12. An uncontrolled fan is reported to run at full speed | https://xilinx-wiki.atlassian.net/wiki/spaces/a/pages/1641152513/kria+k26+som ; https://www.hackster.io/ntavendale/basic-dma-on-the-kria-kr260-robotics-kit-bdbdfb (excerpts) |
| S14 | CVA6: Solderpad Hardware License 0.51, which allows treating the work as Apache-2.0. Single files carry others, for example Solderpad 2.0 on the cache configuration | `LICENSE` and file headers in the same tree |
| S15 | CVA6 about 47,114 LUTs, 60 block RAMs, 27 DSPs; Ara with two lanes 129,512 LUTs on top, 176,626 together, more than the whole K26 | https://dl.acm.org/doi/full/10.1145/3731125.3731136 (excerpt) |
| S16 | Saturn (Berkeley), integer-only, 256-bit registers, 128-bit datapath: 60,155 LUTs; with a Rocket core without floating point 82,858 | https://github.com/ucb-bar/saturn-vectors/pull/110 |
| S17 | Saturn-V (University of British Columbia), another design in spite of its name: 64-bit datapath, integer subset, 5,343 LUTs at 128-bit registers, up to 7,164 LUTs and 37 block RAMs at 16,384 bits. Vicuna, 64 bit: 8,581 LUTs, 72 MHz. No public source of Saturn-V was found | https://lists.riscv.org/g/sig-fp/attachment/181/0/2023_RISC_V_Summit_Europe_RVV_lite___FINAL.pdf |
| S18 | The pinned tree (S7, based on branch `main`) has no dispatcher for a vector unit. CVA6 removed `core/acc_dispatcher.sv` from `main` on 2026-10-23 in commit `306db18c437ee387fd3d27dd1680c6a9bc7da34c`; its message says the vector extension is now meant to come through CV-X-IF. The file is still on the old branch `master`. `core/cva6.sv:253` demands CV-X-IF for vectors | https://github.com/openhwfoundation/cva6/commit/306db18c437ee387fd3d27dd1680c6a9bc7da34c ; same tree as S9 |
| S19 | Comparison on a KV260, same module: LLaMA2-7B with 4-bit weights, 4.9 tokens/s, 78K LUTs at 300 MHz. A fixed accelerator, not a processor | https://arxiv.org/pdf/2502.10659 , tables I and II |
| S20 | The KV260 figure of 5.1 tokens/s for a 0.5B model is marked "based on co-simulation results" in its paper. It is not a board measurement and is not used here | https://arxiv.org/pdf/2504.17376 , table II |
| S21 | The RISC-V 8-bit dot product (Zvdot4a8i, formerly Zvqdotq) was not ratified in late 2026 | https://fprox.substack.com/p/risc-v-matrix-extensions |
| S22 | Vivado's free Standard Edition 2025.2 covers Kria modules without a licence file. WSL is not on the list of supported systems | https://docs.amd.com/r/2025.2-English/ug973-vivado-release-notes-install-license/Supported-Devices and `/Supported-Operating-Systems` |
| S23 | No open tool that makes a bitstream for this chip was found; openXC7 covers older families | https://github.com/openXC7 |
| S24 | Granite 350M: 352,379,904 parameters, 28 layers, 1,024 wide, 2,048 in the inner layer, 16 heads, 4 key and value heads, 100,352 tokens | `onnx-rt/tests/fixtures/granite-4.0-350m/config.json`, `docs/benchmarks/granite-cpu-m0.md` |
| S25 | That port's core: 8 PMP entries, 32 KiB data cache with lines of 128 bits, CV-X-IF on, vectors off | same tree as S9, `rtl_cfg_pkg.sv` |
| S26 | CV-X-IF in that tree: a result holds hart, id, data, register and write enable, a refusal nothing more (`core/include/cvxif_types.svh`). A refusal becomes an illegal-instruction fault at issue (`core/issue_read_operands.sv:279-286`). "Commit" is sent together with issue and a kill never (`core/cvxif_issue_register_commit_if_driver.sv`). No signal for waiting stores or translation. A fence retires when store buffer and write buffer are empty, and flushes what came after it (`core/commit_stage.sv:311-315`, `core/cva6_pipeline.sv:1034`, `core/controller.sv:120`). No `vl`, `vtype` or `vlenb` in `core/csr_regfile.sv`. Read, not run | https://github.com/planvtech/cva6/tree/ca8b3cafd2d12116a3bf0f47a3a39b548555de85 |
| S27 | Bus errors in that tree: passed on for loads, tied to zero for stores and atomics (`core/cache_subsystem/cva6_hpdcache_if_adapter.sv:197, 528, 538`). Outside invalidation of the data cache is tied to zero on AXI (`cva6_hpdcache_subsystem.sv:664-668`). The PMP gives faults with address for loads and stores (`core/pmp/src/pmp_data_if.sv`). OpenSBI's default domain opens the full address space to S-mode except its own memory; domains can be described in the device tree | same tree; https://github.com/riscv-software-src/opensbi/blob/v1.3/docs/domain_support.md |
| S28 | That port's boot ROM sets the serial port with a clock fixed at build time, prints, and passes its own device tree in `a1`; after a change of the clock, ROM and bitstream must be built again | same tree, `corev_apu/fpga/src/bootrom/startup.S`, `src/main.c`; README, section Clock |
| S29 | That port's load script switches to JTAG start mode and resets the whole ARM side, without a look at what runs there | same tree, `corev_apu/fpga/kr260/scripts/kr260_ps.tcl:91-92` |
| S30 | The KR260 starts its boot firmware from flash on the module and its system from the SD card | AMD UG1092 (excerpt): https://ch.farnell.com/site/binaries/content/assets/common/product-family-documents/amd-kria-k24-k26/kria-kr260-robotics-starter-kit-user-guide.pdf |

## Not established

- Whether Vivado 2025.2 builds the port. (2026.1 does, and CVA6's size on the KR260 is measured: `design.md` D6.)
- Memory speed from the fabric on this board, and how fast JTAG loads a model.
- What the fan does under a design that does not drive its pin.
- Whether the time counter can be read from S-mode on CVA6 directly or through the firmware.
- How to keep memory away from the board's stock Linux without changing its SD card.
- AMD's own wording that a plain bitstream load touches neither eFuses nor key memory; the loading path used here contains no such command.
- Whether the module's boot firmware writes to its flash by itself at a start, with or without a card. It starts at every power-on, also without this project.
- Whether a read at HP1 always sees a write at HP0 that has been answered before.
- Whether 8 PMP entries are enough for firmware, window and devices.
