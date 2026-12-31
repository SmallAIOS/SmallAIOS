# Spec Delta

## REMOVED Requirements

### Requirement: Inline Suppression Convention for One-Off False Positives

**Reason**: CodeQL has no suppression query for Rust, so `// lgtm[...]` comments have no effect. Alerts 197 and 198 were raised directly below such comments.

**Migration**: Keep the explanation as a plain comment without the marker. Handle the alert as described in "Order of Alert Handling" and "Recorded Dismissal of False Positives".

## ADDED Requirements

### Requirement: Order of Alert Handling

A CodeQL alert SHALL be handled by the first of these steps that applies:

1. Change the code, if the alert is right or if a small change makes the code clearer or safer.
2. Move known-answer test data into a test-vector module.
3. Dismiss the alert on GitHub and record the dismissal.

#### Scenario: Alert on test code that prints a value

- **WHEN** an alert reports that a test prints a configuration value
- **THEN** the message SHALL be changed so that it does not print the value
- **AND** the alert SHALL NOT be dismissed

### Requirement: No Suppression Without Effect

`lgtm[...]` and `codeql[...]` comments and query filters that name source paths SHALL NOT be used, because they have no effect on Rust analysis. A query SHALL NOT be switched off for the whole repository in order to silence single alerts.

#### Scenario: Source is searched for markers without effect

- **WHEN** the Rust sources are searched for `lgtm[` and `codeql[`
- **THEN** only markers that the dismissal record names as part of a dismissed alert's fingerprint SHALL be found

#### Scenario: Configuration contains only effective filters

- **WHEN** a reviewer reads the CodeQL configuration
- **THEN** no query filter SHALL contain source paths

### Requirement: Recorded Dismissal of False Positives

An alert SHALL be dismissed only when it is a false positive, such as a public constant of a standard, or when it reports a made-up value in test code, and only after the repository owner has explicitly allowed the dismissal of that alert. The dismissal SHALL give the reason `false positive`, or `used in tests` for a value in test code, and a comment that points to the standard or to the code that proves the claim.

#### Scenario: Public constant of a standard

- **WHEN** CodeQL reports a constant that a standard publishes
- **THEN** an entry with the state "waiting for the owner's go" SHALL be added to the record
- **AND** the alert SHALL stay open until the owner allows the dismissal

#### Scenario: Made-up password in a unit test

- **WHEN** CodeQL reports a literal password in a unit test, and neither a code change nor a test-vector module fits
- **THEN** the dismissal SHALL give the reason `used in tests`

#### Scenario: Dismissed alert comes back

- **WHEN** an edit makes a dismissed alert appear under a new number
- **THEN** it SHALL be handled as a new alert, starting with the first step
- **AND** a new dismissal SHALL need a new go from the owner

### Requirement: Reviewable Record of Dismissals

`docs/codeql-dismissals.md` SHALL hold one entry per such alert with its number, file, constant or value, standard, reason, and state. An entry SHALL exist, with the exact dismissal comment, before the owner is asked. Constants that can be derived from a definition SHALL be recomputed by a test.

#### Scenario: Owner allows the dismissal

- **WHEN** the owner has allowed the dismissal and it has been made
- **THEN** the entry SHALL state that the alert is dismissed, by whom and when

#### Scenario: Reviewer checks a derived constant

- **WHEN** a reviewer doubts the start values of SHA-384 or SHA-512
- **THEN** a unit test SHALL recompute them with integer arithmetic from the square roots of the primes that FIPS 180-4 names

### Requirement: Diagnostics Without Secrets

Diagnostic output of the system SHALL NOT contain passwords, password hashes, TOTP secrets, session or reset tokens, traffic keys, private keys, or the state of a hash over such data. A diagnostic about an unexpected configuration value SHALL name the kind of the value, not its content.

#### Scenario: Diagnostic text of a record with secrets

- **WHEN** a record that holds a secret is formatted for diagnostics
- **THEN** the text SHALL NOT contain the secret
- **AND** it SHALL show that the field was redacted

#### Scenario: Configuration value of the wrong kind

- **WHEN** a configuration value has an unexpected kind
- **THEN** the message SHALL name the kind, such as `password_classes`
- **AND** it SHALL NOT contain the value

## MODIFIED Requirements

### Requirement: Suppression Policy Documentation

A document at `docs/code-quality.md` SHALL describe (a) the difference between GitHub Code Scanning alerts and the Code Quality view, (b) the suppression policy (code fix, test-vector module convention, recorded dismissal), and (c) a "before you suppress, ask…" checklist for contributors. The repository's contributor-facing guide SHALL link to this document.

#### Scenario: Documentation exists and is linked

- **WHEN** a contributor reads the project's contributor-facing guide
- **THEN** they SHALL find a link to `docs/code-quality.md`
- **AND** `docs/code-quality.md` SHALL contain sections covering: Code Scanning vs Code Quality, suppression policy, KAT-vector module convention, when to fix vs suppress

#### Scenario: Policy enables consistent triage

- **WHEN** a contributor encounters a CodeQL false positive
- **THEN** they SHALL be able to follow `docs/code-quality.md` to decide between fixing, extracting to a test-vector module, asking for a recorded dismissal, or escalating
