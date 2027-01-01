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
The wall clock SHALL give UTC together with its state (`unknown`, `synchronised`, `holdover`, `disputed`, `host`), an error bound when one is known, the kind of source, and whether that source was authenticated. In state `unknown` it SHALL give no date. The state SHALL become `holdover` when the time for which the last accepted sample holds has passed. A dispute SHALL take precedence over `holdover`.

#### Scenario: Before any source has answered
- **WHEN** a board has started and no source has set the clock
- **THEN** a reading SHALL say `unknown` and SHALL NOT contain a date, a zero date or the build date

#### Scenario: Source is lost
- **WHEN** the last accepted sample held for 192 seconds and no other was accepted in that time
- **THEN** the state SHALL become `holdover`, time SHALL go on, and the uncertainty SHALL go on growing

#### Scenario: Reader judges for itself
- **WHEN** a reader needs the date to be right within one second
- **THEN** it SHALL be able to decide that from the reading alone

### Requirement: Error bound in two parts
The error bound SHALL be the sum of two parts:

- the **uncertainty**: the source's own stated error, half the round-trip time, and growth since the last accepted sample at the assumed drift of the board's oscillator. Without a newly accepted sample it SHALL never become smaller;
- the **pending correction**: what is known to be wrong and not yet worked off. It SHALL become smaller only by what has been corrected.

#### Scenario: Source is lost during a correction
- **WHEN** the source falls silent while 1 second is still to be corrected
- **THEN** the correction SHALL go on, the error bound SHALL fall by no more than what has been corrected, and after its end SHALL grow

### Requirement: Consistent readings on every core and in interrupts
A reading of the wall clock SHALL never mix values from before and after an update. It SHALL finish in a bounded number of steps, also when it interrupts the update on the same core.

#### Scenario: Log record written by an interrupt during an update
- **WHEN** an interrupt handler reads the wall clock while the interrupted code is updating it
- **THEN** the handler SHALL get either the old or the new state, complete, and SHALL NOT wait

### Requirement: One form of time sample for all sources
Every time source SHALL deliver its result as a sample that names the monotonic time of the measurement, the time measured, its time scale, its error bound, how long it holds without a newer one, the source and its time domain, whether it was authenticated, and a leap second notice if there is one. Adding a source SHALL NOT require a change to the readers of the clock.

#### Scenario: Sample older than the last one
- **WHEN** a sample carries an earlier measurement time than the last accepted one
- **THEN** it SHALL be refused and counted

### Requirement: One time scale per clock
A steered clock SHALL be made for one time scale, SHALL work by the same rules for each, and SHALL refuse and count samples of another scale. The wall clock SHALL be on UTC.

#### Scenario: Sample from a working clock that is not UTC
- **WHEN** a sample arrives whose time scale has no known relation to UTC
- **THEN** the wall clock SHALL NOT change

#### Scenario: Second clock on another scale
- **WHEN** a steered clock made for a plant's working time receives samples of that scale
- **THEN** it SHALL follow them by the same rules as the wall clock, except the limits of a believable date, and the wall clock SHALL NOT change

### Requirement: Set once, then corrected gently
The first accepted sample SHALL set the wall clock in one step. After that the clock SHALL be corrected by changing its rate by at most 500 parts per million, and SHALL never run backwards. The clock's own range is its best estimate, which is the reading with the pending correction applied, plus or minus the uncertainty. A sample SHALL be followed only if its range of possible times overlaps the clock's own range and the correction is at most 1,000 seconds.

#### Scenario: Small difference
- **WHEN** an accepted sample shows that the clock is 1 second ahead
- **THEN** readings SHALL keep increasing and the difference SHALL be worked off over at least 2,000 seconds

#### Scenario: Source disagrees with the clock
- **WHEN** three samples in a row lie outside the clock's own range
- **THEN** the state SHALL become `disputed`, one event SHALL be reported, and the clock SHALL go on without following them

#### Scenario: Announced leap second
- **WHEN** an accepted sample has announced a leap second and that moment passes
- **THEN** one second SHALL become pending correction at that moment, so the error bound widens by it, and it SHALL be worked off at the limited rate

### Requirement: Limits of a believable date
The wall clock SHALL refuse a date before the image's own date and a date more than 20 years after it. The image's date SHALL come from the source revision, so that the same source still gives the same file.

#### Scenario: Date before the image existed
- **WHEN** a sample gives a date one day before the image's date
- **THEN** it SHALL be refused and counted, whatever its source

### Requirement: What may not depend on the wall clock
Capability expiry, session idle limits, lockouts held in memory, scheduler budgets, the file system's commit timer, watchdog and cooling deadlines, retransmission timers and address leases SHALL use the monotonic clock or the raw counter below it, and never the wall clock.

#### Scenario: Attacker moves network time
- **WHEN** the wall clock is set to any believable date while a capability with an expiry exists
- **THEN** the capability SHALL expire after the same number of counter ticks as without that

#### Scenario: Idle session
- **WHEN** the wall clock changes during an idle session
- **THEN** the session SHALL end after the same idle time as without the change

#### Scenario: Session used from several surfaces
- **WHEN** the login calls, the network administration, the local console and the sweeper use the same session table
- **THEN** all SHALL measure idle time with the monotonic clock, and a value of the wall clock SHALL NOT be storable as the last activity

### Requirement: Unauthenticated time is marked and limited in use
A reading set by plain NTP SHALL be marked as not authenticated. A one-time code, a signed login token with an end date, and the end of a lockout stored as a date SHALL be judged only with time from an authenticated source or from the host, and not in state `disputed`. Without such time the code and the token SHALL be refused, and the lockout SHALL go on.

#### Scenario: Old token after the clock was set back
- **WHEN** plain NTP has moved the clock to a date before the end of an expired signed token
- **THEN** the token SHALL be refused

#### Scenario: One-time code with plain network time
- **WHEN** a login needs a one-time code and the wall clock was set by plain NTP
- **THEN** the login SHALL be refused, with the same answer as for a wrong code

### Requirement: Container reads the host's clock and never sets it
In container mode the wall clock SHALL be the host's clock, in state `host`, marked as coming from the host and with no error bound. It SHALL NOT report `synchronised`, because the container cannot know whether the host is. The container SHALL NOT run a time client and SHALL NOT call any host function that sets or steers a clock.

#### Scenario: Log line in a container
- **WHEN** a log line written in a container says whether the clock is synchronised
- **THEN** it SHALL have a date and SHALL NOT claim that the clock is synchronised

#### Scenario: Time client configured in a container
- **WHEN** a container image starts
- **THEN** it SHALL send no time request and SHALL need no privilege to set the clock

### Requirement: Changes of time are visible
Setting the clock, losing the sources, regaining them, a dispute and a leap second SHALL each be reported once as an event with the monotonic time. The event for a setting SHALL contain both the monotonic time and the new UTC. Counters SHALL tell how many samples were accepted, and how many were refused for each reason.

#### Scenario: Reader dates early log lines
- **WHEN** the clock is set 20 seconds after start
- **THEN** the event SHALL let a reader work out the date of every earlier line from its time since start
