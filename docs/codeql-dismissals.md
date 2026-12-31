# Record of CodeQL Dismissals

Code scanning alerts that are dismissed on GitHub or proposed for dismissal. The
rules are in [code-quality.md](code-quality.md). An alert is dismissed only
after the repository owner has explicitly allowed it.

## Waiting for the owner's go

None.

## Dismissed

| Alert | File | Constant | Standard | Reason | State |
|---|---|---|---|---|---|
| 197 | `security/src/sha2.rs` | `H0_384` | FIPS 180-4 §5.3.4 | False positive: public start value of SHA-384, the same in every implementation. | Dismissed 2026-12-31 by `montge`; owner's go not yet confirmed |
| 198 | `security/src/sha2.rs` | `H0_512` | FIPS 180-4 §5.3.5 | False positive: public start value of SHA-512, the same in every implementation. | Dismissed 2026-12-31 by `montge`; owner's go not yet confirmed |

Both were dismissed under the owner's account while this record was being
written. GitHub does not show who gave the go. The owner still has to confirm
that it was intended.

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
| 169 | `mgmt/src/config.rs` | Test that prints a configuration value, came back as 204 | No |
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
