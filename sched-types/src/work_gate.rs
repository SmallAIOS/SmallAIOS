// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whether the kernel may do inference work.
//!
//! Open by default. A board that must cool itself closes it until it can,
//! closes it when it gets too hot, and closes it for good before it
//! switches itself off.
//!
//! Whoever runs inference holds a [`Work`]:
//!
//! - [`begin`] starts something new. It fails while the gate is closed.
//! - [`Work::boundary`] is called before every operator. It fails once work
//!   was told to stop, and keeps failing for that piece of work even after
//!   the gate opens again: stopped work is reported as failed and does not
//!   resume by itself.
//!
//! Both first run the monitor set with [`set_monitor`], so the temperature
//! is also watched while inference keeps the idle loop from running.

use core::fmt;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering::SeqCst};

/// Why no work is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    /// UEFI has not been left and still runs the machine.
    FirmwareInCharge = 1,
    /// The board is starting, or cannot start, its cooling.
    NotCooled = 2,
    /// The chip is, or recently was, too hot.
    TooHot = 3,
    /// Nobody knows how hot the chip is.
    TemperatureUnknown = 4,
    /// The fan is known not to turn.
    FanStopped = 5,
    /// The board is about to switch off. Nothing opens the gate again.
    PoweringOff = 6,
}

impl Reason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::FirmwareInCharge => "firmware-in-charge",
            Self::NotCooled => "not-cooled",
            Self::TooHot => "too-hot",
            Self::TemperatureUnknown => "temperature-unknown",
            Self::FanStopped => "fan-stopped",
            Self::PoweringOff => "powering-off",
        }
    }

    const fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits {
            0 => return None,
            1 => Self::FirmwareInCharge,
            2 => Self::NotCooled,
            3 => Self::TooHot,
            4 => Self::TemperatureUnknown,
            5 => Self::FanStopped,
            _ => Self::PoweringOff,
        })
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FirmwareInCharge => "the firmware still runs the machine",
            Self::NotCooled => "the board is not cooled yet",
            Self::TooHot => "the chip is too hot",
            Self::TemperatureUnknown => "the chip's temperature is not known",
            Self::FanStopped => "the fan does not turn",
            Self::PoweringOff => "the board is switching off",
        })
    }
}

// All of the gate is one word, so that no reader sees half a change:
// bits 0-3 why it is closed (0: open), bit 4 whether running work must end,
// bits 8-11 why work was last told to end, bits 16-31 how often it was.
const REASON: u32 = 0xF;
const STOPPING: u32 = 1 << 4;
const STOP_REASON_SHIFT: u32 = 8;
const STOPS_SHIFT: u32 = 16;

struct Gate {
    word: AtomicU32,
    /// Pieces of work in progress.
    working: AtomicU32,
}

impl Gate {
    const fn new() -> Self {
        Self {
            word: AtomicU32::new(0),
            working: AtomicU32::new(0),
        }
    }

    fn close(&self, reason: Reason, stop: bool) {
        let _ = self.word.fetch_update(SeqCst, SeqCst, |word| {
            if word & REASON == Reason::PoweringOff as u32 {
                return None;
            }
            let mut next = word & !REASON | reason as u32;
            if (stop || reason == Reason::PoweringOff) && word & STOPPING == 0 {
                let stops = (word >> STOPS_SHIFT).wrapping_add(1);
                next = stops << STOPS_SHIFT
                    | (reason as u32) << STOP_REASON_SHIFT
                    | STOPPING
                    | reason as u32;
            }
            Some(next)
        });
    }

    fn allow(&self) {
        let _ = self.word.fetch_update(SeqCst, SeqCst, |word| {
            (word & REASON != Reason::PoweringOff as u32).then_some(word & !(REASON | STOPPING))
        });
    }

    fn refused(&self) -> Option<Reason> {
        Reason::from_bits(self.word.load(SeqCst) & REASON)
    }

    /// Why running work must end, if it must.
    fn stopping(&self) -> Option<Reason> {
        let word = self.word.load(SeqCst);
        (word & STOPPING != 0)
            .then(|| Reason::from_bits(word & REASON))
            .flatten()
    }

    fn enter(&self, new: bool) -> Result<Work<'_>, Reason> {
        let closed = |word: u32| {
            let mask = if new { REASON } else { STOPPING };
            Reason::from_bits(word & REASON).filter(|_| word & mask != 0)
        };
        // Asked before counting, so that work which is turned away never
        // counts, not even for a moment. The timer interrupt would take it
        // for work that does not stop, and switch the board off.
        if let Some(reason) = closed(self.word.load(SeqCst)) {
            return Err(reason);
        }
        self.working.fetch_add(1, SeqCst);
        // Asked again after counting: whoever closes the gate from now on
        // sees this work.
        let word = self.word.load(SeqCst);
        let work = Work {
            gate: self,
            stops: word >> STOPS_SHIFT,
        };
        match closed(word) {
            Some(reason) => Err(reason),
            None => Ok(work),
        }
    }
}

/// A piece of inference work in progress. Drop it when the work ends.
#[must_use = "the work counts as finished when this is dropped"]
pub struct Work<'a> {
    gate: &'a Gate,
    /// How often work had been told to stop when this began.
    stops: u32,
}

impl Work<'_> {
    /// Call before every operator. On `Err`, give up and report the reason.
    pub fn boundary(&self) -> Result<(), Reason> {
        run_monitor();
        self.check()
    }

    fn check(&self) -> Result<(), Reason> {
        let word = self.gate.word.load(SeqCst);
        if word >> STOPS_SHIFT == self.stops {
            return Ok(());
        }
        Err(Reason::from_bits(word >> STOP_REASON_SHIFT & REASON).unwrap_or(Reason::PoweringOff))
    }
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        self.gate.working.fetch_sub(1, SeqCst);
    }
}

