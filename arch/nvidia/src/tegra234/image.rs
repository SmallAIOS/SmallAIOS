// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads the file with our own compiled GPU kernels, which
//! `scripts/build_gpu_kernels.py` makes, and its manifest (design decision 13).
//!
//! NVIDIA documents this kind of file nowhere. So this accepts what our own
//! build has made, and **refuses everything else**: each section and each
//! attribute must be of a kind on a fixed list, with the flags and links that
//! ours have, what is said twice must agree, no two parts may overlap, and what
//! lies between them must be zero. A new version of the tools will be refused
//! until somebody has looked at what it writes.
//!
//! The manifest lies beside the image, so its checksum finds damage and not
//! ill will. What a kernel can reach is limited by the page tables alone.
//!
//! No byte of the file is trusted: every place and length is looked up with a
//! checked reader, and nothing here can panic. The code itself is not judged,
//! nor are the notes for debuggers, which nobody uses.

use core::fmt;

use super::regs;
use smallaios_kernel::model_files::{checksum, is_plain};

/// The most kernels in one image, and parameters of one.
pub const MOST_KERNELS: usize = 16;
pub const MOST_PARAMETERS: usize = 16;
/// The longest image, and the longest manifest.
pub const MOST_BYTES: usize = 1 << 20;
pub const MOST_MANIFEST: usize = 4096;
/// Sections, the longest name of one, and the parts for the loader.
const MOST_SECTIONS: u64 = 64;
const MOST_NAME: usize = 96;
const SEGMENTS: u64 = 4;
/// Header, table of sections and table of segments beside the sections.
const MOST_PARTS: usize = MOST_SECTIONS as usize + 3;

/// Why there is no image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused<'a> {
    /// What is wrong with the manifest, and in which line. 0: with all of it.
    Manifest(&'static str, usize),
    /// Something about the whole image.
    Image(&'static str),
    /// About a section whose name cannot be told: its number.
    Number(&'static str, u64),
    /// About the section, or the kernel, of this name.
    Named(&'static str, &'a str),
    /// About an attribute in this section: how it is stored, and its number.
    Attribute(&'static str, &'a str, u8, u8),
}

impl fmt::Display for Refused<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Manifest(what, 0) => write!(f, "manifest of the GPU kernels: {what}"),
            Self::Manifest(what, line) => {
                write!(f, "manifest of the GPU kernels, line {line}: {what}")
            }
            Self::Image(what) => write!(f, "GPU kernels: {what}"),
            Self::Number(what, number) => write!(f, "GPU kernels, section {number}: {what}"),
            Self::Named(what, name) => write!(f, "GPU kernels, {name}: {what}"),
            Self::Attribute(what, of, stored, number) => {
                write!(
                    f,
                    "GPU kernels, {of}, attribute {number:#x} of form {stored}: {what}"
                )
            }
        }
    }
}

type Result<'a, T> = core::result::Result<T, Refused<'a>>;

/// What a kernel wants for a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 8 bytes: where some memory is for the GPU.
    Address,
    /// 4 bytes.
    Number,
}

impl Kind {
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Address => 8,
            Self::Number => 4,
        }
    }
}

/// One compiled kernel of an image that was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kernel<'a> {
    name: &'a str,
    code: &'a [u8],
    registers: u32,
    barriers: u32,
    shared: u32,
    parameters: [Option<Kind>; MOST_PARAMETERS],
}

impl<'a> Kernel<'a> {
    pub const fn name(&self) -> &'a str {
        self.name
    }
    /// A multiple of 128 bytes.
    pub const fn code(&self) -> &'a [u8] {
        self.code
    }
    /// Registers of each thread, as the compiler has counted them.
    pub const fn registers(&self) -> u32 {
        self.registers
    }
    pub const fn barriers(&self) -> u32 {
        self.barriers
    }
    /// Bytes of shared memory for each block of threads.
    pub const fn shared(&self) -> u32 {
        self.shared
    }
    /// Its parameters in their order, one behind the other without a gap.
    pub fn parameters(&self) -> impl Iterator<Item = Kind> + '_ {
        self.parameters.iter().map_while(|kind| *kind)
    }
    /// Bytes of its constant bank that it uses, with the parameters at the end.
    pub fn bank_bytes(&self) -> u32 {
        regs::BANK_PARAMETERS_AT + self.parameters().map(Kind::bytes).sum::<u32>()
    }
}

/// The kernels of an image that was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image<'a> {
    kernels: [Option<Kernel<'a>>; MOST_KERNELS],
}

impl<'a> Image<'a> {
    /// Look at an image and its manifest. `sha256` computes a checksum; the
    /// image must have that of the manifest before anything in it is looked at.
    pub fn check(
        image: &'a [u8],
        manifest: &'a [u8],
        sha256: impl FnOnce(&[u8]) -> [u8; 32],
    ) -> Result<'a, Self> {
        let manifest = Manifest::read(manifest)?;
        if image.len() as u64 != manifest.bytes {
            return Err(Refused::Image("its length is not that of its manifest"));
        }
        if image.len() > MOST_BYTES {
            return Err(Refused::Image("it is too long"));
        }
        if sha256(image) != manifest.sha256 {
            return Err(Refused::Image("its checksum is not that of its manifest"));
        }
        read(image, &manifest)
    }

    pub fn kernels(&self) -> impl Iterator<Item = &Kernel<'a>> {
        self.kernels.iter().flatten()
    }

    pub fn kernel(&self, name: &str) -> Option<&Kernel<'a>> {
        self.kernels().find(|kernel| kernel.name == name)
    }
}

