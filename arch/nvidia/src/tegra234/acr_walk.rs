// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads the finished image for NVIDIA's signed loader (ACR) from memory, as
//! ACR will, and says whether every byte is right.
//!
//! It gets no value from `acr_image.rs` and shares none with it but the
//! firmware files: it states each field's place itself, in decimal, as
//! `sources.md` of OpenSpec `orin-ga10b-compute-v1` has it, and follows the
//! offsets and addresses that it finds. So a slip in the one is not repeated
//! in the other.
//!
//! It goes through the image from the first byte to the last. What lies
//! between two things must be zero, and after the last one, too: so each byte
//! has a meaning that was looked at, or is zero.
//!
//! [`Walked`] is the only thing that the start of ACR accepts, and holds the
//! memory: nothing can write it from then on.

use core::fmt;

use super::acr_files::{Falcon, Files, Pmu};
use super::acr_image::Pieces;
use super::netlist::word;
use super::region::View;

/// What is wrong, and at which byte of which piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wrong {
    piece: &'static str,
    at: usize,
    what: &'static str,
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, byte {}: {}", self.piece, self.at, self.what)
    }
}

/// First byte, and first byte after it, of the protected memory.
pub type Bounds = (u64, u64);

/// The three pieces, checked.
#[derive(Debug)]
pub struct Walked {
    pieces: Pieces,
}

impl Walked {
    /// Read everything and compare it. Clean and invalidate the pieces before,
    /// so that this sees what the GPU will.
    pub fn check(pieces: Pieces, files: &Files<'_>, wpr1: Bounds) -> Result<Self, Wrong> {
        let walked = Self { pieces };
        walked.again(files, wpr1, &mut || ())?;
        Ok(walked)
    }

    /// The same once more, for after ACR has run. Calls `between` before each
    /// part: a part takes less than a millisecond.
    pub fn again(
        &self,
        files: &Files<'_>,
        wpr1: Bounds,
        between: &mut dyn FnMut(),
    ) -> Result<(), Wrong> {
        let Pieces {
            image,
            pmu_descriptor,
            descriptor,
        } = &self.pieces;
        let found = Found {
            image: image.view(),
            pmu_descriptor: pmu_descriptor.view(),
            descriptor: descriptor.view(),
            addresses: self.pieces.each().map(|piece| piece.address()),
        };
        walk(&found, files, wpr1, between)
    }

    pub const fn pieces(&self) -> &Pieces {
        &self.pieces
    }

    /// Where ACR finds its descriptor, which names all the rest.
    pub const fn descriptor(&self) -> u64 {
        self.pieces.descriptor.address()
    }

    /// The state of the three programs in our copy of the image: 1 as we left
    /// them. Whether ACR writes it back is not known.
    pub fn states(&self) -> [u32; 3] {
        let image = self.pieces.image.view();
        [20, 44, 68].map(|at| image.word(at).unwrap_or(0))
    }
}

/// What ACR will find, and where: image, copy of the PMU's descriptor, and its
/// own descriptor.
struct Found<'a> {
    image: View<'a>,
    pmu_descriptor: View<'a>,
    descriptor: View<'a>,
    addresses: [u64; 3],
}

/// One piece, gone through from its start.
struct Walk<'a> {
    piece: &'static str,
    view: View<'a>,
    /// All before this was looked at.
    at: usize,
}

