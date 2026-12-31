// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 4: NVIDIA's signed loader (ACR). It runs on the RISC-V core of the
//! GSP, copies our image into the protected memory and checks the signatures
//! there. It is the first closed program that runs on this board, and nothing
//! but its own rules says which memory it may write.
//!
//! **It is started once in a boot, whatever happens.** NVIDIA's driver never
//! tries again either: a second try finds the chip changed by the first, and
//! can only hide why that one failed.
//!
//! All that can be checked is checked before the first write, and the image
//! once more by `acr_walk.rs`. Everything in here that fails switches the board
//! off, because step 3 has changed the GPU already. Before that the GPU is
//! asked all that may explain the failure, also when no more work is permitted.
//!
//! After the start, the GPU may still hold in its own cache what ACR wrote. So
//! [`look_after`] makes it write that to memory before anybody looks at the
//! guards, the image and the memory that nobody was given.

use core::fmt;

use smallaios_kernel::model_files::Sha256;

use super::access::{answered, MemoryUnit, Window};
use super::acr_files::Files;
use super::acr_image::{build, Pieces};
use super::acr_walk::{Bounds, Walked};
use super::netlist::Netlist;
use super::prepare::{no_ring_fault, refused, show_flags, Prepared};
use super::region::OneStart;
use super::regs::{self, Register};
use super::steps::{
    guard_change, protected_memory, Board, End, Failure, Going, MEMORY_UNKNOWN, STATE_UNKNOWN,
    STRAY_WRITE,
};

const STEP_4_MS: u64 = 10_000;

const TERMS: &str = "NVIDIA's signed GPU firmware runs next, unmodified, from your own L4T copy \
                     and under NVIDIA's licence. Do not pass it on. Do not use this system beside \
                     anything more critical, flight control for example";

const NOT_CLEAN: Failure =
    Failure::Loader("it is not started, because step 3 was not a clean pass: see that note above");
const STARTED: Failure = Failure::Loader("it was started in this boot already");

/// Files and image, checked, and the protected memory they were made for.
struct Ready {
    files: Files<'static>,
    image: Walked,
    wpr1: Bounds,
    pmu: Pmu,
}

/// The PMU before ACR.
struct Pmu {
    /// Its core, its boot ROM's result and its state, whatever they read.
    looks: [u32; 3],
    /// `None` if it did not say.
    errors: Option<u32>,
}

const PMU_LOOKS: [Register; 3] = [regs::PMU_CPU, regs::PMU_BOOT_RESULT, regs::PMU_STATE];

/// The GPU after step 4: the programs that ACR checked are in the protected
/// memory, and it has stopped.
pub(super) struct Loaded<R> {
    pub window: Window<R>,
    pub memory_unit: MemoryUnit,
}

/// Step 4.
#[inline(never)]
pub(super) fn load<B: Board>(
    board: &mut B,
    gpu: Prepared<B::Registers>,
) -> Result<Loaded<B::Registers>, (Failure, End)> {
    let going = &mut Going::new(board, STEP_4_MS);
    let mut own = gpu.window.for_step_4();
    let window = &mut own;
    going.board.say(format_args!(
        "GPU step 4: NVIDIA's signed loader (ACR), started once. Any failure switches the board \
         off"
    ));
    let checked = match gpu.ring_fault {
        0 => check(window, going, &gpu.netlist, gpu.wpr1),
        // The two steps are in one boot, so nobody has looked at it yet.
        _ => Err(NOT_CLEAN),
    };
    let (ready, start) = match checked {
        Ok(checked) => checked,
        Err(why) => {
            diagnose(window, going.board, why);
            return Err((why, STATE_UNKNOWN));
        }
    };
    let mut start = Some(start);
    let result = change(window, going, &ready, &mut start);
    if let Err(why) = result {
        diagnose(window, going.board, why);
    }
    // Only the start itself takes it.
    let after = match start {
        Some(_) => Ok(()),
        None => look_after(window, going, &ready),
    };
    match (result, after) {
        (Ok(()), Ok(())) => Ok(Loaded {
            window: own,
            memory_unit: gpu.memory_unit,
        }),
        (Ok(()), Err((why, end))) => {
            // There is no second try, so this may explain it or nothing will.
            diagnose(window, going.board, why);
            Err((why, end))
        }
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            going.board.say(format_args!("also: {too}"));
            Err((why, end))
        }
    }
}

