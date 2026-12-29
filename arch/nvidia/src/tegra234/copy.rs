// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 6: the first copy. The GPU's own copy engine copies 64 KiB from one
//! place of our memory to another.
//!
//! First only looks: which copy engine has a runlist of its own, and is
//! everything there as we know it. Then the engines are reset, the memory of
//! one channel is made and checked, and the channel is submitted. It works in
//! two stages, so that "the channel does not work" and "the copy does not
//! work" are two results: first it only leaves a mark in memory, then it copies
//! and leaves another one.
//!
//! **One copy in a boot, no second try.** Every failure is followed by a
//! report, one try to stop the channel, a look at all of its memory, and the
//! board switches itself off.
//!
//! NVIDIA's program for the PMU runs all the time, so every wait here looks
//! after it, and gives the temperature monitor its turns.
//!
//! A register that only tells more never ends the step when it does not
//! answer: see `copy_ask.rs`.

use core::fmt;

use super::access::{answered, Submitted, Window};
use super::acr::{self, bring_out, look_for_strays};
use super::channel::{build, Contents, What};
use super::channel_walk::CheckedChannel;
use super::commands::Form;
use super::copy_report::{Explained, Reached};
use super::devices::{one, only_to_read, Devices, Host};
use super::pmu::Pmu;
use super::programs::{check_clocks, Running};
use super::regs::{self, Register, Unit};
use super::steps::{Board, End, Failure, Going, STATE_UNKNOWN};

const STEP_6_MS: u64 = 10_000;
/// Between two looks at the PMU in a wait.
const SERVE_US: u64 = 10_000;
/// Between two looks for a mark, and how many of them come between two looks at
/// what may have gone wrong.
const MARK_ROUND_US: u64 = 100;
const LOOKS_PER_TROUBLE: u32 = 10;
pub(super) const ROUND_US: u64 = 100;

/// The three questions, one in a boot. The person at the board chooses by a
/// file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// Does it copy at all? Everything in the region, all of it cleaned.
    Low,
    /// Does the GPU see what is only in the CPU's caches?
    NotCleaned,
    /// Does it read memory above the region's limit?
    High,
}

/// What the person at the board has chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub case: Case,
    pub form: Form,
    /// Whether the probe comes after the watch.
    pub probe: bool,
}

impl Choice {
    /// What is done when there are no files that say something else.
    pub const USUAL: Self = Self {
        case: Case::Low,
        form: Form::HostMark,
        probe: false,
    };
}

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.case {
            Case::Low => "case 1, low memory",
            Case::NotCleaned => "case 2, source not cleaned",
            Case::High => "case 3, source in high memory",
        })?;
        f.write_str(match self.form {
            Form::HostMark => "; launch form 1, NVIDIA's, the host leaves the mark",
            Form::OwnMark => "; launch form 2, EwokOS's, the engine leaves the mark",
        })?;
        f.write_str(if self.probe {
            ". After a pass and the watch: the probe"
        } else {
            ""
        })
    }
}

/// Longest content of each of the two files. Read one byte more to notice.
pub const MAX_CHOICE_FILE: usize = 16;

/// The choice, without the probe, from the contents of the two files, `None`
/// for one that is not there. An error says why step 6 must not start: a wrong
/// case costs a whole visit.
pub fn parse_choice(case: Option<&[u8]>, form: Option<&[u8]>) -> Result<Choice, &'static str> {
    let digit = |content: &[u8]| match content.trim_ascii() {
        [digit] if content.len() <= MAX_CHOICE_FILE => Some(*digit),
        _ => None,
    };
    let case = match case.map(digit) {
        None | Some(Some(b'1')) => Case::Low,
        Some(Some(b'2')) => Case::NotCleaned,
        Some(Some(b'3')) => Case::High,
        Some(_) => return Err("the file for the case must say 1, 2 or 3"),
    };
    let form = match form.map(digit) {
        None | Some(Some(b'1')) => Form::HostMark,
        Some(Some(b'2')) => Form::OwnMark,
        Some(_) => return Err("the file for the launch form must say 1 or 2"),
    };
    Ok(Choice {
        case,
        form,
        probe: false,
    })
}

/// Registers that are looked at for trouble, or only tell more. One that gave
/// an error answer is told once and not asked again in this boot.
const MOST_SILENT: usize = 40;

/// The step, with all it has so far.
pub(super) struct Step<'a, 'b, B: Board> {
    pub window: &'a mut Window<B::Registers>,
    pub pmu: &'a mut Pmu,
    pub going: &'a mut Going<'b, B>,
    pub reached: Reached,
    pub host: Option<Host>,
    pub memory: Option<CheckedChannel>,
    pub silent: [Option<Register>; MOST_SILENT],
    /// Since when every look has found the PMU closed.
    closed_at: Option<u64>,
    /// Errors of the fault buffers that were there before.
    old_faults: u32,
    /// Events of the runlist's second PBDMA that were there before, or were
    /// told.
    old_second: u32,
    /// How long the submit and the two marks took, and the stop.
    took: [u64; 4],
}

