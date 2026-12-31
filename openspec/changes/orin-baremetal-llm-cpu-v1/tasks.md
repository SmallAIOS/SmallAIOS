## 1. Runtime without an operating system

- [x] 1.1 Make the safetensors reader generic over its bytes and split the `safetensors` feature into a core without `std` and the file part; verify that all existing loader and Granite tests pass unchanged
- [x] 1.2 Give `CpuDecoderSession` a path from byte slices; verify with the tiny Granite that logits from files and from memory are identical
- [x] 1.3 Build it for `aarch64-unknown-uefi` and `aarch64-unknown-none`; verify in CI that both build without `std` and `memmap2`

## 2. Model files

- [x] 2.1 Write the script that makes the model directory for Granite 4.0 350M, 1B and Micro: pinned revision, published checksum, manifest, licence, files below 4 GiB; verify a wrong checksum fails
- [x] 2.2 Add the UEFI file protocols and read the directory into loader memory, in pieces, with progress and the boot watchdog set again; verify in QEMU with the tiny model
- [x] 2.3 Check the SHA-256 manifest before parsing anything; verify against published test vectors, and in QEMU with a damaged file, a short file, a missing file, no directory and too little memory that the kernel boots on without a model
- [x] 2.4 Put the heap into the largest free region, within what the page allocator can describe, and lift the limit on small objects; verify in QEMU that it never overlaps the model; that it stays off the kernel and display memory follows from their types in UEFI's map, of which the heap takes only free memory
- [x] 2.5 On the board, attended, with a build that only reads and checks: verify Granite 350M arrives undamaged, and record the reading speed and how the fan behaves meanwhile (2026-12-28: 711,941,409 bytes, all checksums right; read in 3.6 s, 195 MB/s; checked in 4.5 s; 8.1 s in all. UEFI had the fan for that time, and our code put it to full speed 245 ms after UEFI ended; 35.6 to 37.1 °C)

## 3. First answer

- [x] 3.1 Run tokenizer, chat template and greedy generation after boot, with the answer on serial as it is produced; verify in QEMU that the tiny model gives its reference tokens
- [x] 3.2 Keep heartbeat, temperature check and panel going between operators, and end cleanly when work is refused or stopped; verify in QEMU with the pretend sensor
- [x] 3.3 Print tokens, times, speed, cores and highest temperature; verify the arithmetic with tests
- [x] 3.4 Run the real Granite 350M in QEMU; verify the answer to the reference prompt equals the recorded tokens
- [x] 3.5 Independent review of groups 2 and 3; verify every confirmed finding is fixed before the board run (2026-12-28: seven findings, none against a board run; all fixed in 332227e)

## 4. Demonstration on the board

- [x] 4.1 Show prompt, answer and speed on the screen; verify with tests at every edge of the area and with a QEMU screen comparison
- [x] 4.2 Take the prompt from `prompt.txt`; verify with an empty, a too long and a non-ASCII file
- [x] 4.3 On the board, attended: Granite 350M answers the reference prompt correctly with no Linux present; record speed, longest operator, temperature and memory in `docs/benchmarks` (2026-12-28: reference answer; 2.40 tokens/s prompt, 1.69 tokens/s answer, longest gap 162 ms, 35.8 °C)
- [ ] 4.4 Write the steps to repeat the demonstration; verify the owner can follow them alone

## 5. Faster

- [x] 5.1 Build `onnx-rt` for speed in this image; verify image size stays within its limit, and measure on the board (2,467,840 bytes; measured together with 5.2)
- [x] 5.2 Add the NEON kernel for matrix products; verify against the plain one for all lengths up to 130 and random values, and that the reference tokens still match; measure on the board (2026-12-28: 11.62 tokens/s prompt, 5.99 tokens/s answer, one core)
- [x] 5.3 Start further cores for computing only, with time limits and a clean end on faults; workers write their rows in place; verify in QEMU with 1, 2, 4 and 8 cores, one that does not start and one that faults, and also one that overruns, one that never returns, one that panics, one that uses up its stack, heat during the answer, and entry at EL2 and at EL1 (`scripts/test-llm-cores.sh`; what was seen is in design.md, decision 9, "As built"; what two reviews found and what was changed for it, 31 boots now, is there under "After two reviews")
- [ ] 5.4 Independent review of 5.3, then on the board one core more at a time, attended; the run follows P0 and S0's CPU rate of `orin-llm-speed-v1`, with the meter read at each count; record speed and temperature for each count

## 6. Larger Granite

- [ ] 6.1 Granite 1B on the board; verify its answer against a reference made with the reference implementation, and record speed and memory
- [ ] 6.2 Granite Micro (3B) from several files; verify as in 6.1

## 7. Finish

- [ ] 7.1 Update the board guide, `CLAUDE.md`, the roadmap and the `llm-operator-contract-v1` notes on the NEON kernel; verify the documentation builds
- [ ] 7.2 Run formatting, lints, the default test group and all QEMU boots; verify all pass and a build without the feature is unchanged
- [ ] 7.3 Run `openspec validate orin-baremetal-llm-cpu-v1 --strict`; verify it reports valid
