// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Flattened-device-tree queries that need no allocation.
//!
//! Early boot uses them to decide which hardware it is running on and where
//! its registers are. Every read is bounds-checked: a malformed blob gives
//! `None` or `false`, never a panic or an out-of-bounds read, and every walk
//! ends, because each step moves forward in the blob.

/// Magic number at offset 0 of a device tree blob (big-endian).
pub const FDT_MAGIC: u32 = 0xD00D_FEED;

const FDT_BEGIN_NODE: u32 = 1;
const FDT_END_NODE: u32 = 2;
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

/// Nodes nested deeper than this are skipped. Tegra234's tree needs 6.
const MAX_DEPTH: usize = 10;

/// One step through the structure block. `NOP`s are skipped.
enum Token<'a> {
    Begin { name: &'a [u8] },
    End,
    Prop { name: &'a [u8], value: &'a [u8] },
}

/// A device tree blob whose header makes sense.
#[derive(Clone, Copy)]
pub struct Fdt<'a> {
    blob: &'a [u8],
    structure: usize,
    strings: usize,
}

impl<'a> Fdt<'a> {
    /// Check the header. The blob may be longer than the tree in it.
    pub fn new(blob: &'a [u8]) -> Option<Self> {
        if be32(blob, 0)? != FDT_MAGIC {
            return None;
        }
        Some(Self {
            blob: blob.get(..be32(blob, 4)? as usize)?,
            structure: be32(blob, 8)? as usize,
            strings: be32(blob, 12)? as usize,
        })
    }

    /// The token at `at` and the offset after it. `None` at the end of the
    /// tree or on anything malformed.
    fn token(&self, mut at: usize) -> Option<(Token<'a>, usize)> {
        loop {
            let body = at.checked_add(4)?;
            match be32(self.blob, at)? {
                FDT_NOP => at = body,
                FDT_BEGIN_NODE => {
                    let name = cstr(self.blob, body)?;
                    let next = align4(body.checked_add(name.len())?.checked_add(1)?)?;
                    return Some((Token::Begin { name }, next));
                }
                FDT_END_NODE => return Some((Token::End, body)),
                FDT_PROP => {
                    let len = be32(self.blob, body)? as usize;
                    let name = be32(self.blob, body.checked_add(4)?)? as usize;
                    let name = cstr(self.blob, self.strings.checked_add(name)?)?;
                    let start = body.checked_add(8)?;
                    let end = start.checked_add(len)?;
                    let value = self.blob.get(start..end)?;
                    return Some((Token::Prop { name, value }, align4(end)?));
                }
                _ => return None,
            }
        }
    }

    /// The first node, in tree order, for which `wanted` is true.
    pub fn find(&self, mut wanted: impl FnMut(&Node<'a>) -> bool) -> Option<Node<'a>> {
        let mut node = Node {
            fdt: *self,
            starts: [0; MAX_DEPTH],
            depth: 0,
        };
        // Counts every open node, also those too deep to record.
        let mut open = 0usize;
        let mut at = self.structure;
        loop {
            let (token, next) = self.token(at)?;
            match token {
                Token::Begin { .. } => {
                    open += 1;
                    if open <= MAX_DEPTH {
                        node.starts[open - 1] = at;
                        node.depth = open;
                        if wanted(&node) {
                            return Some(node);
                        }
                    }
                }
                Token::End => {
                    open = open.checked_sub(1)?;
                    if open == 0 {
                        return None;
                    }
                }
                Token::Prop { .. } => {}
            }
            at = next;
        }
    }

    pub fn root(&self) -> Option<Node<'a>> {
        self.find(|_| true)
    }

    /// The node at an absolute path such as `/chosen/framebuffer`. Names
    /// must match in full, unit address included.
    pub fn by_path(&self, path: &str) -> Option<Node<'a>> {
        let path = path.strip_prefix('/')?;
        if path.is_empty() {
            return self.root();
        }
        self.find(|node| {
            let mut depth = 1;
            for part in path.split('/') {
                depth += 1;
                if depth > node.depth || node.name_at(depth) != Some(part.as_bytes()) {
                    return false;
                }
            }
            depth == node.depth
        })
    }

    /// The node other nodes refer to by this number.
    pub fn by_phandle(&self, phandle: u32) -> Option<Node<'a>> {
        self.find(|node| node.phandle() == Some(phandle))
    }

    /// The first node that lists `compatible`.
    pub fn by_compatible(&self, compatible: &str) -> Option<Node<'a>> {
        self.find(|node| node.is_compatible(compatible))
    }
}

/// One node, and the way to it from the root.
#[derive(Clone, Copy)]
pub struct Node<'a> {
    fdt: Fdt<'a>,
    /// Offsets of the nodes from the root to this one.
    starts: [usize; MAX_DEPTH],
    /// How many of `starts` are used. The root has depth 1.
    depth: usize,
}

