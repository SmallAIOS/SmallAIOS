// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A launch against words worked out by hand, against NVIDIA's own names and
//! bits for them, against the second reader, and in a model of a GPU that
//! keeps results back until each cache was written out.

extern crate std;

use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

use super::channel::{Contents, What};
use super::finish::{finish, Hands};
use super::image::Kind::{Address, Number};
use super::image_tests::{code_of, fake, invented, usual, Fake};
use super::launch::{self, Argument, Asked, Pieces, Program};
use super::launch_reference::{FIELDS, METHODS};
use super::launch_walk::{look_again, time_of, Around, Change, CheckedLaunch, Idle, Notes, Wrong};
use super::page_tables::{page_entry, Rights, Tables};
use super::page_walk::Checked;
use super::region::{tests::lend, tests::twin, Ours, Piece, Region, PAGE};
use super::regs::{self, Register};
use super::sources::document;

/// Where the plan of step 8 puts things.
const CODE: u64 = 0x1000_0000;
const BANKS: u64 = 0x1001_0000;
const DESCRIPTORS: u64 = 0x1003_1000;
const INPUTS: u64 = 0x1006_0000;
const RESULTS: u64 = 0x1009_0000;
const RING: u64 = 0x40_0000;
const COMMANDS: u64 = 0x41_0000;
const MARKS: u64 = 0x42_0000;
/// Another piece, for the GPU's own programs alone.
const PRIVATE: u64 = 0x800_0000;

const A: u64 = INPUTS + 0x4000;
const B: u64 = INPUTS + 0x8000;
const C: u64 = RESULTS + 0x1000;
const SEED: Contents = Contents::new(0x5eed);

fn no_clean(_: Ours) {}

/// The channel's memory as step 7 will have it, and that for data.
struct Bench {
    tables: Option<Tables>,
    checked: Option<Checked>,
    ring: Piece,
    commands: Piece,
    marks: Piece,
    inputs: Piece,
    results: Piece,
    private: Piece,
}

impl Bench {
    fn new(region: &mut Region) -> Self {
        let mut take = |pages| region.take(pages * PAGE, PAGE).unwrap();
        let mut tables = Tables::new(take(16));
        let bench = [take(1), take(8), take(4), take(32), take(64), take(1)];
        let [ring, commands, marks, inputs, results, private] = bench;
        let private_rights = Rights {
            privileged: true,
            ..Rights::READ_WRITE
        };
        for (piece, place, rights) in [
            (&ring, RING, Rights::READ),
            (&commands, COMMANDS, Rights::READ),
            (&marks, MARKS, Rights::READ_WRITE),
            (&inputs, INPUTS, Rights::READ),
            (&results, RESULTS, Rights::READ_WRITE),
            (&private, PRIVATE, private_rights),
        ] {
            tables.map(piece, place, rights).unwrap();
        }
        Self {
            tables: Some(tables),
            checked: None,
            ring,
            commands,
            marks,
            inputs,
            results,
            private,
        }
    }

    /// The memory of the launches, with these kernels in it. Those used most.
    fn idle(&mut self, region: &mut Region) -> Idle<'static> {
        self.idle_with(region, &usual(), &["vector_add", "write_last", "pass_on"])
    }

    fn idle_with(&mut self, region: &mut Region, all: &[Fake], names: &[&str]) -> Idle<'static> {
        let pieces = Pieces::take(region).unwrap();
        let mut tables = self.tables.take().unwrap();
        pieces.map(&mut tables).unwrap();
        self.checked = Some(Checked::new(tables, no_clean).unwrap());
        let loaded = pieces.load(&invented(all), names, SEED).unwrap();
        Idle::check(loaded, self.checked.as_ref().unwrap(), no_clean).unwrap()
    }

    fn with<T>(&mut self, work: impl FnOnce(Around<'_>) -> T) -> T {
        work(Around {
            tables: self.checked.as_ref().unwrap(),
            ring: &mut self.ring,
            commands: &mut self.commands,
            marks: &mut self.marks,
            data: &[&self.inputs, &self.results, &self.private],
        })
    }

    fn prepare(
        &mut self,
        idle: Idle<'static>,
        asked: &Asked<'_>,
    ) -> Result<CheckedLaunch<'static>, Wrong> {
        self.with(|around| idle.prepare(asked, around, no_clean))
    }

    fn look(&self, idle: &Idle<'_>) -> Result<Notes, Wrong> {
        idle.look(self.checked.as_ref().unwrap(), no_clean)
    }

    /// Our address for the GPU's, by our own knowledge of the places.
    fn memory(&self, launches: [u64; 3], place: u64) -> u64 {
        let [code, banks, descriptors] = launches;
        [
            (RESULTS, self.results.address()),
            (INPUTS, self.inputs.address()),
            (DESCRIPTORS, descriptors),
            (BANKS, banks),
            (CODE, code),
            (MARKS, self.marks.address()),
            (COMMANDS, self.commands.address()),
            (RING, self.ring.address()),
        ]
        .into_iter()
        .find(|(start, _)| place >= *start)
        .map(|(start, memory)| memory + (place - start))
        .unwrap()
    }
}

/// Memory of a region, whoever owns it by Rust's rules.
fn peek(address: u64) -> u32 {
    // SAFETY: the callers pass addresses in a region that they hold.
    unsafe { (address as *const u32).read_volatile() }
}

fn poke(address: u64, value: u32) {
    // SAFETY: as above.
    unsafe { (address as *mut u32).write_volatile(value) }
}

fn peek_all(address: u64, count: u64) -> Vec<u32> {
    (0..count).map(|at| peek(address + at * 4)).collect()
}

const ADDS: [Argument; 4] = [
    Argument::Input {
        place: A,
        bytes: 4096,
    },
    Argument::Input {
        place: B,
        bytes: 4096,
    },
    Argument::Output {
        place: C,
        bytes: 4096,
    },
    Argument::Number(1024),
];

fn adds(program: Program<'static>) -> Asked<'static> {
    Asked {
        program,
        blocks: [4, 1, 1],
        threads: [256, 1, 1],
        arguments: &ADDS,
        number: 0x1234_5678,
    }
}

/// The start of code, banks and first descriptor: the pieces are taken one
/// after the other.
fn places(region: &mut Region) -> [u64; 3] {
    let code = region.rest().start();
    [code, code + 0x1_0000, code + 0x3_1000]
}

/// One launch of `vector_add` that is ready, and what is around it.
fn with_launch(work: impl FnOnce(&mut Bench, [u64; 3], CheckedLaunch<'static>, Asked<'static>)) {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let places = places(&mut region);
        let idle = bench.idle(&mut region);
        let asked = adds(idle.program("vector_add").unwrap());
        let launch = bench.prepare(idle, &asked).unwrap();
        work(&mut bench, places, launch, asked);
    });
}

