// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Client handshake state machine (RFC 8446 §4) — Phase 4 of
//! `tls-tcp-client-v1`, design.md D7.
//!
//! The driver is a synchronous, I/O-free state machine. The
//! integration layer (Phase 7's `TcpTlsStream`) owns the socket:
//! it sends [`ClientHandshake::new`]'s initial flight, then feeds
//! every received byte through [`ClientHandshake::push`] and
//! writes back whatever bytes `push` returns, until the status
//! turns [`HandshakeStatus::Complete`]. No `async`, no executor.
//!
//! ```text
//! ExpectServerHello ──► ExpectEncryptedExtensions ──►
//! ExpectCertificate ──► ExpectCertificateVerify ──►
//! ExpectFinished ──► Complete
//! ```
//!
//! Refused mid-handshake (v1 scope): HelloRetryRequest (D7),
//! TLS 1.2 selection anywhere (spec: version pinning).
//! A well-formed initial CertificateRequest receives an empty Certificate;
//! client credentials and post-handshake authentication remain unsupported.
//!
//! Certificate-chain validation is delegated through the
//! [`ServerCertVerifier`] seam (`crate::cert`) — the wire parsing
//! and CertificateVerify transcript-signature check happen here;
//! X.509 structure/chain/hostname checks are Phase 5's
//! `TrustStoreVerifier`.

use super::certificate_msg::{
    parse_certificate, parse_certificate_verify, verify_certificate_verify,
};
use super::certificate_request::validate_initial_certificate_request;
use super::client_hello::{build_client_hello, ClientHelloInput, ClientHelloKeyShare};
use super::encrypted_extensions::parse_encrypted_extensions;
use super::finished::{build_finished, check_verify_data, parse_finished};
use super::key_schedule::{HashAlg, KeySchedule, TrafficKeys, TranscriptHash};
use super::server_hello::parse_server_hello;
use super::{extensions::named_group, HandshakeHeader, HandshakeType};
use crate::cert::{LeafPublicKey, ServerCertVerifier};
use crate::record::{
    self, build_plaintext_record, CipherSuite, ContentType, RecordHeader, RECORD_HEADER_LEN,
};
use crate::{Result, TlsClientError};
use alloc::vec::Vec;
use smallaios_security::crypto::ml_kem::{
    ml_kem_768_decaps, ml_kem_768_keygen, MlKemCiphertext, MlKemKeyPair, ML_KEM_768_CT_LEN,
    ML_KEM_768_PK_LEN,
};
use smallaios_security::crypto::x25519::{
    x25519_dh, x25519_keygen, X25519KeyPair, X25519PublicKey,
};

/// ServerHello.random sentinel that turns the message into a
/// HelloRetryRequest (RFC 8446 §4.1.3) = SHA-256("HelloRetryRequest").
/// v1 refuses HRR per design.md D7; a unit test pins this constant
/// to the live SHA-256 implementation.
pub(crate) const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// Alert description `protocol_version` (RFC 8446 §6.2).
const ALERT_PROTOCOL_VERSION: u8 = 70;

/// Maximum number of unencrypted middlebox-compatibility
/// ChangeCipherSpec records tolerated per handshake (RFC 8446 §5
/// says drop them; we additionally bound how much of that junk we
/// tolerate so a peer cannot stream CCS records indefinitely).
const MAX_CCS_RECORDS: u8 = 2;

/// Cap on the claimed 24-bit length of a Certificate message.
/// Real chains can be tens of KiB (several certificates plus
/// per-entry extensions), so this cap is generous.
const MAX_CERTIFICATE_MSG_LEN: usize = 128 * 1024;

/// Cap on the claimed 24-bit length of every other handshake
/// message. ServerHello/EncryptedExtensions/CertificateVerify/
/// Finished are all well under a few KiB in practice; 32 KiB
/// leaves slack without letting a forged header pin multiple
/// records' worth of heap (see `drain_messages`).
const MAX_HANDSHAKE_MSG_LEN: usize = 32 * 1024;

/// Operator-facing handshake policy (subset of the `immudb.toml`
/// `tls.*` surface that Phase 4 consumes).
#[derive(Debug, Clone, Copy)]
pub struct ClientConfig<'a> {
    /// SNI hostname; `None` for IP-literal endpoints (RFC 6066 §3).
    pub server_name: Option<&'a str>,
    /// When true, offer X25519+ML-KEM-768 first and refuse a
    /// classical reply with `PqcDowngrade` (design.md D3).
    pub require_pqc: bool,
    /// Offer only ALPN `h2` and require it before completing the handshake.
    /// False omits ALPN and rejects an unsolicited selection.
    pub require_alpn_h2: bool,
}

/// Caller-supplied entropy. The driver is `#![no_std]` and does not
/// bake in a CSPRNG; the integration layer draws these from
/// `security::crypto::csprng`.
pub struct ClientEntropy {
    /// ClientHello.random.
    pub client_random: [u8; 32],
    /// X25519 ephemeral key seed.
    pub x25519_seed: [u8; 32],
    /// ML-KEM-768 keypair seed — consumed only when `require_pqc`.
    pub ml_kem_seed: [u8; 64],
}

/// Where the handshake stands after a `push` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeStatus {
    /// Keep reading from the peer and calling `push`.
    InProgress,
    /// Handshake done — application keys are available.
    Complete,
}

/// Output of one `push` call.
#[derive(Debug)]
pub struct Push {
    /// Bytes the integration layer must write to the socket
    /// before reading further (empty when nothing to send).
    pub send: Vec<u8>,
    pub status: HandshakeStatus,
}

/// Application-traffic keys for the data phase, handed to the
/// record loop once the handshake completes.
pub struct AppKeys {
    pub suite: CipherSuite,
    pub client: TrafficKeys,
    pub server: TrafficKeys,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    ExpectServerHello,
    ExpectEncryptedExtensions,
    ExpectCertificate,
    ExpectCertificateVerify,
    ExpectFinished,
    Complete,
    Failed,
}

enum KeyExchange {
    Classical(X25519KeyPair),
    // Boxed: an ML-KEM-768 keypair is ~3.6 KiB.
    Hybrid(X25519KeyPair, alloc::boxed::Box<MlKemKeyPair>),
}

