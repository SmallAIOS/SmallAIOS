# Proposal

## Why

`openspec/smallaios-kernel/` holds 30 accepted specs that the `openspec` CLI cannot see, because it reads only `openspec/specs/` and `openspec/changes/`. They were synced to the wrong directory on 2026-02-16 and 2026-02-27. The same directory holds the original design from February 2026, which reads like current documentation but is partly replaced.

## What Changes

- Move 29 specs to `openspec/specs/<name>/spec.md`, in the main spec format with a written Purpose. Requirement text stays as it is.
- Merge the thirtieth, `docker-gpu-runtime`, into the spec of that name that already exists in `openspec/specs/`.
- Move the numbered specs, design documents, proposal and phase task lists to `docs/design-history/2026-02-original-design/`, with a README that marks them as history and names the current replacement of each file.
- Remove `openspec/smallaios-kernel/` and repair the references to it (`CLAUDE.md`, `formal-proving-and-redteam-v1`). Archived changes stay unchanged.

## Capabilities

### New Capabilities

None. The moved specs were accepted with their own changes, which are in the archive. This change only puts them where the CLI reads them, so it sets `skip_specs: true`.

### Modified Capabilities

None. No product behaviour changes. The `docker-gpu-runtime` merge brings back requirements that were already accepted; `design.md` lists what was carried over and what was not.

## Impact

- Documentation and specs only; no code, build or CI change.
- `openspec list --specs` shows 29 more capabilities, and later changes can modify them.
- Several moved specs describe parts that are missing or not connected in the code. Their Purpose says so, and `design.md` lists the evidence. Deciding what to do with those requirements is left to the owner.
