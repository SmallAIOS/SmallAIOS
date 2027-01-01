# Tasks

Order: groups 1 to 7 as numbered. Group 8 (data and control coupling) needs groups 1 to 3 only. It may run beside groups 4 to 7, and they do not wait for it.

## 1. Measurement

- [ ] 1.1 Spike: run the coverage command with `condition` instrumentation on `smallaios-security`, confirm `llvm-cov export` JSON carries per-condition true/false counts, and record command, job time delta and one sample record in `docs/structural-coverage.md`
- [ ] 1.2 Enable `condition` instrumentation in both coverage jobs (`coverage`, `coverage-threshold`) in `.github/workflows/ci.yml`; verify the line-coverage percentage on `develop` is unchanged to two decimals and the 93% gate still passes
- [ ] 1.3 Make the job fail with a named-toolchain message when the option is rejected; verify by running it once with a deliberately wrong option value locally
- [ ] 1.4 Publish a per-crate condition summary (conditions, covered both ways, percent) as a job summary and artifact; verify it appears on a test PR run
- [ ] 1.5 Add `just coverage-conditions` reproducing the summary locally; verify its numbers match the CI artifact for the same commit

## 2. Scope manifest

- [ ] 2.1 Define the `ci/safety-scope.toml` and `ci/safety-scope-justifications.toml` formats (entries, removal log) in `docs/structural-coverage.md`
- [ ] 2.2 Write the initial manifest from design D2, confirming each file and its requirement identifier against `docs/requirements.rst`; verify every listed path exists
- [ ] 2.3 Add `safety-scope.toml` to the documentation index and to `docs/traceability.rst`

## 3. Analysis tool

- [ ] 3.1 Create `tools/structural-coverage/` as a host-only workspace member with `syn`; classify it in `ci/test-matrix.toml`, add the `cargo-vet` entry, and verify `python3 scripts/test_matrix.py --verify`, `cargo deny check` (no new findings) and `just arch-check` pass
- [ ] 3.2 Implement manifest validation (missing file, missing requirement id, removal without log entry) with unit tests for each failure
- [ ] 3.3 Implement decision extraction and tree-shape classification, with unit tests covering pure `&&`, pure `||`, nested tree, `(a && b) || c`, negation, value-context expressions, match guards and `while` conditions
- [ ] 3.4 Implement inline test-module exclusion, with a unit test on a file mixing production and `#[cfg(test)]` code
- [ ] 3.5 Implement the join of coverage records to decisions by span, reporting unmatched records as their own category; unit-test with a recorded export fixture
- [ ] 3.6 Implement justification handling including stale detection, with unit tests for accepted, missing and stale entries
- [ ] 3.7 Implement independence-pair table validation (differs-in-one with short-circuit masking, outcome differs, conditions match source), with unit tests for valid, missing-condition and mismatched tables
- [ ] 3.8 Add `just coverage-scope` running the gate locally and document its output in `docs/structural-coverage.md`

## 4. Report-only gate

- [ ] 4.1 Add the CI job `Structural Coverage (scope, report-only)` that runs the gate and uploads the gap list without failing; verify on a PR that it reports gaps and stays green
- [ ] 4.2 Record the first gap list (counts per scoped file, tree and non-tree decisions) in `docs/structural-coverage.md` as the baseline

## 5. Existing artifacts and documentation

- [ ] 5.1 Restate `security/src/audit/mcdc_tests.rs` as validated independence-pair tables where the decisions are non-tree, and as ordinary tests otherwise; verify the checker accepts them and the security test count does not drop
- [ ] 5.2 Write the method section of `docs/structural-coverage.md`: evidence rules, the tree-shape basis with its citation, and the stated limits (no DO-330 qualification, host source-level measurement)
- [ ] 5.3 Mark `kernel/src/safety/coverage.rs` as not being coverage evidence in its module docs and in `docs/structural-coverage.md`
- [ ] 5.4 Update `README.md`, `CLAUDE.md` and `docs/architecture.md` so 100% MC/DC is described as a target with the measured scope figure; verify no document states it as achieved

