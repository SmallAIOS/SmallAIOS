// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 5: NVIDIA's signed programs for the PMU, FECS and GPCCS. ACR has put
//! them into the protected memory. The PMU's program is started, and loads the
//! two others when told to. Then those are started, and FECS must answer two
//! questions.
//!
//! **The PMU is started once in a boot.** Nobody knows a way to stop it, and a
//! second try would find the GPU changed by the first. So every failure
//! switches the board off, after the GPU was asked all that may explain it, and
//! after a pass the GPU is watched and then somebody must cut the power.

use alloc::boxed::Box;

use super::access::{answered, MemoryUnit, Window};
use super::acr::{self, bring_out, look_for_strays, rest_change, tell_flags, Loaded};
use super::channel_walk::CheckedChannel;
use super::falcons;
use super::pmu::{Command, Pmu};
use super::pmu_memory::build;
use super::pmu_walk::WalkedPmu;
use super::prepare::{no_ring_fault, refused};
use super::region::OnePmuStart;
use super::regs::{self, Register};
use super::report::{report, show_memory, Part};
use super::steps::{guard_change, hertz, Board, End, Failure, Going, STATE_UNKNOWN};
use smallaios_kernel::tegra234::bpmp::Request;
use smallaios_kernel::tegra234::gpu;

const STEP_5_MS: u64 = 10_000;
/// Between two rounds of the watch, between two looks at the cores, and
/// between two at the clocks and guards.
const WATCH_ROUND_US: u64 = 50_000;
const WATCH_CORES_US: u64 = 1_000_000;
const WATCH_CLOCKS_US: u64 = 10_000_000;
/// The watch must end some time, also when a round takes long.
const WATCH_LATE_SECONDS: u64 = 30;

/// The GPU after step 5, 6 or 7. The programs run.
pub(super) struct Running<R> {
    pub window: Window<R>,
    pub pmu: Box<Pmu>,
    pub known: Known,
}

/// What a step has learned for those after it.
pub(super) struct Known {
    /// The parts of the GPC.
    pub layout: falcons::Layout,
    /// The size of a context's image, from FECS.
    pub image_bytes: u32,
    /// The memory of step 6, whose channel is off. BAR2 still shows the method
    /// buffer.
    pub copied: Option<Box<CheckedChannel>>,
    /// From step 3.
    pub memory_unit: MemoryUnit,
}

#[inline(never)]
pub(super) fn start<B: Board>(
    board: &mut B,
    gpu: Loaded<B::Registers>,
) -> Result<Running<B::Registers>, (Failure, End)> {
    let going = &mut Going::new(board, STEP_5_MS);
    let mut window = gpu.window.for_step_5();
    going.tell(format_args!(
        "GPU step 5: NVIDIA's signed programs for the PMU, FECS and GPCCS. The PMU is started \
         once. Any failure switches the board off"
    ));
    let mut part = Part::Before;
    let (mut pmu, start, layout) = match before(&mut window, going) {
        Ok(ready) => ready,
        Err(why) => {
            report(&mut window, going.board, None, part, why);
            return Err((why, STATE_UNKNOWN));
        }
    };
    let result = run(&mut window, going, &mut pmu, start, &layout, &mut part);
    if let Err(why) = result {
        report(&mut window, going.board, Some(&mut pmu), part, why);
    }
    // The PMU knows its memory from the mailboxes on, so also without a start.
    let after = look_after(&mut window, going, &pmu, result.is_err());
    match (result, after) {
        (Ok(image_bytes), Ok(())) => Ok(Running {
            window,
            pmu,
            known: Known {
                layout,
                image_bytes,
                copied: None,
                memory_unit: gpu.memory_unit,
            },
        }),
        (Ok(_), Err((why, end))) => {
            report(&mut window, going.board, Some(&mut pmu), part, why);
            Err((why, end))
        }
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            going.tell(format_args!("also: {too}"));
            // What was written elsewhere counts more than why the step ended.
            Err((why, end))
        }
    }
}

