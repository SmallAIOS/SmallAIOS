# Tasks

All on a PC. Numbers such as "contract 5.2" are tasks of `llm-operator-contract-v1`.

## 1. A RISC-V kernel that can carry work

- [ ] 1.1 Print cause, instruction address and value on unhandled exceptions and stop; verify in QEMU with a test build that faults on purpose in two ways
- [ ] 1.2 Name `.text.boot` in the linker script and let the first hart boot; verify that `_start` is the first address of a raw image, and that 20 starts with `-smp 4` all reach "Boot complete."
- [ ] 1.3 Read UART base, spacing, width, clock and speed, the time rate, `/reserved-memory` and `/chosen` from the device tree; verify with host tests on QEMU's tree and on an own tree with four-byte spacing, and that the RISC-V smoke test passes unchanged
- [ ] 1.4 Enable floating point, extend the trap frame by `f0` to `f31` and `fcsr`; verify in QEMU with a computation that uses all of them while ticks arrive
- [ ] 1.5 Clock from `rdtime`, 100 Hz tick through SBI, heartbeat; verify one minute without a gap and within 5 % of the PC's clock
- [ ] 1.6 Cut firmware, reserved ranges, kernel, device tree and model out of usable memory and start the heap in the largest region left; verify with host tests for every order and overlap, and in QEMU by allocating all of it with the model block checked before and after

## 2. Shared answer code and model block

- [ ] 2.1 Move the processor-independent part of `arch/aarch64/src/llm.rs` to `onnx-rt::llm`; verify `scripts/test-llm.sh tiny` passes with no change to the script, and the Orin images still build
- [ ] 2.2 Add the `ustar` reader beside `model_files.rs`; verify with host tests for damaged, cut, oversized, doubled and oddly named entries, and add a fuzz target
- [ ] 2.3 Add a recipe that packs a model directory; verify two runs give the same bytes
- [ ] 2.4 Call the work gate inside long matrix products; verify with a host test that a stop ends the largest product early, and that the AArch64 reference tokens are unchanged

## 3. Tiny model, scalar

- [ ] 3.1 Add an `llm` feature to `arch/riscv64`: own stack with guard, monitor, answer path, `opt-level = 3` for `onnx-rt`; verify the default image is unchanged in size and behaviour
- [ ] 3.2 Answer with the tiny model in QEMU; verify prompt tokens, answer tokens and text against `reference.json` with the comparison of `test-llm.sh`
- [ ] 3.3 Give the kernel a damaged, a cut and no model block; verify the message and that heartbeats go on in each case
- [ ] 3.4 Add the CI job; verify it fails when a token is changed, and set its time limit from ten measured runs
- [ ] 3.5 Describe the RISC-V path in the documentation, with its limits; verify the commands as written

## 4. Granite 350M, scalar

- [ ] 4.1 Run Granite 350M with the recorded question in QEMU by hand; verify the tokens equal the reference, and record commit, QEMU version, command and heap used, without a speed
- [ ] 4.2 Independent review of groups 1 to 4; verify every confirmed finding is fixed

## 5. Vectors (after contract groups 1 and 2 and task 5.2)

- [ ] 5.1 Hand the finding on intrinsics and the assembly pattern to contract 5.1; verify it is written in `docs/llm-operator-contract.md`
- [ ] 5.2 Enable the vector unit from the kernel, print the vector length, and choose the level full, integer or none from the device tree (`design.md` D2); verify with host tests for every string, the chip's own included, and in QEMU from one image with `v=true`, with `zve32f` only, and with neither, that the level is printed and no illegal instruction occurs
- [ ] 5.3 Check the image for vector instructions outside the named kernels; verify the check fails on a planted one, and run it in CI
- [ ] 5.4 Answer with the tiny model through the contract's RVV kernels at 128, 256 and 1024 bits from one image, in CI; verify the reference tokens at all three
- [ ] 5.5 Run Granite 350M with vectors at two lengths by hand; verify the reference tokens

## 6. 8-bit

- [ ] 6.1 Try 8-bit weights with 8-bit activations in the Python reference on the PC, before any Rust; verify the recorded answer, record agreement over the fixture prompts, and give the owner the choices of `design.md` D7 if it changes
- [ ] 6.2 Add the integer form to the contract document and its scalar form beside contract 6.3, with exact test vectors; verify against the Python results bit for bit
- [ ] 6.3 Write its RVV form in RVV 1.0 and the list of instructions it uses; verify equal sums for all lengths up to 130 and at 1,024 and 2,048, in the V profile at 128, 256 and 1024 bits and the small profile at 64 and 128, and that the check refuses a planted floating-point vector instruction
- [ ] 6.4 Load an 8-bit model block made with the converter of contract 6.5; verify the tiny model in CI against a reference recorded for this form, from one image at the levels full, integer and none
- [ ] 6.5 Add the check of the code that ran: in the small profile (`v=false,zve32f=true`) every vector instruction QEMU runs during the tiny model's answer is on the list of 6.3; verify it in CI at `vlen` 64 and 128, and that it fails when the level full is forced
- [ ] 6.6 Run Granite 350M in this form in QEMU by hand, in the V profile and in the small profile; verify the recorded tokens in both, and the check of 6.5 on the small one
- [ ] 6.7 Independent review of groups 5 and 6; verify every confirmed finding is fixed

## 7. Integration checks

- [ ] 7.1 Run formatting, lints, the default test group and the QEMU tests of both processors; verify all pass
- [ ] 7.2 Run `openspec validate riscv-granite-vector-v1 --strict`; verify it reports valid

## Workflow follow-up

- If the contract is late, move groups 5 and 6 to a follow-up change or a later release; v0.5.0 does not wait for them.
- `kr260-riscv-vector-v1` starts its board work from group 3, and its vector unit from the instruction list of 6.3 and the integer level of 5.2 and 6.5.
