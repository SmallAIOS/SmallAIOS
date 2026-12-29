# Tasks

Each board run is attended by a person who can cut the power. The details of every step (limits, risk, stop action) are in the ladder in `design.md`. A later group starts on the board only after the group before it has passed there.

## 1. First board visit: steps 0 to 2

No signed firmware, no GPU memory access.

- [x] 1.1 Add the module `arch/nvidia/src/tegra234` with the register trait, the lists of permitted registers for step 2, and the check that compares constants with `sources.md` in both directions; add its tests to the CI test matrix; verify the check fails for a missing row, a changed value and an unused row
- [x] 1.2 Extend the power controller client: GPU power on, power state, rounded rate, is-enabled, and the GPU clocks and rates of design decision 3; verify with host tests each message word by word, and that power off, clock off, GPU reset and rates above 408 MHz are refused without sending. (There is no request type for "clock off", so nothing can send it; the test lists every command that can be sent)
- [x] 1.3 Lend the monitor's client to the GPU code, one request at a time; verify with host tests that temperature readings go on between requests and that a broken channel ends the GPU step
- [x] 1.4 Write steps 1 and 2 as hardware-independent code with a simulator of power controller and registers; verify every refusal, all bits set, 0xbadfxxxx, wrong chip, each wrong fuse, a ring that fails or never ends, WPR1 zero or overlapping, and that no register is accessed before power and clocks were granted
- [x] 1.5 Map the 16 MiB window; verify the entry arithmetic with host tests (all empty, all mapped, mixed, block, table below), and in QEMU that a device window gets mapped and a partly mapped one is left alone
- [x] 1.6 Read `\gpu\step.txt` before leaving UEFI; verify with host tests for missing, empty, too long, "2x", "-1" and "99", and in QEMU that no file means no GPU work
- [x] 1.7 Wire it into the Tegra234 image behind a build feature that is off by default: start after work is accepted, `>>` lines, 20-second countdown, 3-second total for step 2; verify in QEMU, where no GPU node exists, that step 1 says so and the kernel boots on; verify an image without the feature is unchanged in size and behaviour
- [x] 1.8 Write the baseline script for L4T: L4T version, driver log, GPC and TPC layout, GPU rates, and the firmware copy with checksums; verify against a recorded directory, a changed file, a missing file and a `.deb`; verify it writes nothing outside the target directory
- [x] 1.9 Independent review of 1.2 to 1.7 with the question "which access could come before its power, clock or mapping?"; verify every confirmed finding is fixed before the visit (2026-12-28, four reviewers and a second look at each finding: no access comes before its power, clock or mapping. Fixed: a lost temperature after the power request now switches the board off; the gate is asked again after the countdown; WPR1 before the TPC count; the serial port is emptied before each `>>` line; no login name in the L4T report; CI builds the board image; visit sheet. Refuted: an asynchronous error at EL1, which on this board goes to EL3)
- [ ] 1.10 Write the visit sheet in the board guide: what to bring, what each line means, when to cut the power, licence terms and the exclusion; verify the owner can follow it (written; open until the owner has read it)
- [x] 1.11 **On the board, attended, one visit:** step 0 in L4T (skipped if it does not start), then one SmallAIOS boot with the limit at 2; verify chip identity, fuses, layout and WPR1 on serial, then two minutes of heartbeats with normal temperature; record all values and add a "seen on our board" column to `sources.md` (2026-12-28: all as expected, 133 heartbeats after it at 41.0 to 41.5 °C, none missing; the first start of step 2 on a board)

## 2. Firmware files and preparation: step 3

