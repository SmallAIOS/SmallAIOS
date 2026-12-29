// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the GPU can tell after step 5 has failed. Every try costs a cold
//! start, so it is asked for all of it. Only reads, no value ends it, and each
//! group is announced and sent before the next: the first one that stops the
//! chip is then the last line.

use core::fmt;

use super::access::{answered, Window};
use super::acr::Seen;
use super::pmu::{Bytes, Pmu};
use super::prepare::show_flags;
use super::region::View;
use super::regs::{self, Register};
use super::steps::{Board, Failure};

/// How far the step had come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Before,
    Started,
    Commands,
    Cores,
    Watch,
}

impl Part {
    const fn name(self) -> &'static str {
        match self {
            Self::Before => "before the PMU's start",
            Self::Started => "after the PMU's start, before its first message",
            Self::Commands => "with the two commands for the PMU",
            Self::Cores => "with FECS and GPCCS",
            Self::Watch => "in the watch after it",
        }
    }
}

const ALWAYS: &[Register] = &[regs::PMU_STATE, regs::PMU_BOOT_RESULT];

/// Only while the PMU is open.
const PMU: &[Register] = &[
    regs::PMU_CPU,
    regs::PMU_BUS_ERROR,
    regs::PMU_BUS_ERROR_FECS,
    regs::PMU_BUS_ERROR_HOST,
    regs::PMU_BUS_ADDRESS,
    regs::PMU_BUS_DATA,
    regs::PMU_BUS_LIMIT,
    regs::PMU_BUS_CONTROL,
    regs::PMU_RESET,
    regs::PMU_INTERRUPTS,
    regs::PMU_INTERRUPT_MASK,
    regs::PMU_INTERRUPT_TARGET,
    regs::PMU_COMMAND_HEAD,
    regs::PMU_COMMAND_TAIL,
    regs::PMU_MESSAGE_HEAD,
    regs::PMU_MESSAGE_TAIL,
    regs::PMU_LOG_WRITTEN,
    regs::PMU_LOG_READ,
    regs::PMU_INSTANCE,
    regs::PMU_ECC,
    regs::PMU_WORDS,
    regs::PMU_DEBUG,
];

/// Only after the commands began: before that, nobody knows what they answer.
const CORES: [(&str, &[Register]); 3] = [
    (
        "FECS",
        &[
            regs::FECS_CPU,
            regs::FECS_SIGNED,
            regs::FECS_WORDS,
            regs::FECS_TRACE,
            regs::FECS_CONTEXT,
        ],
    ),
    (
        "GPCCS",
        &[regs::GPCCS_CPU, regs::GPCCS_WORDS, regs::GPCCS_TRACE],
    ),
    (
        "more of FECS, GPCCS and the graphics engine",
        &[
            regs::FECS_INTERRUPTS,
            regs::FECS_STATUS,
            regs::FECS_IDLE,
            regs::FECS_PLACE,
            regs::GPCCS_PLACE,
            regs::GR_INTERRUPTS,
            regs::GR_STATUS,
        ],
    ),
];

const FAULTS: &[Register] = &[
    regs::FAULT_ADDRESS_LOW,
    regs::FAULT_ADDRESS_HIGH,
    regs::FAULT_SOURCE_LOW,
    regs::FAULT_SOURCE_HIGH,
    regs::FAULT_INFO,
    regs::FAULT_STATE,
];

/// The temperature monitor gets its turns, and may switch the board off.
#[inline(never)]
pub(super) fn report<B: Board>(
    window: &mut Window<B::Registers>,
    board: &mut B,
    pmu: Option<&mut Pmu>,
    part: Part,
    why: Failure,
) {
    let _ = board.boundary();
    board.say(format_args!("Step 5 has failed {}: {why}", part.name()));
    let _ = board.boundary();
    // First: what follows may be refused, too.
    let _ = show_flags(window, board, "step 5");
    show_pmu(window, board, pmu);
    if part >= Part::Commands {
        for (name, registers) in CORES {
            group(window, board, name, registers);
        }
    }
    group(window, board, "memory faults", FAULTS);
}

