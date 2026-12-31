# Tasks

Every board step needs someone present until group 6 is done. Groups run in order; 1.1 to 1.3 and 2.1 to 2.4 need no board and can run side by side.

## 1. Read-only probe

- [x] 1.1 Extend `kernel/src/fdt.rs` to find a node by path or phandle and read its values; verify with tests on good, truncated and corrupt blobs
- [x] 1.2 Build a probe image that prints, before leaving UEFI: the BPMP, fan and framebuffer nodes; the mapping of every page this change uses; the doorbell register `0x380` and the computed address; the PWM and pin registers while UEFI still has the clock on; every graphics output's mode and address. Verify in QEMU that a wrong machine makes none of these accesses
- [x] 1.3 Add, as the last step before leaving UEFI, a ping, zone count, zone 8 temperature and clock 107 rate through UEFI's own BPMP service; verify the image can also be built without this step, because that service can wait forever
- [x] 1.4 After leaving UEFI, print the mappings again and both channel headers, reading only; verify no fan register is read after the handover
- [x] 1.5 Run it on the board with a screen attached; verify by eye that the fan turns during the NVIDIA logo and stops at the handover, photograph the screen at once and after 30 seconds, and keep the serial log. **Done 2026-12-27:** one photo, and the watcher confirmed the same picture and a still fan after about 45 seconds. The probe missed the framebuffer's mapping, because the graphics outputs report no address; fixed for the next build
- [x] 1.6 Write the results into `design.md` and correct any constant; verify every "not known" item has an answer or a reason it is still open

## 2. BPMP client

- [x] 2.1 Encode and decode the permitted messages in `kernel`, with the source of each constant beside it; verify against byte layouts written out by hand from the ABI description
- [x] 2.2 Write the channel handshake and request logic over a small register interface; verify against a simulated BPMP for every starting state, leftover counters, an unread reply, a late reply, error replies and silence
- [x] 2.3 Add a small TLA+ model of reset, timeout and late reply to `formal/tla` and to the CI list; verify that it passes and that removing the reset after a timeout makes it fail
- [x] 2.4 Refuse unlisted messages, clocks, resets and zones; verify with tests that nothing is written to shared memory
- [x] 2.5 Add the register side in `arch/aarch64` with mapping checks, `>>` lines, barriers and time limits; verify in QEMU with a fake BPMP that answers, stays silent and returns errors
- [x] 2.6 On the board, send 1,000 pings; verify none fails, record the longest round trip, and set the time limit to at least 10 times that, at most 100 ms including a reset. **Done 2026-12-27:** 0 of 1,000 failed, average 0.075 ms, longest 0.27 ms, first one with the channel reset 0.15 ms. The limit stays at 100 ms

## 3. Fan at full speed

- [x] 3.1 Compute the PWM divider from the clock rate that was read back; verify with tests at 19.2 MHz, 408 MHz, zero and absurd rates
- [x] 3.2 Add the shared safety power-off path (PSCI `SYSTEM_OFF`, 1-second audit limit) and the counter-based countdown; verify in QEMU with a call that works, one that returns, and an audit log that never finishes
- [x] 3.3 Start the fan right after the exception handlers are proven, with retries during the countdown, and set `fan ready` only after read-back; verify in QEMU with the fake BPMP: normal, silent (no PWM access, power-off) and slow (countdown cancelled)
- [x] 3.4 Handle staying inside UEFI, staying at EL2 and a timer that does not start; verify with one forced-refusal build for each that it follows the table in `design.md` decision 3
- [x] 3.5 In the panic, exception and EL2 fatal paths, set full speed if `fan ready`, else power off; verify with the deliberate-fault builds before and after the fan starts, including a fault inside the fatal path
- [x] 3.6 In a board test build, run 100 %, 50 %, 100 %; verify by eye that more duty is faster, and record it. **Done 2026-12-27:** the watcher saw the fan slow down at 50 %
- [x] 3.7 On the board, use a build that pretends the BPMP is silent; verify the countdown and that the board really switches off. **Done 2026-12-27:** 60 s countdown, then the firmware logged "Shutting down system"; the watcher saw the screen go black and no lights on the board
- [x] 3.8 Boot the board five times; verify the fan is at full speed within 2 seconds of the handover each time
- [x] 3.9 Update `docs/jetson-orin-uefi-boot.md` with the fan, the countdown and the remaining hang hazard; verify that the ban on unattended use and use near other equipment stands before the run instructions

