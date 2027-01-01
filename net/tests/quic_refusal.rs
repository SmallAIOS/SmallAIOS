// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! QUIC as a product build sees it. Integration tests link the crate without
//! `cfg(test)`, so none of the stand-ins may answer here.
#![cfg(feature = "quic")]

use smallaios_net::quic::connection::{Connection, ConnectionRole, ConnectionState};
use smallaios_net::quic::key_update::KeyUpdateManager;
use smallaios_net::quic::packet::{LongHeader, PacketType, QuicVersion};
use smallaios_net::quic::protection::{
    aead_decrypt, aead_encrypt, apply_header_protection, remove_header_protection, CipherSuite,
    EncryptionLevel, PacketProtectionKeys,
};
use smallaios_net::quic::{
    ConnectionIdManager, HybridKeyShare, HybridServerShare, MigrationManager, QuicEndpoint,
    RetryToken, TlsHandshake, TlsKeySchedule, TlsRole, TransportParameters, ZenohQuicTransport,
};
use smallaios_net::NetError::CryptoUnavailable;

#[path = "test_vectors/quic_refusal.rs"]
mod made_up;

fn keys() -> PacketProtectionKeys {
    PacketProtectionKeys::new(
        &made_up::KEY,
        &made_up::IV,
        &made_up::HEADER_KEY,
        CipherSuite::Aes256Gcm,
    )
}

#[test]
fn the_error_names_the_reason() {
    assert_eq!(
        CryptoUnavailable.to_string(),
        "unsupported: QUIC has no cryptographic protection"
    );
}

#[test]
fn packet_protection_is_refused_and_writes_nothing() {
    let mut out = [0u8; 64];
    assert_eq!(
        aead_encrypt(&keys(), 1, b"aad", b"secret", &mut out),
        Err(CryptoUnavailable)
    );
    assert_eq!(
        aead_decrypt(&keys(), 1, b"aad", &[0; 32], &mut out),
        Err(CryptoUnavailable)
    );
    assert_eq!(out, [0u8; 64]);
}

#[test]
fn header_protection_is_refused_and_changes_nothing() {
    let (mut first, mut number) = (0xC3, [1, 2, 3, 4]);
    for operation in [apply_header_protection, remove_header_protection] {
        assert_eq!(
            operation(&[9; 16], &[7; 16], &mut first, &mut number),
            Err(CryptoUnavailable)
        );
    }
    assert_eq!((first, number), (0xC3, [1, 2, 3, 4]));
}

#[test]
fn key_schedule_is_refused() {
    let mut schedule = TlsKeySchedule::new(None);
    assert_eq!(
        schedule.derive_handshake_secrets(&[1; 32], &[2; 32]),
        Err(CryptoUnavailable)
    );
    assert_eq!(
        schedule.derive_application_secrets(&[2; 32]),
        Err(CryptoUnavailable)
    );
    for level in [EncryptionLevel::Handshake, EncryptionLevel::OneRtt] {
        assert!(schedule
            .protection_keys(level, TlsRole::Client, CipherSuite::Aes256Gcm)
            .is_err());
    }
    assert_eq!(
        KeyUpdateManager::derive_next_keys(&keys(), CipherSuite::Aes256Gcm),
        Err(CryptoUnavailable)
    );
}

#[test]
fn tls_handshake_is_refused_on_both_sides() {
    let mut client = TlsHandshake::new(TlsRole::Client, CipherSuite::Aes256Gcm);
    client.set_our_key_share(HybridKeyShare::new([1; 32], [2; 1184]));
    assert_eq!(client.generate_client_hello(), Err(CryptoUnavailable));
    assert_eq!(
        client.process_server_hello(&[2, 0, 0, 0], [3; 32]),
        Err(CryptoUnavailable)
    );
    assert_eq!(client.complete_handshake(), Err(CryptoUnavailable));
    assert!(!client.is_complete());

    let mut server = TlsHandshake::new(TlsRole::Server, CipherSuite::Aes256Gcm);
    assert_eq!(
        server.generate_server_hello(HybridServerShare::new([1; 32], [2; 1088]), [3; 32]),
        Err(CryptoUnavailable)
    );
    assert!(!server.is_complete());
}

#[test]
fn no_connection_is_opened() {
    let mut client = QuicEndpoint::client(TransportParameters::default());
    assert_eq!(client.connect(b"l", b"r", 0), Err(CryptoUnavailable));
    assert_eq!(client.connection_count(), 0);

    let mut zenoh = ZenohQuicTransport::new_client(TransportParameters::default());
    assert_eq!(
        zenoh.open_session(b"quic://192.0.2.1:7447", 0),
        Err(CryptoUnavailable)
    );
    assert_eq!(zenoh.total_sessions(), 0);

    let mut raw = Connection::new(ConnectionRole::Client, TransportParameters::default()).unwrap();
    assert_eq!(raw.start_handshake(0), Err(CryptoUnavailable));
    assert_eq!(raw.complete_handshake(0), Err(CryptoUnavailable));
    assert_eq!(raw.state(), ConnectionState::Idle);
}

#[test]
fn no_connection_is_accepted() {
    let mut server = QuicEndpoint::server(TransportParameters::default());
    let initial = LongHeader {
        packet_type: PacketType::Initial,
        version: QuicVersion(1),
        dcid: vec![1; 8],
        scid: vec![2; 8],
        packet_number: 0,
        pn_length: 1,
        token: vec![],
        payload_length: 1,
    };
    let mut packet = [0u8; 256];
    let length = initial.encode(&mut packet).unwrap();
    assert_eq!(
        server.receive(&packet[..length], b"l", b"r", 0),
        Err(CryptoUnavailable)
    );
    assert_eq!(server.connection_count(), 0);
    assert!(server.poll_events().is_empty());
}

#[test]
fn values_that_must_be_random_are_refused() {
    let mut ids = ConnectionIdManager::new(8).unwrap();
    assert_eq!(ids.generate_local_cid().err(), Some(CryptoUnavailable));

    let mut migration = MigrationManager::new();
    migration.set_initial_path(b"l", b"r");
    assert_eq!(
        migration.initiate_migration(b"l", b"r2", 0),
        Err(CryptoUnavailable)
    );
    assert!(migration.on_packet_from_new_address(b"l", b"r3"));
    assert_eq!(
        migration.generate_challenge_for_pending(0),
        Err(CryptoUnavailable)
    );
}

#[test]
fn unauthenticated_retry_token_is_refused() {
    let forged = RetryToken {
        odcid: vec![1; 8],
        client_addr: vec![192, 0, 2, 1],
        issued_at_us: 0,
    };
    assert_eq!(forged.is_valid(1, &[192, 0, 2, 1]), Err(CryptoUnavailable));
}
