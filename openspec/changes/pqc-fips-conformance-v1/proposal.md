# Proposal

## Why

"ML-KEM-768" and "ML-DSA-65" in the `security` crate give a wrong result for every NIST ACVP vector for key generation, encapsulation and signing, and refuse every valid NIST signature. They work only with themselves. Nothing that runs depends on their keys or signatures yet, so the repair costs least now.

The repair is small: ten local corrections in a trial copy made all vectors with a computed result pass. The checks that refuse malformed keys were still missing there.

This is phase 0B of the plan in `pqc-cnsa2-migration-v1`. It was split off so that it can be finished and archived alone. The owner decided that the code stays our own, in Rust, without C libraries.

## What Changes

- ML-KEM-768 and ML-DSA-65 follow FIPS 203 and FIPS 204, including the checks of keys, ciphertext lengths and hints.
- **BREAKING**: every existing ML-KEM and ML-DSA key, ciphertext and signature becomes invalid. The sizes stay the same.
- **BREAKING**: signing and verifying take a context string, as FIPS 204 defines it.
- NIST ACVP and Wycheproof vectors run in the required Unit Tests job, for these two and for Ed25519, X25519, RSA-PSS, SHA-3 and SHAKE.
- ML-KEM no longer divides secret values, and CI checks the release assembly for this.
- Independent Rust implementations act as test oracles in the separate workspace `fuzz/oracles`. They never reach a product.
- The TLS client completes a hybrid handshake with an independent server in CI.

**Not part of this change**

- ML-KEM-1024, ML-DSA-87, new signature formats, a different TLS default, HashML-DSA, the "external mu" interface of ML-DSA.
- Refusal of unfinished security code: `security-honest-refusal-v1`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities
- `pqc-crypto`: ML-KEM-768 and ML-DSA-65 follow the final standards, with key checks and without divisions of secret values.
- `crypto-validation-policy`: vectors for every parameter set including rejection cases, a recorded origin for each corpus, and independent oracles.
- `tls-client-handshake`: the hybrid key exchange works with an implementation of different origin.

## Impact

- **Code:** `security/src/crypto/{ml_kem,ml_dsa,sha3,hybrid,verify}.rs`; callers and tests in `fs`, `mgmt` and `tls-client`; `fuzz`; `ci/test-matrix.toml`; `ci.yml`.
- **Corpora:** NIST ACVP for ML-KEM-768, ML-DSA-65, SHAKE128/256 and SHA3-256/512; Wycheproof for ML-KEM-768, ML-DSA-65, Ed25519, X25519 and RSA-PSS; RFC 8032 for Ed25519.
- **Dependencies:** none in production. New test-only crates in the separate workspace `fuzz/oracles`.
- **Repository size:** the raw vector files are about 47 MB for all parameter sets; only the parts we use are checked in, in compact form: 17 MB, or 9 MB compressed.
- **Other changes:** tasks 2.2 and 2.3 of `formal-proving-and-redteam-v1` move here.
