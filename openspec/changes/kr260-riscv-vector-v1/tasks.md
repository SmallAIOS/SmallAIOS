# Tasks

"Board session" marks work that needs the owner at the board. All sessions follow `specs/kr260-board-safety`. "QEMU change" is `riscv-granite-vector-v1`.

## 1. Decisions and licences (PC)

- [x] 1.1 Put O1 to O6 to the owner; verify each answer is recorded in `proposal.md` with its date. Nothing below starts without the answers it needs
- [ ] 1.2 List the licence of every file of CVA6, the KR260 port and their vendored parts that the build uses; verify the list covers the build's own file list, and the owner sees every one that is not Solderpad, Apache, BSD or MIT
- [ ] 1.3 Create `hw/riscv-vector/` with `VERSION`, pins with checksums and a fetch script; verify a wrong checksum stops it, and that a check refuses committed bitstreams, vendor files and forbidden script commands

## 2. G0: the scalar design builds (PC, needs O1 and O2)

- [ ] 2.1 Build the public port unchanged, with the pinned Vivado; verify timing at 66.667 MHz and record LUTs, block RAM and DSP by part. (2027-01-01: a trial build did this with Vivado 2026.1, figures in `design.md` D6. Open until the version, the sources and the toolchain are pinned by task 1.3 and the build is repeated from the pins.)
- [ ] 2.2 Apply our configuration: 2 GiB cacheable, window borders with their error register, design version register, fan pin; remove the crossbar ports we do not use and look for a smaller atomic unit (D6: the trial build left 14,728 LUTs); verify the build is inside the budget with room for the vector unit, and compare the device tree with QEMU's
- [ ] 2.3 Replace the port's boot ROM by an own one that touches no device and starts at the first address of the ROM (no build-id note before it, D6) and jumps to the firmware with the hart number in `a0` and the loader's device-tree address in `a1`; verify in simulation that the same design starts with the trees for 33.333 and 66.667 MHz and the serial text is readable at both
- [ ] 2.4 Record G0. If the scalar part leaves less than 15,000 LUTs below the ceiling, stop and bring the owner the choices of `design.md` D6

## 3. G1: simulation and ARM program (PC, needs O4 and groups 1 to 3 of the QEMU change)

- [ ] 3.1 Simulate the design with Verilator, firmware and the kernel image that passed in QEMU; let the firmware open only the window and the devices to the kernel, with the 8 protection entries; verify "Boot complete.", ticks, the kernel's fault line with the right address for a load, a store and a jump outside the window, and with protection left open that the border stops a store and keeps its address
- [ ] 3.2 Write the ARM program (serial, temperature, error register of the border, reset) in Rust, in on-chip memory; verify with host tests for its limits and by its link map that no section or mapping touches the upper memory; look up whether the chip's protection units can enforce it
- [ ] 3.3 Write the load script with size checks, read-back checksums and the typed confirmation; verify with a dry run, that the confirmation asks whether the SD card is out and U-Boot's prompt is there, and that it refuses a too large image, a failed timing report and an untested design
- [ ] 3.4 Set reset in simulation while both ports are busy, many times; verify no transfer is left and the kernel boots again
- [ ] 3.5 Answer with the tiny model in simulation; verify the reference tokens, record cycles by operator, and replace the assumed cycles in `design.md` D12 by them. If the sober figure falls below 0.2 tokens/s, ask the owner before group 6
- [ ] 3.6 Independent review of groups 2 and 3 with the board rules in hand; verify every confirmed finding is fixed before the first session

## 4. G2 and G3: text and tick (board, needs O3)

- [ ] 4.1 **Board session 1, nothing of ours loaded:** board starts its own system; JTAG is found, without a reset through it; fan, temperature and power at rest recorded; system shut down cleanly before the power is cut; power on again; verify the board is as before. Then shut down, take the SD card out, start without it, and write down what the boot firmware does and how it is stopped
  All later sessions begin with the card out. It goes back only after power-off, for the check that the board is as before
