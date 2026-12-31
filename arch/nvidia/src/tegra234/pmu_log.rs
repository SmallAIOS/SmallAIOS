// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The log of the PMU's program. **The program stops when nobody reads it**:
//! before its first message it has written more than a quarter of the ring, and
//! waits until that was taken.
//!
//! The ring is at the end of the PMU's data memory. A line ends with a zero
//! byte. So this copies what is there and acknowledges it at once, and the
//! lines wait here until there is time for one on serial, which takes about
//! 27 ms.

use core::fmt::{self, Write};

use super::access::{answered, Registers, Window};
use super::prepare::any_flag;
use super::regs::{self, Register};
use super::steps::Failure;

/// Longest line on serial, and how many there may be. The rest is counted.
const LINE: usize = 120;
const LINES: u32 = 64;
/// How long text without an end may stay in the ring.
const PATIENCE_US: u64 = 100_000;

pub(super) struct Log {
    /// Text that was taken and not printed. A zero ends each line.
    waiting: [u8; 4096],
    used: usize,
    /// Bytes and lines that nobody will see.
    lost: usize,
    more: u32,
    printed: u32,
    /// Where the ring is in the PMU's data memory, and its bytes.
    ring: Option<(u32, u32)>,
    /// Up to where we have read.
    read: u32,
    /// Where the program wrote last, and how long it has been so.
    written: u32,
    quiet_us: u64,
}

/// A register that must have kept what we wrote. While the PMU closes itself it
/// has not, and this gives an error answer.
pub(super) fn set<R: Registers>(
    window: &mut Window<R>,
    register: Register,
    value: u32,
) -> Result<(), Failure> {
    window.write_quietly(register, value)?;
    window.must_read(register, u32::MAX, value)
}

impl Log {
    pub const fn new() -> Self {
        Self {
            waiting: [0; 4096],
            used: 0,
            lost: 0,
            more: 0,
            printed: 0,
            ring: None,
            read: 0,
            written: 0,
            quiet_us: 0,
        }
    }

    pub const fn is_found(&self) -> bool {
        self.ring.is_some()
    }

    fn push(&mut self, byte: u8) {
        match self.waiting.get_mut(self.used) {
            Some(place) => {
                *place = byte;
                self.used += 1;
            }
            None => self.lost += 1,
        }
    }

    /// Find the ring. The program may not have made it yet.
    fn find<R: Registers>(&mut self, window: &mut Window<R>) -> Result<(), Failure> {
        let sizes = window.read_quietly(regs::PMU_SIZES)?;
        let bytes =
            (sizes >> regs::CORE_DATA_SIZE_SHIFT & regs::CORE_SIZE_MASK) * regs::CORE_SIZE_UNIT;
        let about = bytes.saturating_sub(regs::LOG_ABOUT_BYTES);
        window.write_quietly(regs::PMU_DATA_PLACE, about | regs::DATA_READ_ON)?;
        let mut words = [0; 4];
        for word in &mut words {
            *word = window.read_quietly(regs::PMU_DATA)?;
        }
        let [_, _, size, magic] = words;
        if magic != regs::LOG_MAGIC {
            return Ok(());
        }
        if size == 0 || size >= regs::LOG_BELOW || !size.is_multiple_of(4) || size > about {
            return Err(Failure::PmuLog("its size", size));
        }
        self.read = window.read_quietly(regs::PMU_LOG_READ)?;
        if self.read >= size {
            return Err(Failure::PmuLog("where we begin", self.read));
        }
        self.ring = Some((about - size, size));
        Ok(())
    }

    /// Take what is new, only while the PMU is open. `passed` are the
    /// microseconds since the last call. Without `acknowledge` all is taken,
    /// also a line that has not ended, and the program does not hear of it.
    pub fn collect<R: Registers>(
        &mut self,
        window: &mut Window<R>,
        passed: u64,
        acknowledge: bool,
    ) -> Result<(), Failure> {
        if self.ring.is_none() {
            self.find(window)?;
        }
        let Some((start, size)) = self.ring else {
            return Ok(());
        };
        let written = window.read_quietly(regs::PMU_LOG_WRITTEN)?;
        if written >= size {
            return Err(Failure::PmuLog("where it writes", written));
        }
        self.quiet_us = if written == self.written {
            self.quiet_us.saturating_add(passed)
        } else {
            0
        };
        self.written = written;
        let new = (written + size - self.read) % size;
        if new == 0 {
            return Ok(());
        }

        // Until all of it was read well, nothing of it counts.
        let before = (self.used, self.lost);
        // Behind the last zero: what we have then, and up to where that is.
        let mut ended = None;
        let mut suspicious = false;
        let mut word = 0;
        for number in 0..new {
            let at = (self.read + number) % size;
            if number == 0 || at == 0 {
                let place = start + at / 4 * 4;
                window.write_quietly(regs::PMU_DATA_PLACE, place | regs::DATA_READ_ON)?;
            }
            if number == 0 || at.is_multiple_of(4) {
                word = window.read_unjudged(regs::PMU_DATA)?;
                suspicious |= answered(regs::PMU_DATA, word).is_err();
            }
            let byte = word.to_le_bytes()[at as usize % 4];
            self.push(byte);
            if byte == 0 {
                ended = Some((self.used, self.lost, (at + 1) % size));
            }
        }
        // Text may look like an error answer. The flags tell which it was.
        if suspicious && any_flag(window)? {
            (self.used, self.lost) = before;
            return Err(Failure::NoAnswer(regs::PMU_DATA, word));
        }
        let all = (self.used, self.lost, written);
        let hurry = new > size / 2 || self.quiet_us >= PATIENCE_US;
        let taken = if hurry || !acknowledge {
            Some(all)
        } else {
            ended
        };
        let (used, lost, up_to) = taken.unwrap_or((before.0, before.1, self.read));
        (self.used, self.lost) = (used, lost);
        if acknowledge && up_to != self.read {
            if let Err(why) = set(window, regs::PMU_LOG_READ, up_to) {
                // The program did not hear of it, so it comes once more.
                (self.used, self.lost) = before;
                return Err(why);
            }
        }
        self.read = up_to;
        Ok(())
    }

    /// Print the next line that has ended, or without an end if `all` is
    /// wanted. Returns whether there was one.
    pub fn say_one(&mut self, all: bool, say: impl FnOnce(fmt::Arguments<'_>)) -> bool {
        let waiting = &self.waiting[..self.used];
        let end = waiting.iter().position(|byte| *byte == 0);
        let (text, length) = match end {
            Some(end) if end <= LINE => (end, end + 1),
            _ if self.used >= LINE => (LINE, LINE),
            _ if all && self.used > 0 => (self.used, self.used),
            _ => return false,
        };
        if text == 0 {
            // Nothing to see.
        } else if self.printed < LINES {
            say(format_args!("{}", Text(waiting[..text].trim_ascii_end())));
            self.printed += 1;
        } else {
            self.more += 1;
        }
        self.waiting.copy_within(length..self.used, 0);
        self.used -= length;
        true
    }

    /// What nobody has seen: lines and bytes.
    pub const fn unseen(&self) -> (u32, usize) {
        (self.more, self.lost)
    }
}

/// Our own lines wait here, too. Each must end with a zero.
impl Write for Log {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        text.bytes().for_each(|byte| self.push(byte));
        Ok(())
    }
}

/// Text from outside: a dot for what is not a letter.
pub(super) struct Text<'a>(pub &'a [u8]);

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| {
            let shown = matches!(byte, b' '..=b'~');
            f.write_char(if shown { char::from(*byte) } else { '.' })
        })
    }
}
