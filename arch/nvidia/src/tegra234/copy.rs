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

use alloc::boxed::Box;
use core::fmt;

use super::access::Submitted;
use super::acr::{self, bring_out, look_for_strays};
use super::channel::{build, Contents, What};
use super::channel_run::{self, Kind, NO_HOST, NO_MEMORY, ROUND_US};
use super::channel_walk::CheckedChannel;
use super::commands::Form;
use super::copy_report::{Explained, Reached};
use super::devices::{one, only_to_read, Devices, Engine, Host};
use super::programs::{check_clocks, Running};
use super::regs::{self, Unit};
use super::steps::{Board, End, Failure, Going, STATE_UNKNOWN};

const STEP_6_MS: u64 = 10_000;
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

/// What step 6 has that step 7 has not.
pub(super) struct Copying;

impl Kind for Copying {
    type Reached = Reached;
    type Memory = Box<CheckedChannel>;
    type Own = ();
    const PATIENT: bool = false;
}

pub(super) type Step<'a, 'b, B> = channel_run::Step<'a, 'b, B, Copying>;

#[inline(never)]
pub(super) fn copy<B: Board>(
    board: &mut B,
    gpu: Running<B::Registers>,
) -> Result<Running<B::Registers>, (Failure, End)> {
    let choice = board.choice();
    let going = &mut Going::new(board, STEP_6_MS);
    let Running {
        window,
        mut pmu,
        mut known,
    } = gpu;
    let mut window = window.for_step_6();
    going.tell(format_args!(
        "GPU step 6: the first copy, 64 KiB, once: {choice}. Any failure switches the board off"
    ));
    let mut step = Step::<B>::new(&mut window, &mut pmu, going, Reached::Look, ());
    let mut result = step.run(choice);
    if let Err(why) = result {
        step.report(why);
        if step.reached >= Reached::Submitted {
            // Before that the GPU knows no channel.
            step.stop_after_failure();
        }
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
        (Ok(()), Ok(())) => {
            known.copied = step.memory.take();
            Ok(Running {
                window: window.for_step_5(),
                pmu,
                known,
            })
        }
        (Ok(()), Err((why, end))) => Err((why, end)),
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            step.going.tell(format_args!("also: {too}"));
            // What was written elsewhere counts more than why the step ended.
            Err((why, end))
        }
    }
}

impl<B: Board> Step<'_, '_, B> {
    #[inline(never)]
    fn run(&mut self, choice: Choice) -> Result<(), Failure> {
        check_clocks(self.going)?;
        let engines = self.look()?;
        self.reached = Reached::Engines;
        self.prepare_engines(engines)?;
        self.reached = Reached::Memory;
        self.make_memory(choice)?;
        self.serve()?;
        let region = self.going.board.region().ok_or(Failure::NoMemory)?;
        let once = region
            .take_channel()
            .ok_or(Failure::Channel("there was one in this boot already"))?;
        let submitted = self.submit(once, [Reached::Submit, Reached::Submitted])?;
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

    /// Everything before the first write. Nothing is asked of the copy
    /// engines: they are in reset.
    #[inline(never)]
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

        let engine = Engine::Copy(engine);
        self.window.may_use_runlist(&engine);
        let (values, second) = self.look_at_runlist(&engine)?;
        let of_graphics = match devices.graphics_runlist() {
            Some(number) => {
                let theirs = one(regs::RUNLIST_CHANNELS, number);
                let part = only_to_read(Unit::Runlist, theirs, regs::REGISTER_BYTES);
                self.window.may_only_read(part);
                self.ask(theirs)?
            }
            None => None,
        };
        let host = Host::new(engine, values, second, of_graphics)?;
        self.take_host(host)?;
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
    #[inline(never)]
    fn prepare_engines(&mut self, resets: u32) -> Result<(), Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}: all copy engines into reset and out of it, bits {resets:#x}. The first \
             change of this step",
            regs::ENGINES_SWITCH.offset()
        ))?;
        self.switch_engines(resets, false)?;
        self.switch_engines(resets, true)?;
        let engine = self
            .host
            .as_ref()
            .and_then(Host::copy_engine)
            .ok_or(NO_HOST)?;
        self.window.may_use_engine(engine);
        self.reached = Reached::EnginesOn;
        self.going.next(format_args!(
            "read the copy engine, {:#08x} and from {:#08x}",
            regs::COPY_PARTS.offset(),
            engine.copy(regs::COPY_STATUS).offset()
        ))?;
        let [bound, events, options] =
            [regs::COPY_BOUND, regs::COPY_EVENTS, regs::COPY_OPTIONS].map(|r| engine.copy(r));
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

    /// The channel's memory, checked where it lies, and the GPU's own copies of
    /// old page tables forgotten.
    #[inline(never)]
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
        for of_bar2 in [false, true] {
            self.forget(|window| window.forget_channel_tables(&memory, of_bar2))?;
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
        self.memory = Some(Box::new(memory));
        self.pmu.settle(self.window, self.going)
    }

    /// Fill the ring by one entry, ring the doorbell, and wait for the mark
    /// that this must leave.
    fn stage(
        &mut self,
        submitted: &Submitted,
        which: usize,
        choice: Choice,
    ) -> Result<(), Failure> {
        let name = ["A", "B"][which];
        let what = ["only leave a mark", "copy, then leave a mark"][which];
        self.serve()?;
        self.going.next(format_args!(
            "ring the doorbell {:#08x}. Stage {name}: {what}",
            regs::DOORBELL.offset()
        ))?;
        let (took, get) = self.ring_and_wait(submitted, which, name, |memory| {
            if which == 1 && choice.case == Case::NotCleaned {
                // From here to the doorbell no line on serial and no other
                // memory, so that what is only in the caches stays there.
                memory.write_over_source();
            }
        })?;
        if which == 1 {
            // The next line would give the engine time to end.
            return Ok(());
        }
        self.going.tell(format_args!(
            "mark {name} is there after {took} us. The channel's page says it has read {get} \
             entries"
        ));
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

    /// Look at all of the channel's memory, however the step went. Goes on when
    /// no more work is permitted.
    #[inline(never)]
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
    #[inline(never)]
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
        let engine = host.copy_engine().ok_or(NO_HOST)?;
        let refused = 1 << regs::RUNLIST_REFUSED_BIT;
        for (register, bits) in [
            (host.runlist(regs::RUNLIST_STATE), refused),
            (engine.copy(regs::COPY_ERROR), regs::COPY_ERROR_MASK),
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