/// The words of the plan's sections 8.2 and 8.3, which were worked out from the
/// class headers by a script of its own.
#[test]
fn the_first_two_launches_are_those_of_the_plan() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let idle = bench.idle(&mut region);
        let add = adds(idle.program("vector_add").unwrap());
        let rounds = [
            Argument::Output {
                place: C,
                bytes: 4096,
            },
            Argument::Number(1000),
        ];
        let last = Asked {
            program: idle.program("write_last").unwrap(),
            arguments: &rounds,
            number: 0xabcd,
            ..add
        };
        assert_eq!(idle.count(), 0);
        let launch = bench.prepare(idle, &add).unwrap();
        assert_eq!(launch.entries(), 3);
        let (mark, number) = launch.mark();
        assert_eq!(mark.start(), bench.marks.address() + 0x80);
        assert_eq!((mark.length(), number), (64, 0x1234_5678));
        let outputs: Vec<_> = launch.outputs().collect();
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].start(), bench.results.address() + 0x1000);
        assert_eq!(outputs[0].length(), 4096);
        let idle = launch.ended();
        assert_eq!(idle.count(), 1);
        let launch = bench.prepare(idle, &last).unwrap();
        assert_eq!(launch.entries(), 4);

        let expect = |place: u64, count: u64, words: &[(usize, u32)]| {
            let mut wanted = vec![0; count as usize];
            words.iter().for_each(|(at, word)| wanted[*at] = *word);
            let found = peek_all(bench.memory(launches, place), count);
            assert_eq!(found, wanted, "{place:#x}");
        };
        let common = [
            (4, 0x40),
            (5, 0xfc00_0000),
            (11, 0x0401_0000),
            (12, 4),
            (13, 1),
            (14, 1),
            (18, 0x0100_0030),
            (19, 0x0001_0001),
        ];
        let first = [
            (20, 0xc01),
            (32, 0x1001_0000),
            (33, 0xc4_0000),
            (48, 0x1000_0000),
        ];
        let second = [
            (20, 0x801),
            (32, 0x1001_0200),
            (33, 0xbc_0000),
            (48, 0x1000_0400),
        ];
        expect(DESCRIPTORS, 64, &[&common[..], &first].concat());
        expect(DESCRIPTORS + 256, 64, &[&common[..], &second].concat());
        expect(DESCRIPTORS + 512, 64, &[]);
        // Threads and blocks, then the parameters from 0x160 on.
        let head = [(0, 256), (1, 1), (2, 1), (3, 4), (4, 1), (5, 1)];
        let arguments = [
            (88, 0x1006_4000),
            (90, 0x1006_8000),
            (92, 0x1009_1000),
            (94, 1024),
        ];
        expect(BANKS, 128, &[&head[..], &arguments].concat());
        let arguments = [(88, 0x1009_1000), (90, 1000)];
        expect(BANKS + 512, 128, &[&head[..], &arguments].concat());
        let list = |descriptor: u32, number: u32, mark: u32| {
            [
                0x2001_20ad,
                descriptor,
                0x2001_20b0,
                3,
                0x2001_2044,
                0,
                0x2001_2087,
                0x14,
                0x2005_2056,
                number,
                0,
                mark,
                0,
                0,
            ]
        };
        let numbered = |words: [u32; 14]| -> Vec<_> { words.into_iter().enumerate().collect() };
        expect(COMMANDS, 256, &[]);
        let first = list(0x10_0310, 0x1234_5678, 0x42_0080);
        expect(COMMANDS + 0x400, 32, &numbered(first));
        let second = list(0x10_0311, 0xabcd, 0x42_00c0);
        expect(COMMANDS + 0x480, 32, &numbered(second));
        let ring = [(4, 0x41_0400), (5, 0x3800), (6, 0x41_0480), (7, 0x3800)];
        expect(RING, 1024, &ring);
        assert_eq!(bench.look(&launch.ended()), Ok(Notes::default()));
    });
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 8
    }
    fn within(&mut self, first: u64, last: u64) -> u32 {
        (first + self.next() % (last - first + 1)) as u32
    }
}

/// What bits first to last hold.
fn bits(words: &[u32], first: usize, last: usize) -> u64 {
    (first..=last).rev().fold(0, |value, bit| {
        value << 1 | u64::from(words[bit / 32] >> (bit % 32) & 1)
    })
}

/// Every field of NVIDIA's header, by its name, each constant bank its own.
fn header_fields() -> Vec<(String, usize, usize)> {
    let mut all = Vec::new();
    for (name, first, last, step) in FIELDS {
        if *step == 0 {
            all.push((name.to_string(), *first, *last));
            continue;
        }
        for bank in 0..8 {
            let name = format!("{name}({bank})");
            all.push((name, first + bank * step, last + bank * step));
        }
    }
    all
}

/// Random launches of all kinds of kernels: each of the 2048 bits is either in
/// a field of the header and has the value that belongs there, or is 0.
#[test]
fn every_bit_of_the_descriptor_is_as_the_header_says() {
    let fields = header_fields();
    let mut covered = [false; 2048];
    for (name, first, last) in &fields {
        assert!(first <= last && *last < 2048, "{name}");
        for bit in &mut covered[*first..=*last] {
            assert!(
                !core::mem::replace(bit, true),
                "{name}: a bit of two fields"
            );
        }
    }
    let mut dice = Dice(0x0dd5_eed5);
    // Registers, barriers and parameters at their edges, and between.
    let mut kernels = Vec::new();
    for (name, registers, barriers, parameters) in [
        ("k0", 1, 0, &[][..]),
        ("k1", 254, 31, &[Number]),
        ("k2", 12, 1, &[Address; 6]),
        ("k3", 8, 0, &[Address, Number, Number, Address]),
    ] {
        let mut kernel = fake(
            name,
            128 * (registers as usize % 5 + 1),
            registers,
            parameters,
        );
        kernel.barriers = barriers;
        kernels.push(kernel);
    }
    // One with shared memory, which is never started. Without any, the image
    // would have another form than ours.
    kernels.extend(usual().pop());
    let image = invented(&kernels);
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let pieces = Pieces::take(&mut region).unwrap();
        let mut tables = bench.tables.take().unwrap();
        pieces.map(&mut tables).unwrap();
        bench.checked = Some(Checked::new(tables, no_clean).unwrap());
        let names = ["k3", "k1", "k0", "k2"];
        let loaded = pieces.load(&image, &names, SEED).unwrap();
        let mut idle = Idle::check(loaded, bench.checked.as_ref().unwrap(), no_clean).unwrap();
        let mut code_places = Vec::new();
        let mut free = CODE;
        for name in names {
            code_places.push((name, free));
            let bytes = image.kernel(name).unwrap().code().len() as u64;
            free = (free + bytes).next_multiple_of(1024);
        }
        for round in 0..248u64 {
            let (name, code) = code_places[(round % 4) as usize];
            let program = idle.program(name).unwrap();
            let arguments: Vec<_> = (0..)
                .zip(program.kernel().parameters())
                .map(|(i, kind)| match kind {
                    Number => Argument::Number(dice.next() as u32),
                    Address => Argument::Input {
                        place: INPUTS + i * 64 + dice.next() % 1000 * 4,
                        bytes: 4,
                    },
                })
                .collect();
            let shapes = [
                [1024, 1, 1],
                [1, 1024, 1],
                [1, 1, 1024],
                [32, 4, 8],
                [1, 1, 1],
            ];
            let asked = Asked {
                program,
                blocks: match round {
                    0..4 => [u32::MAX, 0xffff, 0xffff],
                    _ => [(1, 1 << 32), (1, 1 << 16), (1, 1 << 16)]
                        .map(|(low, high)| dice.within(low, high - 1)),
                },
                threads: shapes[(round % 5) as usize],
                arguments: &arguments,
                number: dice.within(1, u32::MAX.into()),
            };
            let launch = bench.prepare(idle, &asked).unwrap();
            let place = DESCRIPTORS + 256 * round;
            let words = peek_all(bench.memory(launches, place), 64);
            let kernel = program.kernel();
            let bank = BANKS + 512 * round;
            for (field, first, last) in &fields {
                let wanted = match field.as_str() {
                    "SM_GLOBAL_CACHING_ENABLE" => 1,
                    "INVALIDATE_TEXTURE_HEADER_CACHE"
                    | "INVALIDATE_TEXTURE_SAMPLER_CACHE"
                    | "INVALIDATE_TEXTURE_DATA_CACHE"
                    | "INVALIDATE_SHADER_DATA_CACHE"
                    | "INVALIDATE_INSTRUCTION_CACHE"
                    | "INVALIDATE_SHADER_CONSTANT_CACHE" => 1,
                    // L1_SYSMEMBAR, and NO_CHECK.
                    "CWD_MEMBAR_TYPE" | "API_VISIBLE_CALL_LIMIT" => 1,
                    "CTA_RASTER_WIDTH" => asked.blocks[0].into(),
                    "CTA_RASTER_HEIGHT" => asked.blocks[1].into(),
                    "CTA_RASTER_DEPTH" => asked.blocks[2].into(),
                    "QMD_MAJOR_VERSION" => 3,
                    "CTA_THREAD_DIMENSION0" => asked.threads[0].into(),
                    "CTA_THREAD_DIMENSION1" => asked.threads[1].into(),
                    "CTA_THREAD_DIMENSION2" => asked.threads[2].into(),
                    "CONSTANT_BUFFER_VALID(0)" | "CONSTANT_BUFFER_INVALIDATE(0)" => 1,
                    "REGISTER_COUNT_V" => kernel.registers().into(),
                    "BARRIER_COUNT" => kernel.barriers().into(),
                    "CONSTANT_BUFFER_ADDR_LOWER(0)" => bank,
                    "CONSTANT_BUFFER_SIZE_SHIFTED4(0)" => match kernel.bank_bytes() {
                        0x160 => 0x16,
                        0x164 => 0x17,
                        0x190 => 0x19,
                        0x178 => 0x18,
                        other => panic!("{other:#x}"),
                    },
                    "PROGRAM_ADDRESS_LOWER" => code,
                    _ => 0,
                };
                assert_eq!(bits(&words, *first, *last), wanted, "{field}");
            }
            for (bit, _) in covered.iter().enumerate().filter(|(_, is)| !**is) {
                assert_eq!(bits(&words, bit, bit), 0, "bit {bit} has no name");
            }
            idle = launch.ended();
        }
        assert_eq!(bench.look(&idle), Ok(Notes::default()));
    });
}

