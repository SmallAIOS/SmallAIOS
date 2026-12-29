// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The only way to the GPU's registers.
//!
//! [`Powered`] exists only after the power controller granted power and the
//! system clock. [`Window::identify`] takes it, reads the identity, and gives
//! a [`Window`] only for the chip this driver knows. A [`Window`] accesses
//! only the registers on the list it was made with, and puts a line on serial
//! before every access: if the chip stops, the last line names the register.
//!
//! From step 3 on there are too many accesses for that. The `quietly` ones
//! print nothing: before a group of them the step calls [`Going::next`], with
//! a line that names the whole group.

use core::fmt;

use super::acr_files::LoaderPart;
use super::acr_walk::Walked;
use super::channel_run::ChannelMemory;
use super::channel_walk::CheckedChannel;
use super::context_lists as lists;
use super::context_walk::{self, CheckedContext};
use super::devices::{CopyEngine, Engine, Host};
use super::floorsweep::PartWrite;
use super::netlist::RegisterList;
use super::pmu_walk::WalkedPmu;
use super::region::{OneChannel, OnePmuStart, OneStart, Piece};
use super::regs::{self, Register, Unit, Use};
use super::steps::{Board, Failure, Going};

/// The 32-bit registers, by offset. Touching them without power and clock
/// stops the whole chip.
pub trait Registers {
    fn read(&mut self, offset: u32) -> u32;
    fn write(&mut self, offset: u32, value: u32);
}

/// Proof that power and the system clock were granted in this boot.
pub struct Powered(());

impl Powered {
    /// Only for `steps::power_up`, after both were granted.
    pub(super) const fn granted() -> Self {
        Self(())
    }
}

/// The registers of an identified, powered GPU.
pub struct Window<R> {
    registers: R,
    list: &'static [Register],
    /// Whether it writes register lists, too.
    lists: bool,
    /// Whether it writes what belongs to the first context: checked lists and
    /// the engine's own settings.
    contexts: bool,
    /// Of the units with several of a kind, those that may be touched.
    ours: [Option<Part>; PARTS],
}

/// A setting of the hub's that the GPCs must have, too.
#[derive(Debug)]
pub(super) struct Mirrored {
    from: Register,
    to: Register,
    mask: u32,
}

/// The two that are read right before. The GPCs' other three are from step 3:
/// see [`MemoryUnit`].
pub(super) const MIRRORED: [Mirrored; 2] = [
    Mirrored {
        from: regs::MMU_STATE,
        to: regs::GPCS_MMU,
        mask: regs::GPCS_MMU_MASK,
    },
    Mirrored {
        from: regs::MMU_DEBUG,
        to: regs::GPCS_MMU_DEBUG,
        mask: u32::MAX,
    },
];

/// What a register was given for a page of our region. Only
/// [`Window::give_page`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GivenPage(u32);

impl GivenPage {
    pub const fn value(self) -> u32 {
        self.0
    }
}

/// What step 3 knows of the hub's memory unit, for the GPCs' copies in step 7.
#[derive(Debug, Clone, Copy)]
pub(super) struct MemoryUnit {
    /// The debug pages, for writes and for reads. They are addresses in memory
    /// that no page table guards, so the GPCs get these and never what the
    /// hub's registers happen to say later.
    pub debug_pages: [GivenPage; 2],
    /// The whole word with the count of cache slices, if it answered.
    pub slices: Option<u32>,
}

/// A method of FECS that gets a context, and the bits of its answer.
#[derive(Debug)]
pub(super) struct FecsMethod {
    number: u32,
    pub name: &'static str,
    pub bits: u32,
    pub done: u32,
    pub refused: u32,
}

pub(super) const BIND: FecsMethod = FecsMethod {
    number: regs::METHOD_BIND,
    name: "bind the first context",
    bits: regs::BIND_BITS,
    done: regs::BIND_DONE,
    refused: regs::BIND_REFUSED,
};

pub(super) const SAVE: FecsMethod = FecsMethod {
    number: regs::METHOD_SAVE,
    name: "save the first context",
    bits: regs::SAVE_BITS,
    done: regs::SAVE_DONE,
    refused: regs::SAVE_REFUSED,
};

/// Step 6: two runlists, two PBDMAs, a channel and a copy engine.
const PARTS: usize = 6;

