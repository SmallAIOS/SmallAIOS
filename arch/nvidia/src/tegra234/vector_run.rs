// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 8: our first two kernels, on the channel of step 7. That channel
//! exists once in a boot, so step 8 begins when step 7 has seen both marks, and
//! before the channel is taken off.
//!
//! 1. `vector_add` once, then a look at all memory.
//! 2. `vector_add` 100 times, each time from another place to another place.
//! 3. `write_last` once and then 99 times, as soon as its pace is known for
//!    about 20 ms: it writes only at its very end, so a report that comes too
//!    early shows.
//!
//! **One launch at a time.** The next one is prepared only after the results of
//! the last were compared, and only if the work gate takes new work.
//!
//! **Memory decides:** marks and results. Error words can only take a pass
//! away, and only those that have answered.

use super::access::{answered, Submitted};
use super::channel_run::{ChannelMemory, Ended, MARK_ROUND_US, NO_MEMORY};
use super::compute::{inside, Step};
use super::context_report::Reached;
use super::context_walk::Outside;
use super::copy_report::Explained;
use super::finish::{finish, Hands};
use super::launch::place_of;
use super::launch_times::Lap;
use super::launch_walk::{time_of, CheckedLaunch, Notes};
use super::region::Ours;
use super::regs::{self, Register};
use super::steps::{check_guards, Board, Failure};
use super::vector::{number, warp_error, Bits, Pace, Right, Task, Wrong};
use super::vector::{FIRST_ROUNDS, LAUNCHES, MANY};

/// For one launch, and for all of step 8.
const LAUNCH_MS: u64 = 1000;
const STEP_8_MS: u64 = 30_000;
/// Between two looks at a result.
const SECOND_LOOK_US: u64 = 5000;
/// For how many looks a result that is not right may still become right: 250 ms.
/// The longest `write_last` must have ended by then.
const LATER_LOOKS: u32 = 50;
/// A report that comes too early shows only if the kernel is still at work at
/// the first look at its results. So much longer than any other launch must the
/// long ones take in the mean, or that is told.
const LONG_ENOUGH_US: u64 = 5000;
/// Changed words of descriptors that one look tells with their values.
const WORDS_TOLD: u32 = 8;
/// A line on serial takes long, so there is one for so many launches.
const LAUNCHES_PER_LINE: usize = 25;
/// How many looks for a mark come between two looks at what may have gone wrong.
const LOOKS_PER_TROUBLE: u32 = 10;

/// The error words of the SMs, two for each, and the bits that name an error:
/// of the first the low half, and of the second those that the SM is told to
/// report. If none of these was set before the first launch, none may be later.
/// The other bits are only told.
const SM_WORDS: [(Register, u32); 4] = [
    (regs::WARP_ERROR_0, regs::WARP_ERROR_MASK),
    (regs::WARP_ERROR_1, regs::WARP_ERROR_MASK),
    (regs::SM_ERROR_0, regs::SM_ERRORS_MORE),
    (regs::SM_ERROR_1, regs::SM_ERRORS_MORE),
];
const TPCS: usize = regs::TPC_COUNT as usize;

/// What they were before the first launch. None: no answer, so it is left out.
#[derive(Debug, Clone, Copy)]
pub(super) struct SmWords([[Option<u32>; TPCS]; SM_WORDS.len()]);

impl SmWords {
    pub const NONE: Self = Self([[None; TPCS]; SM_WORDS.len()]);

    fn not_seen(&self) -> usize {
        self.0
            .iter()
            .flatten()
            .filter(|word| word.is_none())
            .count()
    }
}

/// How long the launches of a part took, in microseconds from right before the
/// doorbell to the first look that has found the mark.
#[derive(Debug, Clone, Copy)]
pub(super) struct Times {
    pub least: u64,
    pub most: u64,
    pub sum: u64,
    pub count: u64,
}

impl Times {
    pub const NONE: Self = Self {
        least: u64::MAX,
        most: 0,
        sum: 0,
        count: 0,
    };

