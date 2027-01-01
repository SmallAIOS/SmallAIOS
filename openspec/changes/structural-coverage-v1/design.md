# Design

## Context

See proposal.md for motivation. Facts that shape the approach, observed on 2026-12-20:

- `rustc` at the pinned `nightly-2026-02-01` accepts `-Zcoverage-options=block|branch|condition` and rejects `mcdc`.
- `cargo llvm-cov` runs in two jobs: `coverage` (per-crate lcov for Codecov, hard-coded crate list) and `coverage-threshold` (`--fail-under-lines 93`, crate list from `scripts/test_matrix.py --emit cov-args`).
- `security/src/audit/mcdc_tests.rs` (554 lines) holds hand-written tests arranged per condition for the audit path. Nothing checks that they form independence pairs.
- `kernel/src/safety/coverage.rs` defines coverage-tracking types under `#![allow(dead_code)]`; it is not fed by any measurement.
- `xtask` deliberately has no dependencies. Host tools live under `tools/` (`tools/dsm`, `tools/coverage-probe`).

Facts for the coupling part, observed on 2027-01-01:

- `just dsm` writes `build/analysis/dsm-matrix.json`: a list of workspace crates and a matrix that says, per pair, whether one depends on the other (normal, dev or build). It comes from `cargo metadata`. `tools/dsm` computes propagation cost, fan-in and fan-out, clusters and layering from that matrix. `just modgraph` draws `uses` edges between the items of a crate. None of them holds calls across crates, parameters, statics, or memory shared with hardware.
- On bare metal everything runs in one address space without a split between kernel and user mode (`docs/architecture.md`). No page table stands between two components, so a wrong pointer or length from one can damage any other. Every component boundary is therefore only as strong as the code on both sides.
- Syscall arguments are six `usize` values (`SyscallArgs`). The handlers turn them back into pointers, lengths and identifiers, so the compiler cannot check that caller and handler mean the same thing.
- `kernel/src/state.rs` holds the capability registry, allocators, random generator and boot measurement log in one static behind `UnsafeCell`. It is `Sync` by an `unsafe impl` whose reason is that interrupts are masked; the compiler does not check that reason.
- `dispatch` calls handlers through a table of function pointers, and is itself called from assembly on x86-64. A tool that follows ordinary Rust calls finds neither link.
- No kernel starts the capability system yet, and no boot code calls the functions in `kernel/src/boot_integrity.rs`. Their callers today are tests.
- The `aarch64` and `riscv64` crates are excluded from the host tests (`ci/test-matrix.toml`).
- Boot integrity is behind the `verified-boot` feature, which has its own unit test job but is not part of either coverage job. The condition gate needs that feature too, or `kernel/src/boot_integrity.rs` shows no data (task 6.5).
- `docs/requirements.rst` has no requirement for boot integrity.

## Goals / Non-Goals

**Goals:**
- Real condition-level numbers for every crate, from the compiler already in use.
- A bounded, reviewable definition of "safety-critical code".
- MC/DC evidence that a reviewer can check without trusting an unqualified MC/DC instrumenter.
- A reviewed list of the couplings between safety-critical components, and evidence from tests that join the real components.
- No change to runtime code size or behaviour: all of this is host-side test tooling.

**Non-Goals:**
- DO-330 qualification of `rustc` coverage, `llvm-cov`, or the new tool.
- Object-code or on-target coverage.
- A certification claim. This work produces evidence a reviewer can look at; it does not meet an objective by itself.
- Couplings inside one component, and couplings between components that are both outside the scope.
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

The tool (`tools/structural-coverage/`) does four things: validate the manifest, read `llvm-cov export` JSON, parse scoped files to find decisions, their shape, and inline test modules, and join the two by source span. Group 8 adds a fifth: list couplings and check their evidence (D9 to D13). Parsing Rust reliably needs a real parser; `syn` is the standard one. It is a host-only dependency of one tool crate, classified in `ci/test-matrix.toml`, with a `cargo-vet` exemption entry and no path into kernel or container builds.