impl Walk<'_> {
    fn wrong(&self, at: usize, what: &'static str) -> Wrong {
        let piece = self.piece;
        Wrong { piece, at, what }
    }

    fn demand(&self, right: bool, at: usize, what: &'static str) -> Result<(), Wrong> {
        if right {
            Ok(())
        } else {
            Err(self.wrong(at, what))
        }
    }

    /// The next word.
    fn word(&mut self) -> Result<u32, Wrong> {
        let cut = self.wrong(self.at, "it is cut off");
        let word = self.view.word(self.at).ok_or(cut)?;
        self.at += 4;
        Ok(word)
    }

    /// The next words must be these.
    fn words(&mut self, wanted: &[u32], what: &'static str) -> Result<(), Wrong> {
        for word in wanted {
            let at = self.at;
            let right = self.word()? == *word;
            self.demand(right, at, what)?;
        }
        Ok(())
    }

    fn address(&mut self) -> Result<u64, Wrong> {
        let low = self.word()?;
        Ok(u64::from(self.word()?) << 32 | u64::from(low))
    }

    /// The bytes at `at` must be these. Does not go on.
    fn same(&self, at: usize, wanted: &[u8], what: &'static str) -> Result<(), Wrong> {
        match self.view.difference(at, wanted) {
            Some(at) => Err(self.wrong(at, what)),
            None => Ok(()),
        }
    }

    /// The next bytes must be these.
    fn bytes(&mut self, wanted: &[u8], what: &'static str) -> Result<(), Wrong> {
        self.same(self.at, wanted, what)?;
        self.at += wanted.len();
        Ok(())
    }

    /// All up to `end` must be zero.
    fn zeros(&mut self, end: usize, what: &'static str) -> Result<(), Wrong> {
        self.demand(self.at <= end, self.at, "two things overlap")?;
        if let Some(at) = self.view.not_zero(self.at..end) {
            return Err(self.wrong(at, what));
        }
        self.at = end;
        Ok(())
    }

    /// Go on at the next multiple of `align`, which is where `start` must be.
    fn go_to(&mut self, start: u32, align: usize, what: &'static str) -> Result<(), Wrong> {
        let next = self.at.next_multiple_of(align);
        self.demand(start as usize == next, self.at, what)?;
        self.zeros(next, "a gap is not zero")
    }
}

const GAP: &str = "bytes that should be zero";

fn walk(
    found: &Found<'_>,
    files: &Files<'_>,
    wpr1: Bounds,
    between: &mut dyn FnMut(),
) -> Result<(), Wrong> {
    let mut image = Walk {
        piece: "image",
        view: found.image,
        at: 0,
    };
    // Its list: PMU, GPCCS, FECS, end.
    let mut headers = [0; 3];
    let signatures = [
        (13, 0, files.pmu.signature),
        (3, 1, files.gpccs.signature),
        (2, 1, files.fecs.signature),
    ];
    for (header, (id, later, signature)) in headers.iter_mut().zip(signatures) {
        image.words(&[id], "another program")?;
        *header = image.word()?;
        image.words(&[1], "it is not the GSP that starts it")?;
        image.words(&[later], "ACR would start it itself, or not start it")?;
        let version = word(signature, 2176).ok_or(image.wrong(image.at, "no version"))?;
        image.words(&[version], "not the version of its signature")?;
        image.words(&[1], "its state is not 'to be copied'")?;
    }
    image.words(&[u32::MAX, 0, 0, 0, 0, 0], "the list does not end")?;

    between();
    image.go_to(headers[0], 256, "the PMU's header is elsewhere")?;
    walk_pmu(&mut image, &files.pmu)?;
    between();
    image.go_to(headers[1], 256, "GPCCS's header is elsewhere")?;
    walk_falcon(&mut image, &files.gpccs, 14_336, 8, wpr1)?;
    between();
    image.go_to(headers[2], 256, "FECS's header is elsewhere")?;
    walk_falcon(&mut image, &files.fecs, 40_448, 0, wpr1)?;
    let length = image.at;
    image.demand(length == 266_496, length, "another length than known")?;
    let fits = length as u64 <= wpr1.1.saturating_sub(wpr1.0);
    image.demand(fits, length, "it is longer than the protected memory")?;
    image.zeros(image.view.length(), "bytes behind the image")?;

    between();
    let [at_image, at_pmu, at_descriptor] = found.addresses;
    let mut copy = Walk {
        piece: "copy of the PMU's descriptor",
        view: found.pmu_descriptor,
        at: 0,
    };
    let used = files.pmu.descriptor.get(..60);
    copy.bytes(used.ok_or(copy.wrong(0, "the file is cut off"))?, "changed")?;
    copy.zeros(copy.view.length(), GAP)?;

    let mut own = Walk {
        piece: "descriptor",
        view: found.descriptor,
        at: 0,
    };
    own.words(&[0, 0], "not the whole protected memory")?;
    own.words(&[1], "not one region")?;
    own.words(&[0; 14], "the regions are not empty")?;
    own.words(&[length as u32], "not the image's length")?;
    let right = own.address()? == at_image;
    own.demand(right, 72, "not the image's address")?;
    let right = own.address()? == at_pmu;
    own.demand(right, 80, "not the address of the PMU's descriptor")?;
    own.zeros(own.view.length(), GAP)?;
    // ACR reports in the register that this half came in: 0 is "done".
    let right = at_descriptor << 32 != 0;
    own.demand(right, 0, "its address could be taken for a success")?;

    // The three lie apart from each other and from the protected memory.
    let views = [found.image, found.pmu_descriptor, found.descriptor];
    let mut ranges = [wpr1; 4];
    for ((range, start), view) in ranges.iter_mut().zip(found.addresses).zip(views) {
        *range = (start, start.saturating_add(view.length() as u64));
        own.demand(start.is_multiple_of(4096), 0, "a piece is not at a page")?;
    }
    for (i, (start, end)) in ranges.iter().enumerate() {
        for (other, its_end) in &ranges[..i] {
            let apart = end <= other || its_end <= start;
            own.demand(apart, 0, "two pieces overlap")?;
        }
    }
    Ok(())
}

