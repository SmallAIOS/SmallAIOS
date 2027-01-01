# Tasks

"Board session" marks work that needs the owner at the board. All sessions follow `specs/kr260-board-safety`. "QEMU change" is `riscv-granite-vector-v1`.

## 1. Decisions and licences (PC)

- [ ] 1.1 Put O1 to O6 to the owner; verify each answer is recorded in `proposal.md` with its date. Nothing below starts without the answers it needs
- [ ] 1.2 List the licence of every file of CVA6, the KR260 port and their vendored parts that the build uses; verify the list covers the build's own file list, and the owner sees every one that is not Solderpad, Apache, BSD or MIT
- [ ] 1.3 Create `hw/riscv-vector/` with `VERSION`, pins with checksums and a fetch script; verify a wrong checksum stops it, and that a check refuses committed bitstreams, vendor files and forbidden script commands

## 2. G0: the scalar design builds (PC, needs O1 and O2)

- [ ] 2.1 Build the public port unchanged, with the pinned Vivado; verify timing at 66.667 MHz and record LUTs, block RAM and DSP by part
- [ ] 2.2 Apply our configuration: 2 GiB cacheable, window borders, design version register, fan pin; verify the build is inside the budget with room for the vector unit, and compare the device tree with QEMU's
- [ ] 2.3 Record G0. If the scalar part leaves less than 15,000 LUTs below the ceiling, stop and bring the owner the choices of `design.md` D6

## 3. G1: simulation and ARM program (PC, needs O4 and groups 1 to 3 of the QEMU change)

- [ ] 3.1 Simulate the design with Verilator, firmware and the kernel image that passed in QEMU; verify "Boot complete.", ticks, and the kernel's fault line for an access outside the window
- [ ] 3.2 Write the ARM program (serial, temperature, reset) in Rust, in on-chip memory; verify with host tests for its limits and by its link map that no section or mapping touches the upper memory; look up whether the chip's protection units can enforce it
- [ ] 3.3 Write the load script with size checks, read-back checksums and the typed confirmation; verify with a dry run, and that it refuses a too large image, a failed timing report and an untested design
- [ ] 3.4 Set reset in simulation while both ports are busy, many times; verify no transfer is left and the kernel boots again
- [ ] 3.5 Answer with the tiny model in simulation; verify the reference tokens and record cycles by operator
- [ ] 3.6 Independent review of groups 2 and 3 with the board rules in hand; verify every confirmed finding is fixed before the first session

## 4. G2 and G3: text and tick (board, needs O3)

- [ ] 4.1 **Board session 1, nothing of ours loaded:** board starts its own system; JTAG is found; fan, temperature and power at rest recorded; power off and on again; verify the board is as before
- [ ] 4.2 **Board session 2:** load at 33.333 MHz; verify the fan turns, temperature lines come, the stop limit works with a lowered limit, and the kernel prints its start messages (G2)
- [ ] 4.3 **Board session 3:** 10 minutes of heartbeat at 33.333, then at 66.667 MHz; verify none is missing and the time is right within 1 % (G3); power off and on, and verify the board is as before

## 5. G4 and G5: memory and tiny model (board)

- [ ] 5.1 Write the memory test and a small reader in the fabric for the second port; verify in simulation that a planted error is found at the right address
- [ ] 5.2 **Board session 4:** memory test of the window at both clocks, read speed of both ports, JTAG speed with 64 MB; verify no error, and record the speeds beside the calculated ones (G4)
- [ ] 5.3 **Board session 5:** tiny model, scalar; verify the reference tokens and record cycles by operator (G5)
- [ ] 5.4 Calculate anew what Granite will take, from the measured numbers; verify the estimates in `design.md` D12 are corrected, and ask the owner whether to go on if the sober figure falls below 0.2 tokens/s

## 6. Vector unit: attachment (PC, needs O5 and tasks 6.1 and 6.3 of the QEMU change)

- [ ] 6.1 Confirm that Granite keeps its answer with 8-bit activations; verify the record of the QEMU change exists. If not, stop: the unit needs another design
- [ ] 6.2 Attach a unit that only sets the length and adds, through the dispatcher, else through CV-X-IF; verify in simulation with interrupts at random moments, and record which way is taken and why

## 7. Vector unit: the real one (PC)

- [ ] 7.1 Implement the instruction list with a 128-bit datapath; verify against the reference model with random programs, lengths and alignments, and that every unlisted vector instruction traps
- [ ] 7.2 Implement the weight port with long bursts, border check and the wait for earlier stores; verify with random delays and with loads that start or end outside
- [ ] 7.3 Compare register lengths of 256, 512 and 1024 bits in simulated cycles and built size; verify the choice and its numbers are recorded in `design.md`
- [ ] 7.4 If O6 is yes, add the dot-product instruction and its kernel variant; verify equal sums with and without it, and that it is off by default
- [ ] 7.5 Run rows of the real model and the tiny model in simulation; verify exact sums and reference tokens
- [ ] 7.6 Build the whole; verify timing at 66.667 MHz and the budget. Run lint and simulation of our RTL in CI
- [ ] 7.7 Independent review of groups 6 and 7; verify every confirmed finding is fixed before the next session

## 8. G6 and G7: vectors and Granite (board)

- [ ] 8.1 **Board session 6:** new design through G2 to G4 again, then the tiny model with vectors at 33.333 and 66.667 MHz; verify the reference tokens (G6), cycles by operator and temperature
- [ ] 8.2 **Board session 7:** Granite 350M with 8-bit weights and the recorded question; verify the tokens equal the reference (G7), heartbeats and temperature lines go on, and the board is as before after power-off
- [ ] 8.3 Write `docs/benchmarks/granite-kr260-riscv.md` with measured numbers beside the estimates; verify every number against the serial log
- [ ] 8.4 Write the steps to repeat it; verify the owner can follow them alone

## 9. Integration checks

- [ ] 9.1 Run formatting, lints, the default test group and the RISC-V QEMU tests with the final kernel; verify all pass
- [ ] 9.2 Run `openspec validate kr260-riscv-vector-v1 --strict`; verify it reports valid

## Workflow follow-up

- Separate changes, if wanted: 100 MHz; 4-bit weights with a wider datapath; an own machine-mode firmware in Rust; the ratified dot-product instruction.
