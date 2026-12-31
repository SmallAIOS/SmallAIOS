// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The reader of compiled kernels against images that are put together here,
//! with invented code, in the layout of our build. A real image is in no
//! repository; the last test takes one from this PC.

extern crate std;

use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use std::println;

use super::image::{Image, Kind, Refused, MOST_KERNELS, MOST_MANIFEST};

/// An invented kernel.
#[derive(Clone)]
pub struct Fake {
    pub name: &'static str,
    pub code: usize,
    pub registers: u32,
    pub barriers: u32,
    pub shared: u32,
    pub parameters: Vec<Kind>,
}

use Kind::{Address, Number};

pub fn fake(name: &'static str, code: usize, registers: u32, parameters: &[Kind]) -> Fake {
    Fake {
        name,
        code,
        registers,
        barriers: 0,
        shared: 0,
        parameters: parameters.to_vec(),
    }
}

/// As our real ones: `vector_add`, `write_last`, and one with a barrier and
/// shared memory.
pub fn usual() -> Vec<Fake> {
    let mut pass_on = fake("pass_on", 256, 11, &[Address, Number]);
    pass_on.barriers = 1;
    pass_on.shared = 4096;
    vec![
        fake("write_last", 1024, 8, &[Address, Number]),
        fake("vector_add", 768, 12, &[Address, Address, Address, Number]),
        pass_on,
    ]
}

pub fn code_of(fake: &Fake) -> Vec<u8> {
    let seed = fake.name.len() * 31 + fake.registers as usize;
    (0..fake.code).map(|at| (at * 7 + seed) as u8 | 1).collect()
}

/// One section, before the file is put together.
#[derive(Clone)]
struct Part {
    name: String,
    kind: u32,
    flags: u64,
    link: u32,
    info: u32,
    align: u64,
    entry: u64,
    bytes: Vec<u8>,
    /// For shared memory, which has no bytes.
    memory: u64,
}

