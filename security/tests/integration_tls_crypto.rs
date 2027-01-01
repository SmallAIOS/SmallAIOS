// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Integration tests for the primitives a TLS 1.3 + ML-KEM-768 connection
//! would use, and for the refusal of the QUIC handshake that does not exist.
//!
//! The key derivation here is a plain SHA-3-256 over a label and a secret. It
//! only connects the primitives; it is not the TLS key schedule.

extern crate alloc;

use smallaios_net::quic::protection::CipherSuite;
use smallaios_net::quic::{
    HybridKeyShare, HybridServerShare, TlsHandshake, TlsHandshakeState, TlsKeySchedule, TlsRole,
};
use smallaios_net::NetError;
use smallaios_security::crypto::aes_gcm::{Aes256Gcm, AesKey, GcmNonce};
use smallaios_security::crypto::ml_kem::{
    ml_kem_768_decaps, ml_kem_768_encaps, ml_kem_768_keygen, ML_KEM_768_CT_LEN, ML_KEM_768_PK_LEN,
};
use smallaios_security::crypto::sha3::sha3_256;

// ─── ML-KEM-768 keygen / encaps / decaps ────────────────────────────────────

/// ML-KEM-768 keygen produces valid keys, and encaps/decaps agree on the
/// shared secret.
#[test]
fn ml_kem_768_roundtrip() {
    // Deterministic seed (64 bytes: d || z)
    let mut seed = [0u8; 64];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(0x3B).wrapping_add(0x07);
    }

    let keypair = ml_kem_768_keygen(&seed).expect("keygen should succeed");

    // Encapsulate with a deterministic random seed
    let encaps_rand = [0xAAu8; 32];
    let (ciphertext, shared_secret_enc) =
        ml_kem_768_encaps(&keypair.public_key, &encaps_rand).expect("encaps should succeed");

    // Decapsulate
    let shared_secret_dec =
        ml_kem_768_decaps(&keypair.secret_key, &ciphertext).expect("decaps should succeed");

    assert_eq!(
        shared_secret_enc.as_bytes(),
        shared_secret_dec.as_bytes(),
        "encaps and decaps must produce the same shared secret"
    );
}

/// Encapsulating with different randomness produces different ciphertexts
/// and shared secrets.
#[test]
fn ml_kem_768_different_randomness() {
    let mut seed = [0u8; 64];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(0x11);
    }
    let keypair = ml_kem_768_keygen(&seed).expect("keygen should succeed");

    let rand_a = [0x01u8; 32];
    let rand_b = [0x02u8; 32];

    let (ct_a, ss_a) = ml_kem_768_encaps(&keypair.public_key, &rand_a).expect("encaps a");
    let (ct_b, ss_b) = ml_kem_768_encaps(&keypair.public_key, &rand_b).expect("encaps b");

    assert_ne!(
        ct_a.as_bytes(),
        ct_b.as_bytes(),
        "different randomness must yield different ciphertexts"
    );
    assert_ne!(
        ss_a.as_bytes(),
        ss_b.as_bytes(),
        "different randomness must yield different shared secrets"
    );
}

// ─── SHA-3-256 hashing ──────────────────────────────────────────────────────

/// SHA-3-256 produces consistent output and is used to combine shared secrets
/// in the hybrid key exchange: SHA-3-256(x25519_ss || ml_kem_ss).
#[test]
fn sha3_256_hybrid_secret_combination() {
    let x25519_ss = [0x11u8; 32];
    let ml_kem_ss = [0x22u8; 32];

    let mut combined = [0u8; 64];
    combined[..32].copy_from_slice(&x25519_ss);
    combined[32..].copy_from_slice(&ml_kem_ss);

    let digest_a = sha3_256(&combined);
    let digest_b = sha3_256(&combined);

    assert_eq!(
        digest_a.as_bytes(),
        digest_b.as_bytes(),
        "SHA-3-256 must be deterministic"
    );

    // Swapping the order should produce a different digest.
    let mut swapped = [0u8; 64];
    swapped[..32].copy_from_slice(&ml_kem_ss);
    swapped[32..].copy_from_slice(&x25519_ss);

    let digest_swapped = sha3_256(&swapped);
    assert_ne!(
        digest_a.as_bytes(),
        digest_swapped.as_bytes(),
        "order of inputs must affect the digest"
    );
}

// ─── The QUIC handshake refuses ─────────────────────────────────────────────

/// Called from another crate, as a product would: no keys come out of the
/// QUIC key schedule, whatever goes in.
#[test]
fn quic_key_schedule_refuses() {
    for psk in [None, Some(&[0xFF; 32])] {
        let mut ks = TlsKeySchedule::new(psk);
        assert_eq!(
            ks.derive_handshake_secrets(&[0xAB; 32], &[0xCD; 32]),
            Err(NetError::CryptoUnavailable)
        );
        assert_eq!(
            ks.derive_application_secrets(&[0xCD; 32]),
            Err(NetError::CryptoUnavailable)
        );
        assert!(!ks.handshake_derived());
        assert!(!ks.app_derived());
    }
}

/// A ClientHello is refused even with a real ML-KEM-768 key share.
#[test]
fn quic_handshake_refuses_a_real_key_share() {
    let keypair = ml_kem_768_keygen(&[0x5D; 64]).expect("ML-KEM keygen");
    let mut ml_kem_pk = [0u8; ML_KEM_768_PK_LEN];
    ml_kem_pk.copy_from_slice(keypair.public_key.as_bytes());

    let mut client = TlsHandshake::new(TlsRole::Client, CipherSuite::Aes256Gcm);
    client.set_our_key_share(HybridKeyShare::new([0x44; 32], ml_kem_pk));
    assert_eq!(
        client.generate_client_hello(),
        Err(NetError::CryptoUnavailable)
    );
    assert_eq!(client.state(), TlsHandshakeState::Idle);
}

