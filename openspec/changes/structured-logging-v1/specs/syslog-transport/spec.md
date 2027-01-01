# Spec Delta

## Purpose
Defines how log records are sent to a syslog collector over UDP or TLS, where plain sending is allowed, and how the system behaves when the collector or the network is missing.

## ADDED Requirements

### Requirement: Nothing is sent without configuration
The system SHALL send log records only to a collector that the operator has configured. There SHALL be no built-in collector and no discovery.

#### Scenario: No collector
- **WHEN** no collector is configured
- **THEN** the system SHALL send no log message and open no connection or socket for it

### Requirement: Syslog over UDP
UDP sending SHALL follow RFC 5426: one message per datagram, port 514 unless configured, with a UDP checksum. The largest message SHALL be configurable from 480 to 1,180 bytes. The default SHALL be 480 bytes for the container over IPv4, where the packet size of the path is not known, and 1,180 bytes over IPv6 and on the board, which sends only on its own link. IPv4 packets SHALL carry the don't-fragment flag.

#### Scenario: Independent collector
- **WHEN** records are sent to an unmodified rsyslog
- **THEN** it SHALL store each with the right severity, event name and sequence number

#### Scenario: Container with default size
- **WHEN** the container sends a long record to an IPv4 collector and no size is configured
- **THEN** the message SHALL be at most 480 bytes, and its packet SHALL have the don't-fragment flag set

#### Scenario: Packet too large for the link
- **WHEN** a message does not fit the first link's packet size
- **THEN** it SHALL be counted as not sent and SHALL NOT leave in fragments

### Requirement: Plain sending only to nearby addresses
UDP sending SHALL accept only a literal address. The bare board SHALL send only to an address on its own link. The container SHALL accept only loopback, private and link-local addresses. Broadcast and multicast addresses SHALL be refused.

#### Scenario: Public address
- **WHEN** the container is started with a UDP collector at a public address
- **THEN** it SHALL refuse to start and say that UDP is limited to local networks

#### Scenario: Address behind a router
- **WHEN** the board's log settings file names a collector outside the board's own network
- **THEN** the board SHALL report the problem once, send nothing and continue to boot

### Requirement: Log settings cannot cost the board its network
The board SHALL read the collector's settings from a file of their own, `smallaios-log.txt`. A file with an unknown key, a repeated key, a bad value or too many bytes SHALL be refused as a whole. The system SHALL then print the line number and the reason without the line's content, send no log messages, and go on.

#### Scenario: Typing mistake in the log settings
- **WHEN** the network file sets a fixed address and the log settings file has an unknown key
- **THEN** the board SHALL use the fixed address, send no log message and report the line number once

#### Scenario: Older image
- **WHEN** an image from before this change starts from a stick that has the log settings file
- **THEN** it SHALL use the network file as before

### Requirement: Syslog over TLS from the container
TLS sending SHALL use TLS 1.3 with port 6514 unless configured, the framing of RFC 5425, a checked certificate chain and a checked name. It SHALL NOT use early data and SHALL close with `close_notify`.

#### Scenario: Collector with a valid certificate
- **WHEN** the container is configured with an rsyslog that offers TLS 1.3 and with the matching trust store
- **THEN** every record SHALL arrive once and in order while the connection lasts

#### Scenario: Wrong certificate
- **WHEN** the collector's certificate is expired, has another name or an unknown issuer
- **THEN** no record SHALL be sent, and the reason SHALL appear in the local output
- **AND** the system SHALL NOT fall back to UDP

### Requirement: A missing collector does no harm
Sending SHALL NOT delay the code that logs, the board's tick, its temperature control or an inference. Failed connections SHALL be repeated with growing pauses of at most five minutes.

#### Scenario: Collector stops reading
- **WHEN** the TLS collector accepts the connection and then stops reading
- **THEN** HTTP requests SHALL be answered as before, and records that do not fit the ring SHALL be counted as lost

#### Scenario: Cable pulled
- **WHEN** the board's network cable is pulled for a minute and put back
- **THEN** heartbeats and temperature readings SHALL go on without a gap
- **AND** sending SHALL resume, with lost records visible as a gap in `sequenceId` or in the loss counters

### Requirement: Log traffic is limited
Each sender SHALL send at most a configured number of messages a second, 100 by default with a burst of 200. On the board, log frames SHALL use at most a quarter of the transmit buffers.

#### Scenario: Flood of records
- **WHEN** 10,000 records are made within a second while another machine pings the board
- **THEN** every ping SHALL be answered
- **AND** no more than 300 log messages SHALL leave within that second

### Requirement: Log traffic is best effort on a scheduled network
On a port with a time-aware gate schedule (TSN), log frames SHALL use only a traffic class that the schedule marks as best effort. If the schedule marks none, network logging SHALL stay off on that port.

#### Scenario: Schedule with a best-effort class
- **WHEN** a port has a schedule with a reserved window and a best-effort class, and records are sent
- **THEN** every log frame SHALL be queued in the best-effort class

#### Scenario: Schedule without a best-effort class
- **WHEN** the schedule marks no class as best effort
- **THEN** no log frame SHALL be queued on that port, and this SHALL be reported once on the local output
