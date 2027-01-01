# Design

## Context

Motivation is in `proposal.md`. The facts below shape the plan. They were measured on `develop` b5405c4 on 2026-12-30, before the phases 0A and 0B, which now have their own changes.

| Finding | Consequence for the plan |
|---|---|
| Our ML-KEM-768 and ML-DSA-65 fail all ACVP vectors for key generation, encapsulation and signing, and refuse all valid NIST signatures. Ten corrections in a trial copy made all vectors with a computed result pass. Polynomial arithmetic is right; hashing, sampling and encoding are wrong. The trial copy still accepts malformed keys: all 20 ACVP cases, 114 Wycheproof ML-KEM cases and 2 Wycheproof ML-DSA private keys. | Repair, not rewrite, and not a reason to adopt a library |
| Our round-trip tests never saw it, because both sides used the same code | Vectors and an independent peer must block merges |
| The last 16 bytes of an ML-DSA signature are not checked | Fixed by the 48-byte challenge hash; needs its own test |
| `onnx-rt/src/model_verify.rs` returns `Verified` for any file with the trailer | Refuse first, implement later |
| `seed_from_hardware` returns success with an all-zero seed when no source works | Must return an error before anyone wires it to the kernel |
| No kernel, model, update, policy or release signature is active anywhere | Formats can change now without migration |
| Ed25519, X25519, SHA3-256 and SHAKE256 are correct on every vector run | Only their vectors are missing |
| ML-KEM divides secret values by 3329; our size-optimised build emits real divide instructions | Known attack pattern (KyberSlash); fixed while the file is open |

### What binds the project

**Today, as far as we can tell, nothing does.** This is our reading, not legal advice.

| Rule | Applies to | Would reach us when |
|---|---|---|
| CNSA 2.0, CNSSP 15 | US National Security Systems and what is bought for them | A defence customer; this includes equipment that is part of a weapon system |
| FIPS 140-3 | US federal agencies | An agency or its contractor protects information with our code |
| Executive Order 14412 | Federal agencies; contractors only through a FAR rule we could not find | The rule is final and covers us or our customer |
| NIST transition dates | Federal use; good practice for everyone else | Same |
| Aviation security (DO-326A/356A, EASA CS 25.1319) | Aircraft approval | No post-quantum rule found in a short search; that is not proof there is none |

**What a customer would ask for**

- **Defence:** ML-KEM-1024, ML-DSA-87, AES-256, SHA-384 or SHA-512, TLS 1.3 only, validated modules or a protection-profile evaluation, and signing keys in a level 3 hardware module.
- **Civil aviation:** no named algorithm, but a security risk assessment, evidence for the chosen algorithms, signed software loads, and a way to replace algorithms during a 15 to 30 year service life.

### Official dates (outside facts, not our schedule)

| Date | Event | Source |
|---|---|---|
| 2026-12-30 | P-256, Ed25519 and other curves below 384 bits are deprecated | NIST |
| 2027-01-01 | New National Security System purchases should be CNSA 2.0 compliant | Secondary sources |
| after 2027-12-31 | Those curves are disallowed for new signatures and new keys. Key exchange may still use them as one part of an approved hybrid; there is no such exception for signatures. Checking old signatures stays allowed as "legacy use" | NIST |
| after 2028-12-31 | RSA, P-384 and larger are deprecated | NIST |
| after 2032-12-31 | Quantum-vulnerable public-key algorithms planned to be disallowed | NIST |

**Legacy use here** means old immudb state signatures (ECDSA-P256) and archived evidence made before the end of 2027. New immudb state signatures after that date are not covered.

NIST accepts all parameter sets of ML-KEM and ML-DSA and recommends 768 and 65 as defaults. CNSA 2.0 accepts only 1024 and 87.

**Limit of this evidence:** nsa.gov refuses automated readers. The NSA advisory of 2026-12-02 and the CNSA 2.0 FAQ were seen only through secondary sources. Someone has to read both before a `cnsa2` claim is made (owner decision 8). The CNSA TLS profile draft by NSA authors was read directly.