- [ ] 4.2 **Board session 2:** load at 33.333 MHz; verify the fan turns, temperature lines come, the stop limit works with a lowered limit, a planted store past the window is reported, and the kernel prints its start messages (G2)
- [ ] 4.3 **Board session 3:** 10 minutes of heartbeat at 33.333, then at 66.667 MHz; verify none is missing and the time is right within 1 % (G3); power off and on, and verify the board is as before

## 5. G4 and G5: memory and tiny model (board)

- [ ] 5.1 Write the memory test and a small reader in the fabric for the second port; verify in simulation that a planted error is found at the right address
- [ ] 5.2 **Board session 4:** memory test of the window at both clocks, read speed of both ports, JTAG speed with 64 MB, and many times a write by the core, a fence and a read of the same address at the second port; verify no error and no old value, and record the speeds beside the calculated ones (G4)
- [ ] 5.3 **Board session 5:** tiny model, scalar; verify the reference tokens and record cycles by operator (G5)
- [ ] 5.4 Calculate anew what Granite will take, from the measured numbers; verify the estimates in `design.md` D12 are corrected, and ask the owner whether to go on if the sober figure falls below 0.2 tokens/s

## 6. Vector unit: attachment (PC, needs O5 and tasks 6.1 and 6.3 of the QEMU change)

- [ ] 6.1 Confirm that Granite keeps its answer with 8-bit activations; verify the record of the QEMU change exists. If not, stop: the unit needs another design
- [ ] 6.2 Spike: attach a small unit (length setting, one load, one add, one multiply-add) through CV-X-IF with the three changes of `design.md` D5; verify in simulation, with interrupts and fences at random moments: every instruction takes effect once; a load outside the window and one with translation on fault with cause and address; a load after store and fence sees the store; the greatest length is returned; reading `vlenb` traps. Record the size of the changes to CVA6. If they are not enough, stop and bring the owner the choices of D1 and D5

## 7. Vector unit: the real one (PC)

- [ ] 7.1 Implement the instruction list with a 128-bit datapath; verify against the reference model with random programs, lengths and alignments, and that every unlisted vector instruction traps
- [ ] 7.2 Implement the weight port with long bursts, and border check; verify order after a fence with random delays and with loads that start or end outside
- [ ] 7.3 Compare register lengths of 256, 512 and 1024 bits in simulated cycles and built size; verify the choice and its numbers are recorded in `design.md`
- [ ] 7.4 If O6 is yes, add the dot-product instruction, and its form of the product to the same kernel image, chosen by an own string in the device tree; verify in simulation equal sums and tokens with and without it, that without the string it is never executed, and that the image still passes in QEMU
- [ ] 7.5 Run rows of the real model and the tiny model in simulation; verify exact sums and reference tokens
- [ ] 7.6 Build the whole; verify timing at 66.667 MHz and the budget. Run lint and simulation of our RTL in CI
- [ ] 7.7 Independent review of groups 6 and 7; verify every confirmed finding is fixed before the next session

## 8. G6 and G7: vectors and Granite (board)

- [ ] 8.1 **Board session 6:** new design through G2 to G4 again, then the tiny model with vectors at 33.333 and 66.667 MHz; verify the reference tokens (G6), cycles by operator and temperature
- [ ] 8.2 **Board session 7:** Granite 350M with 8-bit weights and the recorded question, with RVV 1.0 instructions, and if O6 is yes again with the dot product, same kernel image; verify the tokens equal the reference (G7), heartbeats and temperature lines go on, and the board is as before after power-off
- [ ] 8.3 Write `docs/benchmarks/granite-kr260-riscv.md` with measured numbers beside the estimates; verify every number against the serial log
- [ ] 8.4 Write the steps to repeat it; verify the owner can follow them alone

## 9. Integration checks

- [ ] 9.1 Run formatting, lints, the default test group and the RISC-V QEMU tests with the final kernel; verify all pass
- [ ] 9.2 Run `openspec validate kr260-riscv-vector-v1 --strict`; verify it reports valid

## Workflow follow-up

- Separate changes, if wanted: 100 MHz; 4-bit weights with a wider datapath; an own machine-mode firmware in Rust; the ratified dot-product instruction.
