// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! How steps 6 and 7 read and write registers when some of them may not answer.
//!
//! An error answer leaves an error flag, and there is one flag for everything.
//! So who gets such an answer and goes on must say which register it was, and
//! clear the flag. Otherwise the next look at the flags ends the step, and
//! nobody knows why. And before anything is asked that may leave a flag, the
//! flags of the writes before it are looked at, so that a refused write is not
//! taken for a silent register.

use super::access::answered;
use super::channel_run::{Kind, Step, ROUND_US};
use super::copy_report::Explained;
use super::prepare::{no_ring_fault, refused};
use super::regs::{self, Register};
use super::steps::{Board, Failure};

/// What a short wait has seen.
struct Seen {
    /// The last answer that was none of the error answers.
    good: Option<u32>,
    /// The last of all, and how many error answers there were.
    last: u32,
    errors: u32,
}

impl<B: Board, K: Kind> Step<'_, '_, B, K> {
    /// The flag that an error answer has left. A fault of the ring is more than
    /// that, and ends the step.
    pub(super) fn clear_flag(&mut self) -> Result<(), Failure> {
        no_ring_fault(refused(self.window, self.going, &[])?).map(drop)
    }

    /// This register gave an error answer, and is not asked again.
    pub fn silence(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        self.remember_silent(register);
        self.going.tell(format_args!(
            "NOTE: {} at {:#08x} does not answer, it reads {value:#010x}. Not asked again",
            register.name(),
            register.offset()
        ));
        self.clear_flag()
    }

    /// This register gave so many error answers before a good one.
    pub fn forgive(&mut self, register: Register, errors: u32) -> Result<(), Failure> {
        if errors == 0 {
            return Ok(());
        }
        self.going.tell(format_args!(
            "NOTE: {} at {:#08x} gave {errors} error answers before a good one",
            register.name(),
            register.offset()
        ));
        self.clear_flag()
    }

    /// Read a register that the step can do without. None if it gives an error
    /// answer: that is told, the error flag that it may leave is cleared, and it
    /// is not asked again.
    pub fn ask(&mut self, register: Register) -> Result<Option<u32>, Failure> {
        if self.is_silent(register) {
            return Ok(None);
        }
        let value = self.window.read_unjudged(register)?;
        if answered(register, value).is_ok() {
            return Ok(Some(value));
        }
        self.silence(register, value)?;
        Ok(None)
    }

    /// Look until the register says so, for 1 ms at most.
    fn look_for(
        &mut self,
        register: Register,
        done: impl Fn(u32) -> bool,
    ) -> Result<Seen, Failure> {
        let mut seen = Seen {
            good: None,
            last: 0,
            errors: 0,
        };
        for round in 0..=regs::STATUS_ROUNDS {
            if round > 0 {
                self.going.pause(ROUND_US);
            }
            seen.last = self.window.read_unjudged(register)?;
            match answered(register, seen.last) {
                Ok(value) => {
                    seen.good = Some(value);
                    if done(value) {
                        break;
                    }
                }
                Err(_) => seen.errors += 1,
            }
        }
        Ok(seen)
    }

    /// Read a register that the step can do without, for 1 ms if it must be. None
    /// if it gave only error answers: that is told, and it is not asked again.
    pub fn ask_patiently(&mut self, register: Register) -> Result<Option<u32>, Failure> {
        if self.is_silent(register) {
            return Ok(None);
        }
        let seen = self.look_for(register, |_| true)?;
        match seen.good {
            Some(_) => self.forgive(register, seen.errors)?,
            None => self.silence(register, seen.last)?,
        }
        Ok(seen.good)
    }

    /// Read a register that must answer, but may need another try.
    pub fn read(&mut self, register: Register) -> Result<u32, Failure> {
        let seen = self.look_for(register, |_| true)?;
        let Some(value) = seen.good else {
            return answered(register, seen.last);
        };
        self.forgive(register, seen.errors)?;
        Ok(value)
    }

    /// These bits must become so. The chip works some of them out itself from
    /// other registers, and may need a moment for that.
    pub fn becomes(&mut self, register: Register, mask: u32, wanted: u32) -> Result<(), Failure> {
        let seen = self.look_for(register, |value| value & mask == wanted)?;
        match seen.good {
            Some(value) if value & mask == wanted => self.forgive(register, seen.errors),
            Some(read) => Err(Failure::NotKept {
                register,
                wanted,
                read,
            }),
            None => answered(register, seen.last).map(drop),
        }
    }

    /// The same of a register that the step can do without: without an answer
    /// nothing is known, and the marks and the comparison decide.
    pub fn see(&mut self, register: Register, mask: u32, wanted: u32) -> Result<(), Failure> {
        if self.is_silent(register) {
            return Ok(());
        }
        match self.becomes(register, mask, wanted) {
            Err(Failure::NoAnswer(_, value)) => self.silence(register, value),
            other => other,
        }
    }

    /// Whether these bits have become so, only to be told: that a setting reads
    /// back proves nothing about what the engine does with it, and nobody has
    /// shown for these that they do.
    pub fn notice(&mut self, register: Register, mask: u32, wanted: u32) -> Result<(), Failure> {
        if self.is_silent(register) {
            return Ok(());
        }
        let seen = self.look_for(register, |value| value & mask == wanted)?;
        let Some(read) = seen.good else {
            return self.silence(register, seen.last);
        };
        self.forgive(register, seen.errors)?;
        if read & mask != wanted {
            self.going.tell(format_args!(
                "NOTE: {} at {:#08x} reads {read:#x}, wanted {wanted:#x} in the bits {mask:#x}. \
                 Going on",
                register.name(),
                register.offset()
            ));
        }
        Ok(())
    }

    /// Write, and see that the write was not refused. Where the register does
    /// not even answer, that says nothing.
    pub fn put(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        self.window.write_quietly(register, value)?;
        self.was_put(register, value)
    }

    /// The same after a write that was made elsewhere.
    pub fn was_put(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        if !self.is_silent(register) {
            return self.pmu.settle(self.window, self.going);
        }
        self.going.tell(format_args!(
            "NOTE: {value:#x} written to {:#08x} all the same",
            register.offset()
        ));
        self.clear_flag()
    }

    /// Wait until a register says so, and look after the PMU between. An error
    /// answer means "not yet", and no bit of it is looked at. Returns the
    /// microseconds, and whether it came only after the limit.
    pub fn until(
        &mut self,
        register: Register,
        limit_ms: u64,
        done: impl Fn(u32) -> bool,
    ) -> Result<(u64, bool), Failure> {
        // From here on a flag is this register's.
        self.pmu.settle(self.window, self.going)?;
        let (mut last, mut errors) = (None, 0);
        let ended = self.wait(limit_ms, |step| {
            let value = step.window.read_unjudged(register)?;
            last = answered(register, value).ok();
            errors += u32::from(last.is_none());
            Ok(last.filter(|value| done(*value)))
        })?;
        if ended.found.is_none() {
            return Err(Failure::NeverThere(register, last, limit_ms));
        }
        self.forgive(register, errors)?;
        Ok((ended.took, ended.late))
    }

    /// Read registers that only tell more, and print them.
    pub fn tell(&mut self, registers: &[Register]) -> Result<(), Failure> {
        // Now a flag that comes is ours.
        self.pmu.settle(self.window, self.going)?;
        for register in registers {
            if let Some(value) = self.ask(*register)? {
                self.going
                    .tell(format_args!("{}", Explained(*register, value)));
            }
        }
        Ok(())
    }
}