### The six steps of the NSA advisory

The table follows two secondary summaries that agree with each other. Decision 8 replaces them with the original.

| Step | Where in this plan |
|---|---|
| 1. Inventory cryptography | Phase 0A, first task; CI check in Phase 1 |
| 2. TLS 1.3 with post-quantum settings | The client already allows only TLS 1.3; Phases 0B and 3 |
| 3. Post-quantum certificate authorities and roots of trust | Phase 2 for our own keys; the hardware root is `boot-root-of-trust-v1` |
| 4. Replace certificates, re-sign software and firmware | Phase 2; ML-DSA certificates in Phase 3 |
| 5. Update products to use post-quantum algorithms | Phases 0B to 3 |
| 6. Triage what cannot be upgraded, detect weak use | "Not covered" below; recorded classical fallback in Phase 3 |

Our order differs: repairing the algorithms comes before everything that uses them.

## Goals / Non-Goals

**Goals**

- Every security claim is either true or withdrawn.
- One implementation per algorithm family, generic over the parameter set.
- One signed format, one verifier, one place that decides which algorithms are acceptable.
- A change of algorithm later means a new identifier and a new key, not a new format.

**Non-Goals**

- A FIPS 140-3 certificate, certificate status checks (CRL, OCSP), HashML-DSA (CNSA drafts forbid it), SLH-DSA (not in CNSA 2.0), P-384 arithmetic, a TLS server.
- Protection against physical attacks other than timing.
- Moving the internal audit hash chain, boot record and corruption checks away from SHA3-256. They are not signatures and SHA3-256 is fine for NIST. This stays a gap under CNSA 2.0.

## Decisions

### D1. Keep our own Rust code; use others as oracles

**Decided by the owner on 2026-12-30:** own code in Rust, no C and so no wolfCrypt. Rust libraries such as libcrux or RustCrypto are test oracles only and are never linked into the product.

| Option | For | Against |
|---|---|---|
| **Own code, repaired (chosen)** | Errors are known and small; no new dependency; fits the DO-178C evidence plan | No independent assurance yet, and our last claim was wrong |
| libcrux as implementation | Rust, partly proven | Calls itself pre-release; four ML-DSA advisories in 2026, one in verification; the ARM vector code is not proven |
| RustCrypto as implementation | Rust, wide use | Says it was never independently audited; two 2026 advisories |
| wolfCrypt | Commercial support, DO-178C kits | C; GPL or paid licence; 2026 flaws in exactly these algorithms (signature checks, ciphertext comparison); its listed certificates show no ML-KEM or ML-DSA, so we would not get validated post-quantum code |

No option is clearly safer today. libcrux and RustCrypto become oracles in the separate `fuzz` workspace, where they cannot reach a product build. Their published flaws become negative tests for us.

**Reopen this decision if** a contract requires a validated module, an outside review finds a flaw we cannot fix locally, or libcrux publishes a stable release whose proofs cover the code we would run.

### D2. ML-DSA-87 for all signed artifacts, ML-KEM-768 hybrid for TLS

- **Signatures** live 15 to 30 years, so they use the level that both NIST and CNSA 2.0 accept. ML-DSA-87 is our choice, not NIST's: NIST recommends ML-DSA-65 as the default. The cost is small: a 4627-byte signature instead of 3309, and a 2592-byte key instead of 1952.
- **TLS** must talk to today's servers. X25519MLKEM768 is the recommended group in RFC 10024. The `cnsa2` profile switches to ML-KEM-1024 alone.
- **Stack:** the kernel has 64 KiB. The arrays in today's ML-DSA-65 verification add up to about 70 KiB, and the same structure for ML-DSA-87 to about 110 KiB (counted from source, not measured). Verification therefore generates the matrix one entry at a time; the limit is 24 KiB.
- ML-DSA-65 stays available for TLS certificates and short-lived tokens.

Alternative: ML-DSA-65 now and 87 later. Rejected, because it means a second key ceremony and format test for no benefit.

### D3. LMS is the way out if ML-DSA fails; XMSS is only reserved