    pub fn add(&mut self, took: u64) {
        self.least = self.least.min(took);
        self.most = self.most.max(took);
        self.sum += took;
        self.count += 1;
    }

    pub fn mean(&self) -> u64 {
        self.sum / self.count.max(1)
    }
}

/// The finish sequence on the window. After every error the launch counts as
/// still running.
pub(super) struct OnTheWindow<'x, 'a, 'b, B: Board> {
    pub step: &'x mut Step<'a, 'b, B>,
    /// Which launch, counted from 0.
    pub launch: usize,
    /// The board's count right before the doorbell.
    pub rung: u64,
    /// Microseconds between two looks for the mark.
    pub round: u64,
    pub took: u64,
    /// Flushes of this launch so far.
    pub flushed: usize,
}

impl<B: Board> Hands for OnTheWindow<'_, '_, '_, B> {
    type Failure = Failure;

    fn wait_for(&mut self, mark: Ours, number: u32) -> Result<(), Failure> {
        let launch = self.launch;
        let which = regs::LAUNCH_ENTRY + place_of(launch);
        let wrong = |why| Failure::Launch(launch as u32 + 1, why);
        let line = {
            let memory = self.step.memory.as_ref().ok_or(NO_MEMORY)?;
            // The same place by the channel's own count, or it is another mark.
            let line = memory.mark_line(which).filter(|line| *line == mark);
            line.ok_or(wrong(Wrong::Asked("its mark is not where it should be")))?
        };
        let mut looks = 0;
        // As often for every round: what is looked at takes the CPU's time.
        let looks_per_trouble = LOOKS_PER_TROUBLE * (MARK_ROUND_US / self.round) as u32;
        let ended = self.step.wait_by(LAUNCH_MS, self.round, |step| {
            step.going.board.clean_and_invalidate(line);
            let memory = step.memory.as_ref().ok_or(NO_MEMORY)?;
            match memory.mark(which) {
                Some(value) if value == number => return Ok(Some(())),
                Some(0) => {}
                other => {
                    let value = other.unwrap_or(0);
                    return Err(wrong(Wrong::WrongMark(value, number)));
                }
            }
            looks += 1;
            if looks % looks_per_trouble == 0 {
                step.trouble()?;
            }
            Ok(None)
        })?;
        match ended {
            Ended { found: None, .. } => {
                let get = self.step.entries_read()?;
                Err(wrong(Wrong::NoMark(LAUNCH_MS, get)))
            }
            Ended {
                late: true, took, ..
            } => Err(wrong(Wrong::LateMark(took))),
            Ended { .. } => {
                self.took = self.step.going.since(self.rung);
                self.step.lap(Lap::Mark);
                Ok(())
            }
        }
    }

    fn flush(&mut self, register: Register) -> Result<(), Failure> {
        if self.step.flush_counted(register)? > 1 {
            self.step.flush_was_busy(self.flushed);
        }
        self.step.lap(Lap::Flush(self.flushed));
        self.flushed += 1;
        Ok(())
    }

    fn invalidate(&mut self, memory: Ours) {
        self.step.going.board.clean_and_invalidate(memory);
    }
}

impl<B: Board> Step<'_, '_, B> {
    /// How many entries of its ring the channel says it has read. **Only to be
    /// told:** see [`Step::start`].
    fn entries_read(&mut self) -> Result<u32, Failure> {
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        let line = memory.shared_line().ok_or(NO_MEMORY)?;
        self.going.board.clean_and_invalidate(line);
        Ok(memory.read_up_to().unwrap_or(0))
    }

    pub(super) fn wrong(&self, why: Wrong) -> Failure {
        let begun = self.own.vector.as_ref().map_or(0, |vector| vector.begun());
        Failure::Launch(begun as u32, why)
    }

