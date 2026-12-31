// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NIST ACVP and Wycheproof vectors for ML-KEM-768.
//!
//! `fips203` and `tr1` are the two revisions of the ACVP file for
//! encapsulation and decapsulation.

use super::super::ml_kem::{
    ml_kem_768_decaps, ml_kem_768_encaps, ml_kem_768_keygen, MlKemCiphertext, MlKemError,
    MlKemKeyPair, MlKemPublicKey, MlKemSecretKey, ML_KEM_768_CT_LEN, ML_KEM_768_PK_LEN,
    ML_KEM_768_SK_LEN,
};
use super::{accepted, debug, refused, same, Case, Corpus};
use alloc::string::String;
use alloc::vec::Vec;

const ACVP: &str = include_str!("../../../testdata/crypto/ml_kem_768_acvp.txt");
const WYCHEPROOF: &str = include_str!("../../../testdata/crypto/ml_kem_768_wycheproof.txt");

/// Key pair from the seed `d || z` of the case.
fn key_pair(case: &Case) -> Result<MlKemKeyPair, MlKemError> {
    ml_kem_768_keygen(&case.array("seed"))
}

/// Ciphertext and shared secret for the public key and the `m` of the case.
fn encapsulate(case: &Case) -> Result<(Vec<u8>, Vec<u8>), MlKemError> {
    let key = MlKemPublicKey::from_slice(&case.bytes("ek"))?;
    let (c, k) = ml_kem_768_encaps(&key, &case.array("m"))?;
    Ok((c.as_bytes().to_vec(), k.as_bytes().to_vec()))
}

/// Shared secret for the ciphertext of the case, with the key as seed or as is.
fn decapsulate(case: &Case) -> Result<Vec<u8>, MlKemError> {
    let key = match case.try_text("dk") {
        Some(_) => MlKemSecretKey::from_slice(&case.bytes("dk"))?,
        None => key_pair(case)?.secret_key,
    };
    let c = MlKemCiphertext::from_slice(&case.bytes("c"))?;
    Ok(ml_kem_768_decaps(&key, &c)?.as_bytes().to_vec())
}

/// The error for the input of the case that has another length than `len`, or
/// else `otherwise`.
fn length_or(
    case: &Case,
    inputs: &[(&str, usize, MlKemError)],
    otherwise: MlKemError,
) -> MlKemError {
    inputs
        .iter()
        .find(|(name, len, _)| case.bytes(name).len() != *len)
        .map_or(otherwise, |(_, _, error)| *error)
}

fn keygen(case: &Case) -> Result<(), String> {
    let pair = key_pair(case).map_err(debug)?;
    same("ek", pair.public_key.as_bytes(), &case.bytes("ek"))?;
    same("dk", pair.secret_key.as_bytes(), &case.bytes("dk"))
}

fn encaps(case: &Case) -> Result<(), String> {
    let (c, k) = encapsulate(case).map_err(debug)?;
    same("c", &c, &case.bytes("c"))?;
    same("K", &k, &case.bytes("k"))
}

fn decaps(case: &Case) -> Result<(), String> {
    same("K", &decapsulate(case).map_err(debug)?, &case.bytes("k"))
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

/// A valid case has to give the expected values, an invalid one this error.
fn valid_or_refused<T>(
    case: &Case,
    run: impl Fn(&Case) -> Result<T, MlKemError>,
    check: impl Fn(&Case) -> Result<(), String>,
    error: MlKemError,
) -> Result<(), String> {
    if case.ok() {
        check(case)
    } else {
        refused(run(case), &[error])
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
#[cfg_attr(miri, ignore = "555 ML-KEM operations take hours under Miri")]
fn wycheproof_ml_kem_768() {
    let mut c = Corpus::parse(WYCHEPROOF);
    c.run("keygen", 100, 0, keygen);
    c.run("encaps", 265, 0, |t| {
        let length = ("ek", ML_KEM_768_PK_LEN, MlKemError::InvalidPublicKeyLength);
        let error = length_or(t, &[length], MlKemError::InvalidPublicKey);
        valid_or_refused(t, encapsulate, encaps, error)
    });
    c.run("seed-decaps", 181, 20, |t| {
        let check = |t: &Case| {
            let pair = key_pair(t).map_err(debug)?;
            same("ek", pair.public_key.as_bytes(), &t.bytes("ek"))?;
            decaps(t)
        };
        // All invalid cases here have a ciphertext of a wrong length.
        valid_or_refused(t, decapsulate, check, MlKemError::InvalidCiphertextLength)
    });
    c.run("expanded-decaps", 9, 0, |t| {
        let key = ("dk", ML_KEM_768_SK_LEN, MlKemError::InvalidSecretKeyLength);
        let ciphertext = ("c", ML_KEM_768_CT_LEN, MlKemError::InvalidCiphertextLength);
        let error = length_or(t, &[key, ciphertext], MlKemError::InvalidSecretKey);
        valid_or_refused(t, decapsulate, decaps, error)
    });
    c.finish();
}
