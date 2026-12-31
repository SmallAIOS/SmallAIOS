# Code Quality and CodeQL Alerts

How to handle a CodeQL finding in this repository. The normative rules are in
the capability spec `codeql-suppression-policy`
(`openspec/specs/codeql-suppression-policy/spec.md`). Every dismissal is listed
in [codeql-dismissals.md](codeql-dismissals.md).

## Code Scanning Alerts vs Code Quality View

GitHub shows two different things under "Security and quality":

- **Code scanning alerts** come from the workflow `.github/workflows/codeql.yml`
  and are about security. They have a number and a state (open, fixed,
  dismissed). This document is about them. To list the open ones:

  ```bash
  gh api 'repos/SmallAIOS/SmallAIOS/code-scanning/alerts?state=open' \
    --jq '.[] | [.number, .rule.id, .most_recent_instance.location.path] | @tsv'
  ```

- **The Code Quality view** shows findings about maintainability and
  reliability. It has its own settings and findings. Dismissing a code scanning
  alert does not change it. GitHub does not list Rust among the languages it
  covers, so expect no CodeQL findings there for the Rust code.

## Suppression Policy

Use the first step that applies:

1. **Fix the code.** Do this if the alert is right, and also if it is wrong but
   a small change makes the code clearer. Example: a test that prints an
   unexpected value prints its kind (`type_tag()`) instead.
2. **Move test vectors** into a test-vector module (next section).
3. **Ask for a recorded dismissal.** Only for a false positive, such as a public
   constant of a standard, or for a made-up value in test code (reason
   `used in tests`). Add an entry to
   [codeql-dismissals.md](codeql-dismissals.md) with the exact comment and the
   state "waiting for the owner's go". The repository owner decides on each
   alert. After the dismissal, update the state.

If you cannot tell whether an alert is right, treat it as real and ask in the
pull request.

What works for Rust, checked on 2026-12-30:

| Mechanism | Effect |
|---|---|
| `// lgtm[...]` or `// codeql[...]` | None. CodeQL has no `AlertSuppression.ql` for Rust. |
| `query-filters` with `paths:` | None. Filters select queries by their metadata, not source files. |
| `query-filters` with `id:` | Switches the query off for the whole repository. Do not use it to silence single alerts. |
| `paths-ignore` | Removes a file from every query. Only for test-vector modules. |
| Dismissal on GitHub | Closes the alert in all branches. Needs a reason and takes a comment (keep it to 280 characters). |

A dismissed alert is recognised by a hash of its line and the text after it, 100
characters without spaces and tabs. An edit there, even in a comment, brings the
alert back under a new number.

## Test-Vector Module Convention

Known-answer test data lives in a sibling file `<base>_test_vectors.rs`, or in
`test_vectors/<topic>.rs` if there are several topics. The entry `paths-ignore`
in `.github/codeql/codeql-config.yml` excludes these files from every query, so
they must hold data only. Code in them would not be scanned.

## Secrets in Diagnostic Output

Do not derive `Debug` for a type that holds a password, password hash, TOTP
secret, session token, traffic key, private key, or hash state over such data.
Write the implementation by hand, print `<redacted>` for the secret, and add a
test that the secret is absent from the text. The same holds for types that carry such
data in a request, a response or a command line. `assert_eq!` and `panic!` print
`Debug` text too, also in CI logs. In tests, do not put a variable
named like a secret (`secret`, `password`, `token`) into an assertion message:
CodeQL judges by the name and raises an alert.

## Triage Checklist

Before you suppress, ask:

1. Could the value be secret, or could a secret reach this line? If yes, fix it.
2. Would a small code change make the alert go away and the code better? Do it.
3. Is it test data? Move it into a test-vector module.
4. Is it a public constant? Name the standard and section. If the constant can
   be derived from a definition, write a test that recomputes it.
5. Is there an entry in [codeql-dismissals.md](codeql-dismissals.md), and has
   the owner allowed the dismissal? Only then dismiss.
