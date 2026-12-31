# Design

## Context

Why this is needed is in `proposal.md`. Measured on `develop` b5405c4 on 2026-12-30 with a trial copy of the crate:

- **Polynomial arithmetic is right.** Hashing, sampling and encoding are wrong.
- **Ten corrections are enough for the computed results.** ML-KEM: SHAKE128 in the sampling of the matrix, index order, `(rho, sigma) = SHA3-512(d‖k)`, SHA3-512 as G in encapsulation, and no extra hash of the shared key. ML-DSA: SHAKE128 in the sampling of the matrix, matrix sampled in the NTT domain, `seed‖k‖l`, a 48-byte challenge, and packed `w1`.
- **The trial copy still accepts malformed keys:** all 20 ACVP cases, 114 Wycheproof ML-KEM cases and 2 Wycheproof ML-DSA private keys. It also has no context interface.
- **The last 16 bytes of an ML-DSA signature are not checked today.** The 48-byte challenge fixes this.
- **Ed25519, X25519, SHA3-256 and SHAKE256 are correct** on every vector run. Only their vectors are missing.
- Our round-trip tests never saw the errors, because both sides used the same code.

**Stored data.** A search of the repository found no key, signature or image file made with our ML-DSA or ML-KEM. The formats that hold ML-DSA-65 signatures are the squashfs footer, the delta payload, the overlay sidecar `<name>.sig` and the management token. Tests create all of these while they run. Anything made with the old code outside the repository becomes invalid. The owner decided on 2026-12-31 that there is no conversion and no compatibility path (decision 5). The owner did not name any such data outside the repository; whether some exists was not stated.

## Goals / Non-Goals

**Goals**

- Output that any other correct implementation accepts, proven by official vectors, two oracles and an independent TLS server.
- Wrong input is refused where the standards demand it.

**Non-Goals**

- Code that is generic over the parameter set. It comes with the larger sets. New code should not make it harder.
- Constant-time work beyond division of secrets, and erasure of secrets. Both are in the later phase 4. This change must not make either worse.

## Decisions

### D1. Own Rust code, no C

Decided by the owner on 2026-12-30 (decision 1). The comparison with libcrux, RustCrypto and wolfCrypt is in `pqc-cnsa2-migration-v1`, `design.md`, D1. Libraries such as libcrux and RustCrypto may serve as test oracles only. The code is written from the text of FIPS 202, 203 and 204, not from another implementation.

### D2. The trial copy is evidence, not source

The trial copy switches each correction on and off, has its unit tests cut out, and is older than the CodeQL fixes on this branch. The corrections are written again in the real files. The trial's result file has the pass, fail and "not applicable" counts for each vector group; the real code has to reach at least the same counts.

### D3. Vectors as compact data files, all of them, in the default test group

A script converts the original files. It writes source, version, licence notice and SHA-256 beside the data, and running it twice gives identical files. The data lives outside the product binary: in `*_test_vectors` modules or in data files that only tests read. Every vector runs. One that our interface cannot express, such as a SHA-3 message that ends inside a byte, is counted and listed with the reason. HashML-DSA and "external mu" are not offered either, but their vectors run against the internal functions: they contain the best tests of the signing loop.

Reading the raw JSON in the tests was the alternative. It would add 47 MB and a JSON parser to a `no_std` crate.

A failure prints the test-case number. Tests that are too slow for Miri carry the usual `ignore` mark for Miri only.

### D4. The interface gets a context string

Signing and verifying take a context of 0 to 255 bytes; a longer one is an error. Existing callers pass an empty context. The internal functions without the prefix stay reachable for the vectors of the internal interface, but are not public in a product build. Randomised and deterministic signing both have vectors; the interface keeps the behaviour that callers have today unless a vector needs the other one in tests.

### D5. Checks at the entry of each operation

Key and ciphertext checks return an error before any computation. A valid-looking but wrong ML-KEM ciphertext must **not** give an error: FIPS 203 demands a pseudo-random shared secret there (implicit rejection), chosen without a branch on the result.

The signing loop is limited. FIPS 204 as published says at least 814 rounds; NIST's list of potential corrections of 2026-07-31 says 821. We use at least 821, and reaching the limit is an error.

### D6. Division by 3329 becomes multiplication and shift

The size-optimised build emits real divide instructions for `compress` in ML-KEM (known attack: KyberSlash). The new formula is compared with the old one for every coefficient and every width. The CI check reads the release assembly of the three architectures. Divisions of public data stay allowed, for example in `use_hint_coeff` of ML-DSA. The check therefore works with a list of functions and needs a test that shows it can fail. Today the list is empty: the compiler turns every remaining division into a multiplication.

