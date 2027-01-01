// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The smallest valid ACPI description of a machine: one that says nothing
//! (OpenSpec `orin-ethernet-rtl8168-v1`, design D2, way B).
//!
//! NVIDIA's UEFI leaves its PCIe ports on when its table of tables has an
//! ACPI entry. It looks only whether there is one. But others may follow the
//! pointer, so what it points to is correct: a root pointer of revision 2
//! with both checksums, and an extended system table without entries.
//!
//! Layouts: ACPI specification 6.5, §5.2.5.3 (root pointer), §5.2.6 (header)
//! and §5.2.8 (extended system table).

const ROOT_BYTES: usize = 36;
/// How much of the root pointer the older checksum covers.
const OLD_ROOT_BYTES: usize = 20;
/// A header, and no entry after it.
const TABLE_BYTES: usize = 36;
/// Where the table is, from the start. A multiple of 8.
const TABLE: usize = 64;
/// How much memory [`build`] fills.
pub const BYTES: usize = TABLE + TABLE_BYTES;

const OWNER: &[u8; 6] = b"SMAIOS";

/// What makes the sum of all bytes 0.
fn checksum(bytes: &[u8]) -> u8 {
    0u8.wrapping_sub(sum(bytes))
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

/// Both tables, for memory that starts at `address`. `None` if that is not a
/// multiple of 16 or too close to the end.
pub fn build(address: u64) -> Option<[u8; BYTES]> {
    let table = address.checked_add(TABLE as u64)?;
    table.checked_add(TABLE_BYTES as u64)?;
    if address == 0 || !address.is_multiple_of(16) {
        return None;
    }
    let mut all = [0; BYTES];
    let (root, rest) = all.split_at_mut(TABLE);

    root[..8].copy_from_slice(b"RSD PTR ");
    root[9..15].copy_from_slice(OWNER);
    root[15] = 2; // revision
    root[20..24].copy_from_slice(&(ROOT_BYTES as u32).to_le_bytes());
    root[24..32].copy_from_slice(&table.to_le_bytes());
    // The second one covers the first.
    root[8] = checksum(&root[..OLD_ROOT_BYTES]);
    root[32] = checksum(&root[..ROOT_BYTES]);

    rest[..4].copy_from_slice(b"XSDT");
    rest[4..8].copy_from_slice(&(TABLE_BYTES as u32).to_le_bytes());
    rest[8] = 1; // revision
    rest[10..16].copy_from_slice(OWNER);
    rest[16..24].copy_from_slice(b"EMPTY   ");
    rest[24..28].copy_from_slice(&1u32.to_le_bytes());
    rest[28..32].copy_from_slice(b"SAIO");
    rest[32..36].copy_from_slice(&1u32.to_le_bytes());
    rest[9] = checksum(rest);
    Some(all)
}

/// Whether the memory at `address` holds what [`build`] made for it, looked
/// at the way a reader of ACPI would.
pub fn is_intact(address: u64, bytes: &[u8; BYTES]) -> bool {
    let (root, table) = bytes.split_at(TABLE);
    root.starts_with(b"RSD PTR ")
        && sum(&root[..OLD_ROOT_BYTES]) == 0
        && sum(&root[..ROOT_BYTES]) == 0
        && root[24..32] == (address.wrapping_add(TABLE as u64)).to_le_bytes()
        && table.starts_with(b"XSDT")
        && table[4..8] == (TABLE_BYTES as u32).to_le_bytes()
        && sum(table) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x4_6000_1000;

    fn word(bytes: &[u8]) -> u32 {
        u32::from_le_bytes(bytes.try_into().unwrap())
    }

    #[test]
    fn root_pointer_is_as_specified() {
        let all = build(AT).unwrap();
        assert_eq!(&all[..8], b"RSD PTR ");
        assert_eq!(all[15], 2, "revision");
        assert_eq!(word(&all[16..20]), 0, "no 32-bit table");
        assert_eq!(word(&all[20..24]), 36, "length");
        assert_eq!(all[24..32], (AT + 64).to_le_bytes());
        assert_eq!(all[33..36], [0; 3], "reserved");
        // Both checksums, each over its own length.
        let add = |n: usize| all[..n].iter().map(|b| *b as u32).sum::<u32>() % 256;
        assert_eq!((add(20), add(36)), (0, 0));
    }

    #[test]
    fn table_has_a_header_and_no_entry() {
        let all = build(AT).unwrap();
        let table = &all[64..];
        assert_eq!(&table[..4], b"XSDT");
        assert_eq!(word(&table[4..8]), 36, "nothing after the header");
        assert_eq!(table.len(), 36);
        assert_eq!(table[8], 1, "revision");
        assert_eq!(table.iter().map(|b| *b as u32).sum::<u32>() % 256, 0);
        // The names are text, as the specification wants.
        assert!(table[10..24].iter().chain(&table[28..32]).all(u8::is_ascii));
    }

    #[test]
    fn table_starts_at_a_multiple_of_eight() {
        assert_eq!((AT + TABLE as u64) % 8, 0);
    }

    #[test]
    fn impossible_addresses_are_refused() {
        for address in [0, 1, 8, AT + 8, u64::MAX, u64::MAX - 15, u64::MAX - 63] {
            assert_eq!(build(address), None, "{address:#x}");
        }
        assert!(build(16).is_some());
    }

    #[test]
    fn every_changed_byte_that_counts_is_noticed() {
        let good = build(AT).unwrap();
        assert!(is_intact(AT, &good));
        assert!(!is_intact(AT + 16, &good), "made for another place");
        for i in 0..BYTES {
            let mut bad = good;
            bad[i] ^= 0x10;
            // Between the two tables is nothing.
            assert_eq!(is_intact(AT, &bad), (36..64).contains(&i), "byte {i}");
        }
        assert!(!is_intact(AT, &[0; BYTES]));
    }
}
