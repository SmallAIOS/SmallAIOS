// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The only way to the GPU's registers.
//!
//! [`Powered`] exists only after the power controller granted power and the
//! system clock. [`Window::identify`] takes it, reads the identity, and gives
//! a [`Window`] only for the chip this driver knows. A [`Window`] accesses
//! only the registers on the list it was made with, and puts a line on serial
//! before every access: if the chip stops, the last line names the register.

use super::regs::{self, Register};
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
}

/// "No such register" and all ones are not values.
fn answered(register: Register, value: u32) -> Result<u32, Failure> {
    if value == u32::MAX || value >> 16 == regs::NO_REGISTER {
        return Err(Failure::NoAnswer(register, value));
    }
    Ok(value)
}

impl<R: Registers> Window<R> {
    /// Read the identity, the first register access of all.
    pub(super) fn identify<B: Board<Registers = R>>(
        _: Powered,
        registers: R,
        list: &'static [Register],
        going: &mut Going<'_, B>,
    ) -> Result<(Self, u32), Failure> {
        let mut window = Self { registers, list };
        let value = window.read(regs::IDENTITY, going)?;
        if value >> regs::CHIP_SHIFT & regs::CHIP_MASK != regs::CHIP_GA10B {
            return Err(Failure::WrongChip(value));
        }
        Ok((window, value))
    }

    /// Everything that must hold before an access, and the line about it.
    fn prepare<B: Board<Registers = R>>(
        &self,
        register: Register,
        permitted: bool,
        what: &str,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        if !permitted || !self.list.contains(&register) {
            return Err(Failure::NotListed(register));
        }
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
        let mut last = 0;
        for _ in 0..rounds {
            last = answered(register, self.registers.read(register.offset()))?;
            if last == 0 {
                break;
            }
            going.pause(microseconds);
        }
        Ok(last)
    }
}
