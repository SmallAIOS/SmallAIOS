# Project roadmap

The plan of the project is in `openspec/changes/`. The GitHub project
"SmallAIOS Roadmap" shows it by release. The project follows OpenSpec and never
the other way round: a date or status changed on GitHub is overwritten by the
next sync.

## Assign a change

Every active change has one line in `openspec/roadmap.toml`:

```toml
[[release]]
name = "v0.4.0"
date = 2027-03-31
goal = "One sentence on what this release is for."

[changes]
fpga-manager-v1 = { release = "later" }
llm-operator-contract-v1 = { release = "v0.4.0", blocked_by = ["granite-cpu-inference-v1"] }
orin-thermal-fan-v1 = { release = "v0.4.0", needs_board = true, note = "Fan curve is open." }
```

| `release` | On GitHub |
|---|---|
| a release of the file | one issue, in the milestone of the release, and a card |
| `later` | a draft card in the project, no issue |
| `unassigned` | nothing; the decision is open |

The repository is public. Goals, notes and task group names are public as soon
as they are merged, and appear in the issue even while the project is private.

## Run it

```bash
just roadmap-check                                  # check the file, then a dry run
just roadmap-sync                                   # write to GitHub
python3 -I scripts/roadmap_sync.py --check          # only the file, no network
python3 -I scripts/roadmap_sync.py --offline        # dry run as for an empty GitHub
python3 -I scripts/roadmap_sync.py --show fpga-manager-v1   # text of one issue
```

The `gh` login needs the `project` scope: `gh auth refresh -s project`.
`just roadmap-sync` works only from a clean checkout of `develop` that is up to
date, so that only merged plans are published. A run that broke off is continued
by running it again.

After the first sync, do two things by hand:

- Put the number of the project into `openspec/roadmap.toml`. A login that cannot
  see the project then stops instead of creating a second one.
- In the "Timeline" view, choose "Start date" and "Target date" as date fields.
  GitHub has no API for this setting.

## What appears

- **Issue.** The tool writes only between its two hidden marker lines. Text above
  and below, title, labels and assignees belong to people. Do not copy the marker
  lines into another issue. To take an issue away from the tool, delete the
  whole block with both marker lines.
- **Status.** Planned: no task is done. In progress: some are. Needs board visit:
  some are done, some are open, and `needs_board` is set. Done: the change is
  archived. When all tasks are ticked the status stays In progress until then.
- **Dates.** The target is the date of the release. The start is the `start` of
  the release, or else the day the change was created.

## What the tool does not do

It deletes nothing and reopens nothing. These cases are printed as `ATTENTION`
and left for a person:

- the issue of an active change is closed, or the issue of an archived one is
  open again
- a change disappeared without being archived
- two issues carry the marker of one change, or a marker line is damaged; if the
  rest of the block does not show its change, the run creates no issue or card
- an author without a role in the repository used a marker, in an issue that was
  never synced
- an issue is in a milestone that the roadmap file does not know, or a card is
  archived in the project

The issue of an archived change is closed with a comment. If a person had closed
it before, the tool only writes the archive date into its block.

If you delete an issue or a card, the next sync creates it again. Set the change
to `later` or `unassigned` first.

There is no automatic sync from CI. It would need a stored token with write
access to the project, which the token of GitHub Actions does not have.