fn part(name: &str, kind: u32, flags: u64, link: u32, info: u32, align: u64, entry: u64) -> Part {
    Part {
        name: name.to_string(),
        kind,
        flags,
        link,
        info,
        align,
        entry,
        bytes: Vec::new(),
        memory: 0,
    }
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn attribute(number: u8, values: &[u32]) -> Vec<u8> {
    let length = values.len() as u8 * 4;
    [&[4, number, length, 0][..], &words(values)].concat()
}

/// Where all sections begin whose number other sections need.
struct Numbers {
    bank: u32,
    code: u32,
    shared: u32,
}

/// The sections of an image, after the empty one.
fn parts(fakes: &[Fake]) -> Vec<Part> {
    let count = fakes.len() as u32;
    // Names, strings, symbols, frames, attributes, then those of each kernel,
    // calls, actions, places in the frames.
    let bank = 6 + count + 3;
    let numbers = Numbers {
        bank,
        code: bank + count,
        shared: bank + 2 * count,
    };
    // Symbols: code and bank of each, a function inside the last, the kernels.
    let mut strings = vec![0];
    let mut symbols = vec![0; 24];
    let mut symbol = |name: &str, kind: u16, section: u32, value: u64, size: u64| {
        symbols.extend((strings.len() as u32).to_le_bytes());
        symbols.extend(kind.to_le_bytes());
        symbols.extend((section as u16).to_le_bytes());
        symbols.extend(value.to_le_bytes());
        symbols.extend(size.to_le_bytes());
        strings.extend(name.as_bytes());
        strings.push(0);
        symbols.len() as u32 / 24 - 1
    };
    let mut banks = Vec::new();
    for (i, fake) in (0..).zip(fakes) {
        symbol(&format!(".text.{}", fake.name), 3, numbers.code + i, 0, 0);
        let name = format!(".nv.constant0.{}", fake.name);
        banks.push(symbol(&name, 3, numbers.bank + i, 0, 0));
    }
    let last = numbers.code + count - 1;
    let inner = symbol("$inner", 0x22, last, 128, 64);
    let kernels: Vec<_> = (0..)
        .zip(fakes)
        .map(|(i, fake)| symbol(fake.name, 0x1012, numbers.code + i, 0, fake.code as u64))
        .collect();

    let mut all = vec![
        part(".shstrtab", 3, 0, 0, 0, 1, 0),
        part(".strtab", 3, 0, 0, 0, 1, 0),
        part(".symtab", 2, 0, 2, inner + 1, 8, 24),
        part(".debug_frame", 1, 0, 0, 0, 1, 0),
        part(".nv.info", 0x7000_0000, 0, 3, 0, 4, 0),
    ];
    all[1].bytes = strings;
    all[2].bytes = symbols;
    all[3].bytes = vec![0x5a; 40];
    all[4].bytes = attribute(0x11, &[inner, 0]);
    for (fake, symbol) in fakes.iter().zip(&kernels) {
        for (number, value) in [(0x2f, fake.registers), (0x11, 0), (0x12, 0)] {
            all[4].bytes.extend(attribute(number, &[*symbol, value]));
        }
    }
    for (i, fake) in (0..).zip(fakes) {
        let name = format!(".nv.info.{}", fake.name);
        let mut own = part(&name, 0x7000_0000, 0x40, 3, numbers.code + i, 4, 0);
        let mut parameters = Vec::new();
        let mut end = 0;
        for (number, kind) in (0..).zip(&fake.parameters) {
            let form = if *kind == Address {
                0x21_f500
            } else {
                0x11_f000
            };
            parameters.push(attribute(0x17, &[0, end << 16 | number, form]));
            end += kind.bytes();
        }
        own.bytes = [
            attribute(0x36, &[2]),
            attribute(0x37, &[126]),
            vec![1, 0x35, 0, 0],
            attribute(0x0a, &[banks[i as usize], end << 16 | 0x160]),
            vec![3, 0x19, end as u8, 0],
            // The last parameter first, as in ours.
            parameters.into_iter().rev().flatten().collect(),
            vec![3, 0x1b, 0xff, 0],
            attribute(0x1c, &[16, fake.code as u32 - 16]),
        ]
        .concat();
        if fake.barriers > 0 {
            own.bytes.extend(attribute(0x1e, &[0]));
        }
        all.push(own);
    }
    let mut calls = part(".nv.callgraph", 0x7000_0001, 0, 3, 0, 4, 8);
    calls.bytes = words(&[
        0,
        u32::MAX,
        0,
        u32::MAX - 1,
        0,
        u32::MAX - 2,
        0,
        u32::MAX - 3,
    ]);
    let mut actions = part(".nv.rel.action", 0x7000_000b, 0, 0, 0, 8, 8);
    actions.bytes = words(&[0x73, 0, 0x1100_0000, 0x3605_0025]);
    let mut places = part(".rel.debug_frame", 9, 0x40, 3, 4, 8, 16);
    places.bytes = vec![0xa5; 32];
    all.extend([calls, actions, places]);
    for (i, fake) in (0..).zip(fakes) {
        let name = format!(".nv.constant0.{}", fake.name);
        let mut bank = part(&name, 1, 0x42, 0, numbers.code + i, 4, 0);
        let bytes: u32 = fake.parameters.iter().map(|kind| kind.bytes()).sum();
        bank.bytes = vec![0; 0x160 + bytes as usize];
        all.push(bank);
    }
    for (fake, symbol) in fakes.iter().zip(&kernels) {
        let name = format!(".text.{}", fake.name);
        let flags = 6 | u64::from(fake.barriers) << 20;
        let info = fake.registers << 24 | symbol;
        let mut code = part(&name, 1, flags, 3, info, 128, 0);
        code.bytes = code_of(fake);
        all.push(code);
    }
    assert_eq!(all.len() + 1, numbers.shared as usize);
    for (i, fake) in (0..).zip(fakes).filter(|(_, fake)| fake.shared > 0) {
        let name = format!(".nv.shared.{}", fake.name);
        let mut shared = part(&name, 8, 0x43, 0, numbers.code + i, 16, 0);
        shared.memory = fake.shared.into();
        all.push(shared);
    }
    all
}

/// The file with these sections: header, sections, their table, and the four
/// parts for the loader.
fn assemble(parts: &[Part]) -> Vec<u8> {
    let mut parts = parts.to_vec();
    let mut names = vec![0];
    let mut name_places = Vec::new();
    for part in &parts {
        name_places.push(names.len() as u32);
        names.extend(part.name.as_bytes());
        names.push(0);
    }
    if let Some(first) = parts.first_mut().filter(|part| part.bytes.is_empty()) {
        first.bytes = names;
    }
    let mut file = vec![0; 64];
    let mut rows = vec![0; 64];
    let (mut loaded, mut shared, mut memory) = (Vec::new(), 0, 0);
    for (part, name) in parts.iter().zip(name_places) {
        file.resize(file.len().next_multiple_of(part.align as usize), 0);
        let at = file.len() as u64;
        let size = part.memory + part.bytes.len() as u64;
        file.extend(&part.bytes);
        if part.kind == 8 {
            shared = at;
            memory += part.memory;
        } else if part.name.starts_with(".text.") || part.name.starts_with(".nv.constant") {
            loaded.extend([at, at + size]);
        }
        rows.extend(words(&[name, part.kind]));
        for long in [part.flags, 0, at, size] {
            rows.extend(long.to_le_bytes());
        }
        rows.extend(words(&[part.link, part.info]));
        rows.extend(part.align.to_le_bytes());
        rows.extend(part.entry.to_le_bytes());
    }
    file.resize(file.len().next_multiple_of(8), 0);
    let table = file.len() as u64;
    let count = rows.len() / 64;
    file.extend(rows);
    let segments = file.len() as u64;
    let start = loaded.iter().min().copied().unwrap_or(0);
    let length = loaded.iter().max().copied().unwrap_or(0) - start;
    for (kind, rights, at, bytes, memory) in [
        (6, 5, segments, 224, 224),
        (1, 5, start, length, length),
        (1, 6, shared, 0, memory),
        (1, 5, segments, 224, 224),
    ] {
        file.extend(words(&[kind, rights]));
        for long in [at, 0, 0, bytes, memory, 8] {
            file.extend(long.to_le_bytes());
        }
    }
    let header = [
        &b"\x7fELF\x02\x01\x01\x33\x07\0\0\0\0\0\0\0\x02\0\xbe\0\x7e\0\0\0"[..],
        &[0; 8],
        &segments.to_le_bytes(),
        &table.to_le_bytes(),
        &[0x57, 5, 0x57, 0, 64, 0, 56, 0, 4, 0, 64, 0],
        &[count as u8, 0, 1, 0],
    ]
    .concat();
    file[..64].copy_from_slice(&header);
    file
}

const SUM: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// The checksum that every manifest here has.
fn sum(_: &[u8]) -> [u8; 32] {
    smallaios_kernel::model_files::checksum(SUM).unwrap()
}

fn manifest(bytes: usize, fakes: &[Fake]) -> String {
    let mut text = format!(
        "smallaios-gpu-kernels 1 sm_87\ntool rustc x\nptxas-options --opt-level=3\n\
         source {SUM} 5 src/lib.rs\nimage {SUM} {bytes} kernels-sm_87.cubin\n"
    );
    for fake in fakes {
        text += &format!("kernel {} barriers={}\n", fake.name, fake.barriers);
    }
    text
}

/// An image and its manifest, for tests that only want to use one. They live
/// for ever.
pub fn invented(fakes: &[Fake]) -> Image<'static> {
    let file = assemble(&parts(fakes)).leak();
    let manifest = manifest(file.len(), fakes).leak();
    Image::check(file, manifest.as_bytes(), sum).unwrap()
}