/// What we use of the manifest.
struct Manifest<'a> {
    sha256: [u8; 32],
    bytes: u64,
    /// Each kernel, with its barriers.
    kernels: [Option<(&'a str, u32)>; MOST_KERNELS],
}

impl<'a> Manifest<'a> {
    fn read(text: &'a [u8]) -> Result<'a, Self> {
        let all = |what| Refused::Manifest(what, 0);
        if text.len() > MOST_MANIFEST {
            return Err(all("it is too long"));
        }
        let text = core::str::from_utf8(text).map_err(|_| all("it is not text"))?;
        if !text.ends_with('\n') {
            return Err(all("its end is missing"));
        }
        let mut image = None;
        let mut kernels = [None; MOST_KERNELS];
        let mut count = 0;
        for (number, line) in (1..).zip(text.lines()) {
            let wrong = |what| Refused::Manifest(what, number);
            if number == 1 {
                if line != "smallaios-gpu-kernels 1 sm_87" {
                    return Err(wrong("another version, or for another GPU"));
                }
                continue;
            }
            let (kind, rest) = line.split_once(' ').ok_or(wrong("it is too short"))?;
            match kind {
                // For people.
                "tool" | "rustc-options" | "ptxas-options" | "source" | "ptx" => {}
                "image" if image.is_some() => return Err(wrong("a second image")),
                "image" => image = Some(file(rest).map_err(wrong)?),
                "kernel" => {
                    let kernel = barriers_of(rest).map_err(wrong)?;
                    if kernels.iter().flatten().any(|(name, _)| *name == kernel.0) {
                        return Err(wrong("a kernel for the second time"));
                    }
                    let free = kernels.get_mut(count).ok_or(wrong("too many kernels"))?;
                    *free = Some(kernel);
                    count += 1;
                }
                _ => return Err(wrong("an unknown word at its start")),
            }
        }
        let (sha256, bytes) = image.ok_or(all("it names no image"))?;
        if count == 0 {
            return Err(all("it names no kernel"));
        }
        Ok(Self {
            sha256,
            bytes,
            kernels,
        })
    }
}

/// Checksum, length and name.
fn file(rest: &str) -> core::result::Result<([u8; 32], u64), &'static str> {
    let mut words = rest.split(' ');
    let mut word = || words.next().ok_or("it is too short");
    let sha256 = checksum(word()?)?;
    let bytes = decimal(word()?).ok_or("the length is not a number")?;
    if word()? != "kernels-sm_87.cubin" {
        return Err("another name than that of our image");
    }
    match words.next() {
        None => Ok((sha256, bytes)),
        Some(_) => Err("it is too long"),
    }
}

/// A number as our script writes it: no sign, no zero before it.
fn decimal(word: &str) -> Option<u64> {
    let digits = word.bytes().all(|byte| byte.is_ascii_digit());
    let short = word == "0" || !word.starts_with('0');
    word.parse().ok().filter(|_| digits && short)
}

fn barriers_of(rest: &str) -> core::result::Result<(&str, u32), &'static str> {
    let (name, barriers) = rest
        .split_once(" barriers=")
        .ok_or("no number of barriers")?;
    if !is_plain(name) {
        return Err("a name that no kernel has");
    }
    let barriers = decimal(barriers).and_then(|number| u32::try_from(number).ok());
    Ok((name, barriers.ok_or("no number of barriers")?))
}

/// Bytes of the file, looked up without trust.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn part(self, at: u64, length: u64) -> Option<&'a [u8]> {
        let start = usize::try_from(at).ok()?;
        let end = usize::try_from(at.checked_add(length)?).ok()?;
        self.0.get(start..end)
    }

    /// A little-endian number of so many bytes, at most 8.
    fn number(self, at: u64, bytes: u64) -> Option<u64> {
        let bytes = self.part(at, bytes)?.iter().rev();
        Some(bytes.fold(0, |all, byte| all << 8 | u64::from(*byte)))
    }

    fn word(self, at: u64) -> Option<u32> {
        self.number(at, 4)?.try_into().ok()
    }

    /// The text from `at` to the next zero byte. Empty is a text, too.
    fn text(self, at: u64) -> Option<&'a str> {
        let rest = self.0.get(usize::try_from(at).ok()?..)?;
        let end = rest
            .iter()
            .take(MOST_NAME + 1)
            .position(|byte| *byte == 0)?;
        let text = &rest[..end];
        if !text.iter().all(u8::is_ascii_graphic) {
            return None;
        }
        core::str::from_utf8(text).ok()
    }

    fn all_zero(self) -> bool {
        self.0.iter().all(|byte| *byte == 0)
    }
}

/// A section as its row in the table says.
#[derive(Clone, Copy)]
struct Section<'a> {
    number: u64,
    name: &'a str,
    kind: u32,
    flags: u64,
    address: u64,
    at: u64,
    size: u64,
    link: u32,
    info: u32,
    align: u64,
    entry: u64,
    /// None for shared memory, which has no bytes in the file.
    bytes: Bytes<'a>,
}

