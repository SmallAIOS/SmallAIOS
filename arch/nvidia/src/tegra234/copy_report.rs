// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the GPU can tell after step 6 has failed, with words for what is known,
//! so that the log explains itself. Only reads: whatever there is to see is
//! read before the stop clears anything. No value ends it, and each group is
//! announced and sent before the next.

use core::fmt;

use super::access::answered;
use super::acr::Seen;
use super::channel_run::{self, ChannelMemory, Kind};
use super::copy::Step;
use super::devices::one;
use super::pmu::Bytes;
use super::prepare::show_flags;
use super::regs::{self, Register};
use super::report::{show_memory, show_pmu};
use super::steps::{Board, Failure};

/// How far the step had come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reached {
    Look,
    Engines,
    /// The copy engines are out of reset, and answer.
    EnginesOn,
    /// From here the GPU has addresses of ours.
    Memory,
    /// It gets the runlist's address.
    Submit,
    /// And from here it knows the channel.
    Submitted,
    MarkA,
    MarkB,
    Compare,
    Stop,
    After,
}

impl Reached {
    const fn name(self) -> &'static str {
        match self {
            Self::Look => "while it only looked",
            Self::Engines => "with the reset of the copy engines",
            Self::EnginesOn => "with the setup of engine and runlist",
            Self::Memory => "with the channel's memory",
            Self::Submit | Self::Submitted => "with the submit of the channel",
            Self::MarkA => "in stage A, the mark without a copy",
            Self::MarkB => "in stage B, the copy",
            Self::Compare => "with the first look at the copy",
            Self::Stop => "with the stop of the channel, after both stages",
            Self::After => "with the last looks",
        }
    }
}

/// Bits, and what each says.
type Bits = &'static [(u32, &'static str)];

/// The texts for registers whose bits each say one thing. From NVIDIA's
/// headers for this chip, and its manuals for the sister chips.
const BITS: [(Register, Bits); 14] = [
    (
        regs::PBDMA_EVENTS_0,
        &[
            (13, "the ring's size or place is wrong"),
            (14, "the ring's put is wrong"),
            (15, "a wrong entry in the ring"),
            (16, "checksum of the ring"),
            (17, "a wrong address of commands"),
            (18, "a wrong command header"),
            (19, "checksum of the commands"),
            (21, "a method the host does not take"),
            (23, "the engine behind it does not answer rightly"),
            (24, "the engine is in reset, or was"),
            (25, "a wrong semaphore"),
            (26, "a wait for a semaphore ran out"),
            (27, "a register access of the host failed"),
            (30, "commands end in the middle of one"),
            (31, "the instance block has no valid signature"),
        ],
    ),
    (
        regs::PBDMA_EVENTS_1,
        &[
            (0, "a wrong release operation"),
            (1, "a release at a wrong address"),
            (2, "a method that is privileged"),
            (3, "a method the copy engine does not know"),
            (4, "a class the copy engine does not know"),
            (31, "a method for an engine without a valid context"),
        ],
    ),
    (
        regs::RUNLIST_EVENTS,
        &[
            (0, "a context switch took too long"),
            (1, "a context switch of engine 1 took too long"),
            (2, "a context switch of engine 2 took too long"),
            (4, "the runlist is idle"),
            (5, "runlist and engine are idle"),
            (8, "a group was taken off"),
            (9, "the runlist was taken off"),
            (12, "a wrong group in the runlist"),
            (16, "events of the first PBDMA"),
            (17, "events of the second PBDMA"),
            (18, "events of the first PBDMA, second tree"),
            (19, "events of the second PBDMA, second tree"),
        ],
    ),
    (
        regs::RUNLIST_STATE,
        &[(
            regs::RUNLIST_REFUSED_BIT,
            "the runlist could not be fetched from memory",
        )],
    ),
    (
        regs::COPY_EVENTS,
        &[
            (0, "blocking event"),
            (1, "non-blocking event"),
            (2, "launch error"),
            (3, "wrong configuration"),
            (4, "fault at the method buffer"),
            (5, "checksum"),
            (6, "wrong data"),
            (7, "poisoned data"),
        ],
    ),
    (regs::COPY_STATUS, &[(0, "busy")]),
    (
        regs::CHANNEL_1,
        &[
            (1, "enabled"),
            (2, "next"),
            (3, "busy"),
            (4, "its PBDMA had a fault"),
            (5, "its engine had a fault"),
            (6, "on a PBDMA"),
            (7, "on an engine"),
            (8, "work is waiting"),
            (9, "its context must be loaded again"),
            (10, "its PBDMA is busy"),
            (11, "its engine is busy"),
            (12, "it waits for a semaphore"),
        ],
    ),
    (
        regs::FAULT_STATE,
        &[
            (0, "a fault of BAR1 was dropped"),
            (1, "a fault of BAR1 was dropped"),
            (2, "a fault of BAR2, the method buffer, was dropped"),
            (3, "a fault of BAR2, the method buffer, was dropped"),
            (4, "a fault of the host was dropped"),
            (5, "a fault of the host was dropped"),
            (6, "a fault of a copy engine or another was dropped"),
            (7, "a fault of a copy engine or another was dropped"),
            (30, "busy"),
            (31, "a fault is recorded"),
        ],
    ),
    (
        regs::ENGINE_STATUS,
        &[(regs::ENGINE_FAULTED_BIT, "it had a fault"), (31, "busy")],
    ),
    (regs::PBDMA_METHOD_0, &[(31, "a method is waiting")]),
    (
        regs::GR_INTERRUPTS,
        &[
            (0, "a notification"),
            (1, "a semaphore"),
            (4, "a method that the engine does not know"),
            (5, "a class that it does not know"),
            (6, "a wrong notification"),
            (7, "a debug method"),
            (8, "a method for the CPU"),
            (16, "a buffer notification"),
            (19, "FECS reports an error"),
            (20, "class error"),
            (21, "an exception of one of its units"),
        ],
    ),
    (
        regs::FECS_INTERRUPTS,
        &[
            (16, "a fault while it switched contexts"),
            (17, "a method that its program does not know"),
            (19, "its watchdog"),
            (21, "a memory error, corrected"),
            (22, "a memory error, NOT corrected"),
        ],
    ),
    (
        regs::GR_EXCEPTIONS,
        &[
            (0, "front end"),
            (1, "MEMFMT"),
            (2, "PD"),
            (3, "SCC"),
            (4, "DS"),
            (5, "SSYNC"),
            (7, "macro engine"),
            (8, "SKED"),
            (24, "GPC"),
        ],
    ),
    (
        regs::GR_STATUS,
        &[(0, "busy"), (1, "a method waits"), (2, "a bundle waits")],
    ),
];

