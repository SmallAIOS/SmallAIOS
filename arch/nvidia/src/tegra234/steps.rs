// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The steps, in order, and what ends them. See the "ladder" in the design of
//! OpenSpec `orin-ga10b-compute-v1`. This file has steps 1 and 2; step 3 is in
//! `prepare.rs`, step 4 in `acr.rs`, step 5 in `programs.rs`, step 6 in
//! `copy.rs`, step 7 in `compute.rs`, and steps 8 to 10, on the same channel, in
//! `vector_run.rs`, `matrix_run.rs` and `answer_run.rs`.
//!
//! A failure in step 1 or 2 leaves the GPU as it is and the board running.
//! From the first write of step 3 on, every failure switches the board off.

use core::fmt;

use smallaios_kernel::fdt::Fdt;
use smallaios_kernel::tegra234::bpmp::{Error, Request};
use smallaios_kernel::tegra234::gpu;
use smallaios_kernel::work_gate::Reason;

use super::access::{Powered, Registers, Window};
use super::acr::{self, Loaded};
use super::acr_files;
use super::acr_walk::{Bounds, Wrong};
use super::answer::Model;
use super::channel_walk;
use super::compute;
use super::context_lists;
use super::context_walk;
use super::copy::{self, Case, Choice};
use super::copy_report::Explained;
use super::image::Image;
use super::matrix;
use super::netlist::Refusal;
use super::node::{self, NodeError};
use super::pmu_walk;
use super::prepare::{self, Prepared};
use super::probe;
use super::programs::{self, Running};
use super::region::{self, High, Ours, Region};
use super::regs::{self, Register};
use super::vector;

/// The highest step this image knows.
pub const LAST_STEP: u32 = 10;
/// The one that copies. It needs a [`Choice`].
pub const COPY_STEP: u32 = 6;
/// The one that makes the first context. All after it need our kernels.
pub const CONTEXT_STEP: u32 = 7;
/// The first one with kernels. The one after it needs one more kernel.
pub const KERNEL_STEP: u32 = 8;
/// The one in which a model answers. It needs the kernel of the one before, and
/// memory for weights.
pub const ANSWER_STEP: u32 = 10;

/// The first one that runs signed firmware.
const FIRST_SIGNED_STEP: u32 = 4;
const COUNTDOWN_SECONDS: u64 = 20;
/// Between two requests to cut the power.
const ASK_AGAIN_SECONDS: u64 = 10;
const STEP_1_MS: u64 = 2000;
const STEP_2_MS: u64 = 3000;
/// Between switching on and the first access.
const SETTLE_US: u64 = 1000;
/// The end of the protected memory may name its last 128 KiB instead of the
/// byte after them: the size seen on a Nano is that much short of 8 MiB. So
/// this much behind it must be free of our memory, too.
const PROTECTED_MARGIN: u64 = 128 * 1024;

/// A range of memory the kernel uses. The end is the first byte after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub name: &'static str,
    pub start: u64,
    pub end: u64,
}

/// Seconds for which a board watches the GPU after the last step.
pub const WATCH_SECONDS: u64 = 120;

/// What the steps need from the machine.
pub trait Board {
    type Registers: Registers;
    /// How long the GPU is watched after the last step: [`WATCH_SECONDS`]. A test may
    /// say less.
    const WATCH_SECONDS: u64;