- [x] 2.0 Set a GPC clock's rate and read it back before the clock is enabled, because its preset is 918 MHz (design decision 4); keep the old order only if the power controller refuses; verify both ways in the simulator, then on the board with the step 3 visit. (2026-12-28: step 1 of the same boot said `enabled=0`, and the power controller took the rate before the clock was on. 306 MHz read back before and after; the clock never ran at its preset)
- [x] 2.1 Make the UEFI file reader general in directory and file list, and read the firmware against checksums in the kernel; verify in QEMU with stand-in files: good, one changed byte, short, missing, extra file
- [x] 2.2 Add the CI check that no firmware file is in the repository, by name and by checksum; verify with a renamed stand-in
- [x] 2.3 Reserve the GPU memory region with guard bands below 0x280000000; verify in QEMU that heap, model, kernel and display memory never overlap it, and that a changed guard is found
- [x] 2.4 Write the netlist parser. It checks the whole file and gives out regions 48 to 51 only; region 6 must be absent; registers that hold a memory address are refused. The content of regions 4, 5, 7, 28 and 34 is for group 6. Verify with the owner's file on the PC, and with cut, altered and random input that it never reads outside the file or yields an address outside the permitted blocks. (2026-12-28: also every single changed bit in header, table and gaps is refused)
- [x] 2.5 Write step 3 with rows in `sources.md` for each new register, without channel unit, cache set-up and clock gating (design decision 17); verify order, limits and poisoned read-backs in the simulator, and by review against NVIDIA's MIT files
- [x] 2.6 On the board, attended: step 3; verify that it ends with `done`, and record device table, engine clocks, times, error flags and refused writes, by list and entry and not by value. Not part of it: reading the list registers back. That comparison is not written; it is the first thing to add if step 5 fails (design decision 17). (2026-12-28: `done` at the first try. 20 rows, reset number 12, six engine clocks 0x22040044, reset 28 µs, idle after 2 µs, no error flag, no refused write, guards unchanged. From a cold start 34.8 °C at the end of the step, 38.3 °C and levelling off 140 seconds later, 164 heartbeats without a gap)

## 3. Signed loader: step 4 (G2)

