# project-roadmap-sync

## ADDED Requirements

### Requirement: Every active change has an entry in the roadmap file
`openspec/roadmap.toml` SHALL give each active change exactly one place: a numbered release defined in the file, `later`, or `unassigned`. An offline check SHALL fail when an active change is missing, when an entry has no change directory and no archive directory, or when a release, key or blocker is unknown.

#### Scenario: New change without an entry
- **WHEN** a directory is added to `openspec/changes/` and not to the roadmap file
- **THEN** the check fails and names the change

#### Scenario: Archived change keeps its entry
- **WHEN** a change with an entry is archived
- **THEN** the check passes

### Requirement: Writing needs an explicit flag
The tool SHALL print every intended write and change nothing on GitHub unless it is started with `--apply`.

#### Scenario: Default run
- **WHEN** the tool runs without `--apply`
- **THEN** it prints each intended action and sends only reading requests

#### Scenario: Second run
- **WHEN** a run with `--apply` is repeated and neither OpenSpec nor GitHub changed
- **THEN** the second run writes nothing

#### Scenario: Checkout differs from develop
- **WHEN** `--apply` is given and `openspec/` is not the same as on the head of `develop`
- **THEN** the tool stops before the first write

### Requirement: Changes appear as issues or draft cards
A change with a numbered release SHALL have one issue with the milestone of the release and one card. A change marked `later` SHALL have a draft card and no new issue. An unassigned change SHALL get neither. The tool SHALL NOT create issues for single tasks.

#### Scenario: Change with a release
- **WHEN** a change is assigned to a numbered release and has no issue
- **THEN** the tool creates one issue and adds it to the project

#### Scenario: Later change gets a release
- **WHEN** a change with a draft card is assigned to a numbered release
- **THEN** the draft is converted to an issue and the card is kept

### Requirement: The tool owns only its marked block
The tool SHALL find the issue of a change by the change id in a hidden marker, and SHALL change only the text between its two markers. It SHALL ignore and report markers in issues by authors without a role in the repository, unless an earlier sync filled in the card of the issue, and SHALL skip and report a change with a damaged block or more than one issue. When a damaged block does not show its change, the run SHALL create no issue and no draft card.

#### Scenario: Text by people
- **WHEN** a person wrote text above or below the block, or renamed the issue
- **THEN** a sync updates the block and keeps that text and the title

#### Scenario: Marker line is lost
- **WHEN** a person deleted or broke a marker line of an issue or draft card
- **THEN** the tool reports it and creates no second issue or card for the change

#### Scenario: Author left the organization
- **WHEN** the author of a synced issue has no role in the repository any more and another account runs the tool
- **THEN** the issue is still the issue of its change

#### Scenario: Marker in a stranger's issue
- **WHEN** an outside author opens an issue that holds the marker of a change
- **THEN** the tool reports it and never writes to it

### Requirement: Generated text has no side effects
Text taken from OpenSpec SHALL be written so that it cannot form a marker, HTML, a mention, a link or a reference to another issue.

#### Scenario: Hostile proposal
- **WHEN** a proposal says `closes #1`, names `@someone` and holds an end marker
- **THEN** the issue has one begin and one end marker, no mention and no issue reference

### Requirement: Project fields follow OpenSpec
Each card SHALL carry Release, Status, Tasks done, Tasks total, Start date, Target date and Needs board. Options and values that people added to other fields SHALL be kept.

#### Scenario: Task is ticked
- **WHEN** a task is ticked in `tasks.md`
- **THEN** the next sync changes Tasks done and the block in the issue

### Requirement: Closing follows the archive only
The tool SHALL close an issue, with a comment, only when its change is archived, and SHALL then set the card to Done. It SHALL NOT delete an issue, card or field, and SHALL NOT reopen an issue.

#### Scenario: Change is archived
- **WHEN** the change of an open issue is in `openspec/changes/archive/`
- **THEN** the issue is closed with one comment and the card is Done, also if the issue was closed and reopened before the archive or an earlier run broke off

#### Scenario: Issue reopened after the archive
- **WHEN** a person reopens an issue after a sync saw it closed for an archived change
- **THEN** the tool reports it and does not write to the issue or its card

#### Scenario: Change vanished
- **WHEN** an issue exists for a change that is neither active nor archived
- **THEN** the tool reports it and closes nothing

#### Scenario: Person closed the issue
- **WHEN** the issue of an active change is closed
- **THEN** the tool reports it and does not write to the issue or its card

### Requirement: Reports survive a failed run
The tool SHALL print the cases it left for a person also when the run stops with an error.

#### Scenario: Request fails after a report
- **WHEN** two issues carry one marker and a later request is refused
- **THEN** the output holds the report about the two issues and the reason for the stop

### Requirement: Missing rights stop the run early
The tool SHALL stop before the first write, with the command that repairs it, when the login of `gh` lacks the `project` scope.

#### Scenario: Scope is missing
- **WHEN** the login has no `project` scope
- **THEN** the tool names `gh auth refresh -s project` and ends with an error
