// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The only way to the GPU's registers.
//!
//! [`Powered`] exists only after the power controller granted power and the
//! system clock. [`Window::identify`] takes it, reads the identity, and gives
//! a [`Window`] only for the chip this driver knows. A [`Window`] accesses
//! only the registers on the list it was made with, and puts a line on serial
//! before every access: if the chip stops, the last line names the register.
//!
//! From step 3 on there are too many accesses for that. The `quietly` ones
//! print nothing: before a group of them the step calls [`Going::next`], with
//! a line that names the whole group.

use super::netlist::RegisterList;
use super::region::Piece;
use super::regs::{self, Register, Use};
use super::steps::{Board, Failure, Going};

/// The 32-bit registers, by offset. Touching them without power and clock
/// stops the whole chip.
pub trait Registers {
    fn read(&mut self, offset: u32) -> u32;
    fn write(&mut self, offset: u32, value: u32);
}

/// Proof that power and the system clock were granted in this boot.
pub struct Powered(());

impl Powered {
    /// Only for `steps::power_up`, after both were granted.
    pub(super) const fn granted() -> Self {
        Self(())
    }
}

/// The registers of an identified, powered GPU.
pub struct Window<R> {
    registers: R,
    list: &'static [Register],
    /// Whether it writes register lists, too.
    lists: bool,
}

/// All ones and the GPU's error answers are not values.
pub(super) fn answered(register: Register, value: u32) -> Result<u32, Failure> {
    if value == u32::MAX || matches!(value >> 16, regs::NO_REGISTER | regs::NO_ANSWER) {
        return Err(Failure::NoAnswer(register, value));
    }
    Ok(value)
}

/// How a register takes the address of a page. `None` if it takes none, or
/// not one so high.
fn page_value(form: Use, address: u64) -> Option<u32> {
    let value = match form {
        Use::FlushPage => address >> regs::FLUSH_PAGE_SHIFT,
        Use::DebugPage => {
            address >> regs::DEBUG_PAGE_SHIFT << regs::DEBUG_PAGE_FIELD
                | u64::from(regs::DEBUG_PAGE_IN_MEMORY)
        }
        Use::Read | Use::Write | Use::Both => return None,
    };
    u32::try_from(value).ok()
}

impl<R: Registers> Window<R> {
    /// Read the identity, the first register access of all.
    pub(super) fn identify<B: Board<Registers = R>>(
        _: Powered,
        registers: R,
        list: &'static [Register],
        going: &mut Going<'_, B>,
    ) -> Result<(Self, u32), Failure> {
        let mut window = Self {
            registers,
            list,
            lists: false,
        };
        let value = window.read(regs::IDENTITY, going)?;
        if value >> regs::CHIP_SHIFT & regs::CHIP_MASK != regs::CHIP_GA10B {
            return Err(Failure::WrongChip(value));
        }
        Ok((window, value))
    }

    /// The same window with what step 3 may touch, and nothing of step 2's.
    pub(super) fn for_step_3(self) -> Self {
        Self {
            registers: self.registers,
            list: regs::STEP_3,
            lists: true,
        }
    }

    fn look_up(&self, register: Register, permitted: bool) -> Result<(), Failure> {
        if !permitted || !self.list.iter().any(|known| known.covers(&register)) {
            return Err(Failure::NotListed(register));
        }
        Ok(())
    }

    /// Everything that must hold before an access, and the line about it.
    fn prepare<B: Board<Registers = R>>(
        &self,
        register: Register,
        permitted: bool,
        what: &str,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        self.look_up(register, permitted)?;
        // May print a heartbeat, so it comes before our line.
        going.check()?;
        going.board.announce(format_args!(
            "{what} {:#08x}, {}: {}",
            register.offset(),
            register.unit().name(),
            register.name()
        ));
        Ok(())
    }

