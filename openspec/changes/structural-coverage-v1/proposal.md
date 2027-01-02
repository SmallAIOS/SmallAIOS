# Proposal

## Why

The `safety-critical` spec requires 100% MC/DC on safety-critical code, but nothing measures it: CI gates on line coverage only (`cargo llvm-cov --fail-under-lines 93`), no list says which code the claim covers, and the pinned compiler (`nightly-2026-02-01`) offers `block`, `branch` and `condition` coverage instrumentation but no MC/DC mode. The claim is therefore unverifiable today, and it grows harder to back with every merge.

Structural coverage has a second half that the first version of this plan left out. DO-178C also asks that the requirements-based tests exercise the **data coupling** and the **control coupling** between components (section 6.4.4; Table A-7 objective 8, levels A to C; MC/DC is objective 5, level A; the design lists what must still be checked in a licensed copy). Condition coverage cannot show this, because it looks at one decision in one file at a time. Two cases from this project:

- On 2027-01-01 the network driver and the interface layer were joined (branch `change/orin-ethernet-v1`, not merged when this was written). The interface offered a receive buffer of 1515 bytes; the driver refuses any buffer shorter than 1518. Each side's own tests passed, and the types matched. Only joining them showed it. The network code is not in the safety-critical scope; the case shows the kind of fault.
- In the capability check, `sys_cap_create` stores an expiry time, and the registry refuses an expired capability when it is given the current time. But `state::check_capability` and `sys_cap_check` always passed 0 as the time, so on this path a capability never expired. The expiry tests called the registry directly and passed. No kernel starts the capability system yet, so no image depended on it. This was found by reading the code for this plan and fixed in a change of its own (#316).

## What Changes

- **Decision and condition coverage are measured.** The coverage jobs instrument with the compiler's `condition` mode, so every boolean condition reports whether it was seen both true and false. A per-crate report is published on every PR.
- **A safety-critical scope manifest.** One checked-in file lists the source files the 100% claim applies to, each with the requirement it traces to. Initial scope: kernel capability and syscall dispatch, boot integrity, the security capability/gate/enforcement path, signature verification, and the audit integrity chain.
- **A scope gate.** Inside the scope, every condition must be observed both ways or carry a recorded justification. The gate starts as a report and becomes blocking once the scope is at 100%.
- **An MC/DC evidence method that works on the pinned toolchain.** A decision whose short-circuit evaluation graph is a tree satisfies MC/DC when every condition is covered both ways, so the gate accepts condition coverage as MC/DC evidence for such decisions. A decision that is not tree-shaped must be rewritten into that form or carry an explicit independence-pair test table that a checker validates.
- **A decision-shape check** that classifies every decision in scope as tree-shaped or not, and fails when a non-tree decision has no validated table.
- **Data and control coupling are measured** (tasks group 8). A checked-in list names the couplings between components in the safety-critical scope and the code it touches: calls, parameters, shared statics, and memory shared with hardware. A tool derives candidates from the source, a person reviews them, and the gate fails when the code has a coupling the list lacks. It starts with capability checks, syscall dispatch and boot integrity.
- **Evidence rule for couplings.** A coupling counts as exercised only by a requirements-based test in which both real components run together. The test names the couplings it exercises, and the tool checks that against the coverage data of that test run alone. This gate also starts as a report and becomes blocking later, on its own schedule.
- **Documentation** of the method, its basis, and what it does not yet provide (tool qualification).

## Capabilities

### New Capabilities
- `structural-coverage`: how decision, condition and MC/DC coverage are measured, where the safety-critical scope is declared, what the scope gate accepts, and how data and control couplings are listed and shown to be exercised.

### Modified Capabilities
- `safety-critical`: the MC/DC requirement is bound to the declared scope and to the accepted evidence method. A requirement for data and control coupling coverage is added.

## Impact

- **CI:** `coverage` and `coverage-threshold` jobs in `.github/workflows/ci.yml`; one new job for the scope gate and one for the coupling gate (both non-blocking at first). Line-coverage numbers and the 93% threshold are unchanged.
- **New files:** `ci/safety-scope.toml`, `ci/safety-couplings.toml`, a host-side analysis tool under `tools/`, `docs/structural-coverage.md`; Justfile recipes.
- **Code in scope:** tests are added, and some compound conditions are restructured, until the scope reaches 100%. No behaviour change is intended. Tests that join components may find faults, such as the expiry case above; each fix is a change of its own.
- **Existing artifacts:** `security/src/audit/mcdc_tests.rs` becomes the first validated independence-pair table. `kernel/src/safety/coverage.rs` (a runtime tracking scaffold with no measurement behind it) is reviewed and either wired to real data or documented as not being coverage evidence.
- **Dependencies:** the decision-shape check needs a Rust parser (`syn`) as a host-only tool dependency; it is never linked into kernel or container builds and needs a `cargo-vet` entry.
- **Out of scope:** DO-330 qualification of the coverage tooling, object-code coverage, and coverage on bare-metal targets (measurement stays on host test builds). Couplings that exist only on the target, such as assembly entry code and memory written by hardware, are listed as open and are not counted as exercised.
