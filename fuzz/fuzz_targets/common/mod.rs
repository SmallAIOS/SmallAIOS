//! What the fuzz targets of the network stack share: reading the fuzzer's
//! bytes as a list of decisions, and the Internet checksum, written here once
//! more so that the targets do not trust the code under test.
//!
//! All addresses in the targets are from the ranges set aside for
//! documentation (RFC 5737, RFC 7042) or are link-local.

#![allow(dead_code)] // Each target uses a part.

/// The fuzzer's bytes, used up from the front. Past the end everything is 0.
pub struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The next `count` bytes, or what is left.
    pub fn bytes(&mut self, count: usize) -> &'a [u8] {
        let (taken, rest) = self.0.split_at(count.min(self.0.len()));
        self.0 = rest;
        taken
    }

    pub fn byte(&mut self) -> u8 {
        self.bytes(1).first().copied().unwrap_or(0)
    }

    pub fn word(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    pub fn long(&mut self) -> u32 {
        u32::from(self.word()) << 16 | u32::from(self.word())
    }
}

/// Ones' complement sum of `parts`, as if they stood one after the other.
/// Every part but the last has an even length.
fn sum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    for part in parts {
        for pair in part.chunks(2) {
            sum += u64::from(pair[0]) << 8 | u64::from(*pair.get(1).unwrap_or(&0));
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

/// The checksum to write over `parts`, in which its own field is zero.
pub fn checksum(parts: &[&[u8]]) -> u16 {
    !sum(parts)
}

/// Whether `parts` contain a right checksum.
pub fn is_intact(parts: &[&[u8]]) -> bool {
    sum(parts) == 0xffff
}

/// The pseudo-header that TCP, UDP and ICMPv6 put into their checksum.
pub fn pseudo_header(source: &[u8], destination: &[u8], protocol: u8, length: usize) -> Vec<u8> {
    let mut header = [source, destination].concat();
    header.extend_from_slice(&(length as u32).to_be_bytes());
    header.extend_from_slice(&[0, 0, 0, protocol]);
    header
}