*Alternative:* a Python script with regular expressions, matching `scripts/test_matrix.py`. No new dependency, but cannot classify nested boolean expressions correctly; rejected for the shape check. Manifest validation alone could be Python, but one tool is simpler than two.

### D6: Justifications live beside the manifest

`ci/safety-scope-justifications.toml`: file, line anchor text (not a bare line number, so edits do not silently move it), missing outcome, reason, approver. The gate fails on stale entries so the list cannot rot.

### D7: Enforcement in two stages

A new job, `Structural Coverage (scope, report-only)`, runs the gate and uploads the gap list without failing. When the gap list is empty the job is renamed and made failing in a one-line change, and the user decides separately whether to add it to branch protection. This avoids a red check on every PR during burn-down and avoids the "required but toothless" pattern already present for TLA+.

### D8: `kernel/src/safety/coverage.rs`

Not evidence of coverage. Task 5.3 documents that in the module and in `docs/structural-coverage.md`; removing or repurposing the module is left to a later change because other compliance modules reference its types.

### D9: What counts as a coupling, and between what

- **Control coupling:** one component decides whether, when or in which order code of another runs. Here: calls, including those through trait objects, function pointers and assembly, and flags that switch behaviour, such as `AUTH_GATE_ENABLED`.
- **Data coupling:** one component depends on data that another one sets. Here: parameters and return values, shared statics, and memory shared with hardware or firmware.

These are our working definitions in our own words, not the text of the standard.

A component is a named group of source files, declared in the coupling list. A file that is in no group counts as part of the top-level module of its crate. Every scoped file of an area under analysis must be in a group. A coupling is in scope when it crosses a component boundary and at least one side is in `ci/safety-scope.toml`. So `kernel/src/state.rs` is reached although D2 does not list it: it sits between the syscall handlers and the capability registry.

The work goes area by area. The list names the areas under analysis, first these three:

| Area | Interfaces to start with |
|---|---|
| Capability checks | handlers → `state::check_capability` → `CapRegistry`; the registry static; the current task from `syscall/task.rs`; time and expiry |
| Syscall dispatch | entry code → `dispatch`; the handler table; the order of the role check and the handler; raw arguments → handler |
| Boot integrity | boot data (device tree, Multiboot2, kernel image) → `measure_*`; signature check in `security`; the measurement log static; the verification policy |

Areas of the manifest that are not under analysis are printed as "not analysed", never as covered.

*Alternative:* use crates as components, which the DSM tool already knows. Too coarse: most of the links above are inside the `kernel` crate; rejected.

### D10: The list is checked in, derived by tool, reviewed by a person

`ci/safety-couplings.toml` has one entry per coupling:

- an identifier that is never reused (`CPL_001`), the kind, and the two components with file and function or static
- what crosses: for data, its meaning, unit, valid range, who owns it and who must write first; for control, the condition and the order
- `cases`: the named situations a test must reach, such as `largest`, `one-too-long`, `expired`, `refused`
- the requirement it serves, from `docs/requirements.rst`
- the reviewer and the date

The tool parses the files with `syn` (D5) and lists candidates: calls that leave a component, uses of a static from another component, and places where memory may be shared with something outside Rust (raw pointer access, `from_raw_parts`, volatile access, inline assembly). The DSM matrix serves as a cross-check only: a listed call between two crates that do not depend on each other is a mistake in the list.

`syn` reads syntax and knows no types. It cannot always tell which function a method call, a trait object, a function pointer or a macro leads to. Such a place is reported as **unresolved** and must be matched to a list entry, or marked as no coupling with a reason. It is never dropped silently. For a trait, each production implementation is a coupling of its own.