/// The table in `sources.md` against the code, in both directions, and against
/// NVIDIA's names.
#[test]
fn the_fields_are_those_of_the_table() {
    let document = document();
    let (_, table) = document
        .split_once("### Fields of the launch descriptor")
        .unwrap();
    let (table, _) = table.split_once("\n## ").unwrap();
    let mut rows = Vec::new();
    for row in table.lines().filter(|line| line.ends_with("` |")) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        let [first, last] = [cells[2], cells[3]].map(|cell| cell.parse::<usize>().unwrap());
        let (name, step) = match cells[1].strip_suffix("(i)") {
            Some(name) => (name, true),
            None => (cells[1], false),
        };
        let in_header = FIELDS.iter().find(|field| field.0 == name).unwrap();
        assert_eq!((in_header.1, in_header.2), (first, last), "{name}");
        assert_eq!(in_header.3 != 0, step, "{name}");
        rows.push((cells[6].trim_matches('`'), (first as u32, last as u32)));
    }
    assert_eq!(rows, regs::LAUNCH_FIELDS);
}

/// The transcribed names and bits against the header itself.
#[test]
#[ignore = "needs NVIDIA's clc7c0qmd.h and clc7c0.h, in the directory NVIDIA_CLASS_HEADERS"]
fn the_transcribed_fields_are_those_of_the_header() {
    let directory = std::env::var("NVIDIA_CLASS_HEADERS").expect("NVIDIA_CLASS_HEADERS");
    let read = |name: &str| std::fs::read_to_string(format!("{directory}/{name}")).unwrap();
    let numbers = |text: &str| -> Vec<usize> {
        text.split(|c: char| !c.is_ascii_digit())
            .filter_map(|word| word.parse().ok())
            .collect()
    };
    let text = read("clc7c0qmd.h");
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.strip_prefix("#define NVC7C0_QMDV03_00_");
        let Some((name, value)) = line.and_then(|line| line.split_once(' ')) else {
            continue;
        };
        let Some((_, value)) = value.split_once("MW") else {
            continue;
        };
        found.push(match (name.strip_suffix("(i)"), &numbers(value)[..]) {
            (Some(name), [last, step, first, _]) => (name, *first, *last, *step),
            (None, [last, first]) => (name, *first, *last, 0),
            _ => panic!("{line:?}"),
        });
    }
    assert_eq!(found, FIELDS);
    let text = read("clc7c0.h");
    for (name, method, known) in METHODS {
        let start = format!("#define NVC7C0_{name}");
        let mut bits = 0;
        for line in text.lines().filter_map(|line| line.strip_prefix(&start)) {
            let (rest, value) = line.rsplit_once(' ').unwrap();
            if rest.trim().is_empty() {
                let value = u32::from_str_radix(&value[2..], 16).unwrap();
                assert_eq!(value, *method, "{name}");
            } else if let Some((last, first)) = value.split_once(':') {
                let [first, last]: [u32; 2] = [first, last].map(|n| n.parse().unwrap());
                (first..=last).for_each(|bit| bits |= 1 << bit);
            }
        }
        assert_eq!(bits, *known, "{name}");
    }
    std::println!("{} fields, {} methods", found.len(), METHODS.len());
}

/// Each value of our commands goes to a method of the header, and sets only
/// bits that this has.
#[test]
fn the_commands_are_methods_of_the_header() {
    with_launch(|bench, launches, _launch, _| {
        let words = peek_all(bench.memory(launches, COMMANDS + 0x400), 14);
        let mut at = 0;
        let mut names = Vec::new();
        while at < words.len() {
            let header = words[at];
            assert_eq!(header >> 29, 1);
            assert_eq!(header >> 13 & 7, 1, "subchannel");
            for value in 0..(header >> 16 & 0x1fff) {
                let method = (header & 0xfff) * 4 + value * 4;
                let known = METHODS.iter().find(|(_, number, _)| *number == method);
                let (name, _, bits) = known.unwrap();
                at += 1;
                assert_eq!(words[at] & !bits, 0, "{name}");
                names.push((*name, words[at]));
            }
            at += 1;
        }
        assert_eq!(
            names,
            [
                ("SEND_PCAS_A", 0x10_0310),
                ("SEND_SIGNALING_PCAS2_B", 3),
                ("WAIT_FOR_IDLE", 0),
                ("INVALIDATE_SHADER_CACHES", 1 << 4 | 1 << 2),
                ("SET_REPORT_SEMAPHORE_PAYLOAD_LOWER", 0x1234_5678),
                ("SET_REPORT_SEMAPHORE_PAYLOAD_UPPER", 0),
                ("SET_REPORT_SEMAPHORE_ADDRESS_LOWER", 0x42_0080),
                ("SET_REPORT_SEMAPHORE_ADDRESS_UPPER", 0),
                ("REPORT_SEMAPHORE_EXECUTE", 0),
            ]
        );
    });
}

/// Every single bit of what the GPU will read, and of the marks behind.
#[test]
fn the_second_reader_finds_every_changed_bit() {
    with_launch(|bench, launches, launch, asked| {
        let good = |bench: &mut Bench| bench.with(|around| look_again(&launch, &asked, around));
        assert_eq!(good(bench), Ok(()));
        let mut found = 0;
        for (place, words) in [
            (RING + 16, 4),
            (COMMANDS + 0x400, 32),
            (COMMANDS + 0x7ffc, 1),
            (DESCRIPTORS, 64),
            (BANKS, 128),
            (MARKS + 0x80, 16),
            (CODE, 4),
            (CODE + 764, 1),
        ] {
            for word in 0..words {
                let at = bench.memory(launches, place + word * 4);
                let before = peek(at);
                for bit in 0..32 {
                    poke(at, before ^ 1 << bit);
                    assert!(good(bench).is_err(), "{:#x} bit {bit}", place + word * 4);
                    found += 1;
                }
                poke(at, before);
            }
        }
        assert_eq!(found, 32 * (4 + 32 + 1 + 64 + 128 + 16 + 4 + 1));
        assert_eq!(good(bench), Ok(()));
    });
}

