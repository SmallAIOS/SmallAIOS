# Record of CodeQL Dismissals

Code scanning alerts that are dismissed on GitHub or proposed for dismissal. The
rules are in [code-quality.md](code-quality.md). An alert is dismissed only
after the repository owner has explicitly allowed it.

## Waiting for the owner's go

None.

## State after the merge of #303

Read from GitHub on 2026-12-31, after the analysis of `develop` at `6a4bc30`
(task 6.5 of `release-v0-3-0-readiness-v1`). #303 was merged as `25359eb` at
20:10 UTC that day.

- **No alert is open.** `gh api 'repos/SmallAIOS/SmallAIOS/code-scanning/alerts?state=open'`
  returns an empty list.
- **Alert 204 closed by itself.** `rust/cleartext-logging` in
  `mgmt/src/config.rs`: GitHub set it to `fixed` at 20:18 UTC, with the first
  analysis of `develop` after the merge. Nobody dismissed it. It was the return
  of the dismissed alert 169.
- **Alert 249 never reached `develop`.** `rust/hard-coded-cryptographic-value`
  in `net/src/quic/protection.rs`, line 436, bytes of a test. It was reported
  only in the analyses of the pull requests #303 and #305 and is `fixed` in
  both since the test bytes moved. Nobody dismissed it.
- **No dismissed alert returned.** GitHub lists 32 dismissed alerts: 197 and
  198 below, and the 30 of "Dismissed before this record existed". All 32 are
  still `dismissed`, and no new alert reports one of their places under another
  number, as 204 did for 169. The Rust analysis of `develop` at `6a4bc30` has
  nine results, and they are the nine dismissed alerts whose places are still
  reported: 135, 136, 144, 150, 170, 189, 190, 197 and 198.

To repeat the comparison:

```bash
gh api 'repos/SmallAIOS/SmallAIOS/code-scanning/alerts?state=open' --jq 'length'
gh api 'repos/SmallAIOS/SmallAIOS/code-scanning/alerts?state=dismissed&per_page=100' --jq '.[].number'
```

The first must print 0. The second must print the numbers of this file and no
other.

## Dismissed

| Alert | File | Constant | Standard | Reason | State |
|---|---|---|---|---|---|
| 197 | `security/src/sha2.rs` | `H0_384` | FIPS 180-4 §5.3.4 | False positive: public start value of SHA-384, the same in every implementation. | Dismissed 2026-12-31 (UTC), after the owner's explicit go for both |
| 198 | `security/src/sha2.rs` | `H0_512` | FIPS 180-4 §5.3.5 | False positive: public start value of SHA-512, the same in every implementation. | Dismissed 2026-12-31 (UTC), after the owner's explicit go for both |

The owner allowed both dismissals by name before they were made. The constants
were recomputed from their definition first.

Rule of both alerts: `rust/hard-coded-cryptographic-value`. CodeQL takes the
start value of the hash for the initialization vector of a cipher, which must
not be fixed. A hash must start from exactly this value.

**How the constants were checked.** FIPS 180-4 defines them as the first 64 bits
of the fractional parts of the square roots of primes: the 1st to 8th prime for
SHA-512 and the 9th to 16th for SHA-384. The test
`sha2::tests::start_values_follow_from_square_roots_of_primes` recomputes all
sixteen with integer arithmetic. The published test vectors for both hashes also
pass.

Comment on GitHub for 197, reason `false positive`:

```text
Public initial hash value of SHA-384 from FIPS 180-4 section 5.3.4, not a secret. Every implementation must use it. Checked against its definition: square roots of the 9th to 16th prime.
```

Comment on GitHub for 198, reason `false positive`:

```text
Public initial hash value of SHA-512 from FIPS 180-4 section 5.3.5, not a secret. Every implementation must use it. Checked against its definition: square roots of the first 8 primes.
```

## How to dismiss

Add an entry to "Waiting for the owner's go" with the exact comment, at most 280
characters. For a value in test code the reason is `used in tests`. After the owner's go, run this and move the entry:

```bash
gh api -X PATCH repos/SmallAIOS/SmallAIOS/code-scanning/alerts/<number> \
  -f state=dismissed -f dismissed_reason='false positive' \
  -f dismissed_comment='<exact comment>'
```

## Dismissed before this record existed

These 30 alerts were dismissed as `false positive` by the owner's account. They
are listed from GitHub and were not judged again. "Reported" says whether the
analysis of `develop` at commit `b5405c4` still finds the place.

| Alerts | File | Value | Reported |
|---|---|---|---|
| 189, 190 | `tls-client/src/handshake/key_schedule.rs` | Zeroed buffers that HKDF overwrites (RFC 8446 §7.1, §7.3) | Yes |
| 150, 170 | `kernel/src/syscall/auth.rs` | Zeroed salt buffers that the CSPRNG overwrites | Yes |
| 135, 136, 144 | `kernel/src/syscall/auth.rs` | Literal passwords in unit tests | Yes |
| 149 | `kernel/src/syscall/auth.rs` | Zeroed salt buffer, later moved and reported as 170 | No |
| 169 | `mgmt/src/config.rs` | Test that prints a configuration value, came back as 204. 204 closed by itself on 2026-12-31 | No |
| 45, 52, 86–91 | `security/src/argon2id.rs` | Integer parser and base64 alphabet (RFC 4648) | No |
| 19–21, 42–44 | `net/src/quic/protection.rs` | Assignment of keys to fields, no logging | No |
| 27, 28 | `net/src/quic/protection.rs` | See the note below | No |
| 22, 23, 25, 26 | `security/src/crypto/ml_dsa.rs` | Deterministic sampling (FIPS 204) | No |
| 24 | `security/src/crypto/ml_kem.rs` | Deterministic sampling (FIPS 203) | No |

Notes:

- The comment on 27 and 28 speaks of ML-KEM and ML-DSA seeds, but the file is
  the QUIC packet protection. The reason does not fit the file.
- The comments on 135, 136 and 144 speak of production code, but the lines are
  in unit tests. `used in tests` would have been the right reason.
- One `lgtm` comment stays in `generate_new_phc` in
  `kernel/src/syscall/auth.rs`. It has no effect, but its text is part of the
  fingerprint of alert 170. Removing it would bring the alert back.
