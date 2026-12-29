// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 3: get the GPU ready for its signed loader. It starts no program on
//! the GPU.
//!
//! First everything is checked and looked at, and a failure leaves the board
//! running: nothing was changed. Then come the writes, in the order of
//! NVIDIA's driver: bus error enables, three pages for the memory unit, the
//! reset of the graphics engine and its GPC, and the four register lists of
//! the netlist file. **Every failure from the first of them on switches the
//! board off**, because only that gives the GPU a known start.
//!
//! Between the two halves of the reset only three registers may be touched,
//! and no line is printed: a line takes longer than anybody has kept the GPC
//! in reset.

use super::access::{answered, GivenPage, MemoryUnit, Registers, Window};
use super::acr_walk::Bounds;
use super::devices::read_table;
use super::firmware;
use super::netlist::{Netlist, RegisterList};
use super::region::{Piece, PAGE};
use super::regs::{self, Register};
use super::steps::{Board, End, Failure, Going, Identified, STATE_UNKNOWN};

const STEP_3_MS: u64 = 5000;
/// How often the flags are read, if there are error answers among them.
const FLAG_PASSES: u32 = 3;
/// List writes for each line on serial and each look at the temperature.
const WRITES_PER_LINE: usize = 16;

/// All that the writes need, checked.
struct Ready<R> {
    window: Window<R>,
    netlist: Netlist<'static>,
    /// For flushes, debug writes and debug reads. The GPU's until the power
    /// goes off.
    pages: [Piece; 3],
    /// What the memory unit said about the cache slices, if it did.
    slices: Option<u32>,
}

/// The GPU after step 3. Its three pages are not in here: it keeps them, and
/// nobody else ever gets them.
pub(super) struct Prepared<R> {
    pub window: Window<R>,
    pub netlist: Netlist<'static>,
    pub wpr1: Bounds,
    /// Faults of the ring that were there up to the reset, and were cleared.
    /// Not 0: not a clean pass, and somebody has to look at it first.
    pub ring_fault: u32,
    pub memory_unit: MemoryUnit,
}

#[inline(never)]
pub(super) fn prepare<B: Board>(
    board: &mut B,
    gpu: Identified<B::Registers>,
) -> Result<Prepared<B::Registers>, (Failure, End)> {
    let mut going = Going::new(board, STEP_3_MS);
    let going = &mut going;
    let wpr1 = gpu.wpr1;
    let Ready {
        mut window,
        netlist,
        pages,
        slices,
    } = check(going, gpu).map_err(|why| (why, End::RunOn))?;
    let (ring_fault, debug_pages) =
        change(going, &mut window, &netlist, &pages).map_err(|why| (why, STATE_UNKNOWN))?;
    Ok(Prepared {
        window,
        netlist,
        wpr1,
        ring_fault,
        memory_unit: MemoryUnit {
            debug_pages,
            slices,
        },
    })
}

/// Everything before the first write.
fn check<B: Board>(
    going: &mut Going<'_, B>,
    gpu: Identified<B::Registers>,
) -> Result<Ready<B::Registers>, Failure> {
    going.board.say(format_args!(
        "GPU step 3: prepare. Starts no program on the GPU"
    ));
    if gpu.gpcs != 1 {
        return Err(Failure::Gpcs(gpu.gpcs));
    }
    let file = going
        .board
        .firmware(firmware::NETLIST)
        .ok_or(Failure::NoFile(firmware::NETLIST))?;
    let netlist = Netlist::parse(file).map_err(Failure::Netlist)?;
    let [a, b, c, d] = netlist.lists.each_ref().map(RegisterList::count);
    going.board.say(format_args!(
        "netlist ok: {} regions, lists {a} + {b} + {c} + {d} = {} writes",
        regs::NETLIST_REGIONS,
        netlist.count()
    ));
    let region = going.board.region().ok_or(Failure::NoMemory)?;
    let mut page = || region.take(PAGE, PAGE).ok_or(Failure::NoMemory);
    let pages = [page()?, page()?, page()?];
    for page in &pages {
        // Their zeros must not come out of a cache after the GPU wrote there.
        going.board.clean_and_invalidate(page.memory());
    }

    let mut window = gpu.window.for_step_3();
    find_graphics_engine(&mut window, going)?;
    let slices = look(&mut window, going)?;
    // The last time that being told to stop leaves the board running.
    going.next(format_args!(
        "write {:#08x}: record bus errors. FIRST CHANGE: a failure from here on switches the \
         board off",
        regs::BUS_ERRORS_ON.offset()
    ))?;
    Ok(Ready {
        window,
        netlist,
        pages,
        slices,
    })
}

