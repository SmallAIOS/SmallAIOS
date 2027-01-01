// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Parser of the network file, `smallaios-net.txt` on the USB stick.
//!
//! One `key=value` per line. Empty lines and lines starting with `#` are
//! skipped; blanks around keys and values do not count.
//!
//! | Key | Value | Meaning |
//! |-----|-------|---------|
//! | `address` | `192.0.2.10/24` | use this IPv4 address and prefix length, send no DHCP request |
//! | `gateway` | `192.0.2.1` | router for everything outside that network; needs `address` |
//! | `dhcp` | `yes` or `no` | `yes` is the default without `address`; with it, only `no` makes sense |
//! | `show-addresses` | `yes` or `no` | print addresses in full for this boot; default `no` |
//!
//! The file is refused as a whole at the first thing not understood: half of
//! it applied would be a configuration nobody wrote.

use core::fmt;

use crate::ipv4::Ipv4Addr;

use super::{Ipv4Config, Ipv4Source};

/// Longest file that is read.
pub const MAX_FILE_LEN: usize = 1024;

/// What the network file asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkFile {
    /// Where the IPv4 address comes from.
    pub ipv4: Ipv4Source,
    /// Print addresses in full.
    pub show_addresses: bool,
}

impl Default for NetworkFile {
    /// What applies without a file, or with one that is refused.
    fn default() -> Self {
        NetworkFile {
            ipv4: Ipv4Source::Dhcp,
            show_addresses: false,
        }
    }
}

/// What is wrong with a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileProblem {
    /// The file is longer than [`MAX_FILE_LEN`].
    TooLong,
    /// The line is not plain ASCII text.
    NotText,
    /// There is no `=`.
    NoEqualsSign,
    /// The key is not one of ours.
    UnknownKey,
    /// The key was given before.
    Repeated,
    /// The value is not what the key needs.
    BadValue,
    /// `gateway` without `address`.
    GatewayWithoutAddress,
    /// The gateway is not another host in the address's network.
    GatewayNotReachable,
    /// `dhcp=yes` together with `address`, or `dhcp=no` without.
    DhcpContradicts,
}

/// Why a file was refused. Printing it shows the line number and the reason,
/// not the line, which may hold an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileError {
    /// Line number, counted from 1.
    pub line: usize,
    /// What is wrong with it.
    pub problem: FileProblem,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self.problem {
            FileProblem::TooLong => "the file is too long",
            FileProblem::NotText => "not plain text",
            FileProblem::NoEqualsSign => "expected key=value",
            FileProblem::UnknownKey => "unknown key",
            FileProblem::Repeated => "key given twice",
            FileProblem::BadValue => "value not understood",
            FileProblem::GatewayWithoutAddress => "gateway needs an address line",
            FileProblem::GatewayNotReachable => "gateway is not in the address's network",
            FileProblem::DhcpContradicts => "dhcp does not fit the address line",
        };
        write!(f, "line {}: {}", self.line, text)
    }
}

/// A value and the line it stands on.
type Line<T> = Option<(usize, T)>;

