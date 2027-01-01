// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Ed25519 with RFC 8032 and Wycheproof, X25519 with Wycheproof.

use super::super::ed25519::{
    ed25519_keygen, ed25519_sign, ed25519_verify, Ed25519PublicKey, Ed25519Signature,
};
use super::super::x25519::{x25519_dh, X25519PublicKey, X25519SecretKey};
use super::{accepted, debug, same, Case, Corpus};
use alloc::string::String;

const DATA: &str = include_str!("../../../testdata/crypto/curve25519.txt");

fn verifies(case: &Case) -> bool {
    let key: Result<[u8; 32], _> = case.bytes("pk").try_into();
    let sig: Result<[u8; 64], _> = case.bytes("sig").try_into();
    match (key, sig) {
        (Ok(key), Ok(sig)) => ed25519_verify(
            &Ed25519PublicKey::from_bytes(key),
            &case.bytes("msg"),
            &Ed25519Signature::from_bytes(sig),
        )
        .is_ok(),
        _ => false,
    }
}

fn ed25519_rfc8032(case: &Case) -> Result<(), String> {
    let pair = ed25519_keygen(&case.bytes("sk").try_into().map_err(debug)?);
    same("public key", pair.public_key.as_bytes(), &case.bytes("pk"))?;
    let sig = ed25519_sign(&pair.secret_key, &case.bytes("msg"));
    same("signature", sig.as_bytes(), &case.bytes("sig"))?;
    accepted(verifies(case), true)
}

/// Wycheproof calls keys of small or mixed order "acceptable": a verifier may
/// decide either way. Ours accepts them, and this test holds it to that.
fn ed25519_wycheproof(case: &Case) -> Result<(), String> {
    accepted(verifies(case), case.text("res") != "invalid")
}

/// "Acceptable" cases use odd public keys. The shared secret has to be right,
/// except that an all-zero one has to be refused (RFC 7748 §6.1).
fn x25519_wycheproof(case: &Case) -> Result<(), String> {
    let want = case.bytes("ss");
    let got = x25519_dh(
        &X25519SecretKey::from_bytes(case.bytes("sk").try_into().map_err(debug)?),
        &X25519PublicKey::from_bytes(case.bytes("pk").try_into().map_err(debug)?),
    );
    if want.iter().all(|byte| *byte == 0) {
        return accepted(got.is_ok(), false);
    }
    same("shared secret", &got.map_err(debug)?, &want)
}

#[test]
#[cfg_attr(miri, ignore = "733 curve operations take hours under Miri")]
fn rfc8032_and_wycheproof_curve25519() {
    let mut c = Corpus::parse(DATA);
    c.run("ed25519-rfc8032", 5, 0, ed25519_rfc8032);
    c.run("ed25519-wycheproof", 210, 0, ed25519_wycheproof);
    c.run("x25519-wycheproof", 518, 0, x25519_wycheproof);
    c.finish();
}