/// The device table must have one graphics engine 0, with the reset number we
/// know. Another number would make us reset something else.
fn find_graphics_engine<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    let mut found = None;
    let rows = read_table(window, going, |device| {
        let is_graphics = (device.kind(), device.number()) == (regs::DEVICE_GRAPHICS, 0);
        if is_graphics && found.replace(device).is_some() {
            return Err(Failure::DeviceRows("it has two graphics engines 0"));
        }
        Ok(())
    })?;
    let device = found.ok_or(Failure::DeviceRows("it has no graphics engine 0"))?;
    if !device.is_engine() || device.reset() != regs::GRAPHICS_RESET {
        return Err(Failure::Engine(device.rows));
    }
    going.board.say(format_args!(
        "device table: {rows} rows, graphics engine 0 has reset number {}",
        regs::GRAPHICS_RESET
    ));
    Ok(())
}

/// What the GPU looks like before we change it. Only a register that we need
/// later and that does not answer ends the step, and a clock that is stopped.
/// Returns what the memory unit says about the cache slices, if it does.
fn look<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<Option<u32>, Failure> {
    going.next(format_args!(
        "read error flags, engine enables, old memory pages, cache slices"
    ))?;
    let [ring, gpcs, bus] = flags(window)?;
    let engines = window.read_quietly(regs::ENGINES_ON)?;
    let units = window.read_unjudged(regs::UNITS_ON)?;
    going.board.say(format_args!(
        "before: ring {ring:#x} {gpcs:#x}, bus {bus:#x}, engines {engines:#x}, units {units:#x}"
    ));
    let pages = [
        window.read_quietly(regs::FLUSH_PAGE)?,
        window.read_quietly(regs::DEBUG_WRITE_PAGE)?,
        window.read_quietly(regs::DEBUG_READ_PAGE)?,
    ];
    let slices = [
        window.read_unjudged(regs::RING_SLICES)?,
        window.read_unjudged(regs::MMU_SLICES)?,
        window.read_unjudged(regs::HUB_SLICES)?,
    ];
    let [a, b, c] = slices.map(|value| value & regs::SLICES_MASK);
    going.board.say(format_args!(
        "before: pages {:#x} {:#x} {:#x}, cache slices {:#x} {:#x} {:#x}{}",
        pages[0],
        pages[1],
        pages[2],
        slices[0],
        slices[1],
        slices[2],
        if a == b && b == c {
            ""
        } else {
            ". NOTE: they should agree in their last 5 bits"
        }
    ));

    going.next(format_args!(
        "read the engine clocks, from {:#08x}",
        regs::ENGINE_CLOCKS.offset()
    ))?;
    let mut clocks = [0; regs::ENGINE_CLOCK_SLOTS as usize];
    for (index, clock) in (0..).zip(&mut clocks) {
        // Those of other engines may be silent.
        *clock = match regs::ENGINE_CLOCKS.row(index) {
            Some(slot) => window.read_unjudged(slot)?,
            None => 0,
        };
    }
    let [a, b, c, d, e, f] = clocks;
    going.board.say(format_args!(
        "engine clocks: {a:#x} {b:#x} {c:#x} {d:#x} {e:#x} {f:#x}"
    ));
    // That slot 0 is the graphics engine's is inferred: see `sources.md`.
    let ours = clocks[regs::GRAPHICS_CLOCK_SLOT as usize];
    let clock = answered(regs::ENGINE_CLOCKS, ours)?;
    if clock & regs::ENGINE_CLOCK_MASK == regs::ENGINE_CLOCK_STOPPED {
        return Err(Failure::EngineClock(clock));
    }
    Ok(answered(regs::MMU_SLICES, slices[1]).ok())
}

