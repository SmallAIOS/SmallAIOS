// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The ten firmware files of step 4, beside the netlist file.
//!
//! Their checksums were compared before, and that is what says *which*
//! programs run. This is the second fence: each file must have the form of the
//! one we know, so that a mistake in the list or a swapped file shows before
//! anything is built from it. **Nothing is repaired:** NVIDIA's driver writes
//! the program's number into a signature, we refuse one that has another.
//!
//! What the signed loader checks itself is not looked at: the content of the
//! programs is encrypted, also where a file's description says otherwise.

use core::fmt;

use super::firmware;
use super::netlist::{word, Program, Programs};
use super::regs;

/// Why a file is not used: its name, and what is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Missing(&'static str),
    /// How long it is, and should be.
    Length(&'static str, usize, usize),
    Form(&'static str, &'static str),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} was not read"),
            Self::Length(name, is, wanted) => {
                write!(f, "{name} is {is} bytes long, wanted {wanted}")
            }
            Self::Form(name, why) => write!(f, "{name}: {why}"),
        }
    }
}

/// A part of the signed loader itself, for the GSP. Only [`Files::check`]
/// makes one.
#[derive(Debug, Clone, Copy)]
pub struct LoaderPart<'a>(&'a [u8]);

impl LoaderPart<'_> {
    pub const fn length(&self) -> usize {
        self.0.len()
    }
    /// Its words, in order. The length is a multiple of four.
    pub fn words(&self) -> impl Iterator<Item = u32> + '_ {
        self.0
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// A program for one of the graphics engine's own cores, with its small boot
/// loader.
#[derive(Debug, Clone, Copy)]
pub struct Falcon<'a> {
    pub signature: &'a [u8],
    pub loader: &'a [u8],
    /// Where the loader goes in the core's memory for code.
    pub place: u32,
    pub program: Program<'a>,
}

/// The PMU's program. Its descriptor is the whole file, of which ACR gets the
/// first [`regs::PMU_DESCRIPTOR_USED`] bytes.
#[derive(Debug, Clone, Copy)]
pub struct Pmu<'a> {
    pub signature: &'a [u8],
    pub image: &'a [u8],
    pub descriptor: &'a [u8],
}

/// All files of step 4, checked.
#[derive(Debug, Clone, Copy)]
pub struct Files<'a> {
    pub text: LoaderPart<'a>,
    pub data: LoaderPart<'a>,
    pub manifest: LoaderPart<'a>,
    pub pmu: Pmu<'a>,
    pub gpccs: Falcon<'a>,
    pub fecs: Falcon<'a>,
}