/// What becomes of a file, whatever its checksum.
fn verdict<'a>(file: &'a [u8], manifest: &'a str) -> Result<Image<'a>, Refused<'a>> {
    Image::check(file, manifest.as_bytes(), sum)
}

/// The refusal, as the person at the board reads it.
fn why(file: &[u8], fakes: &[Fake]) -> String {
    let manifest = manifest(file.len(), fakes);
    let why = verdict(file, &manifest).map(|_| ()).unwrap_err();
    why.to_string()
}

#[test]
fn an_image_like_ours_is_read() {
    let fakes = usual();
    let image = invented(&fakes);
    assert_eq!(image.kernels().count(), 3);
    for fake in &fakes {
        let kernel = image.kernel(fake.name).unwrap();
        assert_eq!(kernel.name(), fake.name);
        assert_eq!(kernel.code(), code_of(fake));
        assert_eq!(kernel.registers(), fake.registers);
        assert_eq!(kernel.barriers(), fake.barriers);
        assert_eq!(kernel.shared(), fake.shared);
        assert_eq!(kernel.parameters().collect::<Vec<_>>(), fake.parameters);
    }
    // 0x17c and 0x16c, as our real ones have.
    let bytes = |name| image.kernel(name).unwrap().bank_bytes();
    assert_eq!((bytes("vector_add"), bytes("write_last")), (380, 364));
    assert_eq!(image.kernel("vector_ad"), None);
}

#[test]
fn length_and_checksum_come_first() {
    let fakes = usual();
    let mut file = assemble(&parts(&fakes));
    let manifest = manifest(file.len(), &fakes);
    let other = |bytes: &[u8]| [bytes[0]; 32];
    let checked = Image::check(&file, manifest.as_bytes(), other);
    let wrong = "its checksum is not that of its manifest";
    assert_eq!(checked, Err(Refused::Image(wrong)));
    file.push(0);
    let never = |_: &[u8]| panic!("a file of another length");
    let checked = Image::check(&file, manifest.as_bytes(), never);
    let wrong = "its length is not that of its manifest";
    assert_eq!(checked, Err(Refused::Image(wrong)));
}

