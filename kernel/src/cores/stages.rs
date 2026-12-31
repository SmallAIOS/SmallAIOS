// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The stage file on the stick: one line for each thing that is not done
//! without being asked for. This reader knows one line, `cores N`.

use super::MOST;

/// Longest stage file that is read.
pub const MAX_BYTES: usize = 1024;

/// What the file says about cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cores {
    /// No line `cores`: one core, and nothing is said.
    NotAsked,
    /// So many, the first one included.
    Asked(usize),
    /// A line `cores` that is not a number from 1 to [`MOST`].
    Wrong,
}

/// Look for the line `cores N`. Other lines are for other readers. Of two
/// such lines the last counts, and one wrong line makes the answer wrong.
pub fn cores(text: &[u8]) -> Cores {
    let mut found = Cores::NotAsked;
    for line in text.split(|&b| b == b'\n') {
        let mut words = line
            .split(|b| b.is_ascii_whitespace())
            .filter(|w| !w.is_empty());
        if words.next() != Some(b"cores") {
            continue;
        }
        let number = match (words.next(), words.next()) {
            (Some([digit]), None) if digit.is_ascii_digit() => usize::from(digit - b'0'),
            _ => return Cores::Wrong,
        };
        if !(1..=MOST).contains(&number) {
            return Cores::Wrong;
        }
        found = Cores::Asked(number);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cores_line_and_nothing_else() {
        assert_eq!(cores(b""), Cores::NotAsked);
        assert_eq!(cores(b"rate 204\n# cores\n"), Cores::NotAsked);
        assert_eq!(cores(b"cores 4\n"), Cores::Asked(4));
        assert_eq!(cores(b"cores 4"), Cores::Asked(4));
        assert_eq!(cores(b"rate 1\r\n  cores\t8 \r\nother\n"), Cores::Asked(8));
        assert_eq!(cores(b"cores 1\n"), Cores::Asked(1));
        assert_eq!(cores(b"cores 2\ncores 3\n"), Cores::Asked(3));
        assert_eq!(cores(b"scores 4\n"), Cores::NotAsked);
    }

    #[test]
    fn refuses_what_is_not_a_number_from_one_to_eight() {
        for wrong in [
            &b"cores\n"[..],
            b"cores 0\n",
            b"cores 9\n",
            b"cores 16\n",
            b"cores four\n",
            b"cores 4 5\n",
            b"cores -1\n",
            b"cores 4\ncores x\n",
            b"cores x\ncores 4\n",
        ] {
            assert_eq!(cores(wrong), Cores::Wrong, "{wrong:?}");
        }
    }
}