static GATE: Gate = Gate::new();
/// A `fn()`, or null.
static MONITOR: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Have this run at every operator boundary and before new work. It must
/// return quickly when it has nothing to do.
pub fn set_monitor(monitor: fn()) {
    MONITOR.store(monitor as *mut (), SeqCst);
}

#[allow(unsafe_code)] // The only place in this crate; see SAFETY.
fn run_monitor() {
    let monitor = MONITOR.load(SeqCst);
    if !monitor.is_null() {
        // SAFETY: only `set_monitor` stores here, and only a `fn()`.
        let monitor: fn() = unsafe { core::mem::transmute(monitor) };
        monitor();
    }
}

/// Start new work, or say why not.
pub fn begin() -> Result<Work<'static>, Reason> {
    run_monitor();
    GATE.enter(true)
}

/// Take part in work that somebody else began: the next step of a text, a
/// graph inside a graph. Fails only if running work must end.
pub fn join() -> Result<Work<'static>, Reason> {
    GATE.enter(false)
}

/// Accept no new work from now on. Work in progress may finish.
pub fn refuse(reason: Reason) {
    GATE.close(reason, reason == Reason::PoweringOff);
}

/// Accept no new work, and end work in progress at its next boundary.
pub fn stop(reason: Reason) {
    GATE.close(reason, true);
}

/// Accept new work, unless the board is powering off.
pub fn allow() {
    GATE.allow();
}

/// Why new work is refused, or `None` if it is accepted.
pub fn refused() -> Option<Reason> {
    GATE.refused()
}

/// Why work in progress must end, or `None` if it may go on.
pub fn stopping() -> Option<Reason> {
    GATE.stopping()
}

/// Whether any work is in progress.
pub fn is_working() -> bool {
    GATE.working.load(SeqCst) != 0
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn opens_and_closes_but_not_after_power_off() {
        let gate = Gate::new();
        assert_eq!(gate.refused(), None);
        gate.close(Reason::NotCooled, false);
        assert_eq!(gate.refused(), Some(Reason::NotCooled));
        gate.allow();
        assert_eq!(gate.refused(), None);
        gate.close(Reason::PoweringOff, false);
        gate.close(Reason::NotCooled, false);
        gate.allow();
        assert_eq!(gate.refused(), Some(Reason::PoweringOff));
        assert_eq!(gate.stopping(), Some(Reason::PoweringOff));
    }

    #[test]
    fn refusing_lets_running_work_finish() {
        let gate = Gate::new();
        let work = gate.enter(true).unwrap();
        gate.close(Reason::TooHot, false);
        assert_eq!(work.check(), Ok(()));
        assert!(gate.enter(false).is_ok());
        assert_eq!(gate.enter(true).err(), Some(Reason::TooHot));
        assert_eq!(gate.stopping(), None);
    }

    #[test]
    fn stopped_work_stays_stopped_when_the_gate_opens() {
        let gate = Gate::new();
        let work = gate.enter(true).unwrap();
        gate.close(Reason::TooHot, true);
        assert_eq!(work.check(), Err(Reason::TooHot));
        assert_eq!(gate.enter(false).err(), Some(Reason::TooHot));
        // A later, different reason does not rewrite why this work ended.
        gate.close(Reason::TemperatureUnknown, true);
        assert_eq!(gate.refused(), Some(Reason::TemperatureUnknown));
        assert_eq!(work.check(), Err(Reason::TooHot));
        gate.allow();
        assert_eq!(work.check(), Err(Reason::TooHot));
        let fresh = gate.enter(true).unwrap();
        assert_eq!(fresh.check(), Ok(()));
    }

    #[test]
    fn stopping_is_not_undone_by_refusing() {
        let gate = Gate::new();
        gate.close(Reason::TooHot, true);
        gate.close(Reason::TooHot, false);
        assert_eq!(gate.stopping(), Some(Reason::TooHot));
    }

    #[test]
    fn counts_work_in_progress() {
        let gate = Gate::new();
        let working = || gate.working.load(SeqCst);
        let work = gate.enter(true).unwrap();
        let inner = gate.enter(false).unwrap();
        assert_eq!(working(), 2);
        drop(inner);
        drop(work);
        assert_eq!(working(), 0);
        gate.close(Reason::TooHot, true);
        assert!(gate.enter(true).is_err());
        assert!(gate.enter(false).is_err());
        assert_eq!(working(), 0);
    }

    /// The interrupt that looks for work which does not stop may come at any
    /// moment, so asking in vain must not look like working.
    #[test]
    fn work_turned_away_never_counts() {
        let gate = Gate::new();
        gate.close(Reason::TooHot, true);
        let done = core::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..200_000 {
                    assert!(gate.enter(true).is_err());
                    assert!(gate.enter(false).is_err());
                }
                done.store(true, SeqCst);
            });
            while !done.load(SeqCst) {
                assert_eq!(gate.working.load(SeqCst), 0);
            }
        });
    }

    #[test]
    fn the_stop_count_wraps() {
        let gate = Gate::new();
        gate.word.store(0xFFFF << STOPS_SHIFT, SeqCst);
        let work = gate.enter(true).unwrap();
        gate.close(Reason::FanStopped, true);
        assert_eq!(work.check(), Err(Reason::FanStopped));
        assert_eq!(gate.refused(), Some(Reason::FanStopped));
    }

    #[test]
    fn every_reason_survives_the_word() {
        for bits in 1..=6 {
            assert_eq!(Reason::from_bits(bits).unwrap() as u32, bits);
        }
    }
}