    /// Step 7 has passed as far as it can while its channel stays. From here on
    /// it is step 8, with a limit of its own.
    #[inline(never)]
    pub(super) fn begin_step_8(&mut self) -> Result<(), Failure> {
        check_guards(self.going.board)?;
        self.going.tell(format_args!(
            "GPU step 7 of {} done. Its channel stays for step 8 and is taken off after it",
            self.own.limit
        ));
        self.own.number = 8;
        self.reached = Reached::FirstLaunch;
        self.going.renew(STEP_8_MS);
        self.going.tell(format_args!(
            "GPU step 8: our first kernels, {LAUNCHES} launches, one at a time. Any failure \
             switches the board off"
        ));
        Ok(())
    }

    /// All launches, with everything that is looked at between them.
    #[inline(never)]
    pub(super) fn run_kernels(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.first_sm_words()?;
        self.engine_is_well()?;
        self.new_error_words()?;

        self.going.next(format_args!(
            "ring the doorbell {:#08x} for launch 1 of {LAUNCHES}: vector_add, 1024 threads. The \
             first kernel of ours on this GPU",
            regs::DOORBELL.offset()
        ))?;
        let mut times = Times::NONE;
        times.add(self.launch(submitted, Task::Add { from: 0 })?);
        self.after_part("vector_add, the first time", &times, 0)?;

        self.reached = Reached::ManyLaunches;
        let mut times = Times::NONE;
        for from in 1..=MANY {
            self.announce("vector_add", from - 1)?;
            times.add(self.launch(submitted, Task::Add { from })?);
        }
        self.after_part("vector_add, 100 times", &times, 1)?;
        let short = times.least;

        self.reached = Reached::LongLaunches;
        let first = Task::Last {
            rounds: FIRST_ROUNDS,
        };
        self.announce("write_last", 0)?;
        let took = self.launch(submitted, first)?;
        let mut pace = Pace::of(FIRST_ROUNDS, took);
        self.going.tell(format_args!(
            "write_last did {FIRST_ROUNDS} rounds in at most {took} us. The next ones do more, up \
             to about 20 ms each"
        ));
        let mut times = Times::NONE;
        let mut rounds = FIRST_ROUNDS;
        for count in 1..MANY {
            if count % LAUNCHES_PER_LINE == 0 {
                self.announce("write_last", count)?;
            }
            rounds = pace.next();
            let took = self.launch(submitted, Task::Last { rounds })?;
            pace.learn(rounds, took);
            times.add(took);
        }
        self.after_part("write_last, the 99 long ones", &times, 2 + MANY)?;
        self.going
            .tell(format_args!("the last write_last did {rounds} rounds"));
        if times.mean() < short + LONG_ENOUGH_US {
            self.going.tell(format_args!(
                "NOTE: in the mean they took less than {LONG_ENOUGH_US} us longer than the \
                 fastest vector_add. All results are right, but a report that comes too early \
                 might not have shown"
            ));
        }
        Ok(())
    }

    /// The line before some launches of a part, if it is time for one.
    fn announce(&mut self, program: &str, count: usize) -> Result<(), Failure> {
        if !count.is_multiple_of(LAUNCHES_PER_LINE) {
            return Ok(());
        }
        let last = (count + LAUNCHES_PER_LINE).min(MANY);
        self.going.next(format_args!(
            "ring the doorbell for {program}, launches {} to {last} of {MANY}",
            count + 1
        ))
    }