/// The three clocks. Above our limit the step ends. The power controller tells
/// what it has set: it would not know if a program in the GPU changed them.
pub(super) fn check_clocks<B: Board>(going: &mut Going<'_, B>) -> Result<(), Failure> {
    let mut rates = [0; 3];
    let clocks = [gpu::CLK_GPC0, gpu::CLK_GPUSYS, gpu::CLK_EMC];
    for (rate, clock) in rates.iter_mut().zip(clocks) {
        // Refused: 0.
        *rate = going.question(Request::ClockRate(clock))?.map_or(0, hertz);
    }
    let [gpc, system, memory] = rates;
    going.tell(format_args!(
        "clocks: GPC 0 {gpc} Hz, GPUSYS {system} Hz, memory {memory} Hz"
    ));
    if gpc == 0 || gpc > gpu::GPC_MAX_HZ {
        return Err(Failure::Rate("GPC 0", gpc));
    }
    Ok(())
}

/// Everything before the PMU hears of us: is the chip as step 4 left it, the
/// settings that NVIDIA's driver makes here, and the memory for the program.
#[inline(never)]
fn before<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(Box<Pmu>, OnePmuStart, falcons::Layout), Failure> {
    check_clocks(going)?;
    let at_rest = check_pmu(window, going)?;
    let layout = falcons::look(window, going)?;
    // One of these reads may have left a flag.
    tell_flags(window, going)?;
    settings(window, going)?;

    let region = going.board.region().ok_or(Failure::NoMemory)?;
    let start = region
        .take_pmu_start()
        .ok_or(Failure::Pmu("it was started in this boot already"))?;
    let (pieces, tables) = build(region).map_err(Failure::Pmu)?;
    let rest = region.rest();
    let board = &mut *going.board;
    // Zeros from the start. They must not come out of a cache later.
    board.clean_and_invalidate(rest);
    let memory = WalkedPmu::check(pieces, tables, |piece| board.clean_and_invalidate(piece))
        .map_err(Failure::PmuMemory)?;
    let [told, dump, surface, trace, instance] = memory.each().map(|piece| piece.address());
    let _ = board.boundary();
    board.say(format_args!(
        "memory for the PMU: start values {told:#x}, crash dump {dump:#x}, surface {surface:#x}, \
         trace {trace:#x}, instance block {instance:#x}, page tables {:#x}. All checked in memory",
        memory.root()
    ));
    forget_tables(window, going, &memory)?;
    let now = going.board.now();
    Ok((Box::new(Pmu::new(memory, at_rest, now)), start, layout))
}

/// The PMU must be out of reset, stopped, and not started yet. Returns its
/// error interrupts and bus errors.
fn check_pmu<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<[u32; 2], Failure> {
    going.next(format_args!(
        "read the PMU, {:#08x}, {:#08x}, {:#08x}, {:#08x}, {:#08x}, {:#08x}",
        regs::PMU_RESET.offset(),
        regs::PMU_STATE.offset(),
        regs::PMU_CPU.offset(),
        regs::PMU_BOOT_RESULT.offset(),
        regs::PMU_BUS_ERROR.offset(),
        regs::PMU_INTERRUPTS.offset()
    ))?;
    let held = window.read_unjudged(regs::PMU_RESET)?;
    let state = window.read_unjudged(regs::PMU_STATE)?;
    let core = window.read_unjudged(regs::PMU_CPU)?;
    let boot = window.read_unjudged(regs::PMU_BOOT_RESULT)?;
    let errors = window.read_unjudged(regs::PMU_BUS_ERROR)?;
    let interrupts = window.read_unjudged(regs::PMU_INTERRUPTS)?;
    going.tell(format_args!(
        "PMU: reset {held:#x}, state {state:#x}, core {core:#x}, boot ROM {boot:#x}, bus error \
         {errors:#x}, interrupts {interrupts:#x}"
    ));
    let held = answered(regs::PMU_RESET, held)?;
    let state = answered(regs::PMU_STATE, state)?;
    let core = answered(regs::PMU_CPU, core)?;
    let boot = answered(regs::PMU_BOOT_RESULT, boot)?;
    if held != 0 {
        return Err(Failure::PmuAway(held, state));
    }
    if core >> regs::CORE_HALTED_BIT & 1 == 0 {
        return Err(Failure::Pmu("its core runs before we have started it"));
    }
    if boot & regs::BOOT_RESULT_MASK == regs::BOOT_PASSED {
        return Err(Failure::Pmu(
            "the boot ROM says 'pass' before the start, so a pass would prove nothing",
        ));
    }
    if state >> regs::CORE_LOCKED_BIT & 1 == 0 {
        going.tell(format_args!(
            "NOTE: the PMU is open before its start, so that it opens will prove nothing"
        ));
    }
    let errors = answered(regs::PMU_BUS_ERROR, errors)?;
    let interrupts = answered(regs::PMU_INTERRUPTS, interrupts).unwrap_or(0);
    Ok([interrupts & regs::PMU_ERROR_INTERRUPTS, errors])
}

