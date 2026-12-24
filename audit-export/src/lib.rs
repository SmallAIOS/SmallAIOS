// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![forbid(unsafe_code)]

//! Verifiable audit-log exporter for SmallAIOS.
//!
//! This crate ships SmallAIOS audit records to an external
//! [immudb](https://github.com/codenotary/immudb) instance for
//! tamper-evident off-box archival, **without** running the
//! immudb server binary inside SmallAIOS. The on-box footprint
//! is a clean-room `#![no_std]` immudb client speaking gRPC
//! over HTTP/2 + TLS 1.3.
//!
//! ## Layer
//!
//! `audit-export` sits at **Layer 1**: it depends on `security`
//! (SHA-256, ECDSA-P256). The container integration supplies
//! HTTP/2 + TLS transport and filesystem I/O through traits.
//!
//! ## Scope
//!
//! See `openspec/changes/archive/2026-12-24-verifiable-audit-log-v1/` for the full
//! design. The capability set covers:
//!
//! - **`audit-export-immudb-client`**: clean-room gRPC client.
//! - **`audit-export-pipeline`**: audit-ring tap, batcher, ring buffer.
//! - **`audit-export-config-surface`**: TOML, keyfile, role gate.
//! - **`audit-export-fingerprint-cross-binding`**: dual fingerprint publication.
//!
//! ## Status
//!
//! Implementation is sequenced as `verifiable-audit-log-v1`
//! Phases 1–12 in `tasks.md`. The codecs, client, verifier
//! primitives, complete dual-proof walkers, configuration and pipeline
//! are implemented; production runtime integration remains tracked there.

extern crate alloc;

pub mod config;
pub mod fingerprint;
pub mod handoff;
pub mod immudb;
pub mod pipeline;
pub mod verbs;

/// Crate-level version string, derived from the workspace.
///
/// Surfaces as the `User-Agent` header value on outgoing
/// gRPC requests once Phase 4 wires the client.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
