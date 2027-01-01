# Tasks

The old number in brackets is the task in the first version of `pqc-cnsa2-migration-v1`. Group 1 comes first; groups 2 and 3 are independent of each other; group 4 needs both.

## 1. Vectors and hash functions

- [x] 1.1 (old 2.1) Add a converter that turns the ACVP and Wycheproof files into compact test data, with source commit, SHA-256 hashes and licence notices; check in the data for ML-KEM-768, ML-DSA-65, Ed25519, X25519, SHAKE128/256, SHA3-256/512; verify that a second conversion gives identical files and record the added repository size
  - Result: `tools/crypto-vectors` (sources pinned by commit and SHA-256), data in `security/testdata/crypto`; a second conversion gives identical bytes; about 17 MB in the tree, 9 MB compressed. RSA-PSS vectors were added on request of the implementation task
- [x] 1.2 (old 2.2) Replay the Ed25519, X25519, SHA3-256 and SHAKE256 vectors in the default test group; verify that all pass and that skipped cases are counted with a reason
- [x] 1.3 (old 2.3) Add SHAKE128 and SHA3-512 to `security/src/crypto/sha3.rs`; verify with their ACVP vectors

## 2. ML-KEM-768

- [x] 2.1 (old 2.4) Correct ML-KEM hashing and matrix order (`ml_kem.rs`: SHAKE128 sampling, index order, `d‖k` seed, SHA3-512 as G, no extra key hash); verify that all vectors with a computed result pass; the key checks follow in the next task
- [x] 2.2 (old 2.5) Add the ML-KEM checks of encapsulation key, decapsulation key and ciphertext length; verify that all "bad key" vectors are refused
- [x] 2.3 (old 2.6) Replace divisions of secret values in ML-KEM with multiplication and shift; verify against the old formula for every coefficient value and every compression width, and check in CI that the release assembly for x86-64, AArch64 and RISC-V has no divide instruction with a secret operand in the functions of ML-KEM and ML-DSA; divisions of public data, such as `use_hint_coeff` in ML-DSA, stay allowed

## 3. ML-DSA-65

