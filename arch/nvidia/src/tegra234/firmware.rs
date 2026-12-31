// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Which firmware files the steps need: names, sizes and checksums, compiled
//! into the kernel (design decision 12). They are not beside the files,
//! because this is about *which* program gets power over memory, not only
//! about damage.
//!
//! The files are NVIDIA's and never in this repository. Reading them is
//! `arch/aarch64/src/gpu_prepare.rs`.

use smallaios_kernel::model_files::{checksum, is_plain, Entry, MAX_FILES};

/// The list that the scripts for the stick use, too: checksum, bytes, name,
/// first step that needs it. A test compares it with `sources.md`.
pub const LIST: &str = include_str!("../../../../scripts/orin-gpu-firmware.list");

/// The first step that needs a file, and memory for the GPU.
pub const FIRST_STEP: u32 = 3;

/// The file with the register lists of step 3, and with the programs of FECS
/// and GPCCS.
pub const NETLIST: &str = "NETC_img_prod_encrypted.bin";

/// The files of step 4: NVIDIA's signed loader for the GSP in three parts.
pub const ACR_TEXT: &str = "acr-gsp.text.encrypt.bin.prod";
pub const ACR_DATA: &str = "acr-gsp.data.encrypt.bin.prod";
pub const ACR_MANIFEST: &str = "acr-gsp.manifest.encrypt.bin.out.bin.prod";
/// And what it checks: the PMU's program, and for each program its signature.
pub const PMU_IMAGE: &str = "gpmu_ucode_next_prod_image.bin";
pub const PMU_DESCRIPTOR: &str = "gpmu_ucode_next_prod_desc.bin";
pub const PMU_SIGNATURE: &str = "pmu_pkc_prod_sig.bin";
pub const FECS_BOOT: &str = "fecs_encrypt_prod.bin";
pub const FECS_SIGNATURE: &str = "fecs_pkc_sig_encrypt.bin";
pub const GPCCS_BOOT: &str = "gpccs_encrypt_prod.bin";
pub const GPCCS_SIGNATURE: &str = "gpccs_pkc_sig_encrypt.bin";

/// One file on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct File {
    pub entry: Entry<'static>,
    pub size: u64,
    /// The first step that needs it.
    pub step: u32,
}

fn line(text: &'static str) -> Result<File, &'static str> {
    let mut words = text.split(' ');
    let mut word = || words.next().ok_or("a line is too short");
    let sha256 = checksum(word()?)?;
    let size = word()?.parse().map_err(|_| "a size is not a number")?;
    let name = word()?;
    let step = word()?.parse().map_err(|_| "a step is not a number")?;
    if words.next().is_some() {
        return Err("a line is too long");
    }
    if !is_plain(name) {
        return Err("a file name is not a plain one");
    }
    if size == 0 || step < FIRST_STEP {
        return Err("a size or a step is too small");
    }
    Ok(File {
        entry: Entry { name, sha256 },
        size,
        step,
    })
}

/// All files on a list. One wrong line, and there are none.
pub fn parse(list: &'static str) -> Result<impl Iterator<Item = File>, &'static str> {
    let lines = || list.lines().filter(|line| !line.starts_with('#'));
    let mut count = 0;
    for text in lines() {
        let file = line(text)?;
        // FAT does not tell upper from lower case.
        let same = |other: &'static str| {
            line(other).is_ok_and(|o| o.entry.name.eq_ignore_ascii_case(file.entry.name))
        };
        if lines().take(count).any(same) {
            return Err("a file is listed twice");
        }
        count += 1;
    }
    if count == 0 {
        return Err("the list is empty");
    }
    if count > MAX_FILES {
        return Err("too many files");
    }
    Ok(lines().filter_map(|text| line(text).ok()))
}

/// The files that the steps up to `limit` need, and no other.
pub fn needed(list: &'static str, limit: u32) -> Result<impl Iterator<Item = File>, &'static str> {
    Ok(parse(list)?.filter(move |file| file.step <= limit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, string::String, vec::Vec};

    const SUM: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn check(text: String) -> Result<usize, &'static str> {
        parse(String::leak(text)).map(Iterator::count)
    }

    #[test]
    fn each_step_needs_its_files_and_those_before() {
        let names = |limit| -> Vec<_> {
            needed(LIST, limit)
                .unwrap()
                .map(|file| file.entry.name)
                .collect()
        };
        for limit in 0..3 {
            assert!(names(limit).is_empty());
        }
        assert_eq!(names(3), ["NETC_img_prod_encrypted.bin"]);
        assert_eq!(names(4).len(), 11);
        assert_eq!(names(99).len(), 11);
    }

    #[test]
    fn a_wrong_line_spoils_the_list() {
        assert_eq!(
            check(format!("# text\n{SUM} 5 a.bin 3\n{SUM} 6 b 4\n")),
            Ok(2)
        );
        for (text, why) in [
            (String::new(), "the list is empty"),
            (String::from("# only text\n"), "the list is empty"),
            (
                format!("{SUM} 5 a.bin 3\n\n"),
                "a checksum does not have 64 digits",
            ),
            (
                format!("{}x 5 a.bin 3", &SUM[1..]),
                "a checksum has a wrong digit",
            ),
            (format!("{SUM} 5 a.bin"), "a line is too short"),
            (format!("{SUM} 5 a.bin 3 4"), "a line is too long"),
            (format!("{SUM} x a.bin 3"), "a size is not a number"),
            (format!("{SUM} -5 a.bin 3"), "a size is not a number"),
            (format!("{SUM} 5 a.bin x"), "a step is not a number"),
            (format!("{SUM} 0 a.bin 3"), "a size or a step is too small"),
            (format!("{SUM} 5 a.bin 2"), "a size or a step is too small"),
            (format!("{SUM} 5 ../a 3"), "a file name is not a plain one"),
            (format!("{SUM} 5 a\\b 3"), "a file name is not a plain one"),
            (
                format!("{SUM} 5 a 3\n{SUM} 5 A 4"),
                "a file is listed twice",
            ),
        ] {
            assert_eq!(check(text), Err(why));
        }
        let many = |n: usize| (0..n).map(|i| format!("{SUM} 5 f{i} 3\n")).collect();
        assert_eq!(check(many(MAX_FILES)), Ok(MAX_FILES));
        assert_eq!(check(many(MAX_FILES + 1)), Err("too many files"));
    }
}