    /// One launch from its memory to the comparison of all its results. Returns
    /// the microseconds until its mark was seen.
    fn launch(&mut self, submitted: &Submitted, task: Task) -> Result<u64, Failure> {
        self.serve()?;
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let launch = vector.begun();
        let wrong = |why| Failure::Launch(launch as u32 + 1, why);
        let board = &mut *self.going.board;
        let ready = vector
            .prepare(task, memory, |piece| board.clean_and_invalidate(piece))
            .map_err(wrong)?;
        self.going.check()?;
        self.going.board.may_begin().map_err(Failure::NotAccepted)?;
        // Before the doorbell, so that no kernel looks faster than it is.
        let rung = self.going.board.now();
        self.start(submitted, &ready.launch)?;

        let result = ready.result();
        let mut hands = OnTheWindow {
            step: self,
            launch,
            rung,
            round: MARK_ROUND_US,
            took: 0,
            flushed: 0,
        };
        let finished = finish(&mut hands, ready.launch)?;
        let took = hands.took;
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        vector.ended(finished.into_idle());

        // At once, before anything else can take time.
        let first = vector.compare(result);
        if first.is_err() {
            let later = self.look_later(first, |step| step.compare_again(result));
            first_and_second(first, later).map_err(wrong)?;
        } else if matches!(task, Task::Last { .. }) {
            self.going.check()?;
            self.going.pause(SECOND_LOOK_US);
            let second = self.compare_again(result)?;
            first_and_second(first, second).map_err(wrong)?;
        }
        let vector = self.own.vector.as_ref().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        vector
            .look_beside(result, |piece| board.clean_and_invalidate(piece))
            .map_err(wrong)?;
        // A fault that left the results alone.
        self.trouble()?;
        Ok(took)
    }

    fn compare_again(&mut self, result: (usize, Right)) -> Result<Result<(), Wrong>, Failure> {
        let vector = self.own.vector.as_ref().ok_or(NO_MEMORY)?;
        let wrong = |why| Failure::Launch(vector.begun() as u32, why);
        let place = vector.result(result.0).map_err(wrong)?;
        self.going.board.clean_and_invalidate(place);
        Ok(vector.compare(result))
    }

    /// The step has failed: these results were not right. Whether they still
    /// become right says why. Another failure meanwhile ends only the looks,
    /// since the wrong results came first.
    #[inline(never)]
    pub(super) fn look_later(
        &mut self,
        first: Result<(), Wrong>,
        again: impl Fn(&mut Self) -> Result<Result<(), Wrong>, Failure>,
    ) -> Result<(), Wrong> {
        self.going.tell(format_args!(
            "these results are not right. Looking whether they still come"
        ));
        let mut last = first;
        for _ in 0..LATER_LOOKS {
            match self.wait_and_flush().and_then(|()| again(self)) {
                Ok(now) => last = now,
                Err(why) => {
                    self.going
                        .tell(format_args!("NOTE: no more looks at them: {why}"));
                    break;
                }
            }
            if last.is_ok() {
                break;
            }
        }
        last
    }

    fn wait_and_flush(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.going.pause(SECOND_LOOK_US);
        for register in [regs::MEMORY_FLUSH, regs::CACHE_FLUSH, regs::MEMORY_FLUSH] {
            self.flush(register)?;
        }
        Ok(())
    }

    /// The doorbell, only for a launch that was looked at.
    pub(super) fn start(
        &mut self,
        submitted: &Submitted,
        launch: &CheckedLaunch<'_>,
    ) -> Result<(), Failure> {
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let line = memory.shared_line().ok_or(NO_MEMORY)?;
        // The chip writes to this line, too: its count of entries read lies beside
        // our count of entries filled, by its own layout. The CPU writes back the
        // whole line. A count that the chip writes between these two lines of ours
        // is lost until its next one, so its page may name fewer entries than were
        // read. What the PBDMA's registers say is right.
        self.going.board.clean_and_invalidate(line);
        let entries = launch.entries();
        memory.fill_ring_up_to(entries).ok_or(NO_MEMORY)?;
        self.going.board.clean_and_invalidate(line);
        self.window.ring(submitted)?;
        self.own.rung += 1;
        Ok(())
    }

    /// The SMs' words before the first launch.
    #[inline(never)]
    fn first_sm_words(&mut self) -> Result<(), Failure> {
        self.pmu.settle(self.window, self.going)?;
        for (kind, (word, _)) in SM_WORDS.into_iter().enumerate() {
            for (tpc, register) in (0..regs::TPC_COUNT).map_while(|t| word.row(t)).enumerate() {
                let value = self.ask(register)?;
                self.own.sm_words.0[kind][tpc] = value;
            }
        }
        Ok(())
    }