/// Parse the network file.
///
/// # Errors
///
/// The first line that cannot be used. The caller reports it and goes on with
/// [`NetworkFile::default`], which is DHCP.
pub fn parse_network_file(bytes: &[u8]) -> Result<NetworkFile, FileError> {
    let mut address: Line<(Ipv4Addr, u8)> = None;
    let mut gateway: Line<Ipv4Addr> = None;
    let mut dhcp: Line<bool> = None;
    let mut show: Line<bool> = None;

    let mut end_of_last = 0;
    for (index, raw) in bytes.split(|b| *b == b'\n').enumerate() {
        let line = index + 1;
        let fail = |problem| Err(FileError { line, problem });
        end_of_last += raw.len() + 1;
        if end_of_last - 1 > MAX_FILE_LEN {
            return fail(FileProblem::TooLong);
        }
        let Ok(text) = core::str::from_utf8(raw) else {
            return fail(FileProblem::NotText);
        };
        let text = text.trim_ascii();
        if text.bytes().any(|b| !matches!(b, b'\t' | b' '..=b'~')) {
            return fail(FileProblem::NotText);
        }
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let Some((key, value)) = text.split_once('=') else {
            return fail(FileProblem::NoEqualsSign);
        };
        let value = value.trim_ascii();
        let fresh = match key.trim_ascii() {
            "address" => set(&mut address, line, parse_address_and_prefix(value)),
            "gateway" => set(&mut gateway, line, parse_address(value)),
            "dhcp" => set(&mut dhcp, line, parse_yes_no(value)),
            "show-addresses" => set(&mut show, line, parse_yes_no(value)),
            _ => Err(FileProblem::UnknownKey),
        };
        if let Err(problem) = fresh {
            return fail(problem);
        }
    }

    let ipv4 = match (address, dhcp) {
        (None, Some((line, false))) | (Some(_), Some((line, true))) => {
            return Err(FileError {
                line,
                problem: FileProblem::DhcpContradicts,
            })
        }
        (None, _) => {
            if let Some((line, _)) = gateway {
                return Err(FileError {
                    line,
                    problem: FileProblem::GatewayWithoutAddress,
                });
            }
            Ipv4Source::Dhcp
        }
        (Some((line, (addr, prefix_len))), _) => {
            let alone = Ipv4Config {
                addr,
                prefix_len,
                gateway: None,
            };
            if !alone.is_usable() {
                return Err(FileError {
                    line,
                    problem: FileProblem::BadValue,
                });
            }
            let config = Ipv4Config {
                gateway: gateway.map(|g| g.1),
                ..alone
            };
            if let (false, Some((line, _))) = (config.is_usable(), gateway) {
                return Err(FileError {
                    line,
                    problem: FileProblem::GatewayNotReachable,
                });
            }
            Ipv4Source::Static(config)
        }
    };
    Ok(NetworkFile {
        ipv4,
        show_addresses: show.is_some_and(|s| s.1),
    })
}

fn set<T>(slot: &mut Line<T>, line: usize, value: Option<T>) -> Result<(), FileProblem> {
    if slot.is_some() {
        return Err(FileProblem::Repeated);
    }
    *slot = Some((line, value.ok_or(FileProblem::BadValue)?));
    Ok(())
}

fn parse_yes_no(text: &str) -> Option<bool> {
    match text {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn parse_address_and_prefix(text: &str) -> Option<(Ipv4Addr, u8)> {
    let (addr, prefix) = text.split_once('/')?;
    Some((parse_address(addr)?, parse_number(prefix)?))
}

fn parse_address(text: &str) -> Option<Ipv4Addr> {
    let mut parts = text.split('.');
    let mut octets = [0u8; 4];
    for octet in &mut octets {
        *octet = parse_number(parts.next()?)?;
    }
    parts
        .next()
        .is_none()
        .then(|| Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]))
}

