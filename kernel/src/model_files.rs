// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The list of files that make up a model, with their checksums
//! (OpenSpec `orin-baremetal-llm-cpu-v1`).
//!
//! The list has the format of `sha256sum`: 64 hexadecimal digits, two spaces
//! or a space and an asterisk, and a name, one file per line. It lies beside
//! the files, so it finds damage and **not tampering**: whoever can change a
//! file can change the list.

pub use smallaios_security::sha2::Sha256;

/// Name of the list.
pub const MANIFEST: &str = "SHA256SUMS";
/// Longest list accepted, in bytes.
pub const MAX_MANIFEST: usize = 4096;
/// Most files one model may have.
pub const MAX_FILES: usize = 16;
/// Longest file name.
pub const MAX_NAME: usize = 64;

/// One file of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub sha256: [u8; 32],
}

/// Read the list. Every line must be right, or none of it is used.
pub fn parse<'a>(text: &'a [u8], into: &mut [Entry<'a>; MAX_FILES]) -> Result<usize, &'static str> {
    let text = core::str::from_utf8(text).map_err(|_| "the list is not text")?;
    let mut count = 0;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (digits, name) = line.split_at_checked(64).ok_or("a line is too short")?;
        let mut sha256 = [0; 32];
        for (byte, pair) in sha256.iter_mut().zip(digits.as_bytes().chunks(2)) {
            let digit = |c: u8| {
                (c as char)
                    .to_digit(16)
                    .ok_or("a checksum has a wrong digit")
            };
            *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
        }
        let name = name
            .strip_prefix("  ")
            .or_else(|| name.strip_prefix(" *"))
            .ok_or("no two spaces after a checksum")?;
        if !is_plain(name) {
            return Err("a file name is not a plain one");
        }
        // The volume does not tell upper from lower case.
        if into[..count]
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(name))
        {
            return Err("a file is listed twice");
        }
        *into.get_mut(count).ok_or("too many files")? = Entry { name, sha256 };
        count += 1;
    }
    if count == 0 {
        return Err("the list is empty");
    }
    Ok(count)
}

/// Whether `name` is a file in the same directory and nothing else.
fn is_plain(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::format;
    use alloc::string::String;

    // SHA-256 of "abc", FIPS 180-4 example.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const NONE: Entry = Entry {
        name: "",
        sha256: [0; 32],
    };

    fn check(text: &str) -> Result<usize, &'static str> {
        parse(text.as_bytes(), &mut [NONE; MAX_FILES])
    }

    #[test]
    fn reads_the_output_of_sha256sum() {
        let text = format!("{ABC}  model.safetensors\r\n\n{ABC} *config.json\n");
        let mut entries = [NONE; MAX_FILES];
        assert_eq!(parse(text.as_bytes(), &mut entries), Ok(2));
        assert_eq!(entries[0].name, "model.safetensors");
        assert_eq!(entries[1].name, "config.json");
        let mut hash = Sha256::new();
        hash.update(b"a");
        hash.update(b"bc");
        assert_eq!(entries[1].sha256, hash.finalize());
    }

    #[test]
    fn refuses_a_list_with_anything_wrong() {
        for (text, why) in [
            (String::new(), "the list is empty"),
            ("\n\n".into(), "the list is empty"),
            ("abc  f".into(), "a line is too short"),
            (format!("{}g  f", &ABC[1..]), "a checksum has a wrong digit"),
            (format!("{}é  f", &ABC[2..]), "a checksum has a wrong digit"),
            (format!("{}é  f", &ABC[1..]), "a line is too short"),
            (format!("{ABC} f"), "no two spaces after a checksum"),
            (format!("{ABC}"), "no two spaces after a checksum"),
            (format!("{ABC}  a\n{ABC}  A"), "a file is listed twice"),
        ] {
            assert_eq!(check(&text), Err(why), "{text}");
        }
        for name in [
            "", ".", "..", "../a", "a/b", "a\\b", "a b", "é", ".hidden", "a\0",
        ] {
            assert_eq!(
                check(&format!("{ABC}  {name}")),
                Err("a file name is not a plain one"),
                "{name}"
            );
        }
        assert!(parse(&[0xFF; 70], &mut [NONE; MAX_FILES]).is_err());
    }

    #[test]
    fn limits_number_and_length() {
        let lines = |n: usize| -> String { (0..n).map(|i| format!("{ABC}  f{i}\n")).collect() };
        assert_eq!(check(&lines(MAX_FILES)), Ok(MAX_FILES));
        assert_eq!(check(&lines(MAX_FILES + 1)), Err("too many files"));
        let name = "n".repeat(MAX_NAME);
        assert_eq!(check(&format!("{ABC}  {name}")), Ok(1));
        assert!(check(&format!("{ABC}  {name}n")).is_err());
    }
}
