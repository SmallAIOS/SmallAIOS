// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Addresses for the log.

use core::fmt;

use super::{IpAddress, Ipv4Config, Status};

/// Prints an address with its host part hidden, or in full when the network
/// file asked for that: `192.0.2.x/24`, `fe80::x`.
///
/// Use this for everything that reaches the serial port or the screen.
#[derive(Clone, Copy)]
pub struct ShownAddr {
    addr: IpAddress,
    prefix_len: u8,
    full: bool,
}

impl ShownAddr {
    /// Our IPv4 address.
    pub fn ipv4(config: &Ipv4Config, full: bool) -> Self {
        ShownAddr {
            addr: IpAddress::V4(config.addr),
            prefix_len: config.prefix_len,
            full,
        }
    }

    /// Our IPv6 link-local address.
    pub fn ipv6(status: &Status, full: bool) -> Self {
        ShownAddr {
            addr: IpAddress::V6(status.ipv6_addr),
            prefix_len: 64,
            full,
        }
    }
}

impl fmt::Display for ShownAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.addr {
            IpAddress::V4(addr) if self.full => write!(f, "{}/{}", addr, self.prefix_len),
            IpAddress::V4(addr) => {
                // An octet is shown if it lies wholly in the network part.
                // The last one never is, however long the prefix.
                let shown = usize::from(self.prefix_len / 8).min(3);
                for (index, octet) in addr.as_bytes().iter().enumerate() {
                    if index > 0 {
                        f.write_str(".")?;
                    }
                    if index < shown {
                        write!(f, "{octet}")?;
                    } else {
                        f.write_str("x")?;
                    }
                }
                write!(f, "/{}", self.prefix_len)
            }
            IpAddress::V6(addr) if self.full => write!(f, "{addr}"),
            // The whole host part comes from the MAC address.
            IpAddress::V6(_) => f.write_str("fe80::x"),
        }
    }
}

impl fmt::Debug for ShownAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