    /// An SM that had no error before the first launch must still have none.
    #[inline(never)]
    fn judge_sm_words(&mut self) -> Result<(), Failure> {
        self.pmu.settle(self.window, self.going)?;
        for (kind, (word, errors)) in SM_WORDS.into_iter().enumerate() {
            for (tpc, register) in (0..regs::TPC_COUNT).map_while(|t| word.row(t)).enumerate() {
                let Some(first) = self.own.sm_words.0[kind][tpc] else {
                    continue;
                };
                match self.ask(register)? {
                    None => self.own.sm_words.0[kind][tpc] = None,
                    Some(now) if now & errors != 0 && first & errors == 0 => {
                        return Err(Failure::Event(register, now));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    /// The error words, and all memory of the channel and the launches.
    #[inline(never)]
    pub(super) fn look_after_part(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.tell_whether_idle("the last mark")?;
        self.judge_sm_words()?;
        self.engine_is_well()?;
        self.new_error_words()?;
        self.serve()?;
        let notes = self.look_at_channel_and_launches()?;
        self.serve()?;
        self.tell_notes(notes);
        Ok(())
    }

    /// After a part: the error words, all memory, and how long it took. `first`
    /// is its first launch.
    #[inline(never)]
    pub(super) fn after_part(
        &mut self,
        name: &str,
        times: &Times,
        first: usize,
    ) -> Result<(), Failure> {
        self.look_after_part()?;
        let Times {
            least, most, count, ..
        } = *times;
        self.going.tell(format_args!(
            "{name}: {count} of {count} right. From doorbell to mark {least} us at least, {} us in \
             the mean, {most} us at most",
            times.mean()
        ));
        self.tell_clock(first, count as usize)
    }

    /// What the channel must not change, and everything of the launches.
    fn look_at_channel_and_launches(&mut self) -> Result<Notes, Failure> {
        let before = self.roots_before();
        let inside = inside(self.going.board)?;
        let vector = self.own.vector.as_ref().ok_or(NO_MEMORY)?;
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        let mut clean = |piece| {
            board.clean_and_invalidate(piece);
            let _ = board.boundary();
        };
        let outside = Outside {
            inside,
            before: &before,
            work: vector.shown(),
        };
        memory
            .look_again(vector.begun(), outside, &mut clean)
            .map_err(Failure::ContextMemory)?;
        let begun = vector.begun() as u32;
        vector
            .look(memory, clean)
            .map_err(|why| Failure::Launch(begun, why))
    }

    /// How many descriptors have changed and in which words, and of each word
    /// that is new here the first launch with both values.
    #[inline(never)]
    fn tell_notes(&mut self, notes: Notes) {
        if notes.descriptors == 0 {
            return;
        }
        self.going.tell(format_args!(
            "NOTE: {} descriptors have changed after their launch, in these words: {}",
            notes.descriptors,
            Bits(notes.words)
        ));
        for _ in 0..WORDS_TOLD {
            let new = notes.words & !self.own.words_told;
            if new == 0 {
                break;
            }
            let word = new.trailing_zeros();
            self.own.words_told |= 1 << word;
            let vector = self.own.vector.as_ref();
            let Some(change) = vector.and_then(|vector| vector.changed_word(word as usize)) else {
                continue;
            };
            self.going.tell(format_args!(
                "NOTE: first in launch {}: word {word} was {:#010x}, now {:#010x}",
                change.launch + 1,
                change.written,
                change.now
            ));
        }
    }

    /// The times inside the reports. That they are nanoseconds is inferred, so
    /// they are only told.
    fn tell_clock(&mut self, first: usize, count: usize) -> Result<(), Failure> {
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let marks = &*memory.around(&[]).marks;
        // The wait has looked at each line in the moment when the GPU wrote it.
        // It ended with the number, and may have left an older time in the
        // CPU's cache.
        self.going.board.clean_and_invalidate(marks.memory());
        let marks = marks.view();
        let time = |launch| time_of(marks, launch).unwrap_or(0);
        let last = first + count.saturating_sub(1);
        // Marks of earlier ones are written over.
        let first = first.max((last + 1).saturating_sub(regs::MOST_LAUNCHES));
        let (from, to) = (time(first), time(last));
        let is_rising = (first..last).all(|launch| time(launch) < time(launch + 1));
        let is_there = (first..=last).all(|launch| time(launch) != 0);
        self.going.tell(format_args!(
            "the clock in their reports: {from:#x} in the first, {to:#x} in the last{}",
            if is_rising && is_there {
                ""
            } else {
                ". NOTE: it does not rise from each to the next"
            }
        ));
        Ok(())
    }

    /// After the stop, or after a failure: once more everything of the launches,
    /// as far as it is ours.
    #[inline(never)]
    pub(super) fn look_at_launches(&mut self, passed: bool) -> Result<(), Failure> {
        let Some(vector) = self.own.vector.as_ref() else {
            return Ok(());
        };
        let begun = vector.begun() as u32;
        let board = &mut *self.going.board;
        let mut clean = |piece| {
            board.clean_and_invalidate(piece);
            let _ = board.boundary();
        };
        let wrong = |why| Failure::Launch(begun, why);
        if !passed {
            // Of a launch that has failed nobody knows its own memory.
            let is_last = self.own.number == 8;
            let is_filled = self.reached > Reached::Numbers;
            vector.look_at_data(!is_last, &mut clean).map_err(wrong)?;
            if let Some(matrix) = self.own.matrix.as_ref().filter(|_| is_filled) {
                let mut parts = matrix.parts();
                parts
                    .try_for_each(|part| matrix.look_at_weights(part, &mut clean))
                    .and_then(|()| matrix.look_at_rest(&mut clean))
                    .map_err(wrong)?;
            }
            self.look_at_window(false)?;
            self.going.tell(format_args!(
                "what the kernels read, and all memory between their results, is as it was"
            ));
            return Ok(());
        }
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let notes = vector.look(memory, &mut clean).map_err(wrong)?;
        self.tell_notes(notes);
        self.look_at_matrix()?;
        self.look_at_window(true)?;
        self.going.tell(format_args!(
            "code, constants, inputs and results are as they must be"
        ));
        Ok(())
    }

    /// All marks are still there: those of the last launch at each place.
    #[inline(never)]
    pub(super) fn marks_are_there(&mut self) -> Result<(), Failure> {
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        // Or the CPU could see what the last wait has left in its cache.
        let marks = memory.around(&[]).marks.memory();
        self.going.board.clean_and_invalidate(marks);
        let begun = self.own.vector.as_ref().map_or(0, |vector| vector.begun());
        for launch in begun.saturating_sub(regs::MOST_LAUNCHES)..begun {
            let which = regs::LAUNCH_ENTRY + place_of(launch);
            let (now, wanted) = (memory.mark(which), number(launch));
            if now != Some(wanted) {
                let why = Wrong::WrongMark(now.unwrap_or(0), wanted);
                return Err(Failure::Launch(launch as u32 + 1, why));
            }
        }
        Ok(())
    }

    /// The end of a good step 8.
    pub(super) fn kernels_have_run(&mut self) {
        let not_seen = self.not_seen();
        self.going.tell(format_args!(
            "OUR KERNELS RUN ON THE GPU: {LAUNCHES} of {LAUNCHES} launches right, all results \
             compared. Error words not seen: {not_seen}"
        ));
    }

    pub(super) fn not_seen(&self) -> usize {
        self.own.errors.not_seen() + self.own.sm_words.not_seen()
    }

    /// For the report: the last launch, as far as its memory says something, and
    /// whether it had its time.
    pub(super) fn tell_last_launch(&mut self, why: Failure) {
        let Some(begun) = self.own.vector.as_ref().map(|vector| vector.begun()) else {
            return;
        };
        let Some(launch) = begun.checked_sub(1) else {
            return;
        };
        let is_rung = self.own.rung == begun;
        let which = regs::LAUNCH_ENTRY + place_of(launch);
        let board = &mut *self.going.board;
        let mark = self.memory.as_ref().map(|memory| {
            if let Some(line) = memory.mark_line(which) {
                board.clean_and_invalidate(line);
            }
            memory.mark(which).unwrap_or(0)
        });
        let clean = |piece| board.clean_and_invalidate(piece);
        let matrix = self.own.matrix.as_ref().filter(|matrix| matrix.begun() > 0);
        let last = match (matrix, &self.own.vector) {
            (Some(matrix), _) => matrix.last(clean),
            (None, Some(vector)) => vector.last(clean),
            (None, None) => None,
        };
        let all = LAUNCHES + matrix.map_or(0, |matrix| matrix.planned());
        self.going.tell(format_args!(
            "the last launch is number {begun} of {all}. Its mark: {:#010x}, wanted \
             {:#010x}",
            mark.unwrap_or(0),
            number(launch)
        ));
        if self.reached == Reached::Minute {
            self.tell_place(launch);
        }
        let is_given = self.tell_given(launch);
        if !is_rung {
            self.going.tell(format_args!(
                "its doorbell was not rung, so there can be neither mark nor results"
            ));
        } else if mark != Some(number(launch))
            && !matches!(why, Failure::Launch(..) | Failure::Event(..))
        {
            self.going.tell(format_args!(
                "it was still under way when the step ended for another reason"
            ));
        }
        if let Some((place, [a, b, c, d], wanted)) = last {
            self.going.tell(format_args!(
                "its first results, at GPU address {place:#x}: {a:#010x} {b:#010x} {c:#010x} \
                 {d:#010x}"
            ));
            match wanted {
                Some([e, f, g, h]) => self.going.tell(format_args!(
                    "wanted {e:#010x} {f:#010x} {g:#010x} {h:#010x}, and before the launch it was \
                     {:#010x} {:#010x} {:#010x} {:#010x}",
                    !e, !f, !g, !h
                )),
                None if is_given => self.going.tell(format_args!(
                    "nobody has worked them out on the CPU here. Before the launch each was no \
                     number, {:#010x} to {:#010x}",
                    regs::UNWRITTEN_BASE,
                    regs::UNWRITTEN_BASE | regs::UNWRITTEN_BITS
                )),
                None => self.going.tell(format_args!(
                    "the CPU's answers for it are no longer kept: it was compared and right"
                )),
            }
        }
        for word in [regs::WARP_ERROR_0, regs::WARP_ERROR_1] {
            for register in (0..regs::TPC_COUNT).map_while(|tpc| word.row(tpc)) {
                if self.is_silent(register) {
                    continue;
                }
                let value = self.window.read_unjudged(register);
                match value.and_then(|value| answered(register, value)) {
                    Ok(0) | Err(_) => {}
                    Ok(value) => self.going.tell(format_args!(
                        "{}: {}",
                        Explained(register, value),
                        warp_error(value)
                    )),
                }
            }
        }
    }
}

/// What two looks at the same results mean together.
pub(super) fn first_and_second(
    first: Result<(), Wrong>,
    second: Result<(), Wrong>,
) -> Result<(), Wrong> {
    match (first, second) {
        (Ok(()), Ok(())) => Ok(()),
        (
            Err(Wrong::Results(_, at, ..) | Wrong::Rows([.., at], ..) | Wrong::Unwritten([.., at])),
            Ok(()),
        ) => Err(Wrong::TooEarly(at)),
        (Err(_), Ok(())) => Err(Wrong::TooEarly(0)),
        (Ok(()), Err(Wrong::Results(_, at, ..))) => Err(Wrong::ChangedLater(at)),
        (Ok(()), Err(_)) => Err(Wrong::ChangedLater(0)),
        (Err(_), Err(why)) => Err(why),
    }
}
