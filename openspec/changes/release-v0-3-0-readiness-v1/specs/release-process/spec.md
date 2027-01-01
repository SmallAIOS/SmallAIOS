# Spec Delta

## Purpose

Defines what a SmallAIOS release contains, what it may not contain, what its notes say, and which checks and approvals come before it is published.

## ADDED Requirements

### Requirement: The owner publishes
A version tag SHALL be created only after an explicit go of the owner for that version. The tag SHALL produce a draft that is not visible to the public; the tag itself is public and SHALL never be moved or reused. Release files, the container tag `latest` and the published notes SHALL appear only after the owner publishes the draft.

#### Scenario: Tag pushed
- **WHEN** a version tag is pushed and all jobs pass
- **THEN** a draft with files and notes exists
- **AND** the container tag `latest` still names the previous release

#### Scenario: Draft published
- **WHEN** the owner publishes the draft
- **THEN** the container image of that version is published and `latest` names it

### Requirement: Nothing is silently missing
Each release SHALL have a list of its files. The release workflow SHALL fail before it creates a draft if a listed file, the notes, the changelog's dated section for the version or a test result is missing, if a listed kernel is not an ELF file for its target, or if a test group that belongs to the runner of a test result did not pass.

#### Scenario: One kernel was not built
- **WHEN** a kernel on the list is not among the build results
- **THEN** no draft is created and the error names the file

#### Scenario: Notes are missing
- **WHEN** there is no notes file for the version of the tag
- **THEN** no draft is created

#### Scenario: Changelog section is missing
- **WHEN** `CHANGELOG.md` has no section for the version, has it twice, or has it without a date
- **THEN** no draft is created

#### Scenario: Test group was skipped
- **WHEN** the log of a test run shows a group of its runner as skipped, or does not show it
- **THEN** no test result is written and the error names the group

#### Scenario: Wrong file under a kernel's name
- **WHEN** a kernel on the list is no ELF file, or is one for another machine
- **THEN** no draft is created and the error names the file

### Requirement: Checksums for every file
Each release SHALL contain a file with the SHA-256 checksum of every other release file. Until releases are signed, the notes SHALL say that the checksums find damaged downloads but do not prove who made the files.

#### Scenario: Damaged download
- **WHEN** a user runs the documented command on a file that was changed
- **THEN** the command reports the file as wrong

### Requirement: Only kernels that have booted
A bare-metal kernel SHALL be a release file only if a boot of the same commit has been recorded: in an emulator by CI, or on the board for a board image.

#### Scenario: Kernel without a boot record
- **WHEN** a target builds but no boot of it is recorded
- **THEN** its kernel is not a release file
- **AND** the notes name the target as "builds, not booted"

#### Scenario: Board image
- **WHEN** the Orin image is to be published
- **THEN** a kernel with the same checksum as the one in the draft has been booted on the board with a person present
- **AND** that checksum is in the record of the run

#### Scenario: Tag for a release with a board image
- **WHEN** the version tag is to be set
- **THEN** the board image of a rehearsal with the same source content has already passed its board check

### Requirement: No third-party binaries without a clear right
A release SHALL NOT contain NVIDIA's GPU firmware, GPU kernels assembled with NVIDIA's tools, model weights, or container images built on NVIDIA's base images. An exception SHALL need a written check of the licence and the owner's go.

#### Scenario: Firmware slips into an archive
- **WHEN** a release archive holds a file that its name, its checksum or its first bytes show to be NVIDIA's firmware, a compiled GPU kernel or a model
- **THEN** the release workflow fails and names the file

### Requirement: Instructions replace missing parts
For each part that a user needs and the release does not contain, the release SHALL say where to get it, which exact version fits, how to check it, and under which licence it comes.

#### Scenario: User prepares a stick
- **WHEN** a user follows the instructions with the release files, an own L4T package, NVIDIA's assembler and the public model
- **THEN** the result is a stick with which the board starts and the language model answers

#### Scenario: GPU parts are left out
- **WHEN** the stick holds no GPU settings file
- **THEN** the kernel starts and does not touch the GPU

### Requirement: Honest release notes
Release notes SHALL be written by hand for each version. They SHALL say what works and on which hardware it was seen, what is only a library, what is not protected, what was removed, and which known problems remain. A statement about speed or hardware SHALL name its record.

#### Scenario: Feature without a run
- **WHEN** a feature exists only in tests or in an emulator
- **THEN** the notes say so and do not call it supported

#### Scenario: Unfinished security
- **WHEN** a security function is not finished in the released version
- **THEN** the notes name it under "not protected" and link to its plan

#### Scenario: Board without supervision
- **WHEN** the release contains a board image
- **THEN** the notes and the archive say that the board must not run alone or beside a more critical system

#### Scenario: Setting without an effect
- **WHEN** the released program accepts a setting that does nothing yet
- **THEN** the program's log and the notes say so

### Requirement: Runbook matches the tools
The release runbook SHALL name only commands that exist, and SHALL be followed once in a rehearsal without publishing before each minor release.

#### Scenario: Rehearsal
- **WHEN** the release workflow is started by hand for a branch
- **THEN** it builds and checks all files and notes and publishes nothing
