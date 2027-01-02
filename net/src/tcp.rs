// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TCP for SmallAIOS: a small server-side TCP that carries data.
//!
//! - [`TcpHeader`], [`TcpFlags`], [`TcpState`]: the wire format and the state
//!   names.
//! - [`TcpConnection`]: one connection. It delivers received bytes in order,
//!   keeps sent bytes until they are acknowledged and sends them again after
//!   a timeout.
//! - [`TcpListener`]: one port with a fixed number of connection slots.
//! - [`SequenceSource`]: initial sequence numbers nobody else can guess.
//!
//! Nothing in here waits, reads a clock or touches a device. The caller hands
//! received segments in (`on_segment`), passes the time in milliseconds, and
//! asks for segments to send (`poll_transmit`) until there are none. All
//! buffers are allocated when a connection or listener is created; no received
//! segment makes the memory grow.
//!
//! Left out on purpose: congestion control (the fixed buffers are the only
//! limit on data in flight), selective acknowledgement, window scaling, round
//! trip measurement (the first resend comes after a fixed time), fast
//! retransmit, timestamps, urgent data and simultaneous open. `docs/tcp.md`
//! gives the reason for each and what it costs.
//!
//! Different from the RFCs on purpose: most time limits are shorter, because a
//! few slots have to serve everyone. An unfinished opening, a closed window
//! and missing acknowledgements are given up sooner, the first resend comes
//! sooner, and a finished connection is remembered for a shorter time and
//! gives way at once when its slot is needed. [`TcpConfig`] names the RFC's
//! value and the reason beside each limit.
//!
//! Answers to segments that do not fit a connection, and resets to segments
//! that belong to none, are limited per second, so that forged segments cannot
//! make the board flood a third party. Ordinary acknowledgements and the
//! answer to a new connection request are not limited here.

mod budget;
mod buffer;
mod connection;
#[cfg(test)]
mod connection_tests;
mod listener;
#[cfg(test)]
mod listener_tests;
mod segment;
mod seq;
#[cfg(test)]
pub(crate) mod testutil;

pub use connection::{TcpConfig, TcpConnection, MAX_MTU};
pub use listener::{ConnectionId, ListenerCounters, TcpListener};
pub use segment::{IpAddress, Outgoing, TcpEndpoint};
pub use seq::SequenceSource;

use crate::NetError;

// ---------------------------------------------------------------------------
// TcpState
// ---------------------------------------------------------------------------

/// TCP connection states per RFC 793.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpState {
    /// No connection exists.
    Closed,
    /// Waiting for an incoming SYN.
    Listen,
    /// SYN sent, awaiting SYN-ACK.
    SynSent,
    /// SYN received, awaiting ACK of our SYN.
    SynReceived,
    /// Connection is open and data can flow.
    Established,
    /// First FIN sent, awaiting ACK.
    FinWait1,
    /// First FIN acknowledged, awaiting peer FIN.
    FinWait2,
    /// Peer sent FIN, awaiting local close.
    CloseWait,
    /// Both sides sent FIN, awaiting final ACK.
    Closing,
    /// Peer FIN acknowledged, awaiting ACK of our FIN.
    LastAck,
    /// Waiting for enough time to ensure remote received ACK of FIN.
    TimeWait,
}

impl TcpState {
    /// Returns `true` if the connection is fully established and data can flow
    /// in at least one direction.
    pub fn is_connected(&self) -> bool {
        matches!(self, TcpState::Established | TcpState::CloseWait)
    }

    /// Returns `true` if the local side is permitted to send data.
    pub fn can_send(&self) -> bool {
        matches!(self, TcpState::Established | TcpState::CloseWait)
    }

    /// Returns `true` if the local side is permitted to receive data.
    pub fn can_receive(&self) -> bool {
        matches!(
            self,
            TcpState::Established | TcpState::FinWait1 | TcpState::FinWait2
        )
    }
}

// ---------------------------------------------------------------------------
// TcpFlags
// ---------------------------------------------------------------------------

/// TCP header flag constants.
pub struct TcpFlags;

impl TcpFlags {
    /// FIN — no more data from sender.
    pub const FIN: u8 = 0x01;
    /// SYN — synchronize sequence numbers.
    pub const SYN: u8 = 0x02;
    /// RST — reset the connection.
    pub const RST: u8 = 0x04;
    /// PSH — push buffered data to the application.
    pub const PSH: u8 = 0x08;
    /// ACK — acknowledgment field is significant.
    pub const ACK: u8 = 0x10;
    /// URG — urgent pointer field is significant.
    pub const URG: u8 = 0x20;
}

// ---------------------------------------------------------------------------
// TcpHeader
// ---------------------------------------------------------------------------

