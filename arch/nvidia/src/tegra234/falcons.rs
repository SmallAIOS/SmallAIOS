// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! FECS and GPCCS, the two cores that manage the graphics engine: what they
//! must know before they are loaded, their start, and two questions to FECS.
//! NVIDIA's closed programs run on them.

use super::access::Window;
use super::floorsweep::Parts;
use super::pmu::Pmu;
use super::regs;
use super::steps::{Board, Failure, Going};

const TPCS: usize = regs::TPC_COUNT as usize;

/// Where each TPC sits, by its number in the whole GPU. (Each TPC has two
/// SMs, which share its number.)
///
/// `masks` say which of the four TPCs belong to which of the two PES. NVIDIA's
/// driver takes TPCs away one after the other, each time the one without which
/// the most PES still have a TPC, and of equals the last. The first to go gets
/// number 0. A place counts PES by PES, and so differs from a TPC's bit.
pub(super) fn places(masks: [u32; 2]) -> Option<[u32; TPCS]> {
    let all = (1 << regs::TPC_COUNT) - 1;
    if masks[0] ^ masks[1] != all || masks.iter().any(|mask| mask.count_ones() != 2) {
        return None;
    }
    let place = |tpc: u32| {
        let below = (1 << tpc) - 1;
        if masks[0] >> tpc & 1 == 1 {
            (masks[0] & below).count_ones()
        } else {
            masks[0].count_ones() + (masks[1] & below).count_ones()
        }
    };
    let mut left = all;
    let mut places = [0; TPCS];
    for number in &mut places {
        // Of equals, this gives the last.
        let next = (0..regs::TPC_COUNT)
            .filter(|tpc| left >> tpc & 1 == 1)
            .max_by_key(|tpc| {
                let without = left & !(1 << tpc);
                masks.iter().filter(|mask| **mask & without != 0).count()
            })?;
        left &= !(1 << next);
        *number = place(next);
    }
    Some(places)
}

/// What the GPC says about its parts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pes: u32,
    masks: [u32; regs::PES_COUNT as usize],
    places: [u32; TPCS],
}

impl Layout {
    /// Which TPCs each PES has, as [`regs::PES_TPCS`] says.
    pub const fn masks(&self) -> [u32; regs::PES_COUNT as usize] {
        self.masks
    }
    /// The same parts for step 7, which knows only those of our board.
    pub fn parts(&self) -> Result<Parts, &'static str> {
        Parts::known(self.pes, self.masks, self.places)
    }
}

/// Only reads. A GPC that we do not know ends the step.
pub(super) fn look<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<Layout, Failure> {
    going.next(format_args!(
        "read the parts of GPC 0, {:#08x}, {:#08x}, {:#08x}",
        regs::PES_TPCS.offset(),
        regs::PES_LIVE.offset(),
        regs::GPC0_UNITS.offset()
    ))?;
    let mut masks = [0; regs::PES_COUNT as usize];
    for (pes, mask) in (0..).zip(&mut masks) {
        let register = regs::PES_TPCS.row(pes).unwrap_or(regs::PES_TPCS);
        *mask = window.read_quietly(register)? & regs::PES_TPCS_MASK;
    }
    let pes = window.read_quietly(regs::PES_LIVE)? & regs::PES_LIVE_MASK;
    let units = window.read_quietly(regs::GPC0_UNITS)?;
    going.tell(format_args!(
        "GPC 0: PES {pes:#x} with TPCs {:#x} and {:#x}, units {units:#x}",
        masks[0], masks[1]
    ));
    if pes != (1 << regs::PES_COUNT) - 1 {
        return Err(Failure::Layout(regs::PES_LIVE, pes));
    }
    if units & regs::TPCS_MASK != regs::TPC_COUNT {
        return Err(Failure::Layout(regs::GPC0_UNITS, units));
    }
    let both = masks[0] | masks[1] << 16;
    let places = places(masks).ok_or(Failure::Layout(regs::PES_TPCS, both))?;
    Ok(Layout { pes, masks, places })
}

/// Which PES are in use, and each TPC's number. FECS reads it when it starts.
pub(super) fn number_tpcs<B: Board>(
    pmu: &mut Pmu,
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    layout: &Layout,
) -> Result<(), Failure> {
    // So that what is refused from here on is one of these writes.
    pmu.settle(window, going)?;
    going.next(format_args!(
        "write {:#08x}, {:#08x} and {:#08x}: the PES in use, and the TPCs' numbers",
        regs::PES_MASK.offset(),
        regs::TPC_NUMBER.offset(),
        regs::TPC_NUMBER_IN_GPC.offset()
    ))?;
    let numbers = || {
        (0..).zip(layout.places).flat_map(|(number, place)| {
            [regs::TPC_NUMBER, regs::TPC_NUMBER_IN_GPC]
                .into_iter()
                .filter_map(move |register| Some((register.row(place)?, number)))
        })
    };
    window.write_quietly(regs::PES_MASK, layout.pes)?;
    for (register, number) in numbers() {
        window.write_quietly(register, number)?;
    }
    // Before anything is read back: a refused read would look the same.
    pmu.settle(window, going)?;
    window.must_read(regs::PES_MASK, u32::MAX, layout.pes)?;
    for (register, number) in numbers() {
        window.must_read(register, u32::MAX, number)?;
    }
    let [a, b, c, d] = layout.places;
    going.tell(format_args!(
        "TPCs 0 to 3 are at the places {a}, {b}, {c}, {d}: read back right"
    ));
    Ok(())
}