/// Everything before the first write: is the chip as it must be, and is the
/// image right?
fn check<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    netlist: &Netlist<'static>,
    wpr1: Bounds,
) -> Result<(Ready, OneStart), Failure> {
    going.next(format_args!(
        "read the protected memory's bounds and two fuses, {:#08x} and {:#08x}",
        regs::GSP_RISCV_ON.offset(),
        regs::GSP_FALCON_OFF.offset()
    ))?;
    let now = protected_memory([
        window.read_quietly(regs::WPR1_START)?,
        window.read_quietly(regs::WPR1_END)?,
    ])?;
    if now != wpr1 {
        return Err(Failure::ProtectedMoved(now.0, now.1));
    }
    let riscv = window.read_quietly(regs::GSP_RISCV_ON)?;
    let falcon_off = window.read_unjudged(regs::GSP_FALCON_OFF)?;
    going.board.say(format_args!(
        "GSP: RISC-V core {riscv:#x}, no falcon core {falcon_off:#x}"
    ));
    if riscv == 0 {
        return Err(Failure::Fuse(regs::GSP_RISCV_ON, riscv, "not 0"));
    }
    let pmu = check_pmu(window, going)?;
    show_core(window, going, "before the reset")?;
    // One of these reads may have left a flag.
    tell_flags(window, going)?;

    let board = &*going.board;
    let files = Files::check(|name| board.firmware(name), &netlist.programs);
    let files = files.map_err(Failure::Files)?;
    let region = going.board.region().ok_or(Failure::NoMemory)?;
    let start = region.take_start().ok_or(STARTED)?;
    let mut pieces = Pieces::take(region).ok_or(Failure::NoMemory)?;
    build(&mut pieces, &files, wpr1.0).map_err(Failure::Build)?;
    let mut hash = Sha256::new();
    hash.update(&pieces.image.bytes()[..regs::IMAGE_BYTES]);
    let mut first = [0; 8];
    first.copy_from_slice(&hash.finalize()[..8]);
    let rest = region.rest();
    for memory in pieces.each().map(|piece| piece.memory()) {
        going.board.clean_and_invalidate(memory);
    }
    // Zeros from the start. They must not come out of a cache later.
    going.board.clean_and_invalidate(rest);
    let image = Walked::check(pieces, &files, wpr1).map_err(Failure::Image)?;
    let [at_image, at_pmu, at_descriptor] = image.pieces().each().map(|piece| piece.address());
    going.board.say(format_args!(
        "10 files ok. Image {} bytes at {at_image:#x}, checksum begins {:016x}. PMU's descriptor \
         at {at_pmu:#x}, ACR's at {at_descriptor:#x}. All checked in memory",
        regs::IMAGE_BYTES,
        u64::from_be_bytes(first)
    ));
    let ready = Ready {
        files,
        image,
        wpr1,
        pmu,
    };
    Ok((ready, start))
}

/// ACR needs the PMU, and nobody says so but its error code: NVIDIA's driver
/// takes for granted that it is out of reset. We never write to it.
fn check_pmu<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<Pmu, Failure> {
    going.next(format_args!(
        "read the PMU, {:#08x}, {:#08x}, then its core and bus error",
        regs::PMU_RESET.offset(),
        regs::PMU_STATE.offset()
    ))?;
    let held = window.read_unjudged(regs::PMU_RESET)?;
    let state = window.read_unjudged(regs::PMU_STATE)?;
    going
        .board
        .say(format_args!("PMU: reset {held:#x}, state {state:#x}"));
    let silent = answered(regs::PMU_RESET, held).is_err();
    if silent || held >> regs::PMU_HELD_BIT & 1 == 1 || answered(regs::PMU_STATE, state).is_err() {
        return Err(Failure::PmuAway(held, state));
    }
    if state >> regs::CORE_DEBUG_BIT & 1 == 1 {
        return Err(Failure::Loader(
            "this is a chip for debugging, and our files are for production chips",
        ));
    }
    let core = window.read_unjudged(regs::PMU_CPU)?;
    let boot = window.read_unjudged(regs::PMU_BOOT_RESULT)?;
    let errors = window.read_unjudged(regs::PMU_BUS_ERROR)?;
    going.board.say(format_args!(
        "PMU: core {core:#x}, boot ROM {boot:#x}, bus error {errors:#x}"
    ));
    match answered(regs::PMU_BOOT_RESULT, boot) {
        // Also while it is locked: NVIDIA's driver sees the pass first, and
        // the lock go after it.
        Ok(boot) if boot & regs::BOOT_RESULT_MASK == regs::BOOT_PASSED => {
            return Err(Failure::Loader(
                "the PMU's core was started already. ACR has run in this power cycle: it needs \
                 ten seconds without power",
            ));
        }
        Ok(_) => {}
        Err(_) => going.board.say(format_args!(
            "NOTE: the PMU does not say whether its core was started"
        )),
    }
    Ok(Pmu {
        looks: [core, boot, state],
        errors: answered(regs::PMU_BUS_ERROR, errors).ok(),
    })
}

