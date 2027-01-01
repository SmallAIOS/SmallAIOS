# Crypto Validation Strategy

**Status:** Active policy (decision record, 2026-07; renewed 2026-12-30)
**Spec:** `openspec/specs/crypto-validation-policy/`

SmallAIOS implements all cryptography as clean-room `#![no_std]` Rust in
the Layer-0 `security` crate. This document records the policy that makes
that defensible, the decision **not** to adopt a validated C crypto
library (wolfSSL/wolfCrypt was the concrete candidate evaluated in
2026-07), and the conditions under which that decision gets revisited.

## Policy

1. **Official-corpus replay.** Every cryptographic primitive in
   `security/` replays an official public test corpus — Wycheproof/C2SP,
   NIST CAVP/ACVP, or the defining RFC/FIPS test vectors — inside the
   crate's standard `cargo test` run. The corpus is checked into the
   repository, every vector executes (no sampling), and a failing vector
   identifies itself (test-case id or index). A change proposal that adds
   a primitive must name its corpus before implementation starts.
   The weekly Miri run is separate from this: it skips the tests that are
   too slow for its interpreter, from minutes to hours (full corpus
   replays, one-megabyte hashes, some post-quantum round trips), each marked `#[cfg_attr(miri, ignore = "…")]` with the reason.
   Those tests still run in full in every ordinary `cargo test`.
2. **No C/C++ crypto libraries.** wolfSSL/wolfCrypt, OpenSSL, BoringSSL,
   mbedTLS, libsodium, and their binding crates are banned workspace-wide,
   at every layer. This is enforced mechanically: `deny.toml` carries
   `[bans]` entries for the known binding crates, so the Supply Chain
   Security CI gate fails any PR that introduces one. The list also names newer bindings such as
   `aws-lc-rs`. It is a
   tripwire, not an exhaustive definition — the rule covers any C/C++
   cryptographic implementation, and review covers names the list misses.
3. **The FIPS question stays answered.** The trade study below is the
   standing answer to "should we just use a validated library?" — new
   discussion should start from it, not from scratch.

## Why not wolfSSL/wolfCrypt (or any validated C library)

Evaluated 2026-07 against wolfCrypt specifically (open source,
FIPS 140-3 certified, DO-178C DAL A kits sold). Four reasons, in
decreasing order of weight:

1. **Memory safety by construction.** SmallAIOS is a single-address-space
   unikernel whose core premise is a memory-safe kernel attack surface.
   Statically linking a C crypto library reintroduces exactly the defect
   class the architecture exists to exclude — in the most
   security-critical code — and inflates the `cargo-geiger` unsafe
   surface CI tracks.
2. **Licensing.** wolfSSL/wolfCrypt is dual-licensed GPL-or-commercial.
   Statically linked into the Apache-2.0 unikernel image, GPL terms
   extend to the shipped binary; the escape is a paid commercial license.
   The `cargo-deny` license gate rejects GPL in the dependency tree.
3. **FIPS validation does not transfer.** A FIPS 140-3 certificate
   attaches to the certified module build on its tested operational
   environments. Compiling wolfCrypt into a custom bare-metal unikernel
   is outside that boundary; the validation claim evaporates without a
   paid operational-environment addition or private-label validation.
   The main benefit of adopting C crypto would not actually be obtained.
4. **DO-178C evidence economics.** The project strategy is MC/DC
   coverage on our own Rust. For verify-only primitives with official
   vector oracles (e.g. 484 Wycheproof cases for ECDSA-P256), producing
   our own evidence is tractable — and cheaper than qualifying a
   third-party C library into a DAL A context.

The compensating control is Policy 1: our primitives are exercised by
the same public corpora the validated libraries are tested against.

## What we may say about it

- "ML-KEM-768 and ML-DSA-65 pass the official ACVP and Wycheproof vectors" is true
  and may be used, with the parameter set named.
