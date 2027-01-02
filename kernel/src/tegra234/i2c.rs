// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The I2C controller that the Orin NX module's power sensor hangs on, at
//! 0x0c240000 (OpenSpec `orin-llm-speed-v1`, stage T1, task 9.2).
//!
//! It can do one thing: name a register of the sensor and read its 16 bits.
//! A message that would write a register of the sensor (the register's number
//! followed by data) cannot be built here, and the register that clears the
//! alarm flags cannot be named: see [`super::ina3221`].
//!
//! Rules:
//! - Every wait has a limit, in counts of [`Registers::now`].
//! - No pin setting is written. [`pins_are_set`] only judges what was read.
//! - The controller's clock is not set to a rate: [`bus_hz`] says what the
//!   clock as found gives on the bus, and [`clock_is_usable`] whether that
//!   will do.
//! - The controller's interrupt line ([`I2C2_SPI`]) is switched off at the
//!   interrupt controller by the caller; its status is looked at instead.
//! - No message begins with a status bit of an older one, and after a message
//!   that went wrong the controller is reset before the next.
//!
//! Register numbers, bits and their order are facts from Linux v6.12
//! `drivers/i2c/busses/i2c-tegra.c` (GPL-2.0, read for facts only) for the
//! variant "nvidia,tegra194-i2c"; rows in `sources.md` of
//! `orin-ga10b-compute-v1`. No code is taken from it.

use super::ina3221::{Reads, Register, INA_ADDRESS};

crate::sourced! {
    /// Where the controller and the two pin settings of its bus are.
    I2C2_BASE: u64 = 0x0c24_0000;
    PIN_I2C2_SCL: u64 = 0x0c30_2030;
    PIN_I2C2_SDA: u64 = 0x0c30_2040;
    /// The controller's interrupt, counted among the shared ones. Never used.
    I2C2_SPI: u32 = 26;
    /// A pin setting: which function (two bits; 0 is this bus), output
    /// switched off, input switched on, and "a function, not a plain pin".
    PIN_FUNCTION_MASK: u32 = 0x3;
    PIN_TRISTATE_BIT: u32 = 4;
    PIN_INPUT_BIT: u32 = 6;
    PIN_FUNCTION_BIT: u32 = 10;
    /// The controller's registers.
    I2C_CNFG: u32 = 0x00;
    I2C_SL_CNFG: u32 = 0x20;
    I2C_SL_ADDR1: u32 = 0x2c;
    I2C_SL_ADDR2: u32 = 0x30;
    I2C_TX_FIFO: u32 = 0x50;
    I2C_RX_FIFO: u32 = 0x54;
    I2C_INT_MASK: u32 = 0x64;
    I2C_INT_STATUS: u32 = 0x68;
    I2C_CLK_DIVISOR: u32 = 0x6c;
    I2C_CONFIG_LOAD: u32 = 0x8c;
    I2C_TIMING_0: u32 = 0x94;
    I2C_TIMING_1: u32 = 0x98;
    I2C_MST_FIFO_CONTROL: u32 = 0xb4;
    I2C_MST_FIFO_STATUS: u32 = 0xb8;
    /// Configuration: packet mode, the newer state machine, a debounce count
    /// of 2, and more than one master allowed.
    I2C_CNFG_VALUE: u32 = 0x22c00;
    /// Never answer as a device: refuse, with the newer logic, at an address
    /// nobody uses.
    I2C_SL_CNFG_BITS: u32 = 0x6;
    I2C_SL_ADDR1_VALUE: u32 = 0xfc;
    /// Standard mode: divisor 0x4f, and 1 for high speed, which is not used.
    I2C_CLK_DIVISOR_VALUE: u32 = 0x4f0001;
    /// Standard mode: high for 7 and low for 8 periods; set-up and hold times.
    I2C_TIMING_0_VALUE: u32 = 0x708;
    I2C_TIMING_1_VALUE: u32 = 0x8080808;
    /// The controller's clock divided by this is the bus's rate:
    /// (8 + 7 + 2) x (0x4f + 1).
    I2C_CLOCK_PER_BIT: u32 = 1360;
    /// Empty both queues; the bits clear when it is done.
    I2C_FLUSH_BITS: u32 = 0x3;
    I2C_LOAD_BIT: u32 = 0x1;
    /// Status and mask: a packet is done, nobody answered, the bus was lost.
    I2C_INT_DONE: u32 = 0x80;
    I2C_INT_NO_ACK: u32 = 0x8;
    I2C_INT_LOST: u32 = 0x4;
    /// Written to the status: every bit that is set is cleared.
    I2C_INT_ALL: u32 = 0xffffffff;
    /// A packet's three head words: protocol I2C with packet number 1 and
    /// controller number 0xf, which is what Linux sends on this board (its
    /// number for a controller from the device tree is -1); then the length
    /// less one; then the address and these flags.
    I2C_HEAD_0: u32 = 0x1f010;
    I2C_HEAD_SIGNAL_END: u32 = 0x20000;
    I2C_HEAD_REPEAT_START: u32 = 0x10000;
    I2C_HEAD_READ: u32 = 0x80000;
    /// Words waiting in the receive queue: the lowest byte of its status.
    I2C_RX_WAITING_MASK: u32 = 0xff;
    /// The fastest bus this sensor is read at, in Hz. The sensor takes 400
    /// kHz, but the timings above are the standard mode's: the clock line is
    /// low for 8 of a bit's 17 periods, and the sensor needs 1.3 µs of it.
    /// That holds up to 361 kHz.
    I2C_FASTEST_HZ: u32 = 360_000;
}