#[test]
fn the_manifest_must_be_ours() {
    let fakes = usual();
    let file = assemble(&parts(&fakes));
    let good = manifest(file.len(), &fakes);
    assert!(verdict(&file, &good).is_ok());
    let line = |number: usize| good.lines().nth(number - 1).unwrap();
    let image = line(5);
    for (from, to, wanted) in [
        (
            "kernels 1 sm_87",
            "kernels 2 sm_87",
            "line 1: another version",
        ),
        (
            "kernels 1 sm_87",
            "kernels 1 sm_86",
            "line 1: another version",
        ),
        ("tool", "wool", "line 2: an unknown word"),
        ("tool rustc x", "tool", "line 2: it is too short"),
        (image, "ptx x", "it names no image"),
        (
            image,
            &format!("{image}\n{image}"),
            "line 6: a second image",
        ),
        (
            image,
            &image.replace("ba78", "xa78"),
            "line 5: a checksum has a wrong digit",
        ),
        (
            image,
            &image.replace("ba78", "a78"),
            "line 5: a checksum does not have 64",
        ),
        (
            image,
            &image.replace(" kernels-", " ../kernels-"),
            "line 5: another name",
        ),
        (image, &format!("{image} x"), "line 5: it is too long"),
        (
            image,
            &format!("image {SUM} +5 x"),
            "line 5: the length is not a number",
        ),
        (
            image,
            &format!("image {SUM} 05 x"),
            "line 5: the length is not a number",
        ),
        (image, &format!("image {SUM}"), "line 5: it is too short"),
        ("barriers=1", "barriers=-1", "line 8: no number of barriers"),
        (
            "barriers=1",
            "barriers=99999999999",
            "line 8: no number of barriers",
        ),
        ("barriers=1", "barrier=1", "line 8: no number of barriers"),
        (
            "barriers=1",
            "barriers=2",
            "pass_on: its barriers are not those",
        ),
        (
            "kernel pass_on",
            "kernel pass/on",
            "line 8: a name that no kernel has",
        ),
        (
            "kernel pass_on",
            "kernel vector_add",
            "line 8: a kernel for the second time",
        ),
        (
            "kernel pass_on",
            "kernel pass_off",
            "pass_on: not in the manifest",
        ),
        (
            "kernel pass_on",
            "kernel more barriers=0\nkernel pass_on",
            "more: only in the manifest",
        ),
    ] {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        let bad = good.replace(from, to);
        let why = verdict(&file, &bad).map(|_| ()).unwrap_err().to_string();
        assert!(why.contains(wanted), "wanted '{wanted}', got '{why}'");
    }
    for (bad, wanted) in [
        (String::new(), "its end is missing"),
        (good[..good.len() - 1].to_string(), "its end is missing"),
        (format!("{good}\n"), "line 9: it is too short"),
        (
            good.clone() + &"ptx x\n".repeat(MOST_MANIFEST / 6),
            "it is too long",
        ),
        (
            good.split("kernel w").next().unwrap().to_string(),
            "it names no kernel",
        ),
    ] {
        let why = verdict(&file, &bad).map(|_| ()).unwrap_err().to_string();
        assert!(why.contains(wanted), "wanted '{wanted}', got '{why}'");
    }
    let many: String = (0..=MOST_KERNELS)
        .map(|i| format!("kernel k{i} barriers=0\n"))
        .collect();
    let bad = good.clone() + &many;
    assert!(matches!(
        verdict(&file, &bad),
        Err(Refused::Manifest("too many kernels", _))
    ));
    let bad = [good.as_bytes(), b"tool \xff\n"].concat();
    assert_eq!(
        Image::check(&file, &bad, sum),
        Err(Refused::Manifest("it is not text", 0))
    );
}

/// Every end but the right one.
#[test]
fn no_image_that_is_cut_off_is_read() {
    let fakes = usual();
    let file = assemble(&parts(&fakes));
    for end in 0..file.len() {
        let manifest = manifest(end, &fakes);
        assert!(verdict(&file[..end], &manifest).is_err(), "{end}");
    }
}

/// Where the code of all kernels is in a file.
fn is_code(image: &Image<'_>, file: &[u8], at: usize) -> bool {
    let at = file.as_ptr() as usize + at;
    image.kernels().any(|kernel| {
        let start = kernel.code().as_ptr() as usize;
        (start..start + kernel.code().len()).contains(&at)
    })
}

/// Whether two images say the same, apart from the code.
fn same(a: &Image<'_>, b: &Image<'_>) -> bool {
    let all = |image: &Image<'_>| -> Vec<_> {
        image
            .kernels()
            .map(|k| {
                let numbers = (k.registers(), k.barriers(), k.shared(), k.code().len());
                let parameters: Vec<_> = k.parameters().collect();
                (k.name().to_string(), numbers, parameters)
            })
            .collect()
    };
    all(a) == all(b)
}