/// What a section must be like, by its name.
struct Rule {
    kind: u32,
    flags: u64,
    align: u64,
    entry: u64,
    /// Whether it is linked with the symbols.
    symbols: bool,
}

const fn rule(kind: u32, flags: u64, align: u64, entry: u64, symbols: bool) -> Rule {
    Rule {
        kind,
        flags,
        align,
        entry,
        symbols,
    }
}

/// The beginning of the names of sections that belong to one kernel.
const CODE: &str = ".text.";
const BANK: &str = ".nv.constant0.";
const SHARED: &str = ".nv.shared.";
const ATTRIBUTES: &str = ".nv.info.";
/// The names of the others.
const NAMES: &str = ".shstrtab";
const STRINGS: &str = ".strtab";
const SYMBOLS: &str = ".symtab";
const FRAMES: &str = ".debug_frame";
const FRAMES_PLACES: &str = ".rel.debug_frame";
const COMMON: &str = ".nv.info";
const CALLS: &str = ".nv.callgraph";
const ACTIONS: &str = ".nv.rel.action";

/// The fixed list of sections. None for one that is not on it. Any relocation
/// of code and any bank but 0 is refused by not being here.
fn rule_for(name: &str) -> Option<Rule> {
    let known = match name {
        NAMES | STRINGS => rule(regs::SECTION_STRINGS, 0, 1, 0, false),
        // Its link is to the strings.
        SYMBOLS => rule(regs::SECTION_SYMBOLS, 0, 8, regs::ELF_SYMBOL_BYTES, false),
        FRAMES => rule(regs::SECTION_PROGRAM, 0, 1, 0, false),
        FRAMES_PLACES => rule(
            regs::SECTION_RELOCATIONS,
            regs::FLAGS_OF_SECTION,
            8,
            regs::ELF_RELOCATION_BYTES,
            true,
        ),
        COMMON => rule(regs::SECTION_ATTRIBUTES, 0, 4, 0, true),
        CALLS => rule(regs::SECTION_CALLS, 0, 4, 8, true),
        ACTIONS => rule(regs::SECTION_ACTIONS, 0, 8, 8, false),
        _ => {
            let belongs = |start| name.strip_prefix(start).is_some_and(is_plain);
            if belongs(CODE) {
                rule(
                    regs::SECTION_PROGRAM,
                    regs::FLAGS_CODE,
                    regs::CODE_ALIGN,
                    0,
                    true,
                )
            } else if belongs(BANK) {
                rule(regs::SECTION_PROGRAM, regs::FLAGS_BANK, 4, 0, false)
            } else if belongs(SHARED) {
                rule(regs::SECTION_NO_BYTES, regs::FLAGS_SHARED, 16, 0, false)
            } else if belongs(ATTRIBUTES) {
                rule(regs::SECTION_ATTRIBUTES, regs::FLAGS_OF_SECTION, 4, 0, true)
            } else {
                return None;
            }
        }
    };
    Some(known)
}

/// The tables of the file.
#[derive(Clone, Copy)]
struct File<'a> {
    bytes: Bytes<'a>,
    /// Places of the two tables, and how many sections there are.
    sections: u64,
    count: u64,
    segments: u64,
    /// Number and content of the section with the names.
    names_number: u32,
    names: Bytes<'a>,
    symbols_number: u32,
    symbols: Bytes<'a>,
    strings: Bytes<'a>,
}

const TOO_SHORT: Refused<'static> = Refused::Image("it ends too early");

/// Everything after the checksum.
fn read<'a>(image: &'a [u8], manifest: &Manifest<'a>) -> Result<'a, Image<'a>> {
    let file = File::open(image)?;
    for number in 1..file.count {
        file.judge(&file.section(number)?)?;
    }
    file.look_at_layout()?;
    file.look_at_symbols()?;
    file.look_at_common_attributes()?;
    let mut kernels = [None; MOST_KERNELS];
    let mut count = 0;
    for section in file.each() {
        let section = section?;
        let Some(name) = section.name.strip_prefix(CODE) else {
            continue;
        };
        let kernel = file.kernel(name, &section)?;
        let listed = manifest.kernels.iter().flatten();
        match listed.clone().find(|(listed, _)| *listed == name) {
            None => return Err(Refused::Named("not in the manifest", name)),
            Some((_, barriers)) if *barriers != kernel.barriers => {
                let what = "its barriers are not those of the manifest";
                return Err(Refused::Named(what, name));
            }
            Some(_) => {}
        }
        // No name comes twice, so there are no more than in the manifest.
        if let Some(free) = kernels.get_mut(count) {
            *free = Some(kernel);
        }
        count += 1;
    }
    for (name, _) in manifest.kernels.iter().flatten() {
        if !kernels.iter().flatten().any(|kernel| kernel.name == *name) {
            return Err(Refused::Named("only in the manifest", name));
        }
    }
    Ok(Image { kernels })
}

