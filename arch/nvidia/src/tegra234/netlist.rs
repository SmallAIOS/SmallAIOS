// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! NVIDIA's netlist file: the four lists of registers that step 3 writes.
//!
//! The file's checksum was compared before, and that is what says *which*
//! values are written. This is the second fence: the file must have exactly
//! the form of the one we know, and every address of the lists must be a
//! register that such a list may write. **All of it is checked before the
//! first write.** Of most of these registers nobody outside NVIDIA knows the
//! meaning, so order and repeats stay as they are.
//!
//! Regions 0 to 3 are the programs of FECS and GPCCS, for step 4: bytes, and
//! no way to read them as registers and values. The other regions are only
//! counted. Some hold numbers that look like addresses and are none, so there
//! is no way to get at them here.

use core::fmt;

use super::regs::{self, Block, List};

/// Why the file is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Length(usize),
    Version(u32),
    Regions(u32),
    /// The row of the table, and what is wrong there.
    Row(usize, &'static str),
    /// A byte between regions or at the end is not zero.
    Gap(usize),
    /// List and entry.
    Address(u32, usize),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(length) => {
                write!(f, "{length} bytes long, wanted {}", regs::NETLIST_BYTES)
            }
            Self::Version(version) => {
                write!(f, "version {version}, wanted {}", regs::NETLIST_VERSION)
            }
            Self::Regions(count) => {
                write!(f, "{count} regions, wanted {}", regs::NETLIST_REGIONS)
            }
            Self::Row(row, why) => write!(f, "row {row} of its table: {why}"),
            Self::Gap(at) => write!(f, "byte {at} belongs to no region and is not 0"),
            Self::Address(list, entry) => write!(
                f,
                "list {list}, entry {entry}: not a register that this list may write"
            ),
        }
    }
}

/// A checked list of register writes. Only [`Netlist::parse`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct RegisterList<'a> {
    known: &'static List,
    entries: &'a [u8],
}

/// The two parts of a program for one of the graphics engine's own cores.
#[derive(Debug, Clone, Copy)]
pub struct Program<'a> {
    pub code: &'a [u8],
    pub data: &'a [u8],
}

/// What step 4 needs of the file.
#[derive(Debug, Clone, Copy)]
pub struct Programs<'a> {
    pub fecs: Program<'a>,
    pub gpccs: Program<'a>,
}

/// Bytes of the regions with the programs, by number.
const PROGRAM_BYTES: [usize; 4] = [
    regs::FECS_DATA_BYTES,
    regs::FECS_CODE_BYTES,
    regs::GPCCS_DATA_BYTES,
    regs::GPCCS_CODE_BYTES,
];

/// The file's lists, in the order in which they are written, and its programs.
#[derive(Debug)]
pub struct Netlist<'a> {
    pub lists: [RegisterList<'a>; regs::LISTS.len()],
    pub programs: Programs<'a>,
}

/// The little-endian word at a byte.
pub(super) fn word(file: &[u8], at: usize) -> Option<u32> {
    let bytes = file.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn within(blocks: &[Block], address: u32) -> bool {
    blocks
        .iter()
        .any(|(first, last)| (*first..=*last).contains(&address))
}

impl RegisterList<'_> {
    pub const fn id(&self) -> u32 {
        self.known.id
    }

    /// The number of writes.
    pub const fn count(&self) -> usize {
        self.entries.len() / regs::NETLIST_ENTRY as usize
    }

    /// Address and value of one write. `None` behind the end, and for an
    /// address that this list may not write: memory can change after a check.
    pub fn get(&self, entry: usize) -> Option<(u32, u32)> {
        let at = entry.checked_mul(regs::NETLIST_ENTRY as usize)?;
        let address = word(self.entries, at)?;
        let value = word(self.entries, at.checked_add(4)?)?;
        self.may_write(address).then_some((address, value))
    }

    fn may_write(&self, address: u32) -> bool {
        address.is_multiple_of(4)
            && within(self.known.blocks, address)
            && !within(regs::DENIED, address)
    }

    /// The first write to this address.
    pub fn position(&self, address: u32) -> Option<usize> {
        (0..self.count()).find(|entry| self.get(*entry).is_some_and(|(a, _)| a == address))
    }
}