/// Wrong in a way that a single bit is not: what the second reader says.
#[test]
fn the_second_reader_says_what_is_wrong() {
    with_launch(|bench, launches, launch, asked| {
        let mut say = |changes: &[(u64, u32)]| -> String {
            let olds: Vec<_> = changes
                .iter()
                .map(|(place, value)| {
                    let at = bench.memory(launches, *place);
                    let old = peek(at);
                    poke(at, *value);
                    (at, old)
                })
                .collect();
            let looked = bench.with(|around| look_again(&launch, &asked, around));
            olds.into_iter().for_each(|(at, old)| poke(at, old));
            looked.map_or_else(|wrong| wrong.to_string(), |()| "nothing".into())
        };
        assert_eq!(say(&[]), "nothing");
        let list = COMMANDS + 0x400;
        for (changes, wanted) in [
            // Another launch's descriptor, bank and list, which are ours, too.
            (
                &[(list + 4, 0x10_0311)][..],
                "descriptor may not be at GPU address 0x10031100",
            ),
            (
                &[(DESCRIPTORS + 128, 0x1001_0200)],
                "constant bank may not be at GPU address 0x10010200",
            ),
            (
                &[(RING + 16, 0x41_0480)],
                "commands may not be at GPU address 0x410480",
            ),
            // The band before the descriptors, and what is no launch's memory.
            (
                &[(list + 4, 0x10_0300)],
                "descriptor may not be at GPU address 0x10030000",
            ),
            (
                &[(list + 4, 0x10_0600)],
                "descriptor may not be at GPU address 0x10060000",
            ),
            (
                &[(list + 4, 0x4000)],
                "descriptor may not be at GPU address 0x400000",
            ),
            // Code beside its beginning, of another kernel, in the results.
            (
                &[(DESCRIPTORS + 192, 0x1000_0040)],
                "code may not be at GPU address 0x10000040",
            ),
            (
                &[(DESCRIPTORS + 192, 0x1000_0400)],
                "code may not be at GPU address 0x10000400",
            ),
            (
                &[(DESCRIPTORS + 192, 0x1009_0000)],
                "code may not be at GPU address 0x10090000",
            ),
            (
                &[(DESCRIPTORS + 196, 1)],
                "code may not be at GPU address 0x110000000",
            ),
            // The mark in the inputs, in the results, and in another launch's line.
            (
                &[(list + 44, 0x1006_4000)],
                "mark may not be at GPU address 0x10064000",
            ),
            (
                &[(list + 44, 0x1009_1000)],
                "mark may not be at GPU address 0x10091000",
            ),
            (
                &[(list + 44, 0x42_00c0)],
                "mark may not be at GPU address 0x4200c0",
            ),
            (
                &[(list + 48, 1)],
                "mark may not be at GPU address 0x100420080",
            ),
            // The base that is added to each address.
            (&[(BANKS + 0x118, 4)], "constant banks, byte 0x118"),
            (&[(BANKS + 0x28, 16)], "constant banks, byte 0x28"),
            (
                &[(BANKS + 0x160, 0x1006_4004)],
                "constant banks, byte 0x160",
            ),
            (&[(DESCRIPTORS + 132, 0xcc_0000)], "the length of bank 0"),
            (&[(DESCRIPTORS + 132, 0xbc_0000)], "the length of bank 0"),
            (&[(DESCRIPTORS + 72, 0x0100_0023)], "not version 3.0"),
            (&[(DESCRIPTORS + 80, 0xc03)], "other banks than bank 0"),
            (
                &[(DESCRIPTORS + 100, 0x80_0000)],
                "a bit that no launch of ours sets",
            ),
            (
                &[(list + 12, 0xa)],
                "a descriptor that is not started as ours are",
            ),
            (
                &[(list + 28, 0x15)],
                "a method or a value that we do not know",
            ),
            (
                &[(list + 52, 1 << 3)],
                "a method or a value that we do not know",
            ),
            (
                &[(list + 52, 1 << 5)],
                "a method or a value that we do not know",
            ),
            (&[(list + 16, 0x2001_0044)], "not for the compute class"),
            (&[(list + 16, 0x6001_2044)], "a header of another kind"),
            (&[(list + 32, 0x2006_2056)], "a header of another kind"),
            (&[(list + 36, 7)], "another number for its mark"),
            (&[(list + 56, 1)], "byte 0x438: something behind them"),
            (&[(MARKS + 0x80, 0x1234_5678)], "marks, byte 0x80"),
            (&[(RING + 20, 0x3400)], "ring, byte 0x14"),
        ] {
            let why = say(changes);
            assert!(why.contains(wanted), "wanted '{wanted}', got '{why}'");
        }
    });
}