impl<'a> File<'a> {
    fn open(image: &'a [u8]) -> Result<'a, Self> {
        let bytes = Bytes(image);
        let get = |at, length| bytes.number(at, length).ok_or(TOO_SHORT);
        let must = |at, length, value: u64, what| match get(at, length)? {
            found if found == value => Ok(()),
            _ => Err(Refused::Image(what)),
        };
        const OTHER: &str = "not a file as our build makes it";
        must(0, 8, regs::KERNELS_MAGIC, OTHER)?;
        must(8, 8, regs::KERNELS_ABI, OTHER)?;
        must(16, 2, regs::KERNELS_KIND.into(), OTHER)?;
        must(18, 2, regs::KERNELS_MACHINE.into(), "for another machine")?;
        let version = "from another version of the tools";
        must(20, 4, regs::KERNELS_VERSION.into(), version)?;
        must(24, 8, 0, OTHER)?;
        let segments = get(32, 8)?;
        let sections = get(40, 8)?;
        must(48, 4, regs::KERNELS_FLAGS.into(), "for another GPU")?;
        must(52, 2, regs::ELF_HEADER_BYTES, OTHER)?;
        must(54, 2, regs::ELF_SEGMENT_BYTES, OTHER)?;
        must(56, 2, SEGMENTS, OTHER)?;
        must(58, 2, regs::ELF_SECTION_BYTES, OTHER)?;
        let count = get(60, 2)?;
        if !(2..=MOST_SECTIONS).contains(&count) {
            return Err(Refused::Image("too few or too many sections"));
        }
        if !sections.is_multiple_of(8) || !segments.is_multiple_of(8) {
            return Err(Refused::Image("a table at a crooked place"));
        }
        let table = bytes.part(sections, count * regs::ELF_SECTION_BYTES);
        let first = table.and_then(|table| Bytes(table).part(0, regs::ELF_SECTION_BYTES));
        if !Bytes(first.ok_or(TOO_SHORT)?).all_zero() {
            return Err(Refused::Number("it must be empty", 0));
        }
        let names_number = get(62, 2)? as u32;
        if u64::from(names_number) >= count {
            return Err(Refused::Image("the names are in no section"));
        }
        let mut file = Self {
            bytes,
            sections,
            count,
            segments,
            names_number,
            names: Bytes(&[]),
            symbols_number: 0,
            symbols: Bytes(&[]),
            strings: Bytes(&[]),
        };
        // The names first: without them no section can be read.
        file.names = Bytes(file.content(names_number.into())?);
        if file.section(names_number.into())?.name != NAMES {
            return Err(Refused::Image("the names are in another section"));
        }
        let strings = file.need(STRINGS)?;
        let symbols = file.need(SYMBOLS)?;
        if u64::from(symbols.link) != strings.number {
            return Err(Refused::Named("not linked with the strings", SYMBOLS));
        }
        file.strings = strings.bytes;
        file.symbols = symbols.bytes;
        // Below 64.
        file.symbols_number = symbols.number as u32;
        for text in [file.names, file.strings] {
            if text.0.first() != Some(&0) || text.0.last() != Some(&0) {
                return Err(Refused::Image("names without their end"));
            }
        }
        Ok(file)
    }

    /// The bytes of a section, wherever its row says that they are.
    fn content(&self, number: u64) -> Result<'a, &'a [u8]> {
        let row = self.sections + number * regs::ELF_SECTION_BYTES;
        let place = self.bytes.number(row + 24, 8).ok_or(TOO_SHORT)?;
        let size = self.bytes.number(row + 32, 8).ok_or(TOO_SHORT)?;
        let content = self.bytes.part(place, size);
        content.ok_or(Refused::Number("it reaches beyond the file", number))
    }

    fn section(&self, number: u64) -> Result<'a, Section<'a>> {
        // The whole table is in the file.
        let row = self.sections + number * regs::ELF_SECTION_BYTES;
        let word = |at| self.bytes.word(row + at).ok_or(TOO_SHORT);
        let long = |at| self.bytes.number(row + at, 8).ok_or(TOO_SHORT);
        let name = self.names.text(word(0)?.into());
        let name = name.filter(|name| !name.is_empty());
        let name = name.ok_or(Refused::Number("it has no proper name", number))?;
        let kind = word(4)?;
        let (at, size) = (long(24)?, long(32)?);
        let bytes = if kind == regs::SECTION_NO_BYTES {
            self.bytes.part(at, 0)
        } else {
            self.bytes.part(at, size)
        };
        Ok(Section {
            number,
            name,
            kind,
            flags: long(8)?,
            address: long(16)?,
            at,
            size,
            link: word(40)?,
            info: word(44)?,
            align: long(48)?,
            entry: long(56)?,
            bytes: Bytes(bytes.ok_or(Refused::Named("it reaches beyond the file", name))?),
        })
    }

    fn each(&self) -> impl Iterator<Item = Result<'a, Section<'a>>> + '_ {
        (1..self.count).map(|number| self.section(number))
    }

    fn find(&self, start: &str, rest: &str) -> Result<'a, Option<Section<'a>>> {
        for section in self.each() {
            let section = section?;
            if section.name.strip_prefix(start) == Some(rest) {
                return Ok(Some(section));
            }
        }
        Ok(None)
    }

    fn need(&self, name: &'static str) -> Result<'a, Section<'a>> {
        self.find(name, "")?
            .ok_or(Refused::Named("this section is missing", name))
    }

