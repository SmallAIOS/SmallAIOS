// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The PMU's program while it runs: NVIDIA's second closed program on this
//! board. This looks after it and gives it the only two commands it ever gets.
//!
//! The PMU closes its registers while it starts and while it works on a
//! command. An access then is refused, and leaves an error flag. So every
//! round asks first whether it is open, and what is refused all the same,
//! because it closed a moment later, is told and cleared by [`Pmu::settle`].
//!
//! Each round takes the log, prints at most one line, and gives the
//! temperature monitor its turn.

use core::fmt::{self, Write};

use super::access::Window;
use super::pmu_log::{set, Log};
use super::pmu_walk::WalkedPmu;
use super::prepare::flags_patiently;
use super::region::Ours;
use super::regs::{self, Register};
use super::steps::{Board, Failure, Going};

type Of<B> = Window<<B as Board>::Registers>;

/// How often a refused access of ours is told. The rest is counted.
const REFUSALS_TOLD: u32 = 3;

/// All that we ever ask of the PMU. **Nothing about power, clocks or load
/// sampling**: the program changes such things only when told to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    /// The protected memory is where the programs are.
    SetRegion,
    /// Load FECS and GPCCS from there.
    Load,
}

impl Command {
    pub const fn name(self) -> &'static str {
        match self {
            Self::SetRegion => "set region",
            Self::Load => "load",
        }
    }

    /// Comes back in the answer.
    const fn number(self) -> u32 {
        match self {
            Self::SetRegion => 1,
            Self::Load => 2,
        }
    }

    const fn function(self) -> u32 {
        match self {
            Self::SetRegion => regs::REGION_FUNCTION,
            Self::Load => regs::LOAD_FUNCTION,
        }
    }

    /// The program closes the PMU at once. Until then nobody may touch it.
    const fn pause_us(self) -> u64 {
        match self {
            Self::SetRegion => regs::REGION_PAUSE_US,
            Self::Load => regs::LOAD_PAUSE_US,
        }
    }

    /// The whole command for this place in the queue. `heap` is where the
    /// program keeps its copy.
    fn words(self, slot: u32, heap: u32) -> [u32; 13] {
        let (bytes, content) = match self {
            Self::SetRegion => (regs::REGION_BYTES, regs::REGION_NUMBER),
            Self::Load => (regs::LOAD_BYTES, regs::LOAD_PROGRAMS),
        };
        let mut words = [0; 13];
        words[0] = slot;
        words[1] = (bytes + regs::COMMAND_BEFORE) | heap << 16;
        words[2] = regs::COMMAND_HEADER | self.number() << 24;
        words[3] = regs::COMMAND_KIND | bytes << 16;
        words[4] = heap + regs::COMMAND_BEFORE;
        words[regs::COMMAND_CONTENT_AT / 4] = regs::COMMAND_UNIT | self.function() << 8;
        words[regs::COMMAND_WORDS_AT / 4] = content;
        words
    }
}

/// Proof that the PMU was open a moment ago.
pub(super) struct Open(());

/// What the first message says.
#[derive(Debug, Clone, Copy)]
pub(super) struct Init {
    pub status: u8,
    heap: [u32; 2],
}

pub(super) struct Pmu {
    memory: WalkedPmu,
    /// Its error interrupts and bus errors before the start.
    interrupts_before: u32,
    bus_errors_before: u32,
    log: Log,
    /// An access of ours got an error answer, and the flags were not looked
    /// at since.
    dirty: bool,
    refused: u32,
    told: u32,
    /// How often an error answer of a flag was told.
    unread: u32,
    /// When a round was last able to look.
    looked: u64,
    /// The next message, where our commands may be, and the last of each.
    next_message: u32,
    heap: u32,
    /// We took a message, and do not know whether the PMU has heard of it.
    unheard: bool,
    /// The answer to the last command has come.
    answered: bool,
    last_message: Option<u32>,
    last_command: Option<u32>,
}

