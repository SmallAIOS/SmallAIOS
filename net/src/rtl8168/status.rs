// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Link state, counters, and the status line.

use core::fmt;

use super::{Error, Step};
use crate::LinkSpeed;

/// The chip's address. Printing it, even with `{:?}`, hides the last three
/// bytes; [`MacAddress::octets`] gives it in full.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MacAddress([u8; 6]);

impl MacAddress {
    pub(crate) const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    pub const fn octets(&self) -> [u8; 6] {
        self.0
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, ..] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:xx:xx:xx")
    }
}

impl fmt::Debug for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// State of the cable, as last read from the chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Down,
    Up { speed: LinkSpeed, full_duplex: bool },
}

impl Link {
    /// Read the PHY status byte. `None` when it says "link" without naming
    /// exactly one speed. main.c:466
    pub(crate) const fn from_phy_status(status: u8) -> Option<Self> {
        if status & 0x02 == 0 {
            return Some(Link::Down);
        }
        let speed = match status & 0x1c {
            0x10 => LinkSpeed::Mbps1000,
            0x08 => LinkSpeed::Mbps100,
            0x04 => LinkSpeed::Mbps10,
            _ => return None,
        };
        Some(Link::Up {
            speed,
            full_duplex: status & 0x01 != 0,
        })
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Link::Down => f.write_str("link down"),
            Link::Up { speed, full_duplex } => {
                let speed = match speed {
                    LinkSpeed::Mbps10 => 10,
                    LinkSpeed::Mbps100 => 100,
                    LinkSpeed::Mbps1000 => 1000,
                };
                let duplex = if *full_duplex { "full" } else { "half" };
                write!(f, "link {speed} Mb/s {duplex} duplex")
            }
        }
    }
}

/// What the driver has counted since start-up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Frames the chip has taken from the transmit ring.
    pub sent: u64,
    /// Frames handed to the caller.
    pub received: u64,
    /// Dropped: the check sum at the end of the frame was wrong.
    pub bad_checksum: u64,
    /// Dropped: the chip called the frame too long or too short.
    pub bad_length: u64,
    /// Dropped: error bit without one of the causes above.
    pub other_error: u64,
    /// Dropped: the length in the descriptor is more than we accept.
    pub too_long: u64,
    /// Dropped: the length in the descriptor is less than any frame has.
    pub too_short: u64,
    /// Dropped: the frame was spread over several buffers.
    pub split: u64,
    /// Polls at which the chip said it had lost frames because no buffer was
    /// free or its own memory was full. Not a number of frames: the chip does
    /// not say how many.
    pub overruns: u64,
    /// Times sending was refused because the ring or the share was used up.
    pub busy: u64,
    /// Seconds in which the link was up, frames were waiting, and the chip
    /// took none.
    pub stalls: u64,
    pub link_changes: u64,
    /// Link reports that named no speed or several. Treated as "down".
    pub odd_link: u64,
}

impl Counters {
    /// Received frames that the driver dropped.
    pub const fn dropped(&self) -> u64 {
        self.bad_checksum
            + self.bad_length
            + self.other_error
            + self.too_long
            + self.too_short
            + self.split
    }
}

/// A snapshot for the boot log and the live panel. `Display` gives the
/// status line. It holds no full address.
#[derive(Debug, Clone, Copy)]
pub struct Status {
    pub chip: Option<&'static str>,
    pub variant: Option<u8>,
    pub step: Step,
    pub failure: Option<Error>,
    pub link: Link,
    pub patch: Option<u16>,
    /// The transmitter is off for good.
    pub receive_only: bool,
    /// Waits during start-up that ended without the chip being ready.
    pub waits_given_up: u8,
    pub mac: Option<MacAddress>,
    pub counters: Counters,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.chip.unwrap_or("network chip not identified"))?;
        if let Some(variant) = self.variant {
            let method = super::version::realtek_method(variant);
            write!(f, " (variant {variant:#04x}, Realtek method {method})")?;
        }
        match (self.failure, self.step) {
            (Some(error), _) => write!(f, ", stopped: {error}")?,
            (None, Step::Running) => write!(f, ", {}", self.link)?,
            (None, step) => write!(f, ", starting: {step}")?,
        }
        if self.receive_only {
            f.write_str(", receive only")?;
        }
        if self.waits_given_up > 0 {
            write!(f, ", {} start-up waits given up", self.waits_given_up)?;
        }
        let c = &self.counters;
        write!(
            f,
            ", sent {}, received {}, dropped {} (checksum {}, length {}, other {}, \
             too long {}, too short {}, split {}), overruns {}, busy {}, stalls {}, \
             link changes {}, odd link reports {}",
            c.sent,
            c.received,
            c.dropped(),
            c.bad_checksum,
            c.bad_length,
            c.other_error,
            c.too_long,
            c.too_short,
            c.split,
            c.overruns,
            c.busy,
            c.stalls,
            c.link_changes,
            c.odd_link,
        )?;
        // That a PHY without a patch reports zero is not confirmed by any
        // source, so the word is always shown.
        match self.patch {
            Some(0) => f.write_str(", no PHY patch (word 0x0000)")?,
            Some(word) => write!(f, ", PHY patch present (word {word:#06x})")?,
            None => {}
        }
        match self.mac {
            Some(mac) => write!(f, ", MAC {mac}"),
            None => Ok(()),
        }
    }
}