/// Whatever is damaged is refused, or it does not matter: what we use is said
/// twice in the file, or can have only one value. Gives how many were refused.
fn no_damage_gets_through(file: &[u8], manifest: &str, bits: &[u8]) -> (usize, usize) {
    let whole = verdict(file, manifest).unwrap();
    let mut damaged = file.to_vec();
    let mut counts = (0, 0);
    let mut look = |damaged: &[u8], at: usize| match verdict(damaged, manifest) {
        Err(_) => counts.0 += 1,
        Ok(image) => {
            counts.1 += 1;
            assert!(same(&image, &whole), "another result, byte {at:#x}");
            let mut code = image.kernels().zip(whole.kernels());
            let same_code = code.all(|(a, b)| a.code() == b.code());
            assert!(same_code != is_code(&whole, file, at), "code, byte {at:#x}");
        }
    };
    for at in 0..file.len() {
        // Damage in the code cannot be seen, so a few bytes of it are enough.
        if is_code(&whole, file, at) && at % 61 != 0 {
            continue;
        }
        for bit in bits {
            damaged[at] ^= bit;
            look(&damaged, at);
            damaged[at] = file[at];
        }
    }
    // Lengths and places that are at the edge of what a number can be.
    for at in (0..file.len() - 8).step_by(4) {
        if is_code(&whole, file, at) || is_code(&whole, file, at + 7) {
            continue;
        }
        for value in [
            0,
            1,
            1 << 31,
            u64::MAX,
            u64::MAX - 63,
            1 << 63,
            file.len() as u64,
        ] {
            damaged[at..at + 8].copy_from_slice(&value.to_le_bytes());
            if damaged != file {
                look(&damaged, at);
            }
            damaged[at..at + 8].copy_from_slice(&file[at..at + 8]);
        }
    }
    counts
}

#[test]
fn a_damaged_image_is_refused_or_means_the_same() {
    let mut fakes = usual();
    fakes.remove(0);
    fakes[0].code = 128;
    let file = assemble(&parts(&fakes));
    let manifest = manifest(file.len(), &fakes);
    let (refused, same) = no_damage_gets_through(&file, &manifest, &[1, 2, 4, 8, 16, 32, 64, 128]);
    assert!(refused > 20 * same && same > 0, "{refused} {same}");
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, end: usize) -> usize {
        (self.next() >> 16) as usize % end
    }
}

/// Only that it comes back: whatever the bytes are, no panic and no end that
/// never comes.
#[test]
fn random_bytes_do_no_harm() {
    let mut dice = Dice(0x5eed_0007);
    let fakes = usual();
    let file = assemble(&parts(&fakes));
    let mut read = 0;
    for round in 0..20_000 {
        let mut damaged = if round % 4 == 0 {
            // Only noise, behind a header that is right or not.
            let length = dice.below(2000);
            let mut noise: Vec<u8> = (0..length).map(|_| dice.next() as u8).collect();
            let header = dice.below(65).min(length);
            noise[..header].copy_from_slice(&file[..header]);
            noise
        } else {
            file.clone()
        };
        for _ in 0..dice.below(8) {
            if damaged.is_empty() {
                break;
            }
            let at = dice.below(damaged.len());
            let from = dice.below(damaged.len());
            let length = dice.below(24).min(damaged.len() - at.max(from));
            match dice.below(3) {
                0 => damaged[at] = dice.next() as u8,
                1 => damaged.copy_within(from..from + length, at),
                _ => damaged[at..at + length].fill(0),
            }
        }
        let manifest = manifest(damaged.len(), &fakes);
        read += usize::from(verdict(&damaged, &manifest).is_ok());
        // A manifest of noise.
        let noise: Vec<u8> = (0..dice.below(300))
            .map(|_| dice.next() as u8 & 127)
            .collect();
        assert!(Image::check(&file, &noise, sum).is_err());
    }
    // Those that were changed in the code only, or in what nobody uses.
    assert!((1000..15_000).contains(&read), "{read}");
}

