// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Initial CertificateRequest validation (RFC 8446 4.3.2).
//! No client credentials are selected: a valid request is transcript-bound
//! and answered with an empty Certificate. Post-handshake requests are refused.

use super::extensions::{ext_type, parse_extensions_block};
use super::{HandshakeHeader, HandshakeType};
use crate::{Result, TlsClientError};
use alloc::vec::Vec;

/// Validate the exact message, empty initial context, required signature
/// algorithms and structural framing of recognized optional extensions.
pub fn validate_initial_certificate_request(message: &[u8]) -> Result<()> {
    let header = HandshakeHeader::parse(message)?;
    if header.msg_type != HandshakeType::CertificateRequest
        || message.len() != HandshakeHeader::LEN + header.length as usize
        || message.get(HandshakeHeader::LEN) != Some(&0)
    {
        return Err(TlsClientError::BadHandshake);
    }
    let extensions = parse_extensions_block(&message[HandshakeHeader::LEN + 1..])?;
    let mut has_signature_algorithms = false;
    for (index, extension) in extensions.iter().enumerate() {
        if extensions[..index]
            .iter()
            .any(|previous| previous.ext_type == extension.ext_type)
        {
            return Err(TlsClientError::BadHandshake);
        }
        match extension.ext_type {
            ext_type::SIGNATURE_ALGORITHMS | 50 => {
                let schemes = vector_u16(extension.data)?;
                if schemes.is_empty() || !schemes.len().is_multiple_of(2) {
                    return Err(TlsClientError::BadHandshake);
                }
                has_signature_algorithms |= extension.ext_type == ext_type::SIGNATURE_ALGORITHMS;
            }
            47 => {
                // certificate_authorities: a nonempty list of nonempty DNs.
                let mut authorities = vector_u16(extension.data)?;
                if authorities.is_empty() {
                    return Err(TlsClientError::BadHandshake);
                }
                while !authorities.is_empty() {
                    let len = read_u16(authorities)?;
                    if len == 0 || len > authorities.len() - 2 {
                        return Err(TlsClientError::BadHandshake);
                    }
                    authorities = &authorities[2 + len..];
                }
            }
            48 => {
                // oid_filters: unique nonempty OIDs and length-framed values.
                let mut filters = vector_u16(extension.data)?;
                let mut seen = Vec::new();
                while !filters.is_empty() {
                    let oid_len = filters[0] as usize;
                    filters = &filters[1..];
                    if oid_len == 0 || oid_len > filters.len() {
                        return Err(TlsClientError::BadHandshake);
                    }
                    let oid = &filters[..oid_len];
                    if seen.contains(&oid) {
                        return Err(TlsClientError::BadHandshake);
                    }
                    seen.push(oid);
                    filters = &filters[oid_len..];
                    let values_len = read_u16(filters)?;
                    if values_len > filters.len() - 2 {
                        return Err(TlsClientError::BadHandshake);
                    }
                    filters = &filters[2 + values_len..];
                }
            }
            // Recognized extensions forbidden in CertificateRequest by
            // RFC 8446 4.2. Unknown extension types are ignored per 4.3.2.
            5 | 18 => {
                // OCSP/SCT request forms are empty in CertificateRequest.
                if !extension.data.is_empty() {
                    return Err(TlsClientError::BadHandshake);
                }
            }
            0 | 1 | 10 | 14 | 15 | 16 | 19..=23 | 35 | 41..=46 | 49 | 51 => {
                return Err(TlsClientError::BadHandshake);
            }
            _ => {}
        }
    }
    if !has_signature_algorithms {
        return Err(TlsClientError::BadHandshake);
    }
    Ok(())
}

fn read_u16(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < 2 {
        return Err(TlsClientError::BadHandshake);
    }
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]) as usize)
}

fn vector_u16(bytes: &[u8]) -> Result<&[u8]> {
    let len = read_u16(bytes)?;
    if len != bytes.len() - 2 {
        return Err(TlsClientError::BadHandshake);
    }
    Ok(&bytes[2..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::extensions::emit_extension;
    use crate::harness::wrap_handshake;

    fn request(context: &[u8], extensions: &[(u16, &[u8])]) -> Vec<u8> {
        let mut body = alloc::vec![context.len() as u8];
        body.extend_from_slice(context);
        let mut block = Vec::new();
        for (kind, bytes) in extensions {
            emit_extension(&mut block, *kind, bytes).unwrap();
        }
        body.extend_from_slice(&(block.len() as u16).to_be_bytes());
        body.extend_from_slice(&block);
        wrap_handshake(HandshakeType::CertificateRequest, &body)
    }

    const SCHEMES: &[u8] = &[0, 2, 4, 3];

    #[test]
    fn accepts_initial_request_and_ignores_unknown_extensions() {
        assert!(validate_initial_certificate_request(&request(
            &[],
            &[(13, SCHEMES), (0xfafa, &[7])]
        ))
        .is_ok());
        assert!(validate_initial_certificate_request(&request(
            &[],
            &[
                (13, SCHEMES),
                (50, SCHEMES),
                (47, &[0, 3, 0, 1, 0x30]),
                (48, &[0, 4, 1, 42, 0, 0])
            ]
        ))
        .is_ok());
    }

    #[test]
    fn rejects_missing_empty_odd_or_misframed_signature_algorithms() {
        assert!(validate_initial_certificate_request(&request(&[], &[])).is_err());
        assert!(validate_initial_certificate_request(&request(&[], &[(50, SCHEMES)])).is_err());
        for data in [
            &[][..],
            &[0],
            &[0, 0],
            &[0, 1, 4],
            &[0, 4, 4, 3],
            &[0, 2, 4, 3, 0],
        ] {
            assert!(validate_initial_certificate_request(&request(&[], &[(13, data)])).is_err());
        }
    }

    #[test]
    fn rejects_nonempty_context_duplicates_forbidden_extensions_and_trailing_bytes() {
        assert!(validate_initial_certificate_request(&request(&[1], &[(13, SCHEMES)])).is_err());
        assert!(validate_initial_certificate_request(&request(
            &[],
            &[(13, SCHEMES), (13, SCHEMES)]
        ))
        .is_err());
        assert!(validate_initial_certificate_request(&request(
            &[],
            &[(13, SCHEMES), (16, &[0, 3, 2, b'h', b'2'])]
        ))
        .is_err());
        let valid = request(&[], &[(13, SCHEMES)]);
        for end in 0..valid.len() {
            assert!(validate_initial_certificate_request(&valid[..end]).is_err());
        }
        let mut trailing = valid;
        trailing.push(0);
        assert!(validate_initial_certificate_request(&trailing).is_err());
    }

    #[test]
    fn rejects_malformed_optional_authorities_and_oid_filters() {
        for (kind, bytes) in [
            (47, &[0, 0][..]),
            (47, &[0, 2, 0, 0][..]),
            (47, &[0, 3, 0, 2, b'x'][..]),
            (48, &[0, 1, 0][..]),
            (48, &[0, 4, 1, b'x', 0, 1][..]),
            (48, &[0, 8, 1, b'x', 0, 0, 1, b'x', 0, 0][..]),
        ] {
            assert!(validate_initial_certificate_request(&request(
                &[],
                &[(13, SCHEMES), (kind, bytes)]
            ))
            .is_err());
        }
    }
}
