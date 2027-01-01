# Inventory of Cryptographic Uses

This list names every place in the source code that uses cryptography or
needs random numbers for security. It was made on 2026-12-30 from a search of
all Rust files, and repeated on 2026-12-31 for the GPU code of the Orin; tests, `bench/` and `fuzz/` are left out. The spec is `crypto-algorithm-policy`. When you add, move or
remove a use, change this file in the same pull request. A CI check for this is
planned in `pqc-cnsa2-migration-v1`.

## How to read it

**State**

| Word | Meaning |
|---|---|
| Works | Runs in a program today. The text says in which one |
| Library only | Code and tests exist, but no program calls them. They protect nothing today |
| Refused | The function exists and always returns an error, because the real part is missing |

"With `audit-export`" means a container built with that Cargo feature. It is off
by default. **The container without it runs no cryptography**: it serves plain
HTTP and does not check models.

**Protection period** says how long the protection has to hold. The periods are
proposals; nobody has decided them yet.

| Value | Meaning |
|---|---|
| Moment | Only while the check runs. A later attack does not harm an old check |
| Session | While a connection or login exists |
| Years | Recorded data or a signature must still be safe years later |

**Quantum computers.** The column "Public key" marks uses that rest on
public-key cryptography, the kind that a large quantum computer breaks.
"Classical" means that nothing else protects the use. Hashes, AES-256 and
password hashes are not affected in this way and are marked "–".

## 1. Uses in the outbound TLS client (`tls-client`)

The container uses this client for the audit export, with `audit-export`.

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| T1 | `handshake/driver.rs` | X25519 | Key agreement; the default | Works with `audit-export` | Years (recorded traffic holds audit records and the access token) | **Classical** |
| T2 | `handshake/driver.rs` | X25519 with ML-KEM-768 | Key agreement with `require_pqc = true` | Works with `audit-export` when switched on; tested against the Go library and OpenSSL 3.5 | Years | Hybrid |
| T3 | `cert/verify.rs` | Ed25519, ECDSA P-256 with SHA-256, RSA-PSS with SHA-256 | Signatures in the certificate chain | Works with `audit-export` | Moment | **Classical** |
| T4 | `handshake/certificate_msg.rs` | The same three | The server proves that it owns its certificate | Works with `audit-export` | Moment | **Classical** |
| T5 | `handshake/key_schedule.rs`, `handshake/finished.rs` | HKDF, HMAC, SHA-256, SHA-384 | Session keys, transcript, Finished message | Works with `audit-export` | As T1 | – |
| T6 | `record.rs` | AES-256-GCM, ChaCha20-Poly1305 | Encryption of the records | Works with `audit-export` | Years | – |
| T7 | `trust.rs` | SHA-256 | Fingerprint of a trusted root certificate | Works with `audit-export` | Moment | – |
| T8 | `std_io/mod.rs` | SHAKE256 generator, seeded by the operating system | Client random, key shares | Works with `audit-export` | As T1 | – |
| T9 | `harness.rs` | X25519, ML-KEM-768, Ed25519 | Test server, feature `test-harness` | Tests only | None | Not a product use |

## 2. Audit export and container

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| A1 | `audit-export/src/immudb/signed_state.rs` | ECDSA P-256 with SHA-256, pinned key | The immudb server signs its state | Works with `audit-export` | Years (evidence) | **Classical** |
| A2 | `audit-export/src/immudb/{verify,consistency,consistency_tree,verified_write}.rs` | SHA-256 trees | Proof that a record is in the log and the log only grew | Works with `audit-export` | Years | – |
| A3 | `container/src/audit_export_runtime/envelope.rs` | SHA-3-256, SHA-256 | Check a record before export; give both hashes to the server | Works with `audit-export` | Years | – |
| A4 | `container/src/audit_export_runtime/session.rs` | SHA-256 | Fingerprints of the server certificate and the immudb key | Works with `audit-export` | Moment | – |
| A5 | `container/src/audit_export_runtime/` with `audit-export/src/config.rs` | Access token in a file with mode 0600 | Log in to immudb, inside TLS | Works with `audit-export` | Until it is replaced | – |
| A6 | `container/src/audit_export_runtime/host_identity.rs` | `/dev/urandom` | Host identity. Not a secret | Works with `audit-export` | None | – |
| A7 | `mgmt/src/audit/chain.rs` | SHA-3-256 | Hash chain over the audit records. It has no key: who can write the file can compute a new chain | Works with `audit-export` | Years | – |
| A8 | `container/src/management_console/mod.rs` | Argon2id, salt from `/dev/urandom` | Passwords of the local console | Works with `audit-export` | Years (stored hashes) | – |
| A9 | `container/src/deploy.rs` | None | Signatures over images | Refused | Years | Planned: ML-DSA, `pqc-cnsa2-migration-v1` |
| A10 | `container/src/config.rs`, `enable_tls` | None | TLS for incoming connections | Refused | Years | See N1 |

## 3. Kernel, login and management

