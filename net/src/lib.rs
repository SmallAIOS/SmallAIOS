// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS Native Network Stack
//!
//! Minimal TCP/IP stack for AI inference IPC transport:
//! - Ethernet frame handling
//! - IPv4 with ARP, static routing
//! - IPv6 with NDP, SLAAC, static routing
//! - TCP that carries data: in-order delivery, resending, a listener with fixed
//!   slots; no congestion control, SACK or window scaling (see [`tcp`])
//! - A small HTTP/1.1 server on that TCP (see [`http1`])
//! - UDP for DNS/NTP
//! - ICMPv4/ICMPv6 (echo, neighbor discovery)
//! - Built-in packet filter / firewall
//! - QUIC and HTTP/3 framing (library only; without cryptography, so it
//!   refuses to connect; see the `quic` module)
//! - An interface layer that joins one device to all this (feature `netif`)
//! - Network device drivers: virtio-net, Realtek RTL8168 (feature `rtl8168`)

#![no_std]

extern crate alloc;

pub mod arp;
pub mod ethernet;
pub mod firewall;
pub mod http1;
pub mod icmp;
pub mod ipv4;
pub mod ipv6;
pub mod ndp;
pub mod tcp;
pub mod udp;
pub mod virtio_net;

#[cfg(feature = "quic")]
pub mod quic;

#[cfg(feature = "http2")]
pub mod http2;

#[cfg(feature = "rtl8168")]
pub mod rtl8168;

#[cfg(feature = "dhcp")]
pub mod dhcp;

#[cfg(feature = "static-ip")]
pub mod static_ip;

#[cfg(feature = "netif")]
pub mod netif;

use core::fmt;

/// Link speed for network devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSpeed {
    Mbps10,
    Mbps100,
    Mbps1000,
}

/// Longest frame a [`NetworkDevice`] hands out, without its check bytes:
/// 1500 bytes of content, the header, and one VLAN tag. A receive buffer of
/// this size is never too small.
pub const MAX_DEVICE_FRAME: usize = 1518;

/// Trait for network device drivers.
///
/// Implementations provide raw Ethernet frame send/receive. None of the
/// methods waits.
pub trait NetworkDevice {
    /// The driver's own housekeeping: take back sent frames, look at the link.
    /// Called once per round, before the other methods. What goes wrong here
    /// shows as a link that is down.
    fn upkeep(&mut self) {}

    /// Send an Ethernet frame.
    ///
    /// [`NetError::RingFull`] means "not now": the same frame may be offered
    /// again in the next round. After any other error it is lost.
    fn send(&mut self, frame: &[u8]) -> Result<(), NetError>;

    /// Receive an Ethernet frame into the provided buffer.
    /// Returns the number of bytes received.
    ///
    /// [`NetError::NoData`] means that no frame is waiting. A device that
    /// stops earlier, because it hands out only so many per round, returns
    /// [`NetError::DeviceNotReady`]: the caller may rely on the difference.
    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError>;

    /// Get the device MAC address.
    fn mac_address(&self) -> [u8; 6];

    /// Get the current link speed, or None if link is down.
    fn link_status(&self) -> Option<LinkSpeed>;
}

/// Network stack error type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    /// Packet data is shorter than the minimum required length.
    PacketTooShort,
    /// Header fields are invalid or malformed.
    InvalidHeader,
    /// Computed checksum does not match the header checksum.
    ChecksumMismatch,
    /// Provided buffer is too small for the requested operation.
    BufferTooSmall,
    /// Protocol field contains an unsupported or unknown value.
    InvalidProtocol,
    /// Address is malformed or invalid.
    InvalidAddress,
    /// Table has reached its maximum capacity.
    TableFull,
    /// Requested entry was not found.
    NotFound,
    /// Feature or protocol is not yet implemented.
    NotImplemented,
    /// Operation timed out.
    Timeout,
    /// Device has not been initialized.
    DeviceNotReady,
    /// Descriptor ring is full; no free entries available.
    RingFull,
    /// No data available for the requested operation.
    NoData,
    /// The operation needs cryptography that this crate does not have.
    CryptoUnavailable,
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::PacketTooShort => write!(f, "packet too short"),
            NetError::InvalidHeader => write!(f, "invalid header"),
            NetError::ChecksumMismatch => write!(f, "checksum mismatch"),
            NetError::BufferTooSmall => write!(f, "buffer too small"),
            NetError::InvalidProtocol => write!(f, "invalid protocol"),
            NetError::InvalidAddress => write!(f, "invalid address"),
            NetError::TableFull => write!(f, "table full"),
            NetError::NotFound => write!(f, "not found"),
            NetError::NotImplemented => write!(f, "not implemented"),
            NetError::Timeout => write!(f, "timeout"),
            NetError::DeviceNotReady => write!(f, "device not ready"),
            NetError::RingFull => write!(f, "ring full"),
            NetError::NoData => write!(f, "no data"),
            NetError::CryptoUnavailable => {
                write!(f, "unsupported: QUIC has no cryptographic protection")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn test_net_error_display() {
        assert_eq!(format!("{}", NetError::PacketTooShort), "packet too short");
        assert_eq!(
            format!("{}", NetError::ChecksumMismatch),
            "checksum mismatch"
        );
        assert_eq!(format!("{}", NetError::TableFull), "table full");
        assert_eq!(format!("{}", NetError::Timeout), "timeout");
    }

    #[test]
    fn test_net_error_debug() {
        assert_eq!(format!("{:?}", NetError::PacketTooShort), "PacketTooShort");
        assert_eq!(format!("{:?}", NetError::InvalidHeader), "InvalidHeader");
    }

    #[test]
    fn test_net_error_eq() {
        assert_eq!(NetError::PacketTooShort, NetError::PacketTooShort);
        assert_ne!(NetError::PacketTooShort, NetError::InvalidHeader);
    }

    #[test]
    fn test_net_error_clone() {
        let err = NetError::Timeout;
        let cloned = err;
        assert_eq!(err, cloned);
    }

    #[test]
    fn test_net_error_display_all() {
        assert_eq!(format!("{}", NetError::InvalidHeader), "invalid header");
        assert_eq!(format!("{}", NetError::BufferTooSmall), "buffer too small");
        assert_eq!(format!("{}", NetError::InvalidProtocol), "invalid protocol");
        assert_eq!(format!("{}", NetError::InvalidAddress), "invalid address");
        assert_eq!(format!("{}", NetError::NotFound), "not found");
        assert_eq!(format!("{}", NetError::NotImplemented), "not implemented");
        assert_eq!(format!("{}", NetError::DeviceNotReady), "device not ready");
        assert_eq!(format!("{}", NetError::RingFull), "ring full");
        assert_eq!(format!("{}", NetError::NoData), "no data");
    }

    #[test]
    fn test_link_speed_variants() {
        assert_ne!(LinkSpeed::Mbps10, LinkSpeed::Mbps100);
        assert_ne!(LinkSpeed::Mbps100, LinkSpeed::Mbps1000);
        assert_eq!(LinkSpeed::Mbps10, LinkSpeed::Mbps10);
    }
}