/// All orders of a list.
fn orders(left: &[usize]) -> Vec<Vec<usize>> {
    if left.is_empty() {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for (at, first) in left.iter().enumerate() {
        let mut rest = left.to_vec();
        rest.remove(at);
        for order in orders(&rest) {
            all.push([&[*first][..], &order].concat());
        }
    }
    all
}

/// A GPU that does commands one by one, and holds back what it may: the kernel
/// writes only at its very end, which comes when somebody waits for it. What it
/// wrote stays in the shader's caches until they are written back, then in the
/// GPU's cache until that is flushed. The CPU sees its old copy until it drops
/// that.
#[derive(Default)]
struct Model {
    commands: Vec<Vec<u32>>,
    runs: bool,
    in_shader: bool,
    in_cache: bool,
    in_memory: bool,
    cpu_sees: bool,
    mark: Option<u32>,
    /// What the CPU did, in order.
    did: Vec<String>,
    /// Which of its acts fails.
    fails: Option<usize>,
}

impl Model {
    /// The commands of a list: header and values.
    fn split(words: &[u32]) -> Vec<Vec<u32>> {
        let mut rest = words;
        let mut all = Vec::new();
        while let Some(header) = rest.first() {
            let (command, after) = rest.split_at(1 + (header >> 16 & 0x1fff) as usize);
            all.push(command.to_vec());
            rest = after;
        }
        all
    }

    fn do_commands(&mut self) {
        for command in core::mem::take(&mut self.commands) {
            match (command[0] & 0xfff) * 4 {
                0x2b4 => {}
                0x2c0 => self.runs = true,
                0x110 => self.in_shader |= core::mem::take(&mut self.runs),
                0x21c => self.in_cache |= core::mem::take(&mut self.in_shader),
                0x158 => self.mark = Some(command[1]),
                other => panic!("{other:#x}"),
            }
        }
    }

    fn act(&mut self, what: String) -> Result<(), usize> {
        self.did.push(what);
        match self.fails == Some(self.did.len() - 1) {
            true => Err(self.did.len() - 1),
            false => Ok(()),
        }
    }
}

impl Hands for Model {
    type Failure = usize;

    fn wait_for(&mut self, mark: Ours, number: u32) -> Result<(), usize> {
        self.act(format!("wait {}", mark.length()))?;
        self.do_commands();
        // A mark that never comes ends in the limit of step 8.
        (self.mark == Some(number)).then_some(()).ok_or(99)
    }

    fn flush(&mut self, register: Register) -> Result<(), usize> {
        self.act(format!("flush {:#x}", register.offset()))?;
        if register.offset() == 0x7_0010 {
            self.in_memory |= core::mem::take(&mut self.in_cache);
        }
        Ok(())
    }

    fn invalidate(&mut self, memory: Ours) {
        self.did.push(format!("drop {}", memory.length()));
        self.cpu_sees = self.in_memory;
    }
}

/// Design decision 14: only this order shows the CPU a result that a kernel
/// writes last, and the second reader refuses every other.
#[test]
fn only_the_order_of_decision_14_gives_the_result() {
    with_launch(|bench, launches, launch, asked| {
        let start = bench.memory(launches, COMMANDS + 0x400);
        let good = peek_all(start, 14);
        let commands = Model::split(&good);
        assert_eq!(commands.len(), 5);
        let mut right = 0;
        // Also with one of them left out: then the last words are zero.
        let all = orders(&[0, 1, 2, 3, 4]);
        let without = [0, 1, 2, 3, 4].map(|left_out| {
            let kept: Vec<_> = (0..5).filter(|which| *which != left_out).collect();
            orders(&kept)
        });
        for order in all.iter().chain(without.iter().flatten()) {
            let mut words: Vec<_> = order.iter().flat_map(|i| commands[*i].clone()).collect();
            let mut model = Model {
                commands: Model::split(&words),
                ..Model::default()
            };
            model.do_commands();
            // The CPU's half as it is, after a mark.
            for register in [regs::MEMORY_FLUSH, regs::CACHE_FLUSH, regs::MEMORY_FLUSH] {
                model.flush(register).unwrap();
            }
            let result = model.mark.is_some() && model.in_memory;

            words.resize(14, 0);
            for (at, word) in (start..).step_by(4).zip(&words) {
                poke(at, *word);
            }
            let looked = bench.with(|around| look_again(&launch, &asked, around));
            let is_ours = order == &[0, 1, 2, 3, 4];
            assert_eq!(looked.is_ok(), is_ours, "{order:?}");
            // The model knows neither that the mark must be last nor that the
            // descriptor comes first, so it accepts some that the reader does not.
            assert!(result || !is_ours);
            right += usize::from(is_ours);
            let place = |what: usize| order.iter().position(|which| *which == what);
            if let [Some(start), Some(wait), Some(back)] = [1, 2, 3].map(place) {
                let shown = start < wait && wait < back && place(4).is_some();
                assert_eq!(result, shown, "{order:?}");
            } else {
                assert!(!result, "{order:?}");
            }
        }
        assert_eq!((all.len(), right), (120, 1));
    });
}

#[test]
fn the_cpu_waits_then_flushes_then_drops_its_copies() {
    const ALL: [&str; 6] = [
        "wait 64",
        "flush 0x70000",
        "flush 0x70010",
        "flush 0x70000",
        "drop 4096",
        "drop 73728",
    ];
    for fails in [None, Some(0), Some(1), Some(2), Some(3)] {
        with_launch(|bench, launches, launch, _| {
            let words = peek_all(bench.memory(launches, COMMANDS + 0x400), 14);
            let mut model = Model {
                commands: Model::split(&words),
                fails,
                ..Model::default()
            };
            let finished = finish(&mut model, launch);
            match fails {
                None => {
                    assert!(model.cpu_sees);
                    assert_eq!(model.did, ALL);
                    assert_eq!(finished.unwrap().into_idle().count(), 1);
                }
                // Nothing after a failure, and no memory for another launch.
                Some(at) => {
                    assert_eq!(finished.unwrap_err(), at);
                    assert_eq!(model.did, ALL[..=at]);
                    assert!(!model.cpu_sees);
                }
            }
        });
    }
    // Another number than this launch's is no end.
    with_launch(|bench, launches, launch, _| {
        let mut words = peek_all(bench.memory(launches, COMMANDS + 0x400), 14);
        words[9] += 1;
        let mut model = Model {
            commands: Model::split(&words),
            ..Model::default()
        };
        assert_eq!(finish(&mut model, launch).unwrap_err(), 99);
        assert_eq!(model.did, ALL[..1]);
    });
}

/// After a launch: what changes in its descriptor is only told, all else is
/// judged.
#[test]
fn a_used_descriptor_is_only_told_after_a_launch() {
    with_launch(|bench, launches, launch, asked| {
        let idle = launch.ended();
        assert_eq!(bench.look(&idle), Ok(Notes::default()));
        let descriptor = bench.memory(launches, DESCRIPTORS);
        let set: Vec<_> = (0..64)
            .filter(|at| peek(descriptor + at * 4) != 0)
            .collect();
        assert_eq!(set.len(), 12);
        for word in 0..64 {
            let at = descriptor + word * 4;
            let before = peek(at);
            for value in [before ^ 1, before ^ 1 << 31, !before] {
                poke(at, value);
                let looked = bench.look(&idle);
                let notes = Notes {
                    descriptors: 1,
                    words: 1 << word,
                };
                assert_eq!(looked, Ok(notes));
                let change = Change {
                    launch: 0,
                    written: before,
                    now: value,
                };
                assert_eq!(idle.changed_word(word as usize), Some(change));
                assert_eq!(idle.changed_word(word as usize ^ 1), None);
            }
            poke(at, before);
        }
        // The hardware used its words, and the next launch goes on.
        for word in [0, 3, 7, 57, 61] {
            poke(descriptor + word * 4, 0xdead_beef);
        }
        let idle = bench.prepare(idle, &asked).unwrap().ended();
        let words = 1 << 0 | 1 << 3 | 1 << 7 | 1 << 57 | 1 << 61;
        let notes = Notes {
            descriptors: 1,
            words,
        };
        assert_eq!(bench.look(&idle), Ok(notes));
        // Everything else that nobody may have changed.
        for (place, wanted) in [
            (
                DESCRIPTORS - 4,
                Wrong::Byte("bands beside the descriptors", 0xffc),
            ),
            (
                DESCRIPTORS + 0x1_0000,
                Wrong::Byte("bands beside the descriptors", 0x1_1000),
            ),
            (DESCRIPTORS + 0x200, Wrong::Byte("descriptors", 0x1200)),
            (DESCRIPTORS + 0xfffc, Wrong::Byte("descriptors", 0x1_0ffc)),
            (BANKS + 0x28, Wrong::Byte("constant banks", 0x28)),
            (BANKS + 0x3fc, Wrong::Byte("constant banks", 0x3fc)),
            (BANKS + 0x400, Wrong::Byte("constant banks", 0x400)),
            (BANKS + 0x1_fffc, Wrong::Byte("constant banks", 0x1_fffc)),
            (CODE, Wrong::Byte("code", 0)),
            (CODE + 0x304, Wrong::Byte("code", 0x304)),
            (CODE + 0x404, Wrong::Byte("code", 0x404)),
            (CODE + 0xfffc, Wrong::Byte("code", 0xfffc)),
        ] {
            // The page before the first descriptor is in the same piece.
            let at = match place {
                0x1003_0ffc => descriptor - 4,
                place => bench.memory(launches, place),
            };
            let before = peek(at);
            poke(at, before ^ 1);
            assert_eq!(bench.look(&idle), Err(wanted), "{place:#x}");
            poke(at, before);
        }
        assert_eq!(bench.look(&idle), Ok(notes));
    });
}

#[test]
fn a_used_or_dirty_place_is_not_used_again() {
    for (place, wanted) in [
        (DESCRIPTORS + 256, Wrong::Byte("descriptors", 0x1100)),
        (BANKS + 512 + 8, Wrong::Byte("constant banks", 0x208)),
        (MARKS + 0xc0, Wrong::Byte("marks", 0xc0)),
        (RING + 32, Wrong::Byte("ring", 32)),
    ] {
        with_launch(|bench, launches, launch, asked| {
            poke(bench.memory(launches, place), 5);
            let looked = bench.prepare(launch.ended(), &asked);
            assert_eq!(looked.unwrap_err(), wanted, "{place:#x}");
        });
    }
}

/// What the GPU does with a launch that is ready: it leaves the mark.
fn leave_mark(bench: &Bench, launch: &CheckedLaunch<'_>) {
    let (mark, number) = launch.mark();
    poke(mark.start(), number);
    poke(mark.start() + 8, number);
    assert!(mark.start() < bench.marks.address() + bench.marks.length());
}

/// Bring so many launches behind each other to their end, and give the memory
/// back. `see` gets each that is ready, with its number.
fn many(
    bench: &mut Bench,
    idle: Idle<'static>,
    count: u32,
    mut see: impl FnMut(&mut Bench, u32, &CheckedLaunch<'static>),
) -> Idle<'static> {
    let mut idle = idle;
    for number in 0..count {
        let asked = Asked {
            number: 0x5a08_0001 + number,
            ..adds(idle.program("vector_add").unwrap())
        };
        let launch = bench.prepare(idle, &asked).unwrap();
        see(bench, number, &launch);
        leave_mark(bench, &launch);
        idle = launch.ended();
    }
    idle
}

/// Places go round after 248 launches, the ring after 512 entries, of which the
/// first two were the channel's own.
#[test]
fn places_and_ring_go_round() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let idle = bench.idle(&mut region);
        let mut seen = 0;
        let idle = many(&mut bench, idle, 1100, |bench, number, launch| {
            // Launch, its place, its entry, and the put pointer behind it.
            let (place, entry, put) = match number {
                0 => (0, 2, 3),
                247 => (247, 249, 250),
                248 => (0, 250, 251),
                249 => (1, 251, 252),
                495 => (247, 497, 498),
                496 => (0, 498, 499),
                508 => (12, 510, 511),
                509 => (13, 511, 0),
                510 => (14, 0, 1),
                511 => (15, 1, 2),
                512 => (16, 2, 3),
                760 => (16, 250, 251),
                1021 => (29, 511, 0),
                1022 => (30, 0, 1),
                _ => return,
            };
            seen += 1;
            assert_eq!(launch.entries(), put, "{number}");
            let at = |place| bench.memory(launches, place);
            let (mark, wanted) = launch.mark();
            assert_eq!(mark.start(), at(MARKS + 0x80 + place * 64));
            assert_eq!(wanted, 0x5a08_0001 + number);
            assert_eq!(peek(mark.start()), 0);
            let list = COMMANDS + 0x400 + place * 128;
            let words = [list as u32, 14 << 10];
            assert_eq!(peek_all(at(RING + entry * 8), 2), words, "{number}");
            let commands = peek_all(at(list), 14);
            assert_eq!(commands[1], ((DESCRIPTORS + place * 256) >> 8) as u32);
            assert_eq!(commands[9], wanted);
            assert_eq!(commands[11], (MARKS + 0x80 + place * 64) as u32);
            // The low half of the bank's address, in the descriptor.
            let bank = peek(at(DESCRIPTORS + place * 256) + 128);
            assert_eq!(bank, (BANKS + place * 512) as u32);
        });
        assert_eq!((seen, idle.count()), (14, 1100));
        assert_eq!(bench.look(&idle), Ok(Notes::default()));
        assert_eq!(idle.look_at_ring(&bench.ring, no_clean), Ok(()));
        // Of the clocks in the marks the last launch at a place has its own.
        assert_eq!(time_of(bench.marks.view(), 1099), Some(0x5a08_044c));
        assert_eq!(time_of(bench.marks.view(), 1099 - 248), Some(0x5a08_044c));
    });
}