/// Parsed TCP segment header (fixed 20-byte portion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpHeader {
    /// Source port number.
    pub src_port: u16,
    /// Destination port number.
    pub dst_port: u16,
    /// Sequence number.
    pub seq_num: u32,
    /// Acknowledgment number.
    pub ack_num: u32,
    /// Data offset in 32-bit words (minimum 5).
    pub data_offset: u8,
    /// TCP flags (combination of [`TcpFlags`] constants).
    pub flags: u8,
    /// Receive window size.
    pub window: u16,
    /// Header checksum.
    pub checksum: u16,
    /// Urgent pointer.
    pub urgent_ptr: u16,
}

impl TcpHeader {
    /// Minimum TCP header length in bytes (no options).
    pub const HEADER_MIN_LEN: usize = 20;

    /// Parse a TCP header from raw bytes.
    ///
    /// Returns the parsed header and a slice of the payload (everything past
    /// the header including any options). Returns [`NetError::PacketTooShort`]
    /// if `data` is shorter than 20 bytes or shorter than the data offset
    /// indicates. Returns [`NetError::InvalidHeader`] if the data offset is
    /// less than 5.
    pub fn parse(data: &[u8]) -> Result<(TcpHeader, &[u8]), NetError> {
        if data.len() < Self::HEADER_MIN_LEN {
            return Err(NetError::PacketTooShort);
        }

        let src_port = u16::from_be_bytes([data[0], data[1]]);
        let dst_port = u16::from_be_bytes([data[2], data[3]]);
        let seq_num = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        let ack_num = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
        let data_offset = (data[12] >> 4) & 0x0F;
        let flags = data[13];
        let window = u16::from_be_bytes([data[14], data[15]]);
        let checksum = u16::from_be_bytes([data[16], data[17]]);
        let urgent_ptr = u16::from_be_bytes([data[18], data[19]]);

        // Data offset is in 32-bit words; minimum is 5 (20 bytes).
        if data_offset < 5 {
            return Err(NetError::InvalidHeader);
        }

        let header_len = (data_offset as usize) * 4;
        if data.len() < header_len {
            return Err(NetError::PacketTooShort);
        }

        let header = TcpHeader {
            src_port,
            dst_port,
            seq_num,
            ack_num,
            data_offset,
            flags,
            window,
            checksum,
            urgent_ptr,
        };

        Ok((header, &data[header_len..]))
    }

    /// Serialize the 20-byte fixed TCP header to a byte array.
    ///
    /// Options are not included; the caller must append them separately if
    /// required.
    pub fn serialize(&self) -> [u8; 20] {
        let mut buf = [0u8; 20];
        buf[0..2].copy_from_slice(&self.src_port.to_be_bytes());
        buf[2..4].copy_from_slice(&self.dst_port.to_be_bytes());
        buf[4..8].copy_from_slice(&self.seq_num.to_be_bytes());
        buf[8..12].copy_from_slice(&self.ack_num.to_be_bytes());
        buf[12] = (self.data_offset << 4) & 0xF0;
        buf[13] = self.flags;
        buf[14..16].copy_from_slice(&self.window.to_be_bytes());
        buf[16..18].copy_from_slice(&self.checksum.to_be_bytes());
        buf[18..20].copy_from_slice(&self.urgent_ptr.to_be_bytes());
        buf
    }
}

// ---------------------------------------------------------------------------
// Pseudo-header checksum helper
// ---------------------------------------------------------------------------

