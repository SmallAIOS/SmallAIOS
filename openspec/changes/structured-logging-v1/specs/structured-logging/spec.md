# Spec Delta

## Purpose
Defines the log record that kernel, board and container code share, how records are kept without waiting or heap use, how loss is counted, and what may never be logged.

## ADDED Requirements

### Requirement: One log record type
Every log record SHALL carry a sequence number, the time since start, the wall time or the statement that it is not known, a severity of RFC 5424, a facility, a module, an event name and a message. It MAY carry up to eight named, typed fields.

#### Scenario: Record with fields
- **WHEN** the timer code logs the event `tick.armed` with a frequency of 62500000
- **THEN** the record SHALL hold that event name, its module, its severity and the frequency as a number under its field name

#### Scenario: Event names are unique
- **WHEN** two places in the source define an event with the same name
- **THEN** the check in CI SHALL fail and name both places

### Requirement: Variable content only in fields
The message of a record SHALL be a text fixed in the source, with places for named fields. Variable content SHALL be given only as a field of a fixed set of value types. Text from outside the program SHALL be marked as untrusted by its type.

#### Scenario: Template names a field that is not given
- **WHEN** a message template refers to a field that the call does not provide
- **THEN** the build SHALL fail

#### Scenario: Long outside text
- **WHEN** an untrusted text of 1,000 bytes is given as a field
- **THEN** at most 128 bytes SHALL be stored, cut between two characters, and the record SHALL be marked as shortened

### Requirement: Logging never waits
Writing a record SHALL NOT wait, take a lock or use the heap. It SHALL be possible from every processor core and from an interrupt handler that has interrupted another writer.

#### Scenario: Interrupt during a write
- **WHEN** an interrupt handler writes a record while the interrupted code is writing one
- **THEN** both calls SHALL return, and each record SHALL be either complete or counted as lost

#### Scenario: Before the heap exists
- **WHEN** code logs before the memory allocator is set up
- **THEN** the record SHALL be stored

### Requirement: Fixed ring that keeps the newest records
Records SHALL be kept in a memory ring of a size fixed when building. When it is full the oldest record SHALL be overwritten. Each output SHALL read at its own pace, and a slow output SHALL NOT hold back another.

#### Scenario: Output falls behind
- **WHEN** 300 records are written to a ring of 256 while the network output does not read
- **THEN** that output SHALL then receive the newest 256 records in order
- **AND** its loss counter SHALL have risen by 44

#### Scenario: Record overwritten while it is read
- **WHEN** a place in the ring is overwritten while an output reads it
- **THEN** the output SHALL discard what it read and count it as lost, and SHALL NOT deliver a mixture of two records

### Requirement: Periodic records do not fill the ring
An event that repeats at a fixed period of ten seconds or less SHALL enter the ring at most once a minute. Its serial line MAY appear at every period.

#### Scenario: Ten minutes of heartbeats
- **WHEN** the kernel idles for ten minutes with a heartbeat each second
- **THEN** every heartbeat line SHALL appear on the serial port
- **AND** at most 11 heartbeat records SHALL have entered the ring

### Requirement: Rate limit per event
Each event SHALL have a limit on records per second and a burst size. Records above it SHALL be held back and counted. Severities `crit`, `alert` and `emerg` SHALL NOT be held back by this limit.

#### Scenario: Event in a loop
- **WHEN** one event is logged 10,000 times within a second
- **THEN** at most its burst size plus one second's allowance SHALL be stored
- **AND** once the event is allowed again, a record SHALL state how many were held back

#### Scenario: Critical event during a flood
- **WHEN** another event floods the log and a `crit` event occurs
- **THEN** the `crit` record SHALL be stored

### Requirement: Loss is counted by reason
The system SHALL count records that were overwritten unread, dropped because their place was busy, held back by a limit, shortened, or not sent. Changed counters SHALL be logged at most once a minute. The container SHALL also show them as metrics.

#### Scenario: Loss becomes visible
- **WHEN** records were lost and a minute has passed since the last report
- **THEN** one record SHALL give the counters by reason

#### Scenario: Failing sender does not feed itself
- **WHEN** every send to the collector fails for ten minutes
- **THEN** the failures SHALL add no more than one record a minute to the log

### Requirement: Quiet sections keep output out of time-critical work
Code SHALL be able to mark a section as time-critical. Within it, records below `crit` SHALL go to the ring only. Their serial text SHALL follow after the section, in order.

#### Scenario: Record within a time window
- **WHEN** a warning is logged within a quiet section
- **THEN** no byte SHALL be written to the serial port before the section ends
- **AND** the line SHALL appear afterwards, before later records

#### Scenario: Critical record within a quiet section
- **WHEN** a `crit` record is logged within a quiet section
- **THEN** its text SHALL be written at once

### Requirement: Fatal reports do not depend on the log
A panic or an unhandled exception SHALL write its report directly to the console before anything is written to the ring.

#### Scenario: Fault while a record is being written
- **WHEN** an unhandled exception occurs in the middle of writing a log record
- **THEN** the full fault report SHALL still appear on the serial port

### Requirement: No secrets and no personal data
Log records SHALL NOT contain prompts, model answers, token numbers, request or response bodies, passwords, keys, session tokens, authorisation headers, user names, client addresses, hardware addresses or complete file paths, at any severity. Field names SHALL come from one reviewed list.

#### Scenario: Planted markers
- **WHEN** a chat request is served with distinct markers in the prompt, the answer, the access token, a password, a key file and the model directory's path, at level `debug`
- **THEN** none of the markers SHALL appear in any log output

#### Scenario: Model file that cannot be read
- **WHEN** loading a model file fails
- **THEN** the record SHALL name the file by its last path component only

### Requirement: Audit log stays separate
Audit records SHALL NOT pass through the log ring, and log records SHALL NOT be presented as audit evidence. A log record about the audit log SHALL NOT repeat the content of an audit record.

#### Scenario: Log ring overflows
- **WHEN** the log ring loses records while audit records are written
- **THEN** every audit record SHALL be in the audit log and its hash chain SHALL verify

#### Scenario: Audit write fails
- **WHEN** an audit record cannot be written
- **THEN** the log record SHALL state that and the error, and SHALL NOT contain who did what
