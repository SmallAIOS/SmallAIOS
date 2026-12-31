# Tasks

Each numbered group is a work package. One task fits in one session. Marks:
- **[PC]** PC only
- **[BOARD]** needs the board and the owner
- **[OWNER]** needs an owner decision or a click that only the owner may make

Pushing, pull requests and every change on GitHub need the owner's go, also for [PC] tasks. Letters like A3 refer to the gap table in `design.md`, letters like O3 to the owner decisions. "Merge group" means the table in design decision 6.

Order: 6.1 to 6.5 first. Packages 1, 2 and 3 are independent of each other. 4 needs 1.2. 5 needs merge groups 3 and 4, and 4.2. 7 needs all others.

## 1. CI says the truth

Start after merge group 3 (6.3), because the Orin branches change the same file.

- [ ] 1.1 [PC] Add `input_shapes` to the `cuda` session in `onnx-rt/src/session.rs` and `safetensors` to the features of the job "CUDA Feature Check" (B1). Done when `cargo check -p smallaios-onnx-rt --features cuda,safetensors` passes, the same for `smallaios-container`, the job fails without the fix, and the fix is merged
- [ ] 1.2 [PC] Set `defaults: run: shell: bash` in `ci.yml` and `release.yml` and rewrite the lines where `grep -q` ends a pipe early (A1). Merge together with 1.3, because this makes the API check start judging. Done when a trial with a coverage limit of 100 is red and taken back
- [ ] 1.3 [PC] API check as in design decision 2: hand the title over through `env`, look for `!` only in front of the colon, and tell "breaking change" from "tool failed" (A2, A17). Needs 1.1 merged. Done when trials show: a breaking change is red without `!` and green with it, a compile error is red in both cases, and a title with `$(…)` is only printed
- [ ] 1.4 [PC] RISC-V boot test: install the package that has the emulator, use `-display none -serial file:`, and look for the banner and "Boot complete" (A3). Correct `just run-riscv` and `scripts/run-qemu-riscv.sh` the same way. Done when the job shows the boot log, and is red without the emulator and with an empty log
- [ ] 1.5 [PC] SPIN: move the loop to a script that judges the output, with tests for a pass, an error, an unfinished search and a broken model; add `formal/known-failures.toml` with the five models; remove `continue-on-error` (A4, O7). Done when the job names two verified and five known failing models, and an entry too many or too few makes it red
- [ ] 1.6 [PC] TLA+: remove `continue-on-error`, count a time limit as "not verified", use one list of models for CI and `just tla-verify`, and correct the deadlock claim in `formal/README.md` (A5, A6). Done when a model with a deliberately broken invariant turns the job red and both ways run 23 models
- [ ] 1.7 [PC] Three small truths: "Image Size Check" fails if a file is missing (A7); all jobs whose errors are ignored carry "advisory" in their name, among them Kani, mutation, geiger, vet and careful (A9); the pre-commit hook says "cargo-audit reported a problem or could not run" instead of naming vulnerabilities (A13). Done when a missing kernel makes the size check red and the hook with version 0.21.2 prints the new text
- [ ] 1.8 [PC] Rewrite `Change Gates` as in design decision 4 and move the macOS tests to a job of their own (A10, A12). Done when a trial pull request with one failing mandatory job shows `Change Gates` red, not skipped, and a cancelled macOS job leaves it green
- [ ] 1.9 [PC] Add `scripts/check_ci_gates.py` with good and bad examples to "Format Check", and correct the advice in `tools/ci/check-gate-parity.sh` and `CLAUDE.md` (A11). Done when the script passes on the repository and rejects one bad example for each rule in design decision 3
- [ ] 1.10 [OWNER] On `develop` and `main`, make `Change Gates` a required check (O5). Done when `tools/ci/check-gate-parity.sh` reports no difference for both branches, and the trial pull request of 1.8 cannot be merged

## 2. Nothing in the release misleads

- [x] 2.1 [PC] `/metrics`: report the real number of loaded models and requests, and remove a value that nobody counts (B2). Done when a test loads a model, sends two requests and reads 1 and 2
  - Done on 2026-12-31. `container/tests/honest_service.rs` starts the real binary with one model, sends two requests to `/v1/inference` and reads `models_loaded 1` and `inference_requests_total 2`. On the old code the same test read 0 and 0. No value was removed: both are counted now, and the answer has no other value. `models_loaded` counts models that can answer; a file that was found but could not be loaded is not counted