## 6. Burn-down

- [ ] 6.1 Audit integrity chain files: add tests or restructure until the gate reports no gaps for them
- [ ] 6.2 Capability check files: same
- [ ] 6.3 Enforcement, gate and policy files: same
- [ ] 6.4 Syscall dispatch: same
- [ ] 6.5 Boot integrity and signature/model verification entry points: same
- [ ] 6.6 Review every justification in force; verify each names a condition that cannot take the missing outcome and has an approver

## 7. Enforcement

- [ ] 7.1 Switch the job to failing and rename it; verify with a throwaway branch that removing one scoped test turns the job red
- [ ] 7.2 Add the job to `change-gates` `needs` and run `tools/ci/check-gate-parity.sh`; record in `CLAUDE.md` whether it is a required check

## 8. Data and control coupling

- [ ] 8.1 Spike on the capability area: list cross-component calls and uses of statics with `syn`, and compare with a source that knows types (compiler output or a `rust-analyzer` index); record found, missed and unresolved places in `docs/structural-coverage.md` and choose the source of candidates (design D10)
- [ ] 8.2 Define the `ci/safety-couplings.toml` format (components, areas under analysis, entries with cases, requirement, state, review fields and the confirmation per case) and the coupling form of a justification in `docs/structural-coverage.md`
- [ ] 8.3 Add the missing requirement for boot integrity to `docs/requirements.rst`, and the detail that the coupling cases of capability checks and syscall dispatch need (design D15); verify that every requirement the list names exists
- [ ] 8.4 Implement candidate extraction (calls leaving a component, statics used from another component, raw memory access and assembly), with unit tests for a path call, a method call, a trait object, a function pointer table, a static behind an accessor function, and an unresolved place that must be reported
- [ ] 8.5 Implement list validation (unlisted, unresolved, stale, changed signature or type, missing review fields, unknown requirement, scoped file in no component), with a unit test for each failure
- [ ] 8.6 Implement the test markers and the check of each marked test against its own coverage data, run alone; unit-test with recorded fixtures: both sides ran, one side did not run, a side is a stand-in, unknown coupling or case, requirement does not match, confirmation missing or older than the test
- [ ] 8.7 Write the list for the three first areas from the tool's candidates, including the couplings with assembly, firmware and hardware as `target-only`; verify that the tool reports nothing unlisted or unresolved for these areas
- [ ] 8.8 Have a person other than the author review every entry (meaning, unit, range, order, cases) and fill in the review fields; verify that the tool reports no unreviewed entry
- [ ] 8.9 Add `just coverage-couplings` and the CI job `Coupling Coverage (scope, report-only)`, including the `verified-boot` feature for boot integrity; verify on a PR that it reports gaps and stays green, and record the first figures and the job time in `docs/structural-coverage.md`
- [ ] 8.10 Capability checks: add requirements-based tests that join handlers, kernel state and registry until no case is open, among them expiry through the syscall path; a fault found is fixed in a change of its own
- [ ] 8.11 Syscall dispatch: same, from `dispatch` through the table to the real handler, including the role check before the handler and the largest and invalid arguments
- [ ] 8.12 Boot integrity: same, with the real signature check, measurement log and policy; verify that missing production callers are shown as such and not as exercised
- [ ] 8.13 Write the coupling section of `docs/structural-coverage.md`: definitions, what Rust rules out and what it does not, the evidence rule, the limits, and the open points about the standard with the result of checking them in a licensed copy
- [ ] 8.14 Switch the coupling job to failing, rename it and add it to `change-gates` `needs`; verify with a throwaway branch that removing one marked test, and adding one unlisted call, each turn the job red

## Workflow follow-up

- The repository owner decides whether to add each enforcing job to branch protection.
- The remaining areas of the scope manifest get their coupling list one area at a time, each in its own change.
- Archive the change after review.
