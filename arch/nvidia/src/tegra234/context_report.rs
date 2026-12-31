// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the GPU can tell after step 7 has failed. Only reads, before the stop
//! clears anything. No value ends it, and each group is announced and sent
//! before the next.
//!
//! Never read here, because they do not answer: the bus errors of the PMU, FECS
//! and GPCCS as those cores show them, and the GSP's memory access.

use super::access::answered;
use super::channel_run::ChannelMemory;
use super::compute::Step;
use super::copy_report::{Explained, FAULT, PBDMA, RUNLIST};
use super::first_context::Unfinished;
use super::prepare::show_flags;
use super::regs::{self, Register};
use super::report::{show_memory, show_pmu};
use super::steps::{Board, Failure};

/// How far the step had come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reached {
    Look,
    /// The first writes.
    Engine,
    /// From here the GPU has addresses of ours.
    Tables,
    /// And from here FECS may work with them.
    Bind,
    State,
    Methods,
    Save,
    Channel,
    Submit,
    /// The GPU knows the channel.
    Submitted,
    MarkC1,
    MarkC2,
    Checks,
    /// Step 8.
    FirstLaunch,
    ManyLaunches,
    LongLaunches,
    /// Step 9.
    Numbers,
    FirstProduct,
    Products,
    Minute,
    Window,
    /// Step 10.
    Compared,
    Answer,
    Checked,
    Stop,
    After,
}

impl Reached {
    const fn name(self) -> &'static str {
        match self {
            Self::Look => "while it only looked. Nothing was changed in this step",
            Self::Engine => "with the first settings of the engine",
            Self::Tables => "with the memory for the context and the reset of its state",
            Self::Bind => "with FECS's bind of the first context",
            Self::State => "with the engine's first state, lists 5, 4, 28 and 34",
            Self::Methods => "with the start values of the methods, list 7",
            Self::Save => "with FECS's save of the first context, or its copy",
            Self::Channel => "with the setup of channel and runlist",
            Self::Submit | Self::Submitted => "with the submit of the channel",
            Self::MarkC1 => "with the first commands, the host's own mark",
            Self::MarkC2 => "with the second commands, the compute class and a mark",
            Self::Checks => "with the looks after both marks",
            Self::FirstLaunch => "with the first vector_add",
            Self::ManyLaunches => "with the 100 launches of vector_add",
            Self::LongLaunches => "with the 100 launches of write_last",
            Self::Numbers => "with the numbers for the matrix products",
            Self::FirstProduct => "with the first matrix product",
            Self::Products => "with the matrix products",
            Self::Minute => "with the minute of matrix products",
            Self::Window => "with the matrix products from high memory",
            Self::Compared => "with the products of one token of the model, compared",
            Self::Answer => "with the answer of the model",
            Self::Checked => "with the second pass over the answer, compared",
            Self::Stop => "with the stop of the channel, after both marks",
            Self::After => "with the last looks",
        }
    }
}

