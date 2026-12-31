# Spec Delta

## ADDED Requirements

### Requirement: Random Generator Refuses Without a Seed
The random generator SHALL refuse to produce output when no source delivered a complete seed.

#### Scenario: No working source
- WHEN no random source is present, or every source reports failure
- THEN seeding MUST return an error
- AND the generator MUST stay unseeded, so that every request for random bytes fails
- AND the system MUST NOT use a constant, zero or partly filled seed

### Requirement: Container Seed from the Operating System
In container mode the random generator SHALL take its seed from the host operating system, on every processor architecture.

#### Scenario: Container mode
- WHEN the system runs as a process on a host operating system
- THEN the CSPRNG MUST be seeded from the random source of that operating system

### Requirement: Unverifiable Model Signature Is Refused
A model signature that the build cannot verify SHALL lead to refusal of the model.

#### Scenario: Signature that cannot be checked
- WHEN a model carries signature data that the build cannot verify
- THEN the result MUST NOT be "verified"
- AND the model MUST be rejected under every policy except "disabled"

#### Scenario: Refused model in the container
- WHEN the model directory holds no other model than a refused one
- THEN the readiness probe MUST report "not ready"
- AND the model list MUST show the model as not loaded, with the reason
- AND an inference request for it MUST NOT be answered with success

## MODIFIED Requirements

### Requirement: TLS 1.3 with PQC Key Exchange
The cryptography subsystem SHALL implement TLS 1.3 with post-quantum hybrid key exchange for IPC transport encryption. While no complete server implementation exists, IPC TLS SHALL be reported as not available and SHALL refuse to start; the scenarios below apply to a build that contains one.

#### Scenario: Establish TLS 1.3 session with hybrid KEM
- WHEN the build contains a complete TLS server and an external client connects with TLS 1.3 and offers x25519_mlkem768 key share
- THEN the server MUST complete the handshake using hybrid X25519+ML-KEM-768 key exchange
- AND MUST encrypt the session with AES-256-GCM

#### Scenario: Reject pre-TLS-1.3 connections
- WHEN a client attempts to negotiate TLS 1.2 or below
- THEN the server MUST reject the connection with a protocol_version alert
- AND MUST NOT fall back to an older TLS version