/// The PMU: header, program, an empty slot, a reserve.
fn walk_pmu(image: &mut Walk<'_>, pmu: &Pmu<'_>) -> Result<(), Wrong> {
    image.bytes(pmu.signature, "not the PMU's signature")?;
    let sizes = image.at + 4;
    let [program, code, data] = [image.word()?, image.word()?, image.word()?];
    // Where the program for the RISC-V core begins in the file.
    let right = word(pmu.descriptor, 20) == Some(code);
    image.demand(right, sizes, "not the size of the PMU's loader")?;
    let right = code as usize + data as usize == pmu.image.len();
    image.demand(right, sizes + 4, "not the size of the PMU's program")?;
    image.words(&[0, 0], "the PMU has no loader of this kind")?;
    let slot = image.word()?;
    image.words(&[256], "not the size of a slot")?;
    image.words(&[0; 5], "a field that the PMU does not use")?;

    image.go_to(program, 4096, "the PMU's program is elsewhere")?;
    image.bytes(pmu.image, "not the PMU's program")?;
    image.go_to(slot, 256, "the PMU's slot is elsewhere")?;
    image.zeros(image.at + 256 + 32_768, "the PMU's slot and reserve")
}

/// FECS or GPCCS: header, program, and a slot with a descriptor for the
/// program's own loader. The two addresses in there are followed.
fn walk_falcon(
    image: &mut Walk<'_>,
    falcon: &Falcon<'_>,
    place: u32,
    flags: u32,
    wpr1: Bounds,
) -> Result<(), Wrong> {
    image.bytes(falcon.signature, "not its signature")?;
    let program = image.word()?;
    let (code, data) = (falcon.program.code, falcon.program.data);
    let whole = |bytes: &[u8]| bytes.len().next_multiple_of(256) as u32;
    let (code_size, data_size) = (256 + whole(code), whole(data));
    image.words(&[code_size], "not the size of its code")?;
    image.words(&[data_size], "not the size of its data")?;
    image.words(&[256], "not the size of its loader")?;
    image.words(&[place], "not the place of its loader")?;
    let slot = image.word()?;
    image.words(&[256], "not the size of a slot")?;
    image.words(&[256], "its code is elsewhere")?;
    image.words(&[code_size - 256], "not the size of its code alone")?;
    image.words(&[code_size], "its data is elsewhere")?;
    image.words(&[data_size], "not the size of its data")?;
    image.words(&[flags], "not how it is loaded")?;

    image.go_to(program, 4096, "its program is elsewhere")?;
    let start = image.at;
    image.bytes(falcon.loader, "not its loader")?;
    image.bytes(code, "not its code")?;
    image.go_to(program + code_size, 256, "its data is elsewhere")?;
    image.bytes(data, "not its data")?;
    image.go_to(slot, 256, "its slot is elsewhere")?;

    let slot = image.at;
    image.words(&[0; 9], "a reserved field")?;
    let to_code = image.address()?;
    image.words(&[0], "its code is elsewhere")?;
    image.words(&[code.len() as u32], "not the size its loader needs")?;
    image.words(&[0; 3], "it has no secure code, and starts at 0")?;
    let to_data = image.address()?;
    image.words(&[data.len() as u32], "not the size its loader needs")?;
    image.words(&[1, 0], "other arguments")?;
    image.zeros(slot + 256, GAP)?;

    // Those are addresses in the copy, in the protected memory.
    for (address, at, offset, content) in [
        (to_code, slot + 36, start + 256, code),
        (to_data, slot + 64, start + code_size as usize, data),
    ] {
        let there = address
            .checked_sub(wpr1.0)
            .filter(|_| address.saturating_add(content.len() as u64) <= wpr1.1)
            .ok_or(image.wrong(at, "an address outside the protected memory"))?;
        let there = usize::try_from(there).unwrap_or(usize::MAX);
        image.demand(there == offset, at, "an address of something else")?;
        image.same(there, content, "not what its loader needs")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::super::acr_files::tests::StandIns;
    use super::super::acr_image::tests::{agrees_with_the_reference, descriptor, image};
    use super::super::netlist::tests::write;
    use super::super::{firmware, netlist::Netlist};
    use super::*;
    use alloc::{string::ToString, vec, vec::Vec};

    /// Where the three pieces are, and the protected memory: as on our board,
    /// as on a small one, and below 4 GiB.
    const PLACES: [([u64; 3], Bounds); 3] = [
        (
            [0x2_7be0_3000, 0x2_7be4_5000, 0x2_7be4_6000],
            (0x4_7d00_0000, 0x4_7d7e_0000),
        ),
        (
            [0x1_fd48_0000, 0x2_3ff9_4000, 0x2_3ff9_3000],
            (0x2_7d00_0000, 0x2_7d7e_0000),
        ),
        (
            [0x8000_3000, 0x8010_0000, 0x8004_5000],
            (0xf000_0000, 0xf004_1100),
        ),
    ];

    /// The content of the three pieces.
    type Content = [Vec<u8>; 3];

    fn content(files: &Files<'_>, at: [u64; 3], wpr1: Bounds) -> Content {
        let mut copy = files.pmu.descriptor[..60].to_vec();
        copy.resize(4096, 0);
        [image(files, wpr1.0), copy, descriptor(at[0], at[1])]
    }

    fn look(content: &Content, files: &Files<'_>, at: [u64; 3], wpr1: Bounds) -> Result<(), Wrong> {
        let [image, pmu_descriptor, descriptor] = content;
        let found = Found {
            image: View::of(image),
            pmu_descriptor: View::of(pmu_descriptor),
            descriptor: View::of(descriptor),
            addresses: at,
        };
        walk(&found, files, wpr1, &mut || ())
    }

    #[test]
    fn a_good_image_passes_wherever_it_lies() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        for (at, wpr1) in PLACES {
            assert_eq!(look(&content(&files, at, wpr1), &files, at, wpr1), Ok(()));
        }
    }

    /// Every bit of the fields and of the two small loaders, one of each byte
    /// of a signature, and samples of the large programs and of what is zero.
    fn each_change(files: &Files<'_>) -> usize {
        const PARTS: usize = 8;
        std::thread::scope(|scope| {
            let part = |part| scope.spawn(move || some_changes(files, PARTS, part));
            let parts: Vec<_> = (0..PARTS).map(part).collect();
            parts.into_iter().map(|part| part.join().unwrap()).sum()
        })
    }

    fn some_changes(files: &Files<'_>, parts: usize, part: usize) -> usize {
        let (at, wpr1) = PLACES[0];
        let mut content = content(files, at, wpr1);
        let fields = [
            0..96,
            0x100 + 2248..0x100 + 2296,
            0x2f100 + 2248..0x2f100 + 2296,
            0x30000..0x30100,
            0x36000..0x36060,
            0x36100 + 2248..0x36100 + 2296,
            0x37000..0x37100,
            0x41000..0x41060,
        ];
        let signatures = [0x100, 0x2f100, 0x36100].map(|start| start..start + 2248);
        let mut found = 0;
        for piece in 0..3 {
            for i in (part..content[piece].len()).step_by(parts) {
                let field = if piece == 0 {
                    fields.iter().any(|field| field.contains(&i))
                } else {
                    i < 100
                };
                let signature = piece == 0 && signatures.iter().any(|s| s.contains(&i));
                let bits = match (field, signature || i % 251 == 0) {
                    (true, _) => 0..8,
                    (_, true) => i % 8..i % 8 + 1,
                    _ => continue,
                };
                for bit in bits {
                    content[piece][i] ^= 1 << bit;
                    let result = look(&content, files, at, wpr1);
                    assert!(result.is_err(), "bit {bit} of byte {i:#x} of piece {piece}");
                    content[piece][i] ^= 1 << bit;
                    found += 1;
                }
            }
        }
        assert_eq!(look(&content, files, at, wpr1), Ok(()));
        found
    }

    #[test]
    fn a_changed_bit_is_found() {
        let all = StandIns::new();
        assert!(each_change(&all.check().unwrap()) > 15_000);
    }

    #[test]
    fn known_mistakes_are_named() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        let (at, wpr1) = PLACES[0];
        let good = content(&files, at, wpr1);
        let with = |changes: &[(usize, usize, u32)]| {
            let mut content = good.clone();
            for (piece, at, value) in changes {
                write(&mut content[*piece], *at, *value);
            }
            look(&content, &files, at, wpr1).unwrap_err().to_string()
        };
        #[rustfmt::skip]
        let cases: [(&[(usize, usize, u32)], &str); 13] = [
            // GPCCS and FECS in the other order.
            (&[(0, 24, 2), (0, 48, 3)], "image, byte 24: another program"),
            (&[(0, 0x100 + 2268, 0)], "image, byte 159744: the PMU's slot is elsewhere"),
            (&[(0, 0x100 + 2272, 0)], "image, byte 2528: not the size of a slot"),
            (&[(0, 60, 0)], "image, byte 60: ACR would start it itself"),
            (&[(0, 0x2f100 + 2292, 0)], "not how it is loaded"),
            // The address of our own copy, a lost high half, an offset.
            (&[(0, 0x36024, 0x7be3_3100), (0, 0x36028, 2)], "image, byte 221220: an address outside"),
            (&[(0, 0x41028, 0)], "image, byte 266276: an address outside"),
            (&[(0, 0x41024, 0x37100), (0, 0x41028, 0)], "an address outside the protected memory"),
            // Code and data swapped.
            (&[(0, 0x36024, 0x7d03_5000)], "image, byte 221220: an address of something else"),
            (&[(0, 72, 5)], "image, byte 72: the list does not end"),
            (&[(2, 8, 0)], "descriptor, byte 8: not one region"),
            (&[(2, 68, 0x42000)], "descriptor, byte 68: not the image's length"),
            (&[(2, 72, 0x7be0_4000)], "descriptor, byte 72: not the image's address"),
        ];
        for (changes, wanted) in cases {
            let told = with(changes);
            assert!(told.contains(wanted), "wanted '{wanted}', got '{told}'");
        }
    }

    #[test]
    fn a_wrong_place_is_refused() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        let (at, wpr1) = PLACES[0];
        let good = content(&files, at, wpr1);
        // Protected memory that is too small, or begins elsewhere.
        for wrong in [
            (wpr1.0, wpr1.0 + 0x410ff),
            (wpr1.0 + 4096, wpr1.1),
            (wpr1.0 - 4096, wpr1.1),
            (wpr1.0, wpr1.0),
            (wpr1.1, wpr1.0),
        ] {
            assert!(look(&good, &files, at, wrong).is_err(), "{wrong:x?}");
        }
        // Pieces that lie over each other, over the protected memory, in the
        // middle of a page, or where the mailbox could not tell a success.
        for at in [
            [at[0], at[0] + 0x41000, at[2]],
            [at[0], at[1], at[1]],
            [at[0], at[1], at[0]],
            [wpr1.0, at[1], at[2]],
            [at[0], wpr1.1 - 4096, at[2]],
            [at[0], at[1], wpr1.0 + 4096],
            [at[0] + 256, at[1], at[2]],
            [at[0], at[1], 0x2_0000_0000],
        ] {
            let mut content = good.clone();
            content[2] = descriptor(at[0], at[1]);
            assert!(look(&content, &files, at, wpr1).is_err(), "{at:x?}");
        }
        for piece in 0..3 {
            let mut short = good.clone();
            let length = if piece == 0 { 0x41000 } else { 40 };
            short[piece].truncate(length);
            assert!(look(&short, &files, at, wpr1).is_err());
        }
    }

    /// Other files than the image was built from.
    #[test]
    fn the_files_decide() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        let (at, wpr1) = PLACES[0];
        let good = content(&files, at, wpr1);
        for name in [
            firmware::PMU_IMAGE,
            firmware::PMU_SIGNATURE,
            firmware::GPCCS_BOOT,
            firmware::GPCCS_SIGNATURE,
            firmware::FECS_BOOT,
            firmware::FECS_SIGNATURE,
        ] {
            let mut other = all.clone();
            other.file(name)[100] ^= 1;
            let other = other.check().unwrap();
            assert!(look(&good, &other, at, wpr1).is_err(), "{name}");
        }
        let mut other = files;
        core::mem::swap(&mut other.fecs, &mut other.gpccs);
        assert!(look(&good, &other, at, wpr1).is_err());
    }

    /// The owner's own files. Not in the repository, so not in CI:
    /// `ORIN_GPU_FIRMWARE=<directory> cargo test … -- --ignored the_real_files`.
    /// Says only sizes and a checksum, also when it fails.
    #[test]
    #[ignore = "needs NVIDIA's files, in the directory ORIN_GPU_FIRMWARE"]
    fn the_real_files_give_the_known_image() {
        use smallaios_kernel::model_files::Sha256;
        let directory = std::env::var_os("ORIN_GPU_FIRMWARE").expect("ORIN_GPU_FIRMWARE");
        let read = |name| std::fs::read(std::path::Path::new(&directory).join(name));
        let known = firmware::needed(firmware::LIST, 4).unwrap();
        let all: Vec<_> = known
            .map(|f| {
                (
                    f.entry.name,
                    read(f.entry.name).expect("the file can be read"),
                )
            })
            .collect();
        let all = StandIns(all);
        let netlist = Netlist::parse(all.get(firmware::NETLIST).unwrap());
        assert!(netlist.is_ok(), "netlist refused");
        let files = all.check().map_err(|why| why.to_string()).ok();
        let files = files.expect("a file is refused");
        for (at, wpr1) in PLACES {
            let right = look(&content(&files, at, wpr1), &files, at, wpr1) == Ok(());
            assert!(right, "the image is refused");
        }
        agrees_with_the_reference(&all);
        let (_, wpr1) = PLACES[0];
        let mut hash = Sha256::new();
        hash.update(&image(&files, wpr1.0)[..0x41100]);
        // As a builder in another language made it.
        assert_eq!(
            hash.finalize()[..8],
            [0x7e, 0xaf, 0x98, 0xd5, 0x4b, 0x34, 0x91, 0x0e]
        );
        std::println!("{} changes found", each_change(&files));
    }

    #[test]
    fn states_are_read_from_the_list() {
        let (mut region, _memory) = super::super::region::tests::here(0);
        let mut pieces = Pieces::take(&mut region).unwrap();
        let mut list = vec![0; 96];
        for (at, value) in [(20, 4), (44, 5), (68, 6)] {
            write(&mut list, at, value);
        }
        pieces.image.bytes()[..96].copy_from_slice(&list);
        assert_eq!(Walked { pieces }.states(), [4, 5, 6]);
    }
}
