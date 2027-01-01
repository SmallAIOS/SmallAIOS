# Spec Delta

## ADDED Requirements

### Requirement: ML-KEM-1024 and ML-DSA-87 Parameter Sets
The cryptography subsystem SHALL provide ML-KEM-1024 per FIPS 203 and ML-DSA-87 per FIPS 204 with the same checks, error behaviour and test evidence as ML-KEM-768 and ML-DSA-65.

#### Scenario: Larger sets pass the official vectors
- **WHEN** the NIST ACVP and Wycheproof vectors for ML-KEM-1024 and ML-DSA-87 are replayed
- **THEN** every vector that the interface can express SHALL produce the expected result

#### Scenario: Sets are not interchangeable
- **WHEN** a key, ciphertext or signature of one parameter set is given to an operation of another set
- **THEN** the operation SHALL return an error

### Requirement: Erasure of Secrets
The cryptography subsystem SHALL overwrite secret keys, seeds, nonces, shared secrets and derived traffic keys in memory when their owner is dropped.

#### Scenario: Secret key goes out of use
- **WHEN** a value that holds secret key material is dropped
- **THEN** its memory SHALL contain no part of the secret afterwards
- **AND** the compiler SHALL NOT be able to remove the overwrite

#### Scenario: Comparison of secrets
- **WHEN** two values that hold secret data are compared
- **THEN** the comparison time SHALL NOT depend on the position of the first difference

## MODIFIED Requirements

### Requirement: CSPRNG from Hardware RNG
The cryptography subsystem SHALL provide a cryptographically secure PRNG seeded from hardware random number generators. The generator SHALL be HMAC_DRBG with SHA-512 per SP 800-90A Rev. 1. Sources SHALL be mixed so that a bad source cannot reduce what the others contribute.

#### Scenario: Generator passes the official vectors
- WHEN the ACVP vectors for HMAC_DRBG with SHA-512 are replayed
- THEN every vector that the interface can express MUST pass

#### Scenario: Stuck source
- WHEN a source returns constant or repeated words
- THEN the system MUST treat that source as failed
- AND MUST NOT count its data towards the seed

#### Scenario: Seed from x86-64 RDRAND
- WHEN the system boots on x86-64 hardware with RDRAND/RDSEED support
- THEN the CSPRNG MUST be seeded with at least 384 bits from the hardware RNG

#### Scenario: Seed from ARM64 RNDR
- WHEN the system boots on ARM64 hardware with RNDR instruction support
- THEN the CSPRNG MUST be seeded with at least 384 bits from the hardware RNG

#### Scenario: Kernel start with a source
- WHEN the kernel boots on a platform with a supported source
- THEN the kernel generator MUST be seeded before the first request for random bytes
- AND the boot log MUST name the sources that were used

#### Scenario: Virtual machine without processor source
- WHEN the kernel boots in a virtual machine that offers a virtio random device
- THEN the generator MUST be seeded from that device

#### Scenario: Periodic reseeding
- WHEN the CSPRNG has produced 1 MB of output or 60 seconds have elapsed
- THEN the CSPRNG MUST automatically reseed from the hardware RNG
- AND MUST reseed immediately when the platform signals that a VM snapshot was restored or cloned

#### Scenario: Platform without a snapshot signal
- WHEN a virtual machine offers no signal for a restored or cloned snapshot
- THEN the system MUST mix fresh data from a source into the generator before every key generation

### Requirement: Model Signature Verification
The cryptography subsystem SHALL verify ONNX model signatures at load time using ML-DSA-87 and the signed artifact envelope.

#### Scenario: Verify valid model signature
- WHEN an ONNX model is loaded with a valid signed envelope for the purpose "model"
- THEN the system MUST compute the SHA-384 digest of every model file that the envelope covers
- AND MUST verify the signature against a model key that the current key manifest trusts
- AND MUST allow model execution only if verification succeeds

#### Scenario: Reject model with invalid signature
- WHEN an ONNX model's signature does not match its content hash
- THEN the system MUST reject the model with a SignatureVerificationFailed error
- AND MUST NOT load or execute the model

### Requirement: Constant-Time Implementation
All cryptographic operations SHALL be implemented in constant time to prevent timing side-channel attacks.

#### Scenario: No secret-dependent branches
- WHEN cryptographic code processes secret key material
- THEN the execution path MUST NOT contain branches conditioned on secret data
- AND MUST NOT contain memory access patterns dependent on secret data
- AND the rule "No Division of Secret Values" MUST hold for every cryptographic function, not only for ML-KEM and ML-DSA

#### Scenario: Verify constant-time behavior
- WHEN the constant-time property is tested
- THEN dudect-style statistical timing analysis MUST show no measurable timing variation based on input values
- AND assembly-level review of critical paths MUST confirm absence of variable-time instructions
- AND that review MUST use the final linked release image of each supported architecture

## REMOVED Requirements

### Requirement: Hybrid Cryptographic Mode
**Reason**: No running system uses it. Its key combination in `security/src/crypto/hybrid.rs` uses SHA3-256 instead of HKDF and binds neither ciphertext nor public key, and its signature half needs Ed25519, which NIST disallows for new signatures after 2027.

**Migration**: Hybrid key exchange is `X25519MLKEM768` as `tls-client-handshake` and RFC 10024 define it. Signed artifacts use the envelope in `signed-artifact-envelope`.