No kernel image starts this code today.

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| K1 | `kernel/src/boot_integrity.rs` | SHA-3-256, Ed25519 | Check of the kernel image (`SAIOBOOT`), measurement log | Library only | Years (devices in the field) | **Classical** |
| K2 | `kernel/src/state.rs`, `kernel/src/syscall/system.rs` | SHAKE256 generator | `sys_random`. Nobody seeds it, so it returns an error | Library only | Years | – |
| K3 | `kernel/src/syscall/auth.rs`, `auth/src/{shadow,tier,console_login,recovery}.rs` | Argon2id | Passwords | Library only (the types in `auth` are also used by A8) | Years | – |
| K4 | `kernel/src/syscall/auth.rs`; settings in `mgmt/src/{config,validate}.rs` | TOTP with HMAC-SHA-1 | Second factor | Library only | Moment; the shared secret for years | – |
| K5 | `kernel/src/syscall/model.rs` | SHA-3-256 | Hash of an uploaded model in the audit record | Library only | Years | – |
| K6 | `mgmt/src/surface_zenoh/token.rs` | Random token from the caller's generator | Access to the management surface | Library only | Session | – |
| K7 | `mgmt/src/surface_zenoh/token.rs`, feature `mgmt-token-ed25519-legacy` | Ed25519 | Signed token, old form | Library only, off by default | Session | **Classical** |
| K8 | `mgmt/src/surface_zenoh/token.rs`, feature `mgmt-token-mldsa` | ML-DSA-65 | Signed token | Library only, off by default | Session | Post-quantum (see P1) |
| K9 | `mgmt/src/audit/checkpoint.rs` | None | Signed checkpoints of the audit log | Refused | Years | Planned: ML-DSA, `pqc-cnsa2-migration-v1` |
| K10 | `posix/src/{time,vfs}.rs` | None | `getrandom` and `/dev/urandom` for programs | Refused | Years | – |
| K11 | `auth/src/presence/` | None | Proof that a person is at the device | Refused: always "not present" | Moment | – |

## 4. Storage and models

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| F1 | `fs/src/squashfs/{mod,manifest}.rs` | SHA-3-256, ML-DSA-65 | Signed manifest of the system image | Library only | Years | Post-quantum (see P1) |
| F2 | `fs/src/delta.rs` | SHA-3-256, ML-DSA-65 | Signed update package | Library only | Years | Post-quantum (see P1) |
| F3 | `fs/src/overlay/integrity.rs` | SHA-3-256, ML-DSA-65 | Models in the overlay file system. No program calls the check; with `overlay.require_signed` the overlay writer therefore refuses every model | Library only | Years | Post-quantum (see P1) |
| F4 | `fs/src/overlay/{conflict,conflict_scan,kernel_adapter,reserved,write}.rs` | SHA-3-256 | Compare and record file contents | Library only | Moment | – |
| F5 | `fs/src/boot_config/mod.rs` | SHA-3-256 without key | Find a damaged boot record. No protection from an attacker | Library only | None | – |
| F6 | `kernel/src/model_files.rs`, `arch/aarch64/src/{model,uefi_files}.rs` | SHA-256 without key | Compare each file of a model with the list `SHA256SUMS` that lies beside it. Finds damage. No protection from an attacker: whoever can change a file can change the list | Works in the Orin image with the feature `model-files` or `llm` | None | – |
| F7 | `arch/nvidia/src/tegra234/firmware.rs` with the list `scripts/orin-gpu-firmware.list`, `arch/aarch64/src/{gpu_prepare,uefi_files}.rs` | SHA-256; the expected values are compiled into the kernel | Load only the known versions of NVIDIA's GPU firmware from the stick. Somebody who can change a file is stopped; somebody who can replace the kernel is not, because no kernel image is checked at boot (K1) | Works in the Orin image with the feature `orin-gpu` | Moment | – |
| F8 | `arch/nvidia/src/tegra234/image.rs`, `arch/aarch64/src/gpu_kernels.rs` | SHA-256 without key | Compare our compiled GPU kernels with the manifest that lies beside them. Finds damage. No protection from an attacker: whoever can change the kernels can change the manifest | Works in the Orin image with the feature `orin-gpu` | None | – |
| M1 | `onnx-rt/src/model_verify.rs` | SHA-3-256; no signature | Signature trailer of a model: such a model is refused, one without it is "not verified". The hash functions have no caller | Refused (the signature part) | Years | Planned: ML-DSA, `pqc-cnsa2-migration-v1` |
| M2 | `security/src/crypto/verify.rs` | SHA-3-256 with ML-DSA-65, or with Ed25519 and ML-DSA-65 | Signature over a model | Library only; no loader calls it | Years | Post-quantum or hybrid (see P1) |

## 5. Network, messages and bus

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| N1 | `ipc/src/tls.rs` | None | TLS for the IPC listener | Refused | Years | X25519 with ML-KEM-768 planned in the spec `ipc-messaging` |
| N2 | `net/src/quic/` | None | QUIC and HTTP/3 | Refused | Years | X25519 with ML-KEM-768 (`0x11EC`) is the only post-quantum group the code names |
| N3 | `bus/src/dds/security.rs` | None | DDS security | Refused | Years | Not decided |
| N4 | `net/src/dhcp.rs` | None: the MAC address | DHCP transaction ids | Library only, **guessable** | Session | – |
| N5 | `net/src/tcp/seq.rs` | SHA-3-256 over a secret, the two ends and the time (RFC 6528); the secret comes from the SHAKE256 generator | TCP initial sequence numbers. Without a seeded generator there is no TCP | Library only | Session | – |

