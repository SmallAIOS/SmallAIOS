// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared per-host UUID-v4 value for audit export and future telemetry.
//!
//! This module only validates and represents an identity. The platform must
//! obtain CSPRNG bytes, create the identity once, and durably preserve it across
//! restarts. No entropy source, storage path, fallback identity, or allocation
//! is provided here. A UUID is an identifier, not an authentication credential.
//!
//! Wire layout follows RFC 9562 sections 4 and 5.4:
//! <https://www.rfc-editor.org/rfc/rfc9562.html#section-5.4>.

use core::{fmt, str::FromStr};

/// A validated RFC 9562 version-4 UUID, in network byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostId([u8; 16]);

/// Parsing never silently normalizes an unsupported UUID version or variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseHostIdError {
    /// Not exactly 32 ASCII hexadecimal digits with 8-4-4-4-12 grouping.
    Malformed,
    UnsupportedVersion,
    UnsupportedVariant,
}

impl HostId {
    /// Set the UUID-v4 version/variant bits in 16 caller-supplied random bytes.
    ///
    /// The caller MUST use a cryptographically secure random source. This
    /// function does not generate entropy or detect predictable input. Exactly
    /// six bits are overwritten; all remaining 122 bits are preserved.
    pub const fn from_random_bytes(mut bytes: [u8; 16]) -> Self {
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Self(bytes)
    }

    /// The 16 network-order bytes, including the version and variant fields.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl FromStr for HostId {
    type Err = ParseHostIdError;

    /// Parse only the hyphenated 36-byte representation. ASCII hex digits may
    /// be uppercase/lowercase/mixed; whitespace, braces and URN prefixes are
    /// rejected. No UTF-8 string slicing or allocation is performed.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.as_bytes();
        if text.len() != 36 || [8, 13, 18, 23].iter().any(|&index| text[index] != b'-') {
            return Err(ParseHostIdError::Malformed);
        }
        let mut bytes = [0; 16];
        let mut cursor = 0;
        for byte in &mut bytes {
            if matches!(cursor, 8 | 13 | 18 | 23) {
                cursor += 1;
            }
            *byte = (hex_digit(text[cursor])? << 4) | hex_digit(text[cursor + 1])?;
            cursor += 2;
        }
        if bytes[6] >> 4 != 4 {
            return Err(ParseHostIdError::UnsupportedVersion);
        }
        if bytes[8] >> 6 != 0b10 {
            return Err(ParseHostIdError::UnsupportedVariant);
        }
        Ok(Self(bytes))
    }
}

fn hex_digit(byte: u8) -> Result<u8, ParseHostIdError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ParseHostIdError::Malformed),
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                formatter.write_str("-")?;
            }
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Display for ParseHostIdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Malformed => "malformed host UUID",
            Self::UnsupportedVersion => "host UUID must use version 4",
            Self::UnsupportedVariant => "host UUID must use the RFC 9562 variant",
        })
    }
}