// ─── AES-256-GCM encrypt/decrypt ────────────────────────────────────────────

/// Key and nonce for one direction, bound to `secret` by SHA-3-256.
fn direction_key(secret: &[u8; 32], label: &[u8]) -> (Aes256Gcm, GcmNonce) {
    let derive = |purpose: &[u8]| *sha3_256(&[label, purpose, secret].concat()).as_bytes();
    let key = AesKey::from_slice(&derive(b"key")).expect("32-byte key");
    let nonce = GcmNonce::from_slice(&derive(b"iv")[..12]).expect("12-byte nonce");
    (Aes256Gcm::new(key), nonce)
}

/// A tampered ciphertext fails authentication.
#[test]
fn aes_gcm_tamper_detection_with_derived_keys() {
    let (cipher, nonce) = direction_key(&[0xEE; 32], b"server");
    let plaintext = b"sensitive payload";
    let aad = b"header";
    let mut ciphertext = vec![0u8; plaintext.len()];
    let tag = cipher
        .encrypt(&nonce, aad, plaintext, &mut ciphertext)
        .expect("encrypt");
    ciphertext[0] ^= 0xFF;

    let mut decrypted = vec![0u8; ciphertext.len()];
    assert!(
        cipher
            .decrypt(&nonce, aad, &ciphertext, &tag, &mut decrypted)
            .is_err(),
        "tampered ciphertext must fail authentication"
    );
}

// ─── Key exchange, then encrypted transfer ──────────────────────────────────

/// Both sides reach the same keys from ML-KEM-768 and a simulated X25519
/// secret, and AES-256-GCM carries data in both directions.
#[test]
fn key_exchange_then_encrypted_transfer() {
    let mut seed = [0u8; 64];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(0x73).wrapping_add(0x29);
    }
    let keypair = ml_kem_768_keygen(&seed).expect("keygen");
    let (ct, ss_server) = ml_kem_768_encaps(&keypair.public_key, &[0xDD; 32]).expect("encaps");
    let ss_client = ml_kem_768_decaps(&keypair.secret_key, &ct).expect("decaps");

    let x25519_ss = [0x99u8; 32];
    let combine = |ml_kem: &[u8]| *sha3_256(&[ml_kem, &x25519_ss].concat()).as_bytes();
    let server_secret = combine(ss_server.as_bytes());
    let client_secret = combine(ss_client.as_bytes());

    let messages: [(&[u8], &[u8]); 2] = [
        (b"client", b"inference request: model=resnet50, batch=1"),
        (b"server", b"inference result: class=cat, confidence=0.97"),
    ];
    for (label, message) in messages {
        let (sender, receiver) = if label == b"client" {
            (&client_secret, &server_secret)
        } else {
            (&server_secret, &client_secret)
        };
        let aad = b"quic-1rtt";
        let (cipher, nonce) = direction_key(sender, label);
        let mut ciphertext = vec![0u8; message.len()];
        let tag = cipher
            .encrypt(&nonce, aad, message, &mut ciphertext)
            .expect("encrypt");
        assert_ne!(ciphertext, message);

        let (decipher, nonce) = direction_key(receiver, label);
        let mut decrypted = vec![0u8; ciphertext.len()];
        decipher
            .decrypt(&nonce, aad, &ciphertext, &tag, &mut decrypted)
            .expect("decrypt");
        assert_eq!(decrypted, message);
    }
}

// ─── HybridKeyShare / HybridServerShare encode-decode with real ML-KEM keys ─

/// Verify that HybridKeyShare encode/decode works with a real ML-KEM-768
/// public key (not just synthetic test bytes).
#[test]
fn hybrid_key_share_with_real_ml_kem_pk() {
    let mut seed = [0u8; 64];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(0x41);
    }
    let keypair = ml_kem_768_keygen(&seed).expect("keygen");

    let pk_bytes = keypair.public_key.as_bytes();
    let mut ml_kem_pk = [0u8; ML_KEM_768_PK_LEN];
    ml_kem_pk.copy_from_slice(pk_bytes);

    let x25519_pk = [0x33u8; 32];
    let share = HybridKeyShare::new(x25519_pk, ml_kem_pk);

    let encoded = share.encode();
    let decoded = HybridKeyShare::decode(&encoded).expect("decode should succeed");

    assert_eq!(decoded.x25519_pk(), &x25519_pk);
    assert_eq!(decoded.ml_kem_pk(), &ml_kem_pk);
}

/// Verify that HybridServerShare encode/decode works with a real ML-KEM-768
/// ciphertext.
#[test]
fn hybrid_server_share_with_real_ml_kem_ct() {
    let mut seed = [0u8; 64];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(0x53);
    }
    let keypair = ml_kem_768_keygen(&seed).expect("keygen");

    let encaps_rand = [0xCCu8; 32];
    let (ciphertext, _ss) = ml_kem_768_encaps(&keypair.public_key, &encaps_rand).expect("encaps");

    let ct_bytes = ciphertext.as_bytes();
    let mut ml_kem_ct = [0u8; ML_KEM_768_CT_LEN];
    ml_kem_ct.copy_from_slice(ct_bytes);

    let x25519_pk = [0x66u8; 32];
    let server_share = HybridServerShare::new(x25519_pk, ml_kem_ct);

    let encoded = server_share.encode();
    let decoded = HybridServerShare::decode(&encoded).expect("decode should succeed");

    assert_eq!(decoded.x25519_pk(), &x25519_pk);
    assert_eq!(decoded.ml_kem_ct(), &ml_kem_ct);
}
