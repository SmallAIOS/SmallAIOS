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

- [ ] 2.1 [PC] `/metrics`: report the real number of loaded models and requests, and remove a value that nobody counts (B2). Done when a test loads a model, sends two requests and reads 1 and 2
- [ ] 2.2 [PC] Let `--health-check` ask the running server at `/healthz` and end with an error if there is no good answer; use it in the default compose service, and look at the CI and test steps that call it without a server (B3). Done when `docker compose up` shows "healthy", and the option fails when no server runs
- [ ] 2.3 [PC] Let `scripts/qemu-boot-inference-test.sh` and `scripts/qemu-net-test.sh` call `just` instead of `make` (B4). Done when neither calls `make`, and the first one with `riscv` gets as far as starting the emulator
- [ ] 2.4 [PC] Remove `arch/nvidia/firmware/LICENSE-NVIDIA` or replace it with a pointer to the real licence and "no firmware is stored here" (B5). Done when no text in the repository grants rights to NVIDIA's files without naming its source
- [ ] 2.5 [PC] Confirm that groups 2 and 3 of `security-honest-refusal-v1` are done and merged (B9, C1 to C4, C6 to C8, C12 to C14, O6). Do not do them here. Done when each refusal has its test on `develop`, and `docs/boot-security-matrix.md` no longer says "SmallAIOS-verified"
- [ ] 2.6 [PC] Do task 3.3 of `llm-host-comparison-v1` before the release and tick it there (B10). Done when no page tells an Orin NX user to set power mode 0 or run `jetson_clocks` without first checking which mode that is on the board
- [ ] 2.7 [PC] Print "routing file is not read yet, no CAN message reaches a model" when `SMALLAIOS_CAN_ROUTING` is set, and say the same in `docs/can-inference.md` and `CLAUDE.md` (B11). Done when a test finds the line

## 3. Dependencies

- [ ] 3.1 [PC] Prepare #287 (`serde`, replaces a withdrawn version), #288 (`libc`) and #269 (`toml`): add the `cargo-vet` entries after looking at the differences. Done when all jobs including "Dependency Audit" are green on the three
- [ ] 3.2 [PC] Rebase #266 (`memmap2`) and see whether `cargo-deny` still reports RUSTSEC-2026-0385. Done when it is green, or closed with the reason
- [ ] 3.3 [OWNER] Merge them between the merge groups, and leave #286 open with a note that it follows v0.3.0 (O8). Done when only #286 is left of the five

## 4. Release mechanics

- [ ] 4.1 [PC] Write `docs/releases/v0.3.0.md`: what works and where it was seen, what is only a library, "Not protected today", removed (x86-64 file), breaking changes, known problems. Speed only with its record. Done when each sentence about function or speed names its evidence and all **SAY** rows of the gap table are in it
  - State on 2026-12-31: written as a draft, not done. Each sentence about function or speed names a file, a CI job or a record, and all 18 **SAY** rows of the gap table have a line. 18 lines still say "to be confirmed": the figures of the GPU run of 2026-12-31 (its record is not on this branch), and statements that wait for tasks 1.4, 1.5, 2.1, 2.2, 2.7, 5.1, 5.2, 5.3, for groups 2 and 3 of `security-honest-refusal-v1` and for `pqc-fips-conformance-v1`. The release workflow refuses the notes while one such line is left. Remains: settle each of these lines from its record or its merged task, and remove the draft block at the top