/// Every word of a place that is used again, and of the ring, before the
/// doorbell. (Every bit of a new place is changed in the test above.)
#[test]
fn every_changed_word_of_a_place_used_again_is_found() {
    for before in [248, 510, 515] {
        lend(|mut region| {
            let mut bench = Bench::new(&mut region);
            let launches = places(&mut region);
            let idle = bench.idle(&mut region);
            let idle = many(&mut bench, idle, before, |_, _, _| ());
            let asked = Asked {
                number: 0x77,
                ..adds(idle.program("vector_add").unwrap())
            };
            let launch = bench.prepare(idle, &asked).unwrap();
            let place = u64::from(before % 248);
            let good = |bench: &mut Bench| bench.with(|a| look_again(&launch, &asked, a));
            assert_eq!(good(&mut bench), Ok(()));
            // The first two entries are the channel's own until they are used.
            let own = if before == 515 { 0 } else { 2 };
            for (start, words) in [
                (DESCRIPTORS + place * 256, 64),
                (BANKS + place * 512, 128),
                (COMMANDS + 0x400 + place * 128, 32),
                (MARKS + 0x80 + place * 64, 16),
                (RING + own * 8, 1024 - own * 2),
            ] {
                // Entry 1 of the ring is the channel's until launch 511.
                for word in (0..words).filter(|w| before != 510 || start != RING + 16 || *w > 0) {
                    let at = bench.memory(launches, start + word * 4);
                    let old = peek(at);
                    for bits in [1 << (word % 32), 1 << (31 - word % 32)] {
                        poke(at, old ^ bits);
                        let found = good(&mut bench);
                        assert!(found.is_err(), "{before}: {start:#x} {word} {bits:#x}");
                    }
                    poke(at, old);
                }
            }
            assert_eq!(good(&mut bench), Ok(()));
            // Nobody but the chip may have changed a bank of an old launch, and
            // it is looked at before it is written over.
            let next = (place + 1) * 512;
            poke(bench.memory(launches, BANKS + next + 8), 9);
            let looked = bench.prepare(launch.ended(), &asked).unwrap_err();
            let wanted = Wrong::Byte("constant banks", next as usize + 8);
            assert_eq!(looked, wanted);
        });
    }
}

/// Memory of the launch before in a place: what a CPU would have that forgot
/// to write or to clean. Each is refused before the doorbell.
#[test]
fn what_an_old_launch_has_left_is_refused() {
    for (start, words, wanted) in [
        (DESCRIPTORS, 64, "descriptor"),
        (BANKS, 128, "bank"),
        (COMMANDS + 0x400, 32, "commands"),
        (MARKS + 0x80, 16, "marks"),
        (RING + 250 * 8, 2, "ring"),
    ] {
        lend(|mut region| {
            let mut bench = Bench::new(&mut region);
            let launches = places(&mut region);
            let idle = bench.idle(&mut region);
            let last = idle.program("write_last").unwrap();
            let idle = many(&mut bench, idle, 248, |_, _, _| ());
            let at = bench.memory(launches, start);
            let old = peek_all(at, words);
            let arguments = [ADDS[2], Argument::Number(5)];
            let asked = Asked {
                program: last,
                arguments: &arguments,
                ..adds(last)
            };
            let launch = bench.prepare(idle, &asked).unwrap();
            for (at, word) in (at..).step_by(4).zip(old) {
                poke(at, word);
            }
            let found = bench.with(|around| look_again(&launch, &asked, around));
            let found = found.unwrap_err().to_string();
            assert!(found.contains(wanted), "{wanted}: {found}");
        });
    }
}

/// What the hardware did to a descriptor is remembered when it is written over.
#[test]
fn changes_of_old_descriptors_stay_told() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let idle = bench.idle(&mut region);
        let mut old = 0;
        let idle = many(&mut bench, idle, 260, |bench, number, _| {
            let at = bench.memory(launches, DESCRIPTORS + u64::from(number % 248) * 256);
            match number {
                3 => poke(at + 7 * 4, 0x40),
                251 => old = peek(at + 7 * 4),
                255 => poke(at + 9 * 4, 0x50),
                _ => {}
            }
        });
        assert_eq!(old, 0);
        let notes = Notes {
            descriptors: 2,
            words: 1 << 7 | 1 << 9,
        };
        assert_eq!(bench.look(&idle), Ok(notes));
        assert_eq!(idle.changed_word(7), None);
        assert_eq!(idle.changed_word(9).unwrap().launch, 255);
    });
}

/// What may not be started, and why.
#[test]
fn a_wrong_launch_is_refused() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let mut idle = Some(bench.idle(&mut region));
        let memory = idle.as_ref().unwrap();
        let program = |name| memory.program(name).unwrap();
        assert_eq!(memory.program("block_dot"), None);
        let good = adds(program("vector_add"));
        let shared = program("pass_on");
        let more = [&ADDS[..], &[Argument::Number(1)]].concat();
        let swapped = [ADDS[3], ADDS[0], ADDS[1], ADDS[2]];
        let two = [Argument::Output { place: C, bytes: 4 }, Argument::Number(1)];
        let threads = "no blocks, no threads, or too many threads in a block";
        let large = "a value is too large for the descriptor";
        // The builder refuses before it writes, so its memory can be used on.
        let Pieces { .. } = {
            let mut pieces = Pieces::take(&mut region).unwrap();
            for (asked, wanted) in [
                (
                    Asked {
                        blocks: [0, 1, 1],
                        ..good
                    },
                    threads,
                ),
                (
                    Asked {
                        threads: [256, 0, 1],
                        ..good
                    },
                    threads,
                ),
                (
                    Asked {
                        threads: [1025, 1, 1],
                        ..good
                    },
                    threads,
                ),
                (
                    Asked {
                        threads: [32, 32, 2],
                        ..good
                    },
                    threads,
                ),
                (
                    Asked {
                        threads: [1 << 16, 1 << 16, 1],
                        ..good
                    },
                    threads,
                ),
                (
                    Asked {
                        blocks: [1, 1 << 16, 1],
                        ..good
                    },
                    large,
                ),
                (
                    Asked {
                        blocks: [1, 1, 1 << 16],
                        ..good
                    },
                    large,
                ),
                (Asked { number: 0, ..good }, "a mark of 0 cannot be seen"),
                (
                    Asked {
                        arguments: &ADDS[..3],
                        ..good
                    },
                    "an argument is missing",
                ),
                (
                    Asked {
                        arguments: &more,
                        ..good
                    },
                    "the arguments are not those of the kernel",
                ),
                (
                    Asked {
                        arguments: &swapped,
                        ..good
                    },
                    "the arguments are not those of the kernel",
                ),
                (
                    Asked {
                        program: shared,
                        arguments: &two,
                        ..good
                    },
                    "no kernel with shared memory can be started yet",
                ),
            ] {
                let Bench {
                    ring,
                    commands,
                    marks,
                    ..
                } = &mut bench;
                let wrote = launch::write(&mut pieces, 0, &asked, [commands, ring, marks]);
                assert_eq!(wrote, Err(wanted));
            }
            let mut short = region.take(PAGE, PAGE).unwrap();
            let Bench {
                ring,
                commands,
                marks,
                ..
            } = &mut bench;
            let wanted = Err("the channel has no place for this launch");
            let late = launch::write(&mut pieces, 24, &good, [&mut short, ring, marks]);
            assert_eq!(late, wanted);
            let late = launch::write(&mut pieces, 63, &good, [commands, ring, &mut short]);
            assert_eq!(late, wanted);
            for piece in [
                &pieces.banks,
                &pieces.descriptors,
                &bench.ring,
                &bench.commands,
                &short,
            ] {
                assert_eq!(piece.view().not_zero(0..piece.length() as usize), None);
            }
            pieces
        };
        // A program of other memory.
        let other = invented(&[fake("other", 128, 5, &[Number]), usual().remove(2)]);
        let pieces = Pieces::take(&mut region).unwrap();
        let loaded = pieces.load(&other, &["other"], SEED).unwrap();
        let foreign = Asked {
            program: loaded.programs[0].unwrap(),
            ..good
        };
        let refused = bench.prepare(idle.take().unwrap(), &foreign);
        let wanted = Wrong::Asked("its program is not in this memory");
        assert_eq!(refused.unwrap_err(), wanted);
    });
}

