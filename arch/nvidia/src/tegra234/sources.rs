// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Compares the driver's constants with `sources.md`, in both directions.

extern crate std;

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::{fs, path::PathBuf};

use super::{firmware, regs};
use smallaios_kernel::model_files::checksum;
use smallaios_kernel::tegra234::gpu;

const CHANGE: &str = "orin-ga10b-compute-v1";

/// `sources.md`, also after the change was archived.
pub(super) fn document() -> String {
    let changes = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../openspec/changes");
    let archived = fs::read_dir(changes.join("archive"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.to_string_lossy().ends_with(CHANGE));
    let mut found: Vec<_> = archived
        .chain([changes.join(CHANGE)])
        .map(|directory| directory.join("sources.md"))
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(found.len(), 1, "sources.md of {CHANGE}: {found:?}");
    fs::read_to_string(found.remove(0)).unwrap()
}

fn code() -> Vec<(&'static str, u64)> {
    [gpu::SOURCED, regs::SOURCED, regs::REGISTERS].concat()
}

fn number(text: &str) -> Option<u64> {
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Every number in a piece of text. `0xbadfxxxx` counts as 0xbadf.
fn numbers(text: &str) -> Vec<u64> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|word| {
            let digits = word.trim_end_matches('x');
            number(if digits.len() > 2 { digits } else { word })
        })
        .collect()
}

/// Everything that is wrong between a document and a list of constants.
fn compare(document: &str, code: &[(&str, u64)]) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut unused: BTreeMap<&str, u64> = BTreeMap::new();
    for (name, value) in code {
        if unused.insert(name, *value).is_some() {
            wrong.push(format!("{name}: twice in the code"));
        }
    }
    let mut listed = Vec::new();
    // Whether we are in a table with our column.
    let mut ours = false;
    let mut before = "";
    for line in document.lines() {
        let row = line
            .strip_prefix('|')
            .and_then(|line| line.trim_end().strip_suffix('|'));
        if let Some(row) = row {
            let (rest, last) = row.rsplit_once('|').unwrap_or(("", row));
            let last = last.trim();
            if !before.starts_with('|') {
                ours = last == "In code";
            } else if ours && !last.starts_with("---") {
                let title = rest.split('|').next().unwrap_or("").trim();
                let own = numbers(rest);
                if last.starts_with("None: ") {
                    before = line;
                    continue;
                }
                let entries: Vec<_> = last
                    .split(", ")
                    .map(|entry| {
                        let (name, value) = entry.strip_prefix('`')?.split_once("` ")?;
                        Some((name, number(value)?))
                    })
                    .collect();
                for entry in entries {
                    let Some((name, value)) = entry else {
                        wrong.push(format!("row {title}: cannot read '{last}'"));
                        continue;
                    };
                    if listed.contains(&name) {
                        wrong.push(format!("{name}: twice in the document"));
                        continue;
                    }
                    listed.push(name);
                    if !own.contains(&value) {
                        wrong.push(format!("{name}: {value:#x} is not in the row's own text"));
                    }
                    match unused.remove(name) {
                        None => wrong.push(format!("{name}: has a row but is not in the code")),
                        Some(used) if used != value => wrong.push(format!(
                            "{name}: {used:#x} in the code, {value:#x} in the document"
                        )),
                        Some(_) => {}
                    }
                }
            }
        }
        before = line;
    }
    wrong.extend(unused.keys().map(|name| format!("{name}: has no row")));
    wrong
}

/// The section of the reading stage and the power sensor has a column of its
/// own, because its constants exist only with `orin-rates`.
#[cfg(feature = "orin-rates")]
#[test]
fn every_constant_of_the_reading_stage_has_its_row() {
    use smallaios_kernel::tegra234::{i2c, ina3221, rates};
    let document = document();
    let (_, section) = document
        .split_once("## Reading stage and power sensor")
        .unwrap();
    let section = section.split("\n## ").next().unwrap();
    assert!(section.contains("| In code, with `orin-rates` |"));
    let section = section.replace("| In code, with `orin-rates` |", "| In code |");
    let code = [rates::SOURCED, i2c::SOURCED, ina3221::SOURCED].concat();
    assert!(code.len() >= 80);
    assert_eq!(compare(&section, &code), Vec::<String>::new());
    // And it notices a difference.
    let mut changed = code.clone();
    changed[0].1 ^= 1;
    assert_eq!(compare(&section, &changed).len(), 1);
}