impl<'a> Files<'a> {
    /// Look at every file. `get` finds one by its name.
    pub fn check(
        get: impl Fn(&'static str) -> Option<&'a [u8]>,
        programs: &Programs<'a>,
    ) -> Result<Self, Refusal> {
        let file = |name, wanted| {
            let file = get(name).ok_or(Refusal::Missing(name))?;
            if file.len() != wanted {
                return Err(Refusal::Length(name, file.len(), wanted));
            }
            Ok(file)
        };
        let signature = |name, id| {
            let file = file(name, regs::SIGNATURE_BYTES)?;
            check_signature(file, id).map_err(|why| Refusal::Form(name, why))?;
            Ok(file)
        };
        let boot = |name, place| {
            let file = file(name, regs::BOOT_FILE_BYTES)?;
            check_boot(file, place).map_err(|why| Refusal::Form(name, why))?;
            Ok(&file[regs::BOOT_HEADER_BYTES..])
        };
        let image = file(firmware::PMU_IMAGE, regs::PMU_IMAGE_BYTES)?;
        let descriptor = file(firmware::PMU_DESCRIPTOR, regs::PMU_DESCRIPTOR_BYTES)?;
        check_descriptor(descriptor, image.len())
            .map_err(|why| Refusal::Form(firmware::PMU_DESCRIPTOR, why))?;
        Ok(Self {
            text: LoaderPart(file(firmware::ACR_TEXT, regs::ACR_TEXT_BYTES)?),
            data: LoaderPart(file(firmware::ACR_DATA, regs::ACR_DATA_BYTES)?),
            manifest: LoaderPart(file(firmware::ACR_MANIFEST, regs::ACR_MANIFEST_BYTES)?),
            pmu: Pmu {
                signature: signature(firmware::PMU_SIGNATURE, regs::ID_PMU)?,
                image,
                descriptor,
            },
            gpccs: Falcon {
                signature: signature(firmware::GPCCS_SIGNATURE, regs::ID_GPCCS)?,
                loader: boot(firmware::GPCCS_BOOT, regs::GPCCS_LOADER_PLACE)?,
                place: regs::GPCCS_LOADER_PLACE,
                program: programs.gpccs,
            },
            fecs: Falcon {
                signature: signature(firmware::FECS_SIGNATURE, regs::ID_FECS)?,
                loader: boot(firmware::FECS_BOOT, regs::FECS_LOADER_PLACE)?,
                place: regs::FECS_LOADER_PLACE,
                program: programs.fecs,
            },
        })
    }
}

const CUT: &str = "it is cut off";

/// A signature of the program with this number, for production chips.
fn check_signature(file: &[u8], id: u32) -> Result<(), &'static str> {
    let field = |at| word(file, at).ok_or(CUT);
    let kind = u32::from(regs::SIGNATURE_VERSION) << u16::BITS | u32::from(regs::SIGNATURE_KIND);
    if field(0)? != kind || field(regs::SIGNATURE_SIZE_AT)? as usize != file.len() {
        return Err("not a signature of the kind, version and size we know");
    }
    if field(regs::SIGNATURE_ID_AT)? != id {
        return Err("a signature for another program");
    }
    if file.get(regs::SIGNATURE_PRODUCTION_AT) != Some(&1) {
        return Err("no signature for production chips");
    }
    if field(regs::SIGNATURE_LENGTH_AT)? as usize != regs::SIGNATURE_LENGTH {
        return Err("signatures of another length");
    }
    for signature in 0..regs::SIGNATURE_COUNT {
        let start = regs::SIGNATURES_AT + signature * regs::SIGNATURE_LENGTH;
        let unused = file.get(start + regs::SIGNATURE_USED..start + regs::SIGNATURE_LENGTH);
        if unused.ok_or(CUT)?.iter().any(|byte| *byte != 0) {
            return Err("a signature is longer than the ones we know");
        }
    }
    if field(regs::SIGNATURE_DEPENDENCIES_AT)? != 0 {
        return Err("the program depends on others");
    }
    if field(regs::SIGNATURE_ENCRYPTED_AT)? != 1 {
        return Err("the program is not marked as encrypted");
    }
    Ok(())
}

/// The header of a boot loader that goes to this place, and starts there.
fn check_boot(file: &[u8], place: u32) -> Result<(), &'static str> {
    let field = |i: usize| word(file, 4 * i).ok_or(CUT);
    if field(0)? != 0 || field(1)? as usize != regs::LOADER_BYTES {
        return Err("not a boot loader of the size we know");
    }
    if field(2)? != place || field(3)? != place {
        return Err("a boot loader for another place");
    }
    Ok(())
}

