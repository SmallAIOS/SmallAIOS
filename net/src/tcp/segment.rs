// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One TCP segment: the ends it travels between, its checks on the way in and
//! its bytes on the way out.

use super::{tcp_checksum_pseudo_header, TcpFlags, TcpHeader};
use crate::ipv4::Ipv4Addr;
use crate::ipv6::Ipv6Addr;
use crate::NetError;

/// Length of the maximum-segment-size option, the only one we send.
const MSS_OPTION_LEN: usize = 4;

/// Room a caller must offer for one segment besides its payload.
pub(super) const MAX_HEADER_LEN: usize = TcpHeader::HEADER_MIN_LEN + MSS_OPTION_LEN;

/// An address of either IP version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpAddress {
    /// An IPv4 address.
    V4(Ipv4Addr),
    /// An IPv6 address.
    V6(Ipv6Addr),
}

impl IpAddress {
    /// Whether one single host can be at this address. Nothing else may open
    /// a connection.
    pub fn is_single_host(&self) -> bool {
        match self {
            Self::V4(a) => *a != Ipv4Addr::ANY && !a.is_broadcast() && !a.is_multicast(),
            Self::V6(a) => !a.is_unspecified() && !a.is_multicast(),
        }
    }

    /// Length of the IP header in front of a segment, without options.
    pub(super) fn ip_header_len(&self) -> usize {
        match self {
            Self::V4(_) => 20,
            Self::V6(_) => 40,
        }
    }

    /// Segment size to assume for a peer that names none (RFC 9293 section
    /// 3.7.1).
    pub(super) fn default_mss(&self) -> u16 {
        match self {
            Self::V4(_) => 536,
            Self::V6(_) => 1220,
        }
    }
}

/// One end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpEndpoint {
    /// IP address.
    pub address: IpAddress,
    /// TCP port.
    pub port: u16,
}

impl TcpEndpoint {
    /// Length of [`TcpEndpoint::encode`]'s result.
    pub(super) const ENCODED_LEN: usize = 19;

    /// Fixed-length form that differs for every two different ends.
    pub(super) fn encode(&self) -> [u8; Self::ENCODED_LEN] {
        let mut out = [0u8; Self::ENCODED_LEN];
        match &self.address {
            IpAddress::V4(a) => {
                out[0] = 4;
                out[1..5].copy_from_slice(a.as_bytes());
            }
            IpAddress::V6(a) => {
                out[0] = 6;
                out[1..17].copy_from_slice(a.as_bytes());
            }
        }
        out[17..].copy_from_slice(&self.port.to_be_bytes());
        out
    }
}

/// A segment that was written into the caller's buffer and wants sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outgoing {
    /// Address to send from.
    pub source: IpAddress,
    /// Address to send to.
    pub destination: IpAddress,
    /// Number of bytes of the buffer that were filled: TCP header and data,
    /// checksum included, no IP header.
    pub len: usize,
}

/// A received segment that passed the checks that need no connection.
#[derive(Debug, Clone, Copy)]
pub(super) struct Segment<'a> {
    pub(super) header: TcpHeader,
    pub(super) payload: &'a [u8],
    /// The maximum-segment-size option, if there was one.
    pub(super) mss: Option<u16>,
}

impl<'a> Segment<'a> {
    /// Check length, checksum, header and options.
    pub(super) fn parse(
        source: IpAddress,
        destination: IpAddress,
        bytes: &'a [u8],
    ) -> Result<Self, NetError> {
        let (header, payload) = TcpHeader::parse(bytes)?;
        if checksum(source, destination, bytes)? != 0 {
            return Err(NetError::ChecksumMismatch);
        }
        let options = &bytes[TcpHeader::HEADER_MIN_LEN..bytes.len() - payload.len()];
        Ok(Self {
            header,
            payload,
            mss: parse_mss(options)?,
        })
    }

    pub(super) fn has(&self, flag: u8) -> bool {
        self.header.flags & flag != 0
    }

    /// Length in sequence space: data, plus one each for SYN and FIN.
    pub(super) fn sequence_len(&self) -> i64 {
        self.payload.len() as i64
            + i64::from(self.has(TcpFlags::SYN))
            + i64::from(self.has(TcpFlags::FIN))
    }
}