/// Everything from the first write on. The line about that is out already.
/// Returns the faults that the ring had up to the reset, and what the memory
/// unit was given for the two debug pages.
fn change<B: Board>(
    going: &mut Going<'_, B>,
    window: &mut Window<B::Registers>,
    netlist: &Netlist<'_>,
    pages: &[Piece; 3],
) -> Result<(u32, [GivenPage; 2]), Failure> {
    going.board.changes_now();
    window.write_quietly(regs::BUS_ERRORS_ON, regs::BUS_ERROR_KINDS)?;
    let kinds = window.read_quietly(regs::BUS_ERRORS_ON)?;
    if kinds & regs::BUS_ERROR_KINDS != regs::BUS_ERROR_KINDS {
        // Only our own diagnosis suffers.
        going.board.say(format_args!(
            "NOTE: {} reads {kinds:#x}, wanted {:#x}. Going on",
            regs::BUS_ERRORS_ON.name(),
            regs::BUS_ERROR_KINDS
        ));
    }

    going.next(format_args!("give the memory unit its three pages"))?;
    let [flush, write, read] = pages;
    let values = [
        window.give_page(regs::FLUSH_PAGE, flush)?,
        window.give_page(regs::DEBUG_WRITE_PAGE, write)?,
        window.give_page(regs::DEBUG_READ_PAGE, read)?,
    ];
    going.board.say(format_args!(
        "flush page {:#x}, debug pages {:#x} {:#x}: read back right",
        values[0].value(),
        values[1].value(),
        values[2].value()
    ));

    reset(window, going)?;
    for register in [regs::FECS_MEMORY, regs::GPCCS_MEMORY] {
        going.next(format_args!(
            "read {:#08x} until {} answers",
            register.offset(),
            register.unit().name()
        ))?;
        window.wait_for_answer(register, regs::ENGINE_ROUNDS, regs::ROUND_US, going)?;
    }
    // Nobody knows whether the reset itself leaves a flag, the GPC's end of
    // the ring was in it. So whatever is there now is only told, and cleared.
    // A fault of the ring is told again at the end.
    let left = refused(window, going, &netlist.lists)?;
    let fault = left.as_ref().map_or(0, |r| r.ring & regs::RING_FAULTS);
    going.board.say(format_args!(
        "after the reset: {}",
        if left.is_some() {
            "NOTE: flags were set, and are cleared now"
        } else {
            "no error flag"
        }
    ));

    going.next(format_args!(
        "write {:#08x}: let channels reach the graphics engine",
        regs::GR_CHANNEL_ACCESS.offset()
    ))?;
    let access = window.read_quietly(regs::GR_CHANNEL_ACCESS)?;
    window.write_quietly(regs::GR_CHANNEL_ACCESS, access | regs::CHANNEL_ACCESS)?;
    window.must_read(
        regs::GR_CHANNEL_ACCESS,
        regs::CHANNEL_ACCESS,
        regs::CHANNEL_ACCESS,
    )?;

    // A refused write does not end this at once: these writes stay inside the
    // engine, and the full picture is worth more.
    let mut any = false;
    for list in &netlist.lists {
        let (id, count) = (list.id(), list.count());
        for from in (0..count).step_by(WRITES_PER_LINE) {
            going.next(format_args!("list {id}, from {from} of {count}"))?;
            for entry in from..count.min(from + WRITES_PER_LINE) {
                window.write_entry(list, entry)?;
            }
        }
        let refused = refused(window, going, &netlist.lists)?;
        going.board.say(format_args!(
            "list {id}: {count} written, refused: {}",
            if refused.is_some() { "yes" } else { "no" }
        ));
        any |= no_ring_fault(refused)?;
    }

    let mut cleared = [0; 2];
    for (register, took) in [regs::FECS_MEMORY, regs::GPCCS_MEMORY]
        .into_iter()
        .zip(&mut cleared)
    {
        going.next(format_args!(
            "wait until {} has cleared its memory",
            register.unit().name()
        ))?;
        let start = going.board.now();
        window.wait_quietly(
            register,
            (regs::MEMORY_CLEARING, 0),
            regs::CLEARING_ROUNDS,
            regs::ROUND_US,
            going,
        )?;
        *took = going.since(start);
    }
    going.next(format_args!("wait until the graphics engine is idle"))?;
    let idle = wait_until_idle(window, going)?;
    going.board.say(format_args!(
        "memory cleared after {} us and {} us, idle after {idle} us",
        cleared[0], cleared[1]
    ));
    any |= no_ring_fault(refused(window, going, &netlist.lists)?)?;
    going.board.say(format_args!(
        "in all {} writes from the lists, refused: {}",
        netlist.count(),
        if any { "yes" } else { "no" }
    ));
    if any {
        return Err(Failure::WritesRefused);
    }
    if fault != 0 {
        going.board.say(format_args!(
            "NOTE: NOT A CLEAN PASS. The ring had a fault up to the reset, bits {fault:#x}. It was \
             cleared and did not come back"
        ));
    }
    Ok((fault, [values[1], values[2]]))
}