/// Where everything is in the PMU's image. The parts that count follow each
/// other up to its end; ACR gets their sizes from here.
fn check_descriptor(file: &[u8], image: usize) -> Result<(), &'static str> {
    let field = |i: usize| word(file, 4 * i).ok_or(CUT);
    if field(0)? != regs::PMU_DESCRIPTOR_VERSION {
        return Err("another version");
    }
    let mut ends = [0; 6];
    // Loader, its parameters, program, manifest, monitor's data and code.
    for (end, at) in ends.iter_mut().zip([1, 3, 5, 8, 10, 12]) {
        *end = (field(at)? as usize)
            .checked_add(field(at + 1)? as usize)
            .filter(|end| *end <= image)
            .ok_or("a part lies outside the PMU's image")?;
    }
    if ends[0] != field(3)? as usize || ends[1] != field(5)? as usize {
        return Err("its parts do not follow each other");
    }
    if ends[2].next_multiple_of(regs::IMAGE_PROGRAM_ALIGN) != image {
        return Err("the program does not end with the PMU's image");
    }
    let rest = file.get(regs::PMU_MONITOR_AT..).ok_or(CUT)?;
    if rest[0] != 1 || rest[1..].iter().any(|byte| *byte != 0) {
        return Err("its last bytes are others");
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::netlist::{tests::good, tests::write, Netlist};
    use super::*;
    use alloc::{vec, vec::Vec};

    /// Files of the right form, in the order of the compiled list, with an
    /// invented content. No byte is from NVIDIA's but the numbers in the
    /// headers, which are in `sources.md`.
    #[derive(Clone)]
    pub struct StandIns(pub Vec<(&'static str, Vec<u8>)>);

    fn invented(seed: u32, bytes: usize) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9e37_79b1) | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // Never zero, so that nothing missing looks like a gap.
            (state >> 11) as u8 | 1
        };
        (0..bytes).map(|_| next()).collect()
    }

    fn signature(seed: u32, id: u32, version: u32) -> Vec<u8> {
        let mut file = invented(seed, 2248);
        for (at, value) in [
            (0, 0x0002_0001),
            (4, 2248),
            (8, id),
            (12, 1),
            (16, 512),
            (2168, 0),
            (2176, version),
            (2184, 1),
        ] {
            write(&mut file, at, value);
        }
        for start in [404, 916, 1428, 1940] {
            file[start..start + 128].fill(0);
        }
        file
    }

    fn boot(seed: u32, place: u32) -> Vec<u8> {
        let mut file = invented(seed, 272);
        for (i, word) in [0, 256, place, place].into_iter().enumerate() {
            write(&mut file, 4 * i, word);
        }
        file
    }

    impl StandIns {
        pub fn new() -> Self {
            let words = [
                4, 0x7000, 0xff0, 0x7ff0, 0x10, 0x8000, 0x1d568, 7, 0, 0x800, 0x800, 0x1e00,
                0x2600, 0x4200, 1, 0, 0, 0, 0,
            ];
            let mut descriptor = vec![0; 76];
            for (i, word) in words.into_iter().enumerate() {
                write(&mut descriptor, 4 * i, word);
            }
            Self(Vec::from([
                ("NETC_img_prod_encrypted.bin", good()),
                (
                    "acr-gsp.manifest.encrypt.bin.out.bin.prod",
                    invented(1, 2048),
                ),
                ("acr-gsp.text.encrypt.bin.prod", invented(2, 28672)),
                ("acr-gsp.data.encrypt.bin.prod", invented(3, 9472)),
                ("gpmu_ucode_next_prod_image.bin", invented(4, 155_648)),
                ("gpmu_ucode_next_prod_desc.bin", descriptor),
                ("pmu_pkc_prod_sig.bin", signature(5, 13, 1)),
                ("fecs_encrypt_prod.bin", boot(6, 0x9e00)),
                ("fecs_pkc_sig_encrypt.bin", signature(7, 2, 0)),
                ("gpccs_encrypt_prod.bin", boot(8, 0x3800)),
                ("gpccs_pkc_sig_encrypt.bin", signature(9, 3, 0)),
            ]))
        }

        pub fn get(&self, name: &str) -> Option<&[u8]> {
            let (_, file) = self.0.iter().find(|(known, _)| *known == name)?;
            Some(file)
        }

        pub fn file(&mut self, name: &str) -> &mut Vec<u8> {
            let found = self.0.iter_mut().find(|(known, _)| *known == name);
            &mut found.unwrap().1
        }

        pub fn check(&self) -> Result<Files<'_>, Refusal> {
            let netlist = Netlist::parse(self.get(firmware::NETLIST).unwrap()).unwrap();
            Files::check(|name| self.get(name), &netlist.programs)
        }

        /// The same for ever, as files in memory are on the board.
        pub fn forever(self) -> Vec<(&'static str, &'static [u8])> {
            let leak = |(name, file)| (name, &*Vec::leak(file));
            self.0.into_iter().map(leak).collect()
        }
    }

    #[test]
    fn good_files_are_taken_apart() {
        let all = StandIns::new();
        let files = all.check().unwrap();
        assert_eq!(
            [&files.text, &files.data, &files.manifest].map(LoaderPart::length),
            [28672, 9472, 2048]
        );
        let bytes: Vec<u8> = files.data.words().flat_map(u32::to_le_bytes).collect();
        assert_eq!(bytes, all.get(firmware::ACR_DATA).unwrap());
        for (falcon, name, code, data) in [
            (files.fecs, firmware::FECS_BOOT, 35072, 5632),
            (files.gpccs, firmware::GPCCS_BOOT, 20224, 4096),
        ] {
            assert_eq!(falcon.loader, &all.get(name).unwrap()[16..]);
            assert_eq!(falcon.program.code.len(), code);
            assert_eq!(falcon.program.data.len(), data);
        }
        assert_eq!((files.fecs.place, files.gpccs.place), (0x9e00, 0x3800));
    }

    #[test]
    fn a_missing_a_cut_and_a_longer_file_are_refused() {
        let good = StandIns::new();
        for i in 1..good.0.len() {
            let mut all = good.clone();
            let (name, _) = all.0.remove(i);
            assert_eq!(all.check().unwrap_err(), Refusal::Missing(name));
            for longer in [false, true] {
                let mut all = good.clone();
                let file = &mut all.0[i].1;
                let length = file.len();
                file.resize(length + usize::from(longer) * 2 - 1, 0);
                assert!(matches!(all.check(), Err(Refusal::Length(n, ..)) if n == name));
            }
            let mut all = good.clone();
            all.0[i].1.clear();
            assert!(matches!(all.check(), Err(Refusal::Length(n, 0, _)) if n == name));
        }
    }

    /// Two files that have one length.
    #[test]
    fn a_swapped_file_is_refused() {
        let good = StandIns::new();
        for i in 1..good.0.len() {
            for j in 1..i {
                if good.0[i].1.len() == good.0[j].1.len() {
                    let mut all = good.clone();
                    let (a, b) = (good.0[i].1.clone(), good.0[j].1.clone());
                    (all.0[i].1, all.0[j].1) = (b, a);
                    assert!(matches!(all.check(), Err(Refusal::Form(..))), "{i} {j}");
                }
            }
        }
    }

    #[test]
    fn a_changed_field_is_refused() {
        let good = StandIns::new();
        let refused = |name: &str, at: usize| {
            for bit in 0..8 {
                let mut all = good.clone();
                all.file(name)[at] ^= 1 << bit;
                let result = all.check();
                assert!(
                    matches!(result, Err(Refusal::Form(n, _)) if n == name),
                    "bit {bit} of byte {at} of {name}: {result:?}"
                );
            }
        };
        for name in [
            "pmu_pkc_prod_sig.bin",
            "fecs_pkc_sig_encrypt.bin",
            "gpccs_pkc_sig_encrypt.bin",
        ] {
            let fields = (0..13).chain(16..20).chain(2168..2172).chain(2184..2188);
            fields.for_each(|at| refused(name, at));
            for start in [404, 916, 1428, 1940] {
                refused(name, start);
                refused(name, start + 127);
            }
        }
        for name in ["fecs_encrypt_prod.bin", "gpccs_encrypt_prod.bin"] {
            (0..16).for_each(|at| refused(name, at));
        }
        // Version, the parts that follow each other, and what comes last. Of
        // the program's size, what changes the last page.
        let name = "gpmu_ucode_next_prod_desc.bin";
        (0..24)
            .chain(26..28)
            .chain(56..76)
            .for_each(|at| refused(name, at));
        for (at, value) in [(24, 0x1e001), (24, 0x1d000), (36, 0x26001), (52, u32::MAX)] {
            let mut all = good.clone();
            write(all.file(name), at, value);
            assert!(matches!(all.check(), Err(Refusal::Form(..))), "{at}");
        }
    }

    /// Nothing of a program's content is judged, nor is GPCCS's code, which
    /// reaches over its loader's place: NVIDIA uses the same numbers.
    #[test]
    fn the_content_is_not_judged() {
        let mut all = StandIns::new();
        for name in [firmware::ACR_TEXT, firmware::PMU_IMAGE] {
            all.file(name).fill(0);
        }
        assert!(all.check().is_ok());
    }
}
