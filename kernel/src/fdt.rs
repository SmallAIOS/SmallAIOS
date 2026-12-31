// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Minimal flattened-device-tree queries that need no allocation.
//!
//! Only what early boot needs to decide which hardware it is running on.
//! Every read is bounds-checked: a malformed blob gives `false`, never a
//! panic or an out-of-bounds read.

/// Magic number at offset 0 of a device tree blob (big-endian).
pub const FDT_MAGIC: u32 = 0xD00D_FEED;

const FDT_BEGIN_NODE: u32 = 1;
const FDT_PROP: u32 = 3;
const FDT_NOP: u32 = 4;

fn be32(blob: &[u8], offset: usize) -> Option<u32> {
    let bytes = blob.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The NUL-terminated string starting at `offset`, without its NUL.
fn cstr(blob: &[u8], offset: usize) -> Option<&[u8]> {
    let rest = blob.get(offset..)?;
    let len = rest.iter().position(|&b| b == 0)?;
    Some(&rest[..len])
}

fn align4(offset: usize) -> Option<usize> {
    Some(offset.checked_add(3)? & !3)
}

/// The raw value of the root node's `compatible` property.
fn root_compatible(blob: &[u8]) -> Option<&[u8]> {
    if be32(blob, 0)? != FDT_MAGIC {
        return None;
    }
    let blob = blob.get(..be32(blob, 4)? as usize)?;
    let mut at = be32(blob, 8)? as usize;
    let strings = be32(blob, 12)? as usize;

    while be32(blob, at)? == FDT_NOP {
        at = at.checked_add(4)?;
    }
    if be32(blob, at)? != FDT_BEGIN_NODE {
        return None;
    }
    let name = at.checked_add(4)?;
    at = align4(name.checked_add(cstr(blob, name)?.len())?.checked_add(1)?)?;

    // The root's own properties come before its first child node.
    loop {
        match be32(blob, at)? {
            FDT_NOP => at = at.checked_add(4)?,
            FDT_PROP => {
                let len = be32(blob, at.checked_add(4)?)? as usize;
                let name = strings.checked_add(be32(blob, at.checked_add(8)?)? as usize)?;
                let start = at.checked_add(12)?;
                let end = start.checked_add(len)?;
                let value = blob.get(start..end)?;
                if cstr(blob, name)? == b"compatible" {
                    return Some(value);
                }
                at = align4(end)?;
            }
            _ => return None,
        }
    }
}

/// Whether the root node lists `wanted` in its `compatible` property.
pub fn root_is_compatible(blob: &[u8], wanted: &str) -> bool {
    match root_compatible(blob) {
        Some(list) => list.split(|&b| b == 0).any(|s| s == wanted.as_bytes()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const ORIN: &[u8] = b"nvidia,p3768-0000+p3767-0000\0nvidia,p3767-0000\0nvidia,tegra234\0";

    fn push(v: &mut Vec<u8>, word: u32) {
        v.extend_from_slice(&word.to_be_bytes());
    }

    fn prop(v: &mut Vec<u8>, name_offset: u32, value: &[u8]) {
        push(v, FDT_PROP);
        push(v, value.len() as u32);
        push(v, name_offset);
        v.extend_from_slice(value);
        while v.len() % 4 != 0 {
            v.push(0);
        }
    }

    /// A blob whose root has `model` and optionally `compatible`, and whose
    /// child node is compatible with `child,device`.
    fn blob(compatible: Option<&[u8]>) -> Vec<u8> {
        let strings = b"model\0compatible\0";
        let mut s = Vec::new();
        push(&mut s, FDT_NOP);
        push(&mut s, FDT_BEGIN_NODE);
        push(&mut s, 0); // root's name is empty
        prop(&mut s, 0, b"Some board\0");
        push(&mut s, FDT_NOP);
        if let Some(c) = compatible {
            prop(&mut s, 6, c);
        }
        push(&mut s, FDT_BEGIN_NODE);
        s.extend_from_slice(b"kid\0");
        prop(&mut s, 6, b"child,device\0");
        push(&mut s, 2);
        push(&mut s, 2);
        push(&mut s, 9);

        let mut v = Vec::new();
        push(&mut v, FDT_MAGIC);
        push(&mut v, (40 + s.len() + strings.len()) as u32);
        push(&mut v, 40);
        push(&mut v, (40 + s.len()) as u32);
        v.resize(40, 0);
        v.extend_from_slice(&s);
        v.extend_from_slice(strings);
        v
    }

    #[test]
    fn finds_every_entry_in_the_list() {
        let b = blob(Some(ORIN));
        assert!(root_is_compatible(&b, "nvidia,p3768-0000+p3767-0000"));
        assert!(root_is_compatible(&b, "nvidia,p3767-0000"));
        assert!(root_is_compatible(&b, "nvidia,tegra234"));
    }

    #[test]
    fn needs_a_whole_entry_to_match() {
        let b = blob(Some(ORIN));
        assert!(!root_is_compatible(&b, "nvidia,tegra23"));
        assert!(!root_is_compatible(&b, "nvidia,tegra2345"));
        assert!(!root_is_compatible(
            &blob(Some(b"linux,dummy-virt\0")),
            "nvidia,tegra234"
        ));
    }

    #[test]
    fn ignores_child_nodes() {
        assert!(!root_is_compatible(&blob(Some(ORIN)), "child,device"));
        assert!(!root_is_compatible(&blob(None), "child,device"));
    }

    #[test]
    fn rejects_bad_magic_and_empty_input() {
        assert!(!root_is_compatible(&[], "nvidia,tegra234"));
        let mut b = blob(Some(ORIN));
        b[0] = 0;
        assert!(!root_is_compatible(&b, "nvidia,tegra234"));
    }

    #[test]
    fn truncated_or_corrupt_blobs_never_panic() {
        let good = blob(Some(ORIN));
        for len in 0..good.len() {
            assert!(!root_is_compatible(&good[..len], "nvidia,tegra234"));
        }
        for i in 0..good.len() {
            for bad in [0x00, 0x7F, 0xFF] {
                let mut b = good.clone();
                b[i] = bad;
                let _ = root_is_compatible(&b, "nvidia,tegra234");
            }
        }
    }
}
