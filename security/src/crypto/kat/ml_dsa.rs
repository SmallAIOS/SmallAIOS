// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NIST ACVP and Wycheproof vectors for ML-DSA-65.
//!
//! Cases with a context string use the public interface, the others the
//! functions behind it: "internal" ones without the message prefix, "prehash"
//! ones (HashML-DSA) with the encoded message `M'` that the converter made, and
//! "mu" ones with the hash of the message in place of the message. HashML-DSA
//! and "external mu" are not offered to users of the crate.

use super::super::ml_dsa::{
    ml_dsa_65_keygen, ml_dsa_65_sign, ml_dsa_65_verify, sign_internal, sign_mu, verify_internal,
    verify_mu, MlDsaError, MlDsaKeyPair, MlDsaPublicKey, MlDsaSecretKey, MlDsaSignature,
};
use super::{accepted, debug, refused, same, Case, Corpus};
use alloc::format;
use alloc::string::String;

const ACVP: &str = include_str!("../../../testdata/crypto/ml_dsa_65_acvp.txt");
const WYCHEPROOF: &str = include_str!("../../../testdata/crypto/ml_dsa_65_wycheproof.txt");

fn key_pair(case: &Case) -> Result<MlDsaKeyPair, MlDsaError> {
    ml_dsa_65_keygen(&case.array("seed"))
}

/// Sign the message of the case, with the key as seed or as is.
fn sign(case: &Case) -> Result<MlDsaSignature, MlDsaError> {
    let key = match case.try_text("sk") {
        Some(_) => MlDsaSecretKey::from_slice(&case.bytes("sk"))?,
        None => key_pair(case)?.secret_key,
    };
    let rnd = case.array("rnd");
    if case.try_text("mu").is_some() {
        return sign_mu(&key, &case.array("mu"), &rnd, 1000);
    }
    let msg = case.bytes("msg");
    match case.try_text("ctx") {
        Some(_) => ml_dsa_65_sign(&key, &msg, &case.bytes("ctx"), &rnd),
        None => sign_internal(&key, &[&msg], &rnd, 1000),
    }
}

/// Check the signature of the case.
fn verify(case: &Case) -> Result<(), MlDsaError> {
    let key = MlDsaPublicKey::from_slice(&case.bytes("pk"))?;
    let sig = MlDsaSignature::from_slice(&case.bytes("sig"))?;
    if case.try_text("mu").is_some() {
        return verify_mu(&key, &case.array("mu"), &sig);
    }
    let msg = case.bytes("msg");
    match case.try_text("ctx") {
        Some(_) => ml_dsa_65_verify(&key, &msg, &case.bytes("ctx"), &sig),
        None => verify_internal(&key, &[&msg], &sig),
    }
}

fn keygen(case: &Case) -> Result<(), String> {
    let pair = key_pair(case).map_err(debug)?;
    same("pk", pair.public_key.as_bytes(), &case.bytes("pk"))?;
    same("sk", pair.secret_key.as_bytes(), &case.bytes("sk"))
}

/// Our signature equals the one of NIST, and we accept the one of NIST.
fn siggen(case: &Case) -> Result<(), String> {
    let sig = sign(case).map_err(debug)?;
    same("signature", sig.as_bytes(), &case.bytes("sig"))?;
    verify(case).map_err(debug)
}

fn sigver(case: &Case) -> Result<(), String> {
    accepted(verify(case).is_ok(), case.ok())
}

fn wycheproof_sign(case: &Case) -> Result<(), String> {
    let result = sign(case);
    if case.ok() {
        let sig = result.map_err(debug)?;
        return same("signature", sig.as_bytes(), &case.bytes("sig"));
    }
    let why = case.text("why");
    let expected = match why {
        "context-too-long" => MlDsaError::ContextTooLong,
        "long-private-key" | "short-private-key" => MlDsaError::InvalidSecretKeyLength,
        _ if why.ends_with("vector-out-of-range") => MlDsaError::InvalidSecretKey,
        _ => return Err("no expected error for this reason".into()),
    };
    refused(result, &[expected])
}

#[test]
#[cfg_attr(miri, ignore = "445 ML-DSA operations take days under Miri")]
fn acvp_ml_dsa_65() {
    let mut c = Corpus::parse(ACVP);
    c.run("keygen", 25, 0, keygen);
    for (group, cases) in [("siggen", 30), ("siggen-tr1", 60)] {
        for kind in ["external", "external-prehash", "internal", "internal-mu"] {
            c.run(&format!("{group}-{kind}"), cases, 0, siggen);
        }
    }
    for kind in ["external", "external-prehash", "internal", "internal-mu"] {
        c.run(&format!("sigver-{kind}"), 15, 0, sigver);
    }
    c.finish();
}

#[test]
#[cfg_attr(miri, ignore = "390 ML-DSA operations take days under Miri")]
fn wycheproof_ml_dsa_65() {
    let mut c = Corpus::parse(WYCHEPROOF);
    c.run("sign-seed", 85, 3, wycheproof_sign);
    c.run("sign-seed-mu", 17, 0, wycheproof_sign);
    c.run("sign-noseed", 68, 0, wycheproof_sign);
    c.run("sign-noseed-mu", 10, 0, wycheproof_sign);
    c.run("verify", 210, 0, sigver);
    c.finish();
}
