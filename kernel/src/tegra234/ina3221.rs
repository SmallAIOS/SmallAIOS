// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The Orin NX module's own power sensor, an INA3221 (OpenSpec
//! `orin-llm-speed-v1`, stage T1, task 9.2). Reading only.
//!
//! Rules:
//! - No register of the sensor is written. There is no way to say so here:
//!   the bus ([`super::i2c`]) can only name a register and read it.
//! - The mask/enable register, 0x0F, is never read: reading it clears the
//!   sensor's alarm flags (TI's data sheet). It is no [`Register`], so it
//!   cannot be named.
//! - A look that fails is "unknown": `None`, never an old value.
//!
//! Facts from TI's data sheet and from the register names in Linux v6.12
//! `drivers/hwmon/ina3221.c`; rows in `sources.md` of `orin-ga10b-compute-v1`.

use super::power::Power;

crate::sourced! {
    /// The sensor's address on the bus.
    INA_ADDRESS: u32 = 0x40;
    /// How the sensor starts: all three channels, measured without pause.
    INA_CONFIGURATION_AT_START: u32 = 0x7127;
    /// How a limit register starts: full scale, which never alarms.
    INA_LIMIT_AT_START: u32 = 0x7ff8;
    /// The value sits above this many unused bits.
    INA_VALUE_SHIFT: u32 = 3;
    /// One step of a shunt voltage in microvolts, and of a bus voltage in
    /// millivolts.
    INA_SHUNT_MICROVOLTS: u32 = 40;
    INA_BUS_MILLIVOLTS: u32 = 8;
    /// Each channel's shunt on the Orin NX module, in milliohms.
    INA_SHUNT_MILLIOHMS: u32 = 5;
    /// The register that is never read.
    INA_MASK_ENABLE_NEVER_READ: u32 = 0x0f;
}

/// Every register this kernel can name. Its number is the register's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Register {
    Configuration = 0,
    /// Channel 1 is `VDD_IN`, the whole module.
    Shunt1 = 1,
    Bus1 = 2,
    /// Channel 2 is `VDD_CPU_GPU_CV`.
    Shunt2 = 3,
    Bus2 = 4,
    /// Channel 3 is `VDD_SOC`.
    Shunt3 = 5,
    Bus3 = 6,
    /// Channel 1's two alarm limits.
    Critical1 = 7,
    Warning1 = 8,
}

impl Register {
    pub const ALL: [Self; 9] = [
        Self::Configuration,
        Self::Shunt1,
        Self::Bus1,
        Self::Shunt2,
        Self::Bus2,
        Self::Shunt3,
        Self::Bus3,
        Self::Critical1,
        Self::Warning1,
    ];

    /// The byte that names it on the bus.
    pub const fn pointer(self) -> u8 {
        self as u8
    }
}

/// Whoever can read one of these registers: the bus, or a stand-in.
pub trait Reads {
    type Error: Copy;
    fn read(&mut self, register: Register) -> Result<u16, Self::Error>;
}

/// A register's signed value, without its unused bits.
const fn value(raw: u16) -> i32 {
    (raw as i16 >> INA_VALUE_SHIFT) as i32
}

/// A bus voltage in millivolts. None below zero, which no input has.
pub const fn millivolts(raw: u16) -> Option<u32> {
    let steps = value(raw);
    if steps < 0 {
        return None;
    }
    Some(steps as u32 * INA_BUS_MILLIVOLTS)
}

/// The current through a channel's shunt in milliamperes. None below zero:
/// nothing flows out of the module.
pub const fn milliamps(raw: u16) -> Option<u32> {
    let steps = value(raw);
    if steps < 0 {
        return None;
    }
    Some(steps as u32 * INA_SHUNT_MICROVOLTS / INA_SHUNT_MILLIOHMS)
}

/// One channel, by its two registers.
pub fn channel<R: Reads>(bus: &mut R, shunt: Register, voltage: Register) -> Option<Power> {
    let shunt = bus.read(shunt).ok()?;
    let voltage = bus.read(voltage).ok()?;
    Some(Power {
        millivolts: millivolts(voltage)?,
        milliamps: milliamps(shunt)?,
    })
}

/// One look at the module's input. None if either read failed.
pub fn look<R: Reads>(bus: &mut R) -> Option<Power> {
    channel(bus, Register::Shunt1, Register::Bus1)
}

/// What is read once, when the sensor is first reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub configuration: u16,
    pub critical: u16,
    pub warning: u16,
}

impl Settings {
    /// Whether an alarm limit is set in the sensor for the module's input.
    pub const fn has_a_limit(&self) -> bool {
        self.critical != INA_LIMIT_AT_START as u16 || self.warning != INA_LIMIT_AT_START as u16
    }

    /// Whether the sensor measures as it does from its start.
    pub const fn is_as_started(&self) -> bool {
        self.configuration == INA_CONFIGURATION_AT_START as u16
    }
}

/// The configuration and channel 1's two limits.
pub fn settings<R: Reads>(bus: &mut R) -> Result<Settings, R::Error> {
    Ok(Settings {
        configuration: bus.read(Register::Configuration)?,
        critical: bus.read(Register::Critical1)?,
        warning: bus.read(Register::Warning1)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_register_that_can_be_named_is_the_one_that_clears_the_flags() {
        let pointers: alloc::vec::Vec<u8> = Register::ALL.iter().map(|r| r.pointer()).collect();
        assert_eq!(pointers, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(!pointers.contains(&(INA_MASK_ENABLE_NEVER_READ as u8)));
    }

    #[test]
    fn values_are_scaled_as_the_data_sheet_says() {
        // 5.064 V is 633 steps of 8 mV; 1.016 A through 5 milliohms is 5080
        // microvolts, 127 steps of 40. Both sit three bits up.
        assert_eq!(millivolts(633 << 3), Some(5_064));
        assert_eq!(milliamps(127 << 3), Some(1_016));
        // The unused bits do not count.
        assert_eq!(millivolts(633 << 3 | 7), Some(5_064));
        // Full scale, and below zero.
        assert_eq!(millivolts(0x7FF8), Some(32_760));
        assert_eq!(milliamps(0x7FF8), Some(32_760));
        assert_eq!(milliamps(0xFFF8), None);
        assert_eq!(millivolts(0x8000), None);
        assert_eq!(milliamps(0), Some(0));
    }

    #[test]
    fn settings_tell_whether_a_limit_is_set() {
        let started = Settings {
            configuration: 0x7127,
            critical: 0x7FF8,
            warning: 0x7FF8,
        };
        assert!(started.is_as_started() && !started.has_a_limit());
        let limited = Settings {
            warning: 0x1F40,
            ..started
        };
        assert!(limited.has_a_limit());
    }
}