/// The registers of one of several units of a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    pub unit: Unit,
    /// The first of them, and their bytes.
    pub start: u32,
    pub bytes: u32,
    pub write: bool,
}

impl Part {
    fn covers(&self, register: &Register) -> bool {
        let inside = register.offset().checked_sub(self.start);
        self.unit == register.unit() && inside.is_some_and(|at| at < self.bytes)
    }
}

/// Proof that a channel's runlist was submitted: only then may the doorbell
/// ring for it.
#[derive(Debug)]
pub(super) struct Submitted {
    /// What the doorbell gets.
    token: u32,
}

/// All ones and the GPU's error answers are not values.
pub(super) fn answered(register: Register, value: u32) -> Result<u32, Failure> {
    if value == u32::MAX || matches!(value >> 16, regs::NO_REGISTER | regs::NO_ANSWER) {
        return Err(Failure::NoAnswer(register, value));
    }
    Ok(value)
}

/// How a long wait went.
#[derive(Debug, Default)]
pub(super) struct Waited {
    /// The last one that was no error answer.
    pub value: Option<u32>,
    /// Microseconds.
    took: u64,
    /// The limit had passed, or the wait was ended.
    late: bool,
    /// How many error answers came, the first and the last.
    pub errors: u32,
    first: u32,
    last: u32,
    /// Why it was ended.
    pub stopped: Option<Failure>,
}

impl Waited {
    fn take(&mut self, register: Register, value: u32) {
        match answered(register, value) {
            Ok(value) => self.value = Some(value),
            Err(_) => {
                if self.errors == 0 {
                    self.first = value;
                }
                self.last = value;
                self.errors += 1;
            }
        }
    }
}

impl fmt::Display for Waited {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.value {
            Some(value) => write!(f, "{value:#x}")?,
            None => f.write_str("nothing")?,
        }
        write!(f, " after {} us", self.took)?;
        if self.late {
            f.write_str(", LATE: read once more after the end of the wait")?;
        }
        if self.errors > 0 {
            write!(
                f,
                ", {} error answers, first {:#010x}, last {:#010x}",
                self.errors, self.first, self.last
            )?;
        }
        Ok(())
    }
}

/// How a register takes the address of a page. `None` if it takes none, or
/// not one so high.
fn page_value(form: Use, address: u64) -> Option<u32> {
    let value = match form {
        Use::FlushPage => address >> regs::FLUSH_PAGE_SHIFT,
        Use::DebugPage => {
            address >> regs::DEBUG_PAGE_SHIFT << regs::DEBUG_PAGE_FIELD
                | u64::from(regs::DEBUG_PAGE_IN_MEMORY)
        }
        Use::TablesRoot => {
            address >> regs::DEBUG_PAGE_SHIFT << regs::DEBUG_PAGE_FIELD
                | u64::from(regs::TABLES_ROOT_IN_MEMORY)
        }
        _ => return None,
    };
    u32::try_from(value).ok()
}

impl<R: Registers> Window<R> {
    /// Read the identity, the first register access of all.
    pub(super) fn identify<B: Board<Registers = R>>(
        _: Powered,
        registers: R,
        list: &'static [Register],
        going: &mut Going<'_, B>,
    ) -> Result<(Self, u32), Failure> {
        let mut window = Self {
            registers,
            list,
            lists: false,
            contexts: false,
            ours: [None; PARTS],
        };
        let value = window.read(regs::IDENTITY, going)?;
        if value >> regs::CHIP_SHIFT & regs::CHIP_MASK != regs::CHIP_GA10B {
            return Err(Failure::WrongChip(value));
        }
        Ok((window, value))
    }

    fn with_list(self, list: &'static [Register], lists: bool) -> Self {
        Self {
            registers: self.registers,
            list,
            lists,
            contexts: false,
            ours: [None; PARTS],
        }
    }

    /// The same window with what step 3 may touch, and nothing of step 2's.
    pub(super) fn for_step_3(self) -> Self {
        self.with_list(regs::STEP_3, true)
    }

    /// The same with what step 4 may touch.
    pub(super) fn for_step_4(self) -> Self {
        self.with_list(regs::STEP_4, false)
    }

    /// The same with what step 5 may touch.
    pub(super) fn for_step_5(self) -> Self {
        self.with_list(regs::STEP_5, false)
    }