    /// Whether a section is on the list and like ours, and has a name of its
    /// own.
    fn judge(&self, section: &Section<'a>) -> Result<'a, ()> {
        let wrong = |what| Err(Refused::Named(what, section.name));
        let Some(rule) = rule_for(section.name) else {
            return wrong("a section of a kind that we do not know");
        };
        for other in self.each().take(section.number as usize - 1) {
            if other?.name == section.name {
                return wrong("a second section of this name");
            }
        }
        if section.kind != rule.kind {
            return wrong("another kind of section than its name says");
        }
        let code = section.name.starts_with(CODE);
        // The barriers are above the flags. There can be at most 31.
        let more = section.flags ^ rule.flags;
        let barriers = 31 << regs::CODE_BARRIERS_SHIFT;
        if more & !(if code { barriers } else { 0 }) != 0 {
            return wrong("other flags than ours have");
        }
        if section.align != rule.align || !section.at.is_multiple_of(rule.align) {
            return wrong("it does not lie as ours do");
        }
        if section.entry != rule.entry || section.address != 0 {
            return wrong("its row in the table is not like ours");
        }
        if rule.entry != 0 && !section.size.is_multiple_of(rule.entry) {
            return wrong("its length is not a multiple of its entries");
        }
        let link = if section.name == SYMBOLS {
            // Was looked at when the file was opened.
            section.link
        } else if rule.symbols {
            self.symbols_number
        } else {
            0
        };
        if section.link != link {
            return wrong("it is linked with another section");
        }
        let info = match section.name {
            FRAMES_PLACES => self.need(FRAMES)?.number,
            // Looked at with the symbols, or with the kernel.
            SYMBOLS => section.info.into(),
            _ if code => section.info.into(),
            name => match [BANK, SHARED, ATTRIBUTES]
                .iter()
                .find_map(|start| name.strip_prefix(start))
            {
                Some(kernel) => match self.find(CODE, kernel)? {
                    Some(code) => code.number,
                    None => return wrong("there is no such kernel"),
                },
                None => 0,
            },
        };
        if u64::from(section.info) != info {
            return wrong("it belongs to another section");
        }
        match section.name {
            // Nobody calls anybody: only the four entries that always come.
            CALLS => {
                let long = |at| section.bytes.number(at, 8);
                let lines = (0..4).zip(1..).all(|(line, name)| {
                    // No caller, and -1 to -4 for the one that is called.
                    long(line * 8) == Some(u64::from(u32::MAX - name + 1) << 32)
                });
                if section.size != 32 || !lines {
                    return wrong("a kernel calls something");
                }
            }
            ACTIONS => {
                let long = |at| section.bytes.number(at, 8);
                let ours = [regs::ACTIONS_FIRST, regs::ACTIONS_SECOND].map(Some);
                if section.size != 16 || [long(0), long(8)] != ours {
                    return wrong("other relocations than ours have");
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// No two parts of the file overlap, what is between them is zero, nothing
    /// is behind the last, and the parts for the loader say the same as the
    /// sections.
    fn look_at_layout(&self) -> Result<'a, ()> {
        let table = SEGMENTS * regs::ELF_SEGMENT_BYTES;
        let mut parts = [(0, 0); MOST_PARTS];
        let own = [
            (0, regs::ELF_HEADER_BYTES),
            (self.sections, self.count * regs::ELF_SECTION_BYTES),
            (self.segments, table),
        ];
        let mut count = 0;
        // First and last byte of code and banks. Shared memory in all, and
        // where it is said to begin.
        let mut loaded = (u64::MAX, 0);
        let mut shared = (None, 0);
        let mut put = |part| {
            // There is room for as many sections as there can be.
            if let Some(free) = parts.get_mut(count) {
                *free = part;
                count += 1;
            }
        };
        own.into_iter().for_each(&mut put);
        for section in self.each() {
            let section = section?;
            // Not beyond the file, so this cannot overflow.
            let end = section.at + section.bytes.0.len() as u64;
            if section.kind == regs::SECTION_NO_BYTES {
                if *shared.0.get_or_insert(section.at) != section.at {
                    let what = "it begins elsewhere than other shared memory";
                    return Err(Refused::Named(what, section.name));
                }
                shared.1 = section.size.saturating_add(shared.1);
                continue;
            }
            if section.name.starts_with(CODE) || section.name.starts_with(BANK) {
                loaded = (loaded.0.min(section.at), loaded.1.max(end));
            }
            put((section.at, section.size));
        }
        let parts = parts.get_mut(..count).unwrap_or_default();
        parts.sort_unstable();
        let mut free = 0;
        for (at, length) in parts.iter() {
            let gap = at.checked_sub(free);
            let gap = gap.ok_or(Refused::Image("two of its parts overlap"))?;
            let gap = Bytes(self.bytes.part(free, gap).ok_or(TOO_SHORT)?);
            if !gap.all_zero() {
                return Err(Refused::Image("something lies between its parts"));
            }
            free = at.checked_add(*length).ok_or(TOO_SHORT)?;
        }
        if free != self.bytes.0.len() as u64 {
            return Err(Refused::Image("its last part does not end with it"));
        }
        self.look_at_segments(table, loaded, shared)
    }

    fn look_at_segments(
        &self,
        table: u64,
        (start, end): (u64, u64),
        (shared_at, shared): (Option<u64>, u64),
    ) -> Result<'a, ()> {
        let read = regs::SEGMENT_READ;
        let wanted = [
            (regs::SEGMENT_TABLE, read, self.segments, table, table),
            (
                regs::SEGMENT_LOAD,
                read,
                start,
                end.saturating_sub(start),
                end.saturating_sub(start),
            ),
            (
                regs::SEGMENT_LOAD,
                regs::SEGMENT_WRITE,
                // Without shared memory we have never seen this one, so then
                // it is refused.
                shared_at.unwrap_or(u64::MAX),
                0,
                shared,
            ),
            (regs::SEGMENT_LOAD, read, self.segments, table, table),
        ];
        for (number, (kind, rights, at, bytes, memory)) in (0..).zip(wanted) {
            let row = self.segments + number * regs::ELF_SEGMENT_BYTES;
            let kind = u64::from(kind) | u64::from(rights) << 32;
            let row_must_be = [kind, at, 0, 0, bytes, memory, 8];
            for (at, wanted) in (row..).step_by(8).zip(row_must_be) {
                if self.bytes.number(at, 8) != Some(wanted) {
                    let what = "its parts for the loader are not those of its sections";
                    return Err(Refused::Image(what));
                }
            }
        }
        Ok(())
    }

    /// Name, kind with visibility, section, value and size of a symbol.
    fn symbol(&self, number: u64) -> Option<(&'a str, u32, u64, u64, u64)> {
        let row = number.checked_mul(regs::ELF_SYMBOL_BYTES)?;
        let get = |at, length| self.symbols.number(row.checked_add(at)?, length);
        let name = self.strings.text(get(0, 4)?)?;
        let kind = get(4, 2)? as u32;
        Some((name, kind, get(6, 2)?, get(8, 8)?, get(16, 8)?))
    }

    fn look_at_symbols(&self) -> Result<'a, ()> {
        let wrong = |what| Err(Refused::Named(what, SYMBOLS));
        let count = self.symbols.0.len() as u64 / regs::ELF_SYMBOL_BYTES;
        let first = self.symbols.part(0, regs::ELF_SYMBOL_BYTES);
        if !first.is_some_and(|first| Bytes(first).all_zero()) {
            return wrong("its first entry must be empty");
        }
        let mut first_kernel = None;
        for number in 1..count {
            let Some((name, kind, section, value, size)) = self.symbol(number) else {
                return wrong("a symbol without a proper name");
            };
            if section == 0 || section >= self.count {
                return Err(Refused::Named("a symbol that is not in the file", name));
            }
            let section = self.section(section)?;
            let fits = match kind {
                regs::SYMBOL_SECTION => name == section.name && (value, size) == (0, 0),
                regs::SYMBOL_KERNEL => {
                    first_kernel = first_kernel.or(Some(number));
                    section.name.strip_prefix(CODE) == Some(name)
                        && (value, size) == (0, section.size)
                }
                regs::SYMBOL_INNER => {
                    let end = value.checked_add(size);
                    section.name.starts_with(CODE) && end.is_some_and(|end| end <= section.size)
                }
                _ => return Err(Refused::Named("a symbol of an unknown kind", name)),
            };
            if !fits {
                let what = "a symbol that does not fit its section";
                return Err(Refused::Named(what, name));
            }
        }
        let info = self.need(SYMBOLS)?.info;
        if first_kernel != Some(info.into()) {
            return wrong("it counts its symbols in another way");
        }
        Ok(())
    }

    /// The attributes of all kernels in one section. Here only that each is
    /// known, and that no function needs a stack: we set up no memory for one.
    fn look_at_common_attributes(&self) -> Result<'a, ()> {
        let common = self.need(COMMON)?;
        for attribute in Attributes::of(&common) {
            let attribute = attribute?;
            match attribute.key() {
                (regs::STORED_BEHIND, regs::ATTRIBUTE_REGISTERS) => {}
                (regs::STORED_BEHIND, regs::ATTRIBUTE_FRAME | regs::ATTRIBUTE_STACK) => {
                    if attribute.pair()?.1 != 0 {
                        return Err(attribute.wrong("a function that needs a stack"));
                    }
                }
                _ => return Err(attribute.unknown()),
            }
            let of = attribute.pair()?.0;
            let of = self.symbol(of.into());
            if !of.is_some_and(|(_, kind, ..)| {
                matches!(kind, regs::SYMBOL_KERNEL | regs::SYMBOL_INNER)
            }) {
                return Err(attribute.wrong("not about a function"));
            }
        }
        Ok(())
    }

    /// The one value that a common attribute has for a symbol.
    fn common(&self, number: u32, symbol: u32) -> Result<'a, Option<u32>> {
        let common = self.need(COMMON)?;
        let mut value = None;
        for attribute in Attributes::of(&common) {
            let attribute = attribute?;
            if attribute.key().1 != number {
                continue;
            }
            let (of, this) = attribute.pair()?;
            if of == symbol && value.replace(this).is_some() {
                return Err(attribute.wrong("for the second time"));
            }
        }
        Ok(value)
    }