The gate fails when a candidate is not in the list, when an entry no longer matches the code, when a signature or a static's type has changed since the review, or when the review fields are empty. The tool finds places; only a person can say what the data means. A tool that writes the unit column by itself would prove nothing.

*Alternative:* take the calls from the compiler (its intermediate code or an index made by `rust-analyzer`). This knows types and resolves more. Task 8.1 compares both on the capability area; if `syn` leaves too much unresolved, the source of candidates is replaced and the list format stays.

### D11: What Rust already rules out, and what it does not

| Ruled out in safe Rust | Not ruled out |
|---|---|
| wrong number or type of arguments | wrong size: a `&mut [u8]` of 1515 bytes and one of 1518 have the same type |
| reading an uninitialised value or through a null reference | wrong unit: seconds, ticks and "0 means no expiry" are all `u64` |
| use after free, two writers through references | wrong order: using a component before it is set up, or two flags set in the wrong order |
| data races on ordinary shared data | agreement on global state: a static behind `UnsafeCell`, or an atomic that two sides read differently |
| forgetting a case of an enum in a `match` without a wildcard | wrong reading of an answer, such as "no data" against "enough for now" |
| | anything behind `unsafe`, assembly or raw syscall arguments |
| | memory that hardware or firmware writes: the compiler cannot see the writer |

So the list records no cases for what the left column covers in safe code. Its effort goes to the right column. Where a type can carry the fact (a fixed-size array, a type for a time, a compile-time assertion between two constants), that is the better fix, and the entry says so. In the network example such a fix was one shared constant for the buffer size.

### D12: What counts as exercised

A test names its couplings and its requirement in doc comments, which `syn` can read:

```rust
/// Requirement: REQ_031
/// Couplings: CPL_004/granted, CPL_004/refused
#[test]
```

A case is **exercised** when all of this holds:

1. The test names it, and names a requirement that the list entry also names.
2. The tool runs this test alone, with its own coverage data, and the test passes. Coverage of a whole test run cannot say which test reached what.
3. In that run the calling place and the called function both ran, in production code. For a static, the writing place and the reading place both ran.
4. Neither side is a stand-in. Functions in test modules, in `tests/`, or behind `test-mocks` do not count as a side. A stand-in elsewhere in the test is allowed if it is not a side of this coupling.

The network example shows rule 4. The interface layer tested with its loopback device, and the driver tested with a buffer chosen by its own test, could both reach full condition coverage and still exercise nothing of the coupling between them. The driver with a model of the chip, joined to the real interface layer, does exercise that coupling. It does not exercise the coupling between driver and chip, because the chip is a stand-in.

**What the coverage data cannot show.** It shows that code ran, not with which values, in which order, or that the test checks the result. It also cannot prove that the call came from the named place if the test calls the function directly as well. So the reviewer of the list confirms, per case, that the test really produces the case and checks the outcome. The report keeps "ran together" (tool) and "case confirmed" (person) apart, and a case counts only with both. The confirmation is recorded per case in the coupling list with the test's name, the reviewer, the date and a checksum of the test's source; a changed test must be confirmed again.

*Alternative:* count a coupling as exercised when any test reaches both sides. Needs no markers, but would accept unit tests and chance; rejected.

### D13: Couplings that host tests cannot reach

Assembly entry → `dispatch`, real boot code → `measure_*`, and memory written by firmware or a device exist only on the target. They stay in the list with the state `target-only` and a reason. They are counted and printed on their own, never as exercised. Existing QEMU and board runs may be named as supporting information; they give no coverage data, so they do not change the state. A coupling whose only callers are tests has the state `no-production-caller`, with the same treatment. Both apply today to parts of the first areas. Entries in these two states need no matching candidate in the source; when one appears, the entry is stale and must be reviewed again.

A case that cannot happen at all is justified in `ci/safety-scope-justifications.toml` (D6), with the coupling and case in place of file, line anchor and missing outcome.

### D14: A gate of its own, in two stages

