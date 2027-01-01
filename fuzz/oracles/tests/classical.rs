// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Ed25519, X25519, ECDSA P-256 and RSA-PSS against RustCrypto and dalek.
//!
//! SmallAIOS only verifies ECDSA and RSA-PSS signatures. The oracle signs, and
//! both sides judge the real signature and damaged ones.

use ed25519_dalek::{Signer as _, Verifier as _};
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use rsa::traits::PublicKeyParts;
use smallaios_crypto_oracles::{check, same, Input};
use smallaios_security::crypto::mgf1::PssHash;
use smallaios_security::crypto::{ecdsa_p256, ed25519, rsa_pss, x25519};

#[test]
fn ed25519_signatures() {
    check("Ed25519", 1000, |input| {
        let seed: [u8; 32] = input.array();
        let message = input.bytes(500);
        let given: &[(&str, &[u8])] = &[("seed", &seed), ("message", &message)];
        let ours = ed25519::ed25519_keygen(&seed);
        let theirs = ed25519_dalek::SigningKey::from_bytes(&seed);
        let pk = *ours.public_key.as_bytes();
        same(
            "public key",
            &pk.to_vec(),
            &theirs.verifying_key().to_bytes().to_vec(),
            given,
        )?;
        let real = *ed25519::ed25519_sign(&ours.secret_key, &message).as_bytes();
        same(
            "signature",
            &real.to_vec(),
            &theirs.sign(&message).to_bytes().to_vec(),
            given,
        )?;

        let mut damaged = real;
        input.damage(&mut damaged);
        let mut damaged_pk = pk;
        input.damage(&mut damaged_pk);
        let mut other = message.clone();
        other.push(0);
        for (kind, pk, message, signature) in [
            ("real", pk, &message, real),
            ("damaged", pk, &message, damaged),
            ("damaged key", damaged_pk, &message, real),
            ("other message", pk, &other, real),
        ] {
            let ours = ed25519::ed25519_verify(
                &ed25519::Ed25519PublicKey::from_bytes(pk),
                message,
                &ed25519::Ed25519Signature::from_bytes(signature),
            )
            .is_ok();
            let theirs = ed25519_dalek::VerifyingKey::from_bytes(&pk)
                .is_ok_and(|key| key.verify(message, &signature.into()).is_ok());
            let given: &[(&str, &[u8])] = &[
                ("public key", &pk),
                ("message", message),
                ("signature", &signature),
            ];
            same(&format!("{kind}: accepted"), &ours, &theirs, given)?;
            same(&format!("{kind}: verdict"), &ours, &(kind == "real"), given)?;
        }
        Ok(())
    });
}

#[test]
fn x25519_agreement() {
    check("X25519", 1000, |input| {
        let secret: [u8; 32] = input.array();
        // Any 32 bytes are a public key; about half are not on the curve but
        // on its twist, and some have the ignored top bit set.
        let peer: [u8; 32] = input.array();
        let given: &[(&str, &[u8])] = &[("secret", &secret), ("peer", &peer)];
        let ours = x25519::x25519_keygen(&secret);
        let theirs = x25519_dalek::StaticSecret::from(secret);
        let public = x25519_dalek::PublicKey::from(&theirs);
        same(
            "public key",
            &ours.public_key.as_bytes().to_vec(),
            &public.as_bytes().to_vec(),
            given,
        )?;
        let shared =
            x25519::x25519_dh(&ours.secret_key, &x25519::X25519PublicKey::from_bytes(peer))
                .map_err(|e| format!("{e:?} for {given:02x?}"))?;
        let expected = theirs.diffie_hellman(&peer.into());
        same(
            "shared secret",
            &shared.to_vec(),
            &expected.as_bytes().to_vec(),
            given,
        )
    });
}

/// Damage a signature, its structure included.
fn damaged(input: &mut Input, signature: &[u8]) -> Vec<u8> {
    let mut out = signature.to_vec();
    match input.up_to(3) {
        0 => out.truncate(input.up_to(signature.len() - 1)),
        1 => out.push(input.up_to(255) as u8),
        _ => input.damage(&mut out),
    }
    out
}

