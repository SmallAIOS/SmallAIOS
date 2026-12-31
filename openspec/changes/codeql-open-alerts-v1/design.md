# Design

## Context

What was checked on 2026-12-30:

| Mechanism | Works for Rust here? | Evidence |
|---|---|---|
| `// lgtm[...]`, `// codeql[...]` | No | `github/codeql` has an `AlertSuppression.ql` for C/C++, C#, Go, Java, JavaScript and Python, none in `rust/ql/src`. Alerts 197 and 198 stand directly below such comments. |
| `query-filters` with `paths` | No | The documented keys are query metadata (`id`, `tags`, `problem.severity`, ...); source files are not among them. The latest analysis of `develop` still reports `kernel/src/syscall/auth.rs`, which the filter lists. |
| `query-filters` with `id` | Yes, for the whole repository | GitHub documentation. |
| `paths-ignore` | Yes, for Rust with `build-mode: none` | GitHub documentation; the repository uses this mode. It removes the file from every query. |
| Dismissal | Yes, in all branches | GitHub documentation. The API takes `false positive`, `won't fix` or `used in tests` and a comment; the schema gives 280 characters. |

An alert keeps its identity through a hash of the first 100 characters, without spaces and tabs, from the start of its line (`codeql-action`, `src/fingerprints.ts`). An edit inside this window makes a dismissed alert come back under a new number. This is a likely reason why 170 followed 149, as its dismissal comment says.

## Goals / Non-Goals

**Goals:** no secret in `Debug` output; a policy that can be followed; no dismissed alert revived by the comment clean-up.

**Non-Goals:** dismissing any alert; zeroising secrets in memory; the 30 dismissals from before this change (they are listed, not judged again); user data that is no secret in the sense of the spec, namely application data in QUIC stream frames and buffers and the prompts and answers in `ChatRequest` and `ChatResponse`; the fixed start seed of the QUIC connection ID manager, which makes its reset tokens predictable and needs its own change.

## Decisions

- **Hand-written `Debug` per type, no shared helper crate.** The repository already does this for the PQC and TLS key types. Output keeps field names, lengths and presence so that it stays useful. A shared wrapper type would change public fields.
- **`mgmt` `Value` keeps its derived `Debug`.** It holds settings that the audit log records in clear text by design, and no secret. Only the message changes.
- **`mgmt` `JsonValue` hides the text of strings.** It is generic, but it carries decoded passwords and bearer tokens. Object keys, numbers and string lengths stay visible.
- **Configuration errors still name unknown sections and keys.** Without the name nobody can find the mistake. Only values are held back; a secret pasted in the place of a key would be shown, which is accepted.
- **Recompute the constants with integers.** For a prime `p` with `n = floor(sqrt(p))`, the 64 fraction bits are the largest `f` with `2nf + ceil(f^2 / 2^64) <= (p - n^2) * 2^64`. Every term fits in `u128`. Floating point is not exact enough.
- **Record in `docs/codeql-dismissals.md`, policy in `docs/code-quality.md`.** The record is a table that a pull request can review; the owner's go is asked before the API call. Proposed entries come first, then move to "Dismissed".
- **Check fingerprints before and after the comment clean-up.** Any marker inside the window of a dismissed alert stays, and the record names it.

## Risks / Trade-offs

- [Redacted output hides a value someone needs when debugging] → Lengths and presence remain; fields stay readable in code.
- [A future field is added and not redacted] → With `finish_non_exhaustive` omitted fields are visible as such, but nothing forces the author to think. Review and the spec requirement cover this.
- [CodeQL raises new alerts on changed lines] → Only a scan after the push can show this.
