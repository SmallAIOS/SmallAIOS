// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The five lists of NVIDIA's netlist file that step 7 loads to make the first
//! context: registers, three kinds of bundles, and methods.
//!
//! As in `netlist.rs`, the file's checksum says which values these are, and
//! this is the second fence: **all of it is looked at before the first write of
//! the step**, and once more as each entry is handed out. The lists are types
//! of their own, so a bundle can never be taken for a register.
//!
//! The list of registers has twelve entries that `netlist.rs` would refuse:
//! addresses of buffers, and two sizes. All twelve set them to 0. That is
//! permitted here and nothing else is: eleven get their real values from the
//! 34 writes afterwards, and the last, the size of the buffer for spilled
//! graphics registers, stays 0, which means that there is none.

use core::fmt;

use super::buffers;
use super::netlist::{self, Netlist};
use super::regs;

/// Why the file is not used for step 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The rules of the steps before.
    File(netlist::Refusal),
    /// A region with another number of entries: which, and its bytes.
    Length(u32, u32),
    /// Region, entry, and the rule. Never an address or a value: this may be
    /// printed about the owner's file.
    Entry(u32, usize, &'static str),
    /// So many entries that set a buffer's address or size to 0.
    Zeros(usize),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(refusal) => refusal.fmt(f),
            Self::Length(region, bytes) => {
                write!(f, "region {region}: {bytes} bytes are not its known length")
            }
            Self::Entry(region, entry, rule) => {
                write!(f, "region {region}, entry {entry}: {rule}")
            }
            Self::Zeros(count) => write!(
                f,
                "region {}: {count} entries set a buffer's register to 0, wanted {}",
                regs::REGISTERS_REGION,
                regs::CONTEXT_ZEROS
            ),
        }
    }
}

/// What a list is, and what its entries may be.
pub trait Kind {
    const REGION: u32;
    const COUNT: u32;
    /// Words of an entry in the file.
    const WORDS: u32;
    type Entry: Copy;
    /// An entry of the file, as something to write.
    fn read(words: [u32; 3]) -> Result<Self::Entry, &'static str>;
    /// The list must end with one of these.
    fn ends(_: &Self::Entry) -> bool {
        true
    }
}

/// Write the value to a register. Like the other entries, only a list makes
/// one: so the window writes nothing that was not looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    address: u32,
    value: u32,
}

/// Hand a bundle to the engine. `go_idle`: it does nothing but wait until all
/// before it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bundle {
    address: u32,
    value: u32,
    go_idle: bool,
}

/// The same with a value of 64 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LongBundle {
    address: u32,
    low: u32,
    high: u32,
    go_idle: bool,
}

/// The value of a method of one of the engine's classes. The address has not
/// yet the bit that starts the write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Method {
    address: u32,
    value: u32,
}

impl Register {
    pub const fn address(&self) -> u32 {
        self.address
    }
    pub const fn value(&self) -> u32 {
        self.value
    }
}

impl Bundle {
    pub const fn address(&self) -> u32 {
        self.address
    }
    pub const fn value(&self) -> u32 {
        self.value
    }
    pub const fn is_go_idle(&self) -> bool {
        self.go_idle
    }
}

impl LongBundle {
    pub const fn address(&self) -> u32 {
        self.address
    }
    /// The low half, and the high one.
    pub const fn halves(&self) -> [u32; 2] {
        [self.low, self.high]
    }
    pub const fn is_go_idle(&self) -> bool {
        self.go_idle
    }
}

