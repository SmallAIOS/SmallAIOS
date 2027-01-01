// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Offline configuration check for the immudb end-to-end setup.
//
// `audit-export` is `#![no_std]` and has no I/O, so live tests against a
// real immudb server belong to the container integration, which owns the
// TLS transport and the filesystem state (see `docs/audit-export-ci.md`).
// The test below opens no socket: it confirms that a representative
// enabled configuration validates, and returns early when `IMMUDB_E2E_URL`
// names a live server.

#![cfg(test)]

use smallaios_audit_export::config::Config;

fn require_env(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

/// Per-PR smoke test that runs when the E2E env vars are NOT present.
#[test]
fn no_env_means_test_is_skipped() {
    if require_env("IMMUDB_E2E_URL").is_some() {
        return; // A live E2E environment is configured; skip this offline check.
    }
    // Without env, just confirm the configuration plumbing
    // accepts a representative valid config. `trust_store_path` is
    // mandatory once `enabled` is set, so it must be populated here
    // even though this test never opens a socket.
    let c = Config {
        enabled: true,
        endpoint: "https://localhost:3322".into(),
        server_pubkey_fingerprint: "a".repeat(64),
        state_signing_pubkey_fingerprint: "b".repeat(64),
        trust_store_path: "/data/audit_export/anchors.pem".into(),
        ..Config::default()
    };
    c.validate().expect("default+enabled validates");
}