    fn kernel(&self, name: &'a str, code: &Section<'a>) -> Result<'a, Kernel<'a>> {
        let wrong = |what| Refused::Named(what, name);
        if code.size == 0 || !code.size.is_multiple_of(regs::CODE_ALIGN) {
            return Err(wrong("its code is not a multiple of 128 bytes"));
        }
        let symbol = code.info % (1 << regs::CODE_REGISTERS_SHIFT);
        let registers = code.info >> regs::CODE_REGISTERS_SHIFT;
        let its_own = self.symbol(symbol.into());
        if !its_own.is_some_and(|(its, kind, ..)| its == name && kind == regs::SYMBOL_KERNEL) {
            return Err(wrong("its code belongs to another symbol"));
        }
        if registers == 0 || registers == regs::MOST_REGISTERS {
            return Err(wrong("no such number of registers"));
        }
        if self.common(regs::ATTRIBUTE_REGISTERS, symbol)? != Some(registers) {
            return Err(wrong("two different numbers of registers"));
        }
        for attribute in [regs::ATTRIBUTE_FRAME, regs::ATTRIBUTE_STACK] {
            if self.common(attribute, symbol)? != Some(0) {
                return Err(wrong("nothing says that it needs no stack"));
            }
        }
        let bank = self.find(BANK, name)?;
        let bank = bank.ok_or(wrong("its constant bank is missing"))?;
        if !bank.bytes.all_zero() {
            return Err(wrong("its constant bank is not empty"));
        }
        let parameters = self.parameters(name, code, &bank)?;
        let shared = self.find(SHARED, name)?.map_or(0, |section| section.size);
        // At most 5 bits were let through.
        let barriers = (code.flags >> regs::CODE_BARRIERS_SHIFT) as u32;
        let kernel = Kernel {
            name,
            code: code.bytes.0,
            registers,
            barriers,
            shared: shared
                .try_into()
                .map_err(|_| wrong("too much shared memory"))?,
            parameters,
        };
        if u64::from(kernel.bank_bytes()) != bank.size {
            return Err(wrong("its parameters do not end with its constant bank"));
        }
        Ok(kernel)
    }

