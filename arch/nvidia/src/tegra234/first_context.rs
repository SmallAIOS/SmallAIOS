// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 7 up to the channel: is everything as we know it, the settings of the
//! graphics engine, and the first image of a context.
//!
//! The image is made as NVIDIA's driver makes it. FECS gets an empty one in an
//! address space of its own ("bind"). Five lists of the netlist bring the
//! engine into its first state, with waits between. Then FECS writes that state
//! to the image ("save"). Only an image with FECS's own five marks is copied
//! for the channel.
//!
//! **Asked first.** Every register that step 7 writes and that can be read was
//! read before the first write, in this boot. A register that must answer is
//! asked for up to 1 ms. One that only tells more ends nothing: see
//! `copy_ask.rs`.
//!
//! **In the lists** the PMU's program gets its look every 10 ms, and the error
//! flags are looked at with each wait. So a refused write, or an engine that
//! hangs, is told with the list and the entry.

use alloc::boxed::Box;
use core::cell::{Cell, RefCell};

use super::access::{answered, FecsMethod, GivenPage, Window, BIND, MIRRORED, SAVE};
use super::channel::Contents;
use super::channel_run::{NO_MEMORY, ROUND_US, SERVE_US};
use super::compute::{inside, Step};
use super::context::{build, Wanted};
use super::context_lists::{Bundles, Registers};
use super::context_lists::{ContextLists, EachBundles, Kind as _, LongBundles, Methods};
use super::context_walk::{CheckedContext, Outside, Work};
use super::copy_report::Explained;
use super::devices::{Devices, Host};
use super::firmware::NETLIST;
use super::floorsweep::{changes, writes, Parts};
use super::matrix::{Matrix, PRODUCT};
use super::programs::check_clocks;
use super::regs::{self, Register};
use super::steps::{Board, Failure, KERNEL_STEP};
use super::vector::{Vector, PROGRAMS};

pub(super) type FecsMethodOpen = Option<&'static FecsMethod>;

/// The settings that are other ones while the lists are written. After a
/// failure they are left so: the report shows the engine as it hung, and the
/// board goes off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unfinished {
    None,
    /// No limits for going idle.
    Limits,
    /// Nor does it go idle by itself.
    AutoIdle,
    /// Nor do the bundles go the usual way.
    Bundles,
}

/// The error words that may take a pass away: the engine's, the GPC's, and
/// those of the four TPCs. Their first readings are from right before the
/// submit: some of them have bits set when all is well.
const WORDS: usize = 8;

#[derive(Debug)]
pub(super) struct ErrorWords {
    first: [Option<u32>; WORDS],
}

/// Which words, and the bits that say no error.
fn error_words() -> [(Register, u32); WORDS] {
    let tpc = |number| {
        let register = regs::TPC_EXCEPTIONS;
        (register.row(number).unwrap_or(register), 0)
    };
    [
        (regs::GR_EXCEPTIONS, 0),
        (regs::FE_ERROR, regs::ERROR_WORD_ENABLED),
        (regs::SKED_ERROR, 0),
        (regs::GPC_EXCEPTIONS, 0),
        tpc(0),
        tpc(1),
        tpc(2),
        tpc(3),
    ]
}

impl ErrorWords {
    pub const NONE: Self = Self {
        first: [None; WORDS],
    };

    pub fn not_seen(&self) -> usize {
        self.first.iter().filter(|word| word.is_none()).count()
    }
}

/// FECS's events that are errors. Of the other bits NVIDIA's header names none,
/// and its driver does no more than report them.
const FECS_EVENT_ERRORS: u32 = regs::FECS_EVENTS & !regs::FECS_CORRECTED;

/// Error words that are only printed: those of the SMs.
const SM_WORDS: [Register; 4] = [
    regs::WARP_ERROR_0,
    regs::WARP_ERROR_1,
    regs::SM_ERROR_0,
    regs::SM_ERROR_1,
];

/// What the channel's tables show for step 8.
fn work(vector: &Option<Box<Vector>>) -> &[Work] {
    vector.as_ref().map_or(&[], |vector| vector.shown())
}

/// Only more to print, asked before the first write so that nobody is surprised
/// later.
const ONLY_TOLD: [Register; 6] = [
    regs::GR_CLASS_ERROR,
    regs::GR_FECS_INTERRUPTS,
    regs::GR_INTERRUPTS_ON,
    regs::FE_ERROR_INFO,
    regs::TRAPPED_ADDRESS,
    regs::SM_L1_TAGS,
];