/// Each address that a kernel gets, against what the page tables show.
/// 128 rows of 256 weights, a vector behind them, and their product.
const PRODUCT: [Argument; 5] = [
    Argument::Input {
        place: INPUTS,
        bytes: 0x1_0000,
    },
    Argument::Input {
        place: INPUTS + 0x1_0000,
        bytes: 1024,
    },
    Argument::Output {
        place: C,
        bytes: 512,
    },
    Argument::Number(128),
    Argument::Number(256),
];

/// Prepare one matrix product. The change is to its arguments and its shape.
fn product(change: impl FnOnce(&mut [Argument; 5], &mut Asked<'_>)) -> Result<(), Wrong> {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let kinds = [Address, Address, Address, Number, Number];
        let all = [
            fake("mv_panel", 7936, 40, &kinds),
            usual().pop().expect("the kernel with shared memory"),
        ];
        let idle = bench.idle_with(&mut region, &all, &["mv_panel"]);
        let mut arguments = PRODUCT;
        let mut asked = Asked {
            program: idle.program("mv_panel").unwrap(),
            blocks: [1, 1, 1],
            threads: [128, 1, 1],
            arguments: &[],
            number: 7,
        };
        change(&mut arguments, &mut asked);
        let asked = Asked {
            arguments: &arguments,
            ..asked
        };
        bench.prepare(idle, &asked).map(|_| ())
    })
}

#[test]
fn rows_and_columns_of_a_product_are_those_of_its_memory() {
    use Argument::{Input, Output};
    assert_eq!(product(|_, _| ()), Ok(()));
    let sizes = Err(Wrong::Asked("rows and columns are not those of its memory"));
    for (number, value) in [
        (3, 0),
        (3, 127),
        (3, 129),
        (3, 256),
        (4, 0),
        (4, 252),
        (4, 254),
        (4, 260),
        (4, 1 << 31),
        (4, u32::MAX),
    ] {
        let changed = product(|arguments, _| arguments[number] = Argument::Number(value));
        assert_eq!(changed, sizes, "{number}: {value}");
    }
    for (number, bytes) in [
        (0, 0xfffc),
        (0, 0x1_0004),
        (1, 1020),
        (1, 1028),
        (2, 508),
        (2, 516),
    ] {
        let changed = product(|arguments, _| match &mut arguments[number] {
            Input { bytes: old, .. } | Output { bytes: old, .. } => *old = bytes,
            Argument::Number(_) => unreachable!(),
        });
        assert_eq!(changed, sizes, "{number}: {bytes} bytes");
    }
    // Too few blocks leave rows out, too many or too large ones go beyond.
    assert_eq!(product(|_, asked| asked.blocks = [2, 1, 1]), sizes);
    assert_eq!(product(|_, asked| asked.blocks = [1, 2, 1]), sizes);
    assert_eq!(product(|_, asked| asked.threads = [64, 1, 1]), sizes);
    assert_eq!(product(|_, asked| asked.threads = [128, 2, 1]), sizes);
    let twice = product(|arguments, asked| {
        // Twice the rows and half the columns, in the same memory.
        arguments[1] = Input {
            place: INPUTS + 0x1_0000,
            bytes: 512,
        };
        arguments[2] = Output {
            place: C,
            bytes: 1024,
        };
        arguments[3] = Argument::Number(256);
        arguments[4] = Argument::Number(128);
        asked.blocks = [2, 1, 1];
    });
    assert_eq!(twice, Ok(()));
    for (number, place, bytes, what) in [
        (0, INPUTS + 128, 0x1_0000, "matrix"),
        (1, INPUTS + 0x1_0008, 1024, "vector"),
    ] {
        let changed = product(|arguments, _| arguments[number] = Input { place, bytes });
        assert_eq!(changed, Err(Wrong::Address(what, place)));
    }
}

/// The second reader remembers what the tables showed. A later look finds each
/// change.
#[test]
fn changed_page_tables_are_found() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let idle = bench.idle(&mut region);
        bench.look(&idle).unwrap();
        let tables = bench.checked.as_ref().unwrap().memory();
        let old = page_entry(bench.inputs.address(), Rights::READ);
        let new = page_entry(bench.inputs.address(), Rights::READ_WRITE);
        let is_there = |at: &u64| peek(*at) == old as u32 && peek(at + 4) == (old >> 32) as u32;
        let mut entries = (tables.start()..tables.start() + tables.length() as u64).step_by(8);
        let entry = entries.find(is_there).expect("no such entry");
        poke(entry, new as u32);
        let changed = Wrong::Asked("the page tables show something else now");
        assert_eq!(bench.look(&idle).unwrap_err(), changed);
        poke(entry, old as u32);
        bench.look(&idle).unwrap();
    });
}

#[test]
fn arguments_lead_only_to_memory_for_data() {
    let input = |place, bytes| Argument::Input { place, bytes };
    let output = |place, bytes| Argument::Output { place, bytes };
    let inputs_end = INPUTS + 32 * 4096;
    let results_end = RESULTS + 64 * 4096;
    let bad = |place| Err(Wrong::Address("argument", place));
    let over = |place| Err(Wrong::Address("output over another argument", place));
    for (a, c, wanted) in [
        (input(A, 4), output(C, 4), Ok(())),
        // To the last byte, and one word beyond.
        (input(inputs_end - 8, 8), output(results_end - 8, 8), Ok(())),
        (input(inputs_end - 8, 12), output(C, 4), bad(inputs_end - 8)),
        (input(inputs_end, 4), output(C, 4), bad(inputs_end)),
        (
            input(A, 4),
            output(results_end - 4, 8),
            bad(results_end - 4),
        ),
        (input(INPUTS - 4, 8), output(C, 4), bad(INPUTS - 4)),
        (input(A, u64::MAX - 3), output(C, 4), bad(A)),
        (input(u64::MAX - 3, 4), output(C, 4), bad(u64::MAX - 3)),
        // Nothing, or crooked.
        (input(A, 0), output(C, 4), bad(A)),
        (input(A, 6), output(C, 4), bad(A)),
        (input(A + 2, 4), output(C, 4), bad(A + 2)),
        // Written where the GPU may only read. A result may be read, though.
        (input(A, 4), output(INPUTS, 4), bad(INPUTS)),
        (input(RESULTS, 4), output(C, 4), Ok(())),
        // What is not for data: all of our own, and the engine's.
        (input(CODE, 4), output(C, 4), bad(CODE)),
        (input(A, 4), output(DESCRIPTORS, 4), bad(DESCRIPTORS)),
        (input(A, 4), output(MARKS + 0x2000, 4), bad(MARKS + 0x2000)),
        (input(A, 4), output(PRIVATE, 4), bad(PRIVATE)),
        (input(0, 4), output(C, 4), bad(0)),
        // Read and written at once, by a word.
        (input(C + 4092, 4), output(C, 4096), over(C)),
        (input(C, 4096), output(C + 4092, 4), over(C + 4092)),
        (input(C + 4096, 4), output(C, 4096), Ok(())),
        (input(C - 4, 4), output(C, 4096), Ok(())),
    ] {
        lend(|mut region| {
            let mut bench = Bench::new(&mut region);
            let idle = bench.idle(&mut region);
            let program = idle.program("vector_add").unwrap();
            let arguments = [a, input(B, 4), c, Argument::Number(1)];
            let asked = Asked {
                arguments: &arguments,
                ..adds(program)
            };
            let looked = bench.prepare(idle, &asked).map(drop);
            assert_eq!(looked, wanted, "{a:x?} {c:x?}");
        });
    }
    // The marks as memory for data: their piece is one of the channel's own.
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let idle = bench.idle(&mut region);
        let arguments = [ADDS[0], ADDS[1], output(MARKS + 0x2000, 4), ADDS[3]];
        let asked = Asked {
            arguments: &arguments,
            ..adds(idle.program("vector_add").unwrap())
        };
        let around = Around {
            tables: bench.checked.as_ref().unwrap(),
            ring: &mut bench.ring,
            commands: &mut bench.commands,
            marks: &mut twin(&bench.marks),
            data: &[&bench.inputs, &bench.results, &bench.marks],
        };
        let looked = idle.prepare(&asked, around, no_clean).map(drop);
        assert_eq!(looked, bad(MARKS + 0x2000));
    });
}