/// Print the state of the GSP's core. Returns the boot ROM's result, if it is
/// one.
fn show_core<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    when: &str,
) -> Result<Option<u32>, Failure> {
    going.next(format_args!(
        "read the GSP, {:#08x}, {:#08x}, {:#08x}",
        regs::GSP_STATE.offset(),
        regs::GSP_CPU.offset(),
        regs::GSP_BOOT_RESULT.offset()
    ))?;
    let state = window.read_unjudged(regs::GSP_STATE)?;
    let core = window.read_unjudged(regs::GSP_CPU)?;
    let boot = window.read_unjudged(regs::GSP_BOOT_RESULT)?;
    going.board.say(format_args!(
        "GSP {when}: state {state:#x}, core {core:#x}, boot ROM {boot:#x}"
    ));
    Ok(answered(regs::GSP_BOOT_RESULT, boot).ok())
}

/// Error flags that are there before we do something: told and cleared. A
/// fault of the ring ends the step.
pub(super) fn tell_flags<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    if no_ring_fault(refused(window, going, &[])?)? {
        going
            .board
            .say(format_args!("NOTE: flags were set, and are cleared now"));
    }
    Ok(())
}

/// Everything from the first write on.
fn change<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    ready: &Ready,
    start: &mut Option<OneStart>,
) -> Result<(), Failure> {
    going.next(format_args!(
        "write {:#08x} twice: memory flush",
        regs::MEMORY_FLUSH.offset()
    ))?;
    for _ in 0..2 {
        flush(window, going, regs::MEMORY_FLUSH)?;
    }
    let gsp = reset(window, going, ready)?;
    hand_over(window, going, ready, gsp.data_bytes)?;

    going.board.say(format_args!("{TERMS}"));
    going.next(format_args!(
        "start ACR: write {:#08x}. From here closed code runs on the GPU",
        regs::GSP_CPU.offset()
    ))?;
    let once = start.take().ok_or(STARTED)?;
    window.start(once, &ready.image)?;
    let ended = until_it_halts(window, going, gsp.boot);
    // Before all else, however it ended: a read of ours that is refused would
    // set the same flags, and might replace the address that ACR was refused.
    show_flags(window, going.board, "ACR")?;
    ended?;
    judge(window, going, ready, gsp.memory_errors)?;
    // Its accesses may be refused, too. That is told, and a fault of the ring
    // is a failure.
    tell_flags(window, going)
}

/// The boot ROM checks ACR, then ACR runs. `old` is the boot ROM's result from
/// before the start.
fn until_it_halts<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    old: Option<u32>,
) -> Result<(), Failure> {
    let result = |value| value & regs::BOOT_RESULT_MASK;
    let boot = wait(
        window,
        going,
        regs::GSP_BOOT_RESULT,
        |value| match result(value) {
            regs::BOOT_PASSED => true,
            // One from before the start says nothing about ours, as long as
            // the word stays the same.
            regs::BOOT_FAILED => Some(value) != old,
            _ => false,
        },
        regs::GSP_BOOT_MS,
    );
    match boot {
        Ok(value) if result(value) == regs::BOOT_PASSED => {}
        Ok(value) => return Err(Failure::BootRom("signed loader", value)),
        Err(Failure::NeverThere(_, Some(value), _)) if result(value) == regs::BOOT_FAILED => {
            return Err(Failure::BootRom("signed loader", value));
        }
        Err(why) => return Err(why),
    }
    let halted = |value| value >> regs::CORE_HALTED_BIT & 1 == 1;
    wait(window, going, regs::GSP_CPU, halted, regs::GSP_HALT_MS).map(drop)
}