/// Set some bits of a register and leave the others.
fn adjust<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    register: Register,
    mask: u32,
    wanted: u32,
) -> Result<u32, Failure> {
    going.next(format_args!(
        "read and write {:#08x}: {}",
        register.offset(),
        register.name()
    ))?;
    let value = window.read_quietly(register)? & !mask | wanted;
    window.write_quietly(register, value)?;
    Ok(value)
}

/// The cache and the atomic mode, where NVIDIA's driver sets them. What does
/// not stay is only told: nothing in this step depends on it, as far as we
/// know. A refused write ends the step.
fn settings<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    let cache = regs::CACHE_MANAGEMENT_ON;
    let mode = regs::ATOMIC_MODE;
    adjust(window, going, regs::CACHE_MANAGEMENT, 0, cache)?;
    adjust(window, going, regs::MMU_CONTROL, regs::ATOMIC_MASK, mode)?;
    let hub = adjust(window, going, regs::HUB_ATOMIC, 0, mode)?;
    going.next(format_args!(
        "write {:#08x}: {}",
        regs::HUB_ATOMIC_COPY.offset(),
        regs::HUB_ATOMIC_COPY.name()
    ))?;
    window.write_quietly(regs::HUB_ATOMIC_COPY, hub)?;
    if no_ring_fault(refused(window, going, &[])?)? {
        return Err(Failure::PmuNotStarted);
    }
    going.next(format_args!(
        "read them back, and {:#08x}",
        regs::HUBS.offset()
    ))?;
    for (register, mask, wanted) in [
        (regs::CACHE_MANAGEMENT, cache, cache),
        (regs::MMU_CONTROL, regs::ATOMIC_MASK, mode),
        (regs::HUB_ATOMIC, u32::MAX, hub),
        (regs::HUB_ATOMIC_COPY, u32::MAX, hub),
        (
            regs::HUBS,
            regs::HUBS_MASK << regs::HUBS_SHIFT,
            1 << regs::HUBS_SHIFT,
        ),
    ] {
        let value = window.read_quietly(register)?;
        going.tell(format_args!(
            "{} at {:#08x}: {value:#010x}{}",
            register.name(),
            register.offset(),
            if value & mask == wanted {
                ""
            } else {
                ". NOTE: not as wanted. Going on"
            }
        ));
    }
    Ok(())
}

fn forget_tables<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    memory: &WalkedPmu,
) -> Result<(), Failure> {
    going.next(format_args!(
        "write {:#08x} twice: memory flush. Then {:#08x} and {:#08x}: forget old page tables",
        regs::MEMORY_FLUSH.offset(),
        regs::TABLES_ROOT.offset(),
        regs::TABLES_FORGET.offset()
    ))?;
    for _ in 0..2 {
        acr::flush(window, going, regs::MEMORY_FLUSH)?;
    }
    let (unit, limit) = (regs::MMU_CONTROL, regs::MMU_MS);
    let room = |value| value & regs::MMU_ROOM != 0;
    acr::wait(window, going, unit, room, limit)?;
    going.check()?;
    window.forget_tables(memory)?;
    let done = |value| value & regs::MMU_DONE != 0;
    acr::wait(window, going, unit, done, limit).map(drop)
}