/// Reset the graphics engine and its GPC. From the first write to the last
/// nothing else of the GPU may be touched, and nothing is printed. All waits
/// together end well within 100 ms.
fn reset<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    let ours = 1 << regs::GRAPHICS_RESET;
    let (rounds, pause) = (regs::ENGINE_ROUNDS, regs::ROUND_US);
    going.next(format_args!(
        "reset the graphics engine and GPC 0, with {:#08x}, {:#08x} and {:#08x}",
        regs::ENGINES_ON.offset(),
        regs::GPCS_RESET.offset(),
        regs::GPC0_RESET.offset()
    ))?;
    let start = going.board.now();
    let before = window.read_quietly(regs::ENGINES_ON)?;
    window.write_quietly(regs::ENGINES_ON, before & !ours)?;
    window.wait_quietly(regs::ENGINES_ON, (ours, 0), rounds, pause, going)?;

    // Each write is read once so that it arrives. What comes back is not
    // judged: the GPCs are in reset.
    window.write_quietly(regs::GPCS_RESET, regs::GPCS_HOLD)?;
    window.read_unjudged(regs::GPCS_RESET)?;
    going.pause(regs::GPCS_HOLD_US);
    window.write_quietly(regs::GPCS_RESET, regs::GPCS_RELEASE)?;
    window.read_unjudged(regs::GPCS_RESET)?;
    let runs = (regs::GPC_RUNS, regs::GPC_RUNS);
    window.wait_quietly(regs::GPC0_RESET, runs, regs::GPC_ROUNDS, pause, going)?;

    let held = window.read_quietly(regs::ENGINES_ON)?;
    window.write_quietly(regs::ENGINES_ON, held | ours)?;
    let after = window.wait_quietly(regs::ENGINES_ON, (ours, ours), rounds, pause, going)?;
    let took = going.since(start);
    going.board.say(format_args!(
        "reset done in {took} us, engines {before:#x}, {held:#x}, {after:#x}{}",
        if (before ^ held | held ^ after) & !ours == 0 {
            ""
        } else {
            ". NOTE: others than ours have changed"
        }
    ));
    Ok(())
}

