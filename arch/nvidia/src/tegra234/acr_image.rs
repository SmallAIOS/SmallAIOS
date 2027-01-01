// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What NVIDIA's signed loader (ACR) gets to read: an image with three
//! programs and their signatures, a copy of the PMU's descriptor, and a small
//! descriptor of its own that names both.
//!
//! The layout follows NVIDIA's driver field by field; `sources.md` of OpenSpec
//! `orin-ga10b-compute-v1` has it as tables. ACR copies the image into the
//! protected memory (WPR1), checks and decrypts it there. So the addresses
//! *inside* the image are those of the copy, and only the three addresses in
//! ACR's descriptor and the one in its mailbox are ours.
//!
//! This file only writes. Whether the result is right says `acr_walk.rs`,
//! which knows nothing of this one.

use super::acr_files::{Falcon, Files, Pmu};
use super::netlist::word;
use super::region::{Piece, Region, PAGE};
use super::regs;

/// The memory for all of it. The GPU's until the power goes off.
#[derive(Debug)]
pub struct Pieces {
    pub image: Piece,
    pub pmu_descriptor: Piece,
    pub descriptor: Piece,
}

impl Pieces {
    pub fn take(region: &mut Region) -> Option<Self> {
        Some(Self {
            image: region.take(regs::IMAGE_BYTES as u64, PAGE)?,
            pmu_descriptor: region.take(PAGE, PAGE)?,
            descriptor: region.take(PAGE, PAGE)?,
        })
    }

    pub fn each(&self) -> [&Piece; 3] {
        [&self.image, &self.pmu_descriptor, &self.descriptor]
    }
}

/// Bytes that are written from the start to the end. What is passed over stays
/// zero.
struct Out<'a> {
    bytes: &'a mut [u8],
    at: usize,
}

const TOO_LONG: &str = "it does not fit into its memory";
const TOO_LARGE: &str = "a size is too large";

impl<'a> Out<'a> {
    fn new(bytes: &'a mut [u8]) -> Self {
        bytes.fill(0);
        Self { bytes, at: 0 }
    }

    fn put(&mut self, content: &[u8]) -> Result<(), &'static str> {
        let end = self.at.checked_add(content.len()).ok_or(TOO_LONG)?;
        self.bytes
            .get_mut(self.at..end)
            .ok_or(TOO_LONG)?
            .copy_from_slice(content);
        self.at = end;
        Ok(())
    }

    fn words(&mut self, words: &[u32]) -> Result<(), &'static str> {
        words.iter().try_for_each(|w| self.put(&w.to_le_bytes()))
    }

    /// Sizes and places, as words.
    fn sizes(&mut self, sizes: &[usize]) -> Result<(), &'static str> {
        sizes.iter().try_for_each(|s| self.words(&[size(*s)?]))
    }

    /// Low half first.
    fn address(&mut self, address: u64) -> Result<(), &'static str> {
        self.put(&address.to_le_bytes())
    }
}

fn size(size: usize) -> Result<u32, &'static str> {
    u32::try_from(size).map_err(|_| TOO_LARGE)
}

const fn whole(size: usize) -> usize {
    size.next_multiple_of(regs::IMAGE_ALIGN)
}

/// How a program lies in the image, and what its header says.
struct Plan<'a> {
    id: u32,
    /// Left for the PMU to start, and not started by ACR.
    later: bool,
    flags: u32,
    signature: &'a [u8],
    /// The program, each part rounded up to 256 bytes.
    parts: [&'a [u8]; 3],
    code: usize,
    data: usize,
    loader: usize,
    loader_place: u32,
    /// Sizes of code and data for the loader. The PMU has no such loader.
    loads: Option<[usize; 2]>,
    reserve: usize,
}