/// Everything from the first moment on that the PMU knows our memory. Returns
/// the size of a context's image.
#[inline(never)]
fn run<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    pmu: &mut Pmu,
    start: OnePmuStart,
    layout: &falcons::Layout,
    part: &mut Part,
) -> Result<u32, Failure> {
    going.next(format_args!(
        "write the PMU's mailboxes {:#08x} and {:#08x}",
        regs::PMU_MAILBOX_0.offset(),
        regs::PMU_MAILBOX_1.offset()
    ))?;
    window.tell_pmu(pmu.memory())?;
    if no_ring_fault(refused(window, going, &[])?)? {
        return Err(Failure::PmuNotStarted);
    }
    going.next(format_args!(
        "start the PMU: write {:#08x}. From here its closed program runs until the power goes off",
        regs::PMU_START.offset()
    ))?;
    *part = Part::Started;
    window.start_pmu(start, pmu.memory())?;
    until_it_opens(window, going, pmu)?;
    going.next(format_args!(
        "look after the PMU: its interrupts {:#08x}, its log {:#08x} and {:#08x}, \
         its messages {:#08x}",
        regs::PMU_INTERRUPTS_CLEAR.offset(),
        regs::PMU_DATA_PLACE.offset(),
        regs::PMU_LOG_READ.offset(),
        regs::PMU_MESSAGE_TAIL.offset()
    ))?;
    let init = pmu.wait_for_init(window, going)?;
    going.tell(format_args!(
        "the PMU's program is there: {init}{}",
        if init.status == 0 {
            ""
        } else {
            ". NOTE: a status that is not 0"
        }
    ));

    *part = Part::Commands;
    falcons::number_tpcs(pmu, window, going, layout)?;
    pmu.command(window, going, Command::SetRegion)?;
    pmu.command(window, going, Command::Load)?;
    *part = Part::Cores;
    falcons::start(pmu, window, going)?;
    let image_bytes = falcons::ask_image_size(pmu, window, going)?;

    pmu.finish_log(going)?;
    // Once more, so that nothing of the end is missed.
    going.next(format_args!(
        "read the PMU's memory errors, {:#08x}",
        regs::PMU_ECC.offset()
    ))?;
    let what = ("the PMU, open at the end", regs::ANSWER_MS);
    pmu.wait(window, going, what, |pmu, window, going, open| {
        let Some(open) = open else { return Ok(None) };
        pmu.messages(window, going, &open, None)?;
        let errors = window.read_quietly(regs::PMU_ECC)?;
        going.tell(format_args!("PMU: memory errors {errors:#x}"));
        Ok(Some(()))
    })?;
    pmu.settle(window, going)?;
    check_clocks(going)?;
    Ok(image_bytes)
}

/// The boot ROM checks the program, then the program opens the PMU. Until then
/// only two registers of it are read, and an error answer means "not yet".
fn until_it_opens<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    pmu: &mut Pmu,
) -> Result<(), Failure> {
    let result = |value: u32| value & regs::BOOT_RESULT_MASK;
    let open = |value: u32| value >> regs::CORE_LOCKED_BIT & 1 == 0;
    let ended = |value| [regs::BOOT_PASSED, regs::BOOT_FAILED].contains(&result(value));
    type Done<'a> = &'a dyn Fn(u32) -> bool;
    let waits: [(Register, Done<'_>, u64); 2] = [
        (regs::PMU_BOOT_RESULT, &ended, regs::PMU_BOOT_MS),
        (regs::PMU_STATE, &open, regs::ANSWER_MS),
    ];
    for (register, done, limit) in waits {
        let waited = window.wait_patiently(register, done, limit, going)?;
        going.tell(format_args!("{}: {waited}", register.name()));
        pmu.were_refused(waited.errors);
        if let Some(why) = waited.stopped {
            return Err(why);
        }
        let Some(value) = waited.value.filter(|value| done(*value)) else {
            return Err(Failure::NeverThere(register, waited.value, limit));
        };
        if register == regs::PMU_BOOT_RESULT && result(value) != regs::BOOT_PASSED {
            return Err(Failure::BootRom("PMU's program", value));
        }
    }
    Ok(())
}

/// What did the programs do to our memory? Goes on when no more work is
/// permitted, but gives the temperature monitor its turns.
#[inline(never)]
fn look_after<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    pmu: &Pmu,
    failed: bool,
) -> Result<(), (Failure, End)> {
    let out = bring_out(window, going);
    let _ = going.board.boundary();
    out?;
    let board = &mut *going.board;
    let memory = pmu.memory();
    for piece in memory.each().map(|piece| piece.memory()) {
        board.clean_and_invalidate(piece);
        let _ = board.boundary();
    }
    board.clean_and_invalidate(memory.tables());
    let after = memory.after();
    if failed || after.broken.is_some() {
        show_memory(board, pmu);
    }
    for changed in after.changed.iter().flatten() {
        let _ = board.boundary();
        board.say(format_args!(
            "NOTE: a part of the PMU's memory that we do not use has changed, first in {changed}"
        ));
    }
    let _ = board.boundary();
    let strays = look_for_strays(board, None, "the PMU's memory");
    let _ = board.boundary();
    match after.broken.map(Failure::PmuMemory) {
        None => strays,
        Some(broken) if strays.is_ok() => Err((broken, STATE_UNKNOWN)),
        Some(broken) => {
            board.say(format_args!("also: {broken}"));
            strays
        }
    }
}

