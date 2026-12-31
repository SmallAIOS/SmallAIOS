// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Wycheproof vectors for RSA-PSS verification.
//!
//! The interface allows SHA-256, SHA-384 and SHA-512 with the same hash in
//! MGF1 and a salt as long as the hash. Of the mixed file `misc` only three
//! cases have these parameters.

use super::super::mgf1::PssHash;
use super::super::rsa_pss::{rsa_pss_verify, RsaPublicKey};
use super::{accepted, debug, Case, Corpus};
use alloc::string::String;

const DATA: &str = include_str!("../../../testdata/crypto/rsa_pss_wycheproof.txt");

fn verify(case: &Case) -> Result<(), String> {
    let hash = match case.number("hash") {
        256 => PssHash::Sha256,
        384 => PssHash::Sha384,
        512 => PssHash::Sha512,
        other => panic!("hash {other}"),
    };
    let key = RsaPublicKey::from_spki_der(&case.bytes("pk")).map_err(debug)?;
    let result = rsa_pss_verify(&key, hash, &case.bytes("msg"), &case.bytes("sig"));
    accepted(result.is_ok(), case.ok())
}

#[test]
#[cfg_attr(miri, ignore = "788 RSA operations take many hours under Miri")]
fn wycheproof_rsa_pss() {
    let mut c = Corpus::parse(DATA);
    c.run("2048-sha256-salt32", 108, 0, verify);
    c.run("2048-sha384-salt48", 141, 0, verify);
    c.run("3072-sha256-salt32", 108, 0, verify);
    c.run("4096-sha256-salt32", 108, 0, verify);
    c.run("4096-sha384-salt48", 141, 0, verify);
    c.run("4096-sha512-salt64", 179, 0, verify);
    c.run("misc", 3, 147, verify);
    c.finish();
}
