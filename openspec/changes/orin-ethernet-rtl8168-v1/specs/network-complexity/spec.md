## MODIFIED Requirements

### Requirement: TcpConnection on_segment cognitive complexity ≤ 15
The `TcpConnection::on_segment()` function in `net/src/tcp/connection.rs`, and each function of that file it calls to handle a segment, SHALL have cognitive complexity ≤ 15. The steps of segment handling (opening, sequence check, acknowledgement, data) SHALL be separate methods. Tests SHALL cover opening, data transfer and closing, and a reset in every state.

#### Scenario: on_segment refactored below threshold
- **WHEN** a static analysis tool measures the functions of `net/src/tcp/connection.rs`
- **THEN** each has a cognitive complexity of at most 15

#### Scenario: TCP state machine behavior preserved
- **WHEN** the TCP tests of the `net` crate run
- **THEN** the three-way handshake, data in both directions, closing from either side and a reset in every state are exercised, and all tests pass

### Requirement: No public API changes in net crate
A refactoring done only to reduce complexity in the `net` crate SHALL keep its extracted helper functions private and SHALL NOT change existing public types, traits or function signatures. This requirement SHALL NOT be read as forbidding public changes that add or replace behaviour, such as TCP that carries data.

#### Scenario: Public API unchanged
- **WHEN** a function of the `net` crate is split only to reduce its complexity
- **THEN** downstream crates compile without modification

#### Scenario: Behaviour changed on purpose
- **WHEN** a change replaces a public interface of the `net` crate because its behaviour is extended
- **THEN** that change names the replaced items and adapts their users in this repository
