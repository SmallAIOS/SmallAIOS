// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The probe: after step 6 has passed and was watched, read each register once
//! that step 7 will need, to learn which of them answer on this board. Only if
//! somebody at the board asked for it.
//!
//! It writes nothing but what clears the error flags of its own refused reads,
//! and what the PMU's program needs. Whatever happens in here, step 6 has
//! passed: an error answer is told, and anything worse ends the probe with a
//! note. If work must stop, the caller's next look at the temperature finds
//! that out, too.

use alloc::boxed::Box;
use core::fmt;

use super::access::{answered, Window};
use super::devices::{channel_table, one, only_to_read, pbdma_number, Devices};
use super::pmu::Pmu;
use super::prepare::{no_ring_fault, refused};
use super::programs::Running;
use super::regs::{self, Register, Unit};
use super::steps::{Board, Failure, Going};

/// Longest content of the file that asks for the probe. Read one byte more to
/// notice.
pub const MAX_PROBE_FILE: usize = 16;

/// All of it, with a line on serial for every register, takes about 3 s.
const PROBE_MS: u64 = 20_000;
/// So many registers are read before their values are printed. If the chip
/// stops, the last line names no more than these.
const AT_ONCE: usize = 8;

/// Whether the probe is wanted, from the content of the file, `None` if there
/// is none. The probe is no reason to do without step 6: after an error it is
/// left out.
pub fn parse_probe(content: Option<&[u8]>) -> Result<bool, &'static str> {
    match content.map(|content| (content.len() <= MAX_PROBE_FILE, content.trim_ascii())) {
        None | Some((true, b"0")) => Ok(false),
        Some((true, b"1")) => Ok(true),
        Some(_) => Err("the file for the probe must say 0 or 1"),
    }
}

struct Probe<'a, 'b, B: Board> {
    window: Window<B::Registers>,
    pmu: Box<Pmu>,
    going: &'a mut Going<'b, B>,
    read: u32,
    silent: u32,
}

#[inline(never)]
pub(super) fn probe<B: Board>(board: &mut B, gpu: Running<B::Registers>) {
    let Running { window, pmu, .. } = gpu;
    let going = &mut Going::new(board, PROBE_MS);
    going.tell(format_args!(
        "Now the probe: which registers of step 7 answer? It only reads, and step 6 has passed \
         whatever it finds. Do not cut the power yet"
    ));
    let mut probe = Probe {
        window: window.for_probe(),
        pmu,
        going,
        read: 0,
        silent: 0,
    };
    let result = probe.look();
    let (read, silent) = (probe.read, probe.silent);
    let going = probe.going;
    match result {
        Ok(()) => going.tell(format_args!(
            "The probe is done: {read} registers read, {silent} gave an error answer"
        )),
        Err(why) => going.tell(format_args!(
            "NOTE: the probe ended early, after {read} registers, {silent} of them with an error \
             answer: {why}. Step 6 has passed all the same"
        )),
    }
}

/// All registers of a list, with those that there are several of.
fn each(list: &[Register]) -> impl Iterator<Item = Register> + '_ {
    list.iter()
        .flat_map(|register| (0..).map_while(|row| register.row(row)))
}

/// Their addresses, for one line.
struct Addresses<'a>(&'a [Register]);

impl fmt::Display for Addresses<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|register| write!(f, " {:#08x}", register.offset()))
    }
}

impl<B: Board> Probe<'_, '_, B> {
    fn look(&mut self) -> Result<(), Failure> {
        self.group("1, the chip", each(regs::PROBE_CHIP))?;
        let list = regs::PROBE_BEFORE_WRITES;
        self.group("2, needed before the first write", each(list))?;
        self.host()?;
        self.group("5, error words", each(regs::PROBE_ERROR_WORDS))?;
        self.group("6, the engine", each(regs::PROBE_ENGINE_REPORT))?;
        self.group("7, the GPC", each(regs::PROBE_GPC_REPORT))?;
        self.group("8, the SMs", each(regs::PROBE_SM_REPORT))?;
        self.group("9, doubtful", each(regs::PROBE_DOUBTFUL))?;
        self.serve()
    }