- "FIPS validated", "FIPS certified" and "CAVP validated" are **false**: no
  laboratory has tested this code. The ACVP vectors are NIST's public sample files.
- "Supports CNSA 2.0" is **false**: it asks for ML-KEM-1024 and ML-DSA-87.
- "Constant-time" is not proven. See the gaps below.

## Corpus inventory

Audited 2026-12-30. All tests run in `cargo test -p smallaios-security`, which is
part of the required CI check "Unit Tests". The tests in `crypto::kat` read files
in `security/testdata/crypto/`; `NOTICE.md` there has source, version and licence, and
`MANIFEST.txt` the hash and the number of cases. `tools/crypto-vectors/` makes the
files again from the originals. Each of these tests also asserts how many cases it
ran, and a failure names the case.

| Primitive | Source | Corpus | Vectors | Test |
|---|---|---|---|---|
| SHA-1 | `src/sha1.rs` | FIPS 180-4, RFC 3174 | 3 | `sha1::tests::*_kat*` |
| SHA-256, SHA-384, SHA-512 | `src/sha2.rs` | FIPS 180-4 | 3 each, **gap** | `sha2::tests::*kat*` |
| SHA-3-256 | `src/crypto/sha3.rs` | NIST ACVP | 156 | `kat::hashes` |
| SHA-3-512 | `src/crypto/sha3.rs` | NIST ACVP | 91 | `kat::hashes` |
| SHAKE128 | `src/crypto/sha3.rs` | NIST ACVP | 956 | `kat::hashes` |
| SHAKE256 | `src/crypto/sha3.rs` | NIST ACVP | 893 | `kat::hashes` |
| HMAC-SHA-1 | `src/hmac_sha1.rs` | RFC 2202 | 7 | `rfc2202_*` |
| HMAC-SHA-256, HMAC-SHA-384 | `src/hmac_sha2.rs` | RFC 4231 | 5 | `rfc4231_*` |
| HKDF-SHA-256 | `src/hkdf.rs` | RFC 5869 | 1, **gap** | `rfc5869_tc1_sha256` |
| HKDF-SHA-384 | `src/hkdf.rs` | none official | 0, **gap** | `rfc5869_tc1_inputs_sha384` |
| TOTP | `src/totp.rs` | RFC 6238, RFC 4226 | 1 table | `rfc6238_*` |
| BLAKE2b | `src/crypto/blake2b.rs` | RFC 7693 | 1 | `rfc7693_*` |
| Argon2id | `src/argon2id.rs` | RFC 9106 | 1 | `rfc9106_*` |
| ChaCha20, Poly1305, ChaCha20-Poly1305 | `src/crypto/{chacha20,poly1305,chacha20_poly1305}.rs` | RFC 8439 | 2, 1, 1, **gap** | `*8439*` |
| AES-256-GCM | `src/crypto/aes_gcm.rs` | FIPS 197, SP 800-38D | 2, **gap** | `aes256_*nist*` |
| Ed25519 | `src/crypto/ed25519.rs` | RFC 8032, Wycheproof | 5 + 210 | `kat::curve25519` |
| X25519 | `src/crypto/x25519.rs` | RFC 7748, Wycheproof | 2 + 518 | `rfc7748_*`, `kat::curve25519` |
| ECDSA P-256 | `src/crypto/ecdsa_p256.rs` | Wycheproof | 484 | `ecdsa_p256::tests` |
| RSA-PSS | `src/crypto/rsa_pss.rs` | Wycheproof | 788 | `kat::rsa_pss` |
| ML-KEM-768 | `src/crypto/ml_kem.rs` | NIST ACVP, Wycheproof | 167 + 555 | `kat::ml_kem` |
| ML-DSA-65 | `src/crypto/ml_dsa.rs` | NIST ACVP, Wycheproof | 445 + 390 | `kat::ml_dsa` |

The eight SHA-3 cases with messages of 1 to 8 GiB are too slow for a debug build.
They run in the CI job "Crypto Checks" and with `just crypto-large-vectors`.

