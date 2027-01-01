# Tasks

## 1. Roadmap file and offline check

- [x] 1.1 Add `openspec/roadmap.toml` with every active change as `unassigned`; `scripts/roadmap_sync.py --check` passes
- [x] 1.2 Read changes, archive, goals and task groups; the totals equal those of `openspec list --json` for every active change
- [x] 1.3 Check the file offline (missing, vanished and unknown entries); unit tests cover each message

## 2. Sync

- [x] 2.1 Make generated text harmless; unit tests cover markers, mentions, references, links and HTML
- [x] 2.2 Issues, draft cards, conversion, milestones, fields and views through `gh api`, dry run by default; unit tests against a fake `gh` cover each, and a second run writes nothing
- [x] 2.3 Report and leave alone: strangers' markers, double or damaged blocks, closed, reopened and vanished; one unit test each
- [x] 2.4 Stop early: missing scope, checkout that differs from `develop`; unit tests show that nothing was written
- [x] 2.5 Compare the reading queries with the real GitHub in a dry run, and the names in the writing requests with GitHub's schema, without a write
- [x] 2.6 Repair the findings of an independent review (lost markers, reopened before the archive, author without a role, joined links, double comment, lost reports, titles); each has a unit test that fails without the repair

## 3. Use in the project

- [x] 3.1 Add `just roadmap-check` and `just roadmap-sync`; `just --list` shows both
- [x] 3.2 Run the unit tests in the `Format Check` job; `scripts/check_ci_gates.py` passes
- [x] 3.3 Describe use and limits in `docs/project-roadmap.md`, linked from the docs index and `CLAUDE.md`; the docs build has no new warning

## 4. Going live (owner)

- [ ] 4.1 Assign the changes to releases in `openspec/roadmap.toml`; `--check` passes
- [ ] 4.2 Owner reads the dry run and the text of the issues, then runs `just roadmap-sync`; a second run reports no writes
- [ ] 4.3 Put the project number into `openspec/roadmap.toml`, and choose the date fields of the Timeline view by hand
- [ ] 4.4 Run `scripts/roadmap_sync.py --check` in the `Format Check` job once open branches have their entries
- [ ] 4.5 Owner decides whether CI syncs by itself, which needs a stored token (see `design.md`)