- [x] 2.2 [PC] Let `--health-check` ask the running server at `/healthz` and end with an error if there is no good answer; use it in the default compose service, and look at the CI and test steps that call it without a server (B3). Done when `docker compose up` shows "healthy", and the option fails when no server runs
  - Done on 2026-12-31. `docker compose up` showed "healthy" after 9 seconds, and the old check on the same image showed "unhealthy" (no `/bin/sh`). The option ends with exit code 1 without a server, also as `docker run --rm <image> --health-check`. The trial differed from a plain `docker compose up` in two points: the image was built before with `docker build` from the same `Dockerfile`, limited to 2 CPUs, and the host port was 18480, because 8080 was taken on that PC. One CI step called the option without a server ("Container Audit Export Runtime Off"); it now runs `container/tests/scripts/health-check-smoke.sh`, which was run on the PC with the same build but not on GitHub. The runbook's check now starts a container first. The compose services `gpu`, `jetson` and `jetson-slim` still call `curl`; their images were not looked at
- [x] 2.3 [PC] Let `scripts/qemu-boot-inference-test.sh` and `scripts/qemu-net-test.sh` call `just` instead of `make` (B4). Done when neither calls `make`, and the first one with `riscv` gets as far as starting the emulator
  - Done on 2026-12-31, and wider than planned. With `just`, the first script reached QEMU 8.2.2, which refused its options (`-nographic` with `-serial stdio`). With that repaired the kernel booted, and the script printed "PASS: Boot-to-inference cycle completed", because its checks matched "Boot complete" and OpenSBI's text. Both scripts now judge only the kernel's own output. With `riscv` they end with "The kernel boots, but it ran no inference" and "printed nothing about a network", exit code 1 each. `arm` and `x86` were not run through the scripts
- [x] 2.4 [PC] Remove `arch/nvidia/firmware/LICENSE-NVIDIA` or replace it with a pointer to the real licence and "no firmware is stored here" (B5). Done when no text in the repository grants rights to NVIDIA's files without naming its source
  - Done on 2026-12-31: the file is removed, and `arch/nvidia/firmware/README.md` points to the licence of the user's own L4T package. A search of the repository found no other text that grants such rights. The archived change `2026-03-08-tegra-gpu-hal-v1` still calls the firmware "redistributable"; archives are history and were left as they are
- [ ] 2.5 [PC] Confirm that groups 2 and 3 of `security-honest-refusal-v1` are done and merged (B9, C1 to C4, C6 to C8, C12 to C14, O6). Do not do them here. Done when each refusal has its test on `develop`, and `docs/boot-security-matrix.md` no longer says "SmallAIOS-verified"
- [x] 2.6 [PC] Do task 3.3 of `llm-host-comparison-v1` before the release and tick it there (B10). Done when no page tells an Orin NX user to set power mode 0 or run `jetson_clocks` without first checking which mode that is on the board
  - Done on 2026-12-31 and ticked there. `docs/jetson-quickstart.md`, `bench/configs/HARDWARE-SETUP.md` and `bench/configs/jetson.env` name their sources: NVIDIA's announcement of JetPack 6.2, read in a copy at edge-ai-vision.com, and Seeed's flashing guide for the J4012. Nothing was read on the board: which numbers its modes have and whether it has the "Super" modes is still open, and the J4012 entry says so. The entry for the DGX Spark still names `nvpmodel -m 0`; that is no Jetson and was left
- [x] 2.7 [PC] Print "routing file is not read yet, no CAN message reaches a model" when `SMALLAIOS_CAN_ROUTING` is set, and say the same in `docs/can-inference.md` and `CLAUDE.md` (B11). Done when a test finds the line
  - Done on 2026-12-31. A test starts the real binary with `SMALLAIOS_BUS_BACKEND=can` and finds the line on its error output; on the old code it did not. Without the variable the log says "no routing table, no CAN message reaches a model"

## 3. Dependencies

- [ ] 3.1 [PC] Prepare #287 (`serde`, replaces a withdrawn version), #288 (`libc`) and #269 (`toml`): add the `cargo-vet` entries after looking at the differences. Done when all jobs including "Dependency Audit" are green on the three
- [ ] 3.2 [PC] Rebase #266 (`memmap2`) and see whether `cargo-deny` still reports RUSTSEC-2026-0385. Done when it is green, or closed with the reason
- [ ] 3.3 [OWNER] Merge them between the merge groups, and leave #286 open with a note that it follows v0.3.0 (O8). Done when only #286 is left of the five

## 4. Release mechanics