/// And so has the section of the requests that change something.
#[cfg(feature = "orin-rates")]
#[test]
fn every_constant_of_the_target_stages_has_its_row() {
    use smallaios_kernel::tegra234::raise;
    let document = document();
    let (_, section) = document.split_once("## Target stages").unwrap();
    let section = section.split("\n## ").next().unwrap();
    assert!(section.contains("| In code, with `orin-rates` |"));
    let section = section.replace("| In code, with `orin-rates` |", "| In code |");
    assert!(raise::SOURCED.len() >= 10);
    assert_eq!(compare(&section, raise::SOURCED), Vec::<String>::new());
    let mut changed = raise::SOURCED.to_vec();
    changed[2].1 ^= 1;
    assert_eq!(compare(&section, &changed).len(), 1);
}

#[test]
fn every_constant_has_its_row_and_every_row_its_constant() {
    assert_eq!(compare(&document(), &code()), Vec::<String>::new());
}

#[test]
fn the_comparison_notices_each_kind_of_difference() {
    let document = document();
    let one = |document: &str, code: &[(&str, u64)], wanted: &str| {
        let wrong = compare(document, code);
        assert!(
            wrong.len() == 1 && wrong[0].contains(wanted),
            "wanted '{wanted}', got {wrong:?}"
        );
    };
    let without = |wanted: &str| -> String {
        let kept: Vec<_> = document.lines().filter(|l| !l.contains(wanted)).collect();
        assert_eq!(kept.len() + 1, document.lines().count());
        kept.join("\n")
    };
    // A missing row.
    one(&without("`RING_ERROR`"), &code(), "RING_ERROR: has no row");
    one(&without("`MRQ_PG`"), &code(), "MRQ_PG: has no row");
    // A new constant without one.
    let mut more = code();
    more.push(("NEW_REGISTER", 0x1140));
    one(&document, &more, "NEW_REGISTER: has no row");
    // Any changed value.
    for i in 0..code().len() {
        let mut changed = code();
        changed[i].1 ^= 1;
        one(&document, &changed, "in the code");
    }
    // A changed value in the column, in the row's text, and in both.
    let column = document.replace("`RING_ERROR` 0x120058", "`RING_ERROR` 0x12005c");
    assert_eq!(compare(&column, &code()).len(), 2);
    let text = document.replace(
        "| Ring error status | 0x120058",
        "| Ring error status | 0x5c",
    );
    one(&text, &code(), "not in the row's own text");
    one(
        &document.replace("0x120058", "0x12005c"),
        &code(),
        "RING_ERROR: 0x120058 in the code, 0x12005c in the document",
    );
    // A row nobody uses, also one that does not say so.
    let mut fewer = code();
    let at = fewer.iter().position(|(n, _)| *n == "WPR1_END").unwrap();
    fewer.remove(at);
    one(
        &document,
        &fewer,
        "WPR1_END: has a row but is not in the code",
    );
    one(
        &document.replace("None: tested word by word in `bpmp.rs`", ""),
        &code(),
        "row Power request layout: cannot read",
    );
}

/// The blocks of the register lists, and what none of them may write.
#[test]
fn the_register_lists_are_the_two_tables() {
    let document = document();
    let (_, section) = document.split_once("### Register lists").unwrap();
    let (section, _) = section.split_once("\n## ").unwrap();
    let (lists, denied) = section.split_once("\nNever, ").unwrap();
    let rows = |text: &str| -> Vec<Vec<u64>> {
        text.lines()
            .filter(|line| line.starts_with("| ") && line.contains("0x"))
            .map(numbers)
            .collect()
    };
    let flat = |blocks: &[regs::Block]| -> Vec<u64> {
        blocks
            .iter()
            .flat_map(|(a, b)| [u64::from(*a), u64::from(*b)])
            .collect()
    };
    let wanted: Vec<_> = regs::LISTS
        .iter()
        .map(|list| {
            let start = [u64::from(list.id), u64::from(list.bytes)];
            [&start[..], &flat(list.blocks)].concat()
        })
        .collect();
    assert_eq!(rows(lists), wanted);
    let denied: Vec<_> = rows(denied).iter().map(|row| row[..2].to_vec()).collect();
    let wanted: Vec<_> = regs::DENIED.iter().map(|block| flat(&[*block])).collect();
    assert_eq!(denied, wanted);
}