/// The PMU's registers as long as it is open, and the rest of its log.
pub(super) fn show_pmu<B: Board>(
    window: &mut Window<B::Registers>,
    board: &mut B,
    pmu: Option<&mut Pmu>,
) {
    group(window, board, "the PMU's state", ALWAYS);

    let _ = board.boundary();
    board.announce(format_args!(
        "read the PMU, from {:#08x}, as long as it is open",
        PMU[0].offset()
    ));
    let mut open = None;
    for register in PMU {
        open = is_open(window);
        if open.is_none() {
            board.say(format_args!("the PMU is closed: nothing more was read"));
            break;
        }
        show(window, board, *register);
    }
    board.flush();
    if let Some(pmu) = pmu {
        let _ = board.boundary();
        board.announce(format_args!(
            "read the rest of the PMU's log through {:#08x}",
            regs::PMU_DATA.offset()
        ));
        let open = open.and_then(|()| is_open(window)).is_some();
        pmu.show_rest(window, board, open);
    }
}

fn is_open<R: super::access::Registers>(window: &mut Window<R>) -> Option<()> {
    let state = window.read_quietly(regs::PMU_STATE).ok()?;
    (state >> regs::CORE_LOCKED_BIT & 1 == 0).then_some(())
}

fn group<B: Board>(
    window: &mut Window<B::Registers>,
    board: &mut B,
    name: &str,
    registers: &[Register],
) {
    let _ = board.boundary();
    board.announce(format_args!(
        "read {name}, from {:#08x}",
        registers[0].offset()
    ));
    for register in registers {
        show(window, board, *register);
    }
    board.flush();
}

/// Values of a register with several rows, on one line, and the most rows.
const ON_A_LINE: usize = 6;
const MOST_ROWS: usize = regs::FECS_MAILBOXES as usize;

/// Print a register, or all its rows. All are read first: a line takes long,
/// and the PMU may close meanwhile.
fn show<B: Board>(window: &mut Window<B::Registers>, board: &mut B, register: Register) {
    let mut values = [0; MOST_ROWS];
    let mut count = 0;
    let rows = (0..).map_while(|index| register.row(index));
    for (value, row) in values.iter_mut().zip(rows) {
        let Ok(read) = window.read_unjudged(row) else {
            return;
        };
        *value = read;
        count += 1;
    }
    for (line, values) in (0..).zip(values[..count].chunks(ON_A_LINE)) {
        let _ = board.boundary();
        let Some(first) = register.row(line * ON_A_LINE as u32) else {
            return;
        };
        match values {
            [one] => board.say(format_args!("{}", Seen(first, *one))),
            many => board.say(format_args!(
                "{:#08x} {}:{}",
                first.offset(),
                first.name(),
                Many(register, many)
            )),
        }
    }
}

struct Many<'a>(Register, &'a [u32]);

impl fmt::Display for Many<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for value in self.1 {
            let silent = answered(self.0, *value).is_err();
            write!(f, " {value:#x}{}", if silent { " (no answer)" } else { "" })?;
        }
        Ok(())
    }
}

/// How much of the crash dump and the trace is shown.
const SHOWN: usize = 64;
/// Bytes on one line.
const LINE: usize = 32;

/// What the program wrote to our memory, and what we last said to each other.
/// After the flush, and after the CPU has forgotten what it knew.
pub(super) fn show_memory<B: Board>(board: &mut B, pmu: &Pmu) {
    let memory = pmu.memory();
    for (name, view) in ["crash dump", "trace"]
        .into_iter()
        .zip(memory.dump_and_trace())
    {
        let _ = board.boundary();
        let written = (0..view.length())
            .filter(|at| view.byte(*at) != Some(0))
            .count();
        board.say(format_args!("the PMU's {name}: {written} bytes not zero"));
        if written > 0 {
            show_bytes(board, name, &first_bytes(&view));
        }
    }
    let [command, message] = pmu.slots();
    let command = command.and_then(|slot| memory.read_command(slot));
    let message = message.and_then(|slot| memory.read_message(slot));
    for (name, bytes) in [("last command", command), ("last message", message)] {
        if let Some(bytes) = bytes {
            show_bytes(board, name, &bytes);
        }
    }
}

fn first_bytes(view: &View<'_>) -> [u8; SHOWN] {
    let mut bytes = [0; SHOWN];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = view.byte(at).unwrap_or(0);
    }
    bytes
}

fn show_bytes<B: Board>(board: &mut B, name: &str, bytes: &[u8]) {
    for part in bytes.chunks(LINE) {
        let _ = board.boundary();
        board.say(format_args!("{name}: {}", Bytes(part)));
    }
}