    /// The same with what step 6 may touch: at first nothing of any runlist,
    /// PBDMA, channel table or copy engine.
    pub(super) fn for_step_6(self) -> Self {
        self.with_list(regs::STEP_6, false)
    }

    /// The same with what step 7 may touch: at first nothing of any runlist,
    /// PBDMA or channel table.
    pub(super) fn for_step_7(self) -> Self {
        Self {
            contexts: true,
            ..self.with_list(regs::STEP_7, false)
        }
    }

    /// The same with what the probe after step 6 may touch: at first nothing of
    /// any runlist, PBDMA or channel table.
    pub(super) fn for_probe(self) -> Self {
        self.with_list(regs::PROBE, false)
    }

    /// From now on also these registers of one unit, and never for a write.
    pub(super) fn may_only_read(&mut self, part: Part) {
        self.may_use(Part {
            write: false,
            ..part
        });
    }

    fn may_use(&mut self, part: Part) {
        if let Some(free) = self.ours.iter_mut().find(|part| part.is_none()) {
            *free = Some(part);
        }
    }

    /// From now on also the runlist of this engine.
    pub(super) fn may_use_runlist(&mut self, engine: &Engine) {
        self.may_use(engine.runlist_part());
    }

    /// And channel 1 and the PBDMA of this runlist. The other PBDMA, if there
    /// is one, only to read.
    pub(super) fn may_use_host(&mut self, host: &Host) {
        host.parts()
            .into_iter()
            .flatten()
            .for_each(|part| self.may_use(part));
    }

    /// And the engine itself, after its reset.
    pub(super) fn may_use_engine(&mut self, engine: &CopyEngine) {
        self.may_use(engine.part());
    }

    /// Whether the register is of a unit that there is only one of, or that is
    /// ours.
    fn is_ours(&self, register: &Register, write: bool) -> bool {
        let several = matches!(
            register.unit(),
            Unit::Runlist | Unit::Pbdma | Unit::Channels | Unit::CopyEngine
        );
        let mut ours = self.ours.iter().flatten();
        !several || ours.any(|part| part.covers(register) && (part.write || !write))
    }

    fn look_up(&self, register: Register, permitted: bool, write: bool) -> Result<(), Failure> {
        let listed = self.list.iter().any(|known| known.covers(&register));
        if !permitted || !listed || !self.is_ours(&register, write) {
            return Err(Failure::NotListed(register));
        }
        Ok(())
    }

    /// Everything that must hold before an access, and the line about it.
    fn prepare<B: Board<Registers = R>>(
        &self,
        register: Register,
        (permitted, write): (bool, bool),
        what: &str,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        self.look_up(register, permitted, write)?;
        // May print a heartbeat, so it comes before our line.
        going.check()?;
        going.board.announce(format_args!(
            "{what} {:#08x}, {}: {}",
            register.offset(),
            register.unit().name(),
            register.name()
        ));
        Ok(())
    }

