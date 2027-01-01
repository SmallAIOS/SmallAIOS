// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What steps 6 and 7 have in common: one channel on one runlist, from the
//! look at the runlist to the stop of the channel, with NVIDIA's program for
//! the PMU served in every wait.
//!
//! The two steps differ in the engine behind the runlist, in the channel's
//! memory, and in what they do before and after. That is their [`Kind`].

use alloc::boxed::Box;

use super::access::{answered, Submitted, Window};
use super::copy_report::Explained;
use super::devices::{Engine, Host};
use super::pmu::Pmu;
use super::region::{OneChannel, Ours};
use super::regs::{self, Register};
use super::steps::{Board, Failure, Going};

/// Between two looks at the PMU in a wait.
pub(super) const SERVE_US: u64 = 10_000;
/// Between two looks for a mark, and how many of them come between two looks at
/// what may have gone wrong.
pub(super) const MARK_ROUND_US: u64 = 100;
const LOOKS_PER_TROUBLE: u32 = 10;
pub(super) const ROUND_US: u64 = 100;

/// What is different in the two steps.
pub(super) trait Kind {
    /// How far the step has come.
    type Reached: Copy;
    /// The channel's memory, after a second reader has accepted it.
    type Memory: ChannelMemory;
    /// Whatever else the step remembers.
    type Own;
    /// Whether a register that must answer is asked more than once, and whether
    /// a flag of the PMU's is cleared before the step goes on.
    const PATIENT: bool;
}

/// What a step needs of its channel's memory while the channel runs. Only the
/// memory that a second reader has accepted has it.
pub(super) trait ChannelMemory {
    /// What the runlist register gets: an address in memory.
    fn runlist(&self) -> u64;
    /// The line of the channel's own page that both sides write.
    fn shared_line(&self) -> Option<Ours>;
    fn fill_ring_up_to(&mut self, entries: u32) -> Option<()>;
    /// How many entries the channel says it has read.
    fn read_up_to(&self) -> Option<u32>;
    /// The first or the second mark: its line, the number that must come, and
    /// what is there.
    fn mark_line(&self, which: usize) -> Option<Ours>;
    fn number(&self, which: usize) -> Option<u32>;
    fn mark(&self, which: usize) -> Option<u32>;
}

/// On the heap, because UEFI's stack is small.
impl<M: ChannelMemory> ChannelMemory for Box<M> {
    fn runlist(&self) -> u64 {
        (**self).runlist()
    }
    fn shared_line(&self) -> Option<Ours> {
        (**self).shared_line()
    }
    fn fill_ring_up_to(&mut self, entries: u32) -> Option<()> {
        (**self).fill_ring_up_to(entries)
    }
    fn read_up_to(&self) -> Option<u32> {
        (**self).read_up_to()
    }
    fn mark_line(&self, which: usize) -> Option<Ours> {
        (**self).mark_line(which)
    }
    fn number(&self, which: usize) -> Option<u32> {
        (**self).number(which)
    }
    fn mark(&self, which: usize) -> Option<u32> {
        (**self).mark(which)
    }
}

/// Registers that are looked at for trouble, or only tell more. One that gave
/// an error answer is told once and not asked again in this boot.
const MOST_SILENT: usize = 160;
/// No register has this offset.
const NOBODY: u32 = u32::MAX;

/// The step, with all it has so far.
pub(super) struct Step<'a, 'b, B: Board, K: Kind> {
    pub window: &'a mut Window<B::Registers>,
    pub pmu: &'a mut Pmu,
    pub going: &'a mut Going<'b, B>,
    pub reached: K::Reached,
    pub host: Option<Host>,
    pub memory: Option<K::Memory>,
    /// The offsets of those that do not answer.
    pub silent: [u32; MOST_SILENT],
    /// Since when every look has found the PMU closed.
    closed_at: Option<u64>,
    /// Step 10 measures the time between two looks after the PMU.
    pub gap: Option<Gap>,
    /// Errors of the fault buffers that were there before.
    old_faults: u32,
    /// Events of the runlist's second PBDMA that were there before, or were
    /// told.
    old_second: u32,
    /// How long the submit and the two marks took, and the stop.
    pub took: [u64; 4],
    pub own: K::Own,
}