/// Find the maximum segment size among the options. Every step moves on by at
/// least one byte, so the walk ends.
fn parse_mss(mut options: &[u8]) -> Result<Option<u16>, NetError> {
    const END: u8 = 0;
    const NO_OPERATION: u8 = 1;
    const MAX_SEGMENT_SIZE: u8 = 2;

    let mut mss = None;
    loop {
        options = match *options {
            [] | [END, ..] => return Ok(mss),
            [NO_OPERATION, ref rest @ ..] => rest,
            [kind, len, ..] if len >= 2 && usize::from(len) <= options.len() => {
                let (option, rest) = options.split_at(usize::from(len));
                if kind == MAX_SEGMENT_SIZE {
                    let [_, _, high, low] = *option else {
                        return Err(NetError::InvalidHeader);
                    };
                    mss = Some(u16::from_be_bytes([high, low]));
                }
                rest
            }
            _ => return Err(NetError::InvalidHeader),
        };
    }
}

/// Checksum over pseudo-header and segment. Zero for a received segment whose
/// checksum is right.
fn checksum(source: IpAddress, destination: IpAddress, segment: &[u8]) -> Result<u16, NetError> {
    let len = u16::try_from(segment.len()).map_err(|_| NetError::InvalidHeader)?;
    // Not more than 65535 bytes, so the 32-bit sums below cannot overflow.
    let mut sum = match (source, destination) {
        (IpAddress::V4(s), IpAddress::V4(d)) => {
            tcp_checksum_pseudo_header(*s.as_bytes(), *d.as_bytes(), len)
        }
        (IpAddress::V6(s), IpAddress::V6(d)) => {
            // RFC 8200 section 8.1; 6 is TCP's protocol number.
            sum_words(s.as_bytes()) + sum_words(d.as_bytes()) + u32::from(len) + 6
        }
        _ => return Err(NetError::InvalidAddress),
    };
    sum += sum_words(segment);
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    Ok(!(sum as u16))
}

fn sum_words(bytes: &[u8]) -> u32 {
    bytes
        .chunks(2)
        .map(|pair| {
            u32::from(u16::from_be_bytes([
                pair[0],
                pair.get(1).copied().unwrap_or(0),
            ]))
        })
        .sum()
}

/// The fields of a segment to send that differ from one to the next.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Fields {
    pub(super) seq: u32,
    pub(super) ack: u32,
    pub(super) flags: u8,
    pub(super) window: u16,
    /// Send the maximum-segment-size option with this value.
    pub(super) mss: Option<u16>,
}

