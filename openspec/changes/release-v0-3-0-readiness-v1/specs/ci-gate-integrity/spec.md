# Spec Delta

## Purpose

Makes sure that a green CI job means that its check ran and passed. It covers how tools are run, how results are counted, and which jobs can stop a merge.

## ADDED Requirements

### Requirement: A failed tool fails its job
A CI job that is not marked as advisory SHALL fail when the tool it runs ends with an error, also when the output of the tool goes through a pipe or into a file.

#### Scenario: Error in front of a pipe
- **WHEN** a coverage, lint or analysis tool ends with an error and its output is piped into a log file
- **THEN** the step fails
- **AND** the job is red

#### Scenario: Tool cannot compile the project
- **WHEN** the API check stops because a crate does not compile
- **THEN** the job fails and does not report "no breaking change"
- **AND** it fails also if the title of the pull request announces a breaking change

### Requirement: A tool that did not run is a failure
A CI job that is not marked as advisory SHALL fail when its tool is missing, could not start, or produced no result. The job SHALL look for a positive sign that the check took place.

#### Scenario: Emulator not installed
- **WHEN** a boot test cannot start its emulator
- **THEN** the job fails and names the missing program

#### Scenario: Kernel prints nothing
- **WHEN** the emulator starts but the expected boot lines do not appear before the time limit
- **THEN** the job fails and shows the log

#### Scenario: File to be checked is missing
- **WHEN** a size check does not find one of the files on its list
- **THEN** the job fails and names the file

### Requirement: Checks prove that they can fail
A script that judges a log or a result SHALL be tested in CI with at least one input that it must accept and one that it must reject.

#### Scenario: Judge accepts everything
- **WHEN** a change makes a log checker accept a log of a failed boot
- **THEN** the test of the checker fails before the checker is used

### Requirement: Report jobs are recognisable
A CI job whose failure is ignored on purpose SHALL carry the word "advisory" in its name. Such a job SHALL NOT be on the list of required checks.

#### Scenario: Ignored failure in a required job
- **WHEN** a required job is changed so that its errors are ignored
- **THEN** the check of the workflow file fails and names the job

### Requirement: Text from outside is never run
A workflow SHALL NOT place text that a contributor controls, such as the title or branch name of a pull request, directly into a shell script. It SHALL hand such text over as an environment variable.

#### Scenario: Title contains a command
- **WHEN** the title of a pull request contains shell syntax such as `$(...)`
- **THEN** the job prints or compares it as plain text and does not run it

#### Scenario: Unsafe line is added
- **WHEN** a change puts such text directly into a script of a workflow
- **THEN** the check of the workflow file fails and names the line

### Requirement: One summary job covers all mandatory jobs
One job SHALL collect the results of all mandatory jobs and SHALL be a required check on `develop` and `main`. It SHALL run even if another job failed, and SHALL succeed only if every mandatory job succeeded. A job that was skipped or cancelled SHALL count as not passed, unless the workflow names it as not needed for this event.

#### Scenario: Mandatory job fails
- **WHEN** one mandatory job fails
- **THEN** the summary job runs, fails and names that job

#### Scenario: Mandatory job is cancelled
- **WHEN** a mandatory job is cancelled before it finishes
- **THEN** the summary job fails

#### Scenario: Job that only exists for pull requests
- **WHEN** the workflow runs for a push and a mandatory job is defined for pull requests only
- **THEN** the summary job does not count that job

### Requirement: Checks on scarce machines do not stop a merge
A job that needs a machine type which is often unavailable SHALL be reported on its own and SHALL NOT be part of the summary job. A release SHALL need a successful run of it for the released commit.

#### Scenario: No macOS machine is free
- **WHEN** the macOS test job is cancelled because no machine was assigned
- **THEN** the pull request can still be merged

#### Scenario: Release without a macOS run
- **WHEN** a release is prepared and the macOS tests have not passed for that commit
- **THEN** the release checklist is not complete