impl<'a> Node<'a> {
    fn name_at(&self, depth: usize) -> Option<&'a [u8]> {
        match self.fdt.token(*self.starts.get(depth.checked_sub(1)?)?)?.0 {
            Token::Begin { name } => Some(name),
            _ => None,
        }
    }

    /// The name with its unit address, such as `pwm@32a0000`.
    pub fn name(&self) -> &'a [u8] {
        self.name_at(self.depth).unwrap_or(b"")
    }

    fn parent(&self) -> Option<Node<'a>> {
        (self.depth > 1).then(|| Node {
            depth: self.depth - 1,
            ..*self
        })
    }

    /// The raw value of a property. A property without a value gives an
    /// empty slice.
    pub fn property(&self, wanted: &str) -> Option<&'a [u8]> {
        let (_, mut at) = self
            .fdt
            .token(*self.starts.get(self.depth.checked_sub(1)?)?)?;
        // A node's own properties come before its first child.
        loop {
            match self.fdt.token(at)? {
                (Token::Prop { name, value }, _) if name == wanted.as_bytes() => {
                    return Some(value)
                }
                (Token::Prop { .. }, next) => at = next,
                _ => return None,
            }
        }
    }

    /// The 32-bit cell at `index` of a property.
    pub fn cell(&self, property: &str, index: usize) -> Option<u32> {
        be32(self.property(property)?, index.checked_mul(4)?)
    }

    /// Whether a list-of-strings property holds `wanted`.
    fn lists(&self, property: &str, wanted: &str) -> bool {
        self.property(property)
            .is_some_and(|v| v.split(|&b| b == 0).any(|s| s == wanted.as_bytes()))
    }

    /// Whether this is a direct child of the node at the absolute `path`.
    pub fn is_child_of(&self, path: &str) -> bool {
        let Some(parent) = self.parent() else {
            return false;
        };
        let mut depth = 1;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            depth += 1;
            if depth > parent.depth || parent.name_at(depth) != Some(part.as_bytes()) {
                return false;
            }
        }
        depth == parent.depth
    }

    /// The number in the first `cells` cells of a property, one or two.
    pub fn number(&self, property: &str, cells: usize) -> Option<u64> {
        if !(1..=2).contains(&cells) {
            return None;
        }
        number(self.property(property)?, &mut 0, cells)
    }

    /// Whether a property that lists strings holds `wanted`.
    pub fn has_string(&self, property: &str, wanted: &str) -> bool {
        self.lists(property, wanted)
    }

    pub fn is_compatible(&self, wanted: &str) -> bool {
        self.lists("compatible", wanted)
    }

    pub fn phandle(&self) -> Option<u32> {
        self.cell("phandle", 0)
    }

    /// Whether this node's own `status` allows using it. No `status` means
    /// yes.
    pub fn is_enabled(&self) -> bool {
        self.property("status").is_none()
            || self.lists("status", "okay")
            || self.lists("status", "ok")
    }

    /// Entry `index` of `reg` as a CPU address and a size.
    ///
    /// `None` if a bus on the way to the root has no `ranges`, or does not
    /// cover the whole entry, or uses addresses wider than 64 bits.
    pub fn address(&self, index: usize) -> Option<(u64, u64)> {
        let mut bus = self.parent()?;
        let (address_cells, size_cells) = bus.child_cells()?;
        let reg = self.property("reg")?;
        let mut at = index.checked_mul((address_cells + size_cells) * 4)?;
        let mut address = number(reg, &mut at, address_cells)?;
        let size = number(reg, &mut at, size_cells)?;

        while let Some(above) = bus.parent() {
            address = bus.translate_up(&above, address, size)?;
            bus = above;
        }
        Some((address, size))
    }

    /// Cells per address and per size in this node's children.
    fn child_cells(&self) -> Option<(usize, usize)> {
        let address = self.cell("#address-cells", 0).unwrap_or(2);
        let size = self.cell("#size-cells", 0).unwrap_or(1);
        (address <= 2 && size <= 2).then_some((address as usize, size as usize))
    }

    /// Translate an address on this bus to one on the bus above it.
    fn translate_up(&self, above: &Node<'a>, address: u64, size: u64) -> Option<u64> {
        let ranges = self.property("ranges")?;
        if ranges.is_empty() {
            return Some(address);
        }
        let (child_cells, size_cells) = self.child_cells()?;
        let (parent_cells, _) = above.child_cells()?;
        // Without this, an entry of no cells would never move forward.
        if child_cells == 0 || size_cells == 0 {
            return None;
        }
        let mut at = 0;
        loop {
            let child = number(ranges, &mut at, child_cells)?;
            let parent = number(ranges, &mut at, parent_cells)?;
            let length = number(ranges, &mut at, size_cells)?;
            if let Some(offset) = address.checked_sub(child) {
                if offset.checked_add(size)? <= length {
                    return parent.checked_add(offset);
                }
            }
        }
    }
}

