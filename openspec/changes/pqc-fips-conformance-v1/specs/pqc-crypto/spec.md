# Spec Delta

## ADDED Requirements

### Requirement: No Division of Secret Values
The compiled code of ML-KEM and ML-DSA SHALL NOT divide values that depend on a secret, because the time of a division depends on its operands.

#### Scenario: Release build is inspected
- WHEN the release assembly for x86-64, AArch64 or RISC-V is inspected
- THEN functions that process secret key material MUST NOT contain division instructions with secret operands
- AND CI MUST fail when such an instruction appears

## MODIFIED Requirements

### Requirement: ML-KEM-768 Key Encapsulation
The cryptography subsystem SHALL implement ML-KEM-768 key encapsulation exactly as the final FIPS 203 defines it, including the checks of encapsulation keys, decapsulation keys and ciphertext lengths. This requirement covers the algorithm; the random generator that feeds it has its own requirement.

#### Scenario: Generate ML-KEM keypair
- WHEN a component requests ML-KEM-768 key generation
- THEN the system MUST generate a valid keypair (public key and secret key)
- AND the keypair MUST be generated using output from the qualified CSPRNG

#### Scenario: Encapsulate and decapsulate shared secret
- WHEN a client encapsulates a shared secret using a valid ML-KEM-768 public key
- THEN decapsulation with the corresponding secret key MUST recover the identical shared secret
- AND the shared secret MUST be exactly 32 bytes

#### Scenario: Agreement with another implementation
- WHEN a standard ML-KEM-768 implementation encapsulates to a public key made by this system
- THEN this system MUST decapsulate the same shared secret
- AND the reverse direction MUST also agree

#### Scenario: Malformed keys are refused
- WHEN an encapsulation key contains a coefficient of 3329 or more, or a decapsulation key contains a wrong public-key hash
- THEN the operation MUST return an error and no shared secret

### Requirement: ML-DSA-65 Digital Signatures
The cryptography subsystem SHALL implement ML-DSA-65 digital signatures exactly as the final FIPS 204 defines them, in the pure variant with a context string of 0 to 255 bytes.

#### Scenario: Sign and verify a message
- WHEN a message is signed with an ML-DSA-65 private key
- THEN verification with the corresponding public key MUST succeed
- AND verification with any other public key MUST fail

#### Scenario: Reject tampered signature
- WHEN a valid ML-DSA-65 signature is modified by even one bit
- THEN verification MUST fail
- AND the system MUST return a SignatureInvalid error
- AND this MUST hold for every byte position of the signature

#### Scenario: Agreement with another implementation
- WHEN a standard ML-DSA-65 implementation signs a message with a given context
- THEN this system MUST accept the signature with that context
- AND MUST refuse it with any other context

#### Scenario: Malformed hint encoding
- WHEN a signature contains repeated, unordered or surplus hint positions
- THEN verification MUST fail