impl<B: Board> Step<'_, '_, B> {
    /// Everything before the first write.
    #[inline(never)]
    pub(super) fn look(&mut self) -> Result<Parts, Failure> {
        // A flag from before is not ours to clear.
        self.pmu.settle(self.window, self.going)?;
        check_clocks(self.going)?;
        // The whole file, by the rules of all five lists.
        self.lists()?;
        let layout = self.own.layout;
        let parts = layout.parts().map_err(Failure::Channel)?;

        self.going.next(format_args!(
            "read the graphics engine and FECS, {:#08x}, {:#08x}, from {:#08x}",
            regs::GR_STATUS.offset(),
            regs::GR_INTERRUPTS.offset(),
            regs::FECS_ANSWER.offset()
        ))?;
        self.until_idle(regs::GR_BUSY)?;
        for register in [regs::GR_STATUS, regs::FECS_ANSWER] {
            self.need(register)?;
        }
        let zero = [
            (regs::GR_INTERRUPTS, 0),
            (regs::FECS_ERROR_SEEN, 0),
            (regs::FECS_NO_CONTEXT, 0),
            (regs::FECS_INTERRUPTS, !FECS_EVENT_ERRORS),
        ];
        for (register, harmless) in zero {
            let value = self.need(register)?;
            if value & !harmless != 0 {
                return Err(Failure::Runlist(register, value, "it is not 0 any more"));
            }
        }
        self.cores_run()?;
        let engines = self.need(regs::ENGINES_SEEN)?;
        if engines >> regs::GRAPHICS_RESET & 1 == 0 {
            return Err(Failure::GraphicsOff(engines));
        }

        self.going.next(format_args!(
            "read how many units there are, {:#08x}, {:#08x}, and those of GPC 0, {:#08x}",
            regs::GPCS_THERE.offset(),
            regs::TPCS_THERE.offset(),
            regs::PES_TPCS.offset()
        ))?;
        let there = [regs::GPCS_THERE, regs::TPCS_THERE];
        let mut counts = [0; 2];
        for (count, register) in counts.iter_mut().zip(there) {
            *count = self.need(register)? & regs::THERE_MASK;
        }
        if counts[0] * counts[1] != regs::TPCS_OF_THE_TYPE {
            return Err(Failure::Units(counts));
        }
        for (number, mask) in (0..).zip(layout.masks()) {
            let register = regs::PES_TPCS.row(number).unwrap_or(regs::PES_TPCS);
            let value = self.need(register)?;
            if value & regs::PES_TPCS_MASK != mask {
                let why = "step 5 has read other TPCs";
                return Err(Failure::Runlist(register, value, why));
            }
        }

        self.going.next(format_args!(
            "read all registers whose value matters or changes later, from {:#08x}",
            regs::MMU_STATE.offset()
        ))?;
        for register in [
            regs::MMU_STATE,
            regs::MMU_DEBUG,
            regs::FE_POWER,
            regs::GR_DEBUG_2_SET,
            regs::GR_DEBUG_0_SET,
            regs::PD_SET,
            regs::PE_VAF_SET,
            regs::PES_VSC_SET,
            regs::SM_TEXIO_SET,
            regs::SM_DISPATCH_SET,
            regs::MPC_DEBUG_SET,
            regs::WARP_ERRORS_ON,
            regs::SM_ERRORS_ON,
        ] {
            self.need(register)?;
        }
        self.look_at_memory_unit()?;
        // Whatever these answer ends nothing.
        self.tell(&[regs::FECS_CONTEXT_HOLD, regs::GPCCS_CONTEXT_HOLD])?;
        self.tell(&ONLY_TOLD)?;
        for (register, _) in error_words() {
            self.ask(register)?;
        }
        self.tell_sm_words()?;

        self.look_at_host(engines)?;
        self.own.old_faults = self.ask(regs::FAULT_STATE)?;
        self.tell(&[regs::FAULT_STATE, regs::FAULT_INFO])?;
        // The host looks for the method buffer there. Told first: nobody has
        // seen yet what it reads once a channel has used it.
        self.tell(&[regs::BAR2_SEEN])?;
        let block = (self.own.copied.bar2_block() >> regs::PAGE_SHIFT) as u32;
        self.see(regs::BAR2_SEEN, u32::MAX, block | regs::BAR2_FORM)?;
        self.pmu.settle(self.window, self.going)?;
        Ok(parts)
    }

    /// What the GPCs get from step 3. The hub must still have it, if it says
    /// anything.
    #[inline(never)]
    fn look_at_memory_unit(&mut self) -> Result<(), Failure> {
        let unit = self.own.memory_unit;
        let seen = [regs::DEBUG_WRITE_SEEN, regs::DEBUG_READ_SEEN];
        for (register, page) in seen.into_iter().zip(unit.debug_pages) {
            self.see(register, u32::MAX, page.value())?;
        }
        let [write, read] = unit.debug_pages.map(GivenPage::value);
        self.going.tell(format_args!(
            "the debug pages of step 3 for the GPCs: {write:#x} {read:#x}"
        ));
        let register = regs::MMU_SLICES;
        let slices = match (self.ask_patiently(register)?, unit.slices) {
            (Some(now), before) => {
                let same = before.is_none_or(|before| before == now);
                self.going.tell(format_args!(
                    "{}{}",
                    Explained(register, now),
                    if same { "" } else { ". NOTE: not as in step 3" }
                ));
                now
            }
            (None, Some(before)) => {
                self.going.tell(format_args!(
                    "NOTE: taken from step 3: {}",
                    Explained(register, before)
                ));
                before
            }
            // It has never answered in this boot.
            (None, None) => self.need(register)?,
        };
        self.own.memory_unit.slices = Some(slices);
        Ok(())
    }