pub(super) fn flush<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    register: Register,
) -> Result<(), Failure> {
    window.write_quietly(register, regs::FLUSH_GO)?;
    let done = (regs::FLUSH_BUSY, 0);
    let (rounds, pause) = (regs::FLUSH_ROUNDS, regs::FLUSH_ROUND_US);
    window
        .wait_quietly(register, done, rounds, pause, going)
        .map(drop)
}

/// Wait for something that a core in the GPU does, and print how it went.
/// Returns the value that was waited for.
pub(super) fn wait<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    register: Register,
    done: impl Fn(u32) -> bool,
    limit_ms: u64,
) -> Result<u32, Failure> {
    let waited = window.wait_patiently(register, &done, limit_ms, going)?;
    going
        .board
        .say(format_args!("{}: {waited}", register.name()));
    if let Some(why) = waited.stopped {
        return Err(why);
    }
    let value = waited.value.filter(|value| done(*value));
    value.ok_or(Failure::NeverThere(register, waited.value, limit_ms))
}

/// The GSP after its reset.
struct Gsp {
    data_bytes: u32,
    /// The boot ROM's result from before the start, if there is one.
    boot: Option<u32>,
    memory_errors: u32,
}

fn reset<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    ready: &Ready,
) -> Result<Gsp, Failure> {
    going.next(format_args!(
        "reset the GSP with {:#08x}, then wait until it has cleared its memories",
        regs::GSP_RESET.offset()
    ))?;
    window.write_quietly(regs::GSP_RESET, regs::GSP_HOLD)?;
    going.pause(regs::GSP_HOLD_US);
    window.write_quietly(regs::GSP_RESET, regs::GSP_RELEASE)?;
    let cleared = |value| value >> regs::CORE_CLEARING_BIT & 1 == 0;
    wait(
        window,
        going,
        regs::GSP_STATE,
        cleared,
        regs::GSP_CLEARING_MS,
    )?;

    let boot = show_core(window, going, "after the reset")?;
    if boot.is_some_and(|value| value & regs::BOOT_RESULT_MASK == regs::BOOT_PASSED) {
        return Err(Failure::Loader(
            "the boot ROM says 'pass' before the start, so a pass would prove nothing",
        ));
    }
    going.next(format_args!(
        "read the GSP's memory errors {:#08x} and sizes {:#08x}",
        regs::GSP_ECC.offset(),
        regs::GSP_SIZES.offset()
    ))?;
    let memory_errors = window.read_unjudged(regs::GSP_ECC)?;
    let sizes = window.read_quietly(regs::GSP_SIZES)?;
    let code_bytes = (sizes & regs::CORE_SIZE_MASK) * regs::CORE_SIZE_UNIT;
    let data_bytes =
        (sizes >> regs::CORE_DATA_SIZE_SHIFT & regs::CORE_SIZE_MASK) * regs::CORE_SIZE_UNIT;
    going.board.say(format_args!(
        "GSP: {code_bytes} bytes for code, {data_bytes} for data, memory errors \
         {memory_errors:#x}"
    ));
    let files = &ready.files;
    if files.text.length() > code_bytes as usize
        || files.data.length() + files.manifest.length() > data_bytes as usize
    {
        return Err(Failure::Loader("the GSP's memories are too small for it"));
    }
    tell_flags(window, going)?;
    Ok(Gsp {
        data_bytes,
        boot,
        memory_errors,
    })
}