All root keys and everyday signatures use ML-DSA-87. If that algorithm breaks, a device can no longer trust the update that would bring a new one. A second, hash-based algorithm must therefore be in the device before the first deployment. This matters for a service life of 15 to 30 years.

- **Phase 2 adds an LMS verifier** (SP 800-208, tested with RFC 8554 and ACVP vectors) and embeds two LMS public keys. The verifier keeps no state. We plan the SHA-256/192 parameters, which secondary sources report as NSA's recommendation.
- **LMS is used only in an emergency.** An emergency key manifest needs two root signatures *and* one LMS signature. A broken ML-DSA is not enough to forge it, and neither is a stolen LMS key.
- After such a manifest, artifacts need LMS signatures from the role keys it names, and ML-DSA alone is refused. The first such artifact would be a kernel with a new algorithm.
- The emergency manifest has its own signed name and version counter, so forged ordinary manifests cannot block it.
- **The danger of LMS lies with the signer:** using a one-time key twice breaks the scheme. The private key is created and used only in a hardware module that tracks its state. It is never exported, copied or restored from backup. The second LMS key, in another module, covers a loss.
- **Limit:** this does not save a device that an attacker with a broken ML-DSA reaches first.

If the owner declines this (decision 3), the verifier and both keys are dropped, and the risk becomes: *if ML-DSA-87 fails, every device must be re-installed by hand.*

LMS for everyday signatures and an XMSS verifier wait for a customer who asks for them, or for the day SmallAIOS itself becomes an unchangeable first boot stage.

### D4. One envelope, one signed statement

```
signed bytes: "SmallAIOS signed statement" | format version
              purpose | name | architecture | board | hash id
              payload length | payload digest | security version | file list (optional)
signatures:   count | { algorithm id | key id | length | bytes } ...
```

- The signature covers all signed bytes with ordinary ("pure") ML-DSA and an empty context. The fixed text separates our signatures from other uses of a key, and the format version cannot be changed afterwards. An empty context keeps the format usable with hardware modules and the CNSA profiles.
- **Purposes:** `kernel-image`, `filesystem-image`, `delta`, `model`, `policy`, `key-manifest`, `release`. A model signature can never pass as a kernel signature.
- **Identity:** the verifier compares name, architecture and board with what it asked for. A signed model A cannot stand in for model B, and an x86 image cannot pass as an Orin image.
- **The verifier decides which algorithm it accepts, never the file.** It takes the algorithm from the trusted key's entry; a different one in the envelope is an error. So are unknown identifiers, duplicate entries, wrong lengths and trailing bytes.
- The digest is SHA-384, which the `security` crate already has. Per-block hashes in squashfs images change to SHA-384 as well. Speed is measured in Phase 1; if it is too slow, the hash identifier allows another choice before anything ships.
- Model directories with several files use the file list, so weights, configuration and tokenizer are all covered.
- The parser lives in `security` (layer 0) and is used by `kernel`, `fs` and `onnx-rt`.

### D5. Offline root keys, role keys, signatures made elsewhere

- **Three root public keys** are built into the kernel. Every key manifest needs the signatures of two of them. One stolen root key therefore achieves nothing, and one lost root key can be replaced. A root key signs only key manifests.
- We chose two signatures for *every* manifest, not only for changes of root keys. Otherwise a thief of one root key could still appoint his own role keys and sign a kernel with them.
- The key manifest lists role keys (image, model, policy, release), their purposes, revoked keys, and a version that may only rise.
- `xtask` writes the statement to a file and later inserts a signature that was made elsewhere. The signer can be a hardware module or another implementation, which is also a permanent interoperability test.
- Development keys are marked as such, and release builds refuse them.
- **Losing two root keys means re-installing every device.** The keys are therefore kept in different places.
- **Every update carries the newest key manifest**, which is checked and stored first. An attacker can still withhold all updates; the status shows the age of the manifest so that this can be noticed.
- **After a revocation the fallback image may be refused too.** The runbook has it signed again with the new key, which does not change the image itself.
- **A device key is not a production key.** It is created on the device, signs only audit checkpoints, and is registered with the off-box verifier.
- Each artifact name has its own minimum version. For models an operator or a signed policy raises it, so a new model can be tried and taken back.
- **Rollback protection is only as strong as the storage of the version counter.** Ordinary flash stops mistakes, not an attacker who can write to it. Protected storage comes from `boot-root-of-trust-v1` or `op-tee-bridge-v1`.

