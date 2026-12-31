// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NIST ACVP and Wycheproof vectors for ML-KEM-768.
//!
//! `fips203` and `tr1` are the two revisions of the ACVP file for
//! encapsulation and decapsulation.

use super::super::ml_kem::{
    ml_kem_768_decaps, ml_kem_768_encaps, ml_kem_768_keygen, MlKemCiphertext, MlKemKeyPair,
    MlKemPublicKey, MlKemSecretKey, ML_KEM_768_CT_LEN,
};
use super::{accepted, debug, same, Case, Corpus};
use alloc::string::String;
use alloc::vec::Vec;

const ACVP: &str = include_str!("../../../testdata/crypto/ml_kem_768_acvp.txt");
const WYCHEPROOF: &str = include_str!("../../../testdata/crypto/ml_kem_768_wycheproof.txt");

/// Key pair from the seed `d || z` of the case.
fn key_pair(case: &Case) -> Result<MlKemKeyPair, String> {
    let seed = case.bytes("seed").try_into().map_err(debug)?;
    ml_kem_768_keygen(&seed).map_err(debug)
}

/// Ciphertext and shared secret for the public key and the `m` of the case.
fn encapsulate(case: &Case) -> Result<(Vec<u8>, Vec<u8>), String> {
    let key = MlKemPublicKey::from_slice(&case.bytes("ek")).map_err(debug)?;
    let m = case.bytes("m").try_into().map_err(debug)?;
    let (c, k) = ml_kem_768_encaps(&key, &m).map_err(debug)?;
    Ok((c.as_bytes().to_vec(), k.as_bytes().to_vec()))
}

/// Shared secret for the ciphertext of the case, with the key as seed or as is.
fn decapsulate(case: &Case) -> Result<Vec<u8>, String> {
    let key = match case.try_text("dk") {
        Some(_) => MlKemSecretKey::from_slice(&case.bytes("dk")).map_err(debug)?,
        None => key_pair(case)?.secret_key,
    };
    let c = MlKemCiphertext::from_slice(&case.bytes("c")).map_err(debug)?;
    let k = ml_kem_768_decaps(&key, &c).map_err(debug)?;
    Ok(k.as_bytes().to_vec())
}

fn keygen(case: &Case) -> Result<(), String> {
    let pair = key_pair(case)?;
    same("ek", pair.public_key.as_bytes(), &case.bytes("ek"))?;
    same("dk", pair.secret_key.as_bytes(), &case.bytes("dk"))
}

fn encaps(case: &Case) -> Result<(), String> {
    let (c, k) = encapsulate(case)?;
    same("c", &c, &case.bytes("c"))?;
    same("K", &k, &case.bytes("k"))
}

fn decaps(case: &Case) -> Result<(), String> {
    same("K", &decapsulate(case)?, &case.bytes("k"))
}

fn ek_check(case: &Case) -> Result<(), String> {
    let result = MlKemPublicKey::from_slice(&case.bytes("ek"))
        .and_then(|key| ml_kem_768_encaps(&key, &[0; 32]));
    accepted(result.is_ok(), case.ok())
}

fn dk_check(case: &Case) -> Result<(), String> {
    let result = MlKemSecretKey::from_slice(&case.bytes("dk")).and_then(|key| {
        ml_kem_768_decaps(&key, &MlKemCiphertext::from_bytes([0; ML_KEM_768_CT_LEN]))
    });
    accepted(result.is_ok(), case.ok())
}

/// A valid case has to give the expected values, an invalid one an error.
fn valid_or_refused<T>(
    case: &Case,
    run: impl Fn(&Case) -> Result<T, String>,
    check: impl Fn(&Case) -> Result<(), String>,
) -> Result<(), String> {
    if case.ok() {
        check(case)
    } else {
        accepted(run(case).is_ok(), false)
    }
}

#[test]
#[cfg_attr(miri, ignore = "167 ML-KEM operations take hours under Miri")]
fn acvp_ml_kem_768() {
    let mut c = Corpus::parse(ACVP);
    c.run("keygen", 25, 0, keygen);
    c.run("fips203-encaps", 25, 0, encaps);
    c.run("fips203-decaps", 10, 0, decaps);
    c.run("fips203-ek-check", 10, 0, ek_check);
    c.run("fips203-dk-check", 10, 0, dk_check);
    c.run("tr1-encaps", 25, 0, encaps);
    c.run("tr1-decaps", 42, 0, decaps);
    c.run("tr1-ek-check", 10, 0, ek_check);
    c.run("tr1-dk-check", 10, 0, dk_check);
    c.finish();
}

#[test]
#[cfg_attr(miri, ignore = "575 ML-KEM operations take hours under Miri")]
fn wycheproof_ml_kem_768() {
    let mut c = Corpus::parse(WYCHEPROOF);
    c.run("keygen", 100, 0, keygen);
    c.run("encaps", 265, 0, |t| {
        valid_or_refused(t, encapsulate, encaps)
    });
    c.run("seed-decaps", 201, 0, |t| {
        valid_or_refused(t, decapsulate, |t| {
            let pair = key_pair(t)?;
            same("ek", pair.public_key.as_bytes(), &t.bytes("ek"))?;
            decaps(t)
        })
    });
    c.run("expanded-decaps", 9, 0, |t| {
        valid_or_refused(t, decapsulate, decaps)
    });
    c.finish();
}