    fn device_tree(&self) -> Option<Fdt<'_>>;
    /// Send one request through the temperature monitor's client.
    fn ask(&mut self, request: Request) -> Result<[u32; 2], Error>;
    /// Look after temperature, fan and heartbeat if it is time, then say
    /// whether work may go on.
    fn boundary(&mut self) -> Result<(), Reason>;
    /// Whether new work may begin now. Stricter than [`Board::boundary`],
    /// which lets work go on that began before the chip got warm.
    fn may_begin(&mut self) -> Result<(), Reason>;
    /// Whether step 2 also reads which units of the GPU are in force: only in
    /// the reading stage of `orin-llm-speed-v1`, when its line is in the
    /// stage file.
    #[cfg(feature = "orin-rates")]
    fn reads_units(&self) -> bool {
        false
    }
    /// What step 2 read of the units in force, if [`Board::reads_units`]:
    /// the masks of the TPCs of GPC 0 and of the FBPs that are switched off.
    /// None for a register that did not answer.
    #[cfg(feature = "orin-rates")]
    fn units_in_force(&mut self, _tpcs_off: Option<u32>, _fbps_off: Option<u32>) {}
    /// The minute of step 9's case 2 begins, or has ended well: the looks at
    /// the module's input in it are counted.
    #[cfg(feature = "orin-rates")]
    fn minute(&mut self, _begins: bool) {}
    /// Step 9's case 1 has passed, and step 10 follows: a stage that raises a
    /// rate does so now, with `launch` as its steady load. Each call is one
    /// matrix product like those of Granite, compared with the CPU's. An error
    /// says that the GPU has failed: then nothing is launched any more.
    ///
    /// It has no `self`, as the launches need the board themselves.
    #[cfg(feature = "orin-rates")]
    fn raise_with(_launch: &mut dyn FnMut() -> Result<(), &'static str>) {}
    /// Called right before the first write that a power cycle alone can undo.
    /// From now on a crash of the kernel must switch the board off, too.
    fn changes_now(&mut self);
    /// Whether the register window is mapped already, or could be. Changes
    /// nothing.
    fn look_at_window(&mut self) -> Result<bool, &'static str>;
    /// Map the register window, or leave everything as it is.
    fn map_window(&mut self, power: &Powered) -> Result<Self::Registers, &'static str>;
    /// The ranges of memory the kernel uses, by index. The GPU's own region
    /// comes first, so that it is named and not what surrounds it.
    fn memory(&self, index: usize) -> Option<Memory>;
    /// The memory set aside for the GPU. There with a limit of 3 or more.
    fn region(&mut self) -> Option<&mut Region>;
    /// What the person at the board wants of step 6. Asked only with a limit
    /// of 6 or more.
    fn choice(&self) -> Choice;
    /// The memory above the region, if the choice needs it and it is there.
    fn high(&mut self) -> Option<&mut High>;
    /// Write what the CPU's caches hold of this memory to memory where it
    /// differs, and forget it, so that the next read is from memory.
    fn clean_and_invalidate(&mut self, memory: Ours);
    /// A firmware file, checked. Those that the permitted steps need are
    /// there.
    fn firmware(&self, name: &str) -> Option<&'static [u8]>;
    /// Our compiled kernels, checked against their manifest. Asked only with a
    /// limit of 8 or more.
    fn kernels(&self) -> Option<Image<'static>>;
    /// Which case of step 9 the person at the board wants. Asked only with a
    /// limit of 9 or more.
    fn matrix_case(&self) -> matrix::Case;
    /// The window with weights, if the case or step 10 needs it and it is there.
    fn window(&mut self) -> Option<&mut region::Window>;
    /// Bytes of the weights of the model that [`Board::model`] would give.
    fn model_bytes(&self) -> Option<usize>;
    /// A model that has answered on the CPU, for step 10. It is given once.
    fn model(&mut self) -> Option<&'static mut dyn Model>;
    /// How long case 2 of step 9 goes on: [`matrix::MINUTE_SECONDS`]. A test may
    /// say less.
    fn matrix_seconds(&self) -> u64;
    /// The most rows of a matrix in step 9: [`matrix::MOST_ROWS`]. A test may take
    /// fewer: a multiple of 128.
    fn most_rows(&self) -> u32;
    /// A counter that always runs, and its counts per second.
    fn now(&mut self) -> u64;
    fn frequency(&self) -> u64;
    /// Nothing to do for about a millisecond.
    fn idle(&mut self);
    fn say(&mut self, line: fmt::Arguments<'_>);
    /// The same with the mark for something that comes next.
    fn say_next(&mut self, line: fmt::Arguments<'_>);
    /// Wait until the serial port has sent what it was given.
    fn flush(&mut self);

    /// A line that is out before this returns. The port tells only roughly
    /// when it is done, so what waits before the line goes out first.
    fn announce(&mut self, line: fmt::Arguments<'_>) {
        self.flush();
        self.say_next(line);
        self.flush();
    }
}

/// Why a step ended early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Node(NodeError),
    Window(&'static str),
    /// The power controller refused a request or did not answer it.
    Request(&'static str, Error),
    /// The gate for work was closed.
    Stopped(Reason),
    /// The gate takes no new work, right before the first change.
    NotAccepted(Reason),
    /// The step took longer than this many milliseconds.
    TimeUp(u64),
    /// Not on this step's list. No access was made.
    NotListed(Register),
    /// The register read all ones, or that there is no such register.
    NoAnswer(Register, u32),
    WrongChip(u32),
    Fuse(Register, u32, &'static str),
    /// A GPC clock's rate, read back.
    Rate(&'static str, u64),
    /// Last value of the command, and the error status.
    RingTimeout(u32, Option<u32>),
    /// Result and error status.
    RingFailed(u32, Option<u32>),
    /// The two bounds as read.
    NoProtectedMemory(u32, u32),
    Overlap(u64, u64, Memory),
    MemoryUnknown,
    /// Address of the first changed byte in a guard band.
    GuardChanged(u64),
    /// A firmware file that should be there.
    NoFile(&'static str),
    Netlist(Refusal),
    NoMemory,
    /// Another number of GPCs than one.
    Gpcs(u32),
    /// The size register of the device table.
    DeviceTable(u32),
    DeviceRows(&'static str),
    /// The rows of the graphics engine.
    Engine([u32; 3]),
    /// The graphics engine's clock control.
    EngineClock(u32),
    /// Read back after it was written.
    NotKept {
        register: Register,
        wanted: u32,
        read: u32,
    },
    /// Some bits of a register did not change in time.
    Timeout {
        register: Register,
        mask: u32,
        wanted: u32,
        last: u32,
    },
    /// List and entry: changed in memory since the file was checked.
    BadEntry(u32, usize),
    /// Ring error status, that of the GPCs, and bus errors, after they were
    /// acknowledged.
    FlagsStay([u32; 3]),
    RingFault(u32),
    WritesRefused,
    /// A firmware file of the signed loader.
    Files(acr_files::Refusal),
    /// The image for the signed loader: making it, and the check of it.
    Build(&'static str),
    Image(Wrong),
    /// The bounds of the protected memory as they are now.
    ProtectedMoved(u64, u64),
    /// Reset and state of the PMU.
    PmuAway(u32, u32),
    /// Why the signed loader is not started, or did not pass.
    Loader(&'static str),
    LoadRefused,
    /// A core did not get there: its last value that was one, and the limit in
    /// milliseconds.
    NeverThere(Register, Option<u32>, u64),
    /// Whose boot ROM, and its result.
    BootRom(&'static str, u32),
    /// The signed loader's error code, and what it says about it.
    Acr(u32, u32),
    /// Memory errors of the GSP, now and before the start.
    GspMemory(u32, u32),
    /// The PMU's bus error, now and before the start.
    PmuBusError(u32, u32),
    /// Address of the first changed byte in memory that nobody was given.
    RestChanged(u64),
    /// The PMU's program: what is wrong with it.
    Pmu(&'static str),
    /// The memory for the PMU's program, looked at before its start or after.
    PmuMemory(pmu_walk::Wrong),
    /// Its error interrupts, now and before the start.
    PmuInterrupt(u32, u32),
    /// Its log: what of it, and the value.
    PmuLog(&'static str, u32),
    /// A place in one of its queues.
    Queue(Register, u32),
    /// A message, and four of its bytes.
    Message(&'static str, [u8; 4]),
    /// Something did not come in so many milliseconds.
    Silent(&'static str, u64),
    /// A command was not done.
    NoReply {
        command: &'static str,
        taken: bool,
        answered: bool,
    },
    /// During the watch nobody could look at the PMU for so many milliseconds.
    PmuGone(u64),
    /// The result of a command.
    CommandFailed(&'static str, u8),
    PmuNotStarted,
    /// Ring error status, that of the GPCs, and bus errors.
    Refused([u32; 3]),
    /// The TPCs of the GPC: which register, and its value.
    Layout(Register, u32),
    /// FECS says something else than that it is ready, or nothing: its ready
    /// word and its error word.
    Fecs(u32, Option<u32>),
    ImageSize(u32),
    /// The graphics engine is in reset: the engines as they are.
    GraphicsOff(u32),
    /// Others on the graphics engine's runlist are in reset: the engines as they
    /// are, and the bits that must be set.
    NeighboursOff(u32, u32),
    /// Why step 6 finds no copy engine in the device table.
    NoCopyEngine(&'static str),
    /// Something of the runlist or its engine is not as it must be.
    Runlist(Register, u32, &'static str),
    /// Which parts the copy engines have.
    CopyParts(u32),
    /// The channel cannot be made.
    Channel(&'static str),
    /// Its memory, looked at before the submit or after.
    ChannelMemory(channel_walk::Wrong),
    /// An event or a fault while the channel was in use.
    Event(Register, u32),
    /// The mark did not come in so many milliseconds. How much of the ring the
    /// chip has read.
    NoMark(&'static str, u64, u32),
    /// It came, but only after so many microseconds.
    LateMark(&'static str, u64),
    /// Another number is there: which mark, the number, and the one wanted.
    WrongMark(&'static str, u32, u32),
    /// The target is wrong: what, and its address. The second one is for the
    /// second look, after the first had found it right.
    Copied(&'static str, u64),
    CopiedLater(&'static str, u64),
    /// The channel is still on its PBDMA or engine: what they last said.
    NotStopped([Option<u32>; 2]),
    /// Numbers of GPCs and of TPCs in one.
    Units([u32; 2]),
    /// It got there, but only after so many microseconds, and the limit in
    /// milliseconds.
    Late(Register, u64, u64),
    /// The netlist breaks a rule of step 7.
    ContextFile(context_lists::Refused),
    /// The memory of step 7, looked at before its use or after.
    ContextMemory(context_walk::Wrong),
    /// The engine did not take an entry of a list, or did not become idle after
    /// it: region, entry, last status.
    ListHung(u32, usize, Option<u32>),
    /// What FECS was asked for, its answer, and its error word.
    FecsRefused(&'static str, u32, Option<u32>),
    /// The same without an answer.
    FecsSilent(&'static str, Option<u32>, Option<u32>),
    /// The window with weights, before step 1: from which address on memory does
    /// not hold what was written.
    Weights(u64),
    /// Steps 8 to 10: which launch, counted from 1, and what is wrong with it.
    Launch(u32, vector::Wrong),
    /// Step 10: what is wrong with the model's weights, a product that the CPU
    /// has compared, or the answer.
    Answer(&'static str),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = |f: &mut fmt::Formatter<'_>, error: Option<u32>| match error {
            Some(value) => write!(f, "{value:#x}"),
            None => f.write_str("unreadable"),
        };
        match *self {
            Self::Node(why) => write!(f, "{why}"),
            Self::Window(why) => write!(f, "register window: {why}"),
            Self::Request(what, Error::Refused(code)) => {
                write!(f, "the power controller refused to {what}: error {code}")
            }
            Self::Request(what, error) => {
                write!(f, "no answer to the request to {what} ({})", error.name())
            }
            Self::Stopped(why) => write!(f, "told to stop: {why}"),
            Self::NotAccepted(why) => write!(f, "no new work is accepted: {why}"),
            Self::TimeUp(limit) => write!(f, "it took longer than {limit} ms"),
            Self::NotListed(register) => {
                write!(f, "{} is not on this step's list", register.name())
            }
            Self::NoAnswer(register, value) => write!(
                f,
                "{} at {:#08x} does not answer, it reads {value:#010x}",
                register.name(),
                register.offset()
            ),
            Self::WrongChip(value) => write!(
                f,
                "unexpected chip, identity {value:#010x}, wanted number {:x}",
                regs::CHIP_GA10B
            ),
            Self::Fuse(register, value, wanted) => write!(
                f,
                "{} at {:#08x} reads {value:#x}, wanted {wanted}",
                register.name(),
                register.offset()
            ),
            Self::Rate(clock, rate) => write!(
                f,
                "the {clock} clock runs at {rate} Hz, wanted 1 to {} Hz",
                gpu::GPC_MAX_HZ
            ),
            Self::RingTimeout(last, error) => {
                write!(
                    f,
                    "the register ring did not finish: command at {:#08x} reads {last:#x}, \
                     wanted 0; error status ",
                    regs::RING_COMMAND.offset()
                )?;
                status(f, error)
            }
            Self::RingFailed(result, error) => {
                write!(
                    f,
                    "the register ring did not connect: result {result:#x}, wanted bit 0 set; \
                     error status "
                )?;
                status(f, error)
            }
            Self::NoProtectedMemory(start, end) => write!(
                f,
                "no protected memory (bounds read {start:#x} and {end:#x}): the signed loader \
                 cannot work"
            ),
            Self::Overlap(start, end, memory) => write!(
                f,
                "the protected memory {start:#x} to {end:#x} is too close to memory in use, {}: \
                 {:#x} to {:#x}",
                memory.name, memory.start, memory.end
            ),
            Self::MemoryUnknown => f.write_str("nobody knows which memory the kernel uses"),
            Self::GuardChanged(address) => write!(
                f,
                "a guard band has changed, first at {address:#x}: something wrote outside the \
                 GPU's memory"
            ),
            Self::NoFile(name) => write!(f, "the firmware file {name} was not read"),
            Self::Netlist(why) => write!(f, "the netlist file: {why}"),
            Self::NoMemory => f.write_str("there is no memory set aside for the GPU"),
            Self::Gpcs(count) => {
                write!(f, "the GPU has {count} GPCs, and this step knows only one")
            }
            Self::DeviceTable(value) => write!(
                f,
                "the device table's size register reads {value:#010x}, wanted version {} and 1 \
                 to {} rows",
                regs::TABLE_VERSION,
                regs::TABLE_ROWS_MOST
            ),
            Self::DeviceRows(why) => write!(f, "the device table: {why}"),
            Self::Engine([a, b, c]) => write!(
                f,
                "graphics engine 0 has the rows {a:#010x} {b:#010x} {c:#010x}, wanted an engine \
                 with reset number {}",
                regs::GRAPHICS_RESET
            ),
            Self::EngineClock(value) => write!(
                f,
                "the graphics engine's clock is stopped: {:#08x} reads {value:#010x}",
                regs::ENGINE_CLOCKS.offset()
            ),
            Self::NotKept {
                register,
                wanted,
                read,
            } => write!(
                f,
                "{} at {:#08x} reads {read:#x} after a write, wanted {wanted:#x}",
                register.name(),
                register.offset()
            ),
            Self::Timeout {
                register,
                mask,
                wanted,
                last,
            } => write!(
                f,
                "{} at {:#08x} did not get there in time: it reads {last:#x}, wanted {wanted:#x} \
                 in the bits {mask:#x}",
                register.name(),
                register.offset()
            ),
            Self::BadEntry(list, entry) => write!(
                f,
                "list {list}, entry {entry} may not be written: it changed since it was checked"
            ),
            Self::FlagsStay([ring, gpcs, bus]) => write!(
                f,
                "the error flags cannot be cleared (ring {ring:#x} {gpcs:#x}, bus {bus:#x}): \
                 refused writes can no longer be seen"
            ),
            Self::RingFault(value) => write!(
                f,
                "the register ring has a fault, error status {value:#x}, bits {:#x}",
                regs::RING_FAULTS
            ),
            Self::WritesRefused => {
                f.write_str("the GPU refused a write or had a bus error: see 'refused: yes' above")
            }
            Self::Files(why) => write!(f, "the firmware file {why}"),
            Self::Build(why) => write!(f, "the image for the signed loader cannot be made: {why}"),
            Self::Image(wrong) => write!(f, "the image for the signed loader is wrong: {wrong}"),
            Self::ProtectedMoved(start, end) => write!(
                f,
                "the protected memory is now at {start:#x} to {end:#x}, and was elsewhere in step 2"
            ),
            Self::PmuAway(reset, state) => write!(
                f,
                "the PMU is in reset or does not answer (reset {reset:#x}, state {state:#x}). The \
                 signed loader needs it and was not started"
            ),
            Self::Loader(why) => write!(f, "the signed loader: {why}"),
            Self::LoadRefused => f.write_str(
                "the GPU refused a write while the signed loader was handed over: see 'ERROR \
                 FLAGS' above. It was not started",
            ),
            Self::NeverThere(register, last, limit) => {
                write!(
                    f,
                    "{} at {:#08x} did not get there in {limit} ms: ",
                    register.name(),
                    register.offset()
                )?;
                match last {
                    Some(value) => write!(f, "its last value is {value:#x}")?,
                    None => f.write_str("it gave only error answers")?,
                }
                f.write_str(". A program that was started may still be running")
            }
            Self::BootRom(whose, result) => write!(
                f,
                "the boot ROM did not accept the {whose}, result {result:#x}"
            ),
            Self::Acr(code, about) => {
                write!(f, "the signed loader reports error {code:#x}: ")?;
                match code {
                    regs::ACR_SIGNATURE => {
                        f.write_str("it does not accept the signature of ")?;
                        match about {
                            regs::ID_PMU => f.write_str("the PMU's program"),
                            regs::ID_FECS => f.write_str("FECS's program"),
                            regs::ID_GPCCS => f.write_str("GPCCS's program"),
                            other => write!(f, "an unknown program, {other:#x}"),
                        }
                    }
                    regs::ACR_REGISTER => f.write_str(
                        "it could not reach a register. After a real cold start this points to \
                         the PMU, else it has run before in this power cycle",
                    ),
                    regs::ACR_WATCHDOG => f.write_str("its time ran out"),
                    regs::ACR_EXCEPTION => f.write_str("it crashed"),
                    _ => write!(f, "unknown, about {about:#x}"),
                }
            }
            Self::GspMemory(now, before) => write!(
                f,
                "memory errors in the GSP, {now:#x}, and {before:#x} before the start"
            ),
            Self::PmuBusError(now, before) => write!(
                f,
                "the PMU had a bus error, {now:#x}, and {before:#x} before the start"
            ),
            Self::RestChanged(address) => write!(
                f,
                "memory that nobody was given has changed, first at {address:#x}"
            ),
            Self::Pmu(why) => write!(f, "the PMU's program: {why}"),
            Self::PmuMemory(wrong) => {
                write!(f, "the memory of the PMU's program is not right: {wrong}")
            }
            Self::PmuInterrupt(now, before) => write!(
                f,
                "the PMU reports an error, interrupts {now:#x}, and {before:#x} before the start"
            ),
            Self::PmuLog(what, value) => {
                write!(f, "the PMU's log cannot be read: {what} is {value:#x}")
            }
            Self::Queue(register, value) => write!(
                f,
                "{} at {:#08x} reads {value:#x}, and the queue has {} places",
                register.name(),
                register.offset(),
                regs::QUEUE_LENGTH
            ),
            Self::Message(what, bytes) => write!(
                f,
                "a message of the PMU's: {what} ({:#x} {:#x} {:#x} {:#x})",
                bytes[0], bytes[1], bytes[2], bytes[3]
            ),
            Self::Silent(what, limit) => write!(f, "{what} did not come in {limit} ms"),
            Self::NoReply {
                command,
                taken,
                answered,
            } => write!(
                f,
                "the PMU did not do \"{command}\" in {} ms: {}",
                regs::ANSWER_MS,
                match (taken, answered) {
                    (false, false) => "it did not take the command",
                    (true, false) => "it took the command and gave no answer",
                    _ => "it answered and did not take the command",
                }
            ),
            Self::PmuGone(limit) => write!(
                f,
                "for {limit} ms the PMU was closed or gave only error answers, so nobody knows \
                 what its program does"
            ),
            Self::CommandFailed(command, result) => {
                write!(f, "the PMU could not do \"{command}\", result {result:#x}")
            }
            Self::PmuNotStarted => f.write_str(
                "the GPU refused an access: see 'ERROR FLAGS' above. The PMU was not started",
            ),
            Self::Refused([ring, gpcs, bus]) => write!(
                f,
                "the GPU refused an access or had an error (ring {ring:#x} {gpcs:#x}, bus \
                 {bus:#x})"
            ),
            Self::Layout(register, value) => write!(
                f,
                "{} at {:#08x} reads {value:#x}, and we know only {} PES with two TPCs each",
                register.name(),
                register.offset(),
                regs::PES_COUNT
            ),
            Self::Fecs(ready, error) => {
                write!(
                    f,
                    "FECS is not ready: {} reads {ready:#x}, {} ",
                    regs::FECS_READY.name(),
                    regs::FECS_ERROR.name()
                )?;
                status(f, error)
            }
            Self::ImageSize(value) => write!(
                f,
                "FECS gives {value:#x} as the size of a context, wanted {:#x} to {:#x}",
                regs::IMAGE_SIZE_LEAST,
                regs::IMAGE_SIZE_MOST
            ),
            Self::GraphicsOff(value) => write!(
                f,
                "the graphics engine is not out of reset, or would be put into it: {:#08x} reads \
                 {value:#x}. Nothing was written there",
                regs::ENGINES_SWITCH.offset()
            ),
            Self::NeighboursOff(value, wanted) => write!(
                f,
                "an engine on the graphics engine's runlist is in reset: {:#08x} reads {value:#x}, \
                 wanted {wanted:#x} of it. The host would stop before the first command",
                regs::ENGINES_SEEN.offset()
            ),
            Self::NoCopyEngine(why) => write!(
                f,
                "no copy engine that this step can use: {why}. See the device table above"
            ),
            Self::Runlist(register, value, why) => {
                write!(f, "{}: {why}", Explained(register, value))
            }
            Self::CopyParts(value) => write!(
                f,
                "{} at {:#08x} reads {value:#x}, wanted 1 to {} bits set",
                regs::COPY_PARTS.name(),
                regs::COPY_PARTS.offset(),
                regs::COPY_PARTS_MOST
            ),
            Self::Channel(why) => write!(f, "the channel cannot be made: {why}"),
            Self::ChannelMemory(wrong) => {
                write!(f, "the memory of the channel is not right: {wrong}")
            }
            Self::Event(register, value) => {
                write!(f, "the GPU reports a fault: {}", Explained(register, value))
            }
            Self::NoMark(which, limit, get) => write!(
                f,
                "mark {which} did not come in {limit} ms. The channel's page says it has read \
                 {get} entries of its ring"
            ),
            Self::LateMark(which, took) => write!(
                f,
                "mark {which} came too late, after {took} us. The channel works, but not as it \
                 should"
            ),
            Self::WrongMark(which, value, wanted) => {
                write!(f, "mark {which} is {value:#010x}, wanted {wanted:#010x}")
            }
            Self::Copied(what, address) => write!(
                f,
                "the copy is wrong: {what} at {address:#x} is not as in the source"
            ),
            Self::CopiedLater(what, address) => write!(
                f,
                "the copy was right at first and is not any more: {what} at {address:#x}. \
                 Something wrote after it had ended"
            ),
            Self::NotStopped([pbdma, engine]) => {
                write!(
                    f,
                    "the channel did not leave in {} ms: PBDMA ",
                    regs::PREEMPT_MS
                )?;
                status(f, pbdma)?;
                f.write_str(", engine ")?;
                status(f, engine)
            }
            Self::Units([gpcs, tpcs]) => write!(
                f,
                "the chip has {gpcs} GPCs with {tpcs} TPCs each, wanted {} TPCs in all",
                regs::TPCS_OF_THE_TYPE
            ),
            Self::Late(register, took, limit) => write!(
                f,
                "{} at {:#08x} got there too late, after {took} us, and the limit is {limit} ms",
                register.name(),
                register.offset()
            ),
            Self::ContextFile(why) => write!(f, "the netlist file: {why}"),
            Self::ContextMemory(wrong) => {
                write!(f, "the memory of the context is not right: {wrong}")
            }
            Self::ListHung(region, entry, last) => {
                write!(
                    f,
                    "the engine hung in list {region} at entry {entry}, its last status is "
                )?;
                status(f, last)
            }
            Self::FecsRefused(what, answer, error) => {
                write!(
                    f,
                    "FECS refused to {what}: its answer is {answer:#x}, its error word "
                )?;
                status(f, error)
            }
            Self::FecsSilent(what, last, error) => {
                write!(
                    f,
                    "FECS did not answer in {} ms when asked to {what}: its answer word is ",
                    regs::FECS_METHOD_MS
                )?;
                status(f, last)?;
                f.write_str(", its error word ")?;
                status(f, error)
            }
            Self::Weights(address) => write!(
                f,
                "the weights in high memory are not what was written, somewhere in the MiB from \
                 {address:#x} on"
            ),
            Self::Launch(number, why) => write!(f, "launch {number}: {why}"),
            Self::Answer(why) => write!(f, "the model: {why}"),
        }
    }
}

/// A step in progress.
pub(super) struct Going<'a, B> {
    pub board: &'a mut B,
    started: u64,
    limit_ms: u64,
}

impl<'a, B: Board> Going<'a, B> {
    pub(super) fn new(board: &'a mut B, limit_ms: u64) -> Self {
        let started = board.now();
        Self {
            board,
            started,
            limit_ms,
        }
    }

    /// Another step begins, with its own limit.
    pub(super) fn renew(&mut self, limit_ms: u64) {
        self.started = self.board.now();
        self.limit_ms = limit_ms;
    }

    /// Before everything a step does: housekeeping, then whether it may go
    /// on at all, and in time.
    pub(super) fn check(&mut self) -> Result<(), Failure> {
        self.board.boundary().map_err(Failure::Stopped)?;
        let passed = self.board.now().wrapping_sub(self.started);
        if passed >= self.board.frequency() / 1000 * self.limit_ms {
            return Err(Failure::TimeUp(self.limit_ms));
        }
        Ok(())
    }

    /// The line before a group of quiet accesses, and what comes before each
    /// line.
    pub(super) fn next(&mut self, line: fmt::Arguments<'_>) -> Result<(), Failure> {
        // May print a heartbeat, so it comes first.
        self.check()?;
        self.board.announce(line);
        Ok(())
    }

    /// A line that needs no other before it. A line takes long, and there may
    /// be several, so the temperature monitor gets its turn first. A closed
    /// gate is noticed by the next [`Going::check`].
    pub(super) fn tell(&mut self, line: fmt::Arguments<'_>) {
        let _ = self.board.boundary();
        self.board.say(line);
    }

    /// Microseconds since a count of the board's.
    pub(super) fn since(&mut self, start: u64) -> u64 {
        let counts = self.board.now().wrapping_sub(start);
        counts.saturating_mul(1_000_000) / self.board.frequency()
    }

    /// Wait without doing anything else. Only for a few milliseconds.
    pub(super) fn pause(&mut self, microseconds: u64) {
        let counts = (self.board.frequency() * microseconds).div_ceil(1_000_000);
        let start = self.board.now();
        while self.board.now().wrapping_sub(start) < counts {
            core::hint::spin_loop();
        }
    }

    /// A question whose refusal is an answer, too.
    pub(super) fn question(&mut self, request: Request) -> Result<Result<[u32; 2], i32>, Failure> {
        self.check()?;
        match self.board.ask(request) {
            Ok(answer) => Ok(Ok(answer)),
            Err(Error::Refused(code)) => Ok(Err(code)),
            Err(error) => Err(Failure::Request("say how the GPU is", error)),
        }
    }

    /// Something the step cannot do without.
    fn request(&mut self, what: &'static str, request: Request) -> Result<[u32; 2], Failure> {
        self.check()?;
        if matches!(request, Request::SetPower(..)) {
            // The first change to the GPU, so this is where its work begins.
            self.board.may_begin().map_err(Failure::NotAccepted)?;
        }
        self.board
            .announce(format_args!("ask the power controller to {what}"));
        self.board
            .ask(request)
            .map_err(|error| Failure::Request(what, error))
    }
}

/// Why a step file is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitError {
    Empty,
    TooLong,
    NotANumber,
    TooHigh(u32),
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("it is empty"),
            Self::TooLong => write!(f, "it is longer than {MAX_LIMIT_FILE} bytes"),
            Self::NotANumber => f.write_str("it is not one decimal number"),
            Self::TooHigh(step) => {
                write!(
                    f,
                    "it says {step}, and this image knows steps up to {LAST_STEP}"
                )
            }
        }
    }
}

/// Longest content of the step file. Read one byte more to notice.
pub const MAX_LIMIT_FILE: usize = 16;

/// The highest permitted step from the content of the step file. White space
/// around the number is fine: editors add line ends.
pub fn parse_limit(content: &[u8]) -> Result<u32, LimitError> {
    if content.len() > MAX_LIMIT_FILE {
        return Err(LimitError::TooLong);
    }
    let digits = content.trim_ascii();
    if digits.is_empty() {
        return Err(LimitError::Empty);
    }
    let mut step = 0u32;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return Err(LimitError::NotANumber);
        }
        step = step
            .saturating_mul(10)
            .saturating_add(u32::from(digit - b'0'));
    }
    if step > LAST_STEP {
        return Err(LimitError::TooHigh(step));
    }
    Ok(step)
}

/// What must happen after the steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum End {
    /// The board may run on.
    RunOn,
    /// Switch the board off, for this reason: something wrote to memory that
    /// is not the GPU's, or nobody knows what state the GPU is in.
    SwitchOff(&'static str),
    /// Closed programs run on the GPU, and nobody can stop them: somebody must
    /// cut the power. Until then, call [`ask_for_power_cut`] again and again.
    CutThePower,
}

pub(super) const STRAY_WRITE: End = End::SwitchOff("a write outside the GPU's memory");
pub(super) const STATE_UNKNOWN: End =
    End::SwitchOff("a GPU step failed after it had changed the GPU");

/// The same, and what the GPU wrote did not come out of its cache: nobody can
/// look for it.
pub(super) const MEMORY_UNKNOWN: End =
    End::SwitchOff("a GPU step failed, and what the GPU wrote is not known");

/// The GPU after step 2.
pub(super) struct Identified<R> {
    pub window: Window<R>,
    pub gpcs: u32,
    /// The protected memory.
    pub wpr1: Bounds,
}

/// How far the GPU is. There is one, and no heap to put the larger ones on.
#[allow(clippy::large_enum_variant)]
enum Gpu<R> {
    Untouched,
    Identified(Identified<R>),
    Prepared(Prepared<R>),
    Loaded(Loaded<R>),
    Running(Running<R>),
}

/// The highest step that this choice permits. Step 7 follows only the usual
/// copy: the two others ask a question of their own, and leave memory that the
/// CPU has written after the check.
pub fn highest_step(limit: u32, choice: Choice) -> u32 {
    if limit > COPY_STEP && choice.case != Case::Low {
        COPY_STEP
    } else {
        limit.min(LAST_STEP)
    }
}

/// Do the steps up to `limit`, and after the last one watch the GPU. If that is
/// step 6, then comes the probe, if it is wanted; it changes nothing of the
/// end. Call once, with work accepted.
#[inline(never)]
pub fn run<B: Board>(board: &mut B, limit: u32) -> End {
    let mut limit = limit.min(LAST_STEP);
    if limit > COPY_STEP {
        let highest = highest_step(limit, board.choice());
        if highest < limit {
            board.say(format_args!(
                "NOTE: step 7 follows only case 1 of step 6. Nothing beyond step {highest} is \
                 done"
            ));
            limit = highest;
        } else if board.choice().probe {
            board.say(format_args!(
                "NOTE: the probe comes only when step 6 is the last one. It is left out"
            ));
        }
    }
    if limit > CONTEXT_STEP {
        let kernels = board.kernels();
        let usable = kernels.ok_or("they are not there");
        if let Err(why) = usable.and_then(|image| vector::check_kernels(&image)) {
            board.say(format_args!(
                "NOTE: step 8 needs our kernels: {why}. Nothing beyond step {CONTEXT_STEP} is \
                 done"
            ));
            limit = CONTEXT_STEP;
        }
    }
    if limit > KERNEL_STEP {
        let usable = board.kernels().ok_or("it is not there");
        if let Err(why) = usable.and_then(|image| matrix::check_kernel(&image)) {
            board.say(format_args!(
                "NOTE: step 9 needs the kernel for matrix products: {why}. Nothing beyond step \
                 {KERNEL_STEP} is done"
            ));
            limit = KERNEL_STEP;
        } else if board.matrix_case() == matrix::Case::Window && board.window().is_none() {
            board.say(format_args!("{NO_WINDOW}"));
            limit = KERNEL_STEP;
        } else if limit >= ANSWER_STEP {
            if let Err(why) = may_answer(board) {
                board.say(format_args!(
                    "NOTE: step 10 {why}. Nothing beyond step {} is done",
                    ANSWER_STEP - 1
                ));
                limit = ANSWER_STEP - 1;
            }
        }
    }
    let running = match go_through(board, limit) {
        Ok(Some(running)) => running,
        Ok(None) => return End::RunOn,
        Err(end) => return end,
    };
    match programs::watch(board, running) {
        Ok(running) => {
            if limit == COPY_STEP && board.choice().probe {
                probe::probe(board, running);
            }
            End::CutThePower
        }
        Err((why, off)) => {
            board.say(format_args!(
                "The watch after GPU step {limit} FAILED: {why}. The board switches itself off. \
                 This is intended"
            ));
            warn_before_off(board, limit);
            off
        }
    }
}

const NO_WINDOW: &str = "NOTE: case 3 of step 9 needs memory for the weights, and there is none. \
                         Nothing beyond step 8 is done";

/// Why there can be no step 10.
fn may_answer<B: Board>(board: &mut B) -> Result<(), &'static str> {
    if board.matrix_case() != matrix::Case::Products {
        return Err("goes only with case 1 of step 9");
    }
    let bytes = board.model_bytes();
    let bytes = bytes.ok_or("needs a model that has answered on the CPU, and there is none")?;
    let window = board.window().map(|window| window.weights_length());
    match window {
        None => Err("needs high memory for the weights, and there is none"),
        Some(length) if length < bytes as u64 => {
            Err("needs more high memory for the weights than there is")
        }
        Some(_) => Ok(()),
    }
}

/// The steps alone: none after one that failed, and a look at the guard bands
/// after each. Returns the GPU if programs run on it now.
#[inline(never)]
pub(super) fn go_through<B: Board>(
    board: &mut B,
    limit: u32,
) -> Result<Option<Running<B::Registers>>, End> {
    let mut gpu = Gpu::Untouched;
    let kernels = (limit > CONTEXT_STEP).then(|| board.kernels()).flatten();
    // Without them step 7 is the last one, whoever asks.
    let mut limit = match kernels {
        Some(_) => limit,
        None => limit.min(CONTEXT_STEP),
    };
    let mut weights = None;
    if limit > KERNEL_STEP && board.matrix_case() == matrix::Case::Window {
        // While nothing of the GPU runs yet: it takes a second or two.
        weights = match matrix::fill_window(board) {
            Ok(weights) => weights,
            Err(why) => {
                board.say(format_args!(
                    "No GPU step is done: {why}. The board runs on"
                ));
                return Err(End::RunOn);
            }
        };
        if weights.is_none() {
            board.say(format_args!("{NO_WINDOW}"));
            limit = KERNEL_STEP;
        }
    }
    let mut model = None;
    if limit >= ANSWER_STEP {
        model = board.model();
        let copied = match &model {
            Some(model) => matrix::copy_model(board, &**model),
            None => Ok(None),
        };
        weights = match copied {
            Ok(weights) => weights,
            Err(why) => {
                board.say(format_args!(
                    "No GPU step is done: {why}. The board runs on"
                ));
                return Err(End::RunOn);
            }
        };
        if weights.is_none() {
            // `run` has asked for both.
            model = None;
            limit = ANSWER_STEP - 1;
        }
    }
    let mut done = 0;
    while done < limit {
        // Step 7 goes on to steps 8 to 10, whose kernels run on its channel.
        let mut step = done + 1;
        let run_on = |why| (why, End::RunOn);
        let result = match (step, core::mem::replace(&mut gpu, Gpu::Untouched)) {
            (1, _) => look(board).map_err(run_on),
            (_, Gpu::Untouched) => count_down(board)
                .and_then(|()| power_and_identify(board))
                .map(|identified| gpu = Gpu::Identified(identified))
                .map_err(run_on),
            (_, Gpu::Identified(identified)) => {
                prepare::prepare(board, identified).map(|prepared| gpu = Gpu::Prepared(prepared))
            }
            (_, Gpu::Prepared(prepared)) => {
                acr::load(board, prepared).map(|loaded| gpu = Gpu::Loaded(loaded))
            }
            (_, Gpu::Loaded(loaded)) => {
                programs::start(board, loaded).map(|running| gpu = Gpu::Running(running))
            }
            (COPY_STEP, Gpu::Running(running)) => {
                copy::copy(board, running).map(|running| gpu = Gpu::Running(running))
            }
            (_, Gpu::Running(running)) => {
                let given = (weights.take(), model.take());
                compute::compute(board, running, kernels, given, limit, &mut step)
                    .map(|running| gpu = Gpu::Running(running))
            }
        };
        if let Err((why, _)) = result {
            board.say(format_args!("GPU step {step} of {limit} FAILED: {why}"));
        }
        // Also after a failure, unless there is no telling, or it was told.
        let guards = match result {
            Err((_, MEMORY_UNKNOWN) | (Failure::GuardChanged(_), _)) => Ok(()),
            _ => check_guards(board),
        };
        if let Err(why) = guards {
            board.say(format_args!("GPU step {step} of {limit} FAILED: {why}"));
            warn_before_off(board, step);
            return Err(STRAY_WRITE);
        }
        if step > FIRST_SIGNED_STEP {
            // Here the lines of a failure are many.
            let _ = board.boundary();
        }
        match result {
            Ok(()) => board.say(format_args!("GPU step {step} of {limit} done")),
            Err((_, End::RunOn)) => {
                board.say(format_args!(
                    "No further GPU access in this boot. The board runs on"
                ));
                return Err(End::RunOn);
            }
            Err((_, off)) => {
                board.say(format_args!(
                    "Nobody knows the GPU's state now. The board switches itself off. This is \
                     intended"
                ));
                warn_before_off(board, step);
                return Err(off);
            }
        }
        done = step;
    }
    Ok(match gpu {
        Gpu::Running(running) => Some(running),
        _ => None,
    })
}

/// Say that the power must be cut, and look after the temperature for ten
/// seconds. An error is the reason to switch the board off at once: work must
/// stop, and nothing but the power stops these programs.
pub fn ask_for_power_cut<B: Board>(board: &mut B) -> Result<(), &'static str> {
    may_run_on(board)?;
    board.say(format_args!(
        "DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW. Do not restart without \
         that. The board stays cooled"
    ));
    let start = board.now();
    let wait = board.frequency() * ASK_AGAIN_SECONDS;
    while board.now().wrapping_sub(start) < wait {
        may_run_on(board)?;
        board.idle();
    }
    Ok(())
}

/// Look after the temperature while NVIDIA's programs run and nothing else is
/// left to do.
fn may_run_on<B: Board>(board: &mut B) -> Result<(), &'static str> {
    board.boundary().map_err(|why| {
        board.say(format_args!(
            "NVIDIA's programs must stop, and only the power stops them: {why}"
        ));
        warn_before_off(board, LAST_STEP);
        match why {
            Reason::TooHot => "too hot while NVIDIA's programs still run on the GPU",
            Reason::TemperatureUnknown => {
                "temperature unknown while NVIDIA's programs still run on the GPU"
            }
            Reason::FanStopped => "the fan stopped while NVIDIA's programs still run on the GPU",
            _ => "told to stop while NVIDIA's programs still run on the GPU",
        }
    })
}

/// From step 4 on closed code may still be running when a step has failed.
fn warn_before_off<B: Board>(board: &mut B, step: u32) {
    if step >= FIRST_SIGNED_STEP {
        board.say(format_args!(
            "If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE"
        ));
    }
    board.flush();
}

/// Whether anything was written beside the GPU's memory, looking at memory
/// and not at the CPU's caches: see [`super::region`]. Without such memory
/// there is nothing to look at. Takes a few milliseconds.
pub fn check_guards<B: Board>(board: &mut B) -> Result<(), Failure> {
    if board.region().is_none() {
        return Ok(());
    }
    if let Some(address) = guard_change(board) {
        return Err(Failure::GuardChanged(address));
    }
    board.say(format_args!("guard bands unchanged"));
    Ok(())
}

/// The same without a word: the address of the first changed byte. The memory
/// above the region has guards, too.
pub(super) fn guard_change<B: Board>(board: &mut B) -> Option<u64> {
    for guard in board.region()?.guards() {
        board.clean_and_invalidate(guard);
    }
    let high = board.high().map(|high| high.guards());
    let window = board.window().map(|window| window.guards());
    for guard in [high, window].into_iter().flatten().flatten() {
        board.clean_and_invalidate(guard);
    }
    let low = board.region()?.first_change();
    low.or_else(|| board.high()?.first_change())
        .or_else(|| board.window()?.first_change())
}

const CLOCKS: [(&str, u32); 5] = [
    ("GPUSYS", gpu::CLK_GPUSYS),
    ("GPC 0", gpu::CLK_GPC0),
    ("GPC 1", gpu::CLK_GPC1),
    ("FUSE", gpu::CLK_FUSE),
    ("memory", gpu::CLK_EMC),
];

/// Step 1. Touches no GPU register and changes nothing.
#[inline(never)]
fn look<B: Board>(board: &mut B) -> Result<(), Failure> {
    board.say(format_args!("GPU step 1: look. Changes nothing"));
    node::check(board.device_tree()).map_err(Failure::Node)?;
    board.say(format_args!(
        "gpu node ok: {:#x}, {} MiB",
        regs::WINDOW_BASE,
        regs::WINDOW_MIB
    ));
    let mapped = board.look_at_window().map_err(Failure::Window)?;
    board.say(format_args!(
        "window: {}",
        if mapped { "mapped" } else { "unmapped" }
    ));

    let mut going = Going::new(board, STEP_1_MS);
    match going.question(Request::PowerState(gpu::PG_DOMAIN_GPU))? {
        Ok([state, _]) => going.board.say(format_args!(
            "power: state {state}, as last asked for. No proof"
        )),
        Err(code) => going
            .board
            .say(format_args!("power: state refused, error {code}")),
    }
    for (name, clock) in CLOCKS {
        let on = going.question(Request::ClockIsEnabled(clock))?;
        let rate = going.question(Request::ClockRate(clock))?;
        match on {
            Ok([on, _]) => going.board.say(format_args!("clock {name}: enabled={on}")),
            Err(code) => going
                .board
                .say(format_args!("clock {name}: state refused, error {code}")),
        }
        match rate {
            Ok(rate) => going
                .board
                .say(format_args!("clock {name}: {} Hz", hertz(rate))),
            Err(code) => going
                .board
                .say(format_args!("clock {name}: rate refused, error {code}")),
        }
    }
    match going.question(Request::RoundClockRate(gpu::CLK_GPC0, gpu::GPC_FIRST_HZ))? {
        Ok(rate) => going.board.say(format_args!(
            "clock GPC 0: asked for {} Hz it would run at {}",
            gpu::GPC_FIRST_HZ,
            hertz(rate)
        )),
        Err(code) => going
            .board
            .say(format_args!("clock GPC 0: rounding refused, error {code}")),
    }
    going.check()
}

pub(super) fn hertz([low, high]: [u32; 2]) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

/// Time for the person at the board to cut the power.
#[inline(never)]
fn count_down<B: Board>(board: &mut B) -> Result<(), Failure> {
    let start = board.now();
    let second = board.frequency();
    let mut shown = COUNTDOWN_SECONDS + 1;
    loop {
        board.boundary().map_err(Failure::Stopped)?;
        let passed = board.now().wrapping_sub(start) / second;
        if passed >= COUNTDOWN_SECONDS {
            return Ok(());
        }
        let left = COUNTDOWN_SECONDS - passed;
        if left < shown && (left.is_multiple_of(5) || left < 5) {
            shown = left;
            board.announce(format_args!(
                "GPU power-up in {left} s. Cut the power now to stop."
            ));
        }
        board.idle();
    }
}

/// Power and the clocks for the first registers. The one maker of
/// [`Powered`].
fn power_up<B: Board>(going: &mut Going<'_, B>) -> Result<Powered, Failure> {
    going.request(
        "switch the GPU's power on",
        Request::SetPower(gpu::PG_DOMAIN_GPU, gpu::PG_STATE_ON),
    )?;
    going.request(
        "switch the GPUSYS clock on",
        Request::ClockEnable(gpu::CLK_GPUSYS),
    )?;
    match going.request(
        "switch the FUSE clock on",
        Request::ClockEnable(gpu::CLK_FUSE),
    ) {
        Err(Failure::Request(_, Error::Refused(code))) => going.board.say(format_args!(
            "FUSE clock refused, error {code}. Going on: others read these fuses without it"
        )),
        other => {
            other?;
        }
    }
    going.pause(SETTLE_US);
    Ok(Powered::granted())
}

/// Read a GPC clock's rate back. Above our limit the step ends.
fn gpc_rate<B: Board>(
    going: &mut Going<'_, B>,
    name: &'static str,
    clock: u32,
) -> Result<u64, Failure> {
    let rate = hertz(going.request("read a GPC clock's rate", Request::ClockRate(clock))?);
    if rate == 0 || rate > gpu::GPC_MAX_HZ {
        return Err(Failure::Rate(name, rate));
    }
    Ok(rate)
}

/// Slow a GPC's clock down, then switch it on, and see each time that it
/// obeyed. The order matters: its preset rate is far above our limit.
///
/// Nobody knows whether the power controller takes a rate for a clock that is
/// off. Nor is it sure that the clock is off here: UEFI's driver may have left
/// it on, and only step 1 asked. If it refuses, and only then, the clock is switched on first and runs
/// at its preset until the next request, as on the first visit.
fn start_gpc_clock<B: Board>(
    going: &mut Going<'_, B>,
    name: &'static str,
    clock: u32,
) -> Result<(), Failure> {
    let slow_down = Request::SetClockRate(clock, gpu::GPC_FIRST_HZ);
    let refused = match going.request("set a GPC clock's rate before switching it on", slow_down) {
        Ok(_) => {
            let rate = gpc_rate(going, name, clock)?;
            going.board.say(format_args!(
                "clock {name}: set to {rate} Hz before switching it on"
            ));
            false
        }
        Err(Failure::Request(_, Error::Refused(code))) => {
            going.board.say(format_args!(
                "clock {name}: rate refused before switching it on, error {code}. OLD ORDER: on first, at its \
                 preset rate for a moment, then the rate"
            ));
            true
        }
        Err(why) => return Err(why),
    };
    going.request("switch a GPC clock on", Request::ClockEnable(clock))?;
    if refused {
        going.request("set a GPC clock's rate", slow_down)?;
    }
    let rate = gpc_rate(going, name, clock)?;
    going.board.say(format_args!("clock {name}: on, {rate} Hz"));
    Ok(())
}

/// Step 2.
#[inline(never)]
fn power_and_identify<B: Board>(board: &mut B) -> Result<Identified<B::Registers>, Failure> {
    let mut going = Going::new(board, STEP_2_MS);
    let going = &mut going;
    going
        .board
        .say(format_args!("GPU step 2: power and identify"));
    let power = power_up(going)?;

    going.check()?;
    going
        .board
        .announce(format_args!("map the register window"));
    let registers = going.board.map_window(&power).map_err(Failure::Window)?;

    #[cfg(feature = "orin-rates")]
    let list = if going.board.reads_units() {
        regs::STEP_2_AND_UNITS
    } else {
        regs::STEP_2
    };
    #[cfg(not(feature = "orin-rates"))]
    let list = regs::STEP_2;
    let (mut window, identity) = Window::identify(power, registers, list, going)?;
    going.board.say(format_args!(
        "chip {:x}, identity {identity:#010x}",
        identity >> regs::CHIP_SHIFT & regs::CHIP_MASK
    ));

    let second_gpc = check_fuses(&mut window, going)?;
    #[cfg(feature = "orin-rates")]
    if going.board.reads_units() {
        tell_units(&mut window, going);
    }
    start_gpc_clock(going, "GPC 0", gpu::CLK_GPC0)?;
    if second_gpc {
        start_gpc_clock(going, "GPC 1", gpu::CLK_GPC1)?;
    }
    window.write(regs::INTERRUPTS_OFF, u32::MAX, going)?;
    start_ring(&mut window, going)?;

    // The protected memory decides whether there is a way on, so it comes
    // first. The units may answer only after the graphics engine was reset,
    // which is for a later step.
    let wpr1 = check_protected_memory(&mut window, going)?;
    let gpcs = 1 + u32::from(second_gpc);
    match window.read(regs::GPC0_UNITS, going) {
        Ok(units) => going.board.say(format_args!(
            "gpcs {gpcs}, tpcs {} in GPC 0 (register {units:#x})",
            units & regs::TPCS_MASK
        )),
        Err(Failure::NoAnswer(_, value)) => going.board.say(format_args!(
            "gpcs {gpcs}, tpcs unknown: no answer, the register reads {value:#010x}. It may need \
             the graphics reset of a later step"
        )),
        Err(why) => return Err(why),
    }
    going.board.say(format_args!(
        "The GPU stays powered and idle. Nothing runs on it"
    ));
    Ok(Identified { window, gpcs, wpr1 })
}

/// Returns whether there is a second GPC.
/// Which TPCs and FBPs are switched off, as in force now. Told only: nothing
/// is judged by it, and a register that does not answer ends nothing.
#[cfg(feature = "orin-rates")]
fn tell_units<B: Board>(window: &mut Window<B::Registers>, going: &mut Going<'_, B>) {
    let mut masks = [None; 2];
    for (mask, (what, register)) in masks.iter_mut().zip([
        ("TPCs of GPC 0", regs::FUSE_TPCS_OFF),
        ("FBPs", regs::FUSE_FBPS_OFF),
    ]) {
        match window.read(register, going) {
            Ok(off) => {
                going.board.say(format_args!(
                    "units in force, {what} off: mask {off:#x}, so {} off",
                    off.count_ones()
                ));
                *mask = Some(off);
            }
            Err(_) => going
                .board
                .say(format_args!("units in force, {what} off: not read")),
        }
    }
    going.board.units_in_force(masks[0], masks[1]);
}

fn check_fuses<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<bool, Failure> {
    type Good = fn(u32) -> bool;
    let wanted: [(Register, Good, &'static str); 4] = [
        (regs::FUSE_SECURE_MODE, |v| v != 0, "not 0"),
        (regs::FUSE_SOURCE_ISOLATION, |v| v != 0, "not 0"),
        (
            regs::FUSE_PROTECTED_MEMORY,
            |v| v >> regs::PROTECTED_MEMORY_BIT & 1 == 1,
            "bit 0 set",
        ),
        (
            regs::FUSE_AUTO_FETCH_OFF,
            |v| v >> regs::AUTO_FETCH_OFF_BIT & 1 == 0,
            "bit 0 clear",
        ),
    ];
    let mut values = [0; 4];
    for ((register, good, wanted), value) in wanted.into_iter().zip(&mut values) {
        *value = window.read(register, going)?;
        if !good(*value) {
            return Err(Failure::Fuse(register, *value, wanted));
        }
    }
    let [secure, isolation, protected, auto_fetch_off] = values;
    let debug = window.read(regs::FUSE_DEBUG_MODE, going)?;
    going.board.say(format_args!(
        "secure {secure:#x}, isolation {isolation:#x}, protected memory {protected:#x}, \
         auto-fetch off {auto_fetch_off:#x}, debug {debug:#x}"
    ));
    let off = window.read(regs::FUSE_GPCS_OFF, going)?;
    going.board.say(format_args!("gpcs off: mask {off:#x}"));
    if off & 1 != 0 {
        // Nothing we know says which clock such a chip would need.
        return Err(Failure::Fuse(regs::FUSE_GPCS_OFF, off, "bit 0 clear"));
    }
    Ok(off >> 1 & 1 == 0)
}

fn start_ring<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    window.write(regs::RING_COMMAND, regs::RING_START, going)?;
    let last = window.wait_for_zero(
        regs::RING_COMMAND,
        regs::RING_ROUNDS,
        regs::RING_ROUND_US,
        going,
    )?;
    if last != 0 {
        let error = window.read(regs::RING_ERROR, going).ok();
        return Err(Failure::RingTimeout(last, error));
    }
    let result = window.read(regs::RING_RESULT, going)?;
    if result >> regs::RING_CONNECTED_BIT & 1 == 0 {
        let error = window.read(regs::RING_ERROR, going).ok();
        return Err(Failure::RingFailed(result, error));
    }
    going
        .board
        .say(format_args!("register ring up, result {result:#x}"));
    Ok(())
}

/// The protected memory (WPR1) from its two registers.
pub(super) fn protected_memory(raw: [u32; 2]) -> Result<Bounds, Failure> {
    let [start, end] =
        raw.map(|v| u64::from(v >> regs::WPR_SHIFT & regs::WPR_MASK) << regs::WPR_UNIT_SHIFT);
    if start == 0 || end <= start {
        return Err(Failure::NoProtectedMemory(raw[0], raw[1]));
    }
    Ok((start, end))
}

fn check_protected_memory<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<Bounds, Failure> {
    let (start, end) = protected_memory([
        window.read(regs::WPR1_START, going)?,
        window.read(regs::WPR1_END, going)?,
    ])?;
    going.board.say(format_args!(
        "wpr1 {start:#x} to {end:#x}, size {:#x}",
        end - start
    ));
    let memories = (0..).map_while(|i| going.board.memory(i));
    let mut any = false;
    for memory in memories {
        any = true;
        if memory.start < end + PROTECTED_MARGIN && start < memory.end {
            return Err(Failure::Overlap(start, end, memory));
        }
    }
    if !any {
        return Err(Failure::MemoryUnknown);
    }
    going
        .board
        .say(format_args!("wpr1 is apart from all memory in use"));
    Ok((start, end))
}
