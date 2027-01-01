# Design

## Context

See `proposal.md` for the reason. The repository is public, the project starts private. Every text in an issue is therefore public at once, also while the project is not. Proposals are written by many hands and must be treated as untrusted text.

## Goals / Non-Goals

**Goals:** one direction of truth; a run that can be repeated and interrupted without harm; a dry run that shows every write.

**Non-Goals:** one issue per task; reading anything back from GitHub into OpenSpec; a sync from CI; deleting or tidying up on GitHub.

## Decisions

- **Three kinds of place in the roadmap file.** A numbered release gives an issue and a card. `later` gives a draft card only, because drafts live in the project and make no noise in the public repository. `unassigned` gives nothing until somebody decides; it exists so that the check can demand an entry for every change without forcing a guess.
- **A hidden marker finds the issue again, never the title.** The marker carries the change id. People may rename the issue.
- **Only markers from trusted authors count.** Anyone can open an issue in a public repository and paste a marker into it. Otherwise a stranger could take the place of a change. The tool accepts issues written by owners, members and collaborators of the repository and by the account it runs as, and reports all others. An issue that an earlier sync filled into the project (its card has Tasks total) also counts, because its author may have left the organization. A card alone does not count: a project can be set to add new issues by itself. Two issues for one change are reported, and that change is skipped.
- **A damaged block is never taken for a missing one.** People type in front of a marker or delete its line. Markers count anywhere in a line. If one is gone, the change id is read from what is left, such as the generated link, and that change is skipped. If no id is left, the run creates no issue or draft card at all, since the block may belong to any change. Only an issue without any trace of the block is free.
- **A draft becomes an issue by conversion.** When a `later` change gets a release, GitHub's own conversion keeps the card. Creating an issue next to the draft would need a deletion.
- **Generated text is made harmless, not trusted.** The goal (the first paragraph under Summary, or else under Why, shown with that heading) and group names lose markup, HTML, URL schemes and control characters; `@` becomes `(at)` and `#12` becomes `no. 12`. So nobody is notified, no other issue gets a reference, no phrase such as "closes #12" works and no marker can be forged. Backticks around a mention would also work, but text that holds backticks itself can break out of them.
- **`gh api` for everything, with JSON on standard input.** `gh project` prints field values under names it makes up and cannot add an option to a field. GraphQL and REST through `gh api` cover all steps with one code path, and login stays with `gh`.
- **The `Status` field is extended, not created.** A new project already has it with Todo, In Progress and Done, and GitHub replaces the whole option list on an update. The tool sends back all options with their ids, renames Todo to Planned and adds what is missing. Options of people stay.
- **Status comes from the files.** Archived: Done. No task done: Planned. Otherwise In progress, or Needs board visit if the change has open tasks and `needs_board = true`. All tasks done but not archived is still In progress.
- **A closed issue is left alone.** GitHub's own automation sets its card to Done. If the change is still active, the tool reports it and writes nothing. The same holds for an issue that somebody opened again after the archive. GitHub's own "reopened" mark cannot tell this from an issue that was opened again before the archive, so the block does: its archive date is written in the same request that closes the issue, or when the sync finds the issue closed after the archive.
- **The closing comment comes before the closing.** A run that breaks off in between looks for its own comment the next time and does not repeat it.
- **`--apply` only from the state of `develop`.** A sync from a feature branch or an old checkout would publish unmerged plans or close issues too early. The tool asks GitHub for the head of `develop` and refuses if `openspec/` differs from it.
- **The plan and the run are the same code.** In a dry run the one function that writes prints and returns; there is no second list of actions that could differ.

Alternative: the GitHub Action route with a stored token. An organization project cannot be written with the token that Actions gets, so it needs a stored personal or app token. Recommendation: start by hand after merges that touch `openspec/`; if that gets forgotten, use a GitHub App with only project and issue rights, in a protected environment. This is a decision for the owner.

## Risks / Trade-offs

- [Two people run the sync at the same time] → two issues for one change are possible; the next run reports them and touches neither.
- [GitHub shows a new issue late in its list] → a second run within seconds could create it twice; same report.
- [A person deletes an issue or card] → the next run creates it again. Use `later` or `unassigned` in the file first.
- [A person edits an issue during a run] → the body is read again just before it is written; a window of under a second stays.
- [The project is not visible to the account] → it looks missing and would be created twice. After the first run its number goes into the roadmap file; then a missing project stops the tool.
- [GitHub's limits on creating content] → one second pause between writes; an interrupted run is continued by running again.
- [The timeline view needs its date fields chosen] → the API has no setting for it; it is a manual step in the docs.
