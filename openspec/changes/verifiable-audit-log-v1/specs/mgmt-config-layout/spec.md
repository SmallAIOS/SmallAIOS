## ADDED Requirements

### Requirement: `/data/audit_export/` directory

In a container built with `audit-export`, the audit-export management runtime SHALL ensure `/data/audit_export/` exists with mode 0700, owned by the running process's user, when the management console starts and when normal startup finds `enabled = true`. This is separate from the first-boot `/data/` tree. Normal startup with a missing or disabled configuration SHALL NOT create the directory.

#### Scenario: Directory created when the console first starts
- **WHEN** the management console starts and `/data/audit_export/` does not exist
- **THEN** `/data/audit_export/` SHALL be created with mode 0700
- **AND** one audit record `audit_export_directory_initialized` SHALL be appended

#### Scenario: Disabled startup creates nothing
- **WHEN** normal startup finds `immudb.toml` missing or `enabled = false`
- **THEN** `/data/audit_export/` SHALL NOT be created

#### Scenario: Directory not created without capability
- **WHEN** `audit-export` is not compiled in
- **THEN** `/data/audit_export/` SHALL NOT be created
- **AND** the absence SHALL not block boot

### Requirement: Per-file permission table — audit-export entries

The per-file permission declaration table SHALL include entries for the audit-export files:

| File | Mode | Owner |
|------|:----:|:-----:|
| `/data/audit_export/immudb.toml` | 0640 | kernel |
| `/data/audit_export/immudb.token` | 0600 | kernel |
| `/data/audit_export/last_state.bin` | 0600 | kernel |
| `/data/audit_export/last_state.bin.tmp` | 0600 | kernel |

The loader SHALL refuse to read any of these files whose mode is laxer than declared, identically to the existing per-file permission enforcement rule.

#### Scenario: Token mode 0644 rejected
- **WHEN** `/data/audit_export/immudb.token` exists with mode 0644 (declared 0600)
- **THEN** the loader SHALL refuse to read the file
- **AND** the exporter SHALL refuse to start

#### Scenario: TOML mode 0600 (stricter than declared) accepted
- **WHEN** `/data/audit_export/immudb.toml` exists with mode 0600 (declared 0640)
- **THEN** the loader SHALL accept the file per the stricter-than-declared rule

### Requirement: Token contents never enter audit records

No management command SHALL accept, print, write or record the contents of `/data/audit_export/immudb.token`, and `audit-export status` SHALL NOT read the file. Only the exporter's keyfile loader SHALL read it. An operator replaces that file directly, and the replacement itself SHALL NOT append an audit record. A `config_write` record for `exporter.token_path` contains the old and new path strings, never file contents.

#### Scenario: Token rotation leaves no token in the audit log
- **WHEN** an operator replaces `/data/audit_export/immudb.token`
- **THEN** no audit record SHALL contain the old or new token
- **AND** no `config_write` record SHALL be appended for the replacement

#### Scenario: Status does not read the token
- **WHEN** any role runs `audit-export status`
- **THEN** the token file SHALL NOT be read