### D6. What the kernel check can and cannot do

A kernel that checks itself proves nothing against someone who replaced the kernel. The useful checks are those made by code that is already trusted: the running system checks the next image, delta, model and policy before using them. Phase 2 delivers these. The first link of the chain belongs to `boot-root-of-trust-v1`.

**The Orin's first link is better than we assumed.** NVIDIA's guide for Jetson Linux r39.2.1 lists XMSS, a post-quantum scheme, next to RSA-3K, P-256 and P-521 for our own fused key on Orin. The r36.4.3 guide does not list it. That chain ends at NVIDIA's UEFI; from there UEFI Secure Boot takes over with classical keys. We have not tested any of this, and burning fuses cannot be undone, so no task here touches them.

### D7. TLS client

- **HelloRetryRequest comes first.** Today the client sends one key share and refuses a retry. If that share is hybrid, a classical-only server asks for X25519 and the connection fails. The default can change only after the client handles one retry. Sending both shares at once was the alternative; it avoids a round trip but still fails with servers that ask for a retry for other reasons.
- The first offer is X25519MLKEM768; X25519 remains as a fallback and its use is recorded in the audit log. `require_pqc = true` refuses the fallback.
- `tls.profile = "cnsa2"` allows ML-KEM-1024, AES-256-GCM with SHA-384, and ML-DSA-87 certificates, and nothing else. The CNSA draft (section 11) also relies on certificate status, which our client does not check. Until it does, we call the profile "CNSA 2.0 algorithms only".
- SecP384r1MLKEM1024 needs P-384 arithmetic. It waits for a customer who needs it.
- The TLS code points for pure ML-KEM and for ML-DSA are still in the RFC Editor queue. They are compared with the IANA registry before release.
- **One gap is not ours to close:** immudb signs its state with ECDSA-P256. Our own signed checkpoints are the long-term evidence.

### D8. Entropy

**Generator.** FIPS 203 and 204 require an approved generator, with 256-bit strength for ML-KEM-1024 and ML-DSA-87. Ours is a home-made SHAKE256 stream, which is not on NIST's list. It is replaced by HMAC_DRBG with SHA-512 (SP 800-90A), seeded with at least 384 bits. The entropy sources themselves stay without a NIST validation, and we say so.

**Sources.** A seed comes from at least one working source, or the generator stays unusable. A source that returns constant or repeated words counts as failed. Sources: RDSEED/RDRAND with a CPUID check, RNDR with its status flag, RISC-V `seed`, virtio-rng, the UEFI random protocol (read before ExitBootServices), and the operating system in container mode. Available sources are mixed so that a bad one cannot weaken the others.

**Containers come first.** The x86-64 container already runs TLS and today uses only RDRAND, or zeros if that fails. It switches to the operating system's source in Phase 0A.

**Virtual machines.** The host controls virtio-rng and could copy a running machine. Two copies of one snapshot would create the same keys. We reseed on the VM generation signal where it exists; elsewhere we mix in fresh data before every key generation. A hostile host remains out of scope, because it can read the memory anyway.

The Orin's processor probably has no RNDR. Whether its UEFI offers the random protocol needs a check on the board. If it does not, the choice is a Tegra driver or OP-TEE. This holds back on-device key generation and TLS on the bare-metal Orin only; signing happens elsewhere and verification needs no randomness.

## Phases, done-criteria and dependencies