- [ ] 4.2 [PC] `release.yml`, files: list in `ci/release-files.toml`, failure on a missing file, notes or test result, `SHA256SUMS`, draft instead of publishing, start by hand as rehearsal without a draft (E3, E4). Done when a rehearsal builds all files, and one each with a file, the notes and a test result missing stops before the draft
  - State on 2026-12-31: written, not run on GitHub, so not done. `ci/release-files.toml` is the list, `scripts/release_files.py assemble` is the check, and `release.yml` has the three ways in: tag to draft, published draft to container, start by hand as rehearsal. On the PC, the shell steps of the workflow were taken out of the file and run against a made-up file tree, 27 cases: a complete set gives `SHA256SUMS` that `sha256sum --check` accepts; a missing file, missing notes and a missing test result each stop with the name before anything is written; a changed file is found; `gh` was a stand-in. The three kernels were built with the workflow's own build step. The list still names `smallaios-x86_64` (task 5.2 removes it) and not yet the Orin archive (task 5.1). Remains: the rehearsal on GitHub, once with `leave_out=nothing` and once each with `file`, `notes` and `test-result`, on a commit whose `Cargo.toml` has the version of the notes
- [ ] 4.3 [PC] `release.yml`, container and licences: push the container and move `latest` only after publishing, and add the generated list of licences (E4). Done when a rehearsal builds the container for both architectures without pushing it, and the list names every crate in the binaries
  - State on 2026-12-31: written, not run on GitHub, so not done. The container is built without a push on a tag and in a rehearsal, and pushed only by the job that runs when the draft is published; `latest` moves there, and not for a pre-release. `scripts/license_list.py --verify` writes `THIRD-PARTY-LICENSES.md` and compares it with the crates that Cargo plans to compile for each binary: on this branch 13 crates, one of them third-party (`libc`), none missing in five binaries, and a list without `libc` is refused. The Rust toolchain's own libraries and musl are named as a group, not crate by crate. Remains: the rehearsal on GitHub that builds the image for both architectures; no image was built on the PC
- [x] 4.4 [PC] Changelog on `develop` with an explicit version, `release.toml` without hook and `main`-only rule (E1, O2). Done when a trial in a copy of the repository gives a `CHANGELOG.md` with sections 0.3.0, 0.2.1 and 0.2.0, version 0.3.0 in all crates, and no tag
  - Done on 2026-12-31, in a copy of the repository outside the working tree: `just changelog 0.3.0 bf16d47` gave a `CHANGELOG.md` with the sections 0.3.0, 0.2.1 and 0.2.0, and `just release 0.3.0` set 0.3.0 in all 28 crates and in `Cargo.lock` with one commit and no tag (tags before and after: v0.2.0, v0.2.1). `bf16d47` is the merge of v0.2.1 into `develop`; later releases need no such commit, which a second copy showed for 0.3.1. Section 0.2.1 was written once from the three commits that its squash contained. The changelog and the version commit for the real 0.3.0 belong to task 7.2
- [ ] 4.5 [PC] Rewrite `docs/release-runbook.md` and the release part of `CLAUDE.md` for the order of package 7, with the merge back and how to withdraw (E2, E5). Done when someone can go through it in a copy of the repository without a step outside the text
  - State on 2026-12-31: rewritten, not done. Every `git`, `just` and script command of steps 2, 3, 6 and 9 was run as written in a copy with a made-up remote: the merge commit left no difference between `main` and `develop`, the tag was on it, and after the merge back `develop` contained `main`. The first walk showed that step 1 ran `suggest-release-bump.sh` on the wrong branch; it is now in step 2. The `gh` and `docker` commands were only compared with the options the tools have. Remains: go through steps 4, 7, 8 and 10 for real, which happens with the rehearsal and tasks 7.3 to 7.7; correct the text where it does not fit
- [ ] 4.6 [OWNER] Allow `main` for the `github-pages` environment (E6, O9). Done when the environment lists `main`; the proof comes with 7.7

## 5. Orin image as a release file

- [ ] 5.1 [PC] Add a CI job that builds the archive of design decision 11, unpacks it and applies the rules of `scripts/check-no-gpu-firmware.sh` (name, checksum, first bytes; it comes with merge group 4) and a rule for model files (E7). Done when the archive has the right files, and a planted firmware file, a newly built GPU image and a model file each make it fail
- [ ] 5.2 [PC] Take `smallaios-x86_64` out of the release files, and let `just run-x86` say that no boot is recorded (B6, O4). Done when the rehearsal no longer lists it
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
