# Proposal

## Why

`openspec/smallaios-kernel/` holds 30 accepted specs that the `openspec` CLI cannot see, because it reads only `openspec/specs/` and `openspec/changes/`. They were synced to the wrong directory on 2026-02-16 and 2026-02-27. The same directory holds the original design from February 2026, which reads like current documentation but is partly replaced.

## What Changes

- Move 29 specs to `openspec/specs/<name>/spec.md`, in the main spec format with a written Purpose. Requirement text stays as it is.
- Merge the thirtieth, `docker-gpu-runtime`, into the spec of that name that already exists in `openspec/specs/`.
- Move the numbered specs, design documents, proposal and phase task lists to `docs/design-history/2026-02-original-design/`, with a README that marks them as history and names the current replacement of each file.
- Write a Purpose for the 63 specs in `openspec/specs/` that had a placeholder, and split requirements with very long text into smaller ones. Sentences and scenarios are kept; only the subject is repeated where a sentence now stands alone. Two scenarios that restate the permission tables were added to `mgmt-config-layout`, because a requirement needs at least one.
- Add a CI check that fails when `openspec/` holds anything the CLI does not read, or when a main spec has no real Purpose.
- Remove `openspec/smallaios-kernel/` and repair the references to it (`CLAUDE.md`, `formal-proving-and-redteam-v1`). Archived changes stay unchanged.

## Capabilities

### New Capabilities

None. The moved specs were accepted with their own changes, which are in the archive. This change only puts them where the CLI reads them, so it sets `skip_specs: true`.

### Modified Capabilities

None. No product behaviour changes. The `docker-gpu-runtime` merge brings back requirements that were already accepted; `design.md` lists what was carried over and what was not. The splits add requirement names, not behaviour; `design.md` lists them.

## Impact

- Documentation and specs, plus one step in the `Format Check` CI job (`scripts/check_openspec_layout.py`). No product code or build change.
- `openspec archive` writes a placeholder Purpose for a new capability. From now on CI rejects it, so the Purpose has to be written in the same pull request.
- `openspec list --specs` shows 29 more capabilities, and later changes can modify them.
- Several moved specs describe parts that are missing or not connected in the code. Their Purpose says so, and `design.md` lists the evidence. Deciding what to do with those requirements is left to the owner.