/// The client-side handshake state machine.
pub struct ClientHandshake<'a, V: ServerCertVerifier> {
    state: State,
    require_pqc: bool,
    require_alpn_h2: bool,
    certificate_requested: bool,
    server_name: Option<&'a str>,
    verifier: &'a V,
    kx: KeyExchange,
    /// Raw ClientHello message (transcript seed — the transcript
    /// hash can only start once the ServerHello fixes the suite).
    client_hello: Vec<u8>,
    /// Unconsumed socket bytes.
    inbuf: Vec<u8>,
    /// Reassembly buffer for handshake messages spanning records.
    hs_buf: Vec<u8>,
    suite: Option<CipherSuite>,
    transcript: Option<TranscriptHash>,
    schedule: Option<KeySchedule>,
    /// Server handshake-traffic keys + record sequence number.
    server_keys: Option<TrafficKeys>,
    read_seq: u64,
    /// Unencrypted CCS records seen so far (bounded by
    /// [`MAX_CCS_RECORDS`]).
    ccs_count: u8,
    /// Leaf public key returned by the chain verifier.
    leaf_key: Option<LeafPublicKey>,
    /// Transcript-Hash(CH..Certificate) for CertificateVerify.
    hash_at_cert: Vec<u8>,
    /// Transcript-Hash(CH..CertificateVerify) for server Finished.
    hash_at_cv: Vec<u8>,
    sni_acked: bool,
}

impl<'a, V: ServerCertVerifier> ClientHandshake<'a, V> {
    /// Start a handshake: returns the driver and the initial
    /// flight (the ClientHello record) to write to the socket.
    pub fn new(
        config: ClientConfig<'a>,
        entropy: &ClientEntropy,
        verifier: &'a V,
    ) -> Result<(Self, Vec<u8>)> {
        let x25519 = x25519_keygen(&entropy.x25519_seed);
        let (kx, groups, share): (KeyExchange, &[u16], Vec<u8>) = if config.require_pqc {
            let ml_kem =
                ml_kem_768_keygen(&entropy.ml_kem_seed).map_err(|_| TlsClientError::KeyExchange)?;
            // draft-ietf-tls-ecdhe-mlkem X25519MLKEM768 ordering:
            // ML-KEM-768 encapsulation key first, then X25519.
            let mut share = Vec::with_capacity(ML_KEM_768_PK_LEN + 32);
            share.extend_from_slice(ml_kem.public_key.as_bytes());
            share.extend_from_slice(x25519.public_key.as_bytes());
            (
                KeyExchange::Hybrid(x25519, alloc::boxed::Box::new(ml_kem)),
                &[named_group::X25519_MLKEM768, named_group::X25519],
                share,
            )
        } else {
            let share = x25519.public_key.as_bytes().to_vec();
            (
                KeyExchange::Classical(x25519),
                &[named_group::X25519],
                share,
            )
        };
        let primary_group = groups[0];
        let suites = [
            CipherSuite::Aes256GcmSha384,
            CipherSuite::ChaCha20Poly1305Sha256,
        ];
        let client_hello = build_client_hello(&ClientHelloInput {
            random: entropy.client_random,
            server_name: config.server_name,
            require_alpn_h2: config.require_alpn_h2,
            cipher_suites: &suites,
            supported_groups: groups,
            key_share: ClientHelloKeyShare {
                group: primary_group,
                public_key: &share,
            },
        })?;
        let flight = build_plaintext_record(ContentType::Handshake, &client_hello)?;
        Ok((
            Self {
                state: State::ExpectServerHello,
                require_pqc: config.require_pqc,
                require_alpn_h2: config.require_alpn_h2,
                certificate_requested: false,
                server_name: config.server_name,
                verifier,
                kx,
                client_hello,
                inbuf: Vec::new(),
                hs_buf: Vec::new(),
                suite: None,
                transcript: None,
                schedule: None,
                server_keys: None,
                read_seq: 0,
                ccs_count: 0,
                leaf_key: None,
                hash_at_cert: Vec::new(),
                hash_at_cv: Vec::new(),
                sni_acked: false,
            },
            flight,
        ))
    }

    /// Feed bytes received from the peer. Returns bytes to send
    /// back (the client Finished flight, once the server flight
    /// verifies) and the handshake status.
    pub fn push(&mut self, incoming: &[u8]) -> Result<Push> {
        if self.state == State::Failed {
            return Err(TlsClientError::BadHandshake);
        }
        if self.state == State::Complete {
            return Ok(Push {
                send: Vec::new(),
                status: HandshakeStatus::Complete,
            });
        }
        self.inbuf.extend_from_slice(incoming);
        let mut send = Vec::new();
        let result = self.drain_records(&mut send);
        if let Err(e) = result {
            self.state = State::Failed;
            return Err(e);
        }
        Ok(Push {
            send,
            status: if self.state == State::Complete {
                HandshakeStatus::Complete
            } else {
                HandshakeStatus::InProgress
            },
        })
    }

    /// Negotiated cipher suite (after ServerHello).
    pub fn suite(&self) -> Option<CipherSuite> {
        self.suite
    }

    /// Whether the server acknowledged our SNI in
    /// EncryptedExtensions.
    pub fn sni_acked(&self) -> bool {
        self.sni_acked
    }

    /// Application-traffic keys; only once `Complete`.
    pub fn app_keys(&self) -> Result<AppKeys> {
        if self.state != State::Complete {
            return Err(TlsClientError::BadHandshake);
        }
        let suite = self.suite.ok_or(TlsClientError::BadHandshake)?;
        let ks = self.schedule.as_ref().ok_or(TlsClientError::BadHandshake)?;
        Ok(AppKeys {
            suite,
            client: ks.traffic_keys(ks.client_ap_traffic_secret()?)?,
            server: ks.traffic_keys(ks.server_ap_traffic_secret()?)?,
        })
    }