impl core::error::Error for ParseHostIdError {}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::{format, string::ToString};

    const RFC_RANDOM: [u8; 16] = [
        0x91, 0x91, 0x08, 0xf7, 0x52, 0xd1, 0x33, 0x20, 0x5b, 0xac, 0xf8, 0x47, 0xdb, 0x41, 0x48,
        0xa8,
    ];
    const RFC_UUID: &str = "919108f7-52d1-4320-9bac-f847db4148a8";

    #[test]
    fn rfc_9562_appendix_a3_vector_and_network_byte_order() {
        let id = HostId::from_random_bytes(RFC_RANDOM);
        assert_eq!(id.to_string(), RFC_UUID);
        assert_eq!(RFC_UUID.parse::<HostId>(), Ok(id));
        assert_eq!(
            id.as_bytes(),
            &[
                0x91, 0x91, 0x08, 0xf7, 0x52, 0xd1, 0x43, 0x20, 0x9b, 0xac, 0xf8, 0x47, 0xdb, 0x41,
                0x48, 0xa8,
            ]
        );
    }

    #[test]
    fn every_byte_value_at_every_position_preserves_non_reserved_bits_and_roundtrips() {
        for position in 0..16 {
            for value in 0..=u8::MAX {
                let mut random = [0xa5; 16];
                random[position] = value;
                let id = HostId::from_random_bytes(random);
                for (index, (&actual, &original)) in id.as_bytes().iter().zip(&random).enumerate() {
                    let expected = match index {
                        6 => (original & 0x0f) | 0x40,
                        8 => (original & 0x3f) | 0x80,
                        _ => original,
                    };
                    assert_eq!(actual, expected);
                }
                assert_eq!(id.to_string().parse::<HostId>(), Ok(id));
            }
        }
    }

    #[test]
    fn all_version_and_variant_input_byte_combinations_have_the_right_output_bits() {
        for version_byte in 0..=u8::MAX {
            for variant_byte in 0..=u8::MAX {
                let mut random = RFC_RANDOM;
                random[6] = version_byte;
                random[8] = variant_byte;
                let id = HostId::from_random_bytes(random);
                assert_eq!(id.as_bytes()[6], 0x40 | (version_byte & 0x0f));
                assert_eq!(id.as_bytes()[8], 0x80 | (variant_byte & 0x3f));
            }
        }
    }

    #[test]
    fn ascii_hex_case_is_accepted_and_output_is_always_lowercase() {
        let expected = HostId::from_random_bytes(RFC_RANDOM);
        for text in [
            RFC_UUID,
            "919108F7-52D1-4320-9BAC-F847DB4148A8",
            "919108f7-52D1-4320-9bAc-F847dB4148a8",
        ] {
            let id: HostId = text.parse().unwrap();
            assert_eq!(id, expected);
            assert_eq!(id.to_string(), RFC_UUID);
        }
    }

    #[test]
    fn all_other_version_nibbles_are_rejected_without_rewriting() {
        for version in 0..16 {
            let text = format!("919108f7-52d1-{version:x}320-9bac-f847db4148a8");
            if version == 4 {
                assert!(text.parse::<HostId>().is_ok());
            } else {
                assert_eq!(
                    text.parse::<HostId>(),
                    Err(ParseHostIdError::UnsupportedVersion)
                );
            }
        }
    }

    #[test]
    fn only_variant_nibbles_eight_through_b_are_accepted() {
        for variant in 0..16 {
            let text = format!("919108f7-52d1-4320-{variant:x}bac-f847db4148a8");
            if (8..=11).contains(&variant) {
                assert_eq!(text.parse::<HostId>().unwrap().as_bytes()[8] >> 4, variant);
            } else {
                assert_eq!(
                    text.parse::<HostId>(),
                    Err(ParseHostIdError::UnsupportedVariant)
                );
            }
        }
    }

    #[test]
    fn wrong_lengths_prefixes_braces_whitespace_and_groupings_are_rejected() {
        for text in [
            "",
            "919108f752d143209bacf847db4148a8",
            "919108f7-52d1-4320-9bac-f847db4148a",
            "919108f7-52d1-4320-9bac-f847db4148a80",
            "{919108f7-52d1-4320-9bac-f847db4148a8}",
            "urn:uuid:919108f7-52d1-4320-9bac-f847db4148a8",
            " 919108f7-52d1-4320-9bac-f847db4148a8",
            "919108f7-52d1-4320-9bac-f847db4148a8\n",
            "919108f-752d1-4320-9bac-f847db4148a8",
        ] {
            assert_eq!(
                text.parse::<HostId>(),
                Err(ParseHostIdError::Malformed),
                "{text:?}"
            );
        }
        for position in [8, 13, 18, 23] {
            let mut text = *RFC_UUID.as_bytes().first_chunk::<36>().unwrap();
            text[position] = b'_';
            assert_eq!(
                core::str::from_utf8(&text).unwrap().parse::<HostId>(),
                Err(ParseHostIdError::Malformed)
            );
        }
    }

    #[test]
    fn non_hex_in_any_hex_position_is_rejected() {
        for position in 0..36 {
            if matches!(position, 8 | 13 | 18 | 23) {
                continue;
            }
            for invalid in [b'g', b'G', b'/', b':', b'-', b' ', 0] {
                let mut text = *RFC_UUID.as_bytes().first_chunk::<36>().unwrap();
                text[position] = invalid;
                assert_eq!(
                    core::str::from_utf8(&text).unwrap().parse::<HostId>(),
                    Err(ParseHostIdError::Malformed)
                );
            }
        }
    }

    #[test]
    fn unicode_at_every_position_and_non_ascii_36_byte_inputs_never_panic() {
        for position in 0..36 {
            let mut text = RFC_UUID.to_string();
            text.replace_range(position..position + 1, "é");
            assert_eq!(text.parse::<HostId>(), Err(ParseHostIdError::Malformed));
        }
        for text in [
            "é9108f7-52d1-4320-9bac-f847db4148a8", // Exactly36bytes, not ASCII.
            "éééééééééééééééééé",
            "🙂🙂🙂🙂🙂🙂🙂🙂🙂",
        ] {
            assert_eq!(text.len(), 36);
            assert_eq!(text.parse::<HostId>(), Err(ParseHostIdError::Malformed));
        }
    }

    #[test]
    fn nil_and_max_are_not_supported_host_identity_sentinels() {
        assert!("00000000-0000-0000-0000-000000000000"
            .parse::<HostId>()
            .is_err());
        assert!("ffffffff-ffff-ffff-ffff-ffffffffffff"
            .parse::<HostId>()
            .is_err());
        assert_eq!(
            HostId::from_random_bytes([0; 16]).to_string(),
            "00000000-0000-4000-8000-000000000000"
        );
        assert_eq!(
            HostId::from_random_bytes([255; 16]).to_string(),
            "ffffffff-ffff-4fff-bfff-ffffffffffff"
        );
    }

    #[test]
    fn errors_have_non_secret_static_diagnostics() {
        assert_eq!(
            ParseHostIdError::Malformed.to_string(),
            "malformed host UUID"
        );
        assert_eq!(
            ParseHostIdError::UnsupportedVersion.to_string(),
            "host UUID must use version 4"
        );
        assert_eq!(
            ParseHostIdError::UnsupportedVariant.to_string(),
            "host UUID must use the RFC 9562 variant"
        );
    }
}
