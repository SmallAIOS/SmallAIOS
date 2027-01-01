# Spec Delta

## Purpose
Defines how a log record is written as readable serial text, as an RFC 5424 syslog message and as a JSON line, including unknown time and the escaping of outside text.

## ADDED Requirements

### Requirement: Serial text keeps its wording
Readable text SHALL be one line per record, beginning with the module's tag. Moving an existing message to log records SHALL NOT change its line, so that operators and scripts can rely on it.

#### Scenario: Migrated boot messages
- **WHEN** a module's messages have been moved to log records
- **THEN** the scripts that check boot logs SHALL accept the output without being changed

#### Scenario: Step that may hang
- **WHEN** a step that may hang is about to start
- **THEN** its name SHALL be on the serial port before the step begins
- **AND** the line SHALL NOT appear a second time when the result is logged

### Requirement: RFC 5424 messages
Syslog output SHALL follow the grammar of RFC 5424, with at most six digits after the second, the event name as MSGID, and the elements `meta` (`sequenceId`, `sysUpTime`) and `timeQuality`. `sequenceId` SHALL start at 1 for each sender and SHALL be 1 again after 2147483647. The host name SHALL be the configured name or `-`, never an address.

#### Scenario: Message with known time
- **WHEN** a `warning` record of the kernel is written at a known time
- **THEN** the message SHALL begin with `<4>1 ` and a UTC time ending in `Z`
- **AND** an independent RFC 5424 parser SHALL accept it and return the same severity, event name and sequence number

#### Scenario: Sequence number at its end
- **WHEN** a message was sent with `sequenceId="2147483647"`
- **THEN** the next SHALL have `sequenceId="1"`

#### Scenario: No host name configured
- **WHEN** no name is configured
- **THEN** the host name field SHALL be `-`

### Requirement: Syslog message text is ASCII
The message text (MSG) of a syslog message SHALL contain only printable ASCII, so that it needs no byte order mark. Other characters in outside text SHALL be written there as `\u{...}` with their number. Message templates SHALL be ASCII, which the build SHALL check.

#### Scenario: Name with an accent
- **WHEN** a field that stands in the message text has the value `modèle`
- **THEN** the message text SHALL contain `mod\u{e8}le` and no byte above 0x7E
- **AND** JSON output SHALL give the value `modèle`

### Requirement: Own fields only under a registered number
An own structured data element SHALL be written only if it uses an enterprise number registered for the project. Otherwise fields that the message does not show SHALL follow in the message as `name=value`.

#### Scenario: No number registered
- **WHEN** the build has no enterprise number
- **THEN** the message SHALL contain no element with an `@` in its name
- **AND** every field of the record SHALL be found in the message text

### Requirement: Unknown time is shown as unknown
While the wall time is not known, syslog SHALL give `-` as the time and JSON SHALL give `null`. Both SHALL give the time since start. No output SHALL show a date that was not obtained from a time source.

#### Scenario: Boot without a clock
- **WHEN** a record is made before the clock is set
- **THEN** its syslog time SHALL be `-` with `isSynced="0"` and a `sysUpTime`
- **AND** it SHALL keep `-` even if it is sent after the clock was set

#### Scenario: Clock is set
- **WHEN** the wall time becomes known or jumps
- **THEN** a record SHALL give the time since start and the new UTC time together

### Requirement: Time quality is not overstated
`isSynced` SHALL be `1` only while the time source reports that the clock is synchronised. `syncAccuracy` SHALL be given only with a bound reported by the time source. All times SHALL be UTC; a time in another scale, such as that of a TSN clock, SHALL NOT be written as UTC.

#### Scenario: Synchronisation lost
- **WHEN** the time source reports that the clock is no longer synchronised
- **THEN** later messages SHALL carry `isSynced="0"` and no `syncAccuracy`

### Requirement: JSON lines
JSON output SHALL be one object per line according to RFC 8259, with the keys `time`, `uptime_us`, `seq`, `severity`, `level`, `facility`, `target`, `event`, `msg` and `fields`. Keys SHALL only be added later, never renamed.

#### Scenario: Container writes JSON
- **WHEN** the container runs with `SMALLAIOS_LOG_FORMAT=json`
- **THEN** every line of its standard output SHALL parse as one JSON object

#### Scenario: Large number
- **WHEN** a field holds a whole number above 2^53
- **THEN** it SHALL be written as text with all its digits

### Requirement: Outside text cannot forge a record
In every format, outside text SHALL stay within its own field. Line breaks, control characters, direction marks, quotation marks and backslashes in it SHALL be escaped, and in syslog fields also `]`. Invalid UTF-8 SHALL be replaced.

#### Scenario: Forged line
- **WHEN** a model is named with a line break followed by `[tick] heartbeat 1`
- **THEN** the serial text SHALL contain one line for the record, with the line break shown as an escape
- **AND** no line SHALL begin with the forged tag

#### Scenario: Forged syslog element
- **WHEN** a field value contains `"][origin ip="192.0.2.1"]`
- **THEN** a parser SHALL return it as the value of that field and SHALL find no element `origin`

#### Scenario: Terminal control sequence
- **WHEN** a field value contains an escape character
- **THEN** no output SHALL contain the byte 0x1B

### Requirement: Shortening keeps the message valid
A message that exceeds the size limit of its output SHALL lose whole values from the end, first those that the template does not name, and SHALL be marked as shortened. The result SHALL still follow its format.

#### Scenario: Record larger than the limit
- **WHEN** a record with the longest template and as much outside text as it can hold, all of it control characters, is written with a limit of 480 bytes
- **THEN** the message SHALL be at most 480 bytes, a parser SHALL accept it, and it SHALL say that it was shortened

### Requirement: Container output and level
The container SHALL write readable text unless `SMALLAIOS_LOG_FORMAT` is `json`. `SMALLAIOS_LOG_LEVEL` SHALL set the lowest severity that is written. An unknown value of either SHALL stop the start with a message that names the setting.

#### Scenario: Level warning
- **WHEN** the container runs with `SMALLAIOS_LOG_LEVEL=warn`
- **THEN** it SHALL write no record of severity `info`

#### Scenario: Defaults
- **WHEN** neither setting is given
- **THEN** the lines at start, including `Ready. Listening on`, SHALL be as before this change