/// Returns the microseconds it took. Looks at the temperature on the way.
fn wait_until_idle<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<u64, Failure> {
    let start = going.board.now();
    loop {
        // 50 ms at a time.
        let result = window.wait_quietly(
            regs::GR_STATUS,
            (regs::GRAPHICS_BUSY, 0),
            regs::CLEARING_ROUNDS,
            regs::ROUND_US,
            going,
        );
        let took = going.since(start);
        match result {
            Ok(_) => return Ok(took),
            Err(Failure::Timeout { .. }) if took < regs::IDLE_MS * 1000 => going.check()?,
            Err(why) => return Err(why),
        }
    }
}

/// Whether there was a refusal. A fault of the ring itself ends the step at
/// once: then no write is sure to arrive.
pub(super) fn no_ring_fault(refused: Option<Refused>) -> Result<bool, Failure> {
    match refused {
        Some(Refused { ring }) if ring & regs::RING_FAULTS != 0 => Err(Failure::RingFault(ring)),
        other => Ok(other.is_some()),
    }
}

/// The three places where an error leaves a flag.
pub(super) fn flags<R: Registers>(window: &mut Window<R>) -> Result<[u32; 3], Failure> {
    Ok([
        window.read_quietly(regs::RING_ERROR)?,
        window.read_quietly(regs::RING_ERROR_GPCS)?,
        window.read_quietly(regs::BUS_ERRORS)?,
    ])
}

/// The same, with the fences before them if asked for, and one error answer ends
/// nothing: a flag is asked again for 1 ms at most. Such an answer leaves a flag
/// itself, which shows only behind the next fences, so then all is read again.
/// Also gives the last register that did so and then answered.
///
/// The fences are not judged: nobody says what they read, so an error answer of
/// theirs cannot be told from their value.
pub(super) fn flags_patiently<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    mut with_fences: bool,
) -> Result<([u32; 3], Option<Register>), Failure> {
    const FLAGS: [Register; 3] = [regs::RING_ERROR, regs::RING_ERROR_GPCS, regs::BUS_ERRORS];
    let mut silent = None;
    let mut flags = [0; 3];
    for _ in 0..FLAG_PASSES {
        if with_fences {
            pass_fences(window)?;
        }
        let mut again = None;
        for (flag, register) in flags.iter_mut().zip(FLAGS) {
            let mut value = window.read_quietly(register);
            for _ in 0..regs::STATUS_ROUNDS {
                if value.is_ok() {
                    break;
                }
                again = Some(register);
                going.pause(regs::ROUND_US);
                value = window.read_quietly(register);
            }
            *flag = value?;
        }
        if again.is_none() {
            break;
        }
        silent = again;
        with_fences = true;
    }
    Ok((flags, silent))
}

/// Whether one of them is set, once every access has got there.
pub(super) fn any_flag<R: Registers>(window: &mut Window<R>) -> Result<bool, Failure> {
    pass_fences(window)?;
    Ok(flags(window)? != [0; 3])
}

/// Writes are posted: a refusal may still be on its way.
pub(super) fn pass_fences<R: Registers>(window: &mut Window<R>) -> Result<(), Failure> {
    window.read_unjudged(regs::FENCE_SYS)?;
    window.read_unjudged(regs::FENCE_GPCS).map(drop)
}

/// Flags were set, and are cleared.
pub(super) struct Refused {
    /// The ring's own status.
    ring: u32,
}