/// The compiled list of firmware files is the table.
#[test]
fn the_firmware_list_is_the_table() {
    let document = document();
    let (_, table) = document.split_once("## Firmware files").unwrap();
    let mut known = firmware::parse(firmware::LIST).unwrap();
    for row in table.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.split('|').map(|c| c.trim().trim_matches('`')).collect();
        let file = known.next().expect(row);
        assert_eq!(file.entry.name, cells[1]);
        assert_eq!(file.size.to_string(), cells[2]);
        assert_eq!(Ok(file.entry.sha256), checksum(cells[3]));
        assert_eq!(file.step.to_string(), cells[4]);
    }
    assert_eq!(known.next(), None);
}

/// Whether there is a hexadecimal number. `{:#010x}` is none.
fn has_hex(code: &str) -> bool {
    code.split("0x")
        .skip(1)
        .any(|rest| rest.starts_with(|c: char| c.is_ascii_hexdigit()))
}

/// Files of the driver other than `regs.rs` and the tests: a number of the
/// GPU's would show up as a hexadecimal literal. So would one in the glue.
#[test]
fn numbers_are_only_where_they_are_compared() {
    let sources = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/tegra234");
    let tests = [
        "acr_reference.rs",
        "acr_simulator.rs",
        "acr_tests.rs",
        "answer_tests.rs",
        "context_lists_tests.rs",
        "context_simulator.rs",
        "context_tests.rs",
        "copy_simulator.rs",
        "copy_tests.rs",
        "first_context_tests.rs",
        "image_tests.rs",
        "launch_reference.rs",
        "launch_tests.rs",
        "matrix_case_tests.rs",
        "matrix_tests.rs",
        "page_tests.rs",
        "pmu_simulator.rs",
        "pmu_tests.rs",
        "prepare_tests.rs",
        "probe_tests.rs",
        "regs.rs",
        "simulator.rs",
        "sources.rs",
        "tests.rs",
        "vector_simulator.rs",
        "vector_tests.rs",
    ];
    let mut looked_at = 0;
    for entry in fs::read_dir(&sources).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if tests.contains(&name.as_str()) {
            continue;
        }
        looked_at += 1;
        let text = fs::read_to_string(&path).unwrap();
        // A file's own tests are its last part.
        let driver = text
            .lines()
            .take_while(|line| !line.ends_with("mod tests {"));
        for (i, line) in driver.enumerate() {
            let code = line.split("//").next().unwrap();
            assert!(!has_hex(code), "{name}:{}: {line}", i + 1);
        }
    }
    assert_eq!(
        looked_at, 55,
        "access, acr, acr_files, acr_image, acr_walk, answer, answer_run, buffers, channel, channel_run, channel_walk, commands, \
         compute, context, context_lists, context_report, context_walk, copy, copy_ask, copy_report, copy_stop, devices, falcons, \
         finish, firmware, first_context, floorsweep, image, instance, launch, \
         launch_commands, launch_times, launch_walk, lines, matrix, matrix_run, mod, netlist, node, \
         page_tables, page_walk, pmu, pmu_log, pmu_memory, pmu_walk, prepare, probe, \
         programs, region, report, steps, vector, vector_run, weights, window"
    );
    // In the two files with the numbers, no constant beside the lists.
    let kernel = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../kernel/src/tegra234/gpu.rs");
    for path in [sources.join("regs.rs"), kernel] {
        for line in fs::read_to_string(&path).unwrap().lines() {
            let code = line.split("//").next().unwrap();
            assert!(!(code.contains("const ") && has_hex(code)), "{line}");
        }
    }
}
