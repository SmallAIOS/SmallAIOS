# Spec Delta

## Purpose

Defines the small client that asks network time servers for the date: whom it asks, how often, which answers it believes, and what it does when servers disagree or fall silent.

## ADDED Requirements

### Requirement: Time requests only when configured
The client SHALL send nothing unless the operator named servers or explicitly allowed the addresses offered by DHCP. It SHALL accept one to four servers, as literal IPv4 addresses of single stations, in a file of their own. A mistake in that file SHALL switch off the client only and SHALL NOT change the network settings. The image SHALL contain no server address or name. A full server address SHALL be printed only where the network file allows full addresses.

#### Scenario: No configuration
- **WHEN** the board starts without a time file
- **THEN** it SHALL send no time request and SHALL NOT ask DHCP for time servers

#### Scenario: Unusable address
- **WHEN** the file names a broadcast, multicast, zero or loopback address
- **THEN** the file SHALL be refused with the line number, no time request SHALL be sent, and a fixed address of the board SHALL stay in use

### Requirement: Requests reveal nothing and are hard to guess
Each request SHALL be a client request of NTP version 4 whose transmit field is an unpredictable 64-bit value and not the time. All other fields after the first byte SHALL be zero. Each request SHALL leave from a newly chosen source port, and at most one request per server SHALL be open.

#### Scenario: Observer on the network
- **WHEN** someone records a request
- **THEN** it SHALL NOT contain the board's clock reading, its time since start, or a name

### Requirement: An answer must belong to an open request
An answer SHALL be used only if it comes from the asked address and port 123, reaches the port of an open request that has not run out of time, has a right checksum, and repeats the value sent in its originate field. The first such answer SHALL close the request. Every refused answer SHALL be counted under one reason.

#### Scenario: Forged answer without knowledge of the request
- **WHEN** an answer arrives with a wrong originate field
- **THEN** it SHALL be dropped, and the real answer arriving afterwards SHALL still be used

#### Scenario: Answer repeated
- **WHEN** the same valid answer arrives twice
- **THEN** the second SHALL be dropped

### Requirement: An answer must make sense
An answer that belongs to a request SHALL be used only if:

- its version and mode are those of an answer, the server says it is synchronised, and its stratum is 1 to 15;
- its receive and transmit times are not zero and not in reverse order, and the round trip is not negative;
- root delay, root dispersion and round trip together give an error bound below one second.

#### Scenario: Server that lost its own source
- **WHEN** an answer says that the server is not synchronised
- **THEN** it SHALL be refused and counted, and the clock SHALL NOT change

#### Scenario: Late network poll
- **WHEN** the board was busy and looks at the network 300 ms after the answer arrived
- **THEN** the round trip SHALL include those 300 ms, so that the error bound still covers the true time

### Requirement: Agreement between servers
The client SHALL hand a sample to the clock only if the time ranges of more than half of the configured servers have a point in common. Answers of different age SHALL be widened by the assumed drift before they are compared, and an answer SHALL stop counting after three pauses of its server and the time limit of a request. With one server configured, its answer alone SHALL be enough, and the state SHALL show that only one source exists.

#### Scenario: One of three servers is wrong
- **WHEN** two of three servers agree and the third is an hour off
- **THEN** the sample SHALL come from the two, and the third SHALL be reported as disagreeing

#### Scenario: Two servers contradict each other
- **WHEN** exactly two servers are configured and their ranges do not overlap
- **THEN** no sample SHALL be delivered

#### Scenario: Majority is silent
- **WHEN** only one of three configured servers answers
- **THEN** no sample SHALL be delivered

### Requirement: The agreed range covers the true time
The number of servers that may be wrong is the number configured less the smallest majority. The agreed range SHALL span every point that lies in at least as many ranges as there are answers less that number. The true time SHALL lie in it whenever no more servers than that are wrong, even if others are silent.

#### Scenario: Lying server tries to narrow the result
- **WHEN** two honest servers of three give the ranges −10 to 10 and −5 to 20, and the third gives 8 to 9
- **THEN** the result SHALL be −5 to 10, and SHALL NOT be 8 to 9

#### Scenario: One server silent, one wrong but overlapping
- **WHEN** of three servers one is silent, one gives −10 to 2 and one gives 1 to 5
- **THEN** the result SHALL be −10 to 5, since either answer may be the wrong one

### Requirement: Considerate polling
Requests to one server SHALL never be closer together than 15 seconds. After the clock is set, the pause SHALL grow from 64 to 1,024 seconds while samples are good. From the third missing answer in a row the pause SHALL grow up to 1,024 seconds. Each sample SHALL say that it holds until too few of the answers used still count for a majority.

#### Scenario: Two answers lost
- **WHEN** one server is configured and two answers in a row are lost, but the third arrives in time
- **THEN** the clock SHALL stay `synchronised`

#### Scenario: Silent server
- **WHEN** a server has not answered for an hour
- **THEN** requests to it SHALL go on, 1,024 seconds apart

### Requirement: Refusals are obeyed, if real
An answer with stratum 0 SHALL never be used as time. If it belongs to an open request, the codes `DENY` and `RSTR` SHALL end requests to that server until the next start, and `RATE` SHALL at least double the pause.

#### Scenario: Server asks for fewer requests
- **WHEN** a matching answer carries the code `RATE`
- **THEN** the next request to that server SHALL wait at least twice the present pause

#### Scenario: Forged refusal
- **WHEN** an answer with `DENY` arrives whose originate field does not match
- **THEN** the client SHALL go on asking that server

### Requirement: Correct beyond the year 2036
The client SHALL turn the 32-bit seconds of an NTP time into a date by choosing the one that follows the image's own date within 136 years.

#### Scenario: First second of the new era
- **WHEN** an image dated 2035 receives a time whose seconds field is 0
- **THEN** the date SHALL be 2036-02-07 06:28:16 UTC

#### Scenario: Servers on both sides of the change
- **WHEN** two servers answer one second before and one second after that moment
- **THEN** their difference SHALL be two seconds

### Requirement: The client never holds up other work
The client SHALL run from the network poll with fixed memory and SHALL never wait. A missing link, a missing address, silent servers or a flood of false answers SHALL NOT delay start-up, cooling control or inference, apart from the fixed work limit of the network poll.

#### Scenario: No server reachable
- **WHEN** the board starts with a configured server that never answers
- **THEN** start-up SHALL take as long as without configuration, and the wall clock SHALL stay `unknown`