- [ ] 4.1 [PC] Write `docs/releases/v0.3.0.md`: what works and where it was seen, what is only a library, "Not protected today", removed (x86-64 file), breaking changes, known problems. Speed only with its record. Done when each sentence about function or speed names its evidence and all **SAY** rows of the gap table are in it
- [ ] 4.2 [PC] `release.yml`, files: list in `ci/release-files.toml`, failure on a missing file, notes or test result, `SHA256SUMS`, draft instead of publishing, start by hand as rehearsal without a draft (E3, E4). Done when a rehearsal builds all files, and one each with a file, the notes and a test result missing stops before the draft
- [ ] 4.3 [PC] `release.yml`, container and licences: push the container and move `latest` only after publishing, and add the generated list of licences (E4). Done when a rehearsal builds the container for both architectures without pushing it, and the list names every crate in the binaries
- [ ] 4.4 [PC] Changelog on `develop` with an explicit version, `release.toml` without hook and `main`-only rule (E1, O2). Done when a trial in a copy of the repository gives a `CHANGELOG.md` with sections 0.3.0, 0.2.1 and 0.2.0, version 0.3.0 in all crates, and no tag
- [ ] 4.5 [PC] Rewrite `docs/release-runbook.md` and the release part of `CLAUDE.md` for the order of package 7, with the merge back and how to withdraw (E2, E5). Done when someone can go through it in a copy of the repository without a step outside the text
- [ ] 4.6 [OWNER] Allow `main` for the `github-pages` environment (E6, O9). Done when the environment lists `main`; the proof comes with 7.7

## 5. Orin image as a release file

- [ ] 5.1 [PC] Add a CI job that builds the archive of design decision 11, unpacks it and applies the rules of `scripts/check-no-gpu-firmware.sh` (name, checksum, first bytes; it comes with merge group 4) and a rule for model files (E7). Done when the archive has the right files, and a planted firmware file, a newly built GPU image and a model file each make it fail
- [ ] 5.2 [PC] Take `smallaios-x86_64` out of the release files, and let `just run-x86` say that no boot is recorded (B6, O4). Done when the rehearsal no longer lists it
  - State on 2026-12-31: the PC part is done, the proof is missing. `release.yml` no longer builds or attaches the file, and `just run-x86`, `just debug-x86`, `just run-x86-net` and `scripts/run-qemu-x86.sh` print that no boot is recorded. There is no rehearsal yet: it comes with 4.2 and runs on GitHub. Tick this when a rehearsal lists only `smallaios-aarch64` and `smallaios-riscv64`
- [ ] 5.3 [PC] Write "From download to first answer" in the board guide: check the checksum, make the stick, fetch the model, take the firmware from an own L4T package, build the GPU kernels, set `step.txt`, licences, safety rules, how to go back. Done when each step names an exact version and a check
- [ ] 5.4 [PC] Try 5.3 word for word with a rehearsal archive. Done when a stick made only from this text passes the same QEMU boots as today's
- [ ] 5.5 [PC] Compare the licence inside the package `nvidia-l4t-firmware` 36.4.7 and the installed CUDA 12.6 EULA with the table in design decision 11. Done when the table names both exact texts, and anything still open remains unshipped
- [ ] 5.6 [BOARD] The owner follows 5.3 alone up to a boot without GPU settings, while someone only watches. May share a visit with 7.4. Done when the board shows its screen and heartbeat, and every place where the owner had to ask is corrected

## 6. Merge the open work

- [ ] 6.1 [OWNER] Give the go to push all local branches as a backup, first the 14 commits of `change/orin-ga10b-granite`. No new pull request. Done when `git log --branches --not --remotes=origin` shows nothing except `backup/` branches
  - State on 2026-12-31, after `git fetch`: not done. Three commits are on no remote branch: one on `change/pqc-foundation` and two merge commits on `change/orin-ga10b-granite`. Other jobs are still working on both. The six commits of `backup/first-kernel-c29b333` are also only local, which this task allows
- [x] 6.2 [OWNER] Groups 1 and 2: #290, #291, then #295; close #292, #293 and #294 with a link. Done when `develop` is green and holds the fan control
  - Done on 2026-12-31, not as planned: #290 and #291 were not merged but closed like #292 to #294, each with the comment "Included in #295". #295 was merged as `3039bf0`. The CI run on that commit is green, and `arch/aarch64/src/cooling.rs` and `heat.rs` are on `develop`
