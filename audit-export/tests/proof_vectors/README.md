# Live immudb proof fixtures

These fixtures were captured from immudb v1.11.0, commit
`f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`, using this repository's
Rust `ImmudbClient`, protobuf encoder/decoder, and HTTP/2 transport.
The running binary reported that exact commit. `PROVENANCE.txt` records the
image digest, transport backend, and independently retained signing-key pin;
`SHA256SUMS` covers every response and derived mutation.

The 96 unmodified responses comprise 28 `VerifiableTx` transactions,
28 `VerifiableEntry` inclusion responses, 12 `VerifiableEntry` responses with
dual proofs from transactions 1 through 12 to transaction 28, and 28
`ImmutableState` signed states. Transaction widths cover singleton trees,
odd widths, powers of two and adjacent sizes from 1 through 1,024 entries.
`tx_w*.pb` and all `.bin` files contain protobuf bodies without gRPC framing.

Ten additional state files are derived negative cases: each of the first
five captured states has a `tampered_hash` variant with the first transaction
hash byte flipped and a `tampered_signature` variant with the last signature
byte flipped. Both must return `VerifyError::BadSignature`. They are not
server-produced signatures over those altered values.

Run offline verification:

```sh
cargo test -p smallaios-audit-export --test proof_replay
```

Replay checks fixture integrity, entry roots and accumulator hashes against
authenticated server states, inclusion proofs and corresponding returned
signatures, and rejection of the derived tampered states. Dual-proof replay
checks complete consistency proofs against independently authenticated
endpoints. The separate `advance_vectors/` corpus exercises long linear
tails and nonempty linear-advance proofs; both corpora total 114 dual proofs.
Adversarial mutations check every proof section with exact expected errors.

## Reproduce

Use an isolated, empty `defaultdb` on the pinned server image, with a temporary
P-256 signing key passed through `--signingKey`, and a TLS server certificate
issued by a temporary trusted CA. The leaf needs a localhost SAN, serverAuth
EKU, and named-curve P-256 keys. Bind port 3322 only to a chosen loopback port;
disable the web, PostgreSQL, and metrics listeners. The generator uses the
fixture server's default `immudb` login and refuses a nonempty database.

```sh
cargo run -p smallaios-container --features audit-export \
  --example gen-audit-fixtures -- localhost 43322 /path/to/ca.pem /path/to/output
```

The default uses the repository's native TLS client. It offers and requires
ALPN `h2` and answers immudb's optional TLS CertificateRequest with an empty
Certificate, loading no client key and asserting no client identity, so it can
regenerate these captures directly. The committed vectors were not regenerated
that way: they keep their original provenance (`PROVENANCE.txt`), an explicitly
selected development oracle that supplied TLS:

```sh
IMMUDB_FIXTURE_OPENSSL=/path/to/openssl-3 \
cargo run -p smallaios-container --features audit-export \
  --example gen-audit-fixtures -- localhost 43322 /path/to/ca.pem /path/to/output
```

That backend forces TLS 1.3, offers ALPN `h2`, and verifies the CA chain and
hostname with fatal verification errors. The Rust client still performs all
gRPC requests and protobuf processing. No plaintext transport, Go client, or
copied upstream implementation is used. The temporary private keys and login
token are not fixtures. Timestamps and ECDSA signatures vary between captures;
regenerating therefore replaces both the response files and their manifest.