## 4. Temperature and limits

- [x] 4.1 Add the known/unknown reading type with range and age checks; verify with tests at each boundary, including the clock wrapping
- [x] 4.2 Add the decision table as a pure function; verify a test for every cell of the table in `design.md` decision 6, values just below, at and just above every limit, a failed reading among critical ones, single spikes, and the 80 °C resume rule
- [x] 4.3 Read zone 8 once a second in the idle loop and at operator boundaries, and add temperature and fan state to the heartbeat; verify the boot-log checker accepts the new line and still accepts builds without it
- [x] 4.4 Give the scheduler a "work allowed" check and a stop at the next operator boundary; verify with host tests that refused and stopped work reports heat as the reason and does not resume by itself
- [x] 4.5 Add the memory-only check in the timer interrupt; verify in QEMU that an operator that never yields leads to power-off within 31 seconds, and that a normal run never triggers it
- [x] 4.6 On the board, compare the first reading with the one taken before the handover; verify they differ by no more than 3 °C, and that readings rise under a CPU loop and fall afterwards. **Done:** 31.468 °C before and 31.5 °C after leaving UEFI (2026-12-27); with one core busy up from 35.4 to 36.2 °C in three minutes, and back to 35.3 °C four minutes after the load ended (2026-12-28)
- [x] 4.7 On the board, use a build with limits lowered to the idle temperature (one core hardly warms the chip with the fan at full speed: 0.4 °C, measured 2026-12-27); verify warn, stop and power-off happen in order without heating the board
- [x] 4.8 Make readings fail on purpose in a test build; verify the 3-second and 30-second behaviour on the board

## 5. Rotation check

- [x] 5.1 Map the speed-signal page if the probe shows it is missing, in its own step after the fan runs; verify that failing here leaves the fan at full speed
- [x] 5.2 Read the speed as the median of five; verify the arithmetic with tests, including no signal and overflow
- [ ] 5.3 Raise the no-rotation alarm after 5 seconds, at the latest one operator later (done and tested in QEMU); verify on the board with the fan unplugged for under 30 seconds while watching the temperature

## 6. Soak test

- [x] 6.1 Run 30 minutes idle and 30 minutes under CPU load, attended; verify no lost ticks, no failed readings, a steady temperature below 85 °C and no reset, and stop the load at 90 °C. **Done 2026-12-28**, attended, no screen: 3,852 heartbeats without a gap; the 11 ticks taken together before the first one never became more; no early, spurious or unexpected interrupt, no failed reading, no reset. At most 36.5 °C idle and 36.7 °C busy, fan at 6,166 to 6,296 rpm. The test build held the load back at 70 °C already, which was never reached
- [x] 6.2 Use the idle run to close task 2.16 of `unikernel-orin-bringup-v1`; verify its checker passes on the log. **Done 2026-12-28:** it passes on the whole run
- [x] 6.3 Allow longer attended runs in the board guide; verify the text names the run that supports it and still forbids unattended use and use near other equipment until a hardware watchdog covers boot and run time

## 7. Telemetry and neighbours

- [x] 7.1 Publish `smallaios/metrics/thermal` where telemetry exists; verify with schema tests for known, unknown and not built in
- [ ] 7.2 Add the build setting for contained use that leaves out fan, BPMP and power-off code; verify in CI that the image contains none of those functions, and that temperature reads as unknown
- [x] 7.3 Add notes to `orin-ga10b-compute-v1` (use this client), `system-power-control-v1` (one firmware call, temperature in status) and `orin-baremetal-llm-cpu-v1` (30-second limit between boundaries); verify each mentions this change
- [ ] 7.4 Once `boot-splash-branding-v1` and `smallaios-guest-containment-v1` are on the same branch, add notes there too (panel data; fan and power belong to the trusted side); verify each mentions this change

## 8. Finish

- [ ] 8.1 Run formatting, lints, the default test group, and all UEFI and bare-metal QEMU boots; verify all pass and other boards' builds are unchanged
- [ ] 8.2 Run `openspec validate orin-thermal-fan-v1 --strict`; verify it reports valid