impl Method {
    pub const fn address(&self) -> u32 {
        self.address
    }
    pub const fn value(&self) -> u32 {
        self.value
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Registers;
/// Once for the engine.
#[derive(Debug, Clone, Copy)]
pub struct Bundles;
/// Once for each subcontext, whose number is not in the file.
#[derive(Debug, Clone, Copy)]
pub struct EachBundles;
#[derive(Debug, Clone, Copy)]
pub struct LongBundles;
#[derive(Debug, Clone, Copy)]
pub struct Methods;

const fn go_idle(address: u32) -> bool {
    address & regs::BUNDLE_MASK == regs::BUNDLE_GO_IDLE
}

/// Whether a register is one that the lists of the steps before may not write.
fn denied(address: u32) -> bool {
    let mut blocks = regs::DENIED.iter();
    blocks.any(|(first, last)| (*first..=*last).contains(&address))
}

impl Kind for Registers {
    const REGION: u32 = regs::REGISTERS_REGION;
    const COUNT: u32 = regs::REGISTERS_COUNT;
    const WORDS: u32 = 3;
    type Entry = Register;

    fn read([address, index, value]: [u32; 3]) -> Result<Register, &'static str> {
        if !address.is_multiple_of(4)
            || !(regs::CONTEXT_FIRST..=regs::CONTEXT_LAST).contains(&address)
        {
            return Err("not a register of the graphics engine");
        }
        if index != 0 {
            return Err("an index, which no entry has");
        }
        if denied(address) {
            if !buffers::has(address) && address != regs::SPILL_SIZE {
                return Err("a register that this list may not write");
            }
            if value != 0 {
                return Err("a buffer's address or size that is not 0");
            }
        }
        Ok(Register { address, value })
    }
}

impl Kind for Bundles {
    const REGION: u32 = regs::BUNDLES_REGION;
    const COUNT: u32 = regs::BUNDLES_COUNT;
    const WORDS: u32 = 2;
    type Entry = Bundle;

    fn read([address, value, _]: [u32; 3]) -> Result<Bundle, &'static str> {
        Ok(Bundle {
            address,
            value,
            go_idle: go_idle(address),
        })
    }
    fn ends(entry: &Bundle) -> bool {
        entry.go_idle
    }
}

impl Kind for EachBundles {
    const REGION: u32 = regs::EACH_BUNDLES_REGION;
    const COUNT: u32 = regs::EACH_BUNDLES_COUNT;
    const WORDS: u32 = 2;
    type Entry = Bundle;

    fn read(words: [u32; 3]) -> Result<Bundle, &'static str> {
        if words[0] & regs::SUBCONTEXT_BITS != 0 {
            return Err("it names a subcontext itself");
        }
        Bundles::read(words)
    }
    fn ends(entry: &Bundle) -> bool {
        entry.go_idle
    }
}

impl Kind for LongBundles {
    const REGION: u32 = regs::LONG_BUNDLES_REGION;
    const COUNT: u32 = regs::LONG_BUNDLES_COUNT;
    const WORDS: u32 = 3;
    type Entry = LongBundle;

    fn read([address, low, high]: [u32; 3]) -> Result<LongBundle, &'static str> {
        Ok(LongBundle {
            address,
            low,
            high,
            go_idle: go_idle(address),
        })
    }
    fn ends(entry: &LongBundle) -> bool {
        entry.go_idle
    }
}

impl Kind for Methods {
    const REGION: u32 = regs::METHODS_REGION;
    const COUNT: u32 = regs::METHODS_COUNT;
    const WORDS: u32 = 2;
    type Entry = Method;

    fn read([address, value, _]: [u32; 3]) -> Result<Method, &'static str> {
        if address & regs::METHOD_TRIGGER != 0 {
            return Err("it has the bit that starts the write");
        }
        let class = address & regs::METHOD_CLASS_MASK;
        if ![regs::CLASS_GRAPHICS, regs::CLASS_2D, regs::COMPUTE_CLASS].contains(&class) {
            return Err("a method of a class that we do not know");
        }
        Ok(Method { address, value })
    }
}

/// A list that was looked at. Only [`ContextLists::parse`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct List<'a, K: Kind> {
    entries: &'a [u8],
    kind: core::marker::PhantomData<K>,
}