## 6. Library parts of the `security` crate without a caller

| Id | Location | Algorithm | Purpose | State | Period | Public key |
|---|---|---|---|---|---|---|
| S1 | `security/src/crypto/hybrid.rs` | X25519 with ML-KEM-768, Ed25519 with ML-DSA-65 | Own hybrid forms, used only by M2 | Library only; removal is planned in `pqc-cnsa2-migration-v1` | – | Hybrid |
| S2 | `security/src/policy.rs` | None | Signed policy file | Refused | Years | Planned: ML-DSA, `pqc-cnsa2-migration-v1` |
| S3 | `security/src/audit/{integrity,batch_signing,ipc_export}.rs` | SHA-3-256; no signature | Chain and signature of audit batches | Library only; the signature is refused | Years | As K9 |
| S4 | `security/src/supply_chain/attestation.rs` | None | Signed build record | Refused | Years | Planned: ML-DSA |
| S5 | `security/src/supply_chain/sbom.rs` | SHA-256, SHA-3-256 | Fields for hashes in the parts list. The code computes none | Library only | Years | – |
| S6 | `security/src/crypto/key_manager.rs` | SHA-3-256 self-test | Records about keys, erasing of keys | Library only | Session | – |

The algorithms themselves are in `security/src/crypto/`, `sha1.rs`, `sha2.rs`,
`hmac_sha1.rs`, `hmac_sha2.rs`, `hkdf.rs`, `argon2id.rs` (with BLAKE2b) and
`totp.rs`. [crypto-validation.md](crypto-validation.md) lists the test vectors of
each one.

**P1.** ML-DSA-65 follows FIPS 204 since 2026-12-30 and passes the official
vectors. Every key and signature made before that is invalid; no program has made
one. ML-DSA-65 is below CNSA 2.0 and needs more stack than the kernel has.

## Uses that depend only on classical public-key cryptography

| Id | Replacement, or why it stays |
|---|---|
| T1 | X25519 with ML-KEM-768 becomes the first offer (`pqc-cnsa2-migration-v1`, phase 3). X25519 alone stays as a recorded fallback for servers that know nothing else |
| T3, T4 | ML-DSA certificates are accepted in addition (phase 3). The classical ones stay as long as servers use them |
| A1 | Stays: the immudb server decides the algorithm. Our own signed checkpoints (K9) are meant to become the long-term evidence |
| K1 | A new boot format with ML-DSA replaces `SAIOBOOT` (phase 2) |
| K7 | Off by default. K6 and K8 replace it. No change plans its removal yet |

## Not cryptography

- Checksums that find damage and stop no attacker: CRC-32 and CRC-32C in
  `arch/aarch64/src/uefi.rs`, `fs/src/gpt/`, `fs/src/f2fs/`,
  `fs/src/flash/littlefs/` and `fs/src/squashfs/decompress/xz.rs`.
- The random choice of the next word in `onnx-rt/src/llm/sampling.rs`. Its seed
  is known on purpose.
- SHA-256 in scripts and tools that run on a development machine or in CI. They
  check downloaded files (`tools/ci/fetch-plantuml.sh`, `tools/llm-fixtures/`,
  `tools/crypto-vectors/convert.py`, `scripts/make-model-dir.py`, which also
  compares with git's SHA-1) or the firmware for the stick
  (`scripts/orin-gpu-firmware.sh`), keep that firmware out of the repository
  (`scripts/check-no-gpu-firmware.sh`), and write the lists that F6 and F8 check
  (`SHA256SUMS` by `scripts/make-model-dir.py`, the manifest of the GPU kernels by
  `scripts/build_gpu_kernels.py`). `tools/brand/` ties pictures to their source.
  `scripts/release_files.py` and `scripts/orin_archive.py` write and check the
  SHA-256 lists of a release.
- The checksum that `arch/nvidia/src/tegra234/acr.rs` computes over the firmware
  image in memory. It is printed and compared with nothing.
- The signatures of NVIDIA's GPU firmware. The boot ROM of the GPU checks them,
  not our code; we only copy them into memory.

## How the list was checked

```bash
# Every file that names an algorithm or a random source
rg -ln "ml_dsa|ml_kem|ed25519|x25519|sha3|sha2|sha256|sha1|aes_gcm|hmac|hkdf|argon2|totp|ecdsa|rsa_pss|csprng|chacha20|urandom|getrandom" --type rust .
# Code that does cryptography, or pretends to, without the security crate
rg -n -i "stub|stand-in|placeholder|in production" --type rust .
```

The search also found code that reported success without a check. It now
refuses; the change `security-honest-refusal-v1` lists the places. Files in `security/src` that
only name algorithms, such as `compliance/` and `supply_chain/clean_room.rs`,
compute nothing and are not listed above.