/// A decimal number without sign or leading zeros. Some programs read a
/// leading zero as octal, so `010` has no safe meaning.
fn parse_number(text: &str) -> Option<u8> {
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    if !digits || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::ToString;

    fn fails(text: &[u8]) -> (usize, FileProblem) {
        let error = parse_network_file(text).unwrap_err();
        (error.line, error.problem)
    }

    fn static_config(text: &str) -> Ipv4Config {
        match parse_network_file(text.as_bytes()).unwrap().ipv4 {
            Ipv4Source::Static(config) => config,
            Ipv4Source::Dhcp => panic!("expected a static address"),
        }
    }

    #[test]
    fn empty_file_means_dhcp() {
        for text in ["", "\n", "# nothing here\r\n\r\n", "dhcp=yes", "  \t "] {
            let file = parse_network_file(text.as_bytes()).unwrap();
            assert_eq!(file, NetworkFile::default());
            assert_eq!(file.ipv4, Ipv4Source::Dhcp);
            assert!(!file.show_addresses);
        }
    }

    #[test]
    fn static_address() {
        let text = "# bench\r\naddress = 192.0.2.10/24\r\n gateway=192.0.2.1 \r\ndhcp=no\r\n\
                    show-addresses=yes\r\n";
        let config = static_config(text);
        assert_eq!(config.addr, Ipv4Addr::new(192, 0, 2, 10));
        assert_eq!(config.prefix_len, 24);
        assert_eq!(config.gateway, Some(Ipv4Addr::new(192, 0, 2, 1)));
        assert!(parse_network_file(text.as_bytes()).unwrap().show_addresses);
        // The order of lines does not matter, and the gateway may be missing.
        assert_eq!(
            static_config("gateway=192.0.2.1\naddress=192.0.2.10/24"),
            config
        );
        assert_eq!(static_config("address=192.0.2.10/24").gateway, None);
        // A network of two has no network or broadcast address.
        assert_eq!(static_config("address=192.0.2.0/31").prefix_len, 31);
    }

    #[test]
    fn names_the_line_and_the_problem() {
        use FileProblem::*;
        for (text, line, problem) in [
            ("\nhello", 2, NoEqualsSign),
            ("dhcp=yes\nadress=192.0.2.1/24", 2, UnknownKey),
            ("Dhcp=yes", 1, UnknownKey),
            ("=yes", 1, UnknownKey),
            ("dhcp=yes\n\ndhcp=yes", 3, Repeated),
            ("dhcp=", 1, BadValue),
            ("dhcp=maybe", 1, BadValue),
            ("show-addresses=1", 1, BadValue),
            ("gateway=192.0.2.1", 1, GatewayWithoutAddress),
            ("dhcp=no", 1, DhcpContradicts),
            ("address=192.0.2.10/24\ndhcp=yes", 2, DhcpContradicts),
            (
                "address=192.0.2.10/24\ngateway=198.51.100.1",
                2,
                GatewayNotReachable,
            ),
            (
                "address=192.0.2.10/24\ngateway=192.0.2.10",
                2,
                GatewayNotReachable,
            ),
            (
                "address=192.0.2.10/24\ngateway=192.0.2.255",
                2,
                GatewayNotReachable,
            ),
            ("dhcp=y\u{e9}s", 1, NotText),
            ("# fine\n\u{0}", 2, NotText),
        ] {
            assert_eq!(fails(text.as_bytes()), (line, problem), "{text:?}");
        }
        // UTF-16, as some editors write it
        assert_eq!(fails(b"\xff\xfed\0h\0c\0p\0"), (1, NotText));
    }

    #[test]
    fn bad_addresses() {
        for value in [
            "",
            "192.0.2.10",
            "192.0.2.10/",
            "192.0.2.10/33",
            "192.0.2.10/0",
            "192.0.2.10/-1",
            "192.0.2.10/+24",
            "192.0.2.10/24/1",
            "192.0.2/24",
            "192.0.2.10.1/24",
            "192.0.2.256/24",
            "192.0.2.010/24",
            "192.0..10/24",
            "192.0.2. 10/24",
            "0.0.0.0/24",
            "127.0.0.1/8",
            "224.0.0.1/24",
            "255.255.255.255/32",
            "192.0.2.0/24",
            "192.0.2.255/24",
            "99999999999999999999.0.2.1/24",
            "2001:db8::1/64",
        ] {
            let text = format!("address={value}");
            assert_eq!(fails(text.as_bytes()), (1, FileProblem::BadValue), "{text}");
        }
    }

    #[test]
    fn oversized_file() {
        let mut text = alloc::vec![b'#'; MAX_FILE_LEN];
        assert!(parse_network_file(&text).is_ok());
        text.push(b'#');
        assert_eq!(fails(&text), (1, FileProblem::TooLong));
        text[10] = b'\n';
        assert_eq!(fails(&text), (2, FileProblem::TooLong));
    }

    #[test]
    fn message_does_not_repeat_the_line() {
        let error = parse_network_file(b"address=192.0.2.300/24").unwrap_err();
        assert_eq!(error.to_string(), "line 1: value not understood");
    }
}
