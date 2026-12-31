// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Replay of the official test vectors in `security/testdata/crypto`.
//!
//! The files come from NIST ACVP, Wycheproof and RFC 8032, converted by
//! `tools/crypto-vectors/convert.py`, which also defines their format. The
//! tests run every case and state how many there are, so that a lost case is
//! an error. All failures of a group are listed with their case number.

extern crate std;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use std::collections::BTreeMap;
use std::println;

mod curve25519;
mod hashes;
mod ml_dsa;
mod ml_kem;
mod rsa_pss;

/// One test case: its number and its named values.
struct Case<'a> {
    tc: &'a str,
    fields: BTreeMap<&'a str, &'a str>,
}

impl<'a> Case<'a> {
    /// A value as text. A missing one is an error in the data.
    fn text(&self, name: &str) -> &'a str {
        self.try_text(name)
            .unwrap_or_else(|| panic!("case {} has no `{name}`", self.tc))
    }

    fn try_text(&self, name: &str) -> Option<&'a str> {
        self.fields.get(name).copied()
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        unhex(self.text(name))
    }

    /// A value that the interface takes as an array.
    fn array<const LEN: usize>(&self, name: &str) -> [u8; LEN] {
        let bytes = self.bytes(name);
        let got = bytes.len();
        bytes
            .try_into()
            .unwrap_or_else(|_| panic!("case {}: `{name}` has {got} bytes, not {LEN}", self.tc))
    }

    fn number(&self, name: &str) -> usize {
        self.text(name).parse().expect("number in test data")
    }

    /// Whether the corpus says that the operation has to succeed.
    fn ok(&self) -> bool {
        self.text("ok") == "1"
    }
}

/// The parsed content of one data file.
struct Corpus<'a> {
    groups: BTreeMap<&'a str, Vec<Case<'a>>>,
    skipped: BTreeMap<&'a str, usize>,
}

impl<'a> Corpus<'a> {
    fn parse(data: &'a str) -> Self {
        let mut shared: Vec<&str> = Vec::new();
        let mut groups: BTreeMap<&str, Vec<Case>> = BTreeMap::new();
        let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
        for line in data.lines() {
            let mut words = line.split(' ');
            match words.next() {
                Some("#") => {}
                Some("&") => {
                    let number: usize = words.next().unwrap().parse().unwrap();
                    assert_eq!(number, shared.len(), "shared values in order");
                    shared.push(words.next().unwrap());
                }
                Some("T") => {
                    let group = words.next().unwrap();
                    let mut fields = BTreeMap::new();
                    for word in words {
                        let (name, value) = word.split_once('=').expect("name=value");
                        let value = match value.strip_prefix('&') {
                            Some(number) => shared[number.parse::<usize>().unwrap()],
                            None => value,
                        };
                        fields.insert(name, value);
                    }
                    let tc = fields.remove("tc").expect("case number");
                    groups.entry(group).or_default().push(Case { tc, fields });
                }
                Some("S") => {
                    let group = words.next().unwrap();
                    *skipped.entry(group).or_default() +=
                        words.next().unwrap().parse::<usize>().unwrap();
                }
                other => panic!("unknown record {other:?}"),
            }
        }
        Self { groups, skipped }
    }

    /// Run every case of `group` and panic with the numbers of all that fail.
    ///
    /// `cases` and `skipped` are what the corpus must hold.
    fn run(
        &mut self,
        group: &str,
        cases: usize,
        skipped: usize,
        check: impl Fn(&Case) -> Result<(), String>,
    ) {
        let list = self.groups.remove(group).unwrap_or_default();
        let left_out = self.skipped.remove(group).unwrap_or(0);
        assert_eq!(list.len(), cases, "{group}: number of cases");
        assert_eq!(left_out, skipped, "{group}: number of cases left out");
        let failures: Vec<String> = list
            .iter()
            .filter_map(|case| {
                let why = case.try_text("why").unwrap_or("-");
                check(case)
                    .err()
                    .map(|error| format!("  tcId {} ({why}): {error}", case.tc))
            })
            .collect();
        println!(
            "{group}: {} passed, {} failed, {left_out} not expressible",
            cases - failures.len(),
            failures.len()
        );
        assert!(
            failures.is_empty(),
            "{group}: {} of {cases} cases failed\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// Check that no group of the file was forgotten.
    fn finish(self) {
        let left: Vec<_> = self.groups.keys().chain(self.skipped.keys()).collect();
        assert!(left.is_empty(), "groups without a test: {left:?}");
    }
}

fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd number of hex digits");
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |c: u8| (c as char).to_digit(16).expect("hex digit") as u8;
            digit(pair[0]) << 4 | digit(pair[1])
        })
        .collect()
}

/// Compare computed bytes with the expected ones and name the first difference.
fn same(name: &str, got: &[u8], want: &[u8]) -> Result<(), String> {
    if got == want {
        return Ok(());
    }
    if got.len() != want.len() {
        return Err(format!(
            "{name} has {} bytes, not {}",
            got.len(),
            want.len()
        ));
    }
    let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap();
    Err(format!("{name} differs from byte {at}"))
}

/// Compare "accepted" with what the corpus expects.
fn accepted(got: bool, want: bool) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("accepted is {got}, expected {want}"))
    }
}

/// An invalid case has to fail in the tested code, with one of these errors.
fn refused<T, E: PartialEq + core::fmt::Debug>(
    result: Result<T, E>,
    expected: &[E],
) -> Result<(), String> {
    match result {
        Ok(_) => Err("accepted, but the case is invalid".into()),
        Err(error) if expected.contains(&error) => Ok(()),
        Err(error) => Err(format!("refused with {error:?}, expected {expected:?}")),
    }
}

fn debug<E: core::fmt::Debug>(error: E) -> String {
    format!("{error:?}")
}

#[test]
fn a_wrong_result_names_its_case() {
    let result = std::panic::catch_unwind(|| {
        Corpus::parse("& 0 00ff\nT g tc=7 v=&0 why=first\nT g tc=9 v=01 why=second\nS g 3 none")
            .run("g", 2, 3, |case| same("v", &case.bytes("v"), &[0, 0xff]))
    });
    let message = *result.unwrap_err().downcast::<String>().unwrap();
    assert!(message.contains("1 of 2 cases failed"), "{message}");
    assert!(message.contains("tcId 9 (second)"), "{message}");
}

#[test]
fn a_lost_case_is_an_error() {
    for (cases, skipped) in [(2, 3), (1, 0)] {
        assert!(std::panic::catch_unwind(|| {
            Corpus::parse("T g tc=7 v=01\nS g 3 none").run("g", cases, skipped, |_| Ok(()))
        })
        .is_err());
    }
    assert!(std::panic::catch_unwind(|| Corpus::parse("T g tc=7 v=01").finish()).is_err());
}

#[test]
fn a_refusal_for_another_reason_is_an_error() {
    assert!(refused(Err::<(), _>(1), &[1, 2]).is_ok());
    assert!(refused(Err::<(), _>(3), &[1, 2]).is_err());
    assert!(refused(Ok::<_, i32>(()), &[1, 2]).is_err());
}

#[test]
fn hex_is_decoded() {
    assert_eq!(unhex("00aBff"), [0, 0xab, 0xff]);
}
