# Keep a public roadmap in step with OpenSpec

## Why

The plan of the project is in `openspec/changes/`: about 45 directories, each with its own task list. Nobody outside the repository can see which change belongs to which release, and inside it takes a walk through all directories. An organization GitHub Project gives that view, but only if it does not become a second plan that drifts away from the first.

## What Changes

- Add `openspec/roadmap.toml`, a small file that gives every active change a numbered release, `later` or `unassigned`, with an optional board flag, blockers and a note.
- Add `scripts/roadmap_sync.py`. It makes one GitHub issue per change that has a release, one draft card per change marked `later`, and keeps the fields of the organization project "SmallAIOS Roadmap" in step. The flow is one way, from OpenSpec to GitHub.
- A run is a dry run unless `--apply` is given. The tool never deletes, never reopens an issue that a person closed, and never changes text outside its own block.
- Add the recipes `just roadmap-check` and `just roadmap-sync`, unit tests against a fake `gh`, and a page in the documentation.

## Capabilities

### New Capabilities

- `project-roadmap-sync`: what the roadmap file must hold, and how changes appear as issues, draft cards and fields in the GitHub project.

### Modified Capabilities

None.

## Impact

- New: `openspec/roadmap.toml`, `scripts/roadmap_sync.py`, `scripts/test_roadmap_sync.py`, `docs/project-roadmap.md`.
- Changed: `Justfile`, `docs/index.rst`, `CLAUDE.md`, and one step in the `Format Check` CI job that runs the unit tests.
- Whoever adds an OpenSpec change also adds one line to `openspec/roadmap.toml`.
- No product code. Only the Python standard library and the `gh` CLI are needed.
- The first real run creates a private project, milestones and public issues. It is a step for the owner, not part of the code change.