- [x] 3.1 (old 2.7) Correct ML-DSA (`ml_dsa.rs`: SHAKE128 sampling in the NTT domain, `seed‖k‖l`, 48-byte challenge, packed w1, context prefix); verify that all key generation, signing and verification vectors pass
- [x] 3.2 (old 2.8) Add the ML-DSA input checks (hint encoding, secret key ranges, context length, signing-loop limit of at least 821 from NIST's list of potential corrections of 2026-07-31; the published FIPS 204 says 814); verify with the Wycheproof rejection cases and a test that flips every byte of a signature
- [x] 3.3 (old 2.9) Measure the peak stack of ML-DSA-65 verification in release builds for the three architectures; verify that the numbers are recorded, and that no kernel path calls it while it needs more than the kernel stack allows (the `fs-block-virtio` feature links `smallaios-fs`, which checks squashfs footers, into the x86-64 and AArch64 kernels)
  - Result: bytes on x86-64 / AArch64 / RISC-V: verify 76,064 / 76,208 / 76,256; sign 161,216 / 161,328 / 161,472; key generation 82,928 / 83,056 / 83,104 (`scripts/crypto_stack_use.py`; a host thread with 80 KiB passes, one with 78 KiB overflows). The kernel stack has 64 KiB. The release images of the three kernels have no ML-DSA or ML-KEM symbol. With `fs-block-virtio` neither image builds, also before this change, because `smallaios-auth` switches on `no-global-alloc`; with that taken out for a trial, both images build and have no ML-DSA symbol. `arch` only uses `smallaios_fs::block`

## 4. Independent evidence and users of the code

- [x] 4.1 (old 2.10) Generate all fixtures that hold old keys or signatures again, and list every stored format that could hold one with the result of the search; verify that `just test-all` passes and raise `min_tests` in `ci/test-matrix.toml` so that lost vector tests fail the job
  - Result: nothing to make again. The search (2026-12-30) covered all tracked files: binary files, hex and base64 text and byte arrays with the length of an ML-KEM or ML-DSA key, ciphertext or signature; the only long hits are ECDSA and RSA test vectors and X.509 test certificates. Formats that can hold such data: squashfs manifest footer, delta payload, overlay sidecar `<name>.sig`, management token (`mgmt-token-mldsa`), model signature in `security/src/crypto/verify.rs`; their tests make the keys while they run, and no program writes them. Refused, so without data: audit checkpoints, model trailer, policy file, image signature. `just test-all`: all groups pass (`arch-apple` needs macOS). `default` has the floor 7200 (7239 run); the new group `crypto-vectors` has the exact number of vector tests as its floor, and each of these tests asserts its number of vectors
- [x] 4.2 (old 2.11) Add differential tests against libcrux and RustCrypto in the separate `fuzz` workspace for ML-KEM and ML-DSA, and against RustCrypto or dalek crates for Ed25519, X25519, ECDSA-P256 and RSA-PSS, and run them in CI; verify that a deliberately broken copy is caught and that no oracle appears in a product dependency tree
  - Result: `fuzz/oracles`, a workspace of its own below `fuzz`, so that its `Cargo.lock` can be checked in and the other fuzz targets do not build these libraries. libcrux 0.0.13, ml-kem 0.3.8, ml-dsa 0.1.3, ed25519-dalek, x25519-dalek, p256, rsa. All agree, also with three seeds and ten times the inputs. Eight broken copies of the crate (one or two per primitive) are all reported with their input; the first run missed a broken RSA-PSS, which led to another case. `Cargo.lock` of the product has none of the libraries, and CI checks that. `cargo deny check bans licenses sources` accepts them
- [x] 4.3 (old 2.12) Test the TLS client with `require_pqc = true` against an independent TLS 1.3 server that supports X25519MLKEM768, run as a separate program in CI; verify that the handshake completes and data is exchanged
  - Result: `scripts/tls_interop.sh`: server of the Go 1.24.11 library that accepts only `X25519MLKEM768`, data in both directions, in CI. By hand also with OpenSSL 3.5.5 (`s_server`, container image), which reports "Peer Temp Key: X25519MLKEM768". CI does not use OpenSSL, because Ubuntu 24.04 has 3.0
- [x] 4.4 (old 1.6, first part) Update `formal-proving-and-redteam-v1` with the `openspec-update-change` skill: its vectors and oracles (tasks 2.2 and 2.3) move here; verify with `openspec validate --strict` and note any error that existed before
  - Result: proposal, design, tasks and two spec deltas changed; valid with `--strict`. Two notes existed before: its deltas for `12-safety-critical` and `13-formal-verification` modify specs that do not exist, so it cannot be archived as it is

## 5. Documents

- [x] 5.1 (old 2.13) Update `docs/crypto-validation.md` (gap table, the 2026-12 failure and its cause, the renewed build-or-adopt decision, allowed wording); verify that each corpus row names the test that replays it and that remaining gaps are listed as gaps
  - Result: the table names the test for each corpus. Counting again also showed gaps that were not listed before: HKDF with SHA-384 has no official vector, and AES-256-GCM, ChaCha20-Poly1305, HKDF and SHA-2 have only the examples of their standards. Stack numbers are there too
- [x] 5.2 (new) Replace "not yet checked against official vectors" in `README.md`, `CLAUDE.md`, `docs`, and in the Purpose of `pqc-crypto` and `crypto-validation-policy` in `openspec/specs`, with what is true after groups 1 to 4; verify with a search and `openspec validate --specs --strict` (15 specs fail it today, for long texts; no other may join them)
  - Result: the search finds no old claim any more; the same 15 specs fail `--specs --strict`
- [x] 5.3 (new) Check the whole change; verify that `just test-all`, `just clippy`, `just fmt-check` and the bare-metal builds for x86-64, AArch64 and RISC-V pass
  - Result: `just test-all`, 12 of 13 groups run and pass (7239 tests in `default`); `arch-apple` needs a macOS host and runs in CI. The CI sets with `formal-gate` and `verified-boot`, clippy, the format check, `cargo deny check bans licenses sources` and the three bare-metal builds pass

## 6. Findings of the review of 2026-12-31

- [x] 6.1 Reduce the coefficients before the inverse transform of ML-DSA, because the sender of a signature influences them and the sum had no proven bound in 32 bits; verify with a test of the largest sum, which failed with an overflow before
- [x] 6.2 Run the 237 ML-DSA vectors for HashML-DSA and "external mu" against the internal functions, without a new product interface; verify that all pass
- [x] 6.3 Let "must be refused" cases pass only if the tested code refuses them, with the expected error; count the 23 cases whose seed has another length than the array we take as not expressible
- [x] 6.4 Name in `docs/crypto-validation.md` and the headers what deviates from FIPS 203 and 204 (random input from the caller, nothing erased), and that a deleted vector test does not reliably stop a merge

Not fixed here, moved to `pqc-cnsa2-migration-v1`: the random bytes for the management token (6.11 there; the code is older than this change) and erasing secrets (6.9 there).

## Workflow follow-up

- Decision 5 was taken on 2026-12-31: old ML-KEM and ML-DSA data gets no conversion and is invalid. The owner named no such data outside the repository and did not state that none exists; nothing more is asked before the merge.
- How a failed vector is shown as a warning (decision 11) is task 3.8 in `pqc-cnsa2-migration-v1`, not part of this change.
- Archive this change independently of `security-honest-refusal-v1`, and before `pqc-cnsa2-migration-v1`.