    pub(super) fn read<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        self.prepare(register, register.may_read(), "read", going)?;
        answered(register, self.registers.read(register.offset()))
    }

    pub(super) fn write<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        value: u32,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        self.prepare(register, register.may_write(), "write", going)?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// Read a register until it is zero, at most `rounds` times with
    /// `microseconds` after each. Returns the last value. Nothing else runs
    /// meanwhile, so the whole wait must stay below 100 ms.
    pub(super) fn wait_for_zero<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        self.prepare(register, register.may_read(), "wait for 0 in", going)?;
        self.poll(register, u32::MAX, 0, rounds, microseconds, going)
    }

    /// Read a register until the bits of `mask` are `wanted`, at most `rounds`
    /// times with `microseconds` after each. Returns the last value.
    fn poll<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        mask: u32,
        wanted: u32,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        let mut last = 0;
        for _ in 0..rounds {
            last = self.read_quietly(register)?;
            if last & mask == wanted {
                break;
            }
            going.pause(microseconds);
        }
        Ok(last)
    }

    /// The same, and never getting there is a failure. Returns the last value.
    pub(super) fn wait_quietly<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        (mask, wanted): (u32, u32),
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        let last = self.poll(register, mask, wanted, rounds, microseconds, going)?;
        if last & mask != wanted {
            return Err(Failure::Timeout {
                register,
                mask,
                wanted,
                last,
            });
        }
        Ok(last)
    }

    /// Read a register until it answers at all. Returns its value.
    pub(super) fn wait_for_answer<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        for _ in 1..rounds {
            if let Ok(value) = answered(register, self.read_unjudged(register)?) {
                return Ok(value);
            }
            going.pause(microseconds);
        }
        self.read_quietly(register)
    }

    pub(super) fn read_quietly(&mut self, register: Register) -> Result<u32, Failure> {
        answered(register, self.read_unjudged(register)?)
    }

    /// For a register whose value means nothing, or may look like an error.
    pub(super) fn read_unjudged(&mut self, register: Register) -> Result<u32, Failure> {
        self.look_up(register, register.may_read())?;
        Ok(self.registers.read(register.offset()))
    }

    pub(super) fn write_quietly(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        self.look_up(register, register.may_write())?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// Give the GPU a page of its memory, and see that it took the right
    /// address. Returns what was written. There is no other way to write an
    /// address, so the GPU gets none that is not in its region.
    pub(super) fn give_page(&mut self, register: Register, page: &Piece) -> Result<u32, Failure> {
        // The region lies far too low for this to fail.
        let value =
            page_value(register.allowed(), page.address()).ok_or(Failure::NotListed(register))?;
        self.look_up(register, true)?;
        self.registers.write(register.offset(), value);
        self.must_read(register, u32::MAX, value)?;
        Ok(value)
    }

    /// A register that must have kept what was written to it.
    pub(super) fn must_read(
        &mut self,
        register: Register,
        mask: u32,
        wanted: u32,
    ) -> Result<(), Failure> {
        let read = self.read_quietly(register)?;
        if read & mask != wanted {
            return Err(Failure::NotKept {
                register,
                wanted,
                read,
            });
        }
        Ok(())
    }

    /// Do one write of a register list.
    pub(super) fn write_entry(
        &mut self,
        list: &RegisterList<'_>,
        entry: usize,
    ) -> Result<(), Failure> {
        // Looks at the address again.
        let (address, value) = list
            .get(entry)
            .filter(|_| self.lists)
            .ok_or(Failure::BadEntry(list.id(), entry))?;
        self.registers.write(address, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worked out by hand from NVIDIA's field definitions.
    #[test]
    fn a_page_is_written_in_the_registers_own_form() {
        for (address, flush, debug) in [
            (0x8020_0000, 0x0080_2000, 0x0080_2003),
            // The last page below 0x280000000.
            (0x2_7fff_f000, 0x027f_fff0, 0x027f_fff3),
            (0x1_2345_6000, 0x0123_4560, 0x0123_4563),
        ] {
            assert_eq!(page_value(Use::FlushPage, address), Some(flush));
            assert_eq!(page_value(Use::DebugPage, address), Some(debug));
        }
        assert_eq!(page_value(Use::FlushPage, 1 << 40), None);
        assert_eq!(page_value(Use::DebugPage, 1 << 40), None);
        for form in [Use::Read, Use::Write, Use::Both] {
            assert_eq!(page_value(form, 0x8020_0000), None);
        }
    }
}
