# Design

## Context

See proposal.md for motivation. Facts that shape the approach, observed on 2026-12-20:

- `rustc` at the pinned `nightly-2026-02-01` accepts `-Zcoverage-options=block|branch|condition` and rejects `mcdc`.
- `cargo llvm-cov` runs in two jobs: `coverage` (per-crate lcov for Codecov, hard-coded crate list) and `coverage-threshold` (`--fail-under-lines 93`, crate list from `scripts/test_matrix.py --emit cov-args`).
- `security/src/audit/mcdc_tests.rs` (554 lines) holds hand-written tests arranged per condition for the audit path. Nothing checks that they form independence pairs.
- `kernel/src/safety/coverage.rs` defines coverage-tracking types under `#![allow(dead_code)]`; it is not fed by any measurement.
- `xtask` deliberately has no dependencies. Host tools live under `tools/` (`tools/dsm`, `tools/coverage-probe`).

## Goals / Non-Goals

**Goals:**
- Real condition-level numbers for every crate, from the compiler already in use.
- A bounded, reviewable definition of "safety-critical code".
- MC/DC evidence that a reviewer can check without trusting an unqualified MC/DC instrumenter.
- No change to runtime code size or behaviour: all of this is host-side test tooling.

**Non-Goals:**
- DO-330 qualification of `rustc` coverage, `llvm-cov`, or the new tool.
- Object-code or on-target coverage.
- Raising the workspace-wide line threshold, or setting a workspace-wide condition threshold.
- Pinning a second, older compiler to get an MC/DC mode.

## Decisions

### D1: Instrument with `condition`, not `branch`

`branch` records outcomes only for conditions that drive control flow (`if`, `while`, match guards). `condition` additionally records boolean operands that are computed into a value (`let ok = a && b;`), which is common in validation code. The scope gate needs both. Line coverage comes from the same run, so the 93% gate is unaffected.

*Alternative:* `cargo llvm-cov --branch` only. Simpler flag, but leaves value-context conditions invisible; rejected.

*To confirm during implementation:* that `cargo llvm-cov` passes the option through unchanged (via its own flag or `RUSTFLAGS`) and that `llvm-cov export` JSON carries the branch records per file. Task 1.1 is a spike on one crate before anything else is built.

### D2: Scope is a manifest of files, not attributes in code

`ci/safety-scope.toml` lists `path`, `requirement` (an identifier from `docs/requirements.rst`), and an optional note. It follows the conventions of `ci/test-matrix.toml` (stdlib-parsable subset). File granularity keeps review simple and lets the manifest be diffed; removal needs an entry in a `[[removed]]` log with a reason.

Initial entries (to be confirmed file by file in task 2.2):

| Area | Files |
|---|---|
| Capability checks | `security/src/capability.rs`, `kernel/src/syscall/capability.rs` |
| Syscall dispatch | `kernel/src/syscall/mod.rs` |
| Enforcement and gate | `security/src/enforcement.rs`, `security/src/gate.rs`, `security/src/policy.rs` |
| Boot integrity | `kernel/src/boot_integrity.rs` |
| Audit integrity chain | `security/src/audit/{accumulator,integrity,retention,batch_signing}.rs` |
| Signature verification | the verify entry points under `security/src/crypto/` |
| Model verification | `onnx-rt/src/model_verify.rs` |

*Alternative:* an attribute or doc marker on each function. Finer-grained, but scatters the definition and is easy to omit; rejected for v1.

### D3: Condition coverage counts as MC/DC only for tree-shaped decisions

Rust's `&&` and `||` short-circuit. For a decision whose evaluation graph (its reduced ordered binary decision diagram in source order) is a tree, covering both outcomes of every condition is equivalent to unique-cause MC/DC; this is the published result behind object-branch-coverage arguments for short-circuit languages (Comar, Guitton, Hainque, Quinot, *Formalization and Comparison of MCDC and Object Branch Coverage Criteria*, ERTS 2012). Pure `&&` chains, pure `||` chains, and nestings where no condition is reachable by two paths are trees. `(a && b) || c` is not: `c` is reached from `a` false and from `b` false.

