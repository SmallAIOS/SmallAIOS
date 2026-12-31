# Tasks

Phases, done-criteria and dependencies are in `design.md`. Groups 1 and 2 can start at once and in parallel. Owner decision 1 comes before group 2, decision 8 before 3.1, and decisions 2, 3, 5 and 9 before group 4. Decision 10 (split into four changes) comes before the first task.

## 1. Phase 0A: stop false assurance

- [ ] 1.1 Write `docs/crypto-inventory.md` with every use of cryptography, its location, algorithm, purpose, running state and protection period; verify by comparing it with a search for all callers of `security::crypto` and all crypto code outside that crate
- [ ] 1.2 Make `seed_from_hardware` (`security/src/crypto/csprng.rs`) return an error when a source is missing or fails, check the RNDR status flag, and test for RDRAND with CPUID, and use the random source of the operating system in container mode on every architecture; verify with tests for each failure path that the generator stays unseeded, and that the x86-64 container no longer executes RDRAND for its seed
- [ ] 1.3 Make `verify_model_data` (`onnx-rt/src/model_verify.rs`) reject a model whose signature it cannot check; verify with a test that a file ending in `SAIOSMDL` is refused under Enforce and WarnOnly
- [ ] 1.4 Make IPC TLS (`ipc/src/tls.rs`), DDS security (`bus/src/dds/security.rs`), QUIC packet protection (`net/src/quic`) and the audit `NoopSigner` return "unsupported" outside tests, and remove the retired group number `0x6399`; verify with one refusal test for each
- [ ] 1.5 Correct the claims in `README.md`, `CLAUDE.md`, `docs/architecture.md`, `docs/nist/*.rst`, `docs/security/nist-800-53-ssp.md`, `docs/requirements.rst`, `docs/boot-security-matrix.md`, `docs/tls-client.md`, `docs/advanced-features-roadmap.md`, `docs/crypto-validation.md`, the headers in `security/src` and the FIPS references in `security/src/compliance` and `security/src/supply_chain`; verify with a table in the pull request that lists each claim, its evidence or its correction
- [ ] 1.6 Update the overlapping plans with the `openspec-update-change` skill: vectors and oracles in `formal-proving-and-redteam-v1` (tasks 2.2 and 2.3 move here), signature format and level in `boot-root-of-trust-v1`, `remote-update-v1`, `remote-attestation-v1`, `op-tee-bridge-v1`, `fpga-manager-v1`, and ML-DSA instead of Ed25519 certificates in `zenoh-telemetry-transport-v1`; verify each with `openspec validate --strict` and note any error that existed before
- [ ] 1.7 Extend the ban list in `deny.toml` as the `crypto-validation-policy` delta names it; verify that `cargo deny check bans` passes and that a trial branch with one banned crate fails

## 2. Phase 0B: repair ML-KEM-768 and ML-DSA-65