- [x] 3.1 Build the firmware image for the loader; verify layout, sizes, that the three addresses handed over lie in the GPU region and the four loader addresses in WPR1, with a separate walker, with a second builder written by somebody else from the tables, with the owner's files and with damaged ones. (2026-12-28: both builders agreed at the first comparison, field by field, with stand-ins and with the owner's files)
- [x] 3.2 Add cache clean and invalidate by address; verify the line arithmetic with host tests and the calls in QEMU. (Done with group 2, before 2.5: step 3 gives the GPU its first memory. QEMU has no caches, so there only the instructions are tried, and the script checks which memory the kernel cleans and invalidates, and that the image holds `dc civac`. That it works on the board's caches is not shown)
- [x] 3.3 Flush the path to memory twice (0x70000), then write the loader start, once in a boot and without a retry (design decision 18), and the terms-of-use line; verify in the simulator each result code, a boot ROM failure, error answers that look like a pass, every wait that never ends, a second start that cannot happen, writes that show only after the flush, and a full report after every failure; verify the same on the real page tables in QEMU
- [x] 3.4 Independent review: which memory can the firmware reach, and is any of it ever reused; verify findings are fixed before the visit. (2026-12-28: no memory is reused, and nothing starts the core twice. Six findings, all fixed: no report after a stray write or a stuck flush, nothing said about the PMU after a pass, step 4 went on after an unclean step 3, one change of the image hid others, two times on the visit sheet, and a PMU that was started and is still locked. No SMMU contains the GPU, so what the firmware wrote outside the guards and the 4 MiB cannot be seen)
- [x] 3.5 On the board, attended, from a real cold start (ten seconds without power): step 4; verify boot ROM pass, result zero and intact guards; record the times, the flags that the loader left, mailbox 1, the PMU's core, boot ROM result and state before and after, the sizes of the GSP's memories, its state before the reset, how it reached memory, and whether our copy of the image changed. On failure record the whole report. (2026-12-29: passed at the first try, gate G2. Boot ROM pass after 1.1 ms, ACR halted after 18.4 ms with result 0, no error flag, guards, image and the memory behind it unchanged, no heartbeat missing, 34 °C. All values are in `sources.md`. The kernel said `THE PMU IS NOT AS BEFORE` for one bit, "memories being cleared", so the owner cut the power after `done`; the two minutes of heartbeats afterwards were not run)

## 4. PMU, FECS and GPCCS: step 5 (G3)

- [x] 4.1 Set the cache management bits (0x17e2b4) and the atomic mode, allowed only after the loader; build and check the PMU's memory and page tables; write PMU start, messages and log ring; verify with a simulator: a log that waits for its reader, wrong length, wrong order, no answer, and a PMU that never opens. (2026-12-29, not on the board: memory by a builder and a walker that share no value, tables from 5.1; registers that close in the middle of a round; no gap between two temperature checks above 100 ms, with 27 ms counted for each line on serial)
- [x] 4.2 Write the start of FECS and GPCCS, the question for the size of a context, the report, and the watch until the power is cut; verify order and failure codes in the simulator, and the whole on the real page tables in QEMU. (2026-12-29, not on the board. Two independent reviews: the watch passed when the PMU was never open again, looked at the guards without the GPU's cache flushed, and never at the cores of FECS and GPCCS; a PMU that closed at the wrong moment could lose its first message or a command. All fixed, each with a test)
- [x] 4.3 On the board, attended, from a real cold start: step 5; verify the ready signals, the size of a context and two quiet minutes; record log text, times, the PES masks, FECS's signed mark before and after, clocks and temperature, the cores of FECS and GPCCS in the watch, and whether the PMU ever closes itself when it has nothing to do

## 5. Copy: step 6

- [x] 5.1 Write the GPU page table builder and the independent walker; verify with random layouts that both agree, that unregistered memory is refused, and that a single flipped bit is found. (2026-12-29, on the PC only: 96 random layouts; each of the 229,376 bits of one set of tables changed once and found; 20 deliberate mistakes in builder and walker each noticed by a test. Not included: the invalidation of the GPU's table cache, which came with 4.1, and a type for memory outside our region, which 5.2 added)
- [x] 5.2 Write channel, runlist (with + 0x300 and + 0x28 of its base) and copy commands, reading the units from the device table; verify every structure byte by byte against hand-made references. In three parts: (a) device table, choice of the engine, register list with rows in `sources.md`; (b) structures, both forms of the command, their second reader, high memory; (c) submit, two stages, comparison, the three cases chosen by `\gpu\copy.txt` (2026-12-29, not on the board: structures compared byte by byte with references made by hand; the second reader states every number again in decimal; a second launch form, EwokOS's, chosen by `\gpu\launch.txt`. What the plan had otherwise is in decision 20)
- [x] 5.3 Write stopping a channel and the fault report; verify order and limits in the simulator, and in QEMU against a stand-in that walks the kernel's real structures (2026-12-29, not on the board: a failure at each stage, each wait at its limit, no gap between two temperature checks above 100 ms; 120 boots in QEMU, 18 of them for step 6)
- [x] 5.4 Independent review of 5.1 to 5.3 and 5.6; verify findings are fixed before the visit (2026-12-29: two independent reviews, nothing that blocks, three findings that could have failed a good run: an error answer in a wait, read-backs that prove nothing, and events of the second PBDMA. All true findings are fixed, each with a test that fails without the fix. One was not true: NVIDIA's driver for this chip has no hold time for the reset of the copy engines. Decision 20 has the rules that came out of it)
- [x] 5.5 On the board, attended, one boot each: copy in low memory (`copy.txt` = 1); copy without cache cleaning (2); copy from above 0x280000000 (3), the second and third only after a pass of the first; verify data and guards and record the two open answers
- [x] 5.6 Write the probe after step 6 (design decision 21), off by default; verify in the simulator: all registers answer, none does, flags that stay, a message of the PMU's, too hot meanwhile; and in QEMU. (2026-12-29, not on the board)

## 6. Compute channel: step 7

- [x] 6.1 Write context buffers and the first context image; verify sizes and layout with host tests. (2026-12-29, on the PC only, and no register is written: (a) rules for the five lists of the netlist file, accepted with the owner's file; (b) the 34 buffer writes and the 60 floorsweeping writes, as data; (c) image, header and the changes in the copy, with a second reader; (e) the channel's memory and its two marks. FECS writes the image itself, so in the tests a stand-in does. Design decision 22)
- [x] 6.1a Write the register part of step 7, rows 0 to 55 of its plan: the registers asked first, the lists with their waits, the 34 and the 60 writes, FECS's bind and save, submit on the graphics runlist, limits and report; verify order, limits and each failure in the simulator, and in QEMU. (2026-12-29, not on the board: the simulator starts with the values that the probe read; each read of the step gives one error answer in turn, and each register none at all, against a table of which may end it; 13 boots in QEMU. These found a stack that was too small, which no host test can see. Decision 22 has what is otherwise than planned)
- [x] 6.1b Independent review of 6.1a; verify findings are fixed before the visit. (2026-12-29: three reviews, for registers, memory and verdicts, none with a blocking finding. All thirteen findings are fixed, three of them important: settings that were judged by their read-back, two addresses for the GPCs that nobody compared with ours, and a wrong text for mark C1. Decision 22 has the rules)
- [ ] 6.2 On the board, attended, from a real cold start: step 7; verify the context size, FECS's five marks and both marks of the channel; record all times, the value of each register asked first, new error words, and what the chip wrote into the channel's own image

## 7. First kernel: steps 8 and 8b

- [x] 7.1 Make the Rust kernel crate with the wrappers for shared memory, barrier and fused multiply-add, and `vectorAdd`; verify on the build PC's GPU (`sm_86`) against the CPU
- [x] 7.2 Write the kernel build script: Rust to PTX, `ptxas` to image, manifest; verify two clean builds give the same checksum, a wrong version of either tool is refused, and PTX with a call, or with another number of barriers than declared, is refused
- [x] 7.3 Write the image parser and the launch descriptor; verify with random and damaged images, and each descriptor field against NVIDIA's class header. (`image.rs`, `launch.rs`, `launch_walk.rs`. The test of our real image is run by hand, since no image may be in the repository. A kernel with shared memory is refused at the launch until its sizes in the descriptor have a source: before step 9)
- [ ] 7.4 Write the finish sequence of design decision 14; verify the command order with host tests. (Done on the PC: the commands, `launch_commands.rs`, and the CPU's half, `finish.rs`, behind a trait. Open: that trait on the window, with the limits of step 8 and a test in the simulator, once step 7's channel is there)
- [ ] 7.5 On the board, attended: `vectorAdd`, then the long kernel that writes last; verify all results over 100 launches
- [ ] 7.6 On the board, attended: the endless kernel; verify it stops within 10 seconds and `vectorAdd` works afterwards, or record that it does not and that the board switched off

## 8. Matrix product: step 9

- [ ] 8.1 Write the power plan for steps 9 to 12 against the 44 W supply: expected draw per stage, how it is measured, when to go back; verify each stage stays at or below 35 W
- [ ] 8.2 Write the BF16 matrix-vector kernel in Rust; verify on the build PC's GPU with block sizes 1, 64 and 256 against the CPU
- [ ] 8.3 On the board, attended: 60 seconds with the gate between launches at 306, then 408 MHz; verify the error limit and record speed and temperature

## 9. Granite: steps 10 and 11

- [ ] 9.1 Write the remaining kernels in Rust, with vectors shared with the CPU; verify each on the build PC's GPU, then alone on the board; name any that needs `nvcc` and why
- [ ] 9.2 Write the direct Granite session on the GPU, behind the boundary of `llm-operator-contract-v1` if it exists by then; verify one layer against the CPU within the tolerance
- [ ] 9.3 On the board, attended: Granite 350M answers the reference prompt; verify the tokens equal the reference and record speed, rates and temperature in `docs/benchmarks`

## 10. Speed: step 12

- [ ] 10.1 Extend the power controller client for the memory rate message; verify its encoding and that only listed rates are sent
- [ ] 10.2 On the board, attended, one change per run: memory rate, GPU rate up to 918 MHz, batched prompt, tensor cores; verify beforehand that the measured power of the stage is at or below 35 W, then that tokens still match and temperature stays below 85 °C

## 11. Finish

- [ ] 11.1 Record what an open assembler in place of `ptxas` would take, its terms and its support for this GPU, as a note for a later change; verify every claim names a source we may use
- [ ] 11.2 Update board guide, `CLAUDE.md` and the roadmap; verify the documentation builds
- [ ] 11.3 Run formatting, lints, the default test group and all QEMU boots; verify all pass
- [ ] 11.4 Run `openspec validate orin-ga10b-compute-v1 --strict`; verify it reports valid
