// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS Security
//!
//! Defense-in-depth security with:
//! - Capability-based access control (no ambient authority)
//! - Post-quantum cryptography. **It does not follow FIPS 203 and FIPS 204
//!   yet**: it fails the NIST vectors and works only with itself (repair:
//!   `pqc-fips-conformance-v1`). It is also below the CNSA 2.0 parameter sets
//!   (ML-KEM-1024, ML-DSA-87):
//!   - ML-KEM-768 (Kyber) for key encapsulation
//!   - ML-DSA-65 (Dilithium) for digital signatures
//!   - Hybrid mode: classical + PQC combined
//! - AES-256-GCM symmetric encryption (portable software)
//! - SHA-3 / SHAKE256 hashing
//! - CSPRNG, seeded by the operating system in a container and by
//!   RDRAND/RNDR on bare metal; without a source it refuses
//! - Primitives for TLS 1.3 (the client is the `smallaios-tls-client` crate)
//! - Model signature format and verification (library only)
//! - Security audit logging
//!
//! What has no complete implementation returns an error, never a success.
//! `docs/crypto-inventory.md` lists every use of cryptography.

#![no_std]

extern crate alloc;

pub mod argon2id;
pub mod audit;
pub mod boundary;
pub mod capability;
pub mod compliance;
pub mod crypto;
#[cfg(feature = "formal-gate")]
pub mod enforcement;
#[cfg(feature = "formal-gate")]
pub mod gate;
#[cfg(not(feature = "formal-gate"))]
pub mod gate_noop;
pub mod hkdf;
pub mod hmac_sha1;
pub mod hmac_sha2;
pub mod incident;
#[cfg(feature = "formal-gate")]
pub mod labels;
#[cfg(feature = "formal-gate")]
pub mod message_types;
pub mod monitoring;
pub mod ot;
#[cfg(feature = "formal-gate")]
pub mod policy;
pub mod sha1;
pub mod sha2;
pub mod supply_chain;
#[cfg(test)]
pub(crate) mod test_util;
pub mod totp;
