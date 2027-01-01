# Proposal

## Why

The `safety-critical` spec requires 100% MC/DC on safety-critical code, but nothing measures it: CI gates on line coverage only (`cargo llvm-cov --fail-under-lines 93`), no list says which code the claim covers, and the pinned compiler (`nightly-2026-02-01`) offers `block`, `branch` and `condition` coverage instrumentation but no MC/DC mode. The claim is therefore unverifiable today, and it grows harder to back with every merge.

## What Changes

- **Decision and condition coverage are measured.** The coverage jobs instrument with the compiler's `condition` mode, so every boolean condition reports whether it was seen both true and false. A per-crate report is published on every PR.
- **A safety-critical scope manifest.** One checked-in file lists the source files the 100% claim applies to, each with the requirement it traces to. Initial scope: kernel capability and syscall dispatch, boot integrity, the security capability/gate/enforcement path, signature verification, and the audit integrity chain.
- **A scope gate.** Inside the scope, every condition must be observed both ways or carry a recorded justification. The gate starts as a report and becomes blocking once the scope is at 100%.
- **An MC/DC evidence method that works on the pinned toolchain.** A decision whose short-circuit evaluation graph is a tree satisfies MC/DC when every condition is covered both ways, so the gate accepts condition coverage as MC/DC evidence for such decisions. A decision that is not tree-shaped must be rewritten into that form or carry an explicit independence-pair test table that a checker validates.
- **A decision-shape check** that classifies every decision in scope as tree-shaped or not, and fails when a non-tree decision has no validated table.
- **Documentation** of the method, its basis, and what it does not yet provide (tool qualification).

## Capabilities

### New Capabilities
- `structural-coverage`: how decision, condition and MC/DC coverage are measured, where the safety-critical scope is declared, and what the scope gate accepts.

### Modified Capabilities
- `safety-critical`: the MC/DC requirement is bound to the declared scope and to the accepted evidence method.

## Impact

- **CI:** `coverage` and `coverage-threshold` jobs in `.github/workflows/ci.yml`; one new job for the scope gate (non-blocking at first). Line-coverage numbers and the 93% threshold are unchanged.
- **New files:** `ci/safety-scope.toml`, a host-side analysis tool under `tools/`, `docs/structural-coverage.md`; Justfile recipes.
- **Code in scope:** tests are added, and some compound conditions are restructured, until the scope reaches 100%. No behaviour change is intended.
- **Existing artifacts:** `security/src/audit/mcdc_tests.rs` becomes the first validated independence-pair table. `kernel/src/safety/coverage.rs` (a runtime tracking scaffold with no measurement behind it) is reviewed and either wired to real data or documented as not being coverage evidence.
- **Dependencies:** the decision-shape check needs a Rust parser (`syn`) as a host-only tool dependency; it is never linked into kernel or container builds and needs a `cargo-vet` entry.
- **Out of scope:** DO-330 qualification of the coverage tooling, object-code coverage, and coverage on bare-metal targets (measurement stays on host test builds).