impl<'a> Plan<'a> {
    fn pmu(pmu: &Pmu<'a>) -> Result<Self, &'static str> {
        let field = |i: usize| Ok(word(pmu.descriptor, 4 * i).ok_or(TOO_LARGE)? as usize);
        // Loader with all before it, and its parameters. The rest is the
        // program, up to the end of a page.
        let code = field(1)? + field(2)? + field(4)?;
        let end = (code + field(6)?).next_multiple_of(regs::IMAGE_PROGRAM_ALIGN);
        Ok(Self {
            id: regs::ID_PMU,
            later: false,
            flags: 0,
            signature: pmu.signature,
            parts: [pmu.image, &[], &[]],
            code,
            data: end - code,
            loader: 0,
            loader_place: 0,
            loads: None,
            reserve: regs::IMAGE_PMU_RESERVE,
        })
    }

    fn falcon(id: u32, flags: u32, falcon: &Falcon<'a>, loads: [usize; 2]) -> Self {
        let loader = whole(falcon.loader.len());
        Self {
            id,
            later: true,
            flags,
            signature: falcon.signature,
            parts: [falcon.loader, falcon.program.code, falcon.program.data],
            code: loader + whole(falcon.program.code.len()),
            data: whole(falcon.program.data.len()),
            loader,
            loader_place: falcon.place,
            loads: Some(loads),
            reserve: 0,
        }
    }

    fn length(&self) -> usize {
        self.parts.iter().map(|part| whole(part.len())).sum()
    }
}

/// Write the image into `bytes`, for a copy at `wpr1`. Returns its length.
fn write_image(bytes: &mut [u8], files: &Files<'_>, wpr1: u64) -> Result<usize, &'static str> {
    let of = |falcon: &Falcon<'_>| [falcon.program.code.len(), falcon.program.data.len()];
    // This order is NVIDIA's. So is that it gives FECS's loader the exact
    // sizes and GPCCS's the rounded ones. For the files we know it is the same.
    let plans = [
        Plan::pmu(&files.pmu)?,
        Plan::falcon(
            regs::ID_GPCCS,
            regs::IMAGE_LOAD_BY_REGISTERS,
            &files.gpccs,
            of(&files.gpccs).map(whole),
        ),
        Plan::falcon(regs::ID_FECS, 0, &files.fecs, of(&files.fecs)),
    ];

    // Header, program and slot of each.
    let mut places = [[0; 3]; 3];
    let mut end = regs::IMAGE_ENTRY_BYTES * (plans.len() + 1);
    for (plan, place) in plans.iter().zip(&mut places) {
        let header = whole(end);
        let program =
            (header + regs::IMAGE_HEADER_BYTES).next_multiple_of(regs::IMAGE_PROGRAM_ALIGN);
        let slot = whole(program + plan.length());
        *place = [header, program, slot];
        end = slot + regs::IMAGE_SLOT_BYTES + plan.reserve;
    }

    let mut out = Out::new(bytes);
    for (plan, [header, ..]) in plans.iter().zip(places) {
        let version = word(plan.signature, regs::SIGNATURE_PROGRAM_VERSION_AT).ok_or(TOO_LONG)?;
        out.words(&[
            plan.id,
            size(header)?,
            regs::IMAGE_OWNER_GSP,
            u32::from(plan.later),
            version,
            regs::IMAGE_STATE_COPY,
        ])?;
    }
    out.words(&[regs::ID_END])?;

    for (plan, [header, program, slot]) in plans.iter().zip(places) {
        out.at = header;
        out.put(plan.signature)?;
        out.sizes(&[program, plan.code, plan.data, plan.loader])?;
        out.words(&[plan.loader_place])?;
        out.sizes(&[slot, regs::IMAGE_SLOT_BYTES])?;
        // From here on the places count from the program's start.
        out.sizes(&match plan.loads {
            Some(_) => [plan.loader, plan.code - plan.loader, plan.code, plan.data],
            None => [0; 4],
        })?;
        out.words(&[plan.flags])?;

        out.at = program;
        for part in plan.parts {
            out.put(part)?;
            out.at = whole(out.at);
        }

        let Some([code, data]) = plan.loads else {
            continue;
        };
        let copy = wpr1.checked_add(program as u64).ok_or(TOO_LARGE)?;
        out.at = slot;
        // Reserved, no signature, and memory access 0.
        out.words(&[0; 9])?;
        out.address(copy + plan.loader as u64)?;
        out.sizes(&[0, code])?;
        // No secure code, and it starts at 0.
        out.words(&[0; 3])?;
        out.address(copy + plan.code as u64)?;
        out.sizes(&[data])?;
        out.words(&[regs::LOADER_ARGUMENTS, 0])?;
    }
    if end > out.bytes.len() {
        return Err(TOO_LONG);
    }
    Ok(end)
}

/// Write ACR's own descriptor.
fn write_descriptor(
    bytes: &mut [u8],
    length: usize,
    image: u64,
    pmu_descriptor: u64,
) -> Result<(), &'static str> {
    let mut out = Out::new(bytes);
    // ACR takes the bounds of the protected memory from the hardware: region
    // 0, from its start. The two regions of seven words each stay empty.
    out.words(&[0, 0, regs::ACR_REGIONS])?;
    out.words(&[0; 14])?;
    out.sizes(&[length])?;
    out.address(image)?;
    out.address(pmu_descriptor)?;
    out.words(&[0; 2])
}

/// Fill the three pieces, for protected memory from `wpr1` on. They are not
/// cleaned from the CPU's caches, and not checked.
pub fn build(pieces: &mut Pieces, files: &Files<'_>, wpr1: u64) -> Result<(), &'static str> {
    let length = write_image(pieces.image.bytes(), files, wpr1)?;
    if length != regs::IMAGE_BYTES {
        return Err("its length is not that of the image we know");
    }
    let used = files.pmu.descriptor.get(..regs::PMU_DESCRIPTOR_USED);
    Out::new(pieces.pmu_descriptor.bytes()).put(used.ok_or(TOO_LONG)?)?;
    let (image, pmu_descriptor) = (pieces.image.address(), pieces.pmu_descriptor.address());
    write_descriptor(pieces.descriptor.bytes(), length, image, pmu_descriptor)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::acr_files::tests::StandIns;
    use super::super::acr_reference as reference;
    use super::super::{firmware, netlist::Program};
    use super::*;
    use alloc::{vec, vec::Vec};

    const WPR1: u64 = 0x4_7d00_0000;

    pub fn image(files: &Files<'_>, wpr1: u64) -> Vec<u8> {
        let mut bytes = vec![0xff; 0x42000];
        assert_eq!(write_image(&mut bytes, files, wpr1), Ok(0x41100));
        bytes
    }

    pub fn descriptor(image: u64, pmu: u64) -> Vec<u8> {
        let mut bytes = vec![0xff; 4096];
        write_descriptor(&mut bytes, 0x41100, image, pmu).unwrap();
        bytes
    }

    fn words(bytes: &[u8], at: usize, count: usize) -> Vec<u32> {
        (0..count)
            .map(|i| word(bytes, at + 4 * i).unwrap())
            .collect()
    }

    /// The tables of `sources.md`, by hand.
    #[test]
    fn the_image_has_the_known_layout() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        let image = image(&files, WPR1);
        #[rustfmt::skip]
        assert_eq!(words(&image, 0, 24), [
            13, 0x100, 1, 0, 1, 1,
            3, 0x2f100, 1, 1, 0, 1,
            2, 0x36100, 1, 1, 0, 1,
            0xffff_ffff, 0, 0, 0, 0, 0,
        ]);
        #[rustfmt::skip]
        let headers = [
            (0x100, "pmu_pkc_prod_sig.bin",
             [0x1000, 0x8000, 0x1e000, 0, 0, 0x27000, 0x100, 0, 0, 0, 0, 0]),
            (0x2f100, "gpccs_pkc_sig_encrypt.bin",
             [0x30000, 0x5000, 0x1000, 0x100, 0x3800, 0x36000, 0x100, 0x100, 0x4f00, 0x5000, 0x1000, 8]),
            (0x36100, "fecs_pkc_sig_encrypt.bin",
             [0x37000, 0x8a00, 0x1600, 0x100, 0x9e00, 0x41000, 0x100, 0x100, 0x8900, 0x8a00, 0x1600, 0]),
        ];
        for (at, name, wanted) in headers {
            assert_eq!(&image[at..at + 2248], all.get(name).unwrap());
            assert_eq!(words(&image, at + 2248, 12), wanted);
        }
        for (at, content) in [
            (0x1000, files.pmu.image),
            (0x30000, files.gpccs.loader),
            (0x30100, files.gpccs.program.code),
            (0x35000, files.gpccs.program.data),
            (0x37000, files.fecs.loader),
            (0x37100, files.fecs.program.code),
            (0x3fa00, files.fecs.program.data),
        ] {
            assert_eq!(&image[at..at + content.len()], content);
        }
        for (at, code, data, sizes) in [
            (0x36000, 0x7d03_0100, 0x7d03_5000, [0x4f00, 0x1000]),
            (0x41000, 0x7d03_7100, 0x7d03_fa00, [0x8900, 0x1600]),
        ] {
            let mut wanted = vec![0; 21];
            wanted[9..11].copy_from_slice(&[code, 4]);
            wanted[12] = sizes[0];
            wanted[16..19].copy_from_slice(&[data, 4, sizes[1]]);
            wanted[19] = 1;
            assert_eq!(words(&image, at, 21), wanted);
        }
        for (from, to) in [
            (0x60, 0x100),
            (0x9f8, 0x1000),
            (0x27000, 0x2f100),
            (0x2f9f8, 0x30000),
            (0x36054, 0x36100),
            (0x369f8, 0x37000),
            (0x41054, 0x42000),
        ] {
            assert!(image[from..to].iter().all(|b| *b == 0), "{from:#x}");
        }
    }

    #[test]
    fn the_descriptor_has_the_known_layout() {
        let bytes = descriptor(0x2_7be0_3000, 0x1_0000_5000);
        let mut wanted = vec![0; 1024];
        wanted[2] = 1;
        wanted[17..22].copy_from_slice(&[0x41100, 0x7be0_3000, 2, 0x5000, 1]);
        assert_eq!(words(&bytes, 0, 1024), wanted);
    }

    /// NVIDIA's driver tells GPCCS's loader rounded sizes and FECS's the exact
    /// ones. With the files we know nobody could see that.
    #[test]
    fn sizes_that_are_not_round_go_to_the_loaders_as_nvidia_does_it() {
        let all = StandIns::new();
        let mut files = all.check().unwrap();
        for falcon in [&mut files.fecs, &mut files.gpccs] {
            let Program { code, data } = falcon.program;
            falcon.program = Program {
                code: &code[..code.len() - 100],
                data: &data[..data.len() - 60],
            };
        }
        let image = image(&files, WPR1);
        assert_eq!(words(&image, 0x36000 + 48, 1), [0x4f00]);
        assert_eq!(words(&image, 0x36000 + 72, 1), [0x1000]);
        assert_eq!(words(&image, 0x41000 + 48, 1), [0x8900 - 100]);
        assert_eq!(words(&image, 0x41000 + 72, 1), [0x1600 - 60]);
        // The headers have the rounded ones for both.
        assert_eq!(words(&image, 0x36100 + 2252, 2), [0x8a00, 0x1600]);
    }

    #[test]
    fn too_little_memory_and_a_wrong_address_are_refused() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        for length in [0, 23, 96, 4096, 0x41000, 0x410ff] {
            assert!(write_image(&mut vec![0; length], &files, WPR1).is_err());
        }
        let mut bytes = vec![0; 0x41100];
        assert!(write_image(&mut bytes, &files, WPR1).is_ok());
        assert_eq!(write_image(&mut bytes, &files, u64::MAX), Err(TOO_LARGE));
    }