impl Pmu {
    pub fn new(
        memory: WalkedPmu,
        [interrupts_before, bus_errors_before]: [u32; 2],
        now: u64,
    ) -> Self {
        Self {
            memory,
            interrupts_before,
            bus_errors_before,
            log: Log::new(),
            dirty: false,
            refused: 0,
            told: 0,
            unread: 0,
            looked: now,
            next_message: 0,
            heap: 0,
            unheard: false,
            answered: false,
            last_message: None,
            last_command: None,
        }
    }

    pub const fn memory(&self) -> &WalkedPmu {
        &self.memory
    }

    pub const fn slots(&self) -> [Option<u32>; 2] {
        [self.last_command, self.last_message]
    }

    /// Accesses of ours got error answers.
    pub fn were_refused(&mut self, count: u32) {
        self.refused = self.refused.saturating_add(count);
        self.dirty |= count > 0;
    }

    /// Whether one of them may have left a flag that nobody has looked at.
    pub const fn may_have_left_a_flag(&self) -> bool {
        self.dirty
    }

    /// An error answer means "not now". The flags are looked at later.
    fn not_yet<T>(&mut self, result: Result<Option<T>, Failure>) -> Result<Option<T>, Failure> {
        match result {
            Err(Failure::NoAnswer(..)) => {
                self.were_refused(1);
                Ok(None)
            }
            other => other,
        }
    }