const STATE: &[Register] = &[
    regs::GR_STATUS,
    regs::GR_STATUS_1,
    regs::GR_ENGINE_STATUS,
    regs::GR_ACTIVITY_0,
    regs::GR_ACTIVITY_1,
    regs::GR_ACTIVITY_4,
];
const EVENTS: &[Register] = &[
    regs::GR_INTERRUPTS,
    regs::GR_EXCEPTIONS,
    regs::GR_EXCEPTIONS_1,
    regs::GR_CLASS_ERROR,
    regs::GR_FECS_INTERRUPTS,
    regs::GR_INTERRUPTS_ON,
    regs::GR_EXCEPTIONS_ON,
    regs::GR_EXCEPTIONS_1_ON,
];
const TRAPPED: &[Register] = &[
    regs::TRAPPED_ADDRESS,
    regs::TRAPPED_LOW,
    regs::TRAPPED_HIGH,
    regs::TRAPPED_MACRO,
];
const UNITS: &[Register] = &[
    regs::FE_ERROR,
    regs::FE_ERROR_INFO,
    regs::MACRO_ERROR,
    regs::MACRO_ERROR_INFO,
    regs::MEMFMT_ERROR,
    regs::PD_ERROR,
    regs::SCC_ERROR,
    regs::DS_ERROR,
    regs::SSYNC_ERROR,
    regs::SKED_ERROR,
    regs::FE_IDLE_INFO,
    regs::SKED_ACTIVITY,
];
const FECS: &[Register] = &[
    regs::FECS_WORDS,
    regs::FECS_INTERRUPTS,
    regs::FECS_NO_CONTEXT,
    regs::FECS_CPU,
    regs::FECS_MEMORY,
    regs::FECS_PLACE,
    regs::FECS_STATUS,
    regs::FECS_IDLE,
    regs::GPCCS_CPU,
];
const GPC: &[Register] = &[
    regs::GPC_ACTIVITY_0,
    regs::GPC_ACTIVITY_1,
    regs::GPC_ACTIVITY_2,
    regs::GPC_ACTIVITY_3,
    regs::GPC_ACTIVITY_4,
    regs::GPC_EXCEPTIONS,
    regs::GPCCS_ERROR,
    regs::GPC_MMU_ERROR,
    regs::TPC_ACTIVITY,
    regs::TPC_EXCEPTIONS,
];
const SMS: &[Register] = &[
    regs::WARP_ERROR_0,
    regs::WARP_ERROR_1,
    regs::SM_ERROR_0,
    regs::SM_ERROR_1,
    regs::WARP_ERROR_LOW_0,
    regs::WARP_ERROR_LOW_1,
    regs::WARP_ERROR_HIGH_0,
    regs::WARP_ERROR_HIGH_1,
    regs::SM_STATUS_0,
    regs::SM_STATUS_1,
    regs::WARPS_VALID_0_0,
    regs::WARPS_VALID_0_1,
    regs::WARPS_VALID_1_0,
    regs::WARPS_VALID_1_1,
];

impl<B: Board> Step<'_, '_, B> {
    /// Everything that may explain the failure. The temperature monitor gets
    /// its turns, and may switch the board off.
    pub(super) fn report(&mut self, why: Failure) {
        let part = self.reached.name();
        let number = self.own.number;
        let board = &mut *self.going.board;
        let _ = board.boundary();
        board.say(format_args!("Step {number} has failed {part}: {why}"));
        let _ = board.boundary();
        // First: what follows may be refused, too.
        let _ = show_flags(
            self.window,
            board,
            match number {
                7 => "step 7",
                8 => "step 8",
                9 => "step 9",
                _ => "step 10",
            },
        );
        if let Some((region, entry)) = self.own.entry {
            self.going.tell(format_args!(
                "it was writing list {region}, entry {entry}, or what came before it is refused \
                 only now"
            ));
        }
        self.tell_unfinished();
        for (name, registers) in [
            ("the graphics engine", STATE),
            ("its events", EVENTS),
            ("a method that it refused", TRAPPED),
            ("its units", UNITS),
            ("FECS and GPCCS", FECS),
            ("GPC 0", GPC),
            ("the SMs", SMS),
        ] {
            self.show(name, registers);
        }
        self.explain_method();

        // Taken out and put back: it gives the registers, and is not touched.
        let host = self.host.take();
        if let Some(host) = &host {
            self.group("the channel", |_| Some(host.channel()), &[regs::CHANNEL_1]);
            self.group("the PBDMA", |r| Some(host.pbdma(r)), PBDMA);
            self.group("the runlist", |r| Some(host.runlist(r)), RUNLIST);
            if host.other_pbdma(regs::PBDMA_PUT).is_some() {
                self.group("the second PBDMA", |r| host.other_pbdma(r), &PBDMA[..4]);
            }
        }
        self.host = host;
        self.group("memory faults", Some, FAULT);
        self.marks(why);
        self.tell_last_launch(why);
        self.tell_gap();
        show_pmu(self.window, self.going.board, Some(self.pmu));
        show_memory(self.going.board, self.pmu);
    }

    fn tell_unfinished(&mut self) {
        let left = match self.own.unfinished {
            Unfinished::None => return,
            Unfinished::Limits => [true, false, false],
            Unfinished::AutoIdle => [true, true, false],
            Unfinished::Bundles => [true, true, true],
        };
        let [limits, idle, bundles] = left.map(|left| if left { "still changed" } else { "usual" });
        self.going.tell(format_args!(
            "not every setting for the lists was taken back: limits {limits}, going idle by \
             itself {idle}, way of the bundles {bundles}. They stay so"
        ));
    }

