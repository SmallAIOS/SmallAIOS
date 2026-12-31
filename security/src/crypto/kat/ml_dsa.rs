// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NIST ACVP and Wycheproof vectors for ML-DSA-65.
//!
//! "External" cases use the public interface with its context string,
//! "internal" ones the functions without the message prefix. HashML-DSA and
//! "external mu" are not offered, so their cases are left out and counted.

use super::super::ml_dsa::{
    ml_dsa_65_keygen, ml_dsa_65_sign, ml_dsa_65_verify, sign_internal, verify_internal, MlDsaError,
    MlDsaKeyPair, MlDsaPublicKey, MlDsaSecretKey, MlDsaSignature,
};
use super::{accepted, debug, same, Case, Corpus};
use alloc::string::String;

const ACVP: &str = include_str!("../../../testdata/crypto/ml_dsa_65_acvp.txt");
const WYCHEPROOF: &str = include_str!("../../../testdata/crypto/ml_dsa_65_wycheproof.txt");

fn key_pair(case: &Case) -> Result<MlDsaKeyPair, String> {
    let seed = case.bytes("seed").try_into().map_err(debug)?;
    ml_dsa_65_keygen(&seed).map_err(debug)
}

/// Sign the message of the case, with the key as seed or as is. A case with a
/// context uses the public interface.
fn sign(case: &Case) -> Result<MlDsaSignature, String> {
    let key = match case.try_text("sk") {
        Some(_) => MlDsaSecretKey::from_slice(&case.bytes("sk")).map_err(debug)?,
        None => key_pair(case)?.secret_key,
    };
    let msg = case.bytes("msg");
    let rnd = case.bytes("rnd").try_into().map_err(debug)?;
    match case.try_text("ctx") {
        Some(_) => ml_dsa_65_sign(&key, &msg, &case.bytes("ctx"), &rnd),
        None => sign_internal(&key, &[&msg], &rnd, 1000),
    }
    .map_err(debug)
}

/// Check the signature of the case.
fn verify(case: &Case) -> Result<(), MlDsaError> {
    let key = MlDsaPublicKey::from_slice(&case.bytes("pk"))?;
    let sig = MlDsaSignature::from_slice(&case.bytes("sig"))?;
    let msg = case.bytes("msg");
    match case.try_text("ctx") {
        Some(_) => ml_dsa_65_verify(&key, &msg, &case.bytes("ctx"), &sig),
        None => verify_internal(&key, &[&msg], &sig),
    }
}

fn keygen(case: &Case) -> Result<(), String> {
    let pair = key_pair(case)?;
    same("pk", pair.public_key.as_bytes(), &case.bytes("pk"))?;
    same("sk", pair.secret_key.as_bytes(), &case.bytes("sk"))
}

/// Our signature equals the one of NIST, and we accept the one of NIST.
fn siggen(case: &Case) -> Result<(), String> {
    same("signature", sign(case)?.as_bytes(), &case.bytes("sig"))?;
    verify(case).map_err(debug)
}

fn sigver(case: &Case) -> Result<(), String> {
    accepted(verify(case).is_ok(), case.ok())
}

fn wycheproof_sign(case: &Case) -> Result<(), String> {
    if case.ok() {
        same("signature", sign(case)?.as_bytes(), &case.bytes("sig"))
    } else {
        accepted(sign(case).is_ok(), false)
    }
}

#[test]
#[cfg_attr(miri, ignore = "415 ML-DSA operations take days under Miri")]
fn acvp_ml_dsa_65() {
    let mut c = Corpus::parse(ACVP);
    c.run("keygen", 25, 0, keygen);
    c.run("siggen-external", 30, 30, siggen);
    c.run("siggen-internal", 30, 30, siggen);
    c.run("siggen-tr1-external", 60, 60, siggen);
    c.run("siggen-tr1-internal", 60, 60, siggen);
    c.run("sigver-external", 15, 15, sigver);
    c.run("sigver-internal", 15, 15, sigver);
    c.finish();
}

#[test]
#[cfg_attr(miri, ignore = "366 ML-DSA operations take days under Miri")]
fn wycheproof_ml_dsa_65() {
    let mut c = Corpus::parse(WYCHEPROOF);
    c.run("sign-seed", 88, 17, wycheproof_sign);
    c.run("sign-noseed", 68, 10, wycheproof_sign);
    c.run("verify", 210, 0, sigver);
    c.finish();
}