/// Change the sections, or what is in them, and see why it is refused.
#[test]
fn what_we_do_not_know_is_refused_by_its_name() {
    let fakes = usual();
    let good = parts(&fakes);
    let at = |name: &str| good.iter().position(|part| part.name == name).unwrap();
    let info = at(".nv.info.vector_add");
    let code = at(".text.vector_add");
    let bank = at(".nv.constant0.vector_add");
    let common = at(".nv.info");
    type Change<'a> = &'a dyn Fn(&mut Vec<Part>);
    let more = |name: &'static str| {
        move |parts: &mut Vec<Part>| {
            let mut new = part(name, 1, 0, 0, 0, 1, 0);
            new.bytes = vec![0; 16];
            parts.push(new);
        }
    };
    let cases: &[(Change<'_>, &str)] = &[
        (
            &more(".rel.text.vector_add"),
            ".rel.text.vector_add: a section of a kind",
        ),
        (
            &more(".rela.text.vector_add"),
            ".rela.text.vector_add: a section of a kind",
        ),
        (
            &more(".nv.constant2.vector_add"),
            ".nv.constant2.vector_add: a section of a kind",
        ),
        (&more(".nv.global"), ".nv.global: a section of a kind"),
        (
            &more(".nv.local.vector_add"),
            ".nv.local.vector_add: a section of a kind",
        ),
        (&more(".text."), ".text.: a section of a kind"),
        (&more(".debug_frame"), ".debug_frame: a second section"),
        (&more(".na\nme"), "section 19: it has no proper name"),
        (&|p| p[code].kind = 9, ".text.vector_add: another kind"),
        (&|p| p[code].flags |= 1, ".text.vector_add: other flags"),
        (
            &|p| p[code].flags |= 1 << 25,
            ".text.vector_add: other flags",
        ),
        (
            &|p| p[code].flags |= 1 << 20,
            "vector_add: its barriers are not those",
        ),
        (
            &|p| p[code].align = 64,
            ".text.vector_add: it does not lie as ours do",
        ),
        (
            &|p| p[code].info += 1 << 24,
            "vector_add: two different numbers of registers",
        ),
        (
            &|p| p[code].info %= 1 << 24,
            "vector_add: no such number of registers",
        ),
        (
            &|p| p[code].info -= 1,
            "vector_add: its code belongs to another symbol",
        ),
        (
            &|p| p[code].link = 2,
            ".text.vector_add: it is linked with another section",
        ),
        (
            &|p| p[bank].bytes[0x118] = 1,
            "vector_add: its constant bank is not empty",
        ),
        (
            &|p| p[bank].bytes.extend([0; 4]),
            ".nv.info.vector_add, attribute 0xa of form 4: another value",
        ),
        (
            &|p| p[bank].bytes.truncate(0x15c),
            "vector_add: a constant bank of another length",
        ),
        (
            &|p| p[bank].info -= 1,
            ".nv.constant0.vector_add: it belongs to another section",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x18, &[1])),
            ".nv.info.vector_add, attribute 0x18 of form 4: an attribute that we do not know",
        ),
        (
            &|p| p[info].bytes.extend([2, 0x1b, 1, 0]),
            "attribute 0x1b of form 2: an attribute that we do not know",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x2f, &[1, 2])),
            "attribute 0x2f of form 4: an attribute that we do not know",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x1e, &[16])),
            "attribute 0x1e of form 4: a kernel that needs a stack",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x36, &[2])),
            "attribute 0x36 of form 4: for the second time",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x37, &[125])),
            "attribute 0x37 of form 4: another value",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x1c, &[8])),
            "attribute 0x1c of form 4: another value",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x1c, &[768])),
            "attribute 0x1c of form 4: another value",
        ),
        (
            &|p| {
                p[info]
                    .bytes
                    .extend(attribute(0x17, &[0, 28 << 16 | 4, 0x11_f000]))
            },
            "vector_add: its parameters do not end",
        ),
        (
            &|p| {
                p[info]
                    .bytes
                    .extend(attribute(0x17, &[0, 28 << 16 | 5, 0x11_f000]))
            },
            "vector_add: its parameters have gaps",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x17, &[0, 3, 0x11_f000])),
            "attribute 0x17 of form 4: a parameter for the second time",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x17, &[0, 16, 0x11_f000])),
            "attribute 0x17 of form 4: too many parameters",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x17, &[1, 4, 0x11_f000])),
            "attribute 0x17 of form 4: another index",
        ),
        (
            &|p| p[info].bytes.extend(attribute(0x17, &[0, 4, 0x21_f000])),
            "a kind of parameter that we do not know",
        ),
        (
            &|p| p[info].bytes.extend([4, 0x36, 4]),
            ".nv.info.vector_add: an attribute that is cut off",
        ),
        (
            &|p| p[info].bytes.extend([4, 0x36, 4, 0]),
            ".nv.info.vector_add: an attribute that is cut off",
        ),
        (
            &|p| p[info].bytes.truncate(20),
            "vector_add: one of its attributes is missing",
        ),
        (
            &|p| p[common].bytes.extend(attribute(0x23, &[1, 0])),
            ".nv.info, attribute 0x23 of form 4: an attribute that we do not know",
        ),
        (
            &|p| p[common].bytes.extend(attribute(0x11, &[1, 0])),
            ".nv.info, attribute 0x11 of form 4: not about a function",
        ),
        (
            &|p| p[common].bytes.extend(attribute(0x11, &[8, 0])),
            ".nv.info, attribute 0x11 of form 4: for the second time",
        ),
        (
            &|p| p[common].bytes[8] = 16,
            ".nv.info, attribute 0x11 of form 4: a function that needs a stack",
        ),
        (
            &|p| p[common].bytes.truncate(12),
            "write_last: two different numbers of registers",
        ),
        (
            &|p| p[common].bytes.truncate(24),
            "write_last: nothing says that it needs no stack",
        ),
        (
            &|p| p[at(".nv.callgraph")].bytes[4] = 9,
            ".nv.callgraph: a kernel calls something",
        ),
        (
            &|p| p[at(".nv.rel.action")].bytes[0] = 9,
            ".nv.rel.action: other relocations",
        ),
        (
            &|p| p[at(".nv.shared.pass_on")].memory = 1 << 33,
            "pass_on: too much shared memory",
        ),
        (&|p| drop(p.pop()), "its parts for the loader are not those"),
        (
            &|p| p[at(".symtab")].info += 1,
            ".symtab: it counts its symbols",
        ),
        (
            &|p| p[at(".symtab")].link = 1,
            ".symtab: not linked with the strings",
        ),
        (
            &|p| p[at(".symtab")].bytes[0] = 1,
            ".symtab: its first entry must be empty",
        ),
        (
            &|p| p[at(".symtab")].bytes[24 + 4] = 1,
            ".text.write_last: a symbol of an unknown kind",
        ),
        (
            &|p| p[at(".symtab")].bytes[24 + 6] = 0,
            ".text.write_last: a symbol that is not in the file",
        ),
        (
            &|p| p[at(".symtab")].bytes[24 + 16] = 1,
            ".text.write_last: a symbol that does not fit",
        ),
        (
            &|p| p[at(".strtab")].name = ".strtax".to_string(),
            ".strtab: this section is missing",
        ),
    ];
    for (change, wanted) in cases {
        let mut parts = good.clone();
        change(&mut parts);
        let why = why(&assemble(&parts), &fakes);
        assert!(why.contains(wanted), "wanted '{wanted}', got '{why}'");
    }
    // Room for as many sections as there may be, and no more.
    let mut many = good.clone();
    many.resize(64, good[3].clone());
    assert!(why(&assemble(&many), &fakes).contains("too few or too many sections"));
}