RSA-PSS also has 40 cases made with LibreSSL (`rsa_pss_test_vectors.rs`). They
cover more key sizes and hashes, but are not an official corpus.

**Vectors that our interface cannot express.** The tests count them:

| Primitive | Cases | Reason |
|---|---|---|
| SHA-3, SHAKE | 3862 | The message is not a whole number of bytes |
| ML-KEM-768 | 20 | The seed does not have 64 bytes; our function takes an array of 64 |
| ML-DSA-65 | 3 | The seed does not have 32 bytes; our function takes an array of 32 |
| RSA-PSS | 147 | Other hash, other hash in MGF1, or other salt length |

The ML-DSA-65 count includes 105 HashML-DSA cases and 132 cases that state only the
digest `mu`. We offer neither interface; these cases run against the internal
functions, because they test the signing loop best.

### Checks beyond vectors

| Check | How | In CI |
|---|---|---|
| Other implementations: ML-KEM and ML-DSA against libcrux and RustCrypto; Ed25519, X25519, ECDSA P-256 and RSA-PSS against dalek and RustCrypto | `just crypto-oracles` (`fuzz/oracles`, never linked into a product) | "Crypto Checks", new inputs in each run |
| TLS 1.3 with `X25519MLKEM768` against the server of the Go library | `just tls-interop` | "Crypto Checks" |
| The same against OpenSSL 3.5.5 | By hand, see `tls-client/tests/pqc_interop.rs` | No |
| No division in the machine code of ML-KEM and ML-DSA for x86-64, AArch64 and RISC-V | `just crypto-division-check` | "Crypto Checks" |

"Crypto Checks" and "Unit Tests (crypto-vectors)" are not required checks, so their
failure does not stop a merge today. "Crypto Checks" stays that way: `ci.yml` names it
as not gated. "Unit Tests (crypto-vectors)" belongs to the test matrix, which "Change
Gates" needs, so it will stop a merge once "Change Gates" is a required check. A vector that **fails** does stop it, because "Unit
Tests" runs all of them. A vector test that somebody **deletes** may not: the floor
of "Unit Tests" is below the number of tests, and only the group `crypto-vectors`
checks the exact number.

### Peak stack in release builds

Bytes on 2026-12-31, from `just crypto-stack-use`:

| Operation | x86-64 | AArch64 | RISC-V |
|---|---|---|---|
| ML-DSA-65 verify | 76,064 | 76,208 | 76,256 |
| ML-DSA-65 sign | 161,216 | 161,328 | 161,472 |
| ML-DSA-65 key generation | 82,928 | 83,056 | 83,104 |
| ML-KEM-768 decapsulate | 21,360 | 21,496 | 21,624 |
| ML-KEM-768 encapsulate | 17,376 | 17,496 | 17,656 |
| ML-KEM-768 key generation | 18,512 | 18,672 | 18,768 |

The kernel stack has 65,536 bytes. **No kernel path may call ML-DSA-65**, and
none does today: the kernel images contain no ML-DSA code. The reduction is
planned with ML-DSA-87 in `pqc-cnsa2-migration-v1`.

### The failure found in 2026-12

Until 2026-12-30 ML-KEM-768 and ML-DSA-65 gave a wrong result for **every** NIST
vector for key generation, encapsulation and signing, and refused every valid NIST
signature. They worked only with themselves.

- **What was wrong.** The polynomial arithmetic was right. Wrong were hashing,
  sampling and encoding: SHAKE256 in place of SHAKE128 for the matrix, the order
  of its indices, missing parameter bytes in the seeds, SHA-3-256 in place of
  SHA-3-512, a challenge of 32 bytes in place of 48, and unpacked data in the
  hash of the commitment. Checks of malformed keys were missing.
- **Why nobody saw it.** The only tests were round trips. Both sides had the same
  error, so they agreed. This policy asked for official vectors from the start,
  but these two primitives were older and were listed as a gap.