    /// Bytes received after the handshake finished (e.g. a
    /// NewSessionTicket flight coalesced into the same TCP
    /// segment). The record loop takes ownership of these.
    pub fn take_residual(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.inbuf)
    }

    // ── internals ─────────────────────────────────────────────

    fn drain_records(&mut self, send: &mut Vec<u8>) -> Result<()> {
        loop {
            if self.state == State::Complete {
                return Ok(());
            }
            if self.inbuf.len() < RECORD_HEADER_LEN {
                return Ok(());
            }
            let header = RecordHeader::parse(&self.inbuf[..RECORD_HEADER_LEN])?;
            let total = RECORD_HEADER_LEN + header.length as usize;
            if self.inbuf.len() < total {
                return Ok(());
            }
            let record: Vec<u8> = self.inbuf.drain(..total).collect();
            self.process_record(header, &record, send)?;
            self.drain_messages(send)?;
        }
    }

    fn process_record(
        &mut self,
        header: RecordHeader,
        record: &[u8],
        _send: &mut Vec<u8>,
    ) -> Result<()> {
        match header.content_type {
            // Middlebox-compatibility ChangeCipherSpec — RFC 8446
            // §5: drop unencrypted CCS received during the
            // handshake, but only the genuine compatibility form
            // (exactly one payload byte, value 0x01); any other
            // length or value is a protocol violation. Tolerance is
            // also capped at MAX_CCS_RECORDS so a peer cannot
            // stream junk CCS records at us indefinitely.
            ContentType::ChangeCipherSpec => {
                if record[RECORD_HEADER_LEN..] != [0x01] {
                    return Err(TlsClientError::BadHandshake);
                }
                self.ccs_count += 1;
                if self.ccs_count > MAX_CCS_RECORDS {
                    return Err(TlsClientError::BadHandshake);
                }
                Ok(())
            }
            ContentType::Alert if self.server_keys.is_none() => {
                // Plaintext alert during the first flight (e.g.
                // handshake_failure). Surface as handshake failure,
                // except protocol_version: a server without TLS 1.3
                // answers our 1.3-only ClientHello with it, and that
                // fails the same way on every attempt (design.md D9:
                // `Version`, not the retryable `BadHandshake`).
                Err(match record[RECORD_HEADER_LEN..] {
                    [_, ALERT_PROTOCOL_VERSION] => TlsClientError::Version,
                    _ => TlsClientError::BadHandshake,
                })
            }
            ContentType::Handshake if self.server_keys.is_none() => {
                // Plaintext handshake record (ServerHello flight).
                //
                // Deliberate deviation, on record: RFC 8446 §5.1
                // says receivers MUST NOT pay attention to
                // legacy_record_version ("MUST be ignored for all
                // purposes"), but no conformant TLS 1.3 peer sends
                // anything other than 0x0303 here, so we pin it
                // defensively and reject everything else — it
                // shrinks the unauthenticated parsing surface at
                // zero interop cost.
                header.enforce_legacy_version()?;
                self.hs_buf.extend_from_slice(&record[RECORD_HEADER_LEN..]);
                Ok(())
            }
            ContentType::ApplicationData => {
                // Encrypted record. Keys must exist by now.
                let keys = self
                    .server_keys
                    .as_ref()
                    .ok_or(TlsClientError::BadHandshake)?;
                let suite = self.suite.ok_or(TlsClientError::BadHandshake)?;
                let (inner_type, plaintext) =
                    record::open(suite, &keys.key, &keys.iv, self.read_seq, record)?;
                self.read_seq += 1;
                match inner_type {
                    ContentType::Handshake => {
                        self.hs_buf.extend_from_slice(&plaintext);
                        Ok(())
                    }
                    ContentType::Alert => Err(TlsClientError::BadHandshake),
                    _ => Err(TlsClientError::BadHandshake),
                }
            }
            _ => Err(TlsClientError::BadHandshake),
        }
    }

    fn drain_messages(&mut self, send: &mut Vec<u8>) -> Result<()> {
        loop {
            if self.hs_buf.len() < HandshakeHeader::LEN {
                return Ok(());
            }
            let header = HandshakeHeader::parse(&self.hs_buf)?;
            // DoS bound: cap the claimed 24-bit length BEFORE the
            // reassembly buffer is allowed to grow toward it. A
            // forged header can claim up to 16 MiB and would
            // otherwise make us accumulate records on the no_std
            // kernel heap during the unauthenticated phase.
            // Certificate is the only legitimately large message
            // (a real chain can be tens of KiB), so it gets a
            // wider cap than everything else.
            let cap = match header.msg_type {
                HandshakeType::Certificate => MAX_CERTIFICATE_MSG_LEN,
                _ => MAX_HANDSHAKE_MSG_LEN,
            };
            if header.length as usize > cap {
                return Err(TlsClientError::BadHandshake);
            }
            let total = HandshakeHeader::LEN + header.length as usize;
            if self.hs_buf.len() < total {
                return Ok(());
            }
            let msg: Vec<u8> = self.hs_buf.drain(..total).collect();
            self.process_message(header.msg_type, &msg, send)?;
            if self.state == State::Complete {
                return Ok(());
            }
        }
    }

    fn process_message(
        &mut self,
        msg_type: HandshakeType,
        msg: &[u8],
        send: &mut Vec<u8>,
    ) -> Result<()> {
        match (self.state, msg_type) {
            (State::ExpectServerHello, HandshakeType::ServerHello) => self.on_server_hello(msg),
            (State::ExpectEncryptedExtensions, HandshakeType::EncryptedExtensions) => {
                let ee = parse_encrypted_extensions(msg)?;
                if ee.alpn_h2 != self.require_alpn_h2 {
                    return Err(TlsClientError::BadHandshake);
                }
                self.sni_acked = ee.sni_acked;
                self.transcript_update(msg);
                self.state = State::ExpectCertificate;
                Ok(())
            }
            (State::ExpectCertificate, HandshakeType::CertificateRequest) => {
                if self.certificate_requested {
                    return Err(TlsClientError::BadHandshake);
                }
                validate_initial_certificate_request(msg)?;
                self.certificate_requested = true;
                self.transcript_update(msg);
                Ok(())
            }
            (State::ExpectCertificate, HandshakeType::Certificate) => {
                let cert_msg = parse_certificate(msg)?;
                self.leaf_key = Some(
                    self.verifier
                        .verify_chain(&cert_msg.certs, self.server_name)?,
                );
                self.transcript_update(msg);
                self.hash_at_cert = self.transcript_current();
                self.state = State::ExpectCertificateVerify;
                Ok(())
            }
            (State::ExpectCertificateVerify, HandshakeType::CertificateVerify) => {
                let cv = parse_certificate_verify(msg)?;
                let leaf_key = self.leaf_key.as_ref().ok_or(TlsClientError::BadHandshake)?;
                verify_certificate_verify(&cv, leaf_key, &self.hash_at_cert)?;
                self.transcript_update(msg);
                self.hash_at_cv = self.transcript_current();
                self.state = State::ExpectFinished;
                Ok(())
            }
            (State::ExpectFinished, HandshakeType::Finished) => self.on_server_finished(msg, send),
            // Anything else is out of order for this state machine
            // (incl. HelloRetryRequest-triggered second ServerHello,
            // NewSessionTicket before Finished, KeyUpdate during
            // handshake).
            _ => Err(TlsClientError::BadHandshake),
        }
    }

    fn on_server_hello(&mut self, msg: &[u8]) -> Result<()> {
        // With `require_pqc` the hybrid share was already sent, so a
        // HelloRetryRequest asks for the classical group instead: this is
        // how a real classical-only server refuses hybrid. Its key_share
        // has no public key, so the parser below would report the
        // retryable `BadHandshake` for a deterministic downgrade.
        const RANDOM: usize = HandshakeHeader::LEN + 2;
        if self.require_pqc && msg.get(RANDOM..RANDOM + 32) == Some(&HRR_RANDOM[..]) {
            return Err(TlsClientError::PqcDowngrade);
        }
        let sh = parse_server_hello(msg)?;
        // RFC 8446 §4.1.3: legacy_session_id_echo MUST echo the
        // ClientHello's legacy_session_id, and a client MUST abort
        // on a mismatch. This client always sends an EMPTY
        // legacy_session_id (see client_hello.rs), so any non-empty
        // echo is a violation.
        if !sh.session_id_echo.is_empty() {
            return Err(TlsClientError::BadHandshake);
        }
        // Downgrade-sentinel note: the RFC 8446 §4.1.3 "DOWNGRD"
        // check on the last 8 bytes of ServerHello.random protects
        // clients that are willing to negotiate TLS 1.2 or below.
        // It is deliberately omitted here: this client pins
        // supported_versions to 0x0304 (parse_server_hello aborts
        // on anything else) and never offers a lower version, which
        // structurally subsumes the sentinel check — a downgraded
        // ServerHello cannot get past the version pinning. Anyone
        // adding TLS 1.2 fallback later MUST add the sentinel check
        // here.
        //
        // HelloRetryRequest is a ServerHello whose random is the
        // fixed SHA-256("HelloRetryRequest") sentinel — refused in
        // v1 (design.md D7).
        if sh.random == HRR_RANDOM {
            return Err(TlsClientError::BadHandshake);
        }
        // Group policy (design.md D3 + spec scenario "Hybrid
        // required and server picks classical → reject").
        let ecdhe: Vec<u8> = match (&self.kx, sh.key_share_group) {
            (KeyExchange::Hybrid(x, mlkem), g) if g == named_group::X25519_MLKEM768 => {
                // Server share: ML-KEM-768 ciphertext || X25519 pk
                // (draft-ietf-tls-ecdhe-mlkem ordering). Shared
                // secret: ML-KEM ss || X25519 ss.
                if sh.key_share_public.len() != ML_KEM_768_CT_LEN + 32 {
                    return Err(TlsClientError::KeyExchange);
                }
                let mut ct = [0u8; ML_KEM_768_CT_LEN];
                ct.copy_from_slice(&sh.key_share_public[..ML_KEM_768_CT_LEN]);
                let ml_kem_ss =
                    ml_kem_768_decaps(&mlkem.secret_key, &MlKemCiphertext::from_bytes(ct))
                        .map_err(|_| TlsClientError::KeyExchange)?;
                let mut server_x = [0u8; 32];
                server_x.copy_from_slice(&sh.key_share_public[ML_KEM_768_CT_LEN..]);
                let x_ss = x25519_dh(&x.secret_key, &X25519PublicKey::from_bytes(server_x))
                    .map_err(|_| TlsClientError::KeyExchange)?;
                let mut ss = Vec::with_capacity(64);
                ss.extend_from_slice(ml_kem_ss.as_bytes());
                ss.extend_from_slice(&x_ss);
                ss
            }
            (KeyExchange::Hybrid(..), _) => {
                // Operator demanded PQC; server picked a classical
                // group.
                return Err(TlsClientError::PqcDowngrade);
            }
            (KeyExchange::Classical(x), g) if g == named_group::X25519 => {
                if sh.key_share_public.len() != 32 {
                    return Err(TlsClientError::KeyExchange);
                }
                let mut server_x = [0u8; 32];
                server_x.copy_from_slice(&sh.key_share_public);
                x25519_dh(&x.secret_key, &X25519PublicKey::from_bytes(server_x))
                    .map_err(|_| TlsClientError::KeyExchange)?
                    .to_vec()
            }
            (KeyExchange::Classical(_), _) => {
                // We never offered that group.
                return Err(TlsClientError::BadHandshake);
            }
        };
        debug_assert!(self.require_pqc == matches!(self.kx, KeyExchange::Hybrid(..)));

        // Suite fixed — start the transcript and the schedule.
        let alg = HashAlg::for_suite(sh.cipher_suite);
        let mut transcript = TranscriptHash::new(alg);
        transcript.update(&self.client_hello);
        transcript.update(msg);
        let mut schedule = KeySchedule::new(alg);
        schedule.derive_handshake_secrets(&ecdhe, &transcript.current())?;
        self.server_keys = Some(schedule.traffic_keys(schedule.server_hs_traffic_secret()?)?);
        self.read_seq = 0;
        self.suite = Some(sh.cipher_suite);
        self.transcript = Some(transcript);
        self.schedule = Some(schedule);
        // RFC 8446 §5.1 key-change boundary: ServerHello is the
        // last plaintext handshake message — everything after it
        // travels under the handshake keys just installed. Any
        // bytes still sitting in the reassembly buffer arrived in
        // plaintext records coalesced past the ServerHello and must
        // not be processed as if they had been protected.
        if !self.hs_buf.is_empty() {
            return Err(TlsClientError::BadHandshake);
        }
        self.state = State::ExpectEncryptedExtensions;
        Ok(())
    }

    fn on_server_finished(&mut self, msg: &[u8], send: &mut Vec<u8>) -> Result<()> {
        let suite = self.suite.ok_or(TlsClientError::BadHandshake)?;
        let ks = self.schedule.as_mut().ok_or(TlsClientError::BadHandshake)?;
        let alg = ks.alg();

        // Task 4.8 — verify the server Finished MAC over
        // Transcript-Hash(CH..CertificateVerify).
        let received = parse_finished(msg, alg.digest_len())?;
        let expected = ks.finished_verify_data(ks.server_hs_traffic_secret()?, &self.hash_at_cv)?;
        check_verify_data(&received, &expected)?;

        // Task 4.9 — application secrets are keyed by the
        // transcript through the server Finished...
        let transcript = self
            .transcript
            .as_mut()
            .ok_or(TlsClientError::BadHandshake)?;
        transcript.update(msg);
        let hash_through_sfin = transcript.current();
        ks.derive_application_secrets(&hash_through_sfin)?;

        // RFC 8446 4.4.2: no credentials are configured, so answer an
        // initial request with empty context and empty certificate_list.
        // This message affects client Finished, but NOT application keys.
        let mut client_flight = Vec::new();
        if self.certificate_requested {
            let empty_certificate = [HandshakeType::Certificate as u8, 0, 0, 4, 0, 0, 0, 0];
            transcript.update(&empty_certificate);
            client_flight.extend_from_slice(&empty_certificate);
        }
        let client_vd =
            ks.finished_verify_data(ks.client_hs_traffic_secret()?, &transcript.current())?;
        let fin_msg = build_finished(&client_vd)?;
        client_flight.extend_from_slice(&fin_msg);
        let client_keys = ks.traffic_keys(ks.client_hs_traffic_secret()?)?;
        let sealed = record::seal(
            suite,
            &client_keys.key,
            &client_keys.iv,
            0,
            ContentType::Handshake,
            &client_flight,
        )?;
        send.extend_from_slice(&sealed);
        // Same RFC 8446 §5.1 key-change rule at the handshake's
        // end: the server Finished closes the handshake key epoch.
        // Leftover bytes in the reassembly buffer (e.g. junk
        // coalesced into the Finished record) would otherwise be
        // silently retained across the boundary — post-handshake
        // messages must arrive in their own records under the
        // application keys.
        if !self.hs_buf.is_empty() {
            return Err(TlsClientError::BadHandshake);
        }
        self.state = State::Complete;
        Ok(())
    }

    fn transcript_update(&mut self, msg: &[u8]) {
        if let Some(t) = self.transcript.as_mut() {
            t.update(msg);
        }
    }

    fn transcript_current(&self) -> Vec<u8> {
        self.transcript
            .as_ref()
            .map(|t| t.current())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::extensions::{ext_type, TLS_1_3};
    use crate::harness::{
        parse_ch_key_share, server_respond, ServerFlightOptions,
        StaticLeafVerifier as TestVerifier, LEAF_DER,
    };
    use smallaios_security::crypto::ed25519::ed25519_keygen;
    use smallaios_security::sha2::sha256;

    #[test]
    fn hrr_sentinel_is_sha256_of_label() {
        assert_eq!(HRR_RANDOM, sha256(b"HelloRetryRequest"));
    }

    // ── In-test TLS 1.3 server ────────────────────────────────
    //
    // The mock server itself (message builders, server key
    // schedule, data-phase helpers) lives in `crate::harness` —
    // one copy shared with the `test-harness` feature that
    // `container`'s transport tests consume. These tests drive
    // the client end-to-end against it: SH, EE+Certificate
    // (coalesced in one record, exercising multi-message
    // records), CertificateVerify, Finished, then verification
    // of the client Finished.

    struct RejectingVerifier;
    impl ServerCertVerifier for RejectingVerifier {
        fn verify_chain(&self, _: &[Vec<u8>], _: Option<&str>) -> Result<LeafPublicKey> {
            Err(TlsClientError::ChainUntrusted)
        }
    }

    fn build_server_hello_msg(suite: CipherSuite, group: u16, share: &[u8]) -> Vec<u8> {
        build_server_hello_custom(suite.wire_value(), Some(TLS_1_3), group, share, [0xaa; 32])
    }

    use crate::handshake::test_util::build_encrypted_extensions;
    use crate::handshake::test_util::build_server_hello as build_server_hello_custom;

    fn build_ee_msg() -> Vec<u8> {
        // EncryptedExtensions with an SNI ack.
        build_encrypted_extensions(&[(ext_type::SERVER_NAME, &[])])
    }

    fn entropy() -> ClientEntropy {
        ClientEntropy {
            client_random: [0x11; 32],
            x25519_seed: [0x22; 32],
            ml_kem_seed: [0x33; 64],
        }
    }

    fn run_e2e(suite: CipherSuite, require_pqc: bool, fragment: bool) {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();

        let mut server = server_respond(&flight, suite, &cert_kp, ServerFlightOptions::default());

        // Feed the server flight to the client — all at once, or
        // byte-by-byte to exercise the reassembly paths.
        let mut sent = Vec::new();
        let mut status = HandshakeStatus::InProgress;
        if fragment {
            for b in server.records.clone() {
                let p = client.push(&[b]).unwrap();
                sent.extend_from_slice(&p.send);
                status = p.status;
            }
        } else {
            let p = client.push(&server.records.clone()).unwrap();
            sent.extend_from_slice(&p.send);
            status = p.status;
        }
        assert_eq!(status, HandshakeStatus::Complete);
        assert_eq!(client.suite(), Some(suite));
        assert!(client.sni_acked());

        // Server verifies the client Finished (over the transcript
        // through the server Finished) and compares app keys.
        let client_keys = server
            .schedule
            .traffic_keys(server.schedule.client_hs_traffic_secret().unwrap())
            .unwrap();
        let (inner, fin_plain) =
            record::open(server.suite, &client_keys.key, &client_keys.iv, 0, &sent).unwrap();
        assert_eq!(inner, ContentType::Handshake);
        let alg = HashAlg::for_suite(suite);
        let received = parse_finished(&fin_plain, alg.digest_len()).unwrap();
        let expected = server
            .schedule
            .finished_verify_data(
                server.schedule.client_hs_traffic_secret().unwrap(),
                &server.transcript.current(),
            )
            .unwrap();
        check_verify_data(&received, &expected).unwrap();

        server
            .schedule
            .derive_application_secrets(&server.transcript.current())
            .unwrap();
        let client_app = client.app_keys().unwrap();
        let server_view_client = server
            .schedule
            .traffic_keys(server.schedule.client_ap_traffic_secret().unwrap())
            .unwrap();
        let server_view_server = server
            .schedule
            .traffic_keys(server.schedule.server_ap_traffic_secret().unwrap())
            .unwrap();
        assert_eq!(client_app.client.key, server_view_client.key);
        assert_eq!(client_app.client.iv, server_view_client.iv);
        assert_eq!(client_app.server.key, server_view_server.key);
        assert_eq!(client_app.server.iv, server_view_server.iv);
    }

    #[test]
    fn e2e_chacha20_classical() {
        run_e2e(CipherSuite::ChaCha20Poly1305Sha256, false, false);
    }

    #[test]
    fn e2e_aes256_classical() {
        run_e2e(CipherSuite::Aes256GcmSha384, false, false);
    }

    #[test]
    fn e2e_hybrid_pqc() {
        run_e2e(CipherSuite::ChaCha20Poly1305Sha256, true, false);
    }

    #[test]
    fn e2e_byte_at_a_time_fragmentation() {
        run_e2e(CipherSuite::Aes256GcmSha384, false, true);
    }

    fn start_classical() -> (ClientHandshake<'static, TestVerifier>, Vec<u8>) {
        static VERIFIER: TestVerifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: [0u8; 32],
        };
        let (client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &VERIFIER,
        )
        .unwrap();
        (client, flight)
    }

    #[test]
    fn server_selecting_tls12_aborts() {
        let (mut client, _flight) = start_classical();
        let x = x25519_keygen(&[0x55u8; 32]);
        let sh = build_server_hello_custom(
            0x1302,
            Some(0x0303),
            named_group::X25519,
            x.public_key.as_bytes(),
            [0xaa; 32],
        );
        let rec = build_plaintext_record(ContentType::Handshake, &sh).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::Version);
        // Driver latches Failed.
        assert_eq!(client.push(&[]).unwrap_err(), TlsClientError::BadHandshake);
    }

    #[test]
    fn plaintext_protocol_version_alert_is_a_version_failure() {
        for (description, expected) in [
            (ALERT_PROTOCOL_VERSION, TlsClientError::Version),
            (40, TlsClientError::BadHandshake), // handshake_failure
            (80, TlsClientError::BadHandshake), // internal_error
        ] {
            let (mut client, _flight) = start_classical();
            let rec = build_plaintext_record(ContentType::Alert, &[2, description]).unwrap();
            assert_eq!(client.push(&rec).unwrap_err(), expected, "{description}");
        }
    }

    #[test]
    fn hello_retry_request_refused() {
        let (mut client, _flight) = start_classical();
        let x = x25519_keygen(&[0x55u8; 32]);
        let sh = build_server_hello_custom(
            0x1302,
            Some(TLS_1_3),
            named_group::X25519,
            x.public_key.as_bytes(),
            HRR_RANDOM,
        );
        let rec = build_plaintext_record(ContentType::Handshake, &sh).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::BadHandshake);
    }

    #[test]
    fn pqc_downgrade_detected() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, _flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: None,
                require_pqc: true,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        // Server replies with a classical x25519 share despite the
        // hybrid offer.
        let x = x25519_keygen(&[0x55u8; 32]);
        let sh = build_server_hello_custom(
            0x1303,
            Some(TLS_1_3),
            named_group::X25519,
            x.public_key.as_bytes(),
            [0xaa; 32],
        );
        let rec = build_plaintext_record(ContentType::Handshake, &sh).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::PqcDowngrade);
    }

    /// A real classical-only server never sends the ServerHello above: it
    /// asks for its own group with a HelloRetryRequest.
    #[test]
    fn hello_retry_request_under_require_pqc_is_a_downgrade() {
        let kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *kp.public_key.as_bytes(),
        };
        for (require_pqc, expected) in [
            (true, TlsClientError::PqcDowngrade),
            (false, TlsClientError::BadHandshake),
        ] {
            let (mut client, _flight) = ClientHandshake::new(
                ClientConfig {
                    require_alpn_h2: false,
                    server_name: None,
                    require_pqc,
                },
                &entropy(),
                &verifier,
            )
            .unwrap();
            // legacy_version, random, empty session id, suite, compression,
            // then supported_versions 0x0304 and a group-only key_share.
            let mut body = alloc::vec![3, 3];
            body.extend_from_slice(&HRR_RANDOM);
            body.extend_from_slice(&[0, 0x13, 0x02, 0, 0, 12]);
            body.extend_from_slice(&[0, 43, 0, 2, 3, 4, 0, 51, 0, 2, 0, 0x1d]);
            let hrr = crate::harness::wrap_handshake(HandshakeType::ServerHello, &body);
            let rec = build_plaintext_record(ContentType::Handshake, &hrr).unwrap();
            assert_eq!(client.push(&rec).unwrap_err(), expected);
        }
    }

    #[test]
    fn tampered_server_finished_rejected() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &flight,
            CipherSuite::ChaCha20Poly1305Sha256,
            &cert_kp,
            ServerFlightOptions {
                tamper_finished: true,
                ..Default::default()
            },
        );
        assert_eq!(
            client.push(&server.records).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn untrusted_chain_aborts() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = RejectingVerifier;
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &flight,
            CipherSuite::ChaCha20Poly1305Sha256,
            &cert_kp,
            ServerFlightOptions::default(),
        );
        assert_eq!(
            client.push(&server.records).unwrap_err(),
            TlsClientError::ChainUntrusted
        );
    }

    #[test]
    fn wrong_cert_verify_signature_rejected() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let wrong_kp = ed25519_keygen(&[10u8; 32]);
        // Verifier returns a pubkey that does NOT match the key
        // the server signed CertificateVerify with.
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *wrong_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &flight,
            CipherSuite::ChaCha20Poly1305Sha256,
            &cert_kp,
            ServerFlightOptions::default(),
        );
        assert_eq!(
            client.push(&server.records).unwrap_err(),
            TlsClientError::BadCertificate
        );
    }

    #[test]
    fn certificate_request_without_signature_algorithms_refused() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        // Build a normal flight, then splice a CertificateRequest
        // where the Certificate would go.
        let ch_msg = &flight[RECORD_HEADER_LEN..];
        let (group, client_share) = parse_ch_key_share(ch_msg);
        let server_x = x25519_keygen(&[0x55u8; 32]);
        let mut client_x = [0u8; 32];
        client_x.copy_from_slice(&client_share);
        let ecdhe =
            x25519_dh(&server_x.secret_key, &X25519PublicKey::from_bytes(client_x)).unwrap();
        let suite = CipherSuite::ChaCha20Poly1305Sha256;
        let sh_msg = build_server_hello_msg(suite, group, server_x.public_key.as_bytes());
        let alg = HashAlg::for_suite(suite);
        let mut transcript = TranscriptHash::new(alg);
        transcript.update(ch_msg);
        transcript.update(&sh_msg);
        let mut schedule = KeySchedule::new(alg);
        schedule
            .derive_handshake_secrets(&ecdhe, &transcript.current())
            .unwrap();
        let server_keys = schedule
            .traffic_keys(schedule.server_hs_traffic_secret().unwrap())
            .unwrap();
        let mut records = build_plaintext_record(ContentType::Handshake, &sh_msg).unwrap();
        let ee = build_ee_msg();
        // CertificateRequest: context len 0 + empty extensions.
        let mut cr_body = alloc::vec![0u8];
        cr_body.extend_from_slice(&0u16.to_be_bytes());
        let cr = crate::handshake::test_util::wrap_handshake(
            HandshakeType::CertificateRequest,
            &cr_body,
        );
        let mut payload = ee;
        payload.extend_from_slice(&cr);
        records.extend_from_slice(
            &record::seal(
                suite,
                &server_keys.key,
                &server_keys.iv,
                0,
                ContentType::Handshake,
                &payload,
            )
            .unwrap(),
        );
        assert_eq!(
            client.push(&records).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn h2_and_empty_certificate_complete_with_bound_transcript_and_application_keys() {
        for (suite, require_pqc, fragmented) in [
            (CipherSuite::Aes256GcmSha384, false, false),
            (CipherSuite::ChaCha20Poly1305Sha256, false, true),
            (CipherSuite::Aes256GcmSha384, true, true),
        ] {
            let kp = crate::harness::server_cert_ed25519();
            let verifier = crate::harness::harness_verifier(&kp);
            let (mut client, hello) = ClientHandshake::new(
                ClientConfig {
                    server_name: Some("immudb.example.com"),
                    require_pqc,
                    require_alpn_h2: true,
                },
                &entropy(),
                &verifier,
            )
            .unwrap();
            assert!(crate::harness::client_hello_offers_h2(&hello));
            let mut server = server_respond(
                &hello,
                suite,
                &kp,
                ServerFlightOptions {
                    certificate_request: true,
                    ..Default::default()
                },
            );
            let server_finished_hash = server.transcript.current();
            let mut sent = Vec::new();
            if fragmented {
                for byte in server.records.clone() {
                    sent.extend_from_slice(&client.push(&[byte]).unwrap().send);
                }
            } else {
                sent = client.push(&server.records).unwrap().send;
            }
            let keys = server
                .schedule
                .traffic_keys(server.schedule.client_hs_traffic_secret().unwrap())
                .unwrap();
            let (kind, plaintext) = record::open(suite, &keys.key, &keys.iv, 0, &sent).unwrap();
            assert_eq!(kind, ContentType::Handshake);
            assert_eq!(&plaintext[..8], &[11, 0, 0, 4, 0, 0, 0, 0]);
            let digest_len = HashAlg::for_suite(suite).digest_len();
            assert_eq!(plaintext.len(), 8 + HandshakeHeader::LEN + digest_len);
            let received = parse_finished(&plaintext[8..], digest_len).unwrap();
            let without_certificate = server
                .schedule
                .finished_verify_data(
                    server.schedule.client_hs_traffic_secret().unwrap(),
                    &server_finished_hash,
                )
                .unwrap();
            assert_ne!(
                received, without_certificate,
                "empty Certificate must affect Finished"
            );
            server.complete(&sent).unwrap();
            let app = client.app_keys().unwrap();
            let server_client_keys = server
                .schedule
                .traffic_keys(server.schedule.client_ap_traffic_secret().unwrap())
                .unwrap();
            let server_server_keys = server
                .schedule
                .traffic_keys(server.schedule.server_ap_traffic_secret().unwrap())
                .unwrap();
            assert_eq!(app.client.key, server_client_keys.key);
            assert_eq!(app.client.iv, server_client_keys.iv);
            assert_eq!(app.server.key, server_server_keys.key);
            assert_eq!(app.server.iv, server_server_keys.iv);
        }
    }

    #[test]
    fn alpn_missing_unsolicited_and_unsupported_selections_fail_before_client_flight() {
        for (required, options) in [
            (
                true,
                ServerFlightOptions {
                    omit_alpn: true,
                    ..Default::default()
                },
            ),
            (
                false,
                ServerFlightOptions {
                    alpn_response: Some(&[0, 3, 2, b'h', b'2']),
                    ..Default::default()
                },
            ),
            (
                true,
                ServerFlightOptions {
                    alpn_response: Some(&[0, 9, 8, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1']),
                    ..Default::default()
                },
            ),
        ] {
            let kp = crate::harness::server_cert_ed25519();
            let verifier = crate::harness::harness_verifier(&kp);
            let (mut client, hello) = ClientHandshake::new(
                ClientConfig {
                    server_name: None,
                    require_pqc: false,
                    require_alpn_h2: required,
                },
                &entropy(),
                &verifier,
            )
            .unwrap();
            assert_eq!(crate::harness::client_hello_offers_h2(&hello), required);
            let server = server_respond(&hello, CipherSuite::Aes256GcmSha384, &kp, options);
            assert_eq!(
                client.push(&server.records).unwrap_err(),
                TlsClientError::BadHandshake
            );
            assert!(client.app_keys().is_err());
            assert_eq!(client.state, State::Failed);
        }
    }

    #[test]
    fn certificate_request_is_bound_to_server_authentication() {
        let kp = crate::harness::server_cert_ed25519();
        let verifier = crate::harness::harness_verifier(&kp);
        let (mut client, hello) = ClientHandshake::new(
            ClientConfig {
                server_name: None,
                require_pqc: false,
                require_alpn_h2: true,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &hello,
            CipherSuite::ChaCha20Poly1305Sha256,
            &kp,
            ServerFlightOptions {
                certificate_request: true,
                omit_request_from_transcript: true,
                ..Default::default()
            },
        );
        assert_eq!(
            client.push(&server.records).unwrap_err(),
            TlsClientError::BadCertificate
        );
        assert!(client.app_keys().is_err());
    }

    #[test]
    fn certificate_request_duplicate_and_out_of_order_messages_rejected() {
        let kp = crate::harness::server_cert_ed25519();
        let verifier = crate::harness::harness_verifier(&kp);
        let request = crate::harness::wrap_handshake(
            HandshakeType::CertificateRequest,
            &[0, 0, 8, 0, 13, 0, 4, 0, 2, 4, 3],
        );
        for state in [
            State::ExpectServerHello,
            State::ExpectEncryptedExtensions,
            State::ExpectCertificateVerify,
            State::ExpectFinished,
            State::Complete,
        ] {
            let (mut client, _) = ClientHandshake::new(
                ClientConfig {
                    server_name: None,
                    require_pqc: false,
                    require_alpn_h2: false,
                },
                &entropy(),
                &verifier,
            )
            .unwrap();
            client.state = state;
            assert_eq!(
                client.process_message(
                    HandshakeType::CertificateRequest,
                    &request,
                    &mut Vec::new()
                ),
                Err(TlsClientError::BadHandshake)
            );
        }
        let (mut client, _) = ClientHandshake::new(
            ClientConfig {
                server_name: None,
                require_pqc: false,
                require_alpn_h2: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        client.state = State::ExpectCertificate;
        client
            .process_message(HandshakeType::CertificateRequest, &request, &mut Vec::new())
            .unwrap();
        assert_eq!(
            client.process_message(HandshakeType::CertificateRequest, &request, &mut Vec::new()),
            Err(TlsClientError::BadHandshake)
        );
    }

    #[test]
    fn ccs_record_ignored_mid_handshake() {
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &flight,
            CipherSuite::ChaCha20Poly1305Sha256,
            &cert_kp,
            ServerFlightOptions::default(),
        );
        // Inject a middlebox-compat CCS record between the
        // ServerHello and the encrypted flight.
        let sh_len =
            RECORD_HEADER_LEN + u16::from_be_bytes([server.records[3], server.records[4]]) as usize;
        let mut with_ccs = server.records[..sh_len].to_vec();
        with_ccs.extend_from_slice(&[20, 0x03, 0x03, 0, 1, 1]); // CCS record
        with_ccs.extend_from_slice(&server.records[sh_len..]);
        let p = client.push(&with_ccs).unwrap();
        assert_eq!(p.status, HandshakeStatus::Complete);
    }

    #[test]
    fn app_keys_gated_until_complete() {
        let (client, _flight) = start_classical();
        assert!(client.app_keys().is_err());
    }

    /// A valid classical ServerHello message answering
    /// `start_classical`'s ClientHello (any well-formed x25519
    /// public key works — the client just runs DH with it).
    fn classical_server_hello_msg() -> Vec<u8> {
        let x = x25519_keygen(&[0x55u8; 32]);
        build_server_hello_msg(
            CipherSuite::ChaCha20Poly1305Sha256,
            named_group::X25519,
            x.public_key.as_bytes(),
        )
    }

    #[test]
    fn plaintext_bytes_coalesced_after_server_hello_abort() {
        // RFC 8446 §5.1 key-change boundary: one PLAINTEXT record
        // carrying ServerHello || EncryptedExtensions. The EE bytes
        // sit on the wrong side of the key change and must not be
        // processed as if they had been encrypted.
        let (mut client, _flight) = start_classical();
        let mut payload = classical_server_hello_msg();
        payload.extend_from_slice(&build_ee_msg());
        let rec = build_plaintext_record(ContentType::Handshake, &payload).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::BadHandshake);
    }

    #[test]
    fn leftover_bytes_at_server_finished_abort() {
        // Junk coalesced into the (encrypted) server Finished
        // record must abort instead of being silently retained
        // across the handshake-end key boundary.
        let cert_kp = ed25519_keygen(&[9u8; 32]);
        let verifier = TestVerifier {
            expected_leaf: LEAF_DER,
            pubkey: *cert_kp.public_key.as_bytes(),
        };
        let (mut client, flight) = ClientHandshake::new(
            ClientConfig {
                require_alpn_h2: false,
                server_name: Some("immudb.example.com"),
                require_pqc: false,
            },
            &entropy(),
            &verifier,
        )
        .unwrap();
        let server = server_respond(
            &flight,
            CipherSuite::ChaCha20Poly1305Sha256,
            &cert_kp,
            ServerFlightOptions {
                junk_after_finished: true,
                ..Default::default()
            },
        );
        assert_eq!(
            client.push(&server.records).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn non_empty_session_id_echo_aborts() {
        // RFC 8446 §4.1.3: the echo must match our (always empty)
        // legacy_session_id.
        let (mut client, _flight) = start_classical();
        let x = x25519_keygen(&[0x55u8; 32]);
        let sh = crate::handshake::test_util::build_server_hello_with_session_id(
            CipherSuite::ChaCha20Poly1305Sha256.wire_value(),
            Some(TLS_1_3),
            named_group::X25519,
            x.public_key.as_bytes(),
            [0xaa; 32],
            &[0xde, 0xad, 0xbe, 0xef],
        );
        let rec = build_plaintext_record(ContentType::Handshake, &sh).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::BadHandshake);
    }

    #[test]
    fn ccs_with_wrong_payload_byte_aborts() {
        // RFC 8446 §5: the compat CCS is exactly one 0x01 byte.
        let (mut client, _flight) = start_classical();
        assert_eq!(
            client.push(&[20, 0x03, 0x03, 0, 1, 2]).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn ccs_with_wrong_length_aborts() {
        let (mut client, _flight) = start_classical();
        assert_eq!(
            client.push(&[20, 0x03, 0x03, 0, 2, 1, 1]).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn ccs_flood_aborts() {
        let (mut client, _flight) = start_classical();
        // Up to MAX_CCS_RECORDS well-formed CCS records are
        // dropped per RFC 8446 §5...
        for _ in 0..MAX_CCS_RECORDS {
            client.push(&[20, 0x03, 0x03, 0, 1, 1]).unwrap();
        }
        // ...but the junk tolerance is bounded.
        assert_eq!(
            client.push(&[20, 0x03, 0x03, 0, 1, 1]).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn oversized_handshake_length_claim_aborts() {
        // A ServerHello header claiming 2^24 - 1 bytes is rejected
        // from the 4 header bytes alone — the driver never
        // accumulates records toward the bogus claim.
        let (mut client, _flight) = start_classical();
        let rec = build_plaintext_record(ContentType::Handshake, &[2, 0xff, 0xff, 0xff]).unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::BadHandshake);
    }

    #[test]
    fn certificate_length_cap_wider_but_enforced() {
        // Certificate (type 11) gets the wider cap; one byte over
        // it still aborts.
        let (mut client, _flight) = start_classical();
        let over = ((MAX_CERTIFICATE_MSG_LEN + 1) as u32).to_be_bytes();
        let rec = build_plaintext_record(ContentType::Handshake, &[11, over[1], over[2], over[3]])
            .unwrap();
        assert_eq!(client.push(&rec).unwrap_err(), TlsClientError::BadHandshake);

        // A claim at the cap is not rejected at the header stage —
        // the driver just waits for the rest of the message.
        let (mut client2, _flight2) = start_classical();
        let at_cap = (MAX_CERTIFICATE_MSG_LEN as u32).to_be_bytes();
        let rec2 = build_plaintext_record(
            ContentType::Handshake,
            &[11, at_cap[1], at_cap[2], at_cap[3]],
        )
        .unwrap();
        let p = client2.push(&rec2).unwrap();
        assert_eq!(p.status, HandshakeStatus::InProgress);
    }
}
