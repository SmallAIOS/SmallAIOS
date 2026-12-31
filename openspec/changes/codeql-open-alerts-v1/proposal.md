# Proposal

## Why

CodeQL reports three open alerts on `develop`: a test that prints a configuration value (204) and the public start values of SHA-384 and SHA-512 (197, 198). The written policy demands inline `lgtm` comments, which CodeQL does not read for Rust, and forbids dismissals, which is what the project has done in practice 30 times. A check for real leaks also shows that several types which hold passwords, hashes or keys would print them in full through their derived `Debug`.

## What Changes

- Configuration diagnostics name the kind of an unexpected value, not its content (closes alert 204 in code).
- Types that hold passwords, password hashes, TOTP secrets, session tokens, traffic keys or private keys, or that carry them in a request, response or kernel command line, print a redacted `Debug`, with a test for each.
- The SHA-2 start values are recomputed from their FIPS 180-4 definition in a unit test.
- The suppression policy changes to what works: fix the code first, then the test-vector convention, then a dismissal on GitHub after the owner's explicit go, recorded in the repository.
- `lgtm` comments and the CodeQL query filter that never took effect are removed; their reasons stay as plain comments.
- `docs/code-quality.md`, which the specs demand but which does not exist, is written, together with the record of dismissals.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `codeql-suppression-policy`: inline suppression is removed; recorded dismissals and redacted diagnostics are added.
- `documentation`: the triage guide describes the new policy.

## Impact

- Code: `mgmt`, `auth`, `kernel` (auth), `net` (QUIC), `container`, `security`, `audit-export`. Only `Debug` text and two error texts change; no API or wire format does.
- Comments only: `fs` and test-vector files.
- `.github/codeql/codeql-config.yml` loses one filter without effect.
- Alerts 197 and 198 were dismissed on GitHub under the owner's account on 2026-12-31, while this change was in work and not by it. The record holds the facts; the owner still has to confirm that this was his go.