/// Read a number of `cells` cells at `at`, and move `at` past it.
fn number(value: &[u8], at: &mut usize, cells: usize) -> Option<u64> {
    let mut n = 0u64;
    for _ in 0..cells {
        n = n << 32 | be32(value, *at)? as u64;
        *at = at.checked_add(4)?;
    }
    Some(n)
}

/// Whether the root node lists `wanted` in its `compatible` property.
pub fn root_is_compatible(blob: &[u8], wanted: &str) -> bool {
    Fdt::new(blob)
        .and_then(|fdt| fdt.root())
        .is_some_and(|root| root.is_compatible(wanted))
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// Builds a tree the way `dtc` would.
    #[derive(Default)]
    pub(crate) struct Builder {
        structure: Vec<u8>,
        strings: Vec<u8>,
    }

    impl Builder {
        pub(crate) fn begin(&mut self, name: &str) -> &mut Self {
            push(&mut self.structure, FDT_BEGIN_NODE);
            self.structure.extend_from_slice(name.as_bytes());
            self.structure.push(0);
            while self.structure.len() % 4 != 0 {
                self.structure.push(0);
            }
            self
        }

        pub(crate) fn end(&mut self) -> &mut Self {
            push(&mut self.structure, FDT_END_NODE);
            self
        }

        pub(crate) fn bytes(&mut self, name: &str, value: &[u8]) -> &mut Self {
            let offset = self.strings.len() as u32;
            self.strings.extend_from_slice(name.as_bytes());
            self.strings.push(0);
            prop(&mut self.structure, offset, value);
            self
        }

        pub(crate) fn cells(&mut self, name: &str, cells: &[u32]) -> &mut Self {
            let value: Vec<u8> = cells.iter().flat_map(|c| c.to_be_bytes()).collect();
            self.bytes(name, &value)
        }

        pub(crate) fn finish(&mut self) -> Vec<u8> {
            push(&mut self.structure, 9);
            let mut v = Vec::new();
            push(&mut v, FDT_MAGIC);
            push(
                &mut v,
                (40 + self.structure.len() + self.strings.len()) as u32,
            );
            push(&mut v, 40);
            push(&mut v, (40 + self.structure.len()) as u32);
            v.resize(40, 0);
            v.extend_from_slice(&self.structure);
            v.extend_from_slice(&self.strings);
            v
        }
    }

    /// The parts of an Orin tree this kernel looks for.
    fn orin() -> Vec<u8> {
        let mut b = Builder {
            structure: Vec::new(),
            strings: Vec::new(),
        };
        b.begin("")
            .cells("#address-cells", &[2])
            .cells("#size-cells", &[2])
            .bytes("compatible", ORIN)
            .begin("bus@0")
            .cells("#address-cells", &[2])
            .cells("#size-cells", &[2])
            .cells("ranges", &[0, 0, 0, 0, 0x100, 0])
            .begin("pwm@32a0000")
            .cells("reg", &[0, 0x032A_0000, 0, 0x1_0000])
            .bytes("status", b"okay\0")
            .cells("phandle", &[7])
            .end()
            .end()
            .begin("sram@40000000")
            .cells("reg", &[0, 0x4000_0000, 0, 0x8_0000])
            .cells("#address-cells", &[1])
            .cells("#size-cells", &[1])
            .cells("ranges", &[0, 0, 0x4000_0000, 0x8_0000])
            .begin("sram@70000")
            .cells("reg", &[0x7_0000, 0x1000])
            .cells("phandle", &[8])
            .end()
            .begin("sram@7f800")
            .cells("reg", &[0x7_F800, 0x1000])
            .end()
            .end()
            .begin("i2c")
            .cells("#address-cells", &[1])
            .cells("#size-cells", &[0])
            .begin("sensor@4c")
            .cells("reg", &[0x4C])
            .end()
            .end()
            .begin("bpmp")
            .bytes(
                "compatible",
                b"nvidia,tegra234-bpmp\0nvidia,tegra186-bpmp\0",
            )
            .cells("shmem", &[8, 9])
            .end()
            .begin("chosen")
            .begin("framebuffer")
            .bytes("compatible", b"simple-framebuffer\0")
            .bytes("status", b"disabled\0")
            .end()
            .end()
            .end()
            .finish()
    }

    #[test]
    fn finds_nodes_by_path_phandle_and_compatible() {
        let blob = orin();
        let fdt = Fdt::new(&blob).unwrap();
        assert_eq!(fdt.by_path("/").unwrap().name(), b"");
        assert_eq!(
            fdt.by_path("/bus@0/pwm@32a0000").unwrap().phandle(),
            Some(7)
        );
        assert_eq!(fdt.by_phandle(8).unwrap().name(), b"sram@70000");
        let bpmp = fdt.by_compatible("nvidia,tegra186-bpmp").unwrap();
        assert_eq!(bpmp.name(), b"bpmp");
        assert_eq!(bpmp.cell("shmem", 1), Some(9));
        assert_eq!(bpmp.cell("shmem", 2), None);
        assert_eq!(bpmp.property("reg"), None);
    }

    #[test]
    fn a_path_must_match_in_full() {
        let blob = orin();
        let fdt = Fdt::new(&blob).unwrap();
        for path in [
            "",
            "bus@0",
            "/bus",
            "/bus@0/",
            "/pwm@32a0000",
            "/framebuffer",
            "/chosen/framebuffer/x",
            "/bus@0/framebuffer",
        ] {
            assert!(fdt.by_path(path).is_none(), "{path}");
        }
        assert!(fdt.by_phandle(9).is_none());
    }

    #[test]
    fn status_decides_whether_a_node_is_enabled() {
        let blob = orin();
        let fdt = Fdt::new(&blob).unwrap();
        assert!(fdt.by_path("/bus@0/pwm@32a0000").unwrap().is_enabled());
        assert!(fdt.by_path("/bpmp").unwrap().is_enabled());
        assert!(!fdt.by_path("/chosen/framebuffer").unwrap().is_enabled());
    }

    #[test]
    fn addresses_go_through_every_bus() {
        let blob = orin();
        let fdt = Fdt::new(&blob).unwrap();
        let address = |path| fdt.by_path(path).unwrap().address(0);
        assert_eq!(address("/bus@0/pwm@32a0000"), Some((0x032A_0000, 0x1_0000)));
        assert_eq!(address("/sram@40000000"), Some((0x4000_0000, 0x8_0000)));
        assert_eq!(
            address("/sram@40000000/sram@70000"),
            Some((0x4007_0000, 0x1000))
        );
    }

    #[test]
    fn no_address_without_a_bus_that_covers_it() {
        let blob = orin();
        let fdt = Fdt::new(&blob).unwrap();
        // Half of it lies outside the bus's range.
        assert_eq!(
            fdt.by_path("/sram@40000000/sram@7f800").unwrap().address(0),
            None
        );
        // An I2C address is not a memory address.
        assert_eq!(fdt.by_path("/i2c/sensor@4c").unwrap().address(0), None);
        assert_eq!(fdt.by_path("/bpmp").unwrap().address(0), None);
        assert_eq!(fdt.by_phandle(8).unwrap().address(1), None);
        assert_eq!(fdt.root().unwrap().address(0), None);
        assert_eq!(fdt.by_phandle(8).unwrap().address(usize::MAX), None);
    }

    #[test]
    fn deep_nodes_are_skipped_and_the_rest_still_found() {
        let mut b = Builder {
            structure: Vec::new(),
            strings: Vec::new(),
        };
        b.begin("");
        for _ in 0..MAX_DEPTH + 5 {
            b.begin("d");
        }
        b.bytes("compatible", b"too,deep\0");
        for _ in 0..MAX_DEPTH + 5 {
            b.end();
        }
        b.begin("after").end().end();
        let blob = b.finish();
        let fdt = Fdt::new(&blob).unwrap();
        assert!(fdt.by_compatible("too,deep").is_none());
        assert_eq!(fdt.by_path("/after").unwrap().name(), b"after");
    }

    /// Every query on one blob. The results do not matter, only that none
    /// of them panics or hangs.
    fn query_everything(blob: &[u8]) {
        let Some(fdt) = Fdt::new(blob) else { return };
        let _ = fdt.by_path("/sram@40000000/sram@70000");
        let _ = fdt.by_phandle(8);
        let _ = fdt.by_compatible("nvidia,tegra234-bpmp");
        let _ = fdt.find(|node| {
            let _ = (node.name(), node.address(0), node.address(1));
            let _ = node.is_enabled();
            false
        });
    }

    #[test]
    fn damaged_trees_never_panic() {
        let good = orin();
        for len in 0..good.len() {
            assert!(Fdt::new(&good[..len]).is_none());
            // The same cut, with a header that claims it is complete.
            let mut b = good[..len].to_vec();
            if len >= 8 {
                b[4..8].copy_from_slice(&(len as u32).to_be_bytes());
            }
            query_everything(&b);
        }
        for i in 0..good.len() {
            for bad in [0x00, 0x01, 0x02, 0x04, 0x7F, 0xFF] {
                let mut b = good.clone();
                b[i] = bad;
                query_everything(&b);
            }
        }
    }
}
