// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What happened to received and sent frames.

use crate::NetError;

/// Why a received frame was not used. Every dropped frame has exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum DropReason {
    /// Too short, too long, or a length field disagrees with the real length.
    BadLength,
    /// A header field has a value that is not allowed.
    BadHeader,
    /// A checksum is wrong.
    BadChecksum,
    /// The sender's address cannot be that of another station.
    BadSource,
    /// For an address we do not hold.
    NotForUs,
    /// Part of a fragmented packet; we do not put fragments together.
    Fragment,
    /// A kind of traffic that is not let in.
    Filtered,
    /// An answer to something we did not ask, or not now.
    Unexpected,
    /// Our address is still being checked, or is not used.
    AddressNotReady,
    /// Another station uses or claims our address.
    AddressConflict,
    /// More requests than we answer.
    RateLimited,
    /// No free frame buffer for the reply.
    QueueFull,
    /// The device reported an error, or an impossible length.
    DeviceError,
}

impl DropReason {
    const COUNT: usize = DropReason::DeviceError as usize + 1;
}

impl From<NetError> for DropReason {
    fn from(error: NetError) -> Self {
        match error {
            NetError::PacketTooShort | NetError::BufferTooSmall => DropReason::BadLength,
            NetError::ChecksumMismatch => DropReason::BadChecksum,
            _ => DropReason::BadHeader,
        }
    }
}

/// Frame counters since start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counters {
    /// Received frames that were used.
    pub accepted: u64,
    /// Frames handed to the device.
    pub sent: u64,
    /// Frames the device refused for good.
    pub send_errors: u64,
    dropped: [u64; DropReason::COUNT],
}

impl Counters {
    /// Received frames dropped for `reason`.
    pub fn dropped(&self, reason: DropReason) -> u64 {
        self.dropped[reason as usize]
    }

    /// Received frames dropped for any reason.
    pub fn dropped_total(&self) -> u64 {
        self.dropped.iter().sum()
    }

    pub(super) fn drop_frame(&mut self, reason: DropReason) {
        self.dropped[reason as usize] += 1;
    }
}