A second job, `Coupling Coverage (scope, report-only)`, follows the pattern of D7. It is separate so that the condition gate can become blocking without waiting for it. It is switched to failing when, in the areas under analysis, nothing is unlisted, unresolved, stale or unreviewed, and every case is exercised, justified, or has a state from D13. The published figure is the number of exercised cases out of all cases that are not justified. `target-only` and `no-production-caller` cases stay in the total, so the figure may be below 100% while the gate is green, and the report says why. Adding an area that is not complete yet does not put the job back to reporting: the area is added in the same change that completes it.

### D15: Requirement links

A requirements-based test needs a requirement. Capability checks have `REQ_031` and syscall dispatch has `REQ_012`. Both are short, and boot integrity has none. Task 8.3 adds the missing one and the detail the cases need, for example that an expired capability is refused. Without it the tests would be derived from the code and could only show that the code does what it does.

## Risks / Trade-offs

- **`condition` mode is unstable and may change or disappear on a toolchain bump** → the job fails loudly rather than degrading (spec scenario); the toolchain-upgrade checklist gains a line to re-run the spike.
- **Macro-generated and inlined code may report conditions with no source decision, or the reverse** → the join reports unmatched records as their own category; they must be zero in scope or justified.
- **The tree-shape argument is rejected by a certification reviewer** → every decision would then need a D4 table; the checker and table format already exist, so the cost is test-writing, not redesign.
- **Burn-down is larger than expected** → scope entries are added area by area (tasks 6.x); the report-only stage means partial progress is still visible and mergeable.
- **Coverage job time grows** → `condition` adds counters; measured in task 1.1. If the job exceeds its budget, the scoped crates are instrumented with `condition` and the rest with `branch`.
- **The coupling list becomes a long list nobody reads** → only component boundaries, only three areas at first, and no cases for what the type system covers (D11).
- **Too many unresolved places** → measured in task 8.1 before the list is written.
- **One run per marked test costs time** → only marked tests run alone; the time is recorded in task 8.9.
- **A marker is added to a test that proves little** → the tool catches a pair that did not run together; the rest depends on the review (D12).
- **Restructuring conditions in safety-critical code is itself a change to that code** → each restructure lands with its tests in the same commit and no behaviour change.

## Migration Plan

1. Spike and measurement land first; no gate. 2. Manifest and tool land with the report-only job. 3. Scope areas are burned down one at a time. 4. Enforcement is switched on. 5. The coupling list, its checks and its own report-only job (group 8) may start once the measurement, the manifest and the tool exist; they do not hold up steps 3 and 4, and become blocking on their own. Rollback at any stage is reverting the CI job; no product code depends on the tooling.

## Open Questions

- Which body or person approves justifications (the `approver` field)? The field is recorded either way; who may fill it is a process decision.
- Whether the enforcing job should be added to branch protection is left to the repository owner once it is green.
- Who reviews the coupling list? The `safety-critical` spec asks for a person other than the developer. The field is recorded either way.
- Is the component split in D9 the right one? It decides what is counted.
- Should `kernel/src/state.rs` join the scope manifest? It holds `check_capability`, so its own conditions matter too. Task 2.2 confirms the manifest file by file.
- Answered: capability expiry had no effect through the syscall path (see proposal.md). The owner chose to fix it first, in a separate change (#316). The coupling test of task 8.10 still covers it.

**Points about the standard to check in a licensed copy, before anything is cited as fact:**

- The section and objective numbers in proposal.md, and for which levels objective 8 asks for independence.
- How the standard and its supporting papers define a component and a coupling, and whether our definitions in D9 fit. The certification authorities' position paper CAST-19 is about this topic; whether it is still current is not checked.
- Whether named cases with a reviewer's confirmation are accepted as showing that a data coupling was exercised.
- Whether evidence from host test builds is accepted for couplings at all, or must be repeated on the target.