- [x] 6.3 [OWNER] Group 3: bring #296 up to date as in design decision 6, then merge. Done when the comparison shows only its own work and `develop` is green
  - Done on 2026-12-31: merged as `e938b9b`. Its last commit `9cfcd6b` contains `3039bf0`, and its tree equals the tree of `e938b9b`, so the 55 changed files between `3039bf0` and `e938b9b` are its own work. The CI run on `e938b9b` is green; the jobs "Change Gates" and "API Semver Check" do not run on a push
- [x] 6.4 [PC] Group 5, preparation: bring this branch up to date with `develop`, solve the conflicts in favour of the newer board results, and write one pull request text for its five parts (O1). Done when `check_docs_counts.py`, `check_openspec_layout.py`, `just test` and Clippy pass
  - Done on 2026-12-31 against `develop` at `e938b9b`. Two conflicts: `ci.yml` (both new steps of "Format Check" kept) and the status line of the board guide (64 minutes taken). Status texts that merged without a conflict but were out of date were corrected by hand, and the TLA+ count went from 23 to 24 (`BpmpChannel` came with #295), so task 1.6 will see 24 models. All four checks pass; `just test` ran 7,320 tests. The pull request is not opened: that needs the owner's go
- [ ] 6.5 [OWNER] Group 5: merge. Then look at CodeQL: alert 204 closes by itself, no dismissed alert returns. Done when both are recorded in `docs/codeql-dismissals.md`
- [ ] 6.6 [OWNER] Group 6: merge the finished part of `change/pqc-foundation`, brought up to date by its own job. Done when groups 2 and 3 of `security-honest-refusal-v1` are on `develop`
- [ ] 6.7 [BOARD] The run in which every GPU product is compared: task 9.3 of `orin-ga10b-compute-v1`, not repeated here. Done when that task is ticked with its record
- [ ] 6.8 [PC] Group 4, preparation: merge `develop` into the branch of #301 and solve the conflicts as in design decision 6. Done when the comparison shows only its own work, and tests, Clippy and the QEMU boots of the GPU image pass
- [ ] 6.9 [OWNER] Group 4: push, retarget #301 to `develop` with all of #297 to #301, with `!` in the title if the API check asks for it, merge, close the others with a link. Done when `develop` is green

## 7. Release v0.3.0

- [ ] 7.1 [PC] Go through the gap table: each **FIX** row done, each **SAY** row in the notes and README, each **LATER** row with a change or an entry in the roadmap. Done when no row is open
- [ ] 7.2 [PC] Pull request to `develop` with version 0.3.0, changelog and notes. Done when it is merged; from here on nothing else is merged into `develop` before the tag
- [ ] 7.3 [PC] Rehearsal of `release.yml` on that commit, macOS tests included, and a local run of the API check against v0.2.1. Done when it is green, its files match the list, and the API check accepts the step from 0.2.1 to 0.3.0 or its problem is solved
- [ ] 7.4 [BOARD] Boot the Orin archive of the rehearsal: once without GPU settings, once with the reference question on the GPU. Done when the answer equals the reference and the checksum of the kernel, speed and temperature are recorded outside the release commit
- [ ] 7.5 [OWNER] Read the notes and give the go for v0.3.0; merge the pull request `feat!: release v0.3.0` from `develop` to `main` with a merge commit and set the tag on it. Done when the draft exists and `git diff origin/main origin/develop` is empty
- [ ] 7.6 [BOARD] Check the draft with `SHA256SUMS` and compare its Orin kernel with the one of 7.4. Equal: no boot needed. Different: repeat the two boots of 7.4. Done when the kernel in the draft has a board record. If it fails: delete the draft, keep the tag, repair as v0.3.1
- [ ] 7.7 [OWNER] Publish the draft, then merge `main` back into `develop` with a merge commit, together with the board record. Done when the container of version 0.3.0 answers `/healthz` on both architectures, the files can be downloaded and checked by the documented command, the documentation site shows the new version, and `develop` contains the newest commit of `main`

## Workflow follow-up

- Create the follow-up changes named in `design.md`, first `spin-models-repair-v1` and `x86-64-boot-repair-v1`, when there is time for them.
- Correct the older CodeQL dismissal comments 27, 28, 135, 136 and 144 on GitHub; owner's go needed.
- Archive this change after v0.3.0 is published. In the same pull request, correct the Purpose of `formal-verification`: after 1.5 and 1.6 a failed TLA+ or SPIN model does stop a merge. Its sentence that the Lean proofs are not run stays until `formal-proving-and-redteam-v1` changes that.