### D7. Oracles only in `fuzz`

libcrux and the RustCrypto crates go into `fuzz/oracles`, a workspace of its own below `fuzz`. Its `Cargo.lock` is checked in, and the other fuzz targets do not have to build these libraries. The comparison is an ordinary test with random inputs, not a coverage-guided target; the seed is fixed for local runs and new in each CI run. The spec asks for an independent check of *every* public-key primitive written here, so ECDSA-P256, RSA-PSS, Ed25519 and X25519 are compared as well. `pqcrypto-kyber` and `pqcrypto-dilithium`, which `formal-proving-and-redteam-v1` planned to use, are out: they wrap C code and implement the old drafts.

The existing fuzz job is not a required check. The vectors are what blocks a merge: they are in the required check "Unit Tests". The new job "Crypto Checks" (origin of the vectors, large vectors, divisions, comparison, TLS) is not a required check; making it one is a setting of the repository. The owner decided on 2026-12-31 that failed crypto checks warn, so "Crypto Checks" and "Unit Tests (crypto-vectors)" stay as they are for now (decision 11 in `pqc-cnsa2-migration-v1`). A failed vector still stops a merge through "Unit Tests"; task 3.8 there decides how it becomes a visible warning.

### D8. The independent TLS server runs as a separate program

It must support `X25519MLKEM768`. OpenSSL can do that from version 3.5; the 3.0 in Ubuntu 24.04 cannot. CI uses the TLS server of the Go library, version 1.24.11 from go.dev by way of `actions/setup-go`. The same test passed by hand against OpenSSL 3.5.5. It is a test tool in CI and is never linked, so the rule against C libraries is not affected.

## Who edits which file

See the table in `security-honest-refusal-v1`, `design.md`. In short: this change owns `ml_kem.rs`, `ml_dsa.rs`, `sha3.rs`, `hybrid.rs` and `ci/test-matrix.toml`; the other one owns `csprng.rs`, `policy.rs` and `deny.toml`.

## Decisions of the owner

- Taken: decision 1.
- Taken on 2026-12-31: **decision 5** for ML-KEM and ML-DSA keys and signatures. This is alpha software and the algorithms are being corrected, so there is no conversion and no compatibility path. This change makes old ML-KEM and ML-DSA data invalid, and no conversion is possible, because the old results are wrong. We found none in the repository. The owner did not name any outside it, and did not state that none exists.
- Taken on 2026-12-31, for now: **decision 6**. `require_pqc` stays off by default, so TLS accepts servers without post-quantum key exchange. This change tests with `require_pqc = true` and leaves the default as it is.
- Taken on 2026-12-31, for now: **decision 11**. Failed crypto checks warn; "Crypto Checks" and "Unit Tests (crypto-vectors)" are not made required checks. See D7.
- Open and not touched: decisions 2, 3, 4, 7, 8, 9. No text may claim CNSA 2.0 support.

The owner's words are quoted in `pqc-cnsa2-migration-v1`, `design.md`, "Owner decisions".

## Known gaps that stay

The first version of this design left the missing official corpus of RSA-PSS as a question to the owner. The implementation task of 2026-12-30 asked for it, so the 788 Wycheproof cases are in this change. SHA-384 and SHA-512 keep their few FIPS vectors until the full set in `pqc-cnsa2-migration-v1`, task 3.4.

## Risks / Trade-offs

- [Our own code hides another error] → Official vectors, two oracles and an independent TLS server.
- [ACVP sample files contain an error or change] → Pinned commit and file hashes; Wycheproof as a second source.
- [Verification needs more stack than the kernel has] → Measured: about 76 KB; the kernel stack has 64 KiB. No kernel path calls it: the kernel images have no ML-DSA symbol. The reduction comes with ML-DSA-87.
- [Vector tests make the test job slow] → All vectors need about 15 seconds in a debug build. The eight SHA-3 cases with 1 to 8 GiB do not fit there; they run in a release build in the CI job "Crypto Checks".

## Migration Plan

Vectors for the correct primitives come first, then SHA-3, ML-KEM and ML-DSA. Each step leaves the tests green: vectors of a function are switched on in the same commit that corrects it. No old data is converted. Rollback is a revert.

## Sources

- FIPS 203: https://csrc.nist.gov/pubs/fips/203/final and FIPS 204: https://csrc.nist.gov/pubs/fips/204/final
- FIPS 204 list of potential corrections, 2026-07-31: https://csrc.nist.gov/files/pubs/fips/204/final/docs/fips-204-potential-updates.xlsx
- ACVP vectors (free to copy with NIST's notice kept): https://github.com/usnistgov/ACVP-Server