/// What the bus needs from the hardware.
pub trait Registers {
    fn read(&mut self, offset: u32) -> u32;
    fn write(&mut self, offset: u32, value: u32);
    /// A counter that always runs.
    fn now(&mut self) -> u64;
    /// Put the controller's reset on and take it off again. False if that
    /// was not done.
    fn reset(&mut self) -> bool;
    /// Whether the CPU has a bus error pending: then what was read is not to
    /// be believed, and nothing more is touched.
    fn fault(&mut self) -> bool;
}

/// Why a register of the sensor could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The controller did not finish its set-up in time.
    NotSetUp,
    /// Nobody at the sensor's address answered.
    NoAnswer,
    /// Somebody else held the bus.
    Lost,
    /// The message did not end in time: the bus stays busy.
    Busy,
    /// The message ended and no data came.
    NoData,
    /// After a message that went wrong the controller could not be reset.
    NotReset,
    /// The CPU has a bus error pending.
    Fault,
}

impl Error {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::NotSetUp => "the controller did not take its set-up",
            Self::NoAnswer => "nobody answered at the sensor's address",
            Self::Lost => "the bus was lost to somebody else",
            Self::Busy => "the bus stays busy",
            Self::NoData => "the message ended without data",
            Self::NotReset => "the controller was not reset after a message that went wrong",
            Self::Fault => "a bus error (SError) is pending at the CPU",
        }
    }
}

/// Whether a pin of the bus is set as the bus needs it: its function chosen,
/// its output on, its input on. Judged only; never changed.
pub const fn pin_is_set(value: u32) -> bool {
    value & PIN_FUNCTION_MASK == 0
        && value >> PIN_FUNCTION_BIT & 1 == 1
        && value >> PIN_TRISTATE_BIT & 1 == 0
        && value >> PIN_INPUT_BIT & 1 == 1
}

/// Whether both pins are.
pub const fn pins_are_set(clock_pin: u32, data_pin: u32) -> bool {
    pin_is_set(clock_pin) && pin_is_set(data_pin)
}

/// The bus's rate in Hz with the controller's clock at this rate.
pub const fn bus_hz(clock_hz: u64) -> u64 {
    clock_hz / I2C_CLOCK_PER_BIT as u64
}

/// Whether the clock as found gives a bus the sensor can be read at.
pub const fn clock_is_usable(clock_hz: u64) -> bool {
    bus_hz(clock_hz) != 0 && bus_hz(clock_hz) <= I2C_FASTEST_HZ as u64
}

/// The bus, with the sensor as the only device this kernel talks to.
pub struct Bus<R> {
    registers: R,
    /// Longest wait for one thing, in counts of [`Registers::now`].
    limit: u64,
    /// Two bit times of the bus, in the same counts.
    two_bits: u64,
    ready: bool,
    /// A message failed and the recovery after it did too: the next read
    /// begins with the recovery.
    again: bool,
}

impl<R: Registers> Bus<R> {
    pub const fn new(registers: R, limit: u64, two_bits: u64) -> Self {
        Self {
            registers,
            limit,
            two_bits,
            ready: false,
            again: false,
        }
    }

    pub fn registers(&mut self) -> &mut R {
        &mut self.registers
    }

