# Tasks

## 1. Diagnostics without secrets

- [x] 1.1 Make the configuration test that raised alert 204 name the kind of the value, and stop the audit-export `auth_mode` error from echoing its input; verify with the `mgmt` and `container` tests
- [x] 1.2 Redact `Debug` of the shadow records, the recovery boot argument and the recovery outcome in `auth` and `kernel`; verify with a test per type that the secret is absent from the text
- [x] 1.3 Redact `Debug` of the authenticated admin request in `mgmt`; verify with a test that the token is absent
- [x] 1.4 Redact `Debug` of the QUIC packet keys, key schedule, handshake context, session ticket and reset tokens in `net`; verify with tests
- [x] 1.5 Redact `Debug` of the image signing key and of HTTP request headers and body in `container`, and of header values in `audit-export`; verify with tests
- [x] 1.6 Redact `Debug` of the SHA-256 and SHA-512 hash states in `security`; verify with tests

## 2. Policy that works

- [x] 2.1 Recompute the SHA-256, SHA-384 and SHA-512 start values in a unit test with integer arithmetic; verify that it passes and that it fails for a changed constant
- [x] 2.2 Replace the `lgtm` markers by plain comments and remove the query filter without effect; verify by search that only markers named in the record remain, and that the fingerprints of all dismissed alerts in the latest analysis are unchanged
- [x] 2.3 Write `docs/code-quality.md` and `docs/codeql-dismissals.md` with the entries for 197 and 198 and link the guide from `README.md`; verify the entries against the alert data on GitHub

## 3. Integration checks

- [x] 3.1 Run the format check, clippy and the tests of the changed crates; verify that all pass
- [x] 3.2 Run `openspec validate codeql-open-alerts-v1 --strict`; verify that it passes

## 4. Review findings

- [x] 4.1 Rename the loop variable in the shadow record test that CodeQL would take for a secret; verify by search that no new assertion message names such a variable
- [x] 4.2 Redact `Debug` of the admin response and of strings in `JsonValue` in `mgmt`; verify with tests
- [x] 4.3 Redact `Debug` of the connection ID generator state, the address validation token and the CRYPTO frame bytes in `net`, and of the kernel command line and the HTTP query string in `container`; verify with tests
- [x] 4.4 Allow the reason `used in tests`, state in the record that the owner's go for 197 and 198 is unconfirmed, and say that the Code Quality view does not cover Rust; verify by reading the documents against the spec
- [x] 4.5 Repeat the format check, clippy, the tests of the changed crates, the default test group and the strict validation; verify that all pass

## Workflow follow-up

- The owner confirms that the dismissals of 197 and 198 were intended; then note it in the record.
- After the merge, confirm on GitHub that alert 204 is closed and that no dismissed alert came back.
