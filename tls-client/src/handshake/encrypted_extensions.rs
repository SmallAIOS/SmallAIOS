// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! EncryptedExtensions parser (RFC 8446 §4.3.1).
//!
//! ```text
//! struct {
//!     Extension extensions<0..2^16-1>;
//! } EncryptedExtensions;
//! ```
//!
//! The server uses this message for extensions that are not needed
//! to establish keys. An empty `server_name` extension here is the
//! server's acknowledgement that it used our SNI (RFC 6066 §3).
//! Extensions that RFC 8446 §4.2 pins to other messages
//! (`key_share`, `supported_versions`, `pre_shared_key`) are
//! illegal in EncryptedExtensions and refused.

use super::extensions::{ext_type, parse_extensions_block};
use super::{HandshakeHeader, HandshakeType};
use crate::{Result, TlsClientError};

/// Extension type codepoints RFC 8446 §4.2 forbids in
/// EncryptedExtensions (the ones a TLS 1.3 client could otherwise
/// see): key_share, supported_versions, pre_shared_key.
const FORBIDDEN_IN_EE: [u16; 3] = [ext_type::KEY_SHARE, ext_type::SUPPORTED_VERSIONS, 0x0029];

/// Parsed EncryptedExtensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncryptedExtensions {
    /// `true` when the server echoed an empty `server_name`
    /// extension, acknowledging the SNI we sent (task 4.5).
    pub sni_acked: bool,
    /// Exactly one ALPN selection, `h2`; no other protocol is supported.
    /// The driver additionally verifies that the client offered it.
    pub alpn_h2: bool,
}

/// Parse an EncryptedExtensions message starting at its 4-byte
/// handshake header.
pub fn parse_encrypted_extensions(buf: &[u8]) -> Result<EncryptedExtensions> {
    let header = HandshakeHeader::parse(buf)?;
    if header.msg_type != HandshakeType::EncryptedExtensions {
        return Err(TlsClientError::BadHandshake);
    }
    let body_start = HandshakeHeader::LEN;
    let body_end = body_start + header.length as usize;
    if buf.len() != body_end {
        return Err(TlsClientError::BadHandshake);
    }
    let extensions = parse_extensions_block(&buf[body_start..body_end])?;

    let mut sni_acked = false;
    let mut alpn_h2 = false;
    for ext in &extensions {
        if FORBIDDEN_IN_EE.contains(&ext.ext_type) {
            return Err(TlsClientError::BadHandshake);
        }
        if ext.ext_type == ext_type::SERVER_NAME {
            // The ack form is an empty extension (RFC 6066 §3).
            if !ext.data.is_empty() {
                return Err(TlsClientError::BadHandshake);
            }
            sni_acked = true;
        }
        if ext.ext_type == ext_type::ALPN {
            // Exact encoding rejects empty/multiple names, inconsistent
            // lengths, unsupported protocols and trailing bytes.
            if alpn_h2 || ext.data != [0, 3, 2, b'h', b'2'] {
                return Err(TlsClientError::BadHandshake);
            }
            alpn_h2 = true;
        }
        // Other extensions (max_fragment_length,
        // supported_groups, ...) are tolerated and ignored in v1.
    }
    Ok(EncryptedExtensions { sni_acked, alpn_h2 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::test_util::build_encrypted_extensions as build_ee;

    #[test]
    fn empty_ee_parses() {
        let ee = parse_encrypted_extensions(&build_ee(&[])).unwrap();
        assert!(!ee.sni_acked);
    }

    #[test]
    fn sni_ack_detected() {
        let ee = parse_encrypted_extensions(&build_ee(&[(ext_type::SERVER_NAME, &[])])).unwrap();
        assert!(ee.sni_acked);
    }

    #[test]
    fn non_empty_server_name_rejected() {
        assert_eq!(
            parse_encrypted_extensions(&build_ee(&[(ext_type::SERVER_NAME, b"x")])).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn forbidden_extensions_rejected() {
        for t in [ext_type::KEY_SHARE, ext_type::SUPPORTED_VERSIONS, 0x0029] {
            assert_eq!(
                parse_encrypted_extensions(&build_ee(&[(t, &[0, 0])])).unwrap_err(),
                TlsClientError::BadHandshake,
                "ext_type {t:#06x} must be refused in EE"
            );
        }
    }

    #[test]
    fn unknown_extensions_tolerated() {
        let ee = parse_encrypted_extensions(&build_ee(&[(0xfafa, b"unknown")])).unwrap();
        assert!(!ee.sni_acked);
    }

    #[test]
    fn alpn_requires_exactly_one_h2_name() {
        let good = [0, 3, 2, b'h', b'2'];
        assert!(
            parse_encrypted_extensions(&build_ee(&[(ext_type::ALPN, &good)]))
                .unwrap()
                .alpn_h2
        );
        for bad in [
            &[][..],
            &[0, 0],
            &[0, 1, 0],
            &[0, 2, 2, b'h', b'2'],
            &[0, 3, 2, b'h'],
            &[0, 3, 2, b'h', b'3'],
            &[0, 6, 2, b'h', b'2', 2, b'h', b'2'],
            &[0, 3, 2, b'h', b'2', 0],
        ] {
            assert!(parse_encrypted_extensions(&build_ee(&[(ext_type::ALPN, bad)])).is_err());
        }
        assert!(parse_encrypted_extensions(&build_ee(&[
            (ext_type::ALPN, &good),
            (ext_type::ALPN, &good)
        ]))
        .is_err());
    }

    #[test]
    fn wrong_message_type_rejected() {
        let mut bytes = build_ee(&[]);
        bytes[0] = HandshakeType::Finished as u8;
        assert_eq!(
            parse_encrypted_extensions(&bytes).unwrap_err(),
            TlsClientError::BadHandshake
        );
    }

    #[test]
    fn truncated_rejected() {
        let bytes = build_ee(&[(ext_type::SERVER_NAME, &[])]);
        assert!(parse_encrypted_extensions(&bytes[..bytes.len() - 1]).is_err());
    }
}
