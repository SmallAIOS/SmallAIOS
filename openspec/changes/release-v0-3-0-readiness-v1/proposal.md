# Proposal

> Planning only; no product code is changed yet. The change is named `release-v0-3-0-readiness-v1` because OpenSpec allows no dots in a name.

## Why

v0.3.0 will be the first release in which Granite answers on the Orin's GPU without Linux. The last release, v0.2.1, is from April 2026, and `develop` is 347 commits ahead of it.

Recent audits found places where the project says more than it does, and CI jobs that are green although their tool failed or never ran. The release steps themselves are also broken: both earlier releases went out with the text "Release v0.2.x" as their only notes.

SmallAIOS is a prototype that is worked on in short sessions. Open gaps are acceptable, hidden ones are not. So this change fixes the short list that misleads or is unsafe, says plainly what does not work, and gives everything else a named place for later.

## What Changes

- **A complete gap table** (`design.md`): what is promised where, what the code does, the danger, and one treatment for each.
- **CI jobs that can fail.** Shell steps stop on a failed tool in a pipe, the RISC-V boot is really checked, TLA+ and SPIN results count, and one summary job covers all mandatory jobs.
- **Small repairs that would mislead a user of the release:** `/metrics` always reports zero, the default compose service can never become healthy, `--health-check` always says "ok", a build with `cuda` and `safetensors` does not compile, two scripts call a Makefile that does not exist, and one guide advises a power mode that can damage an Orin NX.
- **Release mechanics:** hand-written notes that must exist, a draft that the owner publishes, a board check before the tag, checksums, no silently missing files, and a repaired runbook.
- **A kernel image for the Orin NX as a release file,** without NVIDIA's firmware, compiled GPU kernels or model weights, with instructions for getting each.
- **The x86-64 bare-metal kernel is no longer a release file** until it has booted once.
- **Merge order and release steps** up to the tag, which needs the owner's go.

Not part of this change: the cryptography work. `security-honest-refusal-v1`, `pqc-fips-conformance-v1` and `pqc-cnsa2-migration-v1` own it (branch `change/pqc-foundation`). This change only names which of their tasks must be done before v0.3.0.

## Capabilities

### New Capabilities
- `ci-gate-integrity`: a CI job that is meant to protect the project fails when its tool fails, did not run or was skipped.
- `release-process`: what a release contains, what its notes must say, and what must have happened before it is published.

### Modified Capabilities
- `formal-verification`: "Model Checking CI Integration" gets a public list of known failing models and counts unfinished runs as not verified.
- `coverage-integration-tests`: "Container Boot Sequence Tests" follows the repaired container. `--health-check` is tested against a running server and must fail without one, and `/metrics` must report counted values only, without memory usage and uptime.

The rule "unfinished security code refuses" is a requirement of `crypto-algorithm-policy` in `security-honest-refusal-v1` and is not repeated here.

## Impact

- **CI and release:** `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `scripts/`, `.githooks/pre-commit`, `tools/ci/check-gate-parity.sh`, `Justfile`, `release.toml`, `ci/test-matrix.toml`.
- **Code, small changes only:** `onnx-rt/src/session.rs`, `container/src/handlers.rs`, `container/src/main.rs`, `docker-compose.yml`.
- **Documents:** `docs/release-runbook.md`, a new `docs/releases/v0.3.0.md`, `CHANGELOG.md`, `CLAUDE.md`, `README.md`, the Orin board guide.
- **GitHub settings, by the owner only:** required checks on `develop` and `main`, deployment branches of the documentation site.
- **Pull requests:** #286 to #301 and the local plan branches; the order is in `design.md`.
- **Expect red jobs at first.** Jobs that hid errors will show them.