/// How long nobody looked after the PMU, in microseconds, and where that was.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Gap {
    /// When somebody did so last.
    pub last: u64,
    /// Of all.
    pub longest: u64,
    /// Whether the step is at work itself: a launch, from its vector's copy to
    /// its results, or the looks at all memory with their lines.
    pub is_ours: bool,
    /// The number of the last launch, and looks since its end.
    pub launch: usize,
    looks: u32,
    /// The longest one while the step was not at work, the launch before it, and
    /// which look after that launch ended it.
    pub outside: (u64, usize, u32),
}

impl Gap {
    pub fn from(now: u64) -> Self {
        Self {
            last: now,
            ..Self::default()
        }
    }

    pub fn launch_begins(&mut self, number: usize) {
        (self.is_ours, self.launch, self.looks) = (true, number, 0);
    }

    pub fn looked(&mut self, took: u64, now: u64) {
        self.last = now;
        self.longest = self.longest.max(took);
        if self.is_ours {
            return;
        }
        self.looks += 1;
        if took > self.outside.0 {
            self.outside = (took, self.launch, self.looks);
        }
    }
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

pub(super) const NO_HOST: Failure = Failure::Channel("its runlist is not known");
pub(super) const NO_MEMORY: Failure = Failure::Channel("its memory was not made");

impl<'a, 'b, B: Board, K: Kind> Step<'a, 'b, B, K> {
    pub fn new(
        window: &'a mut Window<B::Registers>,
        pmu: &'a mut Pmu,
        going: &'a mut Going<'b, B>,
        reached: K::Reached,
        own: K::Own,
    ) -> Self {
        Self {
            window,
            pmu,
            going,
            reached,
            host: None,
            memory: None,
            silent: [NOBODY; MOST_SILENT],
            closed_at: None,
            gap: None,
            old_faults: 0,
            old_second: 0,
            took: [0; 4],
            own,
        }
    }

    pub fn is_silent(&self, register: Register) -> bool {
        self.silent.contains(&register.offset())
    }

    /// Not asked again in this step.
    pub fn remember_silent(&mut self, register: Register) {
        if let Some(free) = self.silent.iter_mut().find(|place| **place == NOBODY) {
            *free = register.offset();
        }
    }

    /// Look after the PMU. At least every 100 ms.
    pub fn serve(&mut self) -> Result<(), Failure> {
        if let Some(gap) = &mut self.gap {
            let took = self.going.since(gap.last);
            gap.looked(took, self.going.board.now());
        }
        let open = self.pmu.attend(self.window, self.going)?;
        if let Some(open) = &open {
            self.closed_at = None;
            self.pmu.messages_if_any(self.window, self.going, open)?;
        }
        if K::PATIENT && self.pmu.may_have_left_a_flag() {
            // Now it is the PMU's. After the next write it could be that one's.
            self.pmu.settle(self.window, self.going)?;
        }
        if open.is_some() {
            return Ok(());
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
        look: impl FnMut(&mut Self) -> Result<Option<T>, Failure>,
    ) -> Result<Ended<T>, Failure> {
        self.wait_by(limit_ms, MARK_ROUND_US, look)
    }

    /// The same with so many microseconds between two looks.
    pub fn wait_by<T>(
        &mut self,
        limit_ms: u64,
        round: u64,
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
                self.going.pause(round);
            }
            self.serve()?;
        }
    }

    pub fn host(&self) -> Result<&Host, Failure> {
        self.host.as_ref().ok_or(NO_HOST)
    }

    /// Read a register that the step needs, and print it.
    pub fn need(&mut self, register: Register) -> Result<u32, Failure> {
        let value = if K::PATIENT {
            self.read(register)?
        } else {
            self.window.read_quietly(register)?
        };
        self.going
            .tell(format_args!("{}", Explained(register, value)));
        Ok(value)
    }

    /// Read what the runlist says about its channels, doorbell and PBDMAs, and
    /// nothing else of it yet.
    pub fn look_at_runlist(&mut self, engine: &Engine) -> Result<([u32; 3], Option<u32>), Failure> {
        self.going.next(format_args!(
            "read the runlist of this engine, from {:#08x}",
            engine.runlist(regs::RUNLIST_CONFIG).offset()
        ))?;
        let channels = self.need(engine.runlist(regs::RUNLIST_CHANNELS))?;
        let doorbell = self.need(engine.runlist(regs::RUNLIST_DOORBELL))?;
        let pbdma = self.need(engine.runlist(regs::RUNLIST_PBDMA))?;
        let second = self.ask(engine.runlist(regs::RUNLIST_PBDMA_2))?;
        Ok(([channels, doorbell, pbdma], second))
    }