    /// The graphics engine in the device table, and its runlist, which nobody
    /// may use yet. All engines on it must be out of reset.
    #[inline(never)]
    fn look_at_host(&mut self, engines: u32) -> Result<(), Failure> {
        let mut tries = 0;
        let devices = loop {
            match Devices::read(self.window, self.going) {
                Err(Failure::NoAnswer(register, _)) if tries < regs::STATUS_ROUNDS => {
                    tries += 1;
                    self.forgive(register, 1)?;
                    self.going.pause(ROUND_US);
                }
                other => break other?,
            }
        };
        let engine = devices.graphics_engine()?;
        self.going.tell(format_args!("taken: {engine}"));
        let wanted = devices.resets_on_runlist_of(&engine)?;
        if engines & wanted != wanted {
            return Err(Failure::NeighboursOff(engines, wanted));
        }
        self.window.may_use_runlist(&engine);
        let (values, second) = self.look_at_runlist(&engine)?;
        let host = Host::new(engine, values, second, None)?;
        self.take_host(host)
    }

    /// Both cores run. While they work they need not say that they wait.
    pub(super) fn cores_run(&mut self) -> Result<(), Failure> {
        for register in [regs::FECS_CPU, regs::GPCCS_CPU] {
            let value = self.read(register)?;
            if value >> regs::CORE_HALTED_BIT & 1 == 1 {
                return Err(Failure::Runlist(register, value, "the core has halted"));
            }
            self.going.tell(format_args!(
                "{} at {:#08x}: {value:#x}{}",
                register.name(),
                register.offset(),
                if value == regs::CORES_WAIT {
                    ""
                } else {
                    ". NOTE: not as in step 5. It runs"
                }
            ));
        }
        Ok(())
    }