/// Code and banks that the GPU could write, descriptors that it could not, and
/// pieces that are not there or lie elsewhere.
#[test]
fn the_memory_of_launches_has_its_places_and_rights() {
    let read = Rights::READ;
    let write = Rights::READ_WRITE;
    let cached = Rights {
        cached: true,
        ..read
    };
    let private = Rights {
        privileged: true,
        ..write
    };
    let places = [CODE, BANKS, DESCRIPTORS - 0x1000];
    let wrong = |what, place| Err(Wrong::Address(what, place));
    let code = wrong("code", CODE);
    let banks = wrong("constant banks", BANKS);
    let descriptors = wrong("descriptors", DESCRIPTORS - 0x1000);
    for (places, rights, wanted) in [
        (places, [read, read, write], Ok(())),
        (places, [write, read, write], code),
        (places, [cached, read, write], code),
        (places, [read, write, write], banks),
        (places, [read, read, read], descriptors),
        (places, [read, read, private], descriptors),
        (
            [CODE + 0x100_0000, BANKS, places[2]],
            [read, read, write],
            code,
        ),
        (
            [CODE, BANKS, places[2] + 0x1000],
            [read, read, write],
            descriptors,
        ),
        // Banks where the code should be, and the other way round.
        (
            [CODE + 0x2_0000, CODE, places[2] + 0x1000],
            [read, read, write],
            code,
        ),
    ] {
        lend(|mut region| {
            let mut bench = Bench::new(&mut region);
            let pieces = Pieces::take(&mut region).unwrap();
            let mut tables = bench.tables.take().unwrap();
            let each = [&pieces.code, &pieces.banks, &pieces.descriptors];
            for ((piece, place), rights) in each.into_iter().zip(places).zip(rights) {
                tables.map(piece, place, rights).unwrap();
            }
            let checked = Checked::new(tables, no_clean).unwrap();
            let loaded = pieces.load(&invented(&usual()), &["vector_add"], SEED);
            let looked = Idle::check(loaded.unwrap(), &checked, no_clean).map(drop);
            assert_eq!(looked, wanted, "{places:x?} {rights:?}");
        });
    }
}

#[test]
fn code_lies_where_it_was_put_and_must_fit() {
    lend(|mut region| {
        let image = invented(&usual());
        let launches = places(&mut region);
        let mut load =
            |names: &[&str]| Pieces::take(&mut region).unwrap().load(&image, names, SEED);
        assert_eq!(
            load(&["vector_add", "vector_add"]).unwrap_err(),
            "a kernel is wanted twice"
        );
        assert_eq!(
            load(&["vector_add", "endless"]).unwrap_err(),
            "the image has no such kernel"
        );
        assert_eq!(
            load(&["k"; 17]).unwrap_err(),
            "more kernels than an image has"
        );
        let loaded = load(&["pass_on", "write_last"]).unwrap();
        let start = loaded.pieces.code.address();
        assert!(start > launches[0]);
        let code: Vec<_> = (0..512)
            .flat_map(|at| peek(start + at * 4).to_le_bytes())
            .collect();
        let kernels = usual();
        assert_eq!(code[..256], code_of(&kernels[2]));
        assert!(code[256..1024].iter().all(|byte| *byte == 0));
        assert_eq!(code[1024..], code_of(&kernels[0]));
        // The bands have their pattern, and nothing else has anything.
        let bands = loaded.pieces.descriptors.view();
        assert_eq!(SEED.difference(&bands, What::Bands, 0..4096), None);
        assert_eq!(bands.not_zero(4096..0x1_1000), None);
        assert_eq!(
            SEED.difference(&bands, What::Bands, 0x1_1000..0x1_2000),
            None
        );
        assert_eq!(bands.length(), 0x1_2000);

        let long = [
            fake("a", 0x1_0000, 5, &[]),
            fake("b", 128, 5, &[]),
            usual().remove(2),
        ];
        let image = invented(&long);
        let mut load =
            |names: &[&str]| Pieces::take(&mut region).unwrap().load(&image, names, SEED);
        assert!(load(&["a"]).is_ok());
        let wrong = "too much code for its memory";
        assert_eq!(load(&["a", "b"]).unwrap_err(), wrong);
        assert_eq!(load(&["b", "a"]).unwrap_err(), wrong);
    });
}

/// What the GPU reads is cleaned after it was written, and before the second
/// reader looks at it.
#[test]
fn everything_the_gpu_reads_is_cleaned() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let idle = bench.idle(&mut region);
        let asked = adds(idle.program("vector_add").unwrap());
        let last_word = bench.memory(launches, RING + 20);
        let mut cleaned = Vec::new();
        let launch = bench.with(|around| {
            idle.prepare(&asked, around, |memory: Ours| {
                assert_eq!(peek(last_word), 0x3800, "cleaned before it was written");
                cleaned.push((memory.start(), memory.length()));
            })
        });
        assert!(launch.is_ok());
        for (place, bytes) in [
            (BANKS, 512),
            (DESCRIPTORS, 256),
            (COMMANDS + 0x400, 56),
            (RING + 16, 8),
            (MARKS + 0x80, 16),
        ] {
            let at = bench.memory(launches, place);
            let inside =
                |(start, length): &(u64, u64)| *start <= at && at + bytes <= start + length;
            assert!(cleaned.iter().any(inside), "{place:#x}");
        }
        // The time in a mark's four words.
        let at = bench.memory(launches, MARKS + 0x88);
        poke(at, 0x89ab_cdef);
        poke(at + 4, 0x0123_4567);
        assert_eq!(time_of(bench.marks.view(), 0), Some(0x0123_4567_89ab_cdef));
        assert_eq!(time_of(bench.marks.view(), 1), Some(0));
        assert_eq!(time_of(bench.marks.view(), 247), Some(0));
    });
}

/// At a place that is used again only its own memory is cleaned, once before
/// the CPU writes there and once after, and the ring.
#[test]
fn of_a_place_used_again_only_that_is_cleaned() {
    lend(|mut region| {
        let mut bench = Bench::new(&mut region);
        let launches = places(&mut region);
        let idle = bench.idle(&mut region);
        let idle = many(&mut bench, idle, 250, |_, _, _| ());
        let asked = adds(idle.program("vector_add").unwrap());
        // The third place, and entry 252.
        let mark = bench.memory(launches, MARKS + 0x100);
        let entry = bench.memory(launches, RING + 252 * 8);
        let mut cleaned = Vec::new();
        let launch = bench.with(|around| {
            idle.prepare(&asked, around, |memory: Ours| {
                let is_written = (peek(mark), peek(entry)) == (0, 0x41_0500);
                cleaned.push((memory.start(), memory.length(), is_written));
            })
        });
        assert!(launch.is_ok());
        let places = [
            (BANKS + 1024, 512),
            (DESCRIPTORS + 512, 256),
            (COMMANDS + 0x500, 128),
            (MARKS + 0x100, 64),
        ];
        let places = places.map(|(place, bytes)| (bench.memory(launches, place), bytes));
        let of = |is_written| places.map(|(at, bytes)| (at, bytes, is_written));
        let ring = (bench.ring.address(), PAGE, true);
        assert_eq!(cleaned, [&of(false)[..], &of(true), &[ring]].concat());
    });
}