/// The launch error of the copy engine, by number.
const LAUNCH_ERRORS: [&str; 15] = [
    "none",
    "layer beyond the depth",
    "alignment",
    "rectangle out of bounds",
    "source line longer than its distance",
    "source line longer than its negative distance",
    "target line longer than its distance",
    "target line longer than its negative distance",
    "source pixels",
    "a wrong value",
    "a field that is not in use",
    "a wrong operation",
    "no resources",
    "a wrong configuration",
    "fault at the method buffer",
];

/// The kinds of a memory fault, by number.
const FAULTS: [&str; 16] = [
    "nothing in a page directory",
    "wrong size in a page directory",
    "nothing in a page table",
    "above the address space's limit",
    "instance block not bound",
    "privilege",
    "write to memory that is only to read",
    "read",
    "pitch",
    "work creation",
    "kind of memory",
    "compression",
    "kind of page",
    "region",
    "poison",
    "atomic",
];

/// A register's value with what it says.
pub(super) struct Explained(pub Register, pub u32);

impl fmt::Display for Explained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(register, value) = *self;
        write!(f, "{}", Seen(register, value))?;
        if answered(register, value).is_err() {
            return Ok(());
        }
        let is = |one: Register| one.covers(&register);
        let number = |f: &mut fmt::Formatter<'_>, names: &[&str], number: u32| {
            let name = names.get(number as usize);
            write!(f, ", {}", name.unwrap_or(&"a number we do not know"))
        };
        for (_, bits) in BITS.iter().filter(|(one, _)| is(*one)) {
            for (bit, text) in *bits {
                if value >> bit & 1 == 1 {
                    write!(f, ", {text}")?;
                }
            }
        }
        if is(regs::FAULT_STATE) && value & regs::FAULT_BUFFER_ERRORS != 0 {
            f.write_str(", error of a fault buffer")?;
        }
        if is(regs::COPY_ERROR) {
            number(f, &LAUNCH_ERRORS, value & regs::COPY_ERROR_MASK)?;
        }
        if is(regs::FAULT_INFO) && value >> regs::ERROR_VALID_BIT & 1 == 1 {
            number(f, &FAULTS, value & regs::FAULT_KIND_MASK)?;
        }
        if is(regs::ENGINE_STATUS) || is(regs::PBDMA_SCHEDULE) {
            let now = value & regs::GROUP_MASK;
            let next = value >> regs::NEXT_GROUP_SHIFT & regs::GROUP_MASK;
            match value >> regs::STATE_SHIFT & regs::STATE_MASK {
                0 => f.write_str(", empty")?,
                regs::STATE_LOADED => write!(f, ", has group {now}")?,
                regs::STATE_SAVING => write!(f, ", saves group {now}")?,
                regs::STATE_LOADING => write!(f, ", loads group {next}")?,
                regs::STATE_SWITCHING => write!(f, ", switches from group {now} to {next}")?,
                _ => f.write_str(", unknown state")?,
            }
        }
        Ok(())
    }
}