impl<'a> Netlist<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self, Refusal> {
        if file.len() as u64 != regs::NETLIST_BYTES {
            return Err(Refusal::Length(file.len()));
        }
        let field = |at| word(file, at).ok_or(Refusal::Length(file.len()));
        let version = field(0)?;
        if version != regs::NETLIST_VERSION {
            return Err(Refusal::Version(version));
        }
        let count = field(4)?;
        if count != regs::NETLIST_REGIONS {
            return Err(Refusal::Regions(count));
        }

        let mut lists = regs::LISTS.each_ref().map(|known| RegisterList {
            known,
            entries: &[],
        });
        let mut programs: [&[u8]; PROGRAM_BYTES.len()] = [&[]; PROGRAM_BYTES.len()];
        let mut seen = 0u64;
        // The first byte behind what is accounted for.
        let mut end = regs::NETLIST_HEADER as usize + count as usize * regs::NETLIST_ROW as usize;
        for row in 0..count as usize {
            let wrong = |why| Refusal::Row(row, why);
            let at = regs::NETLIST_HEADER as usize + row * regs::NETLIST_ROW as usize;
            let [id, size, offset] = [field(at)?, field(at + 4)?, field(at + 8)?];
            // As many rows as numbers, none unknown and none twice: so none
            // is missing.
            let bit = 1u64.checked_shl(id).unwrap_or(0);
            if regs::NETLIST_IDS & bit == 0 {
                return Err(wrong("an unknown region"));
            }
            if seen & bit != 0 {
                return Err(wrong("a region that was there before"));
            }
            seen |= bit;
            // Only regions of single words are never empty.
            let whole = if regs::NETLIST_WORD_IDS & bit != 0 {
                size != 0 && size.is_multiple_of(4)
            } else if regs::NETLIST_PAIR_IDS & bit != 0 {
                size.is_multiple_of(8)
            } else {
                size.is_multiple_of(12)
            };
            if !whole {
                return Err(wrong("the region's size is not that of whole entries"));
            }
            let start = skip_gap(file, end)?;
            if offset as usize != start {
                return Err(wrong("the region does not follow the one before"));
            }
            end = start
                .checked_add(size as usize)
                .filter(|end| *end <= file.len())
                .ok_or(wrong("the region is longer than the file"))?;
            for list in lists.iter_mut().filter(|list| list.known.id == id) {
                if size != list.known.bytes {
                    return Err(wrong("a register list of another length"));
                }
                list.entries = &file[start..end];
            }
            if let Some(program) = programs.get_mut(id as usize) {
                if size as usize != PROGRAM_BYTES[id as usize] {
                    return Err(wrong("a program of another length"));
                }
                *program = &file[start..end];
            }
        }
        if skip_gap(file, end)? != file.len() {
            return Err(Refusal::Gap(end));
        }
        for list in &lists {
            if let Some(entry) = (0..list.count()).find(|entry| list.get(*entry).is_none()) {
                return Err(Refusal::Address(list.id(), entry));
            }
        }
        let [fecs_data, fecs_code, gpccs_data, gpccs_code] = programs;
        Ok(Self {
            lists,
            programs: Programs {
                fecs: Program {
                    code: fecs_code,
                    data: fecs_data,
                },
                gpccs: Program {
                    code: gpccs_code,
                    data: gpccs_data,
                },
            },
        })
    }

    /// The number of writes in all lists.
    pub fn count(&self) -> usize {
        self.lists.iter().map(RegisterList::count).sum()
    }
}

/// Where the next region begins if one ends at `end`. What lies between must
/// be zero.
fn skip_gap(file: &[u8], end: usize) -> Result<usize, Refusal> {
    let next = end.next_multiple_of(regs::NETLIST_ALIGN as usize);
    match (end..next).find(|at| file.get(*at) != Some(&0)) {
        Some(at) => Err(Refusal::Gap(at)),
        None => Ok(next),
    }
}

#[cfg(test)]
pub(super) mod tests {
    extern crate std;

    use super::*;
    use alloc::{vec, vec::Vec};

    /// The regions of the known file, number and bytes: see the list in
    /// `sources.md`. The order of those that no list is in is not the file's.
    const REGIONS: [(u32, usize); 49] = [
        (1, 35072),
        (0, 5632),
        (3, 20224),
        (2, 4096),
        (4, 7480),
        (28, 176),
        (34, 804),
        (5, 6732),
        (48, 1064),
        (49, 2960),
        (50, 600),
        (51, 32),
        (7, 13608),
        (36, 1836),
        (37, 1068),
        (38, 96),
        (39, 1788),
        (40, 660),
        (41, 48),
        (44, 1440),
        (45, 0),
        (11, 684),
        (42, 0),
        (43, 720),
        (12, 492),
        (13, 240),
        (14, 72),
        (20, 48),
        (21, 9372),
        (22, 3912),
        (26, 72),
        (23, 12492),
        (24, 96),
        (25, 96),
        (35, 192),
        (29, 96),
        (30, 672),
        (55, 36),
        (52, 156),
        (53, 72),
        (54, 204),
        (31, 48),
        (32, 48),
        (57, 60),
        (58, 60),
        (15, 4),
        (16, 4),
        (17, 4),
        (18, 4),
    ];
    const TABLE_END: usize = 596;