/// Start both, and wait until FECS says that they are ready.
pub(super) fn start<B: Board>(
    pmu: &mut Pmu,
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<(), Failure> {
    going.next(format_args!(
        "read FECS, {:#08x}, {:#08x}, {:#08x}, and what was loaded, {:#08x}",
        regs::FECS_CPU.offset(),
        regs::FECS_READY.offset(),
        regs::FECS_ERROR.offset(),
        regs::FECS_SIGNED.offset()
    ))?;
    let core = window.read_unjudged(regs::FECS_CPU)?;
    let ready = window.read_unjudged(regs::FECS_READY)?;
    let error = window.read_unjudged(regs::FECS_ERROR)?;
    let mut signed = [0; 4];
    for (row, value) in (0..).zip(&mut signed) {
        let register = regs::FECS_SIGNED.row(row).unwrap_or(regs::FECS_SIGNED);
        *value = window.read_unjudged(register)?;
    }
    let [a, b, c, d] = signed;
    going.tell(format_args!(
        "FECS: core {core:#x}, ready word {ready:#x}, error word {error:#x}, signed mark {a:#x} \
         {b:#x} {c:#x} {d:#x}"
    ));

    going.next(format_args!(
        "start GPCCS with {:#08x}, write {:#08x}, {:#08x} and {:#08x}, start FECS with {:#08x}: \
         two more closed programs",
        regs::GPCCS_START.offset(),
        regs::FECS_READY.offset(),
        regs::FECS_MAILBOX_1.offset(),
        regs::FECS_ERROR.offset(),
        regs::FECS_START.offset()
    ))?;
    window.write_quietly(regs::GPCCS_START, regs::FALCON_START)?;
    window.write_quietly(regs::FECS_READY, 0)?;
    window.write_quietly(regs::FECS_MAILBOX_1, regs::FECS_IS_READY)?;
    window.write_quietly(regs::FECS_ERROR, 0)?;
    // So that a "ready" can only be a new one.
    window.must_read(regs::FECS_READY, u32::MAX, 0)?;
    window.must_read(regs::FECS_ERROR, u32::MAX, 0)?;
    window.write_quietly(regs::FECS_START, regs::FALCON_START)?;

    let (mut last, mut error) = (0, Some(0));
    let what = ("FECS, ready", regs::ANSWER_MS);
    let waited = ask(pmu, window, going, what, |ready, said, _| {
        last = ready;
        error = Some(said);
        match ready {
            0 => Ok(None),
            regs::FECS_IS_READY => Ok(Some(())),
            _ => Err(Failure::Fecs(ready, error)),
        }
    });
    waited.map_err(|why| match why {
        // Its error word explains that, if anything does.
        Failure::Silent(..) => Failure::Fecs(last, error),
        other => other,
    })
}

/// Wait for FECS with its ready word and its error word. The second one is
/// only told: NVIDIA's driver looks at it after an interrupt, and it can hold
/// harmless things.
fn ask<B: Board, T>(
    pmu: &mut Pmu,
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    what: (&'static str, u64),
    mut judge: impl FnMut(u32, u32, &mut Window<B::Registers>) -> Result<Option<T>, Failure>,
) -> Result<T, Failure> {
    let mut told = 0;
    pmu.wait(window, going, what, |pmu, window, going, open| {
        if let Some(open) = open {
            pmu.messages(window, going, &open, None)?;
        }
        let error = window.read_quietly(regs::FECS_ERROR)?;
        if error != told {
            told = error;
            going.tell(format_args!(
                "NOTE: {} at {:#08x} reads {error:#x}",
                regs::FECS_ERROR.name(),
                regs::FECS_ERROR.offset()
            ));
        }
        let ready = window.read_quietly(regs::FECS_READY)?;
        judge(ready, error, window)
    })
}

/// Set FECS's watchdog, then ask how large the image of a context is. The
/// second answer proves that the program works. Returns the bytes.
pub(super) fn ask_image_size<B: Board>(
    pmu: &mut Pmu,
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
) -> Result<u32, Failure> {
    going.next(format_args!(
        "write {:#08x}, {:#08x}, {:#08x} and {:#08x}: set FECS's watchdog",
        regs::FECS_CONTEXT.offset(),
        regs::FECS_READY.offset(),
        regs::FECS_DATA.offset(),
        regs::FECS_METHOD.offset()
    ))?;
    window.write_quietly(regs::FECS_CONTEXT, 0)?;
    window.write_quietly(regs::FECS_READY, 0)?;
    window.write_quietly(regs::FECS_DATA, regs::WATCHDOG_LONGEST)?;
    window.write_quietly(regs::FECS_METHOD, regs::METHOD_WATCHDOG)?;
    // NVIDIA's driver waits for no answer.
    going.pause(regs::WATCHDOG_PAUSE_US);

    going.next(format_args!(
        "write the last three again: ask FECS for the size of a context"
    ))?;
    // Not read back: the answer to the first may come only now.
    window.write_quietly(regs::FECS_READY, 0)?;
    window.write_quietly(regs::FECS_DATA, 0)?;
    window.write_quietly(regs::FECS_METHOD, regs::METHOD_IMAGE_SIZE)?;
    let mut last = 0;
    let sizes = regs::IMAGE_SIZE_LEAST..=regs::IMAGE_SIZE_MOST;
    let what = ("the size of a context", regs::ANSWER_MS);
    let waited = ask(pmu, window, going, what, |answer, _, _| {
        last = answer;
        Ok(sizes.contains(&answer).then_some(answer))
    });
    let size = waited.map_err(|why| match why {
        Failure::Silent(..) => Failure::ImageSize(last),
        other => other,
    })?;
    going.tell(format_args!(
        "FECS says: the image of a context has {size:#x} bytes{}",
        if size.is_multiple_of(regs::IMAGE_SIZE_UNIT) {
            ""
        } else {
            ". NOTE: not a multiple of 256"
        }
    ));
    Ok(size)
}