/// How a wait ended.
pub(super) struct Ended<T> {
    /// None: it did not come.
    pub found: Option<T>,
    /// Microseconds.
    pub took: u64,
    /// It came, but only after the limit.
    pub late: bool,
}

pub(super) fn copy<B: Board>(
    board: &mut B,
    gpu: Running<B::Registers>,
) -> Result<Running<B::Registers>, (Failure, End)> {
    let choice = board.choice();
    let going = &mut Going::new(board, STEP_6_MS);
    let (window, mut pmu) = gpu.into_parts();
    let mut window = window.for_step_6();
    going.tell(format_args!(
        "GPU step 6: the first copy, 64 KiB, once: {choice}. Any failure switches the board off"
    ));
    let mut step = Step {
        window: &mut window,
        pmu: &mut pmu,
        going,
        reached: Reached::Look,
        host: None,
        memory: None,
        silent: [None; MOST_SILENT],
        closed_at: None,
        old_faults: 0,
        old_second: 0,
        took: [0; 4],
    };
    let mut result = step.run(choice);
    if let Err(why) = result {
        step.report(why);
        step.stop_after_failure();
    }
    let after = step.look_after(choice, result.is_ok());
    if result.is_ok() {
        if let Err((why, _)) = after {
            step.report(why);
        } else {
            result = step.finish(choice);
        }
    }
    match (result, after) {
        (Ok(()), Ok(())) => Ok(Running::new(window.for_step_5(), pmu)),
        (Ok(()), Err((why, end))) => Err((why, end)),
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            step.going.tell(format_args!("also: {too}"));
            // What was written elsewhere counts more than why the step ended.
            Err((why, end))
        }
    }
}

const NO_HOST: Failure = Failure::Channel("its runlist is not known");
const NO_MEMORY: Failure = Failure::Channel("its memory was not made");

impl<B: Board> Step<'_, '_, B> {
    fn run(&mut self, choice: Choice) -> Result<(), Failure> {
        check_clocks(self.going)?;
        let engines = self.look()?;
        self.reached = Reached::Engines;
        self.prepare_engines(engines)?;
        self.reached = Reached::Memory;
        self.make_memory(choice)?;
        let submitted = self.submit()?;
        self.reached = Reached::MarkA;
        self.stage(&submitted, 0, choice)?;
        self.reached = Reached::MarkB;
        self.stage(&submitted, 1, choice)?;
        self.reached = Reached::Compare;
        self.first_comparison(choice)?;
        self.reached = Reached::Stop;
        self.stop()?;
        self.reached = Reached::After;
        Ok(())
    }

    /// Look after the PMU. At least every 100 ms.
    pub fn serve(&mut self) -> Result<(), Failure> {
        if let Some(open) = self.pmu.attend(self.window, self.going)? {
            self.closed_at = None;
            return self.pmu.messages_if_any(self.window, self.going, &open);
        }
        let now = self.going.board.now();
        let since = *self.closed_at.get_or_insert(now);
        if self.going.since(since) >= regs::ANSWER_MS * 1000 {
            return Err(Failure::PmuGone(regs::ANSWER_MS));
        }
        Ok(())
    }

    /// Look again and again, and look after the PMU between. After the limit
    /// there is one more look, so that what came late is told as such.
    pub fn wait<T>(
        &mut self,
        limit_ms: u64,
        mut look: impl FnMut(&mut Self) -> Result<Option<T>, Failure>,
    ) -> Result<Ended<T>, Failure> {
        let start = self.going.board.now();
        loop {
            let late = self.going.since(start) >= limit_ms * 1000;
            let part = self.going.board.now();
            loop {
                let found = look(self)?;
                let took = self.going.since(start);
                if found.is_some() || late {
                    return Ok(Ended { found, took, late });
                }
                if self.going.since(part) >= SERVE_US || took >= limit_ms * 1000 {
                    break;
                }
                self.going.pause(MARK_ROUND_US);
            }
            self.serve()?;
        }
    }

    fn host(&self) -> Result<&Host, Failure> {
        self.host.as_ref().ok_or(NO_HOST)
    }

    /// Read a register that the step needs, and print it.
    fn need(&mut self, register: Register) -> Result<u32, Failure> {
        let value = self.window.read_quietly(register)?;
        self.going
            .tell(format_args!("{}", Explained(register, value)));
        Ok(value)
    }