impl<K: Kind> List<'_, K> {
    pub const fn count(&self) -> usize {
        self.entries.len() / (4 * K::WORDS as usize)
    }

    fn read(&self, entry: usize) -> Option<Result<K::Entry, &'static str>> {
        let start = entry.checked_mul(4 * K::WORDS as usize)?;
        let mut words = [0; 3];
        for (at, word) in (start..)
            .step_by(4)
            .zip(words.iter_mut().take(K::WORDS as usize))
        {
            *word = netlist::word(self.entries, at)?;
        }
        Some(K::read(words))
    }

    /// One entry. None behind the end, and for one that breaks a rule: memory
    /// can change after a check.
    pub fn get(&self, entry: usize) -> Option<K::Entry> {
        self.read(entry)?.ok()
    }
}

/// The five lists.
#[derive(Debug, Clone, Copy)]
pub struct ContextLists<'a> {
    pub registers: List<'a, Registers>,
    pub bundles: List<'a, Bundles>,
    pub each_bundles: List<'a, EachBundles>,
    pub long_bundles: List<'a, LongBundles>,
    pub methods: List<'a, Methods>,
}

impl<'a> ContextLists<'a> {
    /// Look at the whole file: first by the rules of steps 3 and 4, then by
    /// those for these lists.
    pub fn parse(file: &'a [u8]) -> Result<Self, Refused> {
        Netlist::parse(file).map_err(Refused::File)?;
        let lists = Self {
            registers: list(file)?,
            bundles: list(file)?,
            each_bundles: list(file)?,
            long_bundles: list(file)?,
            methods: list(file)?,
        };
        let registers = &lists.registers;
        let mut zeros = 0;
        for entry in 0..registers.count() {
            let address = |entry| registers.get(entry).map(|e: Register| e.address);
            let own = address(entry);
            // Twice, and the second would win over whatever was checked.
            if (0..entry).any(|before| address(before) == own) {
                let rule = "a register that was there before";
                return Err(Refused::Entry(Registers::REGION, entry, rule));
            }
            zeros += usize::from(own.is_some_and(denied));
        }
        if zeros != regs::CONTEXT_ZEROS {
            return Err(Refused::Zeros(zeros));
        }
        Ok(lists)
    }

    /// The number of entries in all lists.
    pub const fn count(&self) -> usize {
        self.registers.count()
            + self.bundles.count()
            + self.each_bundles.count()
            + self.long_bundles.count()
            + self.methods.count()
    }
}

/// Find a list in a file whose table was found right, and look at each entry.
fn list<K: Kind>(file: &[u8]) -> Result<List<'_, K>, Refused> {
    let missing = Refused::Length(K::REGION, 0);
    let rows = (0..regs::NETLIST_REGIONS)
        .map(|row| regs::NETLIST_HEADER + u64::from(row) * regs::NETLIST_ROW);
    let field = |at: u64, field: usize| netlist::word(file, at as usize + 4 * field);
    let mut rows = rows.filter(|at| field(*at, 0) == Some(K::REGION));
    let row = rows.next().ok_or(missing)?;
    let bytes = field(row, 1).ok_or(missing)?;
    let start = field(row, 2).ok_or(missing)? as usize;
    if bytes != K::COUNT * K::WORDS * 4 {
        return Err(Refused::Length(K::REGION, bytes));
    }
    let entries = file
        .get(start..)
        .and_then(|rest| rest.get(..bytes as usize));
    let list = List::<K> {
        entries: entries.ok_or(missing)?,
        kind: core::marker::PhantomData,
    };
    let mut last = None;
    for entry in 0..list.count() {
        let refused = |rule| Refused::Entry(K::REGION, entry, rule);
        let read = list.read(entry).ok_or(missing)?;
        last = Some(read.map_err(refused)?);
    }
    match last {
        Some(last) if K::ends(&last) => Ok(list),
        _ => Err(Refused::Entry(
            K::REGION,
            list.count().saturating_sub(1),
            "the last entry does not wait for idle",
        )),
    }
}