/// The programs go on after the step, so somebody must look at them for a
/// while. It ends with the last look at the memory.
#[inline(never)]
pub(super) fn watch<B: Board>(
    board: &mut B,
    gpu: Running<B::Registers>,
) -> Result<Running<B::Registers>, (Failure, End)> {
    let mut gpu = gpu;
    let result = watch_these(board, &mut gpu.window, &mut gpu.pmu);
    result.map(|()| gpu)
}

#[inline(never)]
fn watch_these<B: Board>(
    board: &mut B,
    window: &mut Window<B::Registers>,
    pmu: &mut Pmu,
) -> Result<(), (Failure, End)> {
    let limit = B::WATCH_SECONDS + WATCH_LATE_SECONDS;
    let going = &mut Going::new(board, limit * 1000);
    going.tell(format_args!(
        "Now the GPU is watched for {} s. Do not cut the power yet",
        B::WATCH_SECONDS
    ));
    let result = keep_watch(window, going, pmu);
    if let Err(why) = result {
        report(window, going.board, Some(pmu), Part::Watch, why);
    }
    let after = look_after(window, going, pmu, result.is_err());
    match (result, after) {
        (Ok(()), after) => after,
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            going.tell(format_args!("also: {too}"));
            Err((why, end))
        }
    }
}

fn keep_watch<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    pmu: &mut Pmu,
) -> Result<(), Failure> {
    let start = going.board.now();
    let mut cores = Cores::first_look(window, going, pmu)?;
    // When these were last looked at, and when the PMU was last open.
    let (mut cores_at, mut clocks, mut open_at) = (start, start, start);
    loop {
        let round = going.board.now();
        let open = pmu.attend(window, going)?;
        if let Some(open) = &open {
            open_at = going.board.now();
            pmu.messages_if_any(window, going, open)?;
        } else if going.since(open_at) >= regs::ANSWER_MS * 1000 {
            // Its errors, its log and whether it has halted are seen only
            // while it is open.
            return Err(Failure::PmuGone(regs::ANSWER_MS));
        }
        // The last round is one in which the PMU was looked at.
        let ended = open.is_some() && going.since(start) >= B::WATCH_SECONDS * 1_000_000;
        if ended || going.since(cores_at) >= WATCH_CORES_US {
            cores_at = going.board.now();
            cores.look(window, going, pmu)?;
        }
        if ended || going.since(clocks) >= WATCH_CLOCKS_US {
            clocks = going.board.now();
            pmu.settle(window, going)?;
            check_clocks(going)?;
            look_beside(window, going)?;
            let seconds = going.since(start) / 1_000_000;
            going.tell(format_args!(
                "watched for {seconds} of {} s: guard bands and the 4 MiB behind unchanged",
                B::WATCH_SECONDS
            ));
        }
        if ended {
            cores.tell(going, "at the end of the watch");
            return pmu.finish_log(going);
        }
        while going.since(round) < WATCH_ROUND_US {
            going.board.idle();
        }
    }
}

/// Whether the programs wrote beside their memory. What they wrote may still
/// be in the GPU's cache, so that is brought out first. The caller looks at
/// all of the memory after a failure, and says which one counts most.
fn look_beside<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    bring_out(window, going).map_err(|(why, _)| why)?;
    let _ = going.board.boundary();
    let guard = guard_change(going.board).map(Failure::GuardChanged);
    let _ = going.board.boundary();
    let rest = rest_change(going.board).map(Failure::RestChanged);
    guard.or(rest).map_or(Ok(()), Err)
}

/// What tells how the cores are, read once a second in the watch.
const WATCHED: [Register; 6] = [
    regs::PMU_BOOT_RESULT,
    regs::FECS_READY,
    regs::FECS_ERROR,
    regs::FECS_CPU,
    regs::GPCCS_CPU,
    regs::GR_INTERRUPTS,
];