    /// Everything before the first write. Nothing is asked of the copy
    /// engines: they are in reset.
    fn look(&mut self) -> Result<u32, Failure> {
        // A flag from before is not ours to clear.
        self.pmu.settle(self.window, self.going)?;
        let devices = Devices::read(self.window, self.going)?;
        self.going
            .tell(format_args!("device table: {} rows", devices.rows));
        for device in devices.each() {
            self.going.tell(format_args!("device {device}"));
        }
        if let Some(count) = self.ask(regs::COPY_COUNT)? {
            let (count, listed) = (
                count & regs::COPY_COUNT_MASK,
                devices.copy_engines().count(),
            );
            if count as usize != listed {
                self.going.tell(format_args!(
                    "NOTE: the GPU says it has {count} copy engines, and its table has {listed}"
                ));
            }
        }
        let resets = devices.copy_resets()?;
        let engine = devices.choose()?;
        self.going.tell(format_args!("taken: {engine}"));
        let engines = self.need(regs::ENGINES_SWITCH)?;
        if engines >> regs::GRAPHICS_RESET & 1 == 0 {
            return Err(Failure::GraphicsOff(engines));
        }

        self.window.may_use_runlist(&engine);
        self.going.next(format_args!(
            "read the runlist of this engine, from {:#08x}",
            engine.runlist(regs::RUNLIST_CONFIG).offset()
        ))?;
        let channels = self.need(engine.runlist(regs::RUNLIST_CHANNELS))?;
        let doorbell = self.need(engine.runlist(regs::RUNLIST_DOORBELL))?;
        let pbdma = self.need(engine.runlist(regs::RUNLIST_PBDMA))?;
        let second = self.ask(engine.runlist(regs::RUNLIST_PBDMA_2))?;
        let of_graphics = match devices.graphics_runlist() {
            Some(number) => {
                let theirs = one(regs::RUNLIST_CHANNELS, number);
                let part = only_to_read(Unit::Runlist, theirs, regs::REGISTER_BYTES);
                self.window.may_only_read(part);
                self.ask(theirs)?
            }
            None => None,
        };
        let host = Host::new(engine, [channels, doorbell, pbdma], second, of_graphics)?;
        self.going.tell(format_args!("{host}"));
        if !host.is_expected() {
            self.going.tell(format_args!(
                "NOTE: this runlist's channel table is at a place that we did not expect. The \
                 chip says so itself, so it is taken"
            ));
        }
        self.window.may_use_host(&host);

        let idle: [(Register, u32, &'static str); 5] = [
            (
                host.runlist(regs::RUNLIST_SUBMITTED),
                1 << regs::SUBMIT_PENDING_BIT,
                "a submit is still under way",
            ),
            (
                host.runlist(regs::RUNLIST_OFF),
                regs::RUNLIST_IS_OFF,
                "the runlist is off",
            ),
            (
                host.runlist(regs::ENGINE_STATUS),
                regs::STATE_MASK << regs::STATE_SHIFT,
                "its engine is not empty",
            ),
            (
                host.channel(),
                regs::CHANNEL_IN_USE,
                "the channel is in use already",
            ),
            (
                host.pbdma(regs::PBDMA_SCHEDULE),
                regs::STATE_MASK << regs::STATE_SHIFT,
                "its PBDMA is not empty",
            ),
        ];
        let more = [
            regs::RUNLIST_CONFIG,
            regs::RUNLIST_PBDMA_2,
            regs::RUNLIST_STATE,
            regs::RUNLIST_GATING,
            regs::RUNLIST_GATING_2,
            regs::RUNLIST_LIMIT,
            regs::RUNLIST_PERMIT,
        ]
        .map(|register| host.runlist(register));
        self.host = Some(host);
        for (register, busy, what) in idle {
            let value = self.need(register)?;
            if value & busy != 0 {
                return Err(Failure::Runlist(register, value, what));
            }
        }
        self.tell(&more)?;
        self.tell(&[regs::FAULT_STATE, regs::FAULT_INFO])?;
        self.pmu.settle(self.window, self.going)?;
        Ok(resets)
    }

    /// Put copy engines into reset, or take them out, and see that it is so.
    pub fn switch_engines(&mut self, mask: u32, on: bool) -> Result<(), Failure> {
        let wanted = self.window.switch_engines(mask, on)?;
        self.window
            .wait_quietly(
                regs::ENGINES_SWITCH,
                (u32::MAX, wanted),
                regs::ENGINES_ROUNDS,
                ROUND_US,
                self.going,
            )
            .map(drop)
    }

    /// Reset all copy engines, and get our runlist ready.
    fn prepare_engines(&mut self, resets: u32) -> Result<(), Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}: all copy engines into reset and out of it, bits {resets:#x}. The first \
             change of this step",
            regs::ENGINES_SWITCH.offset()
        ))?;
        self.switch_engines(resets, false)?;
        self.switch_engines(resets, true)?;
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        self.window.may_use_engine(host.engine());
        self.reached = Reached::EnginesOn;
        self.going.next(format_args!(
            "read the copy engine, {:#08x} and from {:#08x}",
            regs::COPY_PARTS.offset(),
            host.copy(regs::COPY_STATUS).offset()
        ))?;
        let [bound, events, options] =
            [regs::COPY_BOUND, regs::COPY_EVENTS, regs::COPY_OPTIONS].map(|r| host.copy(r));
        self.pmu.settle(self.window, self.going)?;
        // Without an answer the buffer stays as large as it is, which is
        // enough for twice as many parts as anybody has seen.
        if let Some(parts) = self.ask(regs::COPY_PARTS)? {
            self.going
                .tell(format_args!("{}", Explained(regs::COPY_PARTS, parts)));
            if !(1..=regs::COPY_PARTS_MOST).contains(&parts.count_ones()) {
                return Err(Failure::CopyParts(parts));
            }
        }
        for (register, why) in [
            (bound, "it belongs to a channel already"),
            (events, "it has events right after its reset"),
        ] {
            if let Some(value) = self.ask(register)? {
                self.going
                    .tell(format_args!("{}", Explained(register, value)));
                let bits = if register == bound { 1 } else { u32::MAX };
                if value & bits != 0 {
                    return Err(Failure::Runlist(register, value, why));
                }
            }
        }
        if let Some(value) = self.ask(options)? {
            self.going
                .tell(format_args!("{}", Explained(options, value)));
            if value & regs::COPY_BARRIERS == 0 {
                let wanted = value | regs::COPY_BARRIERS;
                self.put(options, wanted)?;
                self.see(options, regs::COPY_BARRIERS, regs::COPY_BARRIERS)?;
            }
        }
        self.prepare_runlist()
    }

    /// Clear what is left over, and set what all drivers set.
    ///
    /// None of these registers has answered on our board before, and what they
    /// read decides nothing: without an answer they are written all the same.
    fn prepare_runlist(&mut self) -> Result<(), Failure> {
        self.serve()?;
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        let [permit, write_back, events] = [
            regs::RUNLIST_PERMIT,
            regs::RUNLIST_WRITE_BACK,
            regs::RUNLIST_EVENTS,
        ]
        .map(|register| host.runlist(register));
        let of_pbdma = [regs::PBDMA_EVENTS_0, regs::PBDMA_EVENTS_1].map(|r| host.pbdma(r));
        let channel = host.channel();
        self.going.next(format_args!(
            "write {:#08x}, {:#08x}, and clear old events in {:#08x}, {:#08x}, {:#08x}",
            permit.offset(),
            write_back.offset(),
            of_pbdma[0].offset(),
            of_pbdma[1].offset(),
            events.offset()
        ))?;
        self.pmu.settle(self.window, self.going)?;
        self.clear_faults()?;
        let bits = regs::RUNLIST_PERMIT_ALL;
        let value = self.ask(permit)?.unwrap_or(0) | bits;
        self.put(permit, value)?;
        self.see(permit, bits, bits)?;
        self.tell(&[write_back])?;
        self.put(write_back, regs::WRITE_BACK_100_US)?;
        self.see(write_back, u32::MAX, regs::WRITE_BACK_100_US)?;
        for (register, errors) in [
            (of_pbdma[0], u32::MAX),
            (of_pbdma[1], u32::MAX),
            (events, regs::RUNLIST_ERRORS),
        ] {
            match self.ask(register)? {
                Some(0) => {}
                Some(value) => {
                    self.going
                        .tell(format_args!("cleared: {}", Explained(register, value)));
                    self.put(register, value)?;
                    self.see(register, errors, 0)?;
                }
                // Whatever may be there: each bit is cleared by writing it.
                None => self.put(register, u32::MAX)?,
            }
        }
        self.second_pbdma()?;
        if self.read(channel)? != 0 {
            self.put(channel, regs::CHANNEL_CLEAR)?;
            self.becomes(channel, regs::CHANNEL_IN_USE, 0)?;
        }
        // A refused write in here: no channel.
        self.pmu.settle(self.window, self.going)
    }

    /// Events of the runlist's second PBDMA show in the runlist's, too. It gets
    /// nothing of ours, and we may not clear them: they are told, and count as
    /// nothing.
    fn second_pbdma(&mut self) -> Result<(), Failure> {
        let host = self.host()?;
        let events = host.runlist(regs::RUNLIST_EVENTS);
        let of_second = [regs::PBDMA_EVENTS_0, regs::PBDMA_EVENTS_1].map(|r| host.other_pbdma(r));
        let now = self.ask(events)?.unwrap_or(0) & regs::RUNLIST_SECOND_PBDMA;
        if now & !self.old_second != 0 {
            self.old_second |= now;
            self.going.tell(format_args!(
                "NOTE: events of the second PBDMA, which gets nothing of ours: {}",
                Explained(events, now)
            ));
            for register in of_second.into_iter().flatten() {
                self.tell(&[register])?;
            }
        }
        Ok(())
    }

    /// Clear old memory faults, so that a new one shows.
    fn clear_faults(&mut self) -> Result<(), Failure> {
        let Some(state) = self.ask(regs::FAULT_STATE)? else {
            return Ok(());
        };
        let old = state & regs::FAULTS_CLEARABLE;
        if old != 0 {
            self.going.tell(format_args!(
                "NOTE: an old memory fault, cleared: {}",
                Explained(regs::FAULT_STATE, state)
            ));
            self.put(regs::FAULT_CLEAR, old)?;
            self.see(regs::FAULT_CLEAR, old, 0)?;
        }
        // Nobody can clear these, and there is no fault buffer.
        self.old_faults = state & regs::FAULT_BUFFER_ERRORS;
        Ok(())
    }

    /// The channel's memory, checked where it lies, and the GPU's own copies of
    /// old page tables forgotten.
    fn make_memory(&mut self, choice: Choice) -> Result<(), Failure> {
        self.serve()?;
        let seed = self.going.board.now();
        let source = match choice.case {
            Case::High => Some(
                self.going
                    .board
                    .high()
                    .and_then(|high| high.take_source())
                    .ok_or(Failure::Channel("there is no high memory for its source"))?,
            ),
            _ => None,
        };
        let contents = Contents::new(seed);
        let region = self.going.board.region().ok_or(Failure::NoMemory)?;
        let inside = (region.base(), region.base() + super::region::SIZE);
        let built = build(region, source, contents, choice.form).map_err(Failure::Channel)?;
        let rest = region.rest();
        self.serve()?;
        let board = &mut *self.going.board;
        // Zeros from the start. They must not come out of a cache later.
        board.clean_and_invalidate(rest);
        let memory = CheckedChannel::check(built, contents, choice.form, inside, |piece| {
            board.clean_and_invalidate(piece);
        })
        .map_err(Failure::ChannelMemory)?;
        self.serve()?;
        for (piece, name) in memory.each().into_iter().zip(super::channel::NAMES) {
            self.going.tell(format_args!(
                "memory for the channel: {name} {:#x}, {:#x} bytes",
                piece.address(),
                piece.length()
            ));
        }
        let [own, of_bar2] = memory.roots();
        self.going.tell(format_args!(
            "page tables {own:#x}, those of BAR2 {of_bar2:#x}. All checked in memory"
        ));

        self.going.next(format_args!(
            "write {:#08x}: memory flush. Then twice {:#08x} and {:#08x}: forget old page tables",
            regs::MEMORY_FLUSH.offset(),
            regs::TABLES_ROOT.offset(),
            regs::TABLES_FORGET.offset()
        ))?;
        acr::flush(self.window, self.going, regs::MEMORY_FLUSH)?;
        let (unit, limit) = (regs::MMU_STATE, regs::MMU_MS);
        for of_bar2 in [false, true] {
            let room = |value| value & regs::MMU_ROOM != 0;
            self.until(unit, limit, room)?;
            self.going.check()?;
            self.window.forget_channel_tables(&memory, of_bar2)?;
            let done = |value| value & regs::MMU_DONE != 0;
            let (took, late) = self.until(unit, limit, done)?;
            self.going.tell(format_args!(
                "old page tables are forgotten after {took} us{}",
                if late { ", LATE" } else { "" }
            ));
        }
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}: where BAR2's instance block is",
            regs::BAR2_BLOCK.offset()
        ))?;
        self.tell(&[regs::BAR2_BLOCK])?;
        let value = self.window.bind_bar2(&memory)?;
        self.was_put(regs::BAR2_BLOCK, value)?;
        self.see(regs::BAR2_BLOCK, u32::MAX, value)?;
        self.until(regs::BAR_STATE, regs::BAR2_MS, |value| {
            value & regs::BAR2_BUSY == 0
        })?;
        self.memory = Some(memory);
        self.pmu.settle(self.window, self.going)
    }

    /// Give the GPU the runlist, and enable the channel.
    fn submit(&mut self) -> Result<Submitted, Failure> {
        self.serve()?;
        let region = self.going.board.region().ok_or(Failure::NoMemory)?;
        let once = region
            .take_channel()
            .ok_or(Failure::Channel("there was one in this boot already"))?;
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        let state = host.runlist(regs::RUNLIST_SUBMITTED);
        let channel = host.channel();
        self.going.next(format_args!(
            "submit the runlist: write {:#08x} and the two before it. From here the GPU knows the \
             channel",
            host.runlist(regs::RUNLIST_SUBMIT).offset()
        ))?;
        self.reached = Reached::Submit;
        self.window.name_runlist(host, memory)?;
        // Not with an address that may not have got there.
        self.pmu.settle(self.window, self.going)?;
        let submitted = self.window.submit(once, host)?;
        self.reached = Reached::Submitted;
        self.took[0] = self.until_submitted(state)?;
        let (events, more) = {
            let host = self.host()?;
            let events = host.runlist(regs::RUNLIST_EVENTS);
            (events, host.runlist(regs::RUNLIST_STATE))
        };
        match self.ask(events)? {
            Some(value) if value >> regs::RUNLIST_BAD_GROUP_BIT & 1 == 1 => {
                return Err(Failure::Event(events, value));
            }
            _ => {}
        }
        self.tell(&[more])?;
        self.going.next(format_args!(
            "enable the channel: write {:#08x}",
            channel.offset()
        ))?;
        self.put(channel, regs::CHANNEL_ENABLE)?;
        self.becomes(channel, regs::CHANNEL_ENABLED, regs::CHANNEL_ENABLED)?;
        Ok(submitted)
    }

    fn until_submitted(&mut self, state: Register) -> Result<u64, Failure> {
        let done = |value: u32| value >> regs::SUBMIT_PENDING_BIT & 1 == 0;
        let (took, late) = self.until(state, regs::SUBMIT_MS, done)?;
        if late {
            let last = self.window.read_quietly(state).ok();
            return Err(Failure::NeverThere(state, last, regs::SUBMIT_MS));
        }
        self.going
            .tell(format_args!("the GPU has taken the list after {took} us"));
        Ok(took)
    }

    /// What may have gone wrong while the channel runs. Only real answers
    /// count.
    fn trouble(&mut self) -> Result<(), Failure> {
        let host = self.host()?;
        let all = [
            (host.pbdma(regs::PBDMA_EVENTS_0), u32::MAX),
            (host.pbdma(regs::PBDMA_EVENTS_1), u32::MAX),
            (host.copy(regs::COPY_EVENTS), u32::MAX),
            (
                regs::FAULT_STATE,
                (regs::FAULTS_CLEARABLE | regs::FAULT_BUFFER_ERRORS) & !self.old_faults,
            ),
            (host.runlist(regs::RUNLIST_EVENTS), regs::RUNLIST_ERRORS),
            (
                host.runlist(regs::ENGINE_STATUS),
                1 << regs::ENGINE_FAULTED_BIT,
            ),
        ];
        // A flag from before says that a write was refused, and `ask` would
        // clear it. An event says more, so it goes first.
        let before = self.pmu.settle(self.window, self.going);
        for (register, errors) in all {
            match self.ask(register)? {
                Some(value) if value & errors != 0 => {
                    return Err(Failure::Event(register, value));
                }
                _ => {}
            }
        }
        before
    }

    /// Fill the ring by one entry, ring the doorbell, and wait for the mark
    /// that this must leave.
    fn stage(&mut self, submitted: &Submitted, which: u32, choice: Choice) -> Result<(), Failure> {
        let name = ["A", "B"][which as usize];
        let what = ["only leave a mark", "copy, then leave a mark"][which as usize];
        self.serve()?;
        self.going.next(format_args!(
            "ring the doorbell {:#08x}. Stage {name}: {what}",
            regs::DOORBELL.offset()
        ))?;
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let line = memory.shared_line().ok_or(NO_MEMORY)?;
        let mark = memory.mark_line(which as usize).ok_or(NO_MEMORY)?;
        let number = memory.number(which as usize).ok_or(NO_MEMORY)?;
        // The chip writes to this line, too.
        self.going.board.clean_and_invalidate(line);
        if which == 1 && choice.case == Case::NotCleaned {
            // From here to the doorbell no line on serial and no other memory,
            // so that what is only in the caches stays there.
            memory.write_over_source();
        }
        memory.fill_ring_up_to(which + 1).ok_or(NO_MEMORY)?;
        self.going.board.clean_and_invalidate(line);
        self.window.ring(submitted)?;

        let mut looks = 0;
        let ended = self.wait(regs::MARK_MS, |step| {
            step.going.board.clean_and_invalidate(mark);
            let memory = step.memory.as_ref().ok_or(NO_MEMORY)?;
            match memory.mark(which as usize) {
                Some(value) if value == number => return Ok(Some(())),
                Some(0) => {}
                other => return Err(Failure::WrongMark(name, other.unwrap_or(0), number)),
            }
            looks += 1;
            if looks % LOOKS_PER_TROUBLE == 0 {
                step.trouble()?;
            }
            Ok(None)
        })?;
        self.going.board.clean_and_invalidate(line);
        let get = self.memory.as_ref().and_then(CheckedChannel::read_up_to);
        match ended {
            Ended { found: None, .. } => {
                return Err(Failure::NoMark(name, regs::MARK_MS, get.unwrap_or(0)));
            }
            Ended {
                late: true, took, ..
            } => return Err(Failure::LateMark(name, took)),
            Ended { took, .. } => {
                self.took[1 + which as usize] = took;
                if which == 1 {
                    // The next line would give the engine time to end.
                    return Ok(());
                }
                self.going.tell(format_args!(
                    "mark {name} is there after {took} us. The channel's page says it has read {} \
                     entries",
                    get.unwrap_or(0)
                ));
            }
        }
        self.trouble()?;
        self.pmu.settle(self.window, self.going)
    }

    /// Right after mark B, before any line: is everything there?
    fn first_comparison(&mut self, choice: Choice) -> Result<(), Failure> {
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        self.going.board.clean_and_invalidate(memory.target());
        let at_once = judge(memory, choice);
        let took = self.took[2];
        self.going.tell(format_args!(
            "mark B is there after {took} us. The target then: {}",
            if at_once.is_ok() {
                "all 65536 bytes are right"
            } else {
                "NOT RIGHT"
            }
        ));
        at_once.map(drop)?;
        self.trouble()?;
        self.pmu.settle(self.window, self.going)
    }

    /// Whether our group has left a PBDMA or an engine. `is_engine`: for an
    /// engine, "switching" may still mean that it has not begun to save.
    pub fn is_gone(value: u32, is_engine: bool) -> bool {
        let now = value & regs::GROUP_MASK == regs::CHANNEL_NUMBER;
        let next = value >> regs::NEXT_GROUP_SHIFT & regs::GROUP_MASK == regs::CHANNEL_NUMBER;
        match value >> regs::STATE_SHIFT & regs::STATE_MASK {
            regs::STATE_LOADED | regs::STATE_SAVING => !now,
            regs::STATE_LOADING => !next,
            regs::STATE_SWITCHING => !is_engine && !now && !next,
            regs::STATE_EMPTY => true,
            // No state that we know, so it may have our group.
            _ => false,
        }
    }

    /// Take the channel off after both stages, as NVIDIA's driver does.
    fn stop(&mut self) -> Result<(), Failure> {
        self.serve()?;
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        let channel = host.channel();
        let preempt = host.runlist(regs::RUNLIST_PREEMPT);
        let status = [
            (host.pbdma(regs::PBDMA_SCHEDULE), false),
            (host.runlist(regs::ENGINE_STATUS), true),
        ];
        let events = [regs::PBDMA_EVENTS_0, regs::PBDMA_EVENTS_1].map(|r| host.pbdma(r));
        let state = host.runlist(regs::RUNLIST_SUBMITTED);
        self.going.next(format_args!(
            "disable the channel, {:#08x}, and take it off, {:#08x}",
            channel.offset(),
            preempt.offset()
        ))?;
        self.put(channel, regs::CHANNEL_DISABLE)?;
        self.becomes(channel, regs::CHANNEL_ENABLED, 0)?;
        self.put(preempt, regs::PREEMPT_GROUP)?;
        let mut event = None;
        let mut last = [None; 2];
        let mut errors = [0; 2];
        let ended = self.wait(regs::PREEMPT_MS, |step| {
            let mut gone = true;
            let each = status.into_iter().zip(&mut last).zip(&mut errors);
            for (((register, is_engine), last), errors) in each {
                let value = step.window.read_unjudged(register)?;
                *last = answered(register, value).ok();
                *errors += u32::from(last.is_none());
                gone &= last.is_some_and(|value| Self::is_gone(value, is_engine));
            }
            for register in events {
                // One that waits keeps the PBDMA from letting go.
                if let Some(value) = step.ask(register)?.filter(|value| *value != 0) {
                    event = event.or(Some((register, value)));
                    step.window.write_quietly(register, value)?;
                }
            }
            Ok(gone.then_some(()))
        })?;
        self.took[3] = ended.took;
        if ended.found.is_none() || ended.late {
            return Err(Failure::NotStopped(last));
        }
        if let Some((register, value)) = event {
            return Err(Failure::Event(register, value));
        }
        for ((register, _), errors) in status.into_iter().zip(errors) {
            self.forgive(register, errors)?;
        }
        self.going
            .tell(format_args!("the channel is off after {} us", ended.took));
        let value = self.read(channel)?;
        self.going
            .tell(format_args!("{}", Explained(channel, value)));
        if value & (regs::CHANNEL_PBDMA_FAULTED | regs::CHANNEL_ENGINE_FAULTED) != 0 {
            // It would be gone with the next write.
            return Err(Failure::Event(channel, value));
        }
        self.put(channel, regs::CHANNEL_CLEAR)?;
        self.becomes(channel, regs::CHANNEL_IN_USE, 0)?;
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        self.going.next(format_args!(
            "submit an empty runlist: write {:#08x}",
            host.runlist(regs::RUNLIST_SUBMIT).offset()
        ))?;
        self.window.submit_nothing(host)?;
        self.until_submitted(state)?;
        self.trouble()?;
        self.pmu.settle(self.window, self.going)
    }

    /// Look at all of the channel's memory, however the step went. Goes on when
    /// no more work is permitted.
    fn look_after(&mut self, choice: Choice, passed: bool) -> Result<(), (Failure, End)> {
        let _ = self.going.board.boundary();
        if self.reached < Reached::Memory {
            // The GPU got no address in this step.
            return look_for_strays(self.going.board, None, "the memory handed out so far");
        }
        bring_out(self.window, self.going)?;
        let board = &mut *self.going.board;
        let _ = board.boundary();
        let Some(memory) = &self.memory else {
            return look_for_strays(board, None, "the memory handed out so far");
        };
        for piece in memory.each().map(|piece| piece.memory()) {
            board.clean_and_invalidate(piece);
            let _ = board.boundary();
        }
        for tables in memory.tables() {
            board.clean_and_invalidate(tables);
        }
        let (after, unchanged) = memory.after();
        let _ = board.boundary();
        let [first, second] = after.buffer.map(Option::unwrap_or_default);
        match after.buffer_changed {
            None => board.say(format_args!("the method buffer is all zero")),
            Some(at) => board.say(format_args!(
                "NOTE: the chip has written to the method buffer, first at byte {at:#x}. It \
                 begins with {first:#x} {second:#x}. That may be its own affair"
            )),
        }
        let _ = board.boundary();
        if let Some(at) = after.user {
            board.say(format_args!(
                "NOTE: the channel's own page has changed at byte {at:#x}, where we know no use"
            ));
        }
        let get = after.get.unwrap_or(0);
        board.say(format_args!(
            "the channel's page says it has read {get} entries of its ring{}",
            if passed && get != 2 {
                ". NOTE: that should be 2"
            } else {
                ""
            }
        ));
        let _ = board.boundary();
        let copied = judge(memory, choice);
        if !passed {
            match (&copied, memory.target_difference(What::Untouched)) {
                (Ok(_), _) if self.reached == Reached::Compare => board.say(format_args!(
                    "the target: the copy is complete NOW. It ended after its mark, so mark B is no \
                     proof of its end"
                )),
                (Ok(_), _) => board.say(format_args!("the target: the copy is complete")),
                (_, None) => board.say(format_args!("the target: not one byte was copied")),
                (Err(why), _) => board.say(format_args!("the target: {why}")),
            }
        }
        let _ = board.boundary();
        let strays = look_for_strays(board, None, "the channel's memory");
        let _ = board.boundary();
        // Something beside our memory counts most, then a structure, then the
        // copy.
        let changed = unchanged.map_err(Failure::ChannelMemory).err();
        let copied = copied.err().filter(|_| passed).map(|why| match why {
            Failure::Copied(what, at) => Failure::CopiedLater(what, at),
            other => other,
        });
        for why in [changed, copied].into_iter().flatten() {
            if strays.is_ok() {
                return Err((why, STATE_UNKNOWN));
            }
            board.say(format_args!("also: {why}"));
        }
        strays
    }

    /// The last looks, and the answer.
    fn finish(&mut self, choice: Choice) -> Result<(), Failure> {
        let result = self.last_looks();
        if let Err(why) = result {
            self.report(why);
            return result;
        }
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        let answer = judge(memory, choice)?;
        let [submit, a, b, stop] = self.took;
        self.going.tell(format_args!(
            "times: submit {submit} us, mark A {a} us, mark B {b} us, stop {stop} us"
        ));
        self.going.tell(format_args!("THE COPY WORKS. {answer}"));
        Ok(())
    }

    /// Whatever they find, there is a report.
    fn last_looks(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.trouble()?;
        self.second_pbdma()?;
        let host = self.host()?;
        let refused = 1 << regs::RUNLIST_REFUSED_BIT;
        for (register, bits) in [
            (host.runlist(regs::RUNLIST_STATE), refused),
            (host.copy(regs::COPY_ERROR), regs::COPY_ERROR_MASK),
        ] {
            if let Some(value) = self.ask(register)?.filter(|value| value & bits != 0) {
                self.going.tell(format_args!(
                    "NOTE: AN ERROR WITHOUT AN EVENT, look at it before the next boot: {}",
                    Explained(register, value)
                ));
            }
        }
        self.pmu.settle(self.window, self.going)?;
        check_clocks(self.going)
    }
}

