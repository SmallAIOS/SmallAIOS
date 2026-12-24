# Live historical linear-advance proofs

This separate corpus contains 47 unmodified protobuf responses from the
pinned immudb v1.11.0 server, commit
`f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`. The running binary reported that
exact commit. None of the original `proof_vectors/` response bytes were changed.

The server loaded the nine files from upstream
[`test/data_long_linear_proof`](https://github.com/codenotary/immudb/tree/f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc/test/data_long_linear_proof)
in a temporary `defaultdb` directory. Downloaded bytes matched the Git blob
IDs listed in `DATASET_GIT_BLOBS.tsv`; `DATASET_SHA256SUMS` records their hashes
before the server opened its writable temporary copy. No historical database
bytes or upstream Go code are included in this repository.

The dataset contains 30 transactions: IDs 1–10 and 21–30 link to the immediately
preceding binary-tree state; IDs 11–20 all link to transaction 10. That gap
produces nonempty linear-advance proofs without constructing proof terms in
the generator.

`current_state_0030.pb` is a signed CurrentState response. The 30
`anchor_tx_*.pb` files are VerifiableTxById responses requested with equal
`tx` and `proveSinceTx` IDs. Each anchor's reconstructed ALH was verified
against its returned ECDSA signature and the retained signing-key pin.
Transaction 30 also matched signed CurrentState. `AUTHENTICATED_STATES.tsv`
records these authenticated endpoint hashes for inspection.

The 16 `advance_*.pb` files are VerifiableTxById responses for the pairs in
`PROOF_CASES.tsv`. Five contain nonempty LinearAdvanceProof messages, with
2–10 terms and 1–9 nested inclusion proofs. Cases include source IDs below
and at/above the target binary-link ID, long linear tails, and identity proofs.
Nested advance inclusion proofs intentionally carry only terms on the wire;
their leaf/width fields are omitted by upstream.

To regenerate, copy the pinned upstream dataset into a fresh temporary
`defaultdb`, verify its source hashes, and start the pinned server with the
temporary TLS and P-256 state-signing keys described in
[`../proof_vectors/README.md`](../proof_vectors/README.md). Expose only a
loopback gRPC port. The capture performs authenticated read-only database RPCs:

```sh
IMMUDB_FIXTURE_MODE=advance \
IMMUDB_FIXTURE_OPENSSL=/path/to/openssl-3 \
cargo run -p smallaios-container --features audit-export \
  --example gen-audit-fixtures -- localhost 43324 /path/to/ca.pem /path/to/output
```

The explicit OpenSSL development backend verifies the CA chain and hostname,
forces TLS 1.3, and negotiates `h2`. Rust performs HTTP/2 framing and protobuf
processing. This does not alter the native TLS client's policy. `SHA256SUMS`
covers all 47 raw response bodies, without gRPC framing or synthesized terms.
