# Live codec request and response fixtures

These nine files supplement the original proof corpus without replacing it.
They were captured from a fresh isolated immudb v1.11.0 server at pinned commit
`f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc` using `ImmudbClient` and the Rust
HTTP/2/protobuf stack over explicitly selected, verified OpenSSL TLS 1.3.

Each case has an exact emitted `*_request.pb` VerifiableSetRequest, an
unmodified live `*_response.pb` VerifiableTx, and an unmodified signed
CurrentState response in `*_state.pb`. The request nests SetRequest, KeyValue,
and, when present, KVMetadata. All bytes omit the five-byte gRPC prefix.

| Case | Metadata sent | proveSinceTx |
| --- | --- | --- |
| `plain` | Absent | 0 |
| `empty_metadata` | Explicit empty message | 1 |
| `non_indexable` | `nonIndexable = true` | 2 |

The non-indexable transaction is a codec fixture: the production transaction
verifier deliberately rejects nonempty metadata with `UnsupportedMetadata`.
Its state signature was verified independently; this does not claim support
for its transaction metadata hash encoding.

`SHA256SUMS` covers all nine files. `PROVENANCE.txt` records the signing-key
pin and transport. Login messages, bearer tokens, headers, and private keys
are never saved. Regenerate against a fresh empty default database with
temporary TLS and signing keys as described in the original proof README:

```sh
IMMUDB_FIXTURE_MODE=codec \
IMMUDB_FIXTURE_OPENSSL=/path/to/openssl-3 \
cargo run -p smallaios-container --features audit-export \
  --example gen-audit-fixtures -- localhost 43323 /path/to/ca.pem /path/to/output
```