    /// Wait until `bits` of a register read zero.
    fn until_clear(&mut self, offset: u32, bits: u32) -> bool {
        let start = self.registers.now();
        loop {
            let late = self.registers.now().wrapping_sub(start) >= self.limit;
            if self.registers.read(offset) & bits == 0 {
                return true;
            }
            if late {
                return false;
            }
        }
    }

    fn flush(&mut self) -> bool {
        let control = self.registers.read(I2C_MST_FIFO_CONTROL);
        self.registers
            .write(I2C_MST_FIFO_CONTROL, control | I2C_FLUSH_BITS);
        self.until_clear(I2C_MST_FIFO_CONTROL, I2C_FLUSH_BITS)
    }

    /// Set the controller up for standard mode. Its clock must be running
    /// and its reset released.
    pub fn set_up(&mut self) -> Result<(), Error> {
        self.ready = false;
        let r = &mut self.registers;
        r.write(I2C_CNFG, I2C_CNFG_VALUE);
        r.write(I2C_INT_MASK, 0);
        r.write(I2C_CLK_DIVISOR, I2C_CLK_DIVISOR_VALUE);
        r.write(I2C_TIMING_0, I2C_TIMING_0_VALUE);
        r.write(I2C_TIMING_1, I2C_TIMING_1_VALUE);
        let device = r.read(I2C_SL_CNFG);
        r.write(I2C_SL_CNFG, device | I2C_SL_CNFG_BITS);
        r.write(I2C_SL_ADDR1, I2C_SL_ADDR1_VALUE);
        r.write(I2C_SL_ADDR2, 0);
        if !self.flush() {
            return Err(Error::NotSetUp);
        }
        self.registers.write(I2C_CONFIG_LOAD, I2C_LOAD_BIT);
        if !self.until_clear(I2C_CONFIG_LOAD, u32::MAX) {
            return Err(Error::NotSetUp);
        }
        if self.registers.fault() {
            return Err(Error::Fault);
        }
        self.ready = true;
        Ok(())
    }

    /// After a message that went wrong, as Linux does it (`i2c-tegra.c`,
    /// `tegra_i2c_error_recover`): the controller's reset, then the set-up.
    /// A message that is still under way cannot end later and be taken for
    /// the next one's end.
    fn recover(&mut self) -> Result<(), Error> {
        self.ready = false;
        self.again = true;
        // "No answer" is reported before the bus is given back: two bit
        // times for that, as Linux waits.
        let wait = self.two_bits.min(self.limit);
        let start = self.registers.now();
        while self.registers.now().wrapping_sub(start) < wait {
            core::hint::spin_loop();
        }
        if !self.registers.reset() {
            return Err(Error::NotReset);
        }
        self.set_up()?;
        self.again = false;
        Ok(())
    }

    /// Send one packet's head, and its one byte if it has one, and wait for
    /// its end.
    fn packet(&mut self, flags: u32, length: u32, byte: Option<u8>) -> Result<(), Error> {
        const WATCHED: u32 = I2C_INT_DONE | I2C_INT_NO_ACK | I2C_INT_LOST;
        let r = &mut self.registers;
        // Nothing of an older message may count for this one.
        r.write(I2C_INT_STATUS, I2C_INT_ALL);
        r.write(I2C_INT_MASK, WATCHED);
        r.write(I2C_TX_FIFO, I2C_HEAD_0);
        r.write(I2C_TX_FIFO, length - 1);
        r.write(I2C_TX_FIFO, I2C_HEAD_SIGNAL_END | flags | INA_ADDRESS << 1);
        if let Some(byte) = byte {
            r.write(I2C_TX_FIFO, u32::from(byte));
        }
        let start = r.now();
        let status = loop {
            let late = r.now().wrapping_sub(start) >= self.limit;
            let status = r.read(I2C_INT_STATUS) & WATCHED;
            if status != 0 || late {
                break status;
            }
        };
        // Written back, the bits that were set are cleared.
        r.write(I2C_INT_STATUS, status);
        r.write(I2C_INT_MASK, 0);
        if status & I2C_INT_LOST != 0 {
            Err(Error::Lost)
        } else if status & I2C_INT_NO_ACK != 0 {
            Err(Error::NoAnswer)
        } else if status & I2C_INT_DONE == 0 {
            Err(Error::Busy)
        } else {
            Ok(())
        }
    }