The gate therefore classifies each decision in scope. Tree-shaped: condition coverage suffices. Not tree-shaped: D4 applies. The preferred fix for a non-tree decision is to restructure it (early returns, named sub-decisions), which usually reads better too.

This argument must be reviewed by whoever signs off the project's certification approach; the documentation states the basis and the citation so it can be challenged.

*Alternatives:* (a) wait for compiler MC/DC — no date, and it would still be an unqualified instrumenter; (b) a qualified commercial toolchain — a later, separate decision; (c) hand-written tables for every decision — heavy and error-prone where D3 already gives the answer.

### D4: Independence-pair tables for the remainder

A table is a test-side declaration: the decision's location, its conditions in source order, and for each condition two input vectors with expected outcomes. The checker verifies that each pair differs in exactly that condition (or, for short-circuit masking, in that condition and conditions not evaluated), that outcomes differ, and that the condition list matches the source. The tests in `mcdc_tests.rs` are restated in this form as the first users.

### D5: One host tool, in Rust, parsing with `syn`

The tool (`tools/structural-coverage/`) does four things: validate the manifest, read `llvm-cov export` JSON, parse scoped files to find decisions, their shape, and inline test modules, and join the two by source span. Parsing Rust reliably needs a real parser; `syn` is the standard one. It is a host-only dependency of one tool crate, classified in `ci/test-matrix.toml`, with a `cargo-vet` exemption entry and no path into kernel or container builds.

*Alternative:* a Python script with regular expressions, matching `scripts/test_matrix.py`. No new dependency, but cannot classify nested boolean expressions correctly; rejected for the shape check. Manifest validation alone could be Python, but one tool is simpler than two.

### D6: Justifications live beside the manifest

`ci/safety-scope-justifications.toml`: file, line anchor text (not a bare line number, so edits do not silently move it), missing outcome, reason, approver. The gate fails on stale entries so the list cannot rot.

### D7: Enforcement in two stages

A new job, `Structural Coverage (scope, report-only)`, runs the gate and uploads the gap list without failing. When the gap list is empty the job is renamed and made failing in a one-line change, and the user decides separately whether to add it to branch protection. This avoids a red check on every PR during burn-down and avoids the "required but toothless" pattern already present for TLA+.

### D8: `kernel/src/safety/coverage.rs`

Not evidence of coverage. Task 5.3 documents that in the module and in `docs/structural-coverage.md`; removing or repurposing the module is left to a later change because other compliance modules reference its types.

## Risks / Trade-offs

- **`condition` mode is unstable and may change or disappear on a toolchain bump** → the job fails loudly rather than degrading (spec scenario); the toolchain-upgrade checklist gains a line to re-run the spike.
- **Macro-generated and inlined code may report conditions with no source decision, or the reverse** → the join reports unmatched records as their own category; they must be zero in scope or justified.
- **The tree-shape argument is rejected by a certification reviewer** → every decision would then need a D4 table; the checker and table format already exist, so the cost is test-writing, not redesign.
- **Burn-down is larger than expected** → scope entries are added area by area (tasks 6.x); the report-only stage means partial progress is still visible and mergeable.
- **Coverage job time grows** → `condition` adds counters; measured in task 1.1. If the job exceeds its budget, the scoped crates are instrumented with `condition` and the rest with `branch`.
- **Restructuring conditions in safety-critical code is itself a change to that code** → each restructure lands with its tests in the same commit and no behaviour change.

## Migration Plan

1. Spike and measurement land first; no gate. 2. Manifest and tool land with the report-only job. 3. Scope areas are burned down one at a time. 4. Enforcement is switched on. Rollback at any stage is reverting the CI job; no product code depends on the tooling.

## Open Questions

- Which body or person approves justifications (the `approver` field)? The field is recorded either way; who may fill it is a process decision.
- Whether the enforcing job should be added to branch protection is left to the repository owner once it is green.