#[test]
fn a_file_for_another_gpu_or_from_other_tools_is_refused() {
    let fakes = usual();
    let good = assemble(&parts(&fakes));
    let put = |at: usize, bytes: &[u8]| {
        let mut file = good.clone();
        file[at..at + bytes.len()].copy_from_slice(bytes);
        why(&file, &fakes)
    };
    for (at, bytes, wanted) in [
        (0, &[0x7e][..], "not a file as our build makes it"),
        (8, &[8], "not a file as our build makes it"),
        (16, &[1], "not a file as our build makes it"),
        (18, &[62], "for another machine"),
        (20, &[125], "from another version of the tools"),
        (48, &[0x56, 5, 0x56], "for another GPU"),
        (60, &[1, 0], "too few or too many sections"),
        (60, &[65, 0], "too few or too many sections"),
        (62, &[200, 0], "the names are in no section"),
        (62, &[2, 0], "the names are in another section"),
        (40, &[0xff; 8], "a table at a crooked place"),
        (
            40,
            &[0xf8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            "it ends too early",
        ),
        (40, &[0; 8], "it must be empty"),
    ] {
        let why = put(at, bytes);
        assert!(why.contains(wanted), "wanted '{wanted}', got '{why}'");
    }
    // Something behind the last part.
    let mut file = good.clone();
    file.push(0);
    assert!(why(&file, &fakes).contains("its last part does not end with it"));
    // The frames, which nobody reads: too long, so that they reach into what
    // follows, and too short, so that some of them belong to nobody.
    let table = u64::from_le_bytes(good[40..48].try_into().unwrap()) as usize;
    let size = table + 4 * 64 + 32;
    assert_eq!(good[size], 40);
    assert!(put(size, &[48]).contains("two of its parts overlap"));
    assert!(put(size, &[39]).contains("something lies between its parts"));
}

/// The image that `scripts/build_gpu_kernels.py` makes on this PC: read in
/// full, compared with what NVIDIA's own tool says, and damaged. Prints only
/// counts.
#[test]
#[ignore = "needs our own image from `just gpu-kernels`, in the directory ORIN_GPU_KERNELS"]
fn the_image_of_this_pc_is_read() {
    use std::{fs, path::PathBuf, process::Command};
    let directory = PathBuf::from(std::env::var_os("ORIN_GPU_KERNELS").expect("ORIN_GPU_KERNELS"));
    let path = directory.join("kernels-sm_87.cubin");
    let file = fs::read(&path).unwrap();
    let text = fs::read_to_string(directory.join("kernels-sm_87.manifest")).unwrap();
    let said = Command::new("sha256sum")
        .arg(&path)
        .output()
        .unwrap()
        .stdout;
    let said = String::from_utf8(said).unwrap();
    let real = smallaios_kernel::model_files::checksum(&said[..64]).unwrap();
    let image = Image::check(&file, text.as_bytes(), |_| real).unwrap();
    let shape = |name: &str| {
        let k = image.kernel(name).unwrap();
        let numbers = [k.registers(), k.barriers(), k.shared(), k.bank_bytes()];
        (k.code().len(), numbers, k.parameters().collect::<Vec<_>>())
    };
    // As the plan of step 8 has them.
    let adds = vec![Address, Address, Address, Number];
    assert_eq!(shape("vector_add"), (768, [12, 0, 0, 0x17c], adds.clone()));
    assert_eq!(
        shape("write_last"),
        (1024, [8, 0, 0, 0x16c], vec![Address, Number])
    );
    assert_eq!(shape("block_dot"), (1664, [16, 1, 4096, 0x17c], adds));
    let of_panel = vec![Address, Address, Address, Number, Number];
    assert_eq!(shape("mv_panel"), (3072, [37, 0, 0, 0x180], of_panel));
    // Steps 8 and 9 take it, and the pretend board computes with it.
    assert_eq!(super::vector::check_kernels(&image), Ok(()));
    assert_eq!(super::matrix::check_kernel(&image), Ok(()));
    let (file, text) = (file.clone().leak(), text.clone().leak());
    let kept = Image::check(file, text.as_bytes(), |_| real).unwrap();
    super::matrix_tests::an_image_gets_through(kept);
    // A second reader of the same file: the vendor's.
    let tool = std::env::var("CUOBJDUMP");
    let tool = tool.unwrap_or("/usr/local/cuda-12.6/bin/cuobjdump".to_string());
    let said = Command::new(tool).arg("-elf").arg(&path).output().unwrap();
    let said = String::from_utf8(said.stdout).unwrap();
    let mut compared = 0;
    for kernel in image.kernels() {
        let of = format!("\n.text.{}\n", kernel.name());
        let (_, rest) = said.split_once(&of).unwrap();
        let wanted = format!(
            "bar = {}\treg = {}\tlmem=0",
            kernel.barriers(),
            kernel.registers()
        );
        assert!(rest.starts_with(&wanted), "{}", kernel.name());
        compared += 1;
    }
    assert_eq!(compared, image.kernels().count());
    // The code reads from no other bank than 0, and there only what a launch
    // fills in: threads and blocks, the words for stack and base, parameters.
    let tool = std::env::var("NVDISASM");
    let tool = tool.unwrap_or("/usr/local/cuda-12.6/bin/nvdisasm".to_string());
    let said = Command::new(tool).arg("-c").arg(&path).output().unwrap();
    let said = String::from_utf8(said.stdout).unwrap();
    let mut reads = 0;
    for kernel in image.kernels() {
        let of = format!("\n.text.{}:\n", kernel.name());
        let (_, code) = said.split_once(&of).unwrap();
        let code = code.split("\n//-----").next().unwrap();
        for read in code.split("c[").skip(1) {
            let place = read.strip_prefix("0x0][0x").expect("another bank");
            let at = u32::from_str_radix(place.split(']').next().unwrap(), 16).unwrap();
            let known = matches!(at, 0..=0x14 | 0x28 | 0x118);
            let is_parameter = (0x160..kernel.bank_bytes()).contains(&at);
            assert!(known || is_parameter, "{} reads {at:#x}", kernel.name());
            reads += 1;
        }
    }
    assert!(reads >= 5 * compared);

    for end in 0..file.len() {
        let cut = text.replace(
            &format!(" {} kernels-sm_87.cubin", file.len()),
            &format!(" {end} kernels-sm_87.cubin"),
        );
        assert!(Image::check(&file[..end], cut.as_bytes(), |_| real).is_err());
    }
    // `sum` is what `verdict` takes for the checksum of any file.
    let text = text.replace(&said_sum(&text), SUM);
    let (refused, same) = no_damage_gets_through(&file, &text, &[1, 16, 128]);
    println!(
        "{compared} kernels, {reads} reads of bank 0, {} bytes: {} ends refused; of {} changes {refused} refused, \
         {same} without effect",
        file.len(),
        file.len(),
        refused + same
    );
}

/// The image's checksum in a manifest.
fn said_sum(manifest: &str) -> String {
    let line = manifest.lines().find(|line| line.starts_with("image "));
    line.unwrap()[6..70].to_string()
}
