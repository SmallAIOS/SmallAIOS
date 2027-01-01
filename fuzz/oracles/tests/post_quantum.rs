// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! ML-KEM-768 and ML-DSA-65 against libcrux and RustCrypto.

use libcrux_ml_dsa::ml_dsa_65 as libcrux_dsa;
use libcrux_ml_kem::mlkem768 as libcrux_kem;
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65};
use ml_kem::ml_kem_768 as rust_crypto_kem;
use ml_kem::{Decapsulate, KeyExport};
use smallaios_crypto_oracles::{check, same, Input};
use smallaios_security::crypto::ml_dsa as our_dsa;
use smallaios_security::crypto::ml_kem as our_kem;

#[test]
fn ml_kem_768() {
    check("ML-KEM-768", 300, |input| {
        let seed: [u8; 64] = input.array();
        let m: [u8; 32] = input.array();

        // Keys
        let ours = our_kem::ml_kem_768_keygen(&seed).expect("key generation");
        let libcrux = libcrux_kem::generate_key_pair(seed);
        let rust_crypto = rust_crypto_kem::DecapsulationKey::from_seed(seed.into());
        let ek = ours.public_key.as_bytes().to_vec();
        let dk = ours.secret_key.as_bytes().to_vec();
        let given: &[(&str, &[u8])] = &[("seed", &seed), ("m", &m)];
        same(
            "encapsulation key (libcrux)",
            &ek,
            &libcrux.pk().to_vec(),
            given,
        )?;
        same(
            "decapsulation key (libcrux)",
            &dk,
            &libcrux.sk().to_vec(),
            given,
        )?;
        let rust_crypto_ek = rust_crypto.encapsulation_key().clone();
        same(
            "encapsulation key (RustCrypto)",
            &ek,
            &rust_crypto_ek.to_bytes().to_vec(),
            given,
        )?;

        // Encapsulation
        let (ct, ss) = our_kem::ml_kem_768_encaps(&ours.public_key, &m).expect("encapsulation");
        let (ct, ss) = (ct.as_bytes().to_vec(), ss.as_bytes().to_vec());
        let (ct_l, ss_l) = libcrux_kem::encapsulate(libcrux.public_key(), m);
        let (ct_r, ss_r) = rust_crypto_ek.encapsulate_deterministic(&m.into());
        same("ciphertext (libcrux)", &ct, &ct_l.as_ref().to_vec(), given)?;
        same("shared secret (libcrux)", &ss, &ss_l.to_vec(), given)?;
        same("ciphertext (RustCrypto)", &ct, &ct_r.to_vec(), given)?;
        same("shared secret (RustCrypto)", &ss, &ss_r.to_vec(), given)?;

        // Decapsulation: the real ciphertext, a damaged one and random bytes
        let mut damaged = ct.clone();
        input.damage(&mut damaged);
        let random: [u8; our_kem::ML_KEM_768_CT_LEN] = input.array();
        for (kind, ct) in [
            ("real", ct),
            ("damaged", damaged),
            ("random", random.to_vec()),
        ] {
            let ct: [u8; our_kem::ML_KEM_768_CT_LEN] = ct.try_into().expect("length");
            let given: &[(&str, &[u8])] = &[("seed", &seed), ("ciphertext", &ct)];
            let secret = our_kem::ml_kem_768_decaps(
                &ours.secret_key,
                &our_kem::MlKemCiphertext::from_bytes(ct),
            )
            .expect("decapsulation")
            .as_bytes()
            .to_vec();
            let libcrux = libcrux_kem::decapsulate(libcrux.private_key(), &ct.into());
            let rust_crypto = rust_crypto.decapsulate(&ct.into());
            same(
                &format!("decapsulation, {kind} ciphertext (libcrux)"),
                &secret,
                &libcrux.to_vec(),
                given,
            )?;
            same(
                &format!("decapsulation, {kind} ciphertext (RustCrypto)"),
                &secret,
                &rust_crypto.to_vec(),
                given,
            )?;
        }
        Ok(())
    });
}

/// Which encapsulation keys are refused.
#[test]
fn ml_kem_768_key_check() {
    check("ML-KEM-768 key check", 300, |input| {
        let mut ek = our_kem::ml_kem_768_keygen(&input.array())
            .expect("key generation")
            .public_key
            .as_bytes()
            .to_vec();
        // Two of the 1152 bytes of coefficients become random: about every
        // fifth coefficient made that way is 3329 or more.
        let at = input.up_to(1150);
        ek[at..at + 2].copy_from_slice(&input.array::<2>());
        let ek: [u8; our_kem::ML_KEM_768_PK_LEN] = ek.try_into().expect("length");
        let ours =
            our_kem::ml_kem_768_encaps(&our_kem::MlKemPublicKey::from_bytes(ek), &[7; 32]).is_ok();
        let libcrux = libcrux_kem::validate_public_key(&ek.into());
        let rust_crypto = rust_crypto_kem::EncapsulationKey::new(&ek.into()).is_ok();
        same("key accepted (libcrux)", &ours, &libcrux, &[("key", &ek)])?;
        same(
            "key accepted (RustCrypto)",
            &ours,
            &rust_crypto,
            &[("key", &ek)],
        )
    });
}