    /// The parameters, from the kernel's own attributes.
    fn parameters(
        &self,
        name: &'a str,
        code: &Section<'a>,
        bank: &Section<'a>,
    ) -> Result<'a, [Option<Kind>; MOST_PARAMETERS]> {
        /// Those that come once, and what must be there of them.
        const ONCE: [u32; 8] = [
            regs::ATTRIBUTE_FIXES,
            regs::ATTRIBUTE_VERSION,
            regs::ATTRIBUTE_SPARSE_FIX,
            regs::ATTRIBUTE_BANK,
            regs::ATTRIBUTE_PARAMETERS_BYTES,
            regs::ATTRIBUTE_MOST_REGISTERS,
            regs::ATTRIBUTE_ENDS,
            regs::ATTRIBUTE_CALL_STACK,
        ];
        const NEEDED: usize = 7;
        const OTHER: &str = "another value than ours have";
        let own = self.find(ATTRIBUTES, name)?;
        let own = own.ok_or(Refused::Named("its attributes are missing", name))?;
        let bank_bytes = bank
            .size
            .checked_sub(regs::BANK_PARAMETERS_AT.into())
            .filter(|bytes| *bytes <= u64::from(u16::MAX))
            .ok_or(Refused::Named("a constant bank of another length", name))?;
        let mut seen = [false; ONCE.len()];
        let mut found: [Option<(u32, Kind)>; MOST_PARAMETERS] = [None; MOST_PARAMETERS];
        for attribute in Attributes::of(&own) {
            let attribute = attribute?;
            let (stored, number) = attribute.key();
            let good = match (stored, number) {
                (regs::STORED_BEHIND, regs::ATTRIBUTE_FIXES) => {
                    attribute.one()? == regs::KNOWN_FIXES
                }
                (regs::STORED_BEHIND, regs::ATTRIBUTE_VERSION) => {
                    attribute.one()? == regs::KERNELS_VERSION
                }
                (regs::STORED_NOWHERE, regs::ATTRIBUTE_SPARSE_FIX) => attribute.short == 0,
                (regs::STORED_BEHIND, regs::ATTRIBUTE_BANK) => {
                    let (symbol, place) = attribute.pair()?;
                    let symbol = self.symbol(symbol.into());
                    let of_bank = symbol.is_some_and(|(_, kind, section, ..)| {
                        kind == regs::SYMBOL_SECTION && section == bank.number
                    });
                    let wanted = u64::from(regs::BANK_PARAMETERS_AT) | bank_bytes << 16;
                    of_bank && u64::from(place) == wanted
                }
                (regs::STORED_IN_HEADER, regs::ATTRIBUTE_PARAMETERS_BYTES) => {
                    u64::from(attribute.short) == bank_bytes
                }
                (regs::STORED_IN_HEADER, regs::ATTRIBUTE_MOST_REGISTERS) => {
                    u32::from(attribute.short) == regs::MOST_REGISTERS
                }
                (regs::STORED_BEHIND, regs::ATTRIBUTE_ENDS) => {
                    // Where it ends, each time an instruction of the code.
                    let mut ends = attribute.words();
                    ends.all(|end| {
                        u64::from(end) < code.size && end.is_multiple_of(regs::INSTRUCTION_BYTES)
                    }) && !attribute.behind.is_empty()
                        && attribute.behind.len().is_multiple_of(4)
                }
                (regs::STORED_BEHIND, regs::ATTRIBUTE_CALL_STACK) => {
                    if attribute.one()? != 0 {
                        return Err(attribute.wrong("a kernel that needs a stack"));
                    }
                    true
                }
                (regs::STORED_BEHIND, regs::ATTRIBUTE_PARAMETER) => {
                    let (which, at, kind) = attribute.parameter()?;
                    let place = found.get_mut(which);
                    let place = place.ok_or(attribute.wrong("too many parameters"))?;
                    if place.replace((at, kind)).is_some() {
                        return Err(attribute.wrong("a parameter for the second time"));
                    }
                    continue;
                }
                _ => return Err(attribute.unknown()),
            };
            if !good {
                return Err(attribute.wrong(OTHER));
            }
            for (_, seen) in ONCE.iter().zip(&mut seen).filter(|(o, _)| **o == number) {
                if core::mem::replace(seen, true) {
                    return Err(attribute.wrong("for the second time"));
                }
            }
        }
        if seen.iter().take(NEEDED).any(|seen| !seen) {
            return Err(Refused::Named("one of its attributes is missing", name));
        }
        // One behind the other, and none after a gap in their numbers.
        let mut parameters = [None; MOST_PARAMETERS];
        let mut end = 0;
        for (into, found) in parameters.iter_mut().zip(found) {
            match found {
                None => end = u32::MAX,
                Some((at, kind)) if at == end && end.is_multiple_of(kind.bytes()) => {
                    *into = Some(kind);
                    end += kind.bytes();
                }
                Some(_) => return Err(Refused::Named("its parameters have gaps", name)),
            }
        }
        Ok(parameters)
    }
}

