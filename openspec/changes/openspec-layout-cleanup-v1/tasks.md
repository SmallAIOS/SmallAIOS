# Tasks

## 1. Specs

- [x] 1.1 Move 29 spec directories to `openspec/specs/` with `git mv`
- [x] 1.2 Convert them to the main spec format with a written Purpose; keep the requirement text
- [x] 1.3 Merge the February `docker-gpu-runtime` spec into the existing one and list the differences in `design.md`
- [x] 1.4 Compare each spec with the code and list unmet requirements with evidence in `design.md`

## 2. Original design

- [x] 2.1 Move the numbered specs, design documents, proposal and phase tasks to `docs/design-history/2026-02-original-design/`
- [x] 2.2 Write the README with the history notice and the replacement table

## 3. References and checks

- [x] 3.1 Repair the references in `CLAUDE.md` and `formal-proving-and-redteam-v1`
- [x] 3.2 Check that requirement text and scenarios of the 29 specs are unchanged
- [x] 3.3 Run `openspec validate --all`, and `--strict` for the 30 specs

## 4. Existing specs

- [x] 4.1 Write the 63 missing Purposes, checked against the code
- [x] 4.2 Split long requirements; compare sentences and scenarios before and after
- [x] 4.3 List the split requirements in `design.md`

## 5. Guard

- [x] 5.1 Add `scripts/check_openspec_layout.py` with tests that it fails when it should
- [x] 5.2 Run both in the `Format Check` CI job