    pub(super) fn read<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        self.prepare(register, (register.may_read(), false), "read", going)?;
        answered(register, self.registers.read(register.offset()))
    }

    pub(super) fn write<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        value: u32,
        going: &mut Going<'_, B>,
    ) -> Result<(), Failure> {
        self.prepare(register, (register.may_write(value), true), "write", going)?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// Read a register until it is zero, at most `rounds` times with
    /// `microseconds` after each. Returns the last value. Nothing else runs
    /// meanwhile, so the whole wait must stay below 100 ms.
    pub(super) fn wait_for_zero<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        self.prepare(
            register,
            (register.may_read(), false),
            "wait for 0 in",
            going,
        )?;
        self.poll(register, u32::MAX, 0, rounds, microseconds, going)
    }

    /// Read a register until the bits of `mask` are `wanted`, at most `rounds`
    /// times with `microseconds` after each. Returns the last value.
    fn poll<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        mask: u32,
        wanted: u32,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        let mut last = 0;
        for _ in 0..rounds {
            last = self.read_quietly(register)?;
            if last & mask == wanted {
                break;
            }
            going.pause(microseconds);
        }
        Ok(last)
    }

    /// The same, and never getting there is a failure. Returns the last value.
    pub(super) fn wait_quietly<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        (mask, wanted): (u32, u32),
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        let last = self.poll(register, mask, wanted, rounds, microseconds, going)?;
        if last & mask != wanted {
            return Err(Failure::Timeout {
                register,
                mask,
                wanted,
                last,
            });
        }
        Ok(last)
    }

    /// Read a register until it answers at all. Returns its value.
    pub(super) fn wait_for_answer<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        rounds: u32,
        microseconds: u64,
        going: &mut Going<'_, B>,
    ) -> Result<u32, Failure> {
        for _ in 1..rounds {
            if let Ok(value) = answered(register, self.read_unjudged(register)?) {
                return Ok(value);
            }
            going.pause(microseconds);
        }
        self.read_quietly(register)
    }

    /// Wait for something that a core in the GPU does. While such a core is
    /// locked or busy, a read may give an error answer: that means "not yet",
    /// and **no bit of it is ever looked at**, or many of them would read as a
    /// success. Looks at the temperature on the way. After the end there is one
    /// more look, so that what came at the last moment is not lost.
    pub(super) fn wait_patiently<B: Board<Registers = R>>(
        &mut self,
        register: Register,
        done: impl Fn(u32) -> bool,
        limit_ms: u64,
        going: &mut Going<'_, B>,
    ) -> Result<Waited, Failure> {
        let mut waited = Waited::default();
        let start = going.board.now();
        while going.since(start) < limit_ms * 1000 && waited.stopped.is_none() {
            // At most 50 ms at a time.
            for _ in 0..regs::CLEARING_ROUNDS {
                waited.take(register, self.read_unjudged(register)?);
                if waited.value.is_some_and(&done) {
                    waited.took = going.since(start);
                    return Ok(waited);
                }
                going.pause(regs::ROUND_US);
            }
            waited.stopped = going.check().err();
        }
        waited.late = true;
        waited.take(register, self.read_unjudged(register)?);
        waited.took = going.since(start);
        Ok(waited)
    }

    pub(super) fn read_quietly(&mut self, register: Register) -> Result<u32, Failure> {
        answered(register, self.read_unjudged(register)?)
    }

    /// For a register whose value means nothing, or may look like an error.
    pub(super) fn read_unjudged(&mut self, register: Register) -> Result<u32, Failure> {
        self.look_up(register, register.may_read(), false)?;
        Ok(self.registers.read(register.offset()))
    }

    pub(super) fn write_quietly(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        self.look_up(register, register.may_write(value), true)?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// Give the GPU a page of its memory, and see that it took the right
    /// address. Returns what was written. There is no other way to write an
    /// address, so the GPU gets none that is not in its region.
    pub(super) fn give_page(
        &mut self,
        register: Register,
        page: &Piece,
    ) -> Result<GivenPage, Failure> {
        // The region lies far too low for this to fail.
        let value = page_value(register.allowed(), page.address())
            .filter(|_| !page.is_read_only())
            .ok_or(Failure::NotListed(register))?;
        self.look_up(register, true, true)?;
        self.registers.write(register.offset(), value);
        self.must_read(register, u32::MAX, value)?;
        Ok(GivenPage(value))
    }

    /// A write in a form of its own, for the methods below.
    fn write_as(&mut self, form: Use, register: Register, value: u32) -> Result<(), Failure> {
        self.look_up(register, register.allowed() == form, true)?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// Tell ACR where its descriptor is. Only a checked image has one, so ACR
    /// gets no other address.
    pub(super) fn hand_over(&mut self, image: &Walked) -> Result<(), Failure> {
        let mailboxes = [regs::GSP_MAILBOX_0, regs::GSP_MAILBOX_1];
        self.tell(mailboxes, image.descriptor())
    }

    /// Tell the PMU's program where its memory is. Only checked memory has
    /// this address.
    pub(super) fn tell_pmu(&mut self, memory: &WalkedPmu) -> Result<(), Failure> {
        let mailboxes = [regs::PMU_MAILBOX_0, regs::PMU_MAILBOX_1];
        self.tell(mailboxes, memory.told())
    }

    fn tell(&mut self, [first, second]: [Register; 2], address: u64) -> Result<(), Failure> {
        let [low, high] = [address as u32, (address >> 32) as u32];
        self.write_as(Use::LoaderLow, first, low)?;
        self.write_as(Use::LoaderHigh, second, high)?;
        self.must_read(first, u32::MAX, low)?;
        self.must_read(second, u32::MAX, high)
    }

    /// Make the GPU forget what it may have kept of these page tables.
    pub(super) fn forget_tables(&mut self, memory: &WalkedPmu) -> Result<(), Failure> {
        self.forget(memory.root())
    }

    /// The same for the two sets of page tables of a channel: its own, and
    /// those of BAR2.
    pub(super) fn forget_channel_tables(
        &mut self,
        memory: &CheckedChannel,
        of_bar2: bool,
    ) -> Result<(), Failure> {
        let [own, bar2] = memory.roots();
        self.forget(if of_bar2 { bar2 } else { own })
    }

    /// The same for the tables of the first context, before FECS gets it.
    pub(super) fn forget_context_tables(
        &mut self,
        context: &CheckedContext,
    ) -> Result<(), Failure> {
        let [first, _] = context.roots();
        self.forget(first)
    }

    /// The same for the tables of the graphics channel, before its submit.
    pub(super) fn forget_graphics_tables(
        &mut self,
        memory: &context_walk::CheckedChannel,
    ) -> Result<(), Failure> {
        self.forget(memory.root())
    }

    fn forget(&mut self, root: u64) -> Result<(), Failure> {
        // The region lies far too low for this to fail.
        let root =
            page_value(Use::TablesRoot, root).ok_or(Failure::NotListed(regs::TABLES_ROOT))?;
        self.write_as(Use::TablesRoot, regs::TABLES_ROOT, root)?;
        self.write_quietly(regs::TABLES_FORGET, regs::TABLES_FORGET_ALL)
    }

    /// Write a checked file into a memory of the GSP: `place` says where with
    /// the bits of `how`, `port` takes the words.
    pub(super) fn load(
        &mut self,
        [place, port]: [Register; 2],
        how: u32,
        start: u32,
        file: &LoaderPart<'_>,
    ) -> Result<(), Failure> {
        self.write_as(Use::LoadPlace, place, how | start)?;
        for word in file.words() {
            self.write_as(Use::LoadPort, port, word)?;
        }
        Ok(())
    }

    /// Start NVIDIA's signed loader on the GSP. There is one [`OneStart`] in a
    /// boot, and this takes it.
    pub(super) fn start(&mut self, _: OneStart, _: &Walked) -> Result<(), Failure> {
        self.write_as(Use::Start, regs::GSP_CPU, regs::CORE_START)
    }

    /// Start NVIDIA's signed program on the PMU, once in a boot.
    pub(super) fn start_pmu(&mut self, _: OnePmuStart, _: &WalkedPmu) -> Result<(), Failure> {
        self.write_as(Use::Start, regs::PMU_START, regs::CORE_START)
    }

    /// Take engines out of reset or put them there: those of `mask`, and no
    /// other. Returns what [`regs::ENGINES_SWITCH`] must read then. Nothing is
    /// written if the graphics engine is not out of reset, or is in the mask.
    pub(super) fn switch_engines(&mut self, mask: u32, on: bool) -> Result<u32, Failure> {
        let register = regs::ENGINES_SWITCH;
        let graphics = 1 << regs::GRAPHICS_RESET;
        let before = self.read_quietly(register)?;
        if before & graphics == 0 || mask & graphics != 0 {
            return Err(Failure::GraphicsOff(before));
        }
        let value = if on { before | mask } else { before & !mask };
        self.write_as(Use::EnginesOn, register, value)?;
        Ok(value)
    }

    /// Tell the GPU where BAR2's instance block is. BAR2 shows the engine the
    /// method buffer, and nothing else.
    /// Returns the value.
    pub(super) fn bind_bar2(&mut self, memory: &CheckedChannel) -> Result<u32, Failure> {
        // The region lies far too low for this to be cut.
        let block = (memory.bar2_block() >> regs::PAGE_SHIFT) as u32;
        let value = block | regs::BAR2_FORM;
        self.write_as(Use::Bar2, regs::BAR2_BLOCK, value)?;
        Ok(value)
    }

    /// Tell the GPU where our runlist is. It does nothing with it before the
    /// submit.
    pub(super) fn name_runlist(
        &mut self,
        host: &Host,
        memory: &impl ChannelMemory,
    ) -> Result<(), Failure> {
        let list = memory.runlist();
        let low = host.runlist(regs::RUNLIST_LOW);
        let high = host.runlist(regs::RUNLIST_HIGH);
        let values = [list as u32 | regs::RUNLIST_IN_MEMORY, (list >> 32) as u32];
        self.write_as(Use::RunlistLow, low, values[0])?;
        self.write_as(Use::RunlistHigh, high, values[1])?;
        self.must_read(low, u32::MAX, values[0])?;
        self.must_read(high, u32::MAX, values[1])
    }

    /// Give the GPU this runlist, with the one channel. There is one
    /// [`OneChannel`] in a boot, and this takes it. After an error the GPU got
    /// nothing.
    pub(super) fn submit(&mut self, _: OneChannel, host: &Host) -> Result<Submitted, Failure> {
        let submit = host.runlist(regs::RUNLIST_SUBMIT);
        self.write_as(Use::Submit, submit, regs::RUNLIST_ENTRIES)?;
        Ok(Submitted {
            token: host.doorbell() << regs::DOORBELL_SHIFT | regs::CHANNEL_NUMBER,
        })
    }

    /// Give it an empty one.
    pub(super) fn submit_nothing(&mut self, host: &Host) -> Result<(), Failure> {
        self.write_as(Use::Submit, host.runlist(regs::RUNLIST_SUBMIT), 0)
    }

    /// Tell the GPU that there are new commands for the channel.
    pub(super) fn ring(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.write_as(Use::Doorbell, regs::DOORBELL, submitted.token)
    }

    /// Clear some bits of a register, set others, and leave the rest. Returns
    /// what it read and what it was given. Without an answer nothing is written,
    /// so this may be tried again.
    pub(super) fn change(
        &mut self,
        register: Register,
        clear: u32,
        set: u32,
    ) -> Result<(u32, u32), Failure> {
        let allowed = matches!(register.allowed(), Use::Change(bits) if (clear | set) & !bits == 0);
        self.look_up(register, allowed, true)?;
        let old = self.read_quietly(register)?;
        let new = old & !clear | set;
        self.registers.write(register.offset(), new);
        Ok((old, new))
    }

    /// Give the GPCs their copy of one of the hub's settings. Returns the
    /// register and what it was given. Without an answer nothing is written.
    pub(super) fn mirror(&mut self, which: &Mirrored) -> Result<(Register, u32), Failure> {
        let value = self.read_quietly(which.from)? & which.mask;
        self.write_as(Use::Mirror, which.to, value)?;
        Ok((which.to, value))
    }

    /// Give the GPCs the hub's debug pages, for writes and for reads.
    pub(super) fn mirror_page(&mut self, to: Register, page: GivenPage) -> Result<(), Failure> {
        self.write_as(Use::Mirror, to, page.value())
    }

    /// And its count of cache slices.
    pub(super) fn mirror_slices(&mut self, slices: u32) -> Result<(), Failure> {
        self.write_as(Use::Mirror, regs::GPCS_SLICES, slices)
    }

    /// Ask FECS to bind the first context, or to save it: only one that was
    /// checked has such an address. The old answer must be cleared before.
    pub(super) fn ask_fecs(
        &mut self,
        context: &CheckedContext,
        method: &FecsMethod,
    ) -> Result<(), Failure> {
        // The region lies far too low for this to be cut.
        let block = (context.block() >> regs::PAGE_SHIFT) as u32;
        self.write_as(
            Use::Context,
            regs::FECS_ARGUMENT,
            block | regs::CONTEXT_FORM,
        )?;
        self.write_as(Use::Context, regs::FECS_CALL, method.number)
    }

    /// For a register of a table that was checked as a whole, and that is on no
    /// list of ours.
    fn write_checked(&mut self, address: u32, value: u32) -> Result<(), Failure> {
        if !self.contexts {
            return Err(Failure::NotListed(regs::BUNDLE_ADDRESS));
        }
        self.registers.write(address, value);
        Ok(())
    }

    /// One of the settings that say which units there are.
    pub(super) fn write_part(&mut self, step: &PartWrite) -> Result<(), Failure> {
        let (register, value) = step.get();
        self.write_checked(register, value)
    }

    /// All settings that say where the engine's buffers are. The patches in the
    /// checked context say the same.
    pub(super) fn write_buffers(&mut self, context: &CheckedContext) -> Result<(), Failure> {
        context
            .pairs()
            .try_for_each(|(register, value)| self.write_checked(register, value))
    }

    /// One start value of a register.
    pub(super) fn write_register(&mut self, entry: &lists::Register) -> Result<(), Failure> {
        self.write_checked(entry.address(), entry.value())
    }

    /// One bundle. The value goes first, and only if it is another one than the
    /// `last`.
    pub(super) fn write_bundle(
        &mut self,
        entry: &lists::Bundle,
        subcontext: u32,
        last: &mut Option<u32>,
    ) -> Result<(), Failure> {
        let value = entry.value();
        if last.replace(value) != Some(value) {
            self.write_as(Use::ListPort, regs::BUNDLE_VALUE, value)?;
        }
        let address = entry.address() | subcontext << regs::SUBCONTEXT_SHIFT;
        self.write_as(Use::ListPort, regs::BUNDLE_ADDRESS, address)
    }

    /// The same with a value of 64 bits: both halves if one is another.
    pub(super) fn write_long_bundle(
        &mut self,
        entry: &lists::LongBundle,
        last: &mut Option<[u32; 2]>,
    ) -> Result<(), Failure> {
        let value = entry.halves();
        if last.replace(value) != Some(value) {
            self.write_as(Use::ListPort, regs::BUNDLE_VALUE, value[0])?;
            self.write_as(Use::ListPort, regs::BUNDLE_VALUE_HIGH, value[1])?;
        }
        self.write_as(Use::ListPort, regs::BUNDLE_ADDRESS, entry.address())
    }

    /// One start value of a method.
    pub(super) fn write_method(
        &mut self,
        entry: &lists::Method,
        last: &mut Option<u32>,
    ) -> Result<(), Failure> {
        let value = entry.value();
        if last.replace(value) != Some(value) {
            self.write_as(Use::ListPort, regs::METHOD_VALUE, value)?;
        }
        let address = entry.address() | regs::METHOD_TRIGGER;
        self.write_as(Use::ListPort, regs::METHOD_ADDRESS, address)
    }

    /// A write that only the stop of a channel after a failure needs.
    pub(super) fn write_to_stop(&mut self, register: Register, value: u32) -> Result<(), Failure> {
        let allowed = matches!(register.allowed(), Use::ToStop(bits) if value & !bits == 0);
        self.look_up(register, allowed, true)?;
        self.registers.write(register.offset(), value);
        Ok(())
    }

    /// A register that must have kept what was written to it.
    pub(super) fn must_read(
        &mut self,
        register: Register,
        mask: u32,
        wanted: u32,
    ) -> Result<(), Failure> {
        let read = self.read_quietly(register)?;
        if read & mask != wanted {
            return Err(Failure::NotKept {
                register,
                wanted,
                read,
            });
        }
        Ok(())
    }

    /// Do one write of a register list.
    pub(super) fn write_entry(
        &mut self,
        list: &RegisterList<'_>,
        entry: usize,
    ) -> Result<(), Failure> {
        // Looks at the address again.
        let (address, value) = list
            .get(entry)
            .filter(|_| self.lists)
            .ok_or(Failure::BadEntry(list.id(), entry))?;
        self.registers.write(address, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worked out by hand from NVIDIA's field definitions.
    #[test]
    fn a_page_is_written_in_the_registers_own_form() {
        for (address, flush, debug) in [
            (0x8020_0000, 0x0080_2000, 0x0080_2003),
            // The last page below 0x280000000.
            (0x2_7fff_f000, 0x027f_fff0, 0x027f_fff3),
            (0x1_2345_6000, 0x0123_4560, 0x0123_4563),
        ] {
            assert_eq!(page_value(Use::FlushPage, address), Some(flush));
            assert_eq!(page_value(Use::DebugPage, address), Some(debug));
            // The same, and system memory is 2 there.
            assert_eq!(page_value(Use::TablesRoot, address), Some(debug - 1));
        }
        assert_eq!(page_value(Use::FlushPage, 1 << 40), None);
        assert_eq!(page_value(Use::DebugPage, 1 << 40), None);
        for form in [Use::Read, Use::Write, Use::Both, Use::LoaderLow, Use::Start] {
            assert_eq!(page_value(form, 0x8020_0000), None);
        }
    }
}