/// Give the GSP the address of ACR's descriptor, and ACR itself. Until the
/// flags were looked at, nothing is read but what proves that a write arrived:
/// a refused read would look like a refused write.
fn hand_over<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    ready: &Ready,
    data_bytes: u32,
) -> Result<(), Failure> {
    let Files {
        text,
        data,
        manifest,
        ..
    } = &ready.files;
    going.next(format_args!(
        "write the GSP's mailboxes {:#08x} and {:#08x}, then {:#08x}",
        regs::GSP_MAILBOX_0.offset(),
        regs::GSP_MAILBOX_1.offset(),
        regs::GSP_BOOT_CONFIG.offset()
    ))?;
    window.hand_over(&ready.image)?;
    window.write_quietly(regs::GSP_BOOT_CONFIG, regs::BOOT_LOADED)?;

    going.next(format_args!(
        "write ACR's code, {} bytes, through {:#08x} and {:#08x}",
        text.length(),
        regs::GSP_CODE_PLACE.offset(),
        regs::GSP_CODE.offset()
    ))?;
    let signed = regs::PLACE_GOES_ON | regs::PLACE_SIGNED;
    window.load([regs::GSP_CODE_PLACE, regs::GSP_CODE], signed, 0, text)?;

    // Data at the start of its memory, the manifest at the end.
    let to_data = [regs::GSP_DATA_PLACE, regs::GSP_DATA];
    let last = data_bytes - manifest.length() as u32;
    for (name, from, file) in [("data", 0, data), ("manifest", last, manifest)] {
        going.next(format_args!(
            "write ACR's {name}, {} bytes, through {:#08x} and {:#08x}",
            file.length(),
            regs::GSP_DATA_PLACE.offset(),
            regs::GSP_DATA.offset()
        ))?;
        window.load(to_data, regs::PLACE_GOES_ON, from, file)?;
        let end = from + file.length() as u32;
        window.must_read(regs::GSP_DATA_PLACE, regs::PLACE_MASK, end)?;
    }
    if no_ring_fault(refused(window, going, &[])?)? {
        return Err(Failure::LoadRefused);
    }
    going
        .board
        .say(format_args!("ACR is in the GSP, no write was refused"));
    Ok(())
}

/// The boot ROM let ACR run, and ACR has stopped. What does it say?
fn judge<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    ready: &Ready,
    old_memory_errors: u32,
) -> Result<(), Failure> {
    let given = ready.image.descriptor();
    let code = window.read_unjudged(regs::GSP_MAILBOX_0)?;
    let program = window.read_unjudged(regs::GSP_MAILBOX_1)?;
    let memory = window.read_unjudged(regs::GSP_ECC)?;
    let pmu = window.read_unjudged(regs::PMU_BUS_ERROR)?;
    let state = window.read_unjudged(regs::GSP_STATE)?;
    going.board.say(format_args!(
        "ACR has stopped: mailboxes {code:#x} {program:#x} (given {:#x} {:#x}), memory errors \
         {memory:#x}, PMU bus error {pmu:#x}, GSP state {state:#x}",
        given as u32,
        given >> 32
    ));
    let mut looks = [0; 3];
    for (look, register) in looks.iter_mut().zip(PMU_LOOKS) {
        *look = window.read_unjudged(register)?;
    }
    let [core, boot, state] = looks;
    going.board.say(format_args!(
        "PMU after ACR: core {core:#x}, boot ROM {boot:#x}, state {state:#x}"
    ));
    // Not the state: on our board ACR clears a bit of it and starts nothing.
    if looks[..2] != ready.pmu.looks[..2] {
        // The sources disagree on whether ACR starts it.
        going.board.say(format_args!(
            "NOTE: THE PMU IS NOT AS BEFORE. NVIDIA's program may be running on it: do not let \
             the board run on"
        ));
    }
    for slot in (0..regs::GSP_DMA_SLOTS).filter_map(|i| regs::GSP_DMA.row(i)) {
        let value = window.read_unjudged(slot)?;
        going.board.say(format_args!("{}", Seen(slot, value)));
    }
    let code = answered(regs::GSP_MAILBOX_0, code)?;
    if code == given as u32 {
        return Err(Failure::Loader(
            "it stopped without a report: its mailbox still holds our address",
        ));
    }
    if code != 0 {
        return Err(Failure::Acr(code, program));
    }
    let memory = answered(regs::GSP_ECC, memory)?;
    if memory & regs::GSP_ECC_ERRORS != 0 {
        return Err(Failure::GspMemory(memory, old_memory_errors));
    }
    let now = answered(regs::PMU_BUS_ERROR, pmu).ok();
    match now.zip(ready.pmu.errors) {
        // Also a bit that has no name: NVIDIA's driver takes none.
        Some((now, old)) if now & !old != 0 => Err(Failure::PmuBusError(now, old)),
        Some(_) => Ok(()),
        None => {
            going.board.say(format_args!(
                "NOTE: whether the PMU had a bus error is not known"
            ));
            Ok(())
        }
    }
}