/// The values of [`WATCHED`]. Nobody has seen on this board what they are
/// while these programs run. So a change is told loudly, and is no failure.
struct Cores {
    values: [u32; WATCHED.len()],
    /// Bits that were 1, and bits that were 0, at any time.
    ones: [u32; WATCHED.len()],
    zeros: [u32; WATCHED.len()],
    /// It gave an error answer, and is not asked again: that sets error flags,
    /// which must stay free for what the programs do.
    silent: [bool; WATCHED.len()],
    told: u32,
}

impl Cores {
    /// Some of them were never read before on this board.
    fn first_look<B: Board>(
        window: &mut Window<B::Registers>,
        going: &mut Going<'_, B>,
        pmu: &mut Pmu,
    ) -> Result<Self, Failure> {
        going.next(format_args!(
            "read FECS and GPCCS, {:#08x}, {:#08x} and {:#08x}, now and once a second",
            regs::FECS_CPU.offset(),
            regs::GPCCS_CPU.offset(),
            regs::GR_INTERRUPTS.offset()
        ))?;
        let mut cores = Self {
            values: [0; WATCHED.len()],
            ones: [0; WATCHED.len()],
            zeros: [0; WATCHED.len()],
            silent: [false; WATCHED.len()],
            told: 0,
        };
        let values = cores.read(window, going, pmu)?;
        cores.values = values;
        cores.ones = values;
        cores.zeros = values.map(|value| !value);
        cores.tell(going, "at the start of the watch");
        Ok(cores)
    }

    /// Read those that answer. One that does not is told, and the flag that it
    /// leaves is cleared.
    fn read<B: Board>(
        &mut self,
        window: &mut Window<B::Registers>,
        going: &mut Going<'_, B>,
        pmu: &mut Pmu,
    ) -> Result<[u32; WATCHED.len()], Failure> {
        // So that a flag after this is one of these reads.
        pmu.settle(window, going)?;
        let mut values = self.values;
        let mut refusals = [false; WATCHED.len()];
        for (number, register) in WATCHED.into_iter().enumerate() {
            if !self.silent[number] {
                values[number] = window.read_unjudged(register)?;
                refusals[number] = answered(register, values[number]).is_err();
            }
        }
        if refusals.contains(&true) {
            no_ring_fault(refused(window, going, &[])?)?;
        }
        for (number, register) in WATCHED.into_iter().enumerate() {
            if refusals[number] {
                self.silent[number] = true;
                going.tell(format_args!(
                    "NOTE: {} at {:#08x} does not answer, it reads {:#010x}. Not asked again",
                    register.name(),
                    register.offset(),
                    values[number]
                ));
            }
        }
        Ok(values)
    }

    /// Tell every bit that is now as it never was before. So nothing new is
    /// missed, and a bit that goes to and fro does not fill the log.
    fn look<B: Board>(
        &mut self,
        window: &mut Window<B::Registers>,
        going: &mut Going<'_, B>,
        pmu: &mut Pmu,
    ) -> Result<(), Failure> {
        let values = self.read(window, going, pmu)?;
        for (number, register) in WATCHED.into_iter().enumerate() {
            let (before, now) = (self.values[number], values[number]);
            if now & !self.ones[number] | !now & !self.zeros[number] != 0 {
                self.told += 1;
                going.tell(format_args!(
                    "NOTE: CHANGED IN THE WATCH: {} at {:#08x} reads {now:#x}, and {before:#x} \
                     before{}",
                    register.name(),
                    register.offset(),
                    if [regs::FECS_CPU, regs::GPCCS_CPU].contains(&register)
                        && now >> regs::CORE_HALTED_BIT & 1 == 1
                    {
                        ". IT HAS HALTED"
                    } else {
                        ""
                    }
                ));
            }
            self.ones[number] |= now;
            self.zeros[number] |= !now;
        }
        self.values = values;
        Ok(())
    }

    fn tell<B: Board>(&self, going: &mut Going<'_, B>, when: &str) {
        let [boot, ready, error, fecs, gpccs, graphics] = self.values;
        going.tell(format_args!(
            "{when}: PMU boot ROM {boot:#x}, FECS ready word {ready:#x}, error word {error:#x}"
        ));
        going.tell(format_args!(
            "{when}: FECS core {fecs:#x}, GPCCS core {gpccs:#x}, graphics interrupts \
             {graphics:#x}"
        ));
        if self.told > 0 {
            going.tell(format_args!(
                "NOTE: {} times something CHANGED IN THE WATCH, see above. No failure, but a \
                 finding",
                self.told
            ));
        }
    }
}
