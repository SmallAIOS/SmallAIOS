// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whether the kernel may accept inference work.
//!
//! Open by default. A board that must cool itself closes it until it can,
//! and closes it for good before it switches itself off. Whatever accepts
//! work must ask [`refused`] first; the scheduler does so from task 4.4 of
//! OpenSpec `orin-thermal-fan-v1`.

use core::sync::atomic::{AtomicU8, Ordering};

/// Why no work is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    /// UEFI has not been left and still runs the machine.
    FirmwareInCharge = 1,
    /// The board is starting, or cannot start, its cooling.
    NotCooled = 2,
    /// The board is about to switch off. Nothing opens the gate again.
    PoweringOff = 3,
}

impl Reason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::FirmwareInCharge => "firmware-in-charge",
            Self::NotCooled => "not-cooled",
            Self::PoweringOff => "powering-off",
        }
    }
}

struct Gate(AtomicU8);

impl Gate {
    fn refuse(&self, reason: Reason) {
        // Atomic, so that closing for good cannot be undone by a race.
        self.0.fetch_max(reason as u8, Ordering::SeqCst);
    }

    fn allow(&self) {
        let _ = self
            .0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                (now != Reason::PoweringOff as u8).then_some(0)
            });
    }

    fn refused(&self) -> Option<Reason> {
        match self.0.load(Ordering::SeqCst) {
            0 => None,
            1 => Some(Reason::FirmwareInCharge),
            2 => Some(Reason::NotCooled),
            _ => Some(Reason::PoweringOff),
        }
    }
}

static GATE: Gate = Gate(AtomicU8::new(0));

/// Accept no work from now on.
pub fn refuse(reason: Reason) {
    GATE.refuse(reason);
}

/// Accept work, unless the board is powering off.
pub fn allow() {
    GATE.allow();
}

/// Why work is refused, or `None` if it is accepted.
pub fn refused() -> Option<Reason> {
    GATE.refused()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_closes_but_not_after_power_off() {
        let gate = Gate(AtomicU8::new(0));
        assert_eq!(gate.refused(), None);
        gate.refuse(Reason::NotCooled);
        assert_eq!(gate.refused(), Some(Reason::NotCooled));
        gate.allow();
        assert_eq!(gate.refused(), None);
        gate.refuse(Reason::PoweringOff);
        gate.refuse(Reason::NotCooled);
        gate.allow();
        assert_eq!(gate.refused(), Some(Reason::PoweringOff));
    }
}