    fn read_register(&mut self, register: Register) -> Result<u16, Error> {
        if !self.ready {
            return Err(Error::NotSetUp);
        }
        if !self.flush() {
            return Err(Error::Busy);
        }
        // Name the register, keep the bus, then read its two bytes.
        self.packet(I2C_HEAD_REPEAT_START, 1, Some(register.pointer()))?;
        self.packet(I2C_HEAD_READ, 2, None)?;
        if self.registers.read(I2C_MST_FIFO_STATUS) & I2C_RX_WAITING_MASK == 0 {
            return Err(Error::NoData);
        }
        // The first byte on the bus is the upper half, and the lowest byte
        // of the word.
        let word = self.registers.read(I2C_RX_FIFO);
        Ok((word as u16) << 8 | (word >> 8) as u16 & 0xFF)
    }
}

impl<R: Registers> Reads for Bus<R> {
    type Error = Error;

    fn read(&mut self, register: Register) -> Result<u16, Error> {
        if self.registers.fault() {
            return Err(Error::Fault);
        }
        if self.again {
            self.recover()?;
        }
        let result = self.read_register(register);
        if self.registers.fault() {
            return Err(Error::Fault);
        }
        if let Err(Error::NoAnswer | Error::Lost | Error::Busy | Error::NoData) = result {
            // One bad message must not cost every look after it. The look
            // that failed stays failed. If the recovery fails as well, the
            // next look begins with it, and says so if it fails again.
            let _ = self.recover();
        }
        result
    }
}

/// A made-up controller with the sensor behind it, for tests on a PC and for
/// QEMU, where there is neither.
#[cfg(any(test, feature = "rates-stand-in"))]
pub mod stand_in {
    use super::*;