/// What a good copy says about the question of its case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Copied,
    /// None of the target's lines is what was only in the caches; some are,
    /// and how many; all are.
    CleaningNeeded,
    Mixed(usize),
    NotDecided,
    HighWorks,
}

impl fmt::Display for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Copied => f.write_str("Case 1: 65536 bytes are right"),
            Self::CleaningNeeded => f.write_str(
                "Case 2: the GPU reads memory and not the CPU's caches. Cleaning is needed, and \
                 stays",
            ),
            Self::Mixed(lines) => write!(
                f,
                "Case 2: {lines} of 1024 lines had left the caches in time, the others not. The \
                 GPU reads memory and not the CPU's caches. Cleaning is needed, and stays"
            ),
            Self::NotDecided => f.write_str(
                "Case 2: NOT DECIDED. The GPU got everything that was not cleaned: it sees the \
                 caches, or they were written out in time. Cleaning stays",
            ),
            Self::HighWorks => write!(
                f,
                "Case 3: high memory works, the GPU reads above {:#x}",
                regs::REGION_BELOW
            ),
        }
    }
}

/// Look at the target, which was cleaned and invalidated.
fn judge(memory: &CheckedChannel, choice: Choice) -> Result<Answer, Failure> {
    let start = memory.target().start();
    if choice.case == Case::NotCleaned {
        let (old, new, other) = memory.count_lines();
        return match (old, new, other) {
            (_, _, Some(line)) => Err(Failure::Copied("a line of 64 bytes", start + line as u64)),
            (_, 0, _) => Ok(Answer::CleaningNeeded),
            (0, ..) => Ok(Answer::NotDecided),
            _ => Ok(Answer::Mixed(new)),
        };
    }
    match memory.target_difference(What::First) {
        Some(at) => Err(Failure::Copied("a byte", start + at as u64)),
        None if choice.case == Case::High => Ok(Answer::HighWorks),
        None => Ok(Answer::Copied),
    }
}