/// Compute the partial checksum for the TCP pseudo-header.
///
/// The pseudo-header (per RFC 793) consists of source IP, destination IP, a
/// zero byte, the protocol number (6 for TCP), and the TCP segment length.
/// This function sums those fields as 16-bit words and returns the partial
/// 32-bit accumulator so the caller can continue folding in the TCP
/// header and payload.
pub fn tcp_checksum_pseudo_header(src_ip: [u8; 4], dst_ip: [u8; 4], tcp_len: u16) -> u32 {
    let mut sum: u32 = 0;

    // Source IP (two 16-bit words)
    sum += u16::from_be_bytes([src_ip[0], src_ip[1]]) as u32;
    sum += u16::from_be_bytes([src_ip[2], src_ip[3]]) as u32;

    // Destination IP (two 16-bit words)
    sum += u16::from_be_bytes([dst_ip[0], dst_ip[1]]) as u32;
    sum += u16::from_be_bytes([dst_ip[2], dst_ip[3]]) as u32;

    // Zero + Protocol (TCP = 6)
    sum += 6u32;

    // TCP segment length
    sum += tcp_len as u32;

    sum
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- TcpState methods ---------------------------------------------------

    #[test]
    fn test_state_is_connected() {
        assert!(TcpState::Established.is_connected());
        assert!(TcpState::CloseWait.is_connected());
        assert!(!TcpState::Closed.is_connected());
        assert!(!TcpState::Listen.is_connected());
        assert!(!TcpState::SynSent.is_connected());
        assert!(!TcpState::TimeWait.is_connected());
    }

    #[test]
    fn test_state_can_send() {
        assert!(TcpState::Established.can_send());
        assert!(TcpState::CloseWait.can_send());
        assert!(!TcpState::Closed.can_send());
        assert!(!TcpState::FinWait1.can_send());
        assert!(!TcpState::FinWait2.can_send());
    }

    #[test]
    fn test_state_can_receive() {
        assert!(TcpState::Established.can_receive());
        assert!(TcpState::FinWait1.can_receive());
        assert!(TcpState::FinWait2.can_receive());
        assert!(!TcpState::Closed.can_receive());
        assert!(!TcpState::CloseWait.can_receive());
        assert!(!TcpState::LastAck.can_receive());
    }

    // -- TcpFlags constants -------------------------------------------------

    #[test]
    fn test_flag_values() {
        assert_eq!(TcpFlags::FIN, 0x01);
        assert_eq!(TcpFlags::SYN, 0x02);
        assert_eq!(TcpFlags::RST, 0x04);
        assert_eq!(TcpFlags::PSH, 0x08);
        assert_eq!(TcpFlags::ACK, 0x10);
        assert_eq!(TcpFlags::URG, 0x20);
    }

    #[test]
    fn test_flag_combinations() {
        let syn_ack = TcpFlags::SYN | TcpFlags::ACK;
        assert_eq!(syn_ack, 0x12);

        let fin_ack = TcpFlags::FIN | TcpFlags::ACK;
        assert_eq!(fin_ack, 0x11);
    }

    // -- TcpHeader parse / serialize ----------------------------------------

    #[test]
    fn test_parse_valid_header() {
        let mut data = [0u8; 24];
        // src_port = 8080
        data[0..2].copy_from_slice(&8080u16.to_be_bytes());
        // dst_port = 80
        data[2..4].copy_from_slice(&80u16.to_be_bytes());
        // seq_num = 1000
        data[4..8].copy_from_slice(&1000u32.to_be_bytes());
        // ack_num = 2000
        data[8..12].copy_from_slice(&2000u32.to_be_bytes());
        // data_offset = 5 (20 bytes), flags = SYN
        data[12] = 5 << 4;
        data[13] = TcpFlags::SYN;
        // window = 65535
        data[14..16].copy_from_slice(&65535u16.to_be_bytes());
        // checksum = 0xABCD
        data[16..18].copy_from_slice(&0xABCDu16.to_be_bytes());
        // urgent = 0
        data[18..20].copy_from_slice(&0u16.to_be_bytes());
        // 4 bytes payload
        data[20..24].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);

        let (hdr, payload) = TcpHeader::parse(&data).unwrap();
        assert_eq!(hdr.src_port, 8080);
        assert_eq!(hdr.dst_port, 80);
        assert_eq!(hdr.seq_num, 1000);
        assert_eq!(hdr.ack_num, 2000);
        assert_eq!(hdr.data_offset, 5);
        assert_eq!(hdr.flags, TcpFlags::SYN);
        assert_eq!(hdr.window, 65535);
        assert_eq!(hdr.checksum, 0xABCD);
        assert_eq!(hdr.urgent_ptr, 0);
        assert_eq!(payload, &[0xDE, 0xAD, 0xBE, 0xEF]);
    }

    #[test]
    fn test_parse_too_short() {
        let data = [0u8; 19];
        assert_eq!(TcpHeader::parse(&data), Err(NetError::PacketTooShort));
    }

    #[test]
    fn test_parse_invalid_data_offset() {
        let mut data = [0u8; 20];
        // data_offset = 3 (invalid, minimum is 5)
        data[12] = 3 << 4;
        assert_eq!(TcpHeader::parse(&data), Err(NetError::InvalidHeader));
    }

    #[test]
    fn test_serialize_roundtrip() {
        let original = TcpHeader {
            src_port: 12345,
            dst_port: 443,
            seq_num: 0xDEADBEEF,
            ack_num: 0xCAFEBABE,
            data_offset: 5,
            flags: TcpFlags::SYN | TcpFlags::ACK,
            window: 32768,
            checksum: 0x1234,
            urgent_ptr: 0,
        };

        let bytes = original.serialize();
        assert_eq!(bytes.len(), 20);

        let (parsed, payload) = TcpHeader::parse(&bytes).unwrap();
        assert_eq!(parsed, original);
        assert!(payload.is_empty());
    }

    #[test]
    fn test_header_min_len_constant() {
        assert_eq!(TcpHeader::HEADER_MIN_LEN, 20);
    }

    // -- Pseudo-header checksum ---------------------------------------------

    #[test]
    fn test_pseudo_header_checksum() {
        let src = [192, 168, 1, 1];
        let dst = [10, 0, 0, 1];
        let tcp_len: u16 = 40;
        let sum = tcp_checksum_pseudo_header(src, dst, tcp_len);

        // Manual calculation:
        // 192.168 = 0xC0A8, 1.1 = 0x0101 → 0xC0A8 + 0x0101
        // 10.0 = 0x0A00, 0.1 = 0x0001 → 0x0A00 + 0x0001
        // protocol = 6, tcp_len = 40
        let expected: u32 = 0xC0A8 + 0x0101 + 0x0A00 + 0x0001 + 6 + 40;
        assert_eq!(sum, expected);
    }
}
