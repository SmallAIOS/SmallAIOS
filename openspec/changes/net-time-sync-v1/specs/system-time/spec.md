# Spec Delta

## Purpose

Defines how SmallAIOS measures time since start and how it knows the date: two separate clocks, how wrong the date may be, what may move it, and which decisions must never rest on it.

## ADDED Requirements

### Requirement: Monotonic clock in nanoseconds
The kernel SHALL offer a monotonic clock that counts nanoseconds from the processor's free-running counter. No time source, operator command or correction SHALL change its value or its rate. If the counter's frequency is not known, the clock SHALL report that it is not available and SHALL NOT return a number in another unit.

#### Scenario: Wall clock is set or corrected
- **WHEN** a time source sets or corrects the wall clock by any amount
- **THEN** differences between two readings of the monotonic clock SHALL be the same as without the correction

#### Scenario: Frequency not known
- **WHEN** the platform has not told the kernel how fast its counter runs
- **THEN** a reading SHALL return "not available"

### Requirement: Wall clock with state and error bound
The wall clock SHALL give UTC together with its state (`unknown`, `synchronised`, `holdover`, `disputed`), an error bound when one is known, the kind of source, and whether that source was authenticated. In state `unknown` it SHALL give no date. The error bound SHALL include the source's own stated error, half the round-trip time, any correction not yet applied, and growth since the last accepted sample at the assumed drift of the board's oscillator.

#### Scenario: Before any source has answered
- **WHEN** a board has started and no source has set the clock
- **THEN** a reading SHALL say `unknown` and SHALL NOT contain a date, a zero date or the build date

#### Scenario: Source is lost
- **WHEN** no sample has been accepted for three poll intervals
- **THEN** the state SHALL become `holdover`, time SHALL go on, and the error bound SHALL grow with every reading

#### Scenario: Reader judges for itself
- **WHEN** a reader needs the date to be right within one second
- **THEN** it SHALL be able to decide that from the reading alone

### Requirement: Consistent readings on every core and in interrupts
A reading of the wall clock SHALL never mix values from before and after an update. It SHALL finish in a bounded number of steps, also when it interrupts the update on the same core.

#### Scenario: Log record written by an interrupt during an update
- **WHEN** an interrupt handler reads the wall clock while the interrupted code is updating it
- **THEN** the handler SHALL get either the old or the new state, complete, and SHALL NOT wait

### Requirement: One form of time sample for all sources
Every time source SHALL deliver its result as a sample that names the monotonic time of the measurement, the time measured, its time scale, its error bound, the source and its time domain, whether it was authenticated, and a leap second notice if there is one. The clock SHALL refuse a sample whose time scale or form it does not support, and SHALL count the refusal. Adding a source SHALL NOT require a change to the readers of the clock.

#### Scenario: Sample from a working clock that is not UTC
- **WHEN** a sample arrives whose time scale has no known relation to UTC
- **THEN** the wall clock SHALL NOT change

#### Scenario: Sample older than the last one
- **WHEN** a sample carries an earlier measurement time than the last accepted one
- **THEN** it SHALL be refused and counted

### Requirement: Set once, then corrected gently
The first accepted sample SHALL set the wall clock in one step. After that the clock SHALL be corrected by changing its rate by at most 500 parts per million, and SHALL never run backwards. A sample SHALL be followed only if its range of possible times overlaps the clock's own range and the correction is at most 1,000 seconds.

#### Scenario: Small difference
- **WHEN** an accepted sample shows that the clock is 1 second ahead
- **THEN** readings SHALL keep increasing and the difference SHALL be worked off over at least 2,000 seconds

#### Scenario: Source disagrees with the clock
- **WHEN** three samples in a row lie outside the clock's own range
- **THEN** the state SHALL become `disputed`, one event SHALL be reported, and the clock SHALL go on without following them

#### Scenario: Announced leap second
- **WHEN** an accepted sample has announced a leap second and that moment passes
- **THEN** the error bound SHALL widen by one second at that moment, and the second SHALL be worked off at the limited rate

### Requirement: Limits of a believable date
The clock SHALL refuse a date before the image's own date and a date more than 20 years after it. The image's date SHALL come from the source revision, so that the same source still gives the same file.

#### Scenario: Date before the image existed
- **WHEN** a sample gives a date one day before the image's date
- **THEN** it SHALL be refused and counted, whatever its source

### Requirement: What may not depend on the wall clock
Capability expiry, session idle limits, scheduler budgets, watchdog and cooling deadlines, retransmission timers and address leases SHALL use the monotonic clock or the raw counter below it, and never the wall clock.

#### Scenario: Attacker moves network time
- **WHEN** the wall clock is set to any believable date while a capability with an expiry exists
- **THEN** the capability SHALL expire after the same number of counter ticks as without that

#### Scenario: Idle session
- **WHEN** the wall clock changes during an idle session
- **THEN** the session SHALL end after the same idle time as without the change

### Requirement: Unauthenticated time is marked and limited in use
A reading set by plain NTP SHALL be marked as not authenticated. On the bare board, a check of certificate dates SHALL refuse the certificate while the state is `unknown` or `disputed`. A one-time code that depends on the time SHALL be accepted only with time from an authenticated source or from the host.

#### Scenario: Certificate before time is known
- **WHEN** the board checks a certificate's dates and the wall clock is `unknown`
- **THEN** the check SHALL fail with a reason that names the missing time

#### Scenario: One-time code with plain network time
- **WHEN** a login needs a one-time code and the wall clock was set by plain NTP
- **THEN** the login SHALL be refused, with the same answer as for a wrong code

### Requirement: Container reads the host's clock and never sets it
In container mode the wall clock SHALL be the host's clock, marked as coming from the host and with no error bound. The container SHALL NOT run a time client and SHALL NOT call any host function that sets or steers a clock.

#### Scenario: Time client configured in a container
- **WHEN** a container image starts
- **THEN** it SHALL send no time request and SHALL need no privilege to set the clock

### Requirement: Changes of time are visible
Setting the clock, losing the sources, regaining them, a dispute and a leap second SHALL each be reported once as an event with the monotonic time. The event for a setting SHALL contain both the monotonic time and the new UTC. Counters SHALL tell how many samples were accepted, and how many were refused for each reason.

#### Scenario: Reader dates early log lines
- **WHEN** the clock is set 20 seconds after start
- **THEN** the event SHALL let a reader work out the date of every earlier line from its time since start