    /// Groups 3 and 4: the graphics engine's runlist, its first PBDMA and its
    /// channel 1, as far as the chip says where they are.
    fn host(&mut self) -> Result<(), Failure> {
        self.pmu.settle(&mut self.window, self.going)?;
        let devices = Devices::read(&mut self.window, self.going);
        self.clear_flags()?;
        let runlist = match devices {
            Ok(devices) => devices.graphics_runlist(),
            Err(why @ (Failure::Stopped(_) | Failure::TimeUp(_))) => return Err(why),
            Err(why) => {
                self.going.tell(format_args!("NOTE: {why}"));
                None
            }
        };
        let Some(runlist) = runlist else {
            self.skip("3 and 4, the graphics engine's runlist");
            return Ok(());
        };
        let of_runlist = |register| one(register, runlist);
        let first = of_runlist(regs::RUNLIST_CONFIG);
        self.window
            .may_only_read(only_to_read(Unit::Runlist, first, regs::RUNLIST_STRIDE));
        let [mut channels, mut pbdma] = [None; 2];
        let list = regs::PROBE_RUNLIST.iter().copied().map(of_runlist);
        self.group_and(
            "3, the graphics engine's runlist",
            list,
            |register, value| {
                if register == of_runlist(regs::RUNLIST_CHANNELS) {
                    channels = Some(value);
                } else if register == of_runlist(regs::RUNLIST_PBDMA) {
                    pbdma = Some(value);
                }
            },
        )?;
        if let Some(number) = pbdma.and_then(pbdma_number) {
            let of_pbdma = |register| one(register, number);
            let first = of_pbdma(regs::PBDMA_PUT);
            self.window
                .may_only_read(only_to_read(Unit::Pbdma, first, regs::PBDMA_STRIDE));
            let list = regs::PROBE_PBDMA.iter().copied().map(of_pbdma);
            self.group("4, its first PBDMA", list)?;
        } else {
            self.skip("4, its first PBDMA");
        }
        if let Some(number) = channels.and_then(channel_table) {
            let channel = one(regs::CHANNEL_1, number);
            self.window
                .may_only_read(only_to_read(Unit::Channels, channel, regs::CHANNEL_BYTES));
            self.group("4, its channel 1", [channel].into_iter())?;
        } else {
            self.skip("4, its channel 1");
        }
        Ok(())
    }

    fn skip(&mut self, what: &str) {
        self.going.tell(format_args!(
            "probe, group {what}: LEFT OUT, the chip does not say where"
        ));
    }

    fn group(
        &mut self,
        name: &str,
        registers: impl Iterator<Item = Register>,
    ) -> Result<(), Failure> {
        self.group_and(name, registers, |_, _| {})
    }

    /// Read a group, a few at a time. `each` gets those that answered.
    fn group_and(
        &mut self,
        name: &str,
        registers: impl Iterator<Item = Register>,
        mut each: impl FnMut(Register, u32),
    ) -> Result<(), Failure> {
        let mut registers = registers.peekable();
        while registers.peek().is_some() {
            let mut some = [regs::IDENTITY; AT_ONCE];
            let mut count = 0;
            for (place, register) in some.iter_mut().zip(registers.by_ref()) {
                *place = register;
                count += 1;
            }
            self.read(name, &some[..count], &mut each)?;
        }
        Ok(())
    }

    fn read(
        &mut self,
        name: &str,
        registers: &[Register],
        each: &mut impl FnMut(Register, u32),
    ) -> Result<(), Failure> {
        self.serve()?;
        // So that a flag after this is ours.
        self.pmu.settle(&mut self.window, self.going)?;
        self.going.next(format_args!(
            "probe, group {name}: read{}",
            Addresses(registers)
        ))?;
        let mut values = [0; AT_ONCE];
        for (value, register) in values.iter_mut().zip(registers) {
            *value = self.window.read_unjudged(*register)?;
        }
        let cleared = self.clear_flags();
        // Also if that was the last thing the probe does.
        for (register, value) in registers.iter().zip(values) {
            self.read += 1;
            let answer = answered(*register, value);
            if answer.is_ok() {
                each(*register, value);
            } else {
                self.silent += 1;
            }
            self.going.tell(format_args!(
                "probe {:#08x} {}: {value:#010x}{}",
                register.offset(),
                register.name(),
                if answer.is_ok() { "" } else { " NO ANSWER" }
            ));
            if cleared.is_ok() {
                self.serve()?;
            } else {
                self.going.check()?;
            }
        }
        cleared
    }

    /// Only the flags: a refused read is no failure here. An error of the ring
    /// itself ends the probe, and so does a flag that stays.
    fn clear_flags(&mut self) -> Result<(), Failure> {
        no_ring_fault(refused(&mut self.window, self.going, &[])?).map(drop)
    }

    /// Look after the temperature and the PMU, as in the watch.
    fn serve(&mut self) -> Result<(), Failure> {
        if let Some(open) = self.pmu.attend(&mut self.window, self.going)? {
            self.pmu
                .messages_if_any(&mut self.window, self.going, &open)?;
        }
        Ok(())
    }
}