    /// Print those of these registers, each with all of its row, that are not
    /// 0. The others are counted.
    fn show(&mut self, name: &str, registers: &[Register]) {
        let Some(first) = registers.first() else {
            return;
        };
        let _ = self.going.board.boundary();
        self.going
            .board
            .announce(format_args!("read {name}, at {:#08x}", first.offset()));
        let (mut zeros, mut silent) = (0, 0);
        for register in registers
            .iter()
            .flat_map(|register| (0..).map_while(|row| register.row(row)))
        {
            if self.is_silent(register) {
                silent += 1;
                continue;
            }
            match self.window.read_unjudged(register) {
                Ok(0) => zeros += 1,
                Ok(value) => self
                    .going
                    .tell(format_args!("{}", Explained(register, value))),
                // Not on the list: nothing to show.
                Err(_) => {}
            }
        }
        self.going.tell(format_args!(
            "{name}: {zeros} registers more read 0, {silent} did not answer before"
        ));
        self.going.board.flush();
    }

    /// Which method the engine did not take, in words.
    fn explain_method(&mut self) {
        let mut read = |register| {
            let value = self.window.read_unjudged(register).ok()?;
            answered(register, value).ok()
        };
        let events = read(regs::GR_INTERRUPTS).unwrap_or(0) & regs::GRAPHICS_ERRORS;
        let (Some(trapped), true) = (read(regs::TRAPPED_ADDRESS), events != 0) else {
            return;
        };
        let code = read(regs::GR_CLASS_ERROR).unwrap_or(0) & regs::CLASS_ERROR_MASK;
        let refused = read(regs::FE_ERROR_INFO).unwrap_or(0) & regs::CLASS_ERROR_MASK;
        let subchannel = trapped >> regs::TRAPPED_SUBCHANNEL_SHIFT & regs::TRAPPED_SUBCHANNEL_MASK;
        self.going.tell(format_args!(
            "the last trapped method is {:#x} on subchannel {subchannel}, class error {code:#x}{}",
            trapped & regs::TRAPPED_METHOD_MASK,
            if refused == regs::COMPUTE_CLASS {
                ". The compute class is refused on this subchannel"
            } else {
                ""
            }
        ));
    }

    /// The marks, as far as they are there now. And what that means, if the step
    /// has ended because of them or of an event.
    fn marks(&mut self, why: Failure) {
        let Some(memory) = &self.memory else {
            return;
        };
        let board = &mut *self.going.board;
        for line in [0, 1]
            .into_iter()
            .filter_map(|which| memory.mark_line(which))
        {
            board.clean_and_invalidate(line);
        }
        if let Some(line) = memory.shared_line() {
            board.clean_and_invalidate(line);
        }
        let _ = board.boundary();
        // Read once, so that what follows is about what was told.
        let marks = [0, 1].map(|which| (memory.mark(which), memory.number(which)));
        let there = marks.map(|(mark, wanted)| mark == wanted);
        for ((mark, wanted), name) in marks.into_iter().zip(["C1", "C2"]) {
            board.say(format_args!(
                "mark {name}: {:#010x}, wanted {:#010x}",
                mark.unwrap_or(0),
                wanted.unwrap_or(0)
            ));
            let _ = board.boundary();
        }
        if !matches!(
            why,
            Failure::NoMark(..)
                | Failure::LateMark(..)
                | Failure::WrongMark(..)
                | Failure::Event(..)
        ) {
            // Told to stop, or something else: the marks did not get their time.
            return;
        }
        let get = memory.read_up_to().unwrap_or(0);
        let text = match (self.reached, there) {
            (Reached::MarkC1, [true, _]) | (Reached::MarkC2, [_, true]) => {
                "so the mark did come, too late"
            }
            (Reached::MarkC1, _) if get == 0 => "so the channel never ran",
            (Reached::MarkC1, _) => {
                "so commands were fetched, but the host left no mark. The compute class is not \
                 asked for there yet"
            }
            (Reached::MarkC2, _) => {
                "so the channel runs. The compute context was not loaded, the class is refused, or \
                 the engine hangs"
            }
            _ => return,
        };
        board.say(format_args!("{text}"));
    }
}