/// One attribute: how its value is stored, its number, two bytes that are the
/// value or its length, and what is behind them.
#[derive(Clone, Copy)]
struct Attribute<'a> {
    of: &'a str,
    stored: u8,
    number: u8,
    short: u16,
    behind: &'a [u8],
}

impl<'a> Attribute<'a> {
    const fn key(&self) -> (u32, u32) {
        (self.stored as u32, self.number as u32)
    }

    const fn wrong(&self, what: &'static str) -> Refused<'a> {
        Refused::Attribute(what, self.of, self.stored, self.number)
    }

    const fn unknown(&self) -> Refused<'a> {
        self.wrong("an attribute that we do not know")
    }

    fn words(&self) -> impl Iterator<Item = u32> + 'a {
        let words = self.behind.chunks_exact(4);
        words.map(|word| word.iter().rev().fold(0, |all, b| all << 8 | u32::from(*b)))
    }

    fn exactly<const N: usize>(&self) -> Result<'a, [u32; N]> {
        let mut all = [0; N];
        if self.behind.len() != N * 4 {
            return Err(self.wrong("another length than ours have"));
        }
        for (into, word) in all.iter_mut().zip(self.words()) {
            *into = word;
        }
        Ok(all)
    }

    fn one(&self) -> Result<'a, u32> {
        self.exactly().map(|[one]| one)
    }

    /// A symbol, and a value for it.
    fn pair(&self) -> Result<'a, (u32, u32)> {
        self.exactly().map(|[symbol, value]| (symbol, value))
    }

    /// Which parameter, where behind the first, and what it is.
    fn parameter(&self) -> Result<'a, (usize, u32, Kind)> {
        let [index, place, form] = self.exactly()?;
        let kind = match form {
            regs::PARAMETER_ADDRESS => Kind::Address,
            regs::PARAMETER_NUMBER => Kind::Number,
            _ => return Err(self.wrong("a kind of parameter that we do not know")),
        };
        if index != 0 {
            return Err(self.wrong("another index than ours have"));
        }
        Ok((place as usize % (1 << 16), place >> 16, kind))
    }
}

/// Reads the attributes of a section one by one. Ends after an error.
struct Attributes<'a> {
    of: &'a str,
    rest: Option<&'a [u8]>,
}

impl<'a> Attributes<'a> {
    const fn of(section: &Section<'a>) -> Self {
        Self {
            of: section.name,
            rest: Some(section.bytes.0),
        }
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = Result<'a, Attribute<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.rest.take().filter(|rest| !rest.is_empty())?;
        let cut = Refused::Named("an attribute that is cut off", self.of);
        let Some(([stored, number, low, high], behind)) = rest.split_first_chunk() else {
            return Some(Err(cut));
        };
        let short = u16::from_le_bytes([*low, *high]);
        let length = match u32::from(*stored) {
            regs::STORED_BEHIND => short.into(),
            regs::STORED_NOWHERE | regs::STORED_IN_HEADER => 0,
            _ => {
                let what = "an attribute that we do not know";
                return Some(Err(Refused::Attribute(what, self.of, *stored, *number)));
            }
        };
        let Some((behind, rest)) = behind.split_at_checked(length) else {
            return Some(Err(cut));
        };
        self.rest = Some(rest);
        Some(Ok(Attribute {
            of: self.of,
            stored: *stored,
            number: *number,
            short,
            behind,
        }))
    }
}
