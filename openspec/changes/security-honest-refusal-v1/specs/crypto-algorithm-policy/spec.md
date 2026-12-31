# Spec Delta

## Purpose

Defines how security code behaves while it is unfinished, and the inventory of all cryptographic uses. The rules for accepted algorithms, their identifiers and profiles are planned in `pqc-cnsa2-migration-v1` and not in place yet.

## ADDED Requirements

### Requirement: Unfinished security code refuses
A security function that is not fully implemented SHALL return an error. It SHALL NOT report success, a verified state, or encrypted data that is not encrypted.

#### Scenario: Placeholder reached
- **WHEN** a build reaches a signature check, authentication or encryption step without a complete implementation
- **THEN** the caller SHALL receive an "unsupported" error
- **AND** no data SHALL be sent or accepted as protected

#### Scenario: Setting that cannot be honoured
- **WHEN** a configuration asks for a protection that the build does not have, such as TLS, a signed policy file or signed overlay models
- **THEN** the boot sequence or the protected operation SHALL fail with an error that names it
- **AND** it SHALL NOT continue as if the protection were in place

#### Scenario: Protection switched off on purpose
- **WHEN** an operator or developer switches a check off
- **THEN** the state SHALL be reported as "not verified" in the log and system status

### Requirement: Inventory of cryptographic uses
The repository SHALL contain an inventory that lists every use of cryptography with its location, algorithm, purpose, running state and required protection period.

#### Scenario: Finding quantum-vulnerable uses
- **WHEN** a reader filters the inventory for uses that depend only on a classical public-key algorithm
- **THEN** the result SHALL name each one and its planned replacement or the reason it stays