/// After ACR has run, however it ended: what did it do to our memory? Goes on
/// when no more work is permitted, but gives the temperature monitor its turns.
fn look_after<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    ready: &Ready,
) -> Result<(), (Failure, End)> {
    bring_out(window, going)?;
    let board = &mut *going.board;
    for memory in ready.image.pieces().each().map(|piece| piece.memory()) {
        board.clean_and_invalidate(memory);
    }
    let after = ready.image.after(&ready.files, ready.wpr1, &mut || {
        let _ = board.boundary();
    });
    let [pmu, gpccs, fecs] = ready.image.states();
    let same = [pmu, gpccs, fecs] == [regs::IMAGE_STATE_COPY; 3];
    if !same {
        board.say(format_args!(
            "NOTE: the states in our copy of the image have changed: PMU {pmu:#x}, GPCCS \
             {gpccs:#x}, FECS {fecs:#x}"
        ));
    }
    for wrong in after.changed.iter().flatten() {
        board.say(format_args!(
            "NOTE: our copy has changed, first {wrong}. What follows in this piece was not \
             compared"
        ));
    }
    if same && after.changed == [None; 3] {
        board.say(format_args!("our copy of the image is unchanged"));
    }

    look_for_strays(board, after.stray.map(Failure::RestChanged), "the image")
}

/// Bring all that the GPU wrote from its own cache to memory.
pub(super) fn bring_out<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), (Failure, End)> {
    let flushes = [regs::MEMORY_FLUSH, regs::CACHE_FLUSH, regs::MEMORY_FLUSH];
    going.board.announce(format_args!(
        "write {:#08x}, {:#08x} and the first again: bring all that the GPU wrote to memory",
        flushes[0].offset(),
        flushes[1].offset()
    ));
    for register in flushes {
        if let Err(why) = flush(window, going, register) {
            going.board.say(format_args!(
                "guards and image NOT KNOWN: the GPU may still hold what it wrote"
            ));
            return Err((why, MEMORY_UNKNOWN));
        }
    }
    Ok(())
}

/// The first changed byte in the memory behind all that was handed out.
pub(super) fn rest_change<B: Board>(board: &mut B) -> Option<u64> {
    let rest = board.region()?.rest();
    board.clean_and_invalidate(rest);
    board.region()?.rest_change()
}

/// Whether anything was written to memory that nobody was given, behind all
/// that was handed out and in the guards. `behind` is what the caller knows of.
pub(super) fn look_for_strays<B: Board>(
    board: &mut B,
    behind: Option<Failure>,
    last: &str,
) -> Result<(), (Failure, End)> {
    let rest = rest_change(board);
    if behind.is_none() && rest.is_none() {
        board.say(format_args!(
            "the {} MiB behind {last} are unchanged",
            regs::WATCHED_MIB
        ));
    }
    // Here and not only after the step, so that a change gets its report.
    let guard = guard_change(board).map(Failure::GuardChanged);
    let mut strays = [behind, rest.map(Failure::RestChanged), guard]
        .into_iter()
        .flatten();
    let Some(first) = strays.next() else {
        return Ok(());
    };
    for other in strays {
        board.say(format_args!("also: {other}"));
    }
    Err((first, STRAY_WRITE))
}