/// Whether anything was refused since the last call. There is one flag for
/// each part of the GPU and not a count, and it stays set until it is
/// acknowledged. So this prints what is known, clears the flags and makes sure
/// that they are clear: otherwise the next refusal could not be seen, and the
/// step ends. `lists` are those that were being written.
pub(super) fn refused<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    lists: &[RegisterList<'_>],
) -> Result<Option<Refused>, Failure> {
    going.next(format_args!(
        "read the fences {:#08x} and {:#08x}, then the error flags",
        regs::FENCE_SYS.offset(),
        regs::FENCE_GPCS.offset()
    ))?;
    pass_fences(window)?;
    let [ring, gpcs, bus] = flags(window)?;
    if [ring, gpcs, bus] == [0; 3] {
        return Ok(None);
    }
    going.board.say(format_args!(
        "ERROR FLAGS: ring {ring:#x} {gpcs:#x}, bus {bus:#x}"
    ));
    // Two more lines may come, and those of the caller.
    let _ = going.board.boundary();
    show_refused(window, going.board, lists, [ring, gpcs])?;
    going.board.flush();

    if ring != 0 || gpcs != 0 {
        let command = window.read_quietly(regs::RING_COMMAND)?;
        let acknowledge = command & !regs::RING_COMMAND_MASK | regs::RING_ACKNOWLEDGE;
        window.write_quietly(regs::RING_COMMAND, acknowledge)?;
        window
            .wait_quietly(
                regs::RING_COMMAND,
                (regs::RING_COMMAND_MASK, 0),
                regs::ACKNOWLEDGE_ROUNDS,
                regs::ACKNOWLEDGE_ROUND_US,
                going,
            )
            .map_err(|why| match why {
                Failure::Timeout { .. } => Failure::FlagsStay([ring, gpcs, bus]),
                other => other,
            })?;
    }
    if bus != 0 {
        window.write_quietly(regs::BUS_ERRORS, bus)?;
    }
    let still = flags(window)?;
    if still != [0; 3] {
        return Err(Failure::FlagsStay(still));
    }
    Ok(Some(Refused { ring }))
}

/// Print the flags as they are, and what was refused. Judges and clears
/// nothing, and goes on when no more work is permitted.
pub(super) fn show_flags<B: Board>(
    window: &mut Window<B::Registers>,
    board: &mut B,
    whose: &str,
) -> Result<(), Failure> {
    board.announce(format_args!(
        "read the fences {:#08x} and {:#08x}, then the error flags",
        regs::FENCE_SYS.offset(),
        regs::FENCE_GPCS.offset()
    ));
    pass_fences(window)?;
    let ring = window.read_unjudged(regs::RING_ERROR)?;
    let gpcs = window.read_unjudged(regs::RING_ERROR_GPCS)?;
    let bus = window.read_unjudged(regs::BUS_ERRORS)?;
    board.say(format_args!(
        "flags left by {whose}: ring {ring:#x} {gpcs:#x}, bus {bus:#x}"
    ));
    show_refused(window, board, &[], [ring, gpcs])
}

/// The refused addresses that these flags speak of.
fn show_refused<B: Board>(
    window: &mut Window<B::Registers>,
    board: &mut B,
    lists: &[RegisterList<'_>],
    [ring, gpcs]: [u32; 2],
) -> Result<(), Failure> {
    let parts: [(bool, &str, Register, Register); 2] = [
        (
            ring >> regs::REFUSED_SYS_BIT & 1 == 1,
            "the system part",
            regs::REFUSED_SYS_ADDRESS,
            regs::REFUSED_SYS_CODE,
        ),
        (
            gpcs >> regs::REFUSED_GPC0_BIT & 1 == 1,
            "GPC 0",
            regs::REFUSED_GPC0_ADDRESS,
            regs::REFUSED_GPC0_CODE,
        ),
    ];
    for (_, part, address, code) in parts.into_iter().filter(|(set, ..)| *set) {
        // The code looks like "no such register". That is what it is for.
        let address = window.read_unjudged(address)?;
        let code = window.read_unjudged(code)?;
        let from = lists
            .iter()
            .find_map(|list| Some((list.id(), list.position(address)?)));
        match from {
            Some((list, entry)) => board.say(format_args!(
                "{part} refused {address:#x}, code {code:#010x}: list {list}, entry {entry}"
            )),
            None => board.say(format_args!(
                "{part} refused {address:#x}, code {code:#010x}{}",
                if lists.is_empty() { "" } else { ": in no list" }
            )),
        }
    }
    Ok(())
}