    /// The lists of the netlist, checked.
    #[inline(never)]
    fn lists(&mut self) -> Result<ContextLists<'static>, Failure> {
        let file = self.going.board.firmware(NETLIST);
        let file = file.ok_or(Failure::NoFile(NETLIST))?;
        ContextLists::parse(file).map_err(Failure::ContextFile)
    }

    /// Do it again if a register that it reads first gave an error answer:
    /// then nothing was written.
    fn again<T>(
        &mut self,
        mut act: impl FnMut(&mut Window<B::Registers>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        // From here a flag is this register's.
        self.pmu.settle(self.window, self.going)?;
        let mut errors = 0;
        let result = loop {
            let (register, value) = match act(self.window) {
                Err(Failure::NoAnswer(register, value)) => (register, value),
                other => break other?,
            };
            // At once, so that a refused write shows.
            self.clear_flag()?;
            errors += 1;
            if errors > regs::STATUS_ROUNDS {
                return Err(Failure::NoAnswer(register, value));
            }
            if errors == 1 {
                self.going.tell(format_args!(
                    "NOTE: {} at {:#08x} gave an error answer, {value:#010x}. Asked again",
                    register.name(),
                    register.offset()
                ));
            }
            self.going.pause(ROUND_US);
        };
        // Whether the write was refused.
        self.pmu.settle(self.window, self.going)?;
        Ok(result)
    }

    /// Change some bits of a register. What it reads then is only told: a refused
    /// write leaves an error flag, and an engine in a wrong state shows in the
    /// waits, the image and the marks.
    fn change(&mut self, register: Register, clear: u32, set: u32) -> Result<(), Failure> {
        let (old, new) = self.again(|window| window.change(register, clear, set))?;
        self.going.tell(format_args!(
            "{} at {:#08x}: {old:#x}, now {new:#x}",
            register.name(),
            register.offset()
        ));
        self.notice(register, clear | set, set)
    }

    /// Look after the PMU if it is time. For the lists, whose entries are
    /// faster than a look.
    fn serve_if_due(&mut self) -> Result<(), Failure> {
        if self.going.since(self.own.served_at) >= SERVE_US {
            // What is there now is of the list, and not of a PMU that is closed.
            self.pmu.settle(self.window, self.going)?;
            self.serve()?;
            self.going.check()?;
            self.own.served_at = self.going.board.now();
        }
        Ok(())
    }

    /// Wait until these bits of the engine's status are 0.
    pub(super) fn until_idle(&mut self, bits: u32) -> Result<(), Failure> {
        let idle = |value| value & bits == 0;
        let (took, late) = self.until(regs::GR_STATUS, regs::LIST_MS, idle)?;
        self.own.longest = self.own.longest.max(took);
        if late {
            return Err(Failure::Late(regs::GR_STATUS, took, regs::LIST_MS));
        }
        Ok(())
    }

    /// Which units there are, for all parts of the engine.
    #[inline(never)]
    fn write_parts(&mut self, parts: &Parts) -> Result<(), Failure> {
        self.going.next(format_args!(
            "write which units there are: {:#08x}, {:#08x}, {:#08x}, {:#08x} and 56 more",
            regs::SM_TEXIO_SET.offset(),
            regs::SM_DISPATCH_SET.offset(),
            regs::GR_DEBUG_0_SET.offset(),
            regs::MPC_DEBUG_SET.offset()
        ))?;
        for (register, clear, set) in changes(parts) {
            self.change(register, clear, set)?;
        }
        for step in writes(parts) {
            self.window.write_part(&step)?;
        }
        self.pmu.settle(self.window, self.going)
    }

    fn tell_mirrored(&mut self, register: Register, value: u32) {
        self.going.tell(format_args!(
            "{} at {:#08x}: now {value:#010x}",
            register.name(),
            register.offset()
        ));
    }

    /// The first writes: what the engine must know once after its reset.
    #[inline(never)]
    pub(super) fn prepare_engine(&mut self, parts: &Parts) -> Result<(), Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}, the GPCs' memory unit from {:#08x} on, and {:#08x}. The first change \
             of this step",
            regs::ENGINE_KINDS.offset(),
            regs::GPCS_MMU.offset(),
            regs::FECS_EVENTS_ON.offset()
        ))?;
        self.put(regs::ENGINE_KINDS, regs::ENGINE_ALL)?;
        for (number, setting) in MIRRORED.iter().enumerate() {
            if number == 1 {
                for register in [regs::GPCS_COUNT_UNITS, regs::GPCS_COUNT_REQUESTS] {
                    self.put(register, 0)?;
                }
            }
            let (register, value) = self.again(|window| window.mirror(setting))?;
            self.tell_mirrored(register, value);
        }
        let unit = self.own.memory_unit;
        let [write, read] = unit.debug_pages;
        for (register, page) in [
            (regs::GPCS_DEBUG_WRITE, write),
            (regs::GPCS_DEBUG_READ, read),
        ] {
            self.window.mirror_page(register, page)?;
            self.was_put(register, page.value())?;
            self.tell_mirrored(register, page.value());
        }
        let register = regs::GPCS_SLICES;
        // The look has filled it in, or ended the step.
        let slices = unit.slices.ok_or(Failure::NotListed(register))?;
        self.window.mirror_slices(slices)?;
        self.was_put(register, slices)?;
        self.tell_mirrored(register, slices);
        self.put(regs::FECS_EVENTS_ON, regs::FECS_EVENTS)?;
        self.write_parts(parts)?;
        self.until_idle(regs::GR_BUSY)?;
        self.pmu.settle(self.window, self.going)
    }

    /// Ask the front end for this power, and wait until it is so.
    fn power(&mut self, value: u32) -> Result<(), Failure> {
        self.put(regs::FE_POWER, value)?;
        let done = |value| value & regs::FE_POWER_ASKED == 0;
        let (took, late) = self.until(regs::FE_POWER, regs::FE_POWER_MS, done)?;
        if late {
            return Err(Failure::Late(regs::FE_POWER, took, regs::FE_POWER_MS));
        }
        Ok(())
    }

    /// Have the GPU do this flush. An error answer means "not yet".
    pub(super) fn flush(&mut self, register: Register) -> Result<(), Failure> {
        self.flush_counted(register).map(drop)
    }

    /// The same. Returns how many looks with an answer it took: 1 if it was done
    /// at the first.
    pub(super) fn flush_counted(&mut self, register: Register) -> Result<u32, Failure> {
        self.put(register, regs::FLUSH_GO)?;
        let looks = Cell::new(0);
        let done = |value| {
            looks.set(looks.get() + 1);
            value & regs::FLUSH_BUSY == 0
        };
        let (took, late) = self.until(register, regs::FE_POWER_MS, done)?;
        if late {
            return Err(Failure::Late(register, took, regs::FE_POWER_MS));
        }
        Ok(looks.get())
    }

    /// Bring all that the GPU wrote to memory.
    pub(super) fn bring_out_patiently(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}, {:#08x} and the first again: bring all that the GPU wrote to memory",
            regs::MEMORY_FLUSH.offset(),
            regs::CACHE_FLUSH.offset()
        ))?;
        [regs::MEMORY_FLUSH, regs::CACHE_FLUSH, regs::MEMORY_FLUSH]
            .into_iter()
            .try_for_each(|register| self.flush(register))
    }

    /// The roots of all page tables that the GPU has had.
    pub(super) fn roots_before(&self) -> [u64; 3] {
        let [own, of_bar2] = self.own.copied.roots();
        [own, of_bar2, self.pmu.memory().root()]
    }

    /// The memory for both contexts, checked where it lies, and the engine's
    /// context state reset.
    #[inline(never)]
    pub(super) fn make_context(&mut self, parts: &Parts) -> Result<(), Failure> {
        self.serve()?;
        // Later than in step 6, so other numbers.
        let contents = Contents::new(self.going.board.now());
        let wanted = Wanted {
            image_bytes: self.own.image_bytes,
            parts,
            contents,
            more_pages: match (&self.own.kernels, self.own.limit > KERNEL_STEP) {
                (None, _) => 0,
                (Some(_), false) => 1,
                (Some(_), true) if self.own.weights.is_some() => {
                    1 + regs::MATRIX_TABLE_PAGES + regs::WINDOW_TABLE_PAGES
                }
                (Some(_), true) => 1 + regs::MATRIX_TABLE_PAGES,
            },
        };
        let most_rows = self.going.board.most_rows();
        let region = self.going.board.region().ok_or(Failure::NoMemory)?;
        let mut built = build(region, wanted).map_err(Failure::Channel)?;
        if let Some(kernels) = self.own.kernels.take() {
            let with_matrix = self.own.limit > KERNEL_STEP;
            let names: &[&str] = if with_matrix {
                &[PROGRAMS[0], PROGRAMS[1], PRODUCT]
            } else {
                &PROGRAMS
            };
            let tables = &mut built.channel;
            let vector = Vector::make(region, tables, contents, &kernels, names);
            let vector = vector.map_err(Failure::Channel)?;
            if with_matrix {
                let matrix = Matrix::make(region, tables, contents, most_rows, self.own.case);
                self.own.matrix = Some(matrix.map_err(Failure::Channel)?);
            }
            self.own.vector = Some(vector);
        }
        let rest = region.rest();
        let mut last = 0;
        if let Some(weights) = self.own.weights.take() {
            // From here on the tables take their time.
            last = self.going.board.now();
            let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
            let board = &mut *self.going.board;
            matrix
                .show_window(weights, &mut built.channel, || {
                    let _ = board.boundary();
                })
                .map_err(Failure::Channel)?;
        }
        if let (Some(vector), Some(matrix)) = (&mut self.own.vector, &self.own.matrix) {
            vector.show_too(matrix.shown());
        }
        let has_window = last != 0;
        let mut longest = 0;
        if has_window {
            longest = self.going.since(last);
        }
        self.serve()?;
        let before = self.roots_before();
        let inside = inside(self.going.board)?;
        if has_window {
            last = self.going.board.now();
        }
        let board = &mut *self.going.board;
        // Zeros from the start. They must not come out of a cache later.
        board.clean_and_invalidate(rest);
        // The channel of step 6 is off, and its host is another one. Whatever
        // is there after this step is new.
        board.clean_and_invalidate(self.own.copied.clear_buffer());
        let outside = Outside {
            inside,
            before: &before,
            work: work(&self.own.vector),
        };
        let board = RefCell::new(board);
        let clean = |piece| board.borrow_mut().clean_and_invalidate(piece);
        let between = || {
            if has_window {
                let _ = board.borrow_mut().boundary();
            }
        };
        let context = CheckedContext::check_long(built, parts, outside, clean, between)
            .map_err(Failure::ContextMemory)?;
        if has_window {
            longest = longest.max(self.going.since(last));
        }
        self.serve()?;
        if has_window {
            self.going.tell(format_args!(
                "the tables also show the window with weights in high memory, read-only. Nobody \
                 could look after the PMU for {longest} us while they were made and checked"
            ));
        }
        let [first, channel] = context.roots();
        self.going.tell(format_args!(
            "memory for the context: its instance block {:#x}, page tables {first:#x}, those of \
             the channel {channel:#x}, image of {:#x} bytes. All checked in memory",
            context.block(),
            self.own.image_bytes
        ));

        self.going.next(format_args!(
            "write {:#08x}: memory flush. Then {:#08x} and {:#08x}: forget old page tables",
            regs::MEMORY_FLUSH.offset(),
            regs::TABLES_ROOT.offset(),
            regs::TABLES_FORGET.offset()
        ))?;
        self.flush(regs::MEMORY_FLUSH)?;
        self.forget(|window| window.forget_context_tables(&context))?;
        self.own.context = Some(context);

        self.going.next(format_args!(
            "write {:#08x}, {:#08x} and {:#08x}: reset the engine's context state, not the cores",
            regs::FE_POWER.offset(),
            regs::FECS_CONTEXT_HOLD.offset(),
            regs::GPCCS_CONTEXT_HOLD.offset()
        ))?;
        self.power(regs::FE_POWER_ON)?;
        for [fecs, gpccs] in [
            [regs::FECS_CONTEXT_HELD, regs::GPCCS_CONTEXT_HELD],
            [regs::FECS_CONTEXT_FREE, regs::GPCCS_CONTEXT_FREE],
        ] {
            self.put(regs::FECS_CONTEXT_HOLD, fecs)?;
            self.put(regs::GPCCS_CONTEXT_HOLD, gpccs)?;
            self.going.pause(regs::CONTEXT_RESET_US);
            // Only told. NVIDIA's driver reads them, too, and judges nothing.
            self.tell(&[regs::FECS_CONTEXT_HOLD, regs::GPCCS_CONTEXT_HOLD])?;
        }
        self.power(regs::FE_POWER_AUTO)?;
        self.cores_run()?;
        self.pmu.settle(self.window, self.going)
    }

    /// Have FECS do this with the first context. **The bad bit goes first.** A
    /// method without an answer stays open, and none follows it.
    #[inline(never)]
    fn ask_fecs(&mut self, method: &'static FecsMethod) -> Result<u64, Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}, {:#08x} and {:#08x}: ask FECS to {}",
            regs::FECS_ANSWER.offset(),
            regs::FECS_ARGUMENT.offset(),
            regs::FECS_CALL.offset(),
            method.name
        ))?;
        self.again(|window| window.change(regs::FECS_ANSWER, method.bits, 0))?;
        // Or an old answer would be taken for the new one.
        self.becomes(regs::FECS_ANSWER, method.bits, 0)?;
        self.pmu.settle(self.window, self.going)?;
        let context = self.own.context.as_ref().ok_or(NO_MEMORY)?;
        self.own.open = Some(method);
        self.window.ask_fecs(context, method)?;
        let either = method.done | method.refused;
        let register = regs::FECS_ANSWER;
        let limit = regs::FECS_METHOD_MS;
        let done = |value| value & either != 0;
        let (took, late) = match self.until(register, limit, done) {
            Err(Failure::NeverThere(_, last, _)) => {
                let error = self.ask(regs::FECS_ERROR_SEEN)?;
                return Err(Failure::FecsSilent(method.name, last, error));
            }
            other => other?,
        };
        let value = self.read(register)?;
        self.own.open = None;
        let error = self.ask_patiently(regs::FECS_ERROR_SEEN)?;
        if value & method.refused != 0 || value & method.done == 0 {
            return Err(Failure::FecsRefused(method.name, value, error));
        }
        if late {
            return Err(Failure::Late(register, took, limit));
        }
        self.going.tell(format_args!(
            "FECS was asked to {}: done after {took} us, {}",
            method.name,
            Explained(register, value)
        ));
        self.engine_is_well()?;
        Ok(took)
    }

    /// The one bit of an instance block that may change once FECS has it.
    pub(super) fn tell_kind(&mut self, blocks: &[(&str, bool)]) {
        for (name, _) in blocks.iter().filter(|(_, is_set)| *is_set) {
            self.going.tell(format_args!(
                "NOTE: in the instance block of {name} the bit for the kind of its saved state is \
                 set. The chip did that"
            ));
        }
    }

    /// The last answer of FECS after a failure, for the log.
    pub(super) fn last_answer(&mut self, bits: u32, limit_ms: u64) -> Option<u32> {
        let start = self.going.board.now();
        loop {
            let late = self.going.since(start) >= limit_ms * 1000;
            let value = self.window.read_unjudged(regs::FECS_ANSWER).ok()?;
            let value = answered(regs::FECS_ANSWER, value).ok();
            if late || value.is_some_and(|value| value & bits != 0) {
                return value;
            }
            let _ = self.serve();
            let _ = self.going.board.boundary();
            self.going.pause(SERVE_US);
        }
    }

    pub(super) fn bind(&mut self) -> Result<(), Failure> {
        self.own.times[0] = self.ask_fecs(&BIND)?;
        self.until_idle(regs::GR_BUSY)
    }

    /// Whether the engine, FECS or the memory unit reports an error.
    pub(super) fn engine_is_well(&mut self) -> Result<(), Failure> {
        // A flag from before says that a write was refused.
        self.pmu.settle(self.window, self.going)?;
        // NVIDIA's driver looks at this word only when an event or a refused
        // method asks for it. By itself it is no error.
        let register = regs::FECS_ERROR_SEEN;
        if let Some(value) = self.ask_patiently(register)?.filter(|value| *value != 0) {
            self.going
                .tell(format_args!("NOTE: {}", Explained(register, value)));
        }
        for (register, errors) in [
            (regs::GR_INTERRUPTS, regs::GRAPHICS_ERRORS),
            (regs::FECS_INTERRUPTS, FECS_EVENT_ERRORS),
        ] {
            let value = self.read(register)?;
            if value & errors != 0 {
                return Err(Failure::Event(register, value));
            }
            if value != 0 {
                self.going
                    .tell(format_args!("NOTE: {}", Explained(register, value)));
            }
        }
        // Without an answer at the first look nobody knows what is new.
        if let Some(old) = self.own.old_faults {
            let bits = regs::FAULTS_CLEARABLE | regs::FAULT_BUFFER_ERRORS;
            let now = self.ask(regs::FAULT_STATE)?.unwrap_or(0);
            if now & !old & bits != 0 {
                return Err(Failure::Event(regs::FAULT_STATE, now));
            }
        }
        Ok(())
    }

    /// Everything between "bind" and the start values of the methods.
    #[inline(never)]
    pub(super) fn load_state(&mut self, parts: &Parts) -> Result<(), Failure> {
        let lists = self.lists()?;
        self.registers(&lists)?;

        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}, {:#08x} and {:#08x}: which errors of the SMs are reported",
            regs::SM_ERRORS_CLEAR.offset(),
            regs::WARP_ERRORS_SET.offset(),
            regs::SM_ERRORS_SET.offset()
        ))?;
        self.put(regs::SM_ERRORS_CLEAR, u32::MAX)?;
        // Read here and not before the list, which may have changed them.
        for (from, more, to) in [
            (
                regs::WARP_ERRORS_ON,
                regs::WARP_ERRORS_MORE,
                regs::WARP_ERRORS_SET,
            ),
            (
                regs::SM_ERRORS_ON,
                regs::SM_ERRORS_MORE,
                regs::SM_ERRORS_SET,
            ),
        ] {
            let value = self.need(from)? | more;
            self.put(to, value)?;
            self.going.tell(format_args!(
                "{} at {:#08x}: now {value:#x}",
                to.name(),
                to.offset()
            ));
        }
        self.change(regs::GR_DEBUG_2_SET, regs::LIMIT_UNIT, 0)?;
        self.until_idle(regs::GR_BUSY)?;

        self.going.next(format_args!(
            "write {:#08x} and {:#08x}: no limits. Then 34 settings of the engine's buffers",
            regs::GO_IDLE_LIMIT.offset(),
            regs::GO_IDLE_LIMIT_COMPUTE.offset()
        ))?;
        self.own.unfinished = Unfinished::Limits;
        self.put(regs::GO_IDLE_LIMIT, 0)?;
        self.put(regs::GO_IDLE_LIMIT_COMPUTE, 0)?;
        let context = self.own.context.as_ref().ok_or(NO_MEMORY)?;
        self.window.write_buffers(context)?;
        self.pmu.settle(self.window, self.going)?;
        for (register, bits) in [
            (regs::PE_VAF_SET, regs::PE_VAF_MORE),
            (regs::PES_VSC_SET, regs::PES_VSC_MORE),
            (regs::PD_SET, regs::PD_MORE),
        ] {
            self.change(register, 0, bits)?;
        }
        // Once more: the first list has overwritten some of it.
        self.write_parts(parts)?;
        self.until_idle(regs::GR_BUSY)?;
        self.own.unfinished = Unfinished::AutoIdle;
        self.change(regs::GR_DEBUG_2_SET, regs::AUTO_IDLE, 0)?;
        self.own.unfinished = Unfinished::Bundles;
        self.put(regs::BUNDLE_CONFIG, regs::BUNDLES_DIRECT)?;

        self.bundles(&lists)?;
        self.each_bundles(&lists)?;
        self.long_bundles(&lists)?;

        self.going.next(format_args!(
            "write {:#08x}, {:#08x}, {:#08x} and {:#08x}: back to the usual settings",
            regs::BUNDLE_CONFIG.offset(),
            regs::GR_DEBUG_2_SET.offset(),
            regs::GO_IDLE_LIMIT.offset(),
            regs::GO_IDLE_LIMIT_COMPUTE.offset()
        ))?;
        self.put(regs::BUNDLE_CONFIG, 0)?;
        self.until_idle(regs::GR_BUSY)?;
        self.own.unfinished = Unfinished::AutoIdle;
        self.change(regs::GR_DEBUG_2_SET, 0, regs::AUTO_IDLE)?;
        self.own.unfinished = Unfinished::Limits;
        self.put(regs::GO_IDLE_LIMIT, regs::IDLE_LIMIT)?;
        self.put(regs::GO_IDLE_LIMIT_COMPUTE, regs::IDLE_LIMIT_COMPUTE)?;
        self.own.unfinished = Unfinished::None;
        Ok(())
    }

    /// Write one list: `write` does one entry with its waits. Returns the
    /// microseconds.
    fn list(
        &mut self,
        (region, count): (u32, usize),
        mut write: impl FnMut(&mut Self, usize) -> Result<Option<()>, Failure>,
    ) -> Result<u64, Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write list {region} of the netlist, {count} entries"
        ))?;
        self.own.served_at = self.going.board.now();
        let start = self.going.board.now();
        for entry in 0..count {
            self.own.entry = Some((region, entry));
            self.serve_if_due()?;
            match write(self, entry) {
                Ok(Some(())) => {}
                Ok(None) => return Err(Failure::BadEntry(region, entry)),
                Err(Failure::NeverThere(_, last, _)) => {
                    return Err(Failure::ListHung(region, entry, last));
                }
                Err(why) => return Err(why),
            }
        }
        let took = self.going.since(start);
        // Whether one of the writes was refused.
        self.pmu.settle(self.window, self.going)?;
        self.own.entry = None;
        self.going
            .tell(format_args!("list {region} is written after {took} us"));
        Ok(took)
    }

    fn registers(&mut self, lists: &ContextLists<'_>) -> Result<(), Failure> {
        let list = &lists.registers;
        self.own.times[1] = self.list((Registers::REGION, list.count()), |step, entry| {
            let Some(entry) = list.get(entry) else {
                return Ok(None);
            };
            step.window.write_register(&entry).map(Some)
        })?;
        Ok(())
    }

    /// After every bundle wait until the engine has taken it, and after "go
    /// idle" also until it is idle.
    fn bundles(&mut self, lists: &ContextLists<'_>) -> Result<(), Failure> {
        let (list, mut last) = (&lists.bundles, None);
        self.own.times[2] = self.list((Bundles::REGION, list.count()), |step, entry| {
            let Some(entry) = list.get(entry) else {
                return Ok(None);
            };
            step.window.write_bundle(&entry, 0, &mut last)?;
            if entry.is_go_idle() {
                step.until_idle(regs::GR_BUSY)?;
            }
            step.until_idle(regs::GR_BUNDLE_BUSY).map(Some)
        })?;
        Ok(())
    }

    /// Each of these once for every subcontext.
    fn each_bundles(&mut self, lists: &ContextLists<'_>) -> Result<(), Failure> {
        let (list, mut last) = (&lists.each_bundles, None);
        self.own.times[3] = self.list((EachBundles::REGION, list.count()), |step, entry| {
            let Some(entry) = list.get(entry) else {
                return Ok(None);
            };
            if entry.is_go_idle() {
                step.window.write_bundle(&entry, 0, &mut last)?;
                return step.until_idle(regs::GR_BUSY).map(Some);
            }
            for subcontext in 0..regs::SUBCONTEXTS {
                step.serve_if_due()?;
                step.window.write_bundle(&entry, subcontext, &mut last)?;
                step.until_idle(regs::GR_BUNDLE_BUSY)?;
            }
            Ok(Some(()))
        })?;
        Ok(())
    }

    fn long_bundles(&mut self, lists: &ContextLists<'_>) -> Result<(), Failure> {
        let (list, mut last) = (&lists.long_bundles, None);
        self.own.times[4] = self.list((LongBundles::REGION, list.count()), |step, entry| {
            let Some(entry) = list.get(entry) else {
                return Ok(None);
            };
            step.window.write_long_bundle(&entry, &mut last)?;
            step.until_idle(if entry.is_go_idle() {
                regs::GR_BUSY
            } else {
                regs::GR_BUNDLE_BUSY
            })
            .map(Some)
        })?;
        Ok(())
    }

    /// The start values of the methods, and whether all of this went well.
    #[inline(never)]
    pub(super) fn load_methods(&mut self) -> Result<(), Failure> {
        let lists = self.lists()?;
        let (list, mut last) = (&lists.methods, None);
        self.own.times[5] = self.list((Methods::REGION, list.count()), |step, entry| {
            let Some(entry) = list.get(entry) else {
                return Ok(None);
            };
            step.window.write_method(&entry, &mut last).map(Some)
        })?;
        self.until_idle(regs::GR_BUSY)?;
        self.engine_is_well()?;
        self.tell(&[regs::GR_EXCEPTIONS])
    }

    /// Have FECS write the engine's state to the first image, and give the
    /// channel its copy.
    #[inline(never)]
    pub(super) fn save(&mut self) -> Result<(), Failure> {
        self.serve()?;
        let context = self.own.context.as_mut().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        let before = context
            .prepare_save(|piece| board.clean_and_invalidate(piece))
            .map_err(Failure::ContextMemory)?;
        self.going.tell(format_args!(
            "the first image before it is saved: {} words of its head are other ones than we \
             wrote",
            before.changed
        ));
        if before.marks > 0 {
            self.going.tell(format_args!(
                "NOTE: {} of FECS's five marks are there already, so they will prove less",
                before.marks
            ));
        }
        self.flush(regs::MEMORY_FLUSH)?;
        self.own.times[6] = self.ask_fecs(&SAVE)?;
        self.bring_out_patiently()?;
        self.serve()?;

        let context = self.own.context.take().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        let saved = context
            .saved(|piece| board.clean_and_invalidate(piece))
            .map_err(Failure::ContextMemory)?;
        self.going.tell(format_args!(
            "FECS has saved the first image: all five marks are there"
        ));
        if let Some(at) = saved.beyond {
            self.going.tell(format_args!(
                "NOTE: FECS has written behind the size that it gave, first at byte {at:#x}"
            ));
        }
        self.serve()?;
        self.put(regs::FECS_NO_CONTEXT, 0)?;
        self.notice(regs::FECS_NO_CONTEXT, u32::MAX, 0)?;

        let before = self.roots_before();
        let inside = inside(self.going.board)?;
        let outside = Outside {
            inside,
            before: &before,
            work: work(&self.own.vector),
        };
        let board = &mut *self.going.board;
        let mut memory = saved
            .copy(outside, |piece| board.clean_and_invalidate(piece))
            .map_err(Failure::ContextMemory)?;
        if let Some(vector) = &mut self.own.vector {
            vector
                .check(&mut memory, |piece| board.clean_and_invalidate(piece))
                .map_err(|why| Failure::Launch(0, why))?;
        }
        let [first, _] = memory.kinds_set();
        self.memory = Some(memory);
        self.serve()?;
        self.tell_kind(&[("the first context", first)]);
        self.going.tell(format_args!(
            "the channel has its copy of the image. All checked in memory"
        ));
        self.pmu.settle(self.window, self.going)
    }

    /// The channel's tables, its runlist, and the error words as they are now.
    #[inline(never)]
    pub(super) fn prepare_channel(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.going.next(format_args!(
            "write {:#08x}: memory flush. Then {:#08x} and {:#08x}: forget old page tables",
            regs::MEMORY_FLUSH.offset(),
            regs::TABLES_ROOT.offset(),
            regs::TABLES_FORGET.offset()
        ))?;
        self.flush(regs::MEMORY_FLUSH)?;
        let memory = self.memory.take().ok_or(NO_MEMORY)?;
        let result = self.forget(|window| window.forget_graphics_tables(&memory));
        self.memory = Some(memory);
        result?;
        self.prepare_runlist()?;
        for (number, (register, _)) in error_words().into_iter().enumerate() {
            let value = self.ask(register)?;
            if let Some(value) = value.filter(|value| *value != 0) {
                self.going
                    .tell(format_args!("before: {}", Explained(register, value)));
            }
            self.own.errors.first[number] = value;
        }
        Ok(())
    }

    /// Whether an error word has a bit that it had not before the channel.
    pub(super) fn new_error_words(&mut self) -> Result<(), Failure> {
        self.tell_sm_words()?;
        for (number, (register, harmless)) in error_words().into_iter().enumerate() {
            let Some(first) = self.own.errors.first[number] else {
                continue;
            };
            match self.ask(register)? {
                Some(now) if now & !first & !harmless != 0 => {
                    return Err(Failure::Event(register, now));
                }
                Some(_) => {}
                None => self.own.errors.first[number] = None,
            }
        }
        Ok(())
    }

    /// In this step the SMs do nothing, so their words are only told, and only
    /// if there is one.
    fn tell_sm_words(&mut self) -> Result<(), Failure> {
        self.pmu.settle(self.window, self.going)?;
        for word in SM_WORDS {
            for register in (0..regs::TPC_COUNT).filter_map(|tpc| word.row(tpc)) {
                if let Some(value) = self.ask(register)?.filter(|value| *value != 0) {
                    self.going
                        .tell(format_args!("NOTE: {}", Explained(register, value)));
                }
            }
        }
        Ok(())
    }
}