    /// Take this runlist, if nobody uses it.
    pub fn take_host(&mut self, host: Host) -> Result<(), Failure> {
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
        self.tell(&more)
    }

    /// Clear what is left over, and set what all drivers set.
    ///
    /// None of these registers has answered on our board before, and what they
    /// read decides nothing: without an answer they are written all the same.
    pub fn prepare_runlist(&mut self) -> Result<(), Failure> {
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
    pub fn second_pbdma(&mut self) -> Result<(), Failure> {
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

    /// Make the GPU forget one set of page tables, by `forget`.
    pub fn forget(
        &mut self,
        forget: impl FnOnce(&mut Window<B::Registers>) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let (unit, limit) = (regs::MMU_STATE, regs::MMU_MS);
        self.until(unit, limit, |value| value & regs::MMU_ROOM != 0)?;
        self.going.check()?;
        forget(self.window)?;
        let (took, late) = self.until(unit, limit, |value| value & regs::MMU_DONE != 0)?;
        self.going.tell(format_args!(
            "old page tables are forgotten after {took} us{}",
            if late { ", LATE" } else { "" }
        ));
        Ok(())
    }

    /// Give the GPU the runlist, and enable the channel.
    /// `reached` has the names for just before and right after.
    pub fn submit(
        &mut self,
        once: OneChannel,
        reached: [K::Reached; 2],
    ) -> Result<Submitted, Failure> {
        let host = self.host.as_ref().ok_or(NO_HOST)?;
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        let state = host.runlist(regs::RUNLIST_SUBMITTED);
        let channel = host.channel();
        self.going.next(format_args!(
            "submit the runlist: write {:#08x} and the two before it. From here the GPU knows the \
             channel",
            host.runlist(regs::RUNLIST_SUBMIT).offset()
        ))?;
        self.reached = reached[0];
        self.window.name_runlist(host, memory)?;
        // Not with an address that may not have got there.
        self.pmu.settle(self.window, self.going)?;
        let submitted = self.window.submit(once, host)?;
        self.reached = reached[1];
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

    /// Fill the ring by one entry, ring the doorbell, and wait for the mark
    /// that this must leave. `last` is what else must come right before the
    /// doorbell. Returns the microseconds, and how many entries the channel
    /// says it has read.
    pub fn ring_and_wait(
        &mut self,
        submitted: &Submitted,
        which: usize,
        name: &'static str,
        last: impl FnOnce(&mut K::Memory),
    ) -> Result<(u64, u32), Failure> {
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let line = memory.shared_line().ok_or(NO_MEMORY)?;
        let mark = memory.mark_line(which).ok_or(NO_MEMORY)?;
        let number = memory.number(which).ok_or(NO_MEMORY)?;
        // The chip writes to this line, too.
        self.going.board.clean_and_invalidate(line);
        last(memory);
        memory.fill_ring_up_to(which as u32 + 1).ok_or(NO_MEMORY)?;
        self.going.board.clean_and_invalidate(line);
        self.window.ring(submitted)?;

        let mut looks = 0;
        let ended = self.wait(regs::MARK_MS, |step| {
            step.going.board.clean_and_invalidate(mark);
            let memory = step.memory.as_ref().ok_or(NO_MEMORY)?;
            match memory.mark(which) {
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
        let get = self.memory.as_ref().and_then(K::Memory::read_up_to);
        let get = get.unwrap_or(0);
        match ended {
            Ended { found: None, .. } => Err(Failure::NoMark(name, regs::MARK_MS, get)),
            Ended {
                late: true, took, ..
            } => Err(Failure::LateMark(name, took)),
            Ended { took, .. } => {
                self.took[1 + which] = took;
                Ok((took, get))
            }
        }
    }

    pub fn until_submitted(&mut self, state: Register) -> Result<u64, Failure> {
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
    pub fn trouble(&mut self) -> Result<(), Failure> {
        let host = self.host()?;
        let all = [
            (host.pbdma(regs::PBDMA_EVENTS_0), u32::MAX),
            (host.pbdma(regs::PBDMA_EVENTS_1), u32::MAX),
            host.engine().events(),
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
    pub fn stop(&mut self) -> Result<(), Failure> {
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
}