#[test]
fn ecdsa_p256_verification() {
    check("ECDSA P-256", 300, |input| {
        let message = input.bytes(500);
        let key =
            p256::ecdsa::SigningKey::from_slice(&input.array::<32>()).map_err(|e| e.to_string())?;
        let signature: p256::ecdsa::Signature = key.sign(&message);
        let point = key.verifying_key().to_encoded_point(false);
        let point: [u8; 65] = point.as_bytes().try_into().expect("length");
        let ours = ecdsa_p256::EcdsaP256PublicKey::from_uncompressed(&point)
            .map_err(|e| format!("{e:?}"))?;
        let real = signature.to_der().as_bytes().to_vec();
        for round in 0..5 {
            let mut message = message.clone();
            let signature = match round {
                0 => real.clone(),
                1 => {
                    message.push(0);
                    real.clone()
                }
                _ => damaged(input, &real),
            };
            let accepted = ecdsa_p256::ecdsa_p256_verify(&ours, &message, &signature).is_ok();
            let theirs = p256::ecdsa::Signature::from_der(&signature)
                .is_ok_and(|s| key.verifying_key().verify(&message, &s).is_ok());
            let given: &[(&str, &[u8])] = &[
                ("public key", &point),
                ("message", &message),
                ("signature", &signature),
            ];
            same("signature accepted", &accepted, &theirs, given)?;
            same("verdict", &accepted, &(round == 0), given)?;
        }
        // A point off the curve
        let mut point = point;
        input.damage(&mut point[1..]);
        let accepted = ecdsa_p256::EcdsaP256PublicKey::from_uncompressed(&point).is_ok();
        let theirs = p256::ecdsa::VerifyingKey::from_sec1_bytes(&point).is_ok();
        same(
            "key accepted",
            &accepted,
            &theirs,
            &[("public key", &point)],
        )
    });
}

fn compare_rsa<D>(
    input: &mut Input,
    key: &rsa::RsaPrivateKey,
    hash: PssHash,
    name: &str,
) -> Result<(), String>
where
    D: rsa::sha2::Digest + rsa::sha2::digest::FixedOutputReset,
{
    let (n, e) = (key.n().to_bytes_be(), key.e().to_bytes_be());
    let ours = rsa_pss::RsaPublicKey::from_components(&n, &e).map_err(|e| format!("{e:?}"))?;
    let theirs = rsa::pss::VerifyingKey::<D>::new(key.to_public_key());
    let message = input.bytes(500);
    let real = rsa::pss::SigningKey::<D>::new(key.clone())
        .sign_with_rng(&mut input.0, &message)
        .to_vec();
    for round in 0..5 {
        let mut message = message.clone();
        let signature = match round {
            0 => real.clone(),
            1 => {
                // Only this case gets as far as the comparison of the hashes.
                message.push(0);
                real.clone()
            }
            _ => damaged(input, &real),
        };
        let accepted = rsa_pss::rsa_pss_verify(&ours, hash, &message, &signature).is_ok();
        let expected = rsa::pss::Signature::try_from(signature.as_slice())
            .is_ok_and(|s| theirs.verify(&message, &s).is_ok());
        let given: &[(&str, &[u8])] = &[
            ("n", &n),
            ("e", &e),
            ("message", &message),
            ("signature", &signature),
        ];
        same(
            &format!("{name}: signature accepted"),
            &accepted,
            &expected,
            given,
        )?;
        same(&format!("{name}: verdict"), &accepted, &(round == 0), given)?;
    }
    Ok(())
}

#[test]
fn rsa_pss_verification() {
    check("RSA-PSS", 6, |input| {
        let bits = [2048, 2049, 3072][input.up_to(2)];
        let key = rsa::RsaPrivateKey::new(&mut input.0, bits).map_err(|e| e.to_string())?;
        for _ in 0..10 {
            compare_rsa::<rsa::sha2::Sha256>(input, &key, PssHash::Sha256, "SHA-256")?;
            compare_rsa::<rsa::sha2::Sha384>(input, &key, PssHash::Sha384, "SHA-384")?;
            compare_rsa::<rsa::sha2::Sha512>(input, &key, PssHash::Sha512, "SHA-512")?;
        }
        Ok(())
    });
}