pub(super) const RUNLIST: &[Register] = &[
    regs::RUNLIST_CONFIG,
    regs::RUNLIST_CHANNELS,
    regs::RUNLIST_DOORBELL,
    regs::RUNLIST_PBDMA,
    regs::RUNLIST_LOW,
    regs::RUNLIST_HIGH,
    regs::RUNLIST_SUBMITTED,
    regs::RUNLIST_OFF,
    regs::RUNLIST_PREEMPT,
    regs::RUNLIST_EVENTS,
    regs::RUNLIST_STATE,
    regs::RUNLIST_BAD_GROUP,
    regs::ENGINE_STATUS,
    regs::ENGINE_STATUS_1,
    regs::ENGINE_INSTANCE_LOW,
    regs::ENGINE_INSTANCE_HIGH,
    regs::RUNLIST_LIMIT,
    regs::RUNLIST_LIMIT_INFO,
    regs::RUNLIST_PERMIT,
];

pub(super) const PBDMA: &[Register] = &[
    regs::PBDMA_EVENTS_0,
    regs::PBDMA_EVENTS_1,
    regs::PBDMA_SCHEDULE,
    regs::PBDMA_CHANNEL,
    regs::PBDMA_PUT,
    regs::PBDMA_GET,
    regs::PBDMA_FETCHED,
    regs::PBDMA_RING_LOW,
    regs::PBDMA_RING_HIGH,
    regs::PBDMA_COMMANDS_GET,
    regs::PBDMA_COMMANDS_GET_HIGH,
    regs::PBDMA_COMMANDS_PUT,
    regs::PBDMA_COMMANDS_PUT_HIGH,
    regs::PBDMA_HEADER,
    regs::PBDMA_METHOD_0,
    regs::PBDMA_DATA_0,
    regs::PBDMA_TARGET,
    regs::PBDMA_CONFIG,
    regs::PBDMA_SIGNATURE,
];

const COPY: &[Register] = &[
    regs::COPY_EVENTS,
    regs::COPY_ERROR,
    regs::COPY_BOUND,
    regs::COPY_STATUS,
    regs::COPY_OPTIONS,
    regs::COPY_CONTROL,
];

pub(super) const FAULT: &[Register] = &[
    regs::FAULT_STATE,
    regs::FAULT_INFO,
    regs::FAULT_ADDRESS_LOW,
    regs::FAULT_ADDRESS_HIGH,
    regs::FAULT_SOURCE_LOW,
    regs::FAULT_SOURCE_HIGH,
];

/// Of the channel's own page: the words that the chip writes.
const USER: [usize; 10] = [16, 17, 18, 19, 22, 23, 24, 34, 35, 36];

impl<B: Board, K: Kind> channel_run::Step<'_, '_, B, K> {
    /// Read and print, whatever they answer.
    pub(super) fn group(
        &mut self,
        name: &str,
        ours: impl Fn(Register) -> Option<Register>,
        registers: &[Register],
    ) {
        let Some(first) = registers.first().and_then(|first| ours(*first)) else {
            return;
        };
        let _ = self.going.board.boundary();
        self.going
            .board
            .announce(format_args!("read {name}, at {:#08x}", first.offset()));
        for register in registers.iter().filter_map(|register| ours(*register)) {
            if self.is_silent(register) {
                continue;
            }
            // Not on the list: nothing to show.
            if let Ok(value) = self.window.read_unjudged(register) {
                self.going
                    .tell(format_args!("{}", Explained(register, value)));
            }
        }
        self.going.board.flush();
    }
}

