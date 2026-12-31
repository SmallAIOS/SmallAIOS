// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Which cache lines hold a piece of memory. The instructions that work on
//! them are in `arch/aarch64/src/cache.rs`.

/// Bytes in the smallest data cache line of any cache, from `CTR_EL0`: its
/// bits 16 to 19 are the power of two in words of 4 bytes.
pub const fn size(ctr: u64) -> u64 {
    4 << (ctr >> 16 & 15)
}

/// The address of every line, each once and whole, that holds one of the
/// `length` bytes at `start`. `None` if the bytes go beyond the last address
/// or `size` is not a power of two.
pub fn covering(start: u64, length: u64, size: u64) -> Option<impl Iterator<Item = u64>> {
    if !size.is_power_of_two() {
        return None;
    }
    let first = start & !(size - 1);
    let count = match length.checked_sub(1) {
        None => 0,
        Some(more) => (start.checked_add(more)? - first) / size + 1,
    };
    Some((0..count).map(move |i| first + i * size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn all(start: u64, length: u64, size: u64) -> Vec<u64> {
        covering(start, length, size).unwrap().collect()
    }

    #[test]
    fn the_size_is_read_from_its_field() {
        // Cortex-A78AE and Cortex-A72: 64 bytes in every field.
        assert_eq!(size(0x9444_c004), 64);
        assert_eq!(size(0x8444_c004), 64);
        // Only this field counts.
        assert_eq!(size(!0xf_0000), 4);
        assert_eq!(size(0x5_0000), 128);
        assert_eq!(size(u64::MAX), 128 * 1024);
    }

    #[test]
    fn each_line_that_is_touched_comes_once() {
        assert_eq!(all(0x1000, 0, 64), []);
        assert_eq!(all(0x1001, 0, 64), []);
        assert_eq!(all(0x1000, 1, 64), [0x1000]);
        assert_eq!(all(0x1000, 64, 64), [0x1000]);
        assert_eq!(all(0x1000, 65, 64), [0x1000, 0x1040]);
        assert_eq!(all(0x103f, 1, 64), [0x1000]);
        assert_eq!(all(0x103f, 2, 64), [0x1000, 0x1040]);
        assert_eq!(all(0x1001, 128, 64), [0x1000, 0x1040, 0x1080]);
        assert_eq!(all(0x4000_0000, 4096, 64).len(), 64);
        // Against a slow count.
        for size in [4, 16, 64, 128] {
            for start in 0..130 {
                for length in 0..200 {
                    let mut wanted: Vec<_> =
                        (start..start + length).map(|b| b / size * size).collect();
                    wanted.dedup();
                    assert_eq!(all(start, length, size), wanted);
                }
            }
        }
    }

    #[test]
    fn the_end_of_all_addresses_is_no_trap() {
        let last = u64::MAX - 63;
        assert_eq!(all(last, 64, 64), [last]);
        assert_eq!(all(u64::MAX, 1, 64), [last]);
        assert_eq!(all(last - 1, 65, 64), [last - 64, last]);
        assert!(covering(last, 65, 64).is_none());
        assert!(covering(1, u64::MAX, 64).is_some());
        assert!(covering(2, u64::MAX, 64).is_none());
        for size in [0, 3, 65] {
            assert!(covering(0, 1, size).is_none());
        }
    }
}