    /// Whether anything of the GPU was refused. If one of our own accesses got
    /// an error answer, the one flag that this leaves is told and cleared.
    /// Everything else ends the step, with the flags as they are.
    ///
    /// The refused address is not judged: NVIDIA says it may be wrong for this
    /// kind of error.
    ///
    /// The flags themselves are read in every round, so one error answer among
    /// these reads means "once more". It leaves the same flag, which is then
    /// ours, too.
    pub fn settle<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        const ONLY_REFUSED: [u32; 3] = [0, 0, regs::BUS_REFUSED];
        let (now, silent) = flags_patiently(window, going, true)?;
        let ours = (self.dirty || silent.is_some()) && now == ONLY_REFUSED;
        if ours {
            window.write_quietly(regs::BUS_ERRORS, regs::BUS_REFUSED)?;
            let (mut still, again) = flags_patiently(window, going, false)?;
            if again.is_some() && still == ONLY_REFUSED {
                window.write_quietly(regs::BUS_ERRORS, regs::BUS_REFUSED)?;
                still = flags_patiently(window, going, false)?.0;
            }
            if still != [0; 3] {
                return Err(Failure::FlagsStay(still));
            }
        } else if now != [0; 3] {
            return Err(Failure::Refused(now));
        }
        if let Some(register) = silent.filter(|_| self.unread < REFUSALS_TOLD) {
            self.unread += 1;
            going.tell(format_args!(
                "NOTE: {} at {:#08x} gave an error answer, and then a good one",
                register.name(),
                register.offset()
            ));
        }
        let was = core::mem::replace(&mut self.dirty, false);
        if was && self.told < REFUSALS_TOLD {
            self.told += 1;
            going.tell(format_args!(
                "NOTE: the PMU was closed when we asked it, {} times so far. Bus error flags \
                 {:#x}, cleared",
                self.refused, now[2]
            ));
        }
        Ok(())
    }

    /// Whether the PMU is open. All other registers of its only after this.
    pub fn look<B: Board>(&mut self, window: &mut Of<B>) -> Result<Option<Open>, Failure> {
        let state = window.read_quietly(regs::PMU_STATE).map(Some);
        let state = self.not_yet(state)?;
        let open = state.filter(|state| state >> regs::CORE_LOCKED_BIT & 1 == 0);
        Ok(open.map(|_| Open(())))
    }

    /// One round, at least every 100 ms: whether work may go on, one line of
    /// the log, and what the PMU has to say.
    pub fn attend<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
    ) -> Result<Option<Open>, Failure> {
        going.check()?;
        self.log.say_one(false, |line| {
            going.board.say(format_args!("PMU says: {line}"));
        });
        if self.dirty {
            self.settle(window, going)?;
        }
        let Some(open) = self.look::<B>(window)? else {
            return Ok(None);
        };
        let passed = going.since(self.looked);
        let looked = self.look_after::<B>(window, &open, passed).map(Some);
        if self.not_yet(looked)?.is_none() {
            return Ok(None);
        }
        self.looked = going.board.now();
        Ok(Some(open))
    }

    fn look_after<B: Board>(
        &mut self,
        window: &mut Of<B>,
        _: &Open,
        passed: u64,
    ) -> Result<(), Failure> {
        // First, so that it tells about what comes next.
        self.log.collect(window, passed, true)?;
        let raised = window.read_quietly(regs::PMU_INTERRUPTS)?;
        let mask = window.read_quietly(regs::PMU_INTERRUPT_MASK)?;
        let target = window.read_quietly(regs::PMU_INTERRUPT_TARGET)?;
        let ours = raised & mask & target;
        if ours != 0 {
            window.write_quietly(regs::PMU_INTERRUPTS_CLEAR, ours)?;
        }
        // These never reach a target, so they are looked at as they are.
        let errors = raised & regs::PMU_ERROR_INTERRUPTS;
        if errors & !self.interrupts_before != 0 {
            return Err(Failure::PmuInterrupt(errors, self.interrupts_before));
        }
        let errors = window.read_quietly(regs::PMU_BUS_ERROR)?;
        if errors & !self.bus_errors_before != 0 {
            return Err(Failure::PmuBusError(errors, self.bus_errors_before));
        }
        let core = window.read_quietly(regs::PMU_CPU)?;
        if core >> regs::CORE_HALTED_BIT & 1 == 1 {
            return Err(Failure::Pmu("it has halted"));
        }
        Ok(())
    }

    /// Look after the PMU until `look` finds what it wants. An error answer in
    /// there means "not yet". One more look comes after the limit.
    pub fn wait<B: Board, T>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
        (what, limit_ms): (&'static str, u64),
        look: impl FnMut(
            &mut Self,
            &mut Of<B>,
            &mut Going<'_, B>,
            Option<Open>,
        ) -> Result<Option<T>, Failure>,
    ) -> Result<T, Failure> {
        let start = going.board.now();
        let found = self.wait_quietly(window, going, (what, limit_ms), look)?;
        let took = going.since(start);
        going.tell(format_args!("{what}: there after {took} us"));
        Ok(found)
    }

    /// The same without a line at the end.
    fn wait_quietly<B: Board, T>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
        (what, limit_ms): (&'static str, u64),
        mut look: impl FnMut(
            &mut Self,
            &mut Of<B>,
            &mut Going<'_, B>,
            Option<Open>,
        ) -> Result<Option<T>, Failure>,
    ) -> Result<T, Failure> {
        let start = going.board.now();
        let mut silent = None;
        loop {
            let late = going.since(start) >= limit_ms * 1000;
            let open = self.attend(window, going)?;
            let found = look(self, window, going, open);
            if let Err(Failure::NoAnswer(register, value)) = found {
                silent = Some((register, value));
            }
            if let Some(found) = self.not_yet(found)? {
                return Ok(found);
            }
            if late {
                // It may be this register that never answers, and not the PMU.
                if let Some((register, value)) = silent {
                    going.tell(format_args!(
                        "NOTE: the last error answer meanwhile was {value:#010x}, from {} at \
                         {:#08x}",
                        register.name(),
                        register.offset()
                    ));
                }
                return Err(Failure::Silent(what, limit_ms));
            }
            going.pause(regs::PMU_ROUND_US);
        }
    }

    /// Print all lines that have ended.
    pub fn finish_log<B: Board>(&mut self, going: &mut Going<'_, B>) -> Result<(), Failure> {
        loop {
            going.check()?;
            let board = &mut *going.board;
            if !self.log.say_one(false, |line| {
                board.say(format_args!("PMU says: {line}"));
            }) {
                break;
            }
        }
        self.tell_unseen(going.board);
        Ok(())
    }

    fn tell_unseen<B: Board>(&self, board: &mut B) {
        if !self.log.is_found() {
            board.say(format_args!("NOTE: the PMU has no log that we know"));
        }
        let (lines, bytes) = self.log.unseen();
        if (lines, bytes) != (0, 0) {
            board.say(format_args!(
                "NOTE: {lines} more lines and {bytes} bytes of the PMU's log are not shown"
            ));
        }
    }

    /// For the report: what is in the log, also lines that have not ended. The
    /// program does not hear of it.
    pub fn show_rest<B: Board>(&mut self, window: &mut Of<B>, board: &mut B, open: bool) {
        if open && self.log.collect(window, 0, false).is_err() {
            board.say(format_args!("the PMU's log cannot be read"));
        }
        loop {
            let _ = board.boundary();
            if !self
                .log
                .say_one(true, |line| board.say(format_args!("PMU says: {line}")))
            {
                break;
            }
        }
        self.tell_unseen(board);
    }

    fn fetch<B: Board>(&self, board: &mut B, slot: u32) -> Result<[u8; 64], Failure> {
        const NONE: Failure = Failure::Pmu("there is no such message");
        // The PMU wrote it, not through the CPU's caches.
        board.clean_and_invalidate(self.memory.message(slot).ok_or(NONE)?);
        self.memory.read_message(slot).ok_or(NONE)
    }

    /// Tell the PMU that a message was taken, unless it has heard. It may close
    /// before we have seen that: then this is asked again in a later round, and
    /// the message is not taken twice.
    fn acknowledge<B: Board>(&mut self, window: &mut Of<B>) -> Result<(), Failure> {
        if self.unheard {
            if position::<B>(window, regs::PMU_MESSAGE_TAIL)? != self.next_message {
                set(window, regs::PMU_MESSAGE_TAIL, self.next_message)?;
            }
            self.unheard = false;
        }
        Ok(())
    }

    /// Wait for the first message. It has a form of its own, and says it more
    /// than fills its place, so only what we need is looked at.
    pub fn wait_for_init<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
    ) -> Result<Init, Failure> {
        let what = ("the PMU's first message", regs::ANSWER_MS);
        let mut taken = None;
        self.wait(window, going, what, |pmu, window, going, open| {
            if open.is_none() {
                return Ok(None);
            }
            if taken.is_none() {
                let head = position::<B>(window, regs::PMU_MESSAGE_HEAD)?;
                let tail = position::<B>(window, regs::PMU_MESSAGE_TAIL)?;
                if head == tail {
                    return Ok(None);
                }
                pmu.last_message = Some(tail);
                let init = read_init(&pmu.fetch(going.board, tail)?)?;
                pmu.heap = init.heap[0].next_multiple_of(regs::HEAP_ALIGN);
                pmu.next_message = next(tail);
                pmu.unheard = true;
                taken = Some(init);
            }
            pmu.acknowledge::<B>(window)?;
            Ok(taken)
        })
    }

    /// Take all messages. When the answer to `wanted` is among them, this is
    /// kept, so that it is not lost if the PMU closes meanwhile.
    pub fn messages<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
        _: &Open,
        wanted: Option<Command>,
    ) -> Result<(), Failure> {
        self.acknowledge::<B>(window)?;
        let head = position::<B>(window, regs::PMU_MESSAGE_HEAD)?;
        for _ in 0..regs::QUEUE_LENGTH {
            if self.next_message == head {
                break;
            }
            let message = self.fetch(going.board, self.next_message)?;
            self.last_message = Some(self.next_message);
            self.next_message = next(self.next_message);
            self.unheard = true;
            // Before the PMU hears of it, which may fail.
            self.answered |= self.judge(&message, wanted)?;
            self.acknowledge::<B>(window)?;
        }
        Ok(())
    }

    /// The same when nothing is awaited. The PMU may close meanwhile.
    pub fn messages_if_any<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
        open: &Open,
    ) -> Result<(), Failure> {
        let taken = self.messages(window, going, open, None).map(Some);
        self.not_yet(taken).map(drop)
    }

    /// Whether this is the answer to `wanted`.
    fn judge(&mut self, message: &[u8; 64], wanted: Option<Command>) -> Result<bool, Failure> {
        let [unit, size, flags, number] = [
            message[regs::MESSAGE_UNIT_AT],
            message[regs::MESSAGE_SIZE_AT],
            message[regs::MESSAGE_FLAGS_AT],
            message[regs::MESSAGE_NUMBER_AT],
        ];
        let bad = |what| Err(Failure::Message(what, [unit, size, flags, number]));
        if unit == regs::UNIT_REWIND {
            return Ok(false);
        }
        if usize::from(size) + regs::MESSAGE_BEFORE > regs::MESSAGE_BYTES {
            return bad("too long");
        }
        let kind = flags & regs::MESSAGE_FLAGS_MASK;
        if kind == regs::MESSAGE_EVENT || kind == regs::MESSAGE_EVENT_TOO {
            // It waits with the log, since a line takes long.
            let _ = write!(self.log, "(event of unit {unit:#x}, {size} bytes)\0");
            return Ok(false);
        }
        if unit == regs::UNIT_REFUSES {
            return bad("the command is not known");
        }
        match wanted {
            Some(command) if u32::from(number) == command.number() => Ok(true),
            _ => bad("not an answer to us"),
        }
    }

    /// Give a command and wait until it was done.
    pub fn command<B: Board>(
        &mut self,
        window: &mut Of<B>,
        going: &mut Going<'_, B>,
        command: Command,
    ) -> Result<(), Failure> {
        going.next(format_args!(
            "read {:#08x} and {:#08x} until the PMU takes a command",
            regs::PMU_COMMAND_HEAD.offset(),
            regs::PMU_COMMAND_TAIL.offset()
        ))?;
        let what = ("the PMU, open for a command", regs::ANSWER_MS);
        let slot = self.wait(window, going, what, |_, window, _, open| {
            if open.is_none() {
                return Ok(None);
            }
            let head = position::<B>(window, regs::PMU_COMMAND_HEAD)?;
            let tail = position::<B>(window, regs::PMU_COMMAND_TAIL)?;
            if head != tail {
                return Err(Failure::Pmu("a command waits that is not ours"));
            }
            Ok(Some(head))
        })?;
        let words = command.words(slot, self.heap);
        let memory = self.memory.put_command(slot, &words);
        let memory = memory.ok_or(Failure::Pmu("there is no place for the command"))?;
        going.board.clean_and_invalidate(memory);
        self.last_command = Some(slot);
        going.next(format_args!(
            "write {:#08x}: give the PMU the command \"{}\"",
            regs::PMU_COMMAND_HEAD.offset(),
            command.name()
        ))?;
        self.answered = false;
        // The lines took time, so it is looked at once more, right before the
        // write. Nothing was sent yet: if it is closed, we wait.
        self.wait_quietly(window, going, what, |pmu, window, _, _| {
            if pmu.look::<B>(window)?.is_none() {
                return Ok(None);
            }
            // Not read back: it closes itself now.
            window.write_quietly(regs::PMU_COMMAND_HEAD, next(slot))?;
            Ok(Some(()))
        })?;
        going.pause(command.pause_us());

        let mut taken = false;
        let what = (command.name(), regs::ANSWER_MS);
        let waited = self.wait(window, going, what, |pmu, window, going, open| {
            let Some(open) = open else { return Ok(None) };
            pmu.messages(window, going, &open, Some(command))?;
            taken = position::<B>(window, regs::PMU_COMMAND_TAIL)? == next(slot);
            Ok((taken && pmu.answered).then_some(()))
        });
        waited.map_err(|why| match why {
            Failure::Silent(..) => Failure::NoReply {
                command: command.name(),
                taken,
                answered: self.answered,
            },
            other => other,
        })?;
        self.look_at_result(going, command, memory, slot)
    }

    /// The program writes the result into the command.
    fn look_at_result<B: Board>(
        &self,
        going: &mut Going<'_, B>,
        command: Command,
        memory: Ours,
        slot: u32,
    ) -> Result<(), Failure> {
        going.board.clean_and_invalidate(memory);
        let element = self.memory.read_command(slot);
        let element = element.ok_or(Failure::Pmu("there is no such command"))?;
        let content = &element[regs::COMMAND_CONTENT_AT..regs::COMMAND_WORDS_AT];
        going.tell(format_args!(
            "\"{}\" came back: {}",
            command.name(),
            Bytes(content)
        ));
        let result = element[regs::COMMAND_RESULT_AT];
        if result != 0 {
            return Err(Failure::CommandFailed(command.name(), result));
        }
        if content[..2] != [regs::COMMAND_UNIT as u8, command.function() as u8] {
            return Err(Failure::Pmu("the answer is to another command"));
        }
        Ok(())
    }
}