/// What explains a failure, in groups: those we know best come first. The
/// last ones were never read on this board, so each has its own line.
const REPORT: [(&str, &[Register]); 7] = [
    (
        "GSP and PMU",
        &[
            regs::GSP_CPU,
            regs::GSP_BOOT_RESULT,
            regs::GSP_STATE,
            regs::GSP_MAILBOX_0,
            regs::GSP_MAILBOX_1,
            regs::GSP_ECC,
            regs::PMU_BUS_ERROR,
            regs::PMU_BUS_ERROR_FECS,
            regs::PMU_BUS_ERROR_HOST,
            regs::PMU_CPU,
            regs::PMU_BOOT_RESULT,
        ],
    ),
    (
        "more of the GSP",
        &[
            regs::GSP_BOOT_CONFIG,
            regs::GSP_INTERRUPTS,
            regs::GSP_BUS_ERROR_ADDRESS,
            regs::GSP_BUS_ERROR_STATE,
            regs::GSP_INTERRUPT_MASK,
            regs::GSP_INTERRUPT_TARGET,
            regs::GSP_DMA,
        ],
    ),
    (
        "fences, error flags, refused accesses",
        &[
            regs::FENCE_SYS,
            regs::FENCE_GPCS,
            regs::RING_ERROR,
            regs::RING_ERROR_GPCS,
            regs::BUS_ERRORS,
            regs::REFUSED_SYS_ADDRESS,
            regs::REFUSED_SYS_CODE,
            regs::REFUSED_GPC0_ADDRESS,
            regs::REFUSED_GPC0_CODE,
        ],
    ),
    (
        "memory faults",
        &[
            regs::FAULT_ADDRESS_LOW,
            regs::FAULT_ADDRESS_HIGH,
            regs::FAULT_SOURCE_LOW,
            regs::FAULT_SOURCE_HIGH,
            regs::FAULT_INFO,
            regs::FAULT_STATE,
        ],
    ),
    ("cache settings", &[regs::CACHE_SETTINGS]),
    ("unit enables", &[regs::UNITS_ON]),
    ("time stamp control", &[regs::TIME_STAMPS]),
];

/// Ask the GPU for all that may explain a failure. Only reads, and no value
/// ends it. Nor does a closed gate for work, but the temperature monitor gets
/// its turn, and may switch the board off.
fn diagnose<B: Board>(window: &mut Window<B::Registers>, board: &mut B, why: Failure) {
    board.say(format_args!("Step 4 has failed: {why}"));
    let mut locked = true;
    for (name, registers) in REPORT {
        // May print a heartbeat, so it comes first.
        let _ = board.boundary();
        board.announce(format_args!(
            "read {name}, from {:#08x}",
            registers[0].offset()
        ));
        for register in registers {
            // NVIDIA's driver reads this one only from an open core. On our
            // board the bit is set at rest, too, though registers answer.
            if locked && *register == regs::GSP_BOOT_CONFIG {
                board.say(format_args!("{}: not read, locked", register.name()));
                continue;
            }
            for row in (0..regs::GSP_DMA_SLOTS).map_while(|i| register.row(i)) {
                let Ok(value) = window.read_unjudged(row) else {
                    continue;
                };
                board.say(format_args!("{}", Seen(row, value)));
                if row == regs::GSP_STATE {
                    locked =
                        answered(row, value).map_or(true, |v| v >> regs::CORE_LOCKED_BIT & 1 == 1);
                }
            }
        }
        board.flush();
    }
}

/// A register's value with what we know about its bits.
pub(super) struct Seen(pub Register, pub u32);

impl fmt::Display for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(register, value) = *self;
        write!(
            f,
            "{:#08x} {}: {value:#010x}",
            register.offset(),
            register.name()
        )?;
        if answered(register, value).is_err() {
            return f.write_str(", no answer");
        }
        let bit = |bit: u32| value >> bit & 1 == 1;
        let mut tell = |set: bool, what: &str| if set { f.write_str(what) } else { Ok(()) };
        if register == regs::GSP_STATE {
            tell(bit(regs::CORE_DEBUG_BIT), ", chip for debugging")?;
            tell(bit(regs::CORE_CLEARING_BIT), ", clearing its memories")?;
            tell(bit(regs::CORE_LOCKED_BIT), ", locked")?;
        }
        if register == regs::GSP_CPU || register == regs::PMU_CPU {
            tell(bit(regs::CORE_HALTED_BIT), ", halted")?;
        }
        if register == regs::GSP_BUS_ERROR_STATE || register == regs::FAULT_INFO {
            let valid = bit(regs::ERROR_VALID_BIT);
            tell(valid, ", valid")?;
            tell(!valid, ", there was none")?;
        }
        if register == regs::FAULT_SOURCE_LOW {
            write!(f, ", engine {:#x}", value & regs::FAULT_ENGINE_MASK)?;
        }
        if regs::GSP_DMA.covers(&register) {
            f.write_str(match value & regs::DMA_TARGET_MASK {
                0 => ", the GPU's own memory",
                1 => ", system memory through the CPU's caches",
                2 => ", system memory beside the CPU's caches",
                _ => ", unknown memory",
            })?;
            f.write_str(if bit(regs::DMA_PHYSICAL_BIT) {
                ", physical"
            } else {
                ", virtual"
            })?;
        }
        Ok(())
    }
}