fn compare_verification(
    kind: &str,
    pk: &our_dsa::MlDsaPublicKey,
    message: &[u8],
    context: &[u8],
    signature: [u8; our_dsa::ML_DSA_65_SIG_LEN],
) -> Result<bool, String> {
    let pk_bytes: [u8; our_dsa::ML_DSA_65_PK_LEN] = pk.as_bytes().try_into().expect("length");
    let given: &[(&str, &[u8])] = &[
        ("public key", &pk_bytes),
        ("message", message),
        ("context", context),
        ("signature", &signature),
    ];
    let ours = our_dsa::ml_dsa_65_verify(
        pk,
        message,
        context,
        &our_dsa::MlDsaSignature::from_bytes(signature),
    )
    .is_ok();
    let libcrux = libcrux_dsa::verify(
        &libcrux_dsa::MLDSA65VerificationKey::new(pk_bytes),
        message,
        context,
        &libcrux_dsa::MLDSA65Signature::new(signature),
    )
    .is_ok();
    let key =
        ml_dsa::VerifyingKey::<MlDsa65>::decode(&EncodedVerifyingKey::<MlDsa65>::from(pk_bytes));
    let rust_crypto =
        ml_dsa::Signature::<MlDsa65>::decode(&EncodedSignature::<MlDsa65>::from(signature))
            .is_some_and(|signature| key.verify_with_context(message, context, &signature));
    same(
        &format!("{kind} accepted (libcrux)"),
        &ours,
        &libcrux,
        given,
    )?;
    same(
        &format!("{kind} accepted (RustCrypto)"),
        &ours,
        &rust_crypto,
        given,
    )?;
    Ok(ours)
}

#[test]
fn ml_dsa_65() {
    check("ML-DSA-65", 100, |input: &mut Input| {
        let seed: [u8; 32] = input.array();
        let rnd: [u8; 32] = input.array();
        let message = input.bytes(2000);
        let context = input.bytes(255);
        let given: &[(&str, &[u8])] = &[
            ("seed", &seed),
            ("rnd", &rnd),
            ("message", &message),
            ("context", &context),
        ];

        // Keys
        let ours = our_dsa::ml_dsa_65_keygen(&seed).expect("key generation");
        let libcrux = libcrux_dsa::generate_key_pair(seed);
        let rust_crypto = ml_dsa::ExpandedSigningKey::<MlDsa65>::from_seed(&seed.into());
        let pk = ours.public_key.as_bytes().to_vec();
        same(
            "public key (libcrux)",
            &pk,
            &libcrux.verification_key.as_slice().to_vec(),
            given,
        )?;
        same(
            "secret key (libcrux)",
            &ours.secret_key.as_bytes().to_vec(),
            &libcrux.signing_key.as_slice().to_vec(),
            given,
        )?;
        same(
            "public key (RustCrypto)",
            &pk,
            &rust_crypto.verifying_key().encode().to_vec(),
            given,
        )?;

        // Signature
        let signature =
            our_dsa::ml_dsa_65_sign(&ours.secret_key, &message, &context, &rnd).expect("signing");
        let signature = signature.as_bytes().to_vec();
        let theirs = libcrux_dsa::sign(&libcrux.signing_key, &message, &context, rnd)
            .map_err(|e| format!("{e:?}"))?;
        same(
            "signature (libcrux)",
            &signature,
            &theirs.as_slice().to_vec(),
            given,
        )?;
        let theirs = rust_crypto.sign_internal(
            &[&[0, context.len() as u8], &context, &message],
            &rnd.into(),
        );
        same(
            "signature (RustCrypto)",
            &signature,
            &theirs.encode().to_vec(),
            given,
        )?;

        // Verification: the real signature, a damaged one, another context
        let real: [u8; our_dsa::ML_DSA_65_SIG_LEN] = signature.try_into().expect("length");
        let accepted =
            compare_verification("real signature", &ours.public_key, &message, &context, real)?;
        same("real signature accepted", &accepted, &true, given)?;
        for _ in 0..4 {
            let mut damaged = real;
            input.damage(&mut damaged);
            compare_verification(
                "damaged signature",
                &ours.public_key,
                &message,
                &context,
                damaged,
            )?;
        }
        let mut other = context.clone();
        other.truncate(200);
        other.push(1);
        if other != context {
            let accepted = compare_verification(
                "signature with another context",
                &ours.public_key,
                &message,
                &other,
                real,
            )?;
            same(
                "signature with another context accepted",
                &accepted,
                &false,
                given,
            )?;
        }
        Ok(())
    });
}

/// Which hint encodings are refused: the 61 last bytes of a signature.
#[test]
fn ml_dsa_65_hints() {
    check("ML-DSA-65 hints", 300, |input| {
        let keys = our_dsa::ml_dsa_65_keygen(&input.array()).expect("key generation");
        let signature = our_dsa::ml_dsa_65_sign(&keys.secret_key, b"hint", b"", &input.array())
            .expect("signing");
        let mut signature: [u8; our_dsa::ML_DSA_65_SIG_LEN] =
            signature.as_bytes().try_into().expect("length");
        let hints = our_dsa::ML_DSA_65_SIG_LEN - 61;
        let (a, b) = (hints + input.up_to(60), hints + input.up_to(60));
        match input.up_to(2) {
            0 => signature.swap(a, b),
            1 => signature[a] = signature[b],
            _ => signature[a] = input.up_to(255) as u8,
        }
        compare_verification(
            "signature with changed hints",
            &keys.public_key,
            b"hint",
            b"",
            signature,
        )
        .map(|_| ())
    });
}