- **What changed.** `pqc-fips-conformance-v1` repaired both, added the vectors to
  the required CI check, and added a check against other implementations.
- **Consequence.** Every ML-KEM-768 or ML-DSA-65 key, ciphertext and signature
  made before is invalid and cannot be converted. A search found none in the
  repository, and no program made one.

### Own code or a library?

The failure was a reason to ask again. The owner decided on 2026-12-30: the code
stays our own, in Rust, without C. Rust libraries such as libcrux and RustCrypto
serve only as a comparison in tests. The comparison of the candidates is in
`openspec/changes/pqc-cnsa2-migration-v1/design.md`, decision D1.

### Known gaps

- **Few vectors:** SHA-256, SHA-384, SHA-512, HKDF, AES-256-GCM and
  ChaCha20-Poly1305 have only the examples of their standards, and HKDF-SHA-384
  has no official one. `pqc-cnsa2-migration-v1` plans the full set for SHA-384 and
  SHA-512; no change plans the others yet.
- **Timing:** only the divisions are checked. `barrett_reduce`, the norm checks and
  other branches of ML-KEM and ML-DSA are not audited for constant time. Planned in
  `pqc-cnsa2-migration-v1`.
- **Deviations from FIPS 203 and FIPS 204:** ML-KEM and ML-DSA never erase secret
  intermediate values, which FIPS 203 §3.3 and FIPS 204 §3.6.3 require. Their public
  functions take the random input (`d`, `z`, `m`, the seed, `rnd`) from the caller,
  which §6 of both standards keeps for tests; the caller has to use the CSPRNG.
  Erasing is planned in `pqc-cnsa2-migration-v1`.
- **Erasing of secrets** in the other primitives is not complete either.
- **Ed25519** accepts public keys of small and mixed order, as RFC 8032 allows. The
  tests pin this behaviour.
- **Parameter sets** of CNSA 2.0 are missing (`pqc-cnsa2-migration-v1`).

QUIC in `net/src/quic/` does not use these primitives. It has no cryptography
and returns an error. [crypto-inventory.md](crypto-inventory.md) lists where
each primitive is used.

## If FIPS or Common Criteria becomes a hard requirement

Enumerated options, in preference order at time of writing:

1. **Contractual acceptance of corpus-tested clean-room crypto.** Many
   procurement contexts accept CAVP-style vector evidence plus process
   artifacts (this repo's coverage gates, audit trail, formal models)
   without a CMVP certificate. Try this first.
2. **Commercial wolfCrypt FIPS as a feature-gated, container-mode-only
   backend.** Confines the C dependency to the musl/std container build
   (never the bare-metal kernel), with the commercial license fee and an
   operational-environment listing for the container environment. The
   `deny.toml` ban would be relaxed via a scoped exception reviewed in
   the same PR.
3. **CMVP-validate SmallAIOS's own modules.** Strongest outcome, highest
   cost (lab engagement, multi-year timeline); only justified by a
   product commitment that demands it.

## Revisit triggers

Reopen this decision (via a new OpenSpec change referencing this
document) when any of the following occurs:

- A deployment contract requires FIPS 140-3 validated cryptography and
  option 1 above is rejected by the certifying authority.
- A certification authority rejects official-corpus vector evidence for
  a DAL A / Common Criteria target.
- A required primitive is judged too complex to clean-room safely
  (candidate example: a full TLS server stack with session tickets and
  0-RTT, or pairing-based cryptography).

## History

- 2026-12-30: ML-KEM-768 and ML-DSA-65 repaired after they failed every official
  vector; decision for our own Rust code renewed (`pqc-fips-conformance-v1`).
- 2026-07: Policy recorded; wolfSSL/wolfCrypt evaluated and declined
  (`crypto-validation-strategy-v1`). Prompted by the ECDSA-P256
  primitive decision in `security-ecdsa-p256-v1`.