    /// Every address that a list may write.
    fn permitted(list: &List) -> Vec<u32> {
        list.blocks
            .iter()
            .flat_map(|(first, last)| (*first..=*last).step_by(4))
            .filter(|a| {
                !regs::DENIED
                    .iter()
                    .any(|(first, last)| first <= a && a <= last)
            })
            .collect()
    }

    /// Invented writes for a list, some to the same register as before.
    pub fn entries(list: &List) -> Vec<(u32, u32)> {
        let all = permitted(list);
        (0..list.bytes / 8)
            .map(|i| {
                let place = if i % 10 == 9 { i - 1 } else { i };
                let address = all[place as usize * 7 % all.len()];
                (address, (i + 1).wrapping_mul(0x9e37_79b1) ^ list.id)
            })
            .collect()
    }

    /// A file of the right form with these regions. Everything in it is
    /// invented; no byte is from NVIDIA's.
    fn build(regions: &[(u32, usize)]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut content = vec![0u8; TABLE_END];
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&(regions.len() as u32).to_le_bytes());
        for (id, size) in regions {
            content.resize(content.len().next_multiple_of(8), 0);
            for word in [*id, *size as u32, content.len() as u32] {
                file.extend_from_slice(&word.to_le_bytes());
            }
            match regs::LISTS.iter().find(|list| list.id == *id) {
                Some(list) => {
                    for (address, value) in entries(list) {
                        content.extend_from_slice(&address.to_le_bytes());
                        content.extend_from_slice(&value.to_le_bytes());
                    }
                }
                None => content.extend((0..*size).map(|i| (i as u8) | 0x80)),
            }
        }
        content.resize(content.len().next_multiple_of(8), 0);
        content[..file.len()].copy_from_slice(&file);
        content
    }

    pub fn good() -> Vec<u8> {
        build(&REGIONS)
    }

    fn row(id: u32) -> usize {
        REGIONS.iter().position(|(known, _)| *known == id).unwrap()
    }

    /// Where a field of the table is: 0 the number, 1 the size, 2 the offset.
    fn field(row: usize, field: usize) -> usize {
        8 + 12 * row + 4 * field
    }

    fn read(file: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(file[at..at + 4].try_into().unwrap())
    }

    pub fn write(file: &mut [u8], at: usize, value: u32) {
        file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Where an entry of a list is in the file.
    pub fn entry(file: &[u8], list: u32, entry: usize) -> usize {
        read(file, field(row(list), 2)) as usize + 8 * entry
    }

    /// A few numbers without a pattern, always the same.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as usize % end
        }
    }

    /// Whatever was accepted hands out nothing that is not permitted.
    fn all_permitted(netlist: &Netlist<'_>) {
        for (list, known) in netlist.lists.iter().zip(&regs::LISTS) {
            assert_eq!(list.count(), known.bytes as usize / 8);
            for i in 0..list.count() {
                let (address, _) = list.get(i).unwrap();
                assert!(permitted(known).contains(&address));
            }
            assert_eq!(list.get(list.count()), None);
            assert_eq!(list.get(usize::MAX), None);
        }
    }

    #[test]
    fn a_good_file_gives_its_lists_as_they_are() {
        let file = good();
        assert_eq!(file.len(), 136_048);
        let netlist = Netlist::parse(&file).unwrap();
        assert_eq!(netlist.lists.each_ref().map(|l| l.id()), [48, 49, 50, 51]);
        assert_eq!(
            netlist.lists.each_ref().map(|l| l.count()),
            [133, 370, 75, 4]
        );
        assert_eq!(netlist.count(), 582);
        for (list, known) in netlist.lists.iter().zip(&regs::LISTS) {
            let got: Vec<_> = (0..list.count()).map(|i| list.get(i).unwrap()).collect();
            assert_eq!(got, entries(known));
        }
        all_permitted(&netlist);
        let (address, _) = netlist.lists[1].get(9).unwrap();
        assert_eq!(netlist.lists[1].position(address), Some(8));
        assert_eq!(netlist.lists[1].position(0x409000), None);
    }

    #[test]
    fn every_cut_and_every_longer_file_is_refused() {
        let mut file = good();
        for length in 0..file.len() {
            assert_eq!(
                Netlist::parse(&file[..length]).unwrap_err(),
                Refusal::Length(length)
            );
        }
        file.push(0);
        assert!(Netlist::parse(&file).is_err());
    }

    #[test]
    fn every_changed_bit_of_header_table_and_gaps_is_refused() {
        let mut file = good();
        let mut gaps: Vec<usize> = (0..TABLE_END).collect();
        let mut end = TABLE_END;
        for row in 0..REGIONS.len() {
            let start = read(&file, field(row, 2)) as usize;
            gaps.extend(end..start);
            end = start + REGIONS[row].1;
        }
        gaps.extend(end..file.len());
        assert_eq!(gaps.len() - TABLE_END, 20 * 4);
        for at in gaps {
            for bit in 0..8 {
                file[at] ^= 1 << bit;
                assert!(Netlist::parse(&file).is_err(), "bit {bit} of byte {at}");
                file[at] ^= 1 << bit;
            }
        }
        assert!(Netlist::parse(&file).is_ok());
    }

    #[test]
    fn a_table_that_lies_is_refused() {
        let good = good();
        let with = |changes: &[(usize, u32)]| {
            let mut file = good.clone();
            for (at, value) in changes {
                write(&mut file, *at, *value);
            }
            Netlist::parse(&file).unwrap_err()
        };
        let row_of = |id| row(id);
        assert_eq!(with(&[(0, 1)]), Refusal::Version(1));
        for count in [0, 48, 50, u32::MAX] {
            assert_eq!(with(&[(4, count)]), Refusal::Regions(count));
        }
        // Region 6 instead of another, unknown ones, and one twice.
        for id in [6, 8, 56, 63, 64, 64 + 48, u32::MAX] {
            assert_eq!(
                with(&[(field(3, 0), id)]),
                Refusal::Row(3, "an unknown region")
            );
        }
        let last = row_of(18);
        assert_eq!(
            with(&[(field(last, 0), 48)]),
            Refusal::Row(last, "a region that was there before")
        );
        // Offsets: in the table, on another region, with a hole, far away.
        let list = row_of(48);
        let offset = read(&good, field(list, 2));
        for wrong in [
            0,
            8,
            592,
            offset - 8,
            offset + 8,
            offset + 1,
            u32::MAX,
            u32::MAX - 7,
        ] {
            assert_eq!(
                with(&[(field(list, 2), wrong)]),
                Refusal::Row(list, "the region does not follow the one before")
            );
        }
        for wrong in [1056, 1072, 0] {
            assert_eq!(
                with(&[(field(list, 1), wrong)]),
                Refusal::Row(list, "a register list of another length")
            );
        }
        for (region, bytes) in [(0, 5632), (1, 35_072), (2, 4096), (3, 20_224)] {
            for wrong in [bytes - 4, bytes + 4] {
                assert_eq!(
                    with(&[(field(row_of(region), 1), wrong)]),
                    Refusal::Row(row_of(region), "a program of another length")
                );
            }
        }
        for (region, wrong) in [(48, 1068), (18, 0), (18, 6), (4, 7484), (5, 1)] {
            assert_eq!(
                with(&[(field(row_of(region), 1), wrong)]),
                Refusal::Row(
                    row_of(region),
                    "the region's size is not that of whole entries"
                )
            );
        }
        for wrong in [u32::MAX - 7, 136_048] {
            assert_eq!(
                with(&[(field(list, 1), wrong)]),
                Refusal::Row(list, "the region is longer than the file")
            );
        }
        // Two lists that change places in the table are still told apart.
        let mut regions = REGIONS;
        regions.swap(row_of(48), row_of(49));
        let swapped = build(&regions);
        assert_eq!(Netlist::parse(&swapped).unwrap().lists[0].id(), 48);
        // One region less, and the length made up by another.
        let mut fewer: Vec<_> = REGIONS.into();
        fewer.remove(row_of(45));
        fewer[0].1 += 16;
        assert_eq!(
            Netlist::parse(&build(&fewer)[..136_048]).unwrap_err(),
            Refusal::Regions(48)
        );
    }

    #[test]
    fn each_address_outside_the_blocks_is_refused_wherever_it_is() {
        let mut file = good();
        for list in &regs::LISTS {
            let last = list.bytes as usize / 8 - 1;
            let mut wrong = vec![0, 0x20c, 0x409100, 0x1103c0, 0xff_fffc, u32::MAX];
            for (first, end) in list.blocks {
                wrong.extend([first - 4, end + 1, first + 1, first + 2, first + 3]);
            }
            for (first, end) in regs::DENIED {
                wrong.extend([*first, end & !3]);
            }
            let fine = permitted(list);
            wrong.retain(|address| !fine.contains(address));
            for at in [0, 1, last / 2, last] {
                let place = entry(&file, list.id, at);
                let before = read(&file, place);
                for address in &wrong {
                    write(&mut file, place, *address);
                    assert_eq!(
                        Netlist::parse(&file).unwrap_err(),
                        Refusal::Address(list.id, at),
                        "{address:#x}"
                    );
                }
                write(&mut file, place, before);
            }
        }
        assert!(Netlist::parse(&file).is_ok());
    }

    /// What is refused lies inside the blocks, so the blocks alone would let
    /// it through: these are the addresses of memory.
    #[test]
    fn the_denied_registers_win_over_the_blocks() {
        let inside = |address: u32| {
            regs::LISTS
                .iter()
                .any(|list| list.blocks.iter().any(|b| b.0 <= address && address <= b.1))
        };
        let single: Vec<_> = regs::DENIED.iter().filter(|b| b.1 - b.0 == 3).collect();
        assert_eq!(single.len(), 13);
        for (first, _) in &single {
            assert!(inside(*first), "{first:#x}");
        }
        for (first, last) in regs::DENIED.iter().filter(|b| b.1 - b.0 > 3) {
            for address in (*first..=*last).step_by(4) {
                assert!(!inside(address), "{address:#x}");
            }
        }
    }

    /// The checksum is what pins the values. Here only the form counts.
    #[test]
    fn nothing_random_gets_an_address_through() {
        let mut dice = Dice(0x1234_5678_9abc_def1);
        let good = good();
        let mut accepted = 0;
        for round in 0..20_000 {
            let mut file = good.clone();
            // The table, the lists, or anywhere.
            let lists = entry(&good, 48, 0)..entry(&good, 51, 4);
            for _ in 0..=dice.below(4) {
                let at = match round % 3 {
                    0 => dice.below(TABLE_END),
                    1 => lists.start + dice.below(lists.len()),
                    _ => dice.below(file.len()),
                };
                file[at] = dice.below(256) as u8;
            }
            if let Ok(netlist) = Netlist::parse(&file) {
                accepted += 1;
                if round % 3 == 1 && accepted % 50 == 0 {
                    all_permitted(&netlist);
                }
            }
        }
        assert!(accepted > 1000);
        // Nothing but noise, also behind a good table.
        for keep in [0, 8, TABLE_END] {
            for _ in 0..200 {
                let mut file = good.clone();
                for byte in &mut file[keep..] {
                    *byte = dice.below(256) as u8;
                }
                assert!(Netlist::parse(&file).is_err());
            }
        }
    }

    #[test]
    fn an_entry_that_changes_later_is_not_handed_out() {
        let known = &regs::LISTS[3];
        let mut entries = vec![0; 32];
        write(&mut entries, 0, 0x418100);
        write(&mut entries, 8, 0x4181d8);
        write(&mut entries, 16, 0x409100);
        write(&mut entries, 24, 0x419801);
        let list = RegisterList {
            known,
            entries: &entries,
        };
        assert_eq!(list.get(0), Some((0x418100, 0)));
        for i in 1..5 {
            assert_eq!(list.get(i), None);
        }
    }

    /// The owner's own file. Not in the repository, so not in CI:
    /// `ORIN_GPU_NETLIST=<file> cargo test … -- --ignored the_real_file`.
    /// Says only counts, also when it fails.
    #[test]
    #[ignore = "needs NVIDIA's file, named by ORIN_GPU_NETLIST"]
    fn the_real_file_is_accepted() {
        let path = std::env::var_os("ORIN_GPU_NETLIST").expect("ORIN_GPU_NETLIST names the file");
        let mut file = std::fs::read(path).expect("the file can be read");
        let counts = |file: &[u8]| {
            Netlist::parse(file)
                .map(|n| (n.lists.map(|l| l.count()), n.count()))
                .ok()
        };
        assert!(counts(&file) == Some(([133, 370, 75, 4], 582)), "refused");
        all_permitted(&Netlist::parse(&file).ok().unwrap());
        let mut refused = 0;
        for at in 0..TABLE_END {
            for bit in 0..8 {
                file[at] ^= 1 << bit;
                refused += u32::from(counts(&file).is_none());
                file[at] ^= 1 << bit;
            }
        }
        assert!(refused == 4768, "{refused} of 4768 changes refused");
        for length in 0..file.len() {
            assert!(counts(&file[..length]).is_none(), "{length}");
        }
        std::println!("lists 133 + 370 + 75 + 4 = 582, all addresses permitted");
    }
}