/// Write a segment into `out`. `fill` writes the payload of `payload_len`
/// bytes.
pub(super) fn write_segment(
    out: &mut [u8],
    source: TcpEndpoint,
    destination: TcpEndpoint,
    fields: Fields,
    payload_len: usize,
    fill: impl FnOnce(&mut [u8]),
) -> Result<Outgoing, NetError> {
    let header_len = match fields.mss {
        Some(_) => MAX_HEADER_LEN,
        None => TcpHeader::HEADER_MIN_LEN,
    };
    let len = header_len + payload_len;
    let segment = out.get_mut(..len).ok_or(NetError::BufferTooSmall)?;
    let header = TcpHeader {
        src_port: source.port,
        dst_port: destination.port,
        seq_num: fields.seq,
        ack_num: fields.ack,
        data_offset: (header_len / 4) as u8,
        flags: fields.flags,
        window: fields.window,
        checksum: 0,
        urgent_ptr: 0,
    };
    segment[..TcpHeader::HEADER_MIN_LEN].copy_from_slice(&header.serialize());
    if let Some(mss) = fields.mss {
        let [high, low] = mss.to_be_bytes();
        segment[TcpHeader::HEADER_MIN_LEN..MAX_HEADER_LEN].copy_from_slice(&[2, 4, high, low]);
    }
    fill(&mut segment[header_len..]);
    let sum = checksum(source.address, destination.address, segment)?;
    segment[16..18].copy_from_slice(&sum.to_be_bytes());
    Ok(Outgoing {
        source: source.address,
        destination: destination.address,
        len,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{client_end, server_end};
    use super::*;

    fn written(mss: Option<u16>, payload: &[u8]) -> ([u8; 64], usize) {
        let mut out = [0u8; 64];
        let fields = Fields {
            seq: 7,
            ack: 9,
            flags: TcpFlags::ACK,
            window: 100,
            mss,
        };
        let sent = write_segment(
            &mut out,
            client_end(4000),
            server_end(),
            fields,
            payload.len(),
            |room| room.copy_from_slice(payload),
        )
        .unwrap();
        assert_eq!(sent.source, client_end(4000).address);
        assert_eq!(sent.destination, server_end().address);
        (out, sent.len)
    }

    fn parse(bytes: &[u8]) -> Result<Segment<'_>, NetError> {
        Segment::parse(client_end(0).address, server_end().address, bytes)
    }

    #[test]
    fn written_segments_parse_again() {
        for payload in [&b""[..], b"odd", b"even"] {
            for mss in [None, Some(1460)] {
                let (out, len) = written(mss, payload);
                let segment = parse(&out[..len]).unwrap();
                assert_eq!(segment.payload, payload);
                assert_eq!(segment.mss, mss);
                assert_eq!(segment.header.seq_num, 7);
            }
        }
    }

    #[test]
    fn every_flipped_bit_is_noticed() {
        let (out, len) = written(Some(1460), b"hello");
        for bit in 0..len * 8 {
            let mut bad = out;
            bad[bit / 8] ^= 1 << (bit % 8);
            assert!(parse(&bad[..len]).is_err(), "bit {bit}");
        }
    }

    #[test]
    fn known_checksum_over_ipv6() {
        // Worked out by hand: addresses 2001:db8::1 and 2001:db8::2, a header
        // with only ports 1 and 2 and the data offset set.
        // 2*(2001+0db8) + 1 + 2 + 0014 + 0006 + 1 + 2 + 5000 = ab92
        let source = TcpEndpoint {
            address: IpAddress::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
            port: 1,
        };
        let destination = TcpEndpoint {
            address: IpAddress::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 2)),
            port: 2,
        };
        let mut out = [0u8; 20];
        write_segment(&mut out, source, destination, Fields::default(), 0, |_| {}).unwrap();
        assert_eq!(out[16..18], (!0xab92u16).to_be_bytes());
    }

    #[test]
    fn mixed_ip_versions_are_refused() {
        let (out, len) = written(None, b"");
        let v6 = IpAddress::V6(Ipv6Addr::LOOPBACK);
        assert_eq!(
            Segment::parse(v6, server_end().address, &out[..len]).err(),
            Some(NetError::InvalidAddress)
        );
    }

    #[test]
    fn options_are_walked_safely() {
        assert_eq!(parse_mss(&[]), Ok(None));
        assert_eq!(parse_mss(&[1, 1, 2, 4, 5, 0xB4]), Ok(Some(1460)));
        // Unknown options are skipped; nothing after the end marker counts.
        assert_eq!(parse_mss(&[3, 3, 7, 2, 4, 2, 0]), Ok(Some(512)));
        assert_eq!(parse_mss(&[0, 2, 4, 2, 0]), Ok(None));
        for bad in [
            &[2u8][..],
            &[2, 0, 0, 0],
            &[2, 1, 0, 0],
            &[2, 3, 1],
            &[2, 4, 1],
            &[8, 10, 0, 0],
        ] {
            assert_eq!(parse_mss(bad), Err(NetError::InvalidHeader), "{bad:?}");
        }
    }

    #[test]
    fn a_short_buffer_is_an_error() {
        let mut out = [0u8; 23];
        let fields = Fields {
            mss: Some(1),
            ..Fields::default()
        };
        assert_eq!(
            write_segment(&mut out, server_end(), client_end(1), fields, 0, |_| {}),
            Err(NetError::BufferTooSmall)
        );
    }

    #[test]
    fn only_single_hosts_count() {
        for bad in [
            IpAddress::V4(Ipv4Addr::ANY),
            IpAddress::V4(Ipv4Addr::BROADCAST),
            IpAddress::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddress::V6(Ipv6Addr::UNSPECIFIED),
            IpAddress::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
        ] {
            assert!(!bad.is_single_host());
        }
        assert!(client_end(1).address.is_single_host());
    }
}