| Phase | Done when | Blocked by | Blocks |
|---|---|---|---|
| **0A** Stop false assurance | No code path reports success for a check it did not make; the inventory exists; the listed claims are corrected; the container seeds from its operating system. *Change: `security-honest-refusal-v1`* | – | Every claim |
| **0B** Repair | All ACVP and Wycheproof vectors for ML-KEM-768, ML-DSA-65, Ed25519, X25519, SHAKE and SHA-3 that our interface can express pass in the required Unit Tests job, including bad-key cases; a handshake with an independent TLS server succeeds. *Change: `pqc-fips-conformance-v1`* | – | 1, 2, 3, 5 |
| **1** Agility and levels | The same for ML-KEM-1024, ML-DSA-87, SHA-384/512; CI finds uses missing from the inventory; ML-DSA-87 verification needs at most 24 KiB of stack | 0B | 2, 3 (`cnsa2`) |
| **2** Signatures | Altered, wrongly signed, revoked, wrong-purpose, wrong-name, wrong-board and older artifacts are refused for each artifact type; one stolen root key and one stolen LMS key achieve nothing; an emergency change to LMS works; a ceremony was rehearsed from the runbook; a release candidate is signed and checked | 1; decisions 2, 3, 5, 9 | Any deployment; `remote-update-v1`; phase 4 of `boot-root-of-trust-v1` |
| **3** TLS | Default and `cnsa2` handshakes succeed with an independent server, a classical-only server works through a retry, and each forbidden choice is refused | 0B; 1 for `cnsa2` | – |
| **4** Entropy, side channels | Each supported target boots with a real seed or refuses; no secret-dependent division, branch or table lookup in the listed functions of the linked images | 0A; 0B for shared files; board access for the Orin | On-device keys, bare-metal TLS |
| **5** Evidence | Proofs run in CI and the review package is complete | 0B, 1; most useful after 4 | A customer claim |

0A and 0B can start at once and in parallel. Phase 4 can run beside 1 to 3. **If time is short, 0A, 0B and 2 come first.**

The order differs from the first idea in one point: the secret division in ML-KEM moves to 0B, because the same lines are being changed anyway.

## Owner decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | Own code, a Rust library, or wolfCrypt? | **Taken on 2026-12-30:** own code in Rust, no C; libcrux and RustCrypto as test oracles only |
| 2 | Aim for NIST only, or be ready for defence customers? | Ready for both: ML-DSA-87 for all signatures, `cnsa2` as a TLS option |
| 3 | What if ML-DSA itself breaks? | One ML-DSA-87 signature per artifact for everyday use, plus an LMS verifier and two LMS keys for emergencies only. This needs hardware modules that support LMS. Without it, such a break means re-installing every device by hand |
| 4 | Where do production keys live, and who holds them? | Hardware modules that support ML-DSA-87 and LMS, at least two people, two sites. YubiHSM 2, named in `boot-root-of-trust-v1`, reportedly has neither ML-DSA nor LMS |
| 5 | May all old keys, signatures and formats be dropped without conversion? | **Taken on 2026-12-31** for ML-KEM and ML-DSA keys and signatures: no conversion and no compatibility path; data made with the old code is invalid. Not answered for the other formats that Phase 2 replaces; there the recommendation stays: yes, if you confirm that nothing signed is in use anywhere |
| 6 | Should TLS refuse servers without post-quantum support by default? | **Taken on 2026-12-31, for now:** no. `require_pqc` stays off, and peers without post-quantum key exchange are accepted. The plan stays: prefer hybrid, record the fallback. Review before the end of 2027, when NIST's permission for classical curves alone ends |
| 7 | Pay for an outside cryptography review? | Yes, after Phase 4 and before the first customer claim |
| 8 | Who reads the NSA advisory and the CNSA 2.0 FAQ in a browser? | You or someone you name, before Phase 1 fixes the `cnsa2` profile |
| 9 | How many root keys must sign a key manifest? | Two of three, always. The cost is that every key change needs two key holders |
| 10 | Split this change before work starts? | **First step done on 2026-12-30:** 0A and 0B are separate changes. The split of the later phases is still open |
| 11 | Make "Crypto Checks" and "Unit Tests (crypto-vectors)" required status checks? | **Taken on 2026-12-31, for now:** no. Failed crypto checks warn. How a failed vector is shown as a warning is task 3.8 |

