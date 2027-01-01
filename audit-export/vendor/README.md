# Pinned immudb schema reference

`schema.proto` is the complete, byte-for-byte snapshot of
[`pkg/api/schema/schema.proto`](https://github.com/codenotary/immudb/blob/f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc/pkg/api/schema/schema.proto)
at immudb v1.11.0, commit `f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`.
Its upstream Apache-2.0 license notice is retained unchanged. Do not add local
comments, remove unused messages, or rewrite line endings in the snapshot.

The file is reference data only; it is not compiled and does not add a Go
dependency. SmallAIOS implements the required wire messages independently in
`audit-export/src/immudb/schema.rs`. Imported protobuf definitions are not
needed to compare this snapshot and are not vendored here.

`IMMUDB_SCHEMA_SHA` contains exactly one full lowercase commit SHA with its
human-readable release annotation. `scripts/check-immudb-schema.sh` downloads
the schema from that immutable commit and compares every byte. Unavailable
commits, malformed pins, and any content drift fail the ImmuDB Schema Pin CI
job (in change-gates; not a required status check).
The tag annotation is informational; the full commit identifies the source.

Update the pin and complete snapshot together, review wire changes, regenerate
live proof fixtures, and rerun the audit-export tests and schema check. Keep
local provenance in this README rather than inserting it into upstream bytes.

```sh
bash scripts/check-immudb-schema.sh
python3 scripts/test_check_immudb_schema.py
```

The script's explicit `--upstream-file` option supports deterministic offline
comparison tests; CI uses the network-backed default to verify source content.