impl<B: Board> Step<'_, '_, B> {
    /// Everything that may explain the failure. The temperature monitor gets
    /// its turns, and may switch the board off.
    pub(super) fn report(&mut self, why: Failure) {
        let board = &mut *self.going.board;
        let _ = board.boundary();
        let part = self.reached.name();
        board.say(format_args!("Step 6 has failed {part}: {why}"));
        let _ = board.boundary();
        // First: what follows may be refused, too.
        let _ = show_flags(self.window, board, "step 6");
        self.group("the engines", Some, &[regs::ENGINES_SWITCH]);
        // Taken out and put back: it gives the registers, and is not touched.
        let host = self.host.take();
        if let Some(host) = &host {
            self.group("the channel", |_| Some(host.channel()), &[regs::CHANNEL_1]);
            self.group("the PBDMA", |r| Some(host.pbdma(r)), PBDMA);
            self.group("the runlist", |r| Some(host.runlist(r)), RUNLIST);
            let engine = host.copy_engine();
            if let Some(engine) = engine.filter(|_| self.reached >= Reached::EnginesOn) {
                self.group("the copy engine", |r| Some(engine.copy(r)), COPY);
                self.group("the copy engines", Some, &[regs::COPY_PARTS]);
            }
            // Last, since they may not answer.
            if self.reached == Reached::MarkB {
                let all = (0..regs::COPY_MAPS).map(|part| one(regs::COPY_MAP, part));
                let mut maps = [regs::COPY_MAP; regs::COPY_MAPS as usize];
                maps.iter_mut().zip(all).for_each(|(map, one)| *map = one);
                self.group("which parts the copy engines have", Some, &maps);
            }
            if host.other_pbdma(regs::PBDMA_PUT).is_some() {
                self.group("the second PBDMA", |r| host.other_pbdma(r), &PBDMA[..4]);
            }
        }
        self.group("BAR2", Some, &[regs::BAR2_BLOCK, regs::BAR_STATE]);
        self.group("memory faults", Some, FAULT);
        let get = host
            .as_ref()
            .map(|host| host.pbdma(regs::PBDMA_GET))
            .filter(|get| !self.is_silent(*get))
            .and_then(|get| self.window.read_quietly(get).ok());
        self.host = host;
        self.channel_memory(get);
        show_pmu(self.window, self.going.board, Some(self.pmu));
        show_memory(self.going.board, self.pmu);
    }

    /// What the chip has written to memory, as far as it is there now.
    fn channel_memory(&mut self, get: Option<u32>) {
        let Some(memory) = &self.memory else {
            return;
        };
        let board = &mut *self.going.board;
        let [_, _, user, _, _, _, marks, _, target, _, buffer, _] = memory.each();
        for piece in [user, marks, target, buffer] {
            board.clean_and_invalidate(piece.memory());
            let _ = board.boundary();
        }
        let mut words = [0; USER.len()];
        for (word, at) in words.iter_mut().zip(USER) {
            *word = user.view().word(at * 4).unwrap_or(0);
        }
        board.say(format_args!(
            "the channel's page, words 16 to 19, 22 to 24, 34 to 36: {words:x?}"
        ));
        // Read once, so that what follows is about what was told.
        let marks = [0, 1].map(|which| (memory.mark(which), memory.number(which)));
        for ((mark, wanted), name) in marks.into_iter().zip(["A", "B"]) {
            let _ = board.boundary();
            board.say(format_args!(
                "mark {name}: {:#010x}, wanted {:#010x}",
                mark.unwrap_or(0),
                wanted.unwrap_or(0)
            ));
        }
        let _ = board.boundary();
        let view = buffer.view();
        let [first, second] = [0, 4].map(|at| view.word(at).unwrap_or(0));
        board.say(format_args!(
            "the method buffer begins with {first:#x} {second:#x}"
        ));
        let _ = board.boundary();
        let mut bytes = [0; 16];
        for (at, byte) in bytes.iter_mut().enumerate() {
            *byte = target.view().byte(regs::COPY_BYTES + at).unwrap_or(0);
        }
        board.say(format_args!("the target begins with {}", Bytes(&bytes)));
        let which = match self.reached {
            Reached::MarkA => 0,
            Reached::MarkB => 1,
            _ => return,
        };
        let _ = board.boundary();
        let (mark, wanted) = marks[which];
        if mark == wanted {
            board.say(format_args!("so the mark did come, too late"));
        } else if which == 0 && get == Some(0) && memory.read_up_to() == Some(0) {
            board.say(format_args!("so the channel never ran"));
        } else {
            board.say(format_args!(
                "so commands may have been fetched, but they were not finished"
            ));
        }
    }
}