Decisions 2, 3, 4, 7, 8 and 9 are open, and so is the part of decision 5 about the other formats of Phase 2. Decision 8 comes before Phase 1, decisions 2, 3, 9 and the rest of 5 before Phase 2. Decision 4 blocks production signing only. The specs and tasks here follow the recommendations; a different answer to 2, 3 or 9 means updating them first.

**Answers of 2026-12-31.** The owner answered three questions in one message: "we want to warn ont ehfailed cryptos. yues accept non-post quantum now. and again this is alpha software so we are fixing things on teh algorims." We read it as follows.

- **Decision 11, failed crypto checks warn.** "Crypto Checks" and "Unit Tests (crypto-vectors)" are not made required status checks for now. This does not yet make a failed vector a warning. The group `default` in `ci/test-matrix.toml` contains `smallaios-security` without a filter, so the required check "Unit Tests" runs the same vector tests, and a failed vector stops a merge there. The required checks "Unit Tests (formal-gate)" and "Unit Tests (verified-boot)" also run all tests of `smallaios-security`, and "Code Coverage" runs them under `cargo-llvm-cov`. "Change Gates" needs every group of the test matrix, so it also fails on "Unit Tests (crypto-vectors)"; that stops no merge today, and will once "Change Gates" is a required check (owner task 1.10 of `release-v0-3-0-readiness-v1`). Only the other steps of "Crypto Checks" warn today: origin of the vectors, the large SHA-3 vectors, the division check, the comparison with other libraries and the TLS test. Task 3.8 decides how a failed vector is shown as a warning without hiding it. Until then nothing changes in CI.
- **Decision 6, TLS accepts classical peers for now.** `require_pqc` stays off by default. The specs here already say so; nothing changes in them.
- **Decision 5, no conversion for ML-KEM and ML-DSA.** This is alpha software and the algorithms are being corrected. Keys and signatures made with the old ML-KEM and ML-DSA code are invalid, and there is no conversion and no compatibility path. The owner did not name any such data outside the repository. The answer does not say that none exists. The search in `pqc-fips-conformance-v1` found none inside the repository. The answer speaks of algorithms; it does not name the `SAIOBOOT`, squashfs-footer, delta, overlay and model formats that Phase 2 replaces, so that part of decision 5 stays open.

**Split** (decision 10). 0A and 0B became two changes instead of one, because they do not depend on each other. The names below for the later phases are proposals.

| Change | Content | State |
|---|---|---|
| `security-honest-refusal-v1` | Phase 0A | Exists |
| `pqc-fips-conformance-v1` | Phase 0B | Exists |
| `signed-artifacts-v1` | Phases 1 and 2 | Proposed |
| `tls-pqc-profile-v1` | Phase 3 | Proposed |
| `entropy-and-constant-time-v1` | Phases 4 and 5 | Proposed |

**Where the first tasks went.** Each new task also names its old number.

| Old task | New place |
|---|---|
| 1.1 to 1.5 and 1.7 | `security-honest-refusal-v1` |
| 1.6, vectors and oracles | `pqc-fips-conformance-v1`, 4.4 |
| 1.6, signature format and level | 4.14 here, because it depends on decisions 2 and 3 |
| 2.1 to 2.13 | `pqc-fips-conformance-v1` |

## Validation routes

1. **NIST demo server:** free, gives a second check of our output, no certificate.
2. **Algorithm certificate (CAVP):** needs an accredited laboratory.
3. **Module certificate (CMVP, FIPS 140-3):** needs route 2, a laboratory, and a fixed module boundary. Only with a contract that pays for it.
4. **Common Criteria / NIAP:** only for a defence customer.

Until route 2, the allowed wording is "implements FIPS 203/204 and passes the NIST ACVP sample vectors; the entropy sources are not validated". Until HMAC_DRBG is in place (Phase 4), it adds "except the random generator". Never "FIPS validated" or "CNSA compliant".

## Not covered