/// A place in a queue.
fn position<B: Board>(window: &mut Of<B>, register: Register) -> Result<u32, Failure> {
    let value = window.read_quietly(register)?;
    if value >= regs::QUEUE_LENGTH {
        return Err(Failure::Queue(register, value));
    }
    Ok(value)
}

const fn next(slot: u32) -> u32 {
    (slot + 1) % regs::QUEUE_LENGTH
}

fn read_init(message: &[u8; 64]) -> Result<Init, Failure> {
    let unit = message[regs::MESSAGE_UNIT_AT];
    let size = message[regs::MESSAGE_SIZE_AT];
    let function = message[regs::INIT_FUNCTION_AT];
    let queue = message[regs::INIT_QUEUE_AT];
    let bad = |what| Err(Failure::Message(what, [unit, size, function, queue]));
    if ![regs::UNIT_INIT, regs::UNIT_INIT_TOO].contains(&unit) || function != 0 {
        return bad("not the first message");
    }
    if size < regs::INIT_LEAST {
        return bad("the first message is too short");
    }
    if queue != regs::INIT_QUEUE {
        return bad("it wants commands in another queue");
    }
    let half = |at: usize| u32::from(u16::from_le_bytes([message[at], message[at + 1]]));
    let heap = [half(regs::INIT_HEAP_AT), half(regs::INIT_HEAP_AT + 2)];
    // We never use its first bytes: zero would mean "nowhere".
    let start = heap[0]
        .next_multiple_of(regs::HEAP_ALIGN)
        .max(regs::HEAP_ALIGN);
    let end = start + regs::COMMAND_BEFORE + regs::LOAD_BYTES;
    if end > heap[0] + heap[1] || end > u32::from(u16::MAX) {
        return bad("it has no room for a command");
    }
    Ok(Init {
        status: message[regs::INIT_STATUS_AT],
        heap: [start, heap[1]],
    })
}

/// Bytes, as they lie in memory.
pub(super) struct Bytes<'a>(pub &'a [u8]);

impl fmt::Display for Bytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (number, byte) in self.0.iter().enumerate() {
            let gap = if number > 0 && number.is_multiple_of(4) {
                " "
            } else {
                ""
            };
            write!(f, "{gap}{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Init {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [heap, bytes] = self.heap;
        write!(
            f,
            "status {}, its heap has {bytes} bytes, ours from {heap}",
            self.status
        )
    }
}