- [ ] 2.1 Add a converter that turns the ACVP and Wycheproof files into compact test data, with source commit, SHA-256 hashes and licence notices; check in the data for ML-KEM-768, ML-DSA-65, Ed25519, X25519, SHAKE128/256, SHA3-256/512; verify that a second conversion gives identical files and record the added repository size
- [ ] 2.2 Replay the Ed25519, X25519, SHA3-256 and SHAKE256 vectors in the default test group; verify that all pass and that skipped cases are counted with a reason
- [ ] 2.3 Add SHAKE128 and SHA3-512 to `security/src/crypto/sha3.rs`; verify with their ACVP vectors
- [ ] 2.4 Correct ML-KEM hashing and matrix order (`ml_kem.rs`: SHAKE128 sampling, index order, `d‖k` seed, SHA3-512 as G, no extra key hash); verify that all vectors with a computed result pass; the key checks follow in the next task
- [ ] 2.5 Add the ML-KEM checks of encapsulation key, decapsulation key and ciphertext length; verify that all "bad key" vectors are refused
- [ ] 2.6 Replace divisions of secret values in ML-KEM with multiplication and shift; verify against the old formula for every coefficient value and every compression width, and check in CI that the release assembly for x86-64, AArch64 and RISC-V has no divide instruction with a secret operand in these functions; divisions of public data, such as `use_hint_coeff` in ML-DSA, stay allowed
- [ ] 2.7 Correct ML-DSA (`ml_dsa.rs`: SHAKE128 sampling in the NTT domain, `seed‖k‖l`, 48-byte challenge, packed w1, context prefix); verify that all key generation, signing and verification vectors pass
- [ ] 2.8 Add the ML-DSA input checks (hint encoding, secret key ranges, context length, signing-loop limit of at least 821 from NIST's list of potential corrections of 2026-07-31; the published FIPS 204 says 814); verify with the Wycheproof rejection cases and a test that flips every byte of a signature
- [ ] 2.9 Measure the peak stack of ML-DSA-65 verification in release builds for the three architectures; verify that the numbers are recorded, and that no kernel path calls it while it needs more than the kernel stack allows
- [ ] 2.10 Generate all fixtures that hold old keys or signatures again; verify that `just test-all` passes and raise `min_tests` in `ci/test-matrix.toml` so that lost vector tests fail the job
- [ ] 2.11 Add differential tests against libcrux and RustCrypto in the separate `fuzz` workspace; verify that a deliberately broken copy is caught and that no oracle appears in a product dependency tree
- [ ] 2.12 Test the TLS client with `require_pqc = true` against an independent TLS 1.3 server that supports X25519MLKEM768, run as a separate program in CI; verify that the handshake completes and data is exchanged
- [ ] 2.13 Update `docs/crypto-validation.md` (gap table, the 2026-12 failure and its cause, the renewed build-or-adopt decision, allowed wording); verify that each corpus row names the test that replays it

## 3. Phase 1: agility and larger parameter sets

- [ ] 3.1 Define algorithm identifiers, purposes and the two profiles in `security`, with LMS limited to emergencies and XMSS reserved, and fill the table of the six NSA steps in `design.md` from the original advisory; verify with tests for unknown, reserved and disallowed identifiers
- [ ] 3.2 Make ML-KEM generic over the parameter set and add ML-KEM-1024; verify with its ACVP and Wycheproof vectors and unchanged results for ML-KEM-768
- [ ] 3.3 Make ML-DSA generic over the parameter set and add ML-DSA-87, generating matrix A one entry at a time during verification; verify with its ACVP and Wycheproof vectors, unchanged results for ML-DSA-65, and a peak stack of at most 24 KiB for ML-DSA-87 verification in release builds for all three architectures
- [ ] 3.4 Replay the full ACVP vectors for SHA-384 and SHA-512; verify that all byte-length cases pass
- [ ] 3.5 Replace the unused features `pqc-only` and `classical-only` with the profiles; verify that no code or document mentions the old names
- [ ] 3.6 Measure image size, peak stack, verification time and SHA-384 speed against SHA3-256 in release builds; verify that the results are recorded under `docs/benchmarks/` and fit the image budget and kernel stack, or change the design before group 4
- [ ] 3.7 Add the CI check from `crypto-algorithm-policy` for `docs/crypto-inventory.md`; verify that removing one row makes the check fail

## 4. Phase 2: signed artifacts and keys

- [ ] 4.1 Implement the envelope reader and writer in `security` with the fixed prefix, name, architecture, board and the algorithm taken from the trusted key; verify with tests for every field, every scenario in `signed-artifact-envelope`, and a fuzz target that runs without a panic
- [ ] 4.2 Add an LMS verifier per SP 800-208 (SHA-256/192 parameters, plus any other set the chosen hardware module needs); verify with RFC 8554 and ACVP vectors including the rejection cases, a fuzz target and an independent signer
- [ ] 4.3 Implement the key manifest with three root keys of which two must sign, purposes, revocation, version rule and the emergency manifest with LMS; verify every scenario in `signing-key-lifecycle` that concerns the device
- [ ] 4.4 Add `xtask` commands to export the bytes to sign, import a signature and verify an envelope, plus development keys that release builds refuse; verify with a signature made by an independent program
- [ ] 4.5 Use the envelope for models, including directories with several files, in `onnx-rt` and `container/src/model_manager.rs`; verify that altered, missing, extra and unsigned files behave as specified and that an unsigned Granite directory still loads in development mode as "not verified"
- [ ] 4.6 Replace the squashfs footer signature and block hashes and the delta signature in `fs`; verify the `fs-integrity`, `fs-squashfs-readonly` and `fs-delta-update` scenarios, including mounting on stock Linux
- [ ] 4.7 Replace the overlay sidecar and the 64-byte field in the security policy file; verify that unsigned and altered files are refused when signatures are required
- [ ] 4.8 Replace the Ed25519-only `SAIOBOOT` format in `kernel/src/boot_integrity.rs` and verify the next image from the running system before it is marked bootable; verify refusal of altered, revoked, wrong-purpose and older images in QEMU
- [ ] 4.9 Carry the newest key manifest in every update, store it before checking the rest, and show its version and time of receipt in the status; verify that an update signed with a key revoked by its own manifest is refused
- [ ] 4.10 Add the security version and a stored minimum per purpose and artifact name, raised for images only after a confirmed start and for models only by an operator or signed policy; verify that fallback to the previous slot works and that the status names the kind of storage
- [ ] 4.11 Add the signed release list with digests of binaries and container images to `release.yml`, and pin all CI actions to full commit hashes; verify with a trial run that a missing signature stops publishing
- [ ] 4.12 Write the key ceremony runbook (roles, creation, rotation, revocation, signing the fallback image again after a revocation, loss of a root key, emergency change to LMS), with separate rules for ML-DSA keys (backup allowed) and LMS keys (export, copy and backup forbidden); verify with a rehearsal by two people using development keys
- [ ] 4.13 Update `openspec/smallaios-kernel/specs/boot-integrity`, `docs/boot-security-matrix.md` and `docs/release-runbook.md`, stating that a kernel checking itself is not a root of trust, and remove the unused hybrid KEM and hybrid signatures from `security/src/crypto/hybrid.rs`; verify that no Ed25519-only path remains in the inventory for signed artifacts

## 5. Phase 3: TLS client

- [ ] 5.1 Handle one HelloRetryRequest with cookie, `message_hash` transcript and a new X25519 key; verify with transcript tests from an independent implementation, a classical-only server, a second request, and a request for a group already sent or never offered
- [ ] 5.2 Offer X25519MLKEM768 first by default with recorded fallback, and check ciphertext length and the all-zero X25519 result; verify the scenarios in `tls-client-handshake` and the immudb export test
- [ ] 5.3 Enforce at least 3072 bits for RSA keys in CertificateVerify; verify that a 2048-bit key is refused
- [ ] 5.4 Accept ML-DSA-65 and ML-DSA-87 in certificates and CertificateVerify, with record and buffer limits for the larger chains; verify with certificates made by an independent program, HashML-DSA refusal and the X.509 fuzz target
- [ ] 5.5 Add the `cnsa2` profile without early data and PSK-only handshakes, described as "CNSA 2.0 algorithms only"; verify a complete handshake with an independent server and one refusal test for each other group, suite and signature scheme
- [ ] 5.6 Update `docs/tls-client.md` and `examples/immudb.toml`, and compare all code points with the IANA registry; verify that the documented example connects

## 6. Phase 4: entropy, constant time, erasure

- [ ] 6.1 Replace the SHAKE256 generator with HMAC_DRBG using SHA-512, seeded with at least 384 bits; verify with its ACVP vectors
- [ ] 6.2 Add a common entropy interface that refuses a source with constant or repeated words and mixes the others, and seed the kernel generator at boot; verify with a stuck test source, and that `sys_random` and `getrandom` return data with a source and fail without one
- [ ] 6.3 Add a virtio random driver; verify in QEMU on x86-64, AArch64 and RISC-V that two starts give different output and that a machine without the device refuses
- [ ] 6.4 Reseed after 1 MB, after 60 seconds and when the VM generation identifier changes, and mix in fresh source data before every key generation where no such signal exists; verify in QEMU that two copies of one snapshot create different keys
- [ ] 6.5 Read the UEFI random protocol before ExitBootServices and add the RISC-V `seed` source; verify with OVMF and a RISC-V QEMU processor that has the extension
- [ ] 6.6 Find out on the Orin whether RNDR and the UEFI random protocol exist, and record the result; verify with a serial log, and if neither exists, propose a separate change for a Tegra driver or OP-TEE
- [ ] 6.7 Make Ed25519 signing constant-time; verify with all vectors, a timing test and a review of the linked images
- [ ] 6.8 Replace the AES lookup tables with a constant-time version; verify with ACVP AES-256-GCM vectors, a timing test and measured speed in a TLS session
- [ ] 6.9 Erase secrets on drop in `security`, `tls-client` and `mgmt`, and replace derived comparison of secret types; verify with memory tests on optimised builds and a check that no secret type derives `PartialEq`
- [ ] 6.10 Run timing tests for ML-KEM decapsulation, ML-DSA signing, Ed25519 signing and AES on a quiet machine, and inspect the final linked images of all three architectures; verify that the report lists each function, compiler setting and result
- [ ] 6.11 Correct the comment on token signing seeds in `mgmt/src/surface_zenoh/token.rs`, and allow signed audit checkpoints once a device key and seed exist (storage, registration and replacement of the device key, signed bytes with device identifier and record number, stack use of signing); verify the `mgmt-audit-log` scenarios

## 7. Phase 5: evidence

- [ ] 7.1 Add bounded proofs with Kani for modular reduction, bit packing, hint decoding and envelope parsing; verify that they run in CI and that a deliberately wrong bound fails
- [ ] 7.2 Compare the NTT multiplication with plain polynomial multiplication on random and extreme inputs; verify that it runs in the default test group
- [ ] 7.3 Add ML-KEM, ML-DSA, the envelope and the key manifest to the safety-critical scope of `structural-coverage-v1`, or record that this change does not exist yet at that time; verify that each requirement maps to its tests in `docs/traceability.rst`
- [ ] 7.4 Assemble the package for an outside reviewer: scope, threat model, design, vectors, proofs, timing report and known limits; verify that someone outside the work can build and run every check from it alone
- [ ] 7.5 Update the validation routes and the "what binds us" table with the rules valid at that time; verify each row against its primary source and mark those that could not be read

## Workflow follow-up

These steps depend on people, money or other changes, so they are not tracked here.

- Production key ceremony with the chosen hardware module (owner decision 4).
- Outside cryptography review (owner decision 7), and a run against the NIST demo server, which needs an account.
- XMSS verifier, LMS for everyday signatures, P-384 group, certificate status checks, CAVP and CMVP certificates when their trigger in `design.md` occurs.
- First boot link and fuses in `boot-root-of-trust-v1`, including the XMSS option on the Orin.
- Archive this change after the checks above have passed.