- **NVIDIA's firmware**, including the signed GPU loader. It is closed, we cannot re-sign it, and its schemes should be assumed quantum-vulnerable. It stays a trusted part of the Orin.
- **UEFI Secure Boot.** Its keys are classical in the firmware we have looked at.
- **The first boot link** on any platform, and protected counter storage.
- **The container's HTTP server**, which is plain HTTP. Post-quantum protection for it needs a TLS proxy in front, or the server in `zenoh-telemetry-transport-v1`.
- **Hardware AES.** The existing requirement in `pqc-crypto` stays open; Phase 4 only makes the software version constant-time.
- **immudb signatures, TOTP (HMAC-SHA1), CAN and avionics buses.**
- **Power, electromagnetic and fault attacks.**

## Risks / Trade-offs

- [Our own code hides another error] → Official vectors, two oracles, an independent TLS peer, and the outside review.
- [ACVP sample files contain an error or change] → Pinned commit and file hashes; Wycheproof as a second source.
- [Larger keys and signatures exceed kernel stack or size limits] → Stack measured for ML-DSA-65 in 0B; limit of 24 KiB for ML-DSA-87 and image size checked in Phase 1 before any format is fixed.
- [SHA-384 slows model loading and block reads] → Measured in Phase 1; the hash identifier allows a change.
- [ML-DSA-87 fails] → The emergency key manifest with LMS allows a switch (D3). If the owner declines LMS: every device must be re-installed by hand.
- [Wrong LMS state at the signer] → Hardware module only, no backup, second key in another module.
- [Root key stolen] → Two of three signatures; the thief of one key can do nothing.
- [Refusing unfinished security code breaks a demo] → Development builds can still switch security off, but the state is visible and never reported as verified.
- [Two changes edit the same boot files] → Phase 2 owns the format; `boot-root-of-trust-v1` consumes it (task 4.14).
- [CNSA details from secondary sources are wrong] → Decision 8 before the `cnsa2` profile is fixed.

## Migration Plan

- One pull request per task group or smaller. Each leaves `develop` working.
- 0B changes keys and signatures; 2 changes formats. Neither converts old data. Test images and fixtures are generated again.
- Rollback is a revert of the pull request until the first production signature exists. From then on, formats only grow by new identifiers.

## Sources

- NIST timeline: https://csrc.nist.gov/projects/crypto-transitions/timelines
- Joint statement of 2026-12-30: https://www.nist.gov/news-events/news/2026/12/usg-follow-joint-statement-post-quantum-cryptography
- Six steps, secondary: https://pqchandbook.com/news/2026/nsa-immediate-actions/ and https://isoclive.substack.com/p/nsa-post-quantum
- FIPS 204 list of potential corrections, 2026-07-31 (signing-loop limit 821; the published text says 814): https://csrc.nist.gov/files/pubs/fips/204/final/docs/fips-204-potential-updates.xlsx
- FIPS 203: https://csrc.nist.gov/pubs/fips/203/final and FIPS 204: https://csrc.nist.gov/pubs/fips/204/final
- SP 800-208, LMS and XMSS (no key export): https://csrc.nist.gov/pubs/sp/800/208/final
- NSA advisory of 2026-12-02 (not read): https://media.defense.gov/2026/Dec/01/2004039413/-1/-1/0/CSA_Immediate_Actions_Push_Toward_PQC.PDF
- CNSA 2.0 TLS profile (draft): https://www.ietf.org/archive/id/draft-becker-cnsa2-tls-profile-07.txt
- ML-DSA-87 for firmware, quoted second-hand: https://quantumsecuritydefence.com/cnsa-2/
- RFC 10024, hybrid key exchange: https://www.rfc-editor.org/rfc/rfc10024.txt
- Orin key types: https://docs.nvidia.com/jetson/archives/r39.2.1/DeveloperGuide/SD/Security/SecureBoot/SignAndFlash.html
- ACVP vectors (free to copy with NIST's notice kept): https://github.com/usnistgov/ACVP-Server
- Hardware module support (secondary): https://guptadeepak.com/post-quantum-vendor-support-tracker/