    /// Of the PMU's descriptor ACR gets 60 bytes, and not the other 16.
    #[test]
    fn everything_is_in_its_piece() {
        let (mut region, _memory) = super::super::region::tests::here(0);
        let mut pieces = Pieces::take(&mut region).unwrap();
        let mut file = vec![0x55; 76];
        let all = StandIns::new();
        file[..60].copy_from_slice(&all.get("gpmu_ucode_next_prod_desc.bin").unwrap()[..60]);
        let mut files = all.check().unwrap();
        files.pmu.descriptor = &file;
        build(&mut pieces, &files, WPR1).unwrap();
        let mut wanted = file.clone();
        wanted.resize(4096, 0);
        wanted[60..].fill(0);
        assert_eq!(pieces.pmu_descriptor.bytes(), wanted);
        assert_eq!(pieces.image.bytes(), image(&files, WPR1));
        let own = descriptor(pieces.image.address(), pieces.pmu_descriptor.address());
        assert_eq!(pieces.descriptor.bytes(), own);
    }

    /// Compare all three pieces, field by field, with what a second person
    /// made of NVIDIA's source.
    pub fn agrees_with_the_reference(all: &StandIns) {
        let files = all.check().ok().expect("a file is refused");
        let get = |name| all.get(name).unwrap();
        let theirs = reference::Files {
            pmu_image: get(firmware::PMU_IMAGE),
            pmu_descriptor: get(firmware::PMU_DESCRIPTOR),
            pmu_signature: get(firmware::PMU_SIGNATURE),
            gpccs_loader: get(firmware::GPCCS_BOOT),
            gpccs_signature: get(firmware::GPCCS_SIGNATURE),
            fecs_loader: get(firmware::FECS_BOOT),
            fecs_signature: get(firmware::FECS_SIGNATURE),
            netlist: get(firmware::NETLIST),
        };
        let (mut region, _memory) = super::super::region::tests::here(0);
        for wpr1 in [WPR1, 0x2_7d00_0000, 0xf000_0000] {
            let mut pieces = Pieces::take(&mut region).unwrap();
            build(&mut pieces, &files, wpr1).unwrap();
            let addresses = reference::Addresses {
                wpr1,
                image: pieces.image.address(),
                pmu_descriptor: pieces.pmu_descriptor.address(),
                descriptor: pieces.descriptor.address(),
            };
            let wanted = reference::build(&theirs, &addresses).unwrap();
            for (rows, wanted, found) in [
                (reference::IMAGE, wanted.image, &mut pieces.image),
                (
                    reference::PMU_DESCRIPTOR,
                    wanted.pmu_descriptor,
                    &mut pieces.pmu_descriptor,
                ),
                (
                    reference::DESCRIPTOR,
                    wanted.descriptor,
                    &mut pieces.descriptor,
                ),
            ] {
                let difference = reference::first_difference(rows, &wanted, found.bytes());
                assert_eq!(difference, None);
            }
        }
    }

    #[test]
    fn two_builders_agree() {
        agrees_with_the_reference(&StandIns::new());
    }
}