    /// What goes wrong.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Mood {
        Normal,
        /// Nobody answers at the address.
        Absent,
        /// A message never ends.
        Busy,
        /// Somebody else holds the bus.
        Lost,
        /// The set-up is never taken.
        Deaf,
        /// A read ends without data.
        Empty,
    }

    /// What a packet leaves behind when it is done.
    #[derive(Clone, Copy)]
    struct Done {
        status: u32,
        received: Option<u32>,
    }

    /// The controller's registers and the sensor's. Time passes with each
    /// look at the clock.
    pub struct StandIn {
        pub mood: Mood,
        /// The sensor's registers by number, 0x0F included.
        pub sensor: [u16; 16],
        time: u64,
        pointer: u8,
        pub status: u32,
        mask: u32,
        control: u32,
        loading: bool,
        /// Head words and data of the packet that is being written.
        packet: [u32; 4],
        filled: usize,
        received: Option<u32>,
        /// After how many looks at the status a packet is done.
        pub takes: u32,
        /// The packet on the bus, with the looks it still takes, and the one
        /// that waits behind it.
        running: Option<(u32, Done)>,
        waiting: Option<Done>,
        /// How often the controller was reset, and whether it can be.
        pub resets: u32,
        pub reset_refused: bool,
        pub fault: bool,
        /// Every write to the controller, in order.
        pub writes: [(u32, u32); 128],
        pub written: usize,
        /// Every register of the sensor that was named, in order.
        pub named: [u8; 64],
        pub names: usize,
        /// Whether a message carried data for a register of the sensor.
        pub wrote_sensor: bool,
        /// Whether the register that clears the alarm flags was read.
        pub cleared_flags: bool,
    }

    impl Default for StandIn {
        fn default() -> Self {
            Self::new()
        }
    }

    impl StandIn {
        /// The sensor as `check` read it under Linux: 5.064 V and 1.016 A at
        /// the module's input, and nothing set.
        pub const fn new() -> Self {
            let mut sensor = [0; 16];
            sensor[0] = 0x7127;
            sensor[1] = 127 << 3;
            sensor[2] = 633 << 3;
            sensor[3] = 60 << 3;
            sensor[4] = 100 << 3;
            sensor[5] = 30 << 3;
            sensor[6] = 125 << 3;
            sensor[7] = 0x7FF8;
            sensor[8] = 0x7FF8;
            Self {
                mood: Mood::Normal,
                sensor,
                time: 0,
                pointer: 0,
                status: 0,
                mask: 0,
                control: 0,
                loading: false,
                packet: [0; 4],
                filled: 0,
                received: None,
                takes: 0,
                running: None,
                waiting: None,
                resets: 0,
                reset_refused: false,
                fault: false,
                writes: [(0, 0); 128],
                written: 0,
                named: [0; 64],
                names: 0,
                wrote_sensor: false,
                cleared_flags: false,
            }
        }

        /// Set what the module's input shows from now on.
        pub fn set_input(&mut self, millivolts: u32, milliamps: u32) {
            self.sensor[1] = ((milliamps * 5 / 40) << 3) as u16;
            self.sensor[2] = ((millivolts / 8) << 3) as u16;
        }

        pub fn time(&self) -> u64 {
            self.time
        }

        /// A complete packet arrived: do what the bus would, and say so when
        /// its time is over.
        fn run(&mut self) {
            self.filled = 0;
            let Some(done) = self.outcome() else {
                return;
            };
            if self.running.is_none() {
                self.running = Some((self.takes, done));
            } else {
                self.waiting = Some(done);
            }
        }

        /// One look at the status: the packet on the bus gets on.
        fn advance(&mut self) {
            match &mut self.running {
                Some((0, done)) => {
                    self.status |= done.status;
                    self.received = done.received.or(self.received);
                    self.running = self.waiting.take().map(|next| (self.takes, next));
                }
                Some((left, _)) => *left -= 1,
                None => {}
            }
        }

        /// What the packet comes to. `None`: it never ends.
        fn outcome(&mut self) -> Option<Done> {
            let [first, length, head, data] = self.packet;
            let only = |status| {
                Some(Done {
                    status,
                    received: None,
                })
            };
            if first != I2C_HEAD_0 {
                // Not the word that is known to work on this controller.
                return only(I2C_INT_NO_ACK);
            }
            let bytes = length + 1;
            let address = head >> 1 & 0x7F;
            let reads = head & I2C_HEAD_READ != 0;
            match self.mood {
                Mood::Busy => return None,
                Mood::Lost => return only(I2C_INT_LOST),
                Mood::Absent => return only(I2C_INT_NO_ACK),
                _ if address != INA_ADDRESS => return only(I2C_INT_NO_ACK),
                _ => {}
            }
            let mut received = None;
            if reads {
                if self.pointer == INA_MASK_ENABLE as u8 {
                    self.cleared_flags = true;
                }
                let value = self.sensor[usize::from(self.pointer & 0xF)];
                if self.mood != Mood::Empty {
                    received = Some(u32::from(value >> 8) | u32::from(value & 0xFF) << 8);
                }
            } else {
                self.pointer = data as u8;
                if self.names < self.named.len() {
                    self.named[self.names] = self.pointer;
                    self.names += 1;
                }
                if bytes > 1 {
                    // The bytes after the register's number would be written
                    // into it.
                    self.wrote_sensor = true;
                    self.sensor[usize::from(self.pointer & 0xF)] = (data >> 8) as u16;
                }
            }
            Some(Done {
                status: I2C_INT_DONE,
                received,
            })
        }
    }

    /// The number of the register that is never read, for the stand-in only.
    const INA_MASK_ENABLE: u32 = super::super::ina3221::INA_MASK_ENABLE_NEVER_READ;

    impl Registers for StandIn {
        fn read(&mut self, offset: u32) -> u32 {
            match offset {
                I2C_INT_STATUS => {
                    self.advance();
                    self.status
                }
                I2C_INT_MASK => self.mask,
                // Flushing and loading take until the next look.
                I2C_MST_FIFO_CONTROL if self.mood != Mood::Deaf => {
                    self.control &= !I2C_FLUSH_BITS;
                    self.control
                }
                I2C_MST_FIFO_CONTROL => self.control,
                I2C_CONFIG_LOAD if self.mood != Mood::Deaf => {
                    u32::from(core::mem::take(&mut self.loading))
                }
                I2C_CONFIG_LOAD => u32::from(self.loading),
                I2C_MST_FIFO_STATUS => u32::from(self.received.is_some()),
                I2C_RX_FIFO => self.received.take().unwrap_or(0),
                _ => 0,
            }
        }

        fn write(&mut self, offset: u32, value: u32) {
            if self.written < self.writes.len() {
                self.writes[self.written] = (offset, value);
                self.written += 1;
            }
            match offset {
                I2C_INT_STATUS => self.status &= !value,
                I2C_INT_MASK => self.mask = value,
                I2C_MST_FIFO_CONTROL => {
                    self.control = value;
                    if value & I2C_FLUSH_BITS != 0 {
                        self.filled = 0;
                        self.received = None;
                    }
                }
                I2C_CONFIG_LOAD => self.loading = value & I2C_LOAD_BIT != 0,
                I2C_TX_FIFO => {
                    if self.filled < self.packet.len() {
                        self.packet[self.filled] = value;
                        self.filled += 1;
                    }
                    // Three head words, and a word of data unless it reads.
                    let reads = self.filled >= 3 && self.packet[2] & I2C_HEAD_READ != 0;
                    if self.filled == 4 || reads {
                        self.run();
                    }
                }
                _ => {}
            }
        }

        fn now(&mut self) -> u64 {
            self.time += 1;
            self.time
        }

        /// Nothing that was under way or reported is left.
        fn reset(&mut self) -> bool {
            if self.reset_refused {
                return false;
            }
            self.resets += 1;
            self.status = 0;
            self.mask = 0;
            self.control = 0;
            self.loading = false;
            self.filled = 0;
            self.received = None;
            self.running = None;
            self.waiting = None;
            true
        }

        fn fault(&mut self) -> bool {
            self.fault
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ina3221::{self, Settings};
    use super::super::power::Power;
    use super::stand_in::{Mood, StandIn};
    use super::*;
    use alloc::vec::Vec;

    const LIMIT: u64 = 500;
    const TWO_BITS: u64 = 20;

    fn bus(mood: Mood) -> Bus<StandIn> {
        let mut stand_in = StandIn::new();
        stand_in.mood = mood;
        let mut bus = Bus::new(stand_in, LIMIT, TWO_BITS);
        if mood != Mood::Deaf {
            bus.set_up().unwrap();
        }
        bus
    }

    /// The registers in the order of their row in `sources.md`, by hand.
    #[test]
    fn the_set_up_writes_the_documented_values_in_the_documented_order() {
        let mut bus = bus(Mood::Normal);
        let stand_in = bus.registers();
        let writes: Vec<_> = stand_in.writes[..stand_in.written].to_vec();
        assert_eq!(
            writes,
            [
                (0x00, 0x0002_2C00),
                (0x64, 0),
                (0x6C, 0x004F_0001),
                (0x94, 0x0000_0708),
                (0x98, 0x0808_0808),
                (0x20, 0x6),
                (0x2C, 0xFC),
                (0x30, 0),
                (0xB4, 0x3),
                (0x8C, 0x1),
            ]
        );
    }

    #[test]
    fn a_read_names_the_register_and_reads_two_bytes() {
        let mut bus = bus(Mood::Normal);
        let before = bus.registers().written;
        assert_eq!(bus.read(Register::Bus1), Ok(633 << 3));
        let stand_in = bus.registers();
        let writes: Vec<_> = stand_in.writes[before..stand_in.written].to_vec();
        assert_eq!(
            writes,
            [
                // Empty the queues.
                (0xB4, 0x3),
                // Packet 1: clear the status; then one byte to address
                // 0x40, keep the bus: the register's number.
                (0x68, 0xFFFF_FFFF),
                (0x64, 0x8C),
                (0x50, 0x0001_F010),
                (0x50, 0),
                (0x50, 0x0003_0080),
                (0x50, 2),
                (0x68, 0x80),
                (0x64, 0),
                // Packet 2: clear the status; then read two bytes from
                // address 0x40.
                (0x68, 0xFFFF_FFFF),
                (0x64, 0x8C),
                (0x50, 0x0001_F010),
                (0x50, 1),
                (0x50, 0x000A_0080),
                (0x68, 0x80),
                (0x64, 0),
            ]
        );
    }

    #[test]
    fn known_register_values_give_the_voltage_and_current_that_linux_read() {
        let mut bus = bus(Mood::Normal);
        assert_eq!(
            ina3221::look(&mut bus),
            Some(Power {
                millivolts: 5_064,
                milliamps: 1_016
            })
        );
        assert_eq!(
            ina3221::settings(&mut bus),
            Ok(Settings {
                configuration: 0x7127,
                critical: 0x7FF8,
                warning: 0x7FF8
            })
        );
        let rails = ina3221::channel(&mut bus, Register::Shunt2, Register::Bus2).unwrap();
        assert_eq!((rails.millivolts, rails.milliamps), (800, 480));
        bus.registers().set_input(4_744, 2_408);
        let power = ina3221::look(&mut bus).unwrap();
        assert_eq!((power.millivolts, power.milliamps), (4_744, 2_408));
    }

    #[test]
    fn a_missing_answer_and_a_busy_bus_are_unknown_and_end_in_time() {
        for (mood, error) in [
            (Mood::Absent, Error::NoAnswer),
            (Mood::Busy, Error::Busy),
            (Mood::Lost, Error::Lost),
            (Mood::Empty, Error::NoData),
        ] {
            let mut bus = bus(mood);
            let start = bus.registers().time();
            assert_eq!(bus.read(Register::Shunt1), Err(error), "{mood:?}");
            // One wait at most, two bit times, and the flushes around it.
            let took = bus.registers().time() - start;
            assert!(took <= LIMIT + TWO_BITS + 20, "{mood:?} took {took}");
            assert_eq!(ina3221::look(&mut bus), None);
            // It reads again as soon as the bus does.
            bus.registers().mood = Mood::Normal;
            assert_eq!(bus.read(Register::Shunt1), Ok(127 << 3));
        }
    }

    #[test]
    fn a_controller_that_does_not_take_its_set_up_is_not_used() {
        let mut bus = bus(Mood::Deaf);
        let start = bus.registers().time();
        assert_eq!(bus.set_up(), Err(Error::NotSetUp));
        assert!(bus.registers().time() - start <= LIMIT + 20);
        let before = bus.registers().written;
        assert_eq!(bus.read(Register::Bus1), Err(Error::NotSetUp));
        assert_eq!(bus.registers().written, before);
    }

    /// Linux's first word on this board: protocol I2C in bits 7 to 4,
    /// controller number 0xf in bits 15 to 12, packet number 1 in bits 23 to
    /// 16. The stand-in answers no other.
    #[test]
    fn the_first_word_of_a_packet_is_the_one_linux_sends_on_this_board() {
        assert_eq!(I2C_HEAD_0, 1 << 4 | 0xF << 12 | 1 << 16);
        let mut stand_in = StandIn::new();
        stand_in.write(I2C_TX_FIFO, 0x10010);
        stand_in.write(I2C_TX_FIFO, 1);
        stand_in.write(I2C_TX_FIFO, I2C_HEAD_READ | INA_ADDRESS << 1);
        assert_eq!(stand_in.read(I2C_INT_STATUS), I2C_INT_NO_ACK);
    }

    /// One bad message must not cost every look after it: the controller is
    /// reset and set up again after it, and once more before the next read if
    /// that set-up was not taken.
    #[test]
    fn after_a_failed_message_the_controller_is_reset_and_set_up_again() {
        let set_ups = |bus: &mut Bus<StandIn>| {
            let stand_in = bus.registers();
            stand_in.writes[..stand_in.written]
                .iter()
                .filter(|write| **write == (I2C_CNFG, I2C_CNFG_VALUE))
                .count()
        };
        for mood in [Mood::Absent, Mood::Lost, Mood::Busy, Mood::Empty] {
            let mut failed = bus(mood);
            assert_eq!(set_ups(&mut failed), 1);
            assert_eq!(failed.registers().resets, 0);
            let before = failed.registers().time();
            assert!(failed.read(Register::Shunt1).is_err());
            assert!(failed.registers().time() - before >= TWO_BITS);
            assert_eq!(set_ups(&mut failed), 2, "{mood:?}");
            assert_eq!(failed.registers().resets, 1, "{mood:?}");
            failed.registers().mood = Mood::Normal;
            assert_eq!(failed.read(Register::Shunt1), Ok(127 << 3));
            assert_eq!(set_ups(&mut failed), 2, "{mood:?}");
        }
        // The set-up after the failure is not taken either: the next read
        // begins with it, and reads once it is taken.
        let mut deaf = bus(Mood::Absent);
        assert_eq!(deaf.read(Register::Shunt1), Err(Error::NoAnswer));
        deaf.registers().mood = Mood::Deaf;
        assert_eq!(deaf.read(Register::Shunt1), Err(Error::Busy));
        assert_eq!(deaf.read(Register::Shunt1), Err(Error::NotSetUp));
        deaf.registers().mood = Mood::Normal;
        assert_eq!(deaf.read(Register::Shunt1), Ok(127 << 3));
        // The reset is not done: the controller is not touched again until
        // it is, and no register is set up without it.
        let mut stuck = bus(Mood::Absent);
        stuck.registers().reset_refused = true;
        assert_eq!(stuck.read(Register::Shunt1), Err(Error::NoAnswer));
        stuck.registers().mood = Mood::Normal;
        let before = stuck.registers().written;
        assert_eq!(stuck.read(Register::Shunt1), Err(Error::NotReset));
        assert_eq!(stuck.registers().written, before);
        stuck.registers().reset_refused = false;
        assert_eq!(stuck.read(Register::Shunt1), Ok(127 << 3));
    }

    /// A message that was given up and is done only later: its "done" must
    /// not count for the next message, which would then be one behind, find
    /// no data or take the data of another register for its own.
    #[test]
    fn a_done_that_comes_late_is_not_taken_for_the_next_messages() {
        for late in [0, 1, 5, 40] {
            let mut slow = bus(Mood::Normal);
            // Longer than the reader waits.
            slow.registers().takes = LIMIT as u32 + late;
            assert_eq!(slow.read(Register::Shunt1), Err(Error::Busy), "{late}");
            slow.registers().takes = 3;
            for _ in 0..3 {
                assert_eq!(slow.read(Register::Bus1), Ok(633 << 3), "{late}");
                assert_eq!(slow.read(Register::Shunt1), Ok(127 << 3), "{late}");
            }
        }
        // And a status bit that is already set when a message begins.
        let mut stale = bus(Mood::Normal);
        stale.registers().takes = 3;
        stale.registers().status = I2C_INT_DONE;
        assert_eq!(stale.read(Register::Bus1), Ok(633 << 3));
        stale.registers().status = I2C_INT_NO_ACK | I2C_INT_LOST;
        assert_eq!(stale.read(Register::Shunt1), Ok(127 << 3));
    }

    #[test]
    fn with_a_bus_error_pending_nothing_more_is_touched() {
        let mut faulty = bus(Mood::Normal);
        faulty.registers().fault = true;
        let before = faulty.registers().written;
        assert_eq!(faulty.read(Register::Bus1), Err(Error::Fault));
        assert_eq!(faulty.registers().written, before);
        assert_eq!(faulty.registers().resets, 0);
        assert_eq!(faulty.set_up(), Err(Error::Fault));
    }

    /// Everything the bus can be asked for, and what then went over it.
    #[test]
    fn no_register_of_the_sensor_is_written_and_the_flag_register_is_never_read() {
        let mut bus = bus(Mood::Normal);
        for _ in 0..3 {
            for register in Register::ALL {
                bus.read(register).unwrap();
            }
            ina3221::look(&mut bus).unwrap();
            ina3221::settings(&mut bus).unwrap();
        }
        let stand_in = bus.registers();
        assert!(!stand_in.wrote_sensor && !stand_in.cleared_flags);
        let named = &stand_in.named[..stand_in.names];
        assert_eq!(named.len(), 3 * (9 + 2 + 3));
        assert!(named.iter().all(|pointer| *pointer <= 8));
        // The stand-in does notice both, when they are done to it.
        stand_in.write(I2C_TX_FIFO, I2C_HEAD_0);
        stand_in.write(I2C_TX_FIFO, 2);
        stand_in.write(I2C_TX_FIFO, INA_ADDRESS << 1);
        stand_in.write(I2C_TX_FIFO, 0x0F | 0x1234 << 8);
        assert!(stand_in.wrote_sensor);
        stand_in.write(I2C_TX_FIFO, I2C_HEAD_0);
        stand_in.write(I2C_TX_FIFO, 1);
        stand_in.write(I2C_TX_FIFO, I2C_HEAD_READ | INA_ADDRESS << 1);
        assert!(stand_in.cleared_flags);
    }

    #[test]
    fn pins_and_clock_are_judged_and_never_changed() {
        // Function 0, a function and no plain pin, output on, input on.
        let set = 1 << 10 | 1 << 6;
        assert!(pin_is_set(set));
        // Pulls and the other bits do not matter.
        assert!(pin_is_set(set | 0b11 << 2 | 1 << 12 | 1 << 5));
        for wrong in [set | 1, set | 2, set | 1 << 4, 1 << 10, 1 << 6, 0, u32::MAX] {
            assert!(!pin_is_set(wrong), "{wrong:#x}");
        }
        assert!(pins_are_set(set, set) && !pins_are_set(set, 0) && !pins_are_set(0, set));
        // 136 MHz gives 100 kHz. 408 MHz would give 300 kHz, which the
        // sensor still takes; a clock that stands still gives nothing.
        assert_eq!(bus_hz(136_000_000), 100_000);
        assert!(clock_is_usable(136_000_000) && clock_is_usable(408_000_000));
        assert!(!clock_is_usable(0) && !clock_is_usable(1359));
        // The edge is 360 kHz: up to there the clock line stays low for the
        // 1.3 µs the sensor needs, with 8 of a bit's 17 periods low.
        assert!(clock_is_usable(489_600_000) && !clock_is_usable(490_960_000));
        let low_ns = |hz: u64| 1_000_000_000 * 8 / 17 / hz;
        assert!(low_ns(u64::from(I2C_FASTEST_HZ)) >= 1_300 && low_ns(400_000) < 1_300);
    }
}
