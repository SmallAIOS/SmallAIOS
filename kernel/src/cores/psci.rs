// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the device tree and the firmware say about starting a core: pure
//! functions, so that they are tested without a machine.
//!
//! Function numbers and answers are those of Arm DEN0022 (PSCI), sections
//! 5.1.1, 5.1.4 and 5.2.2. The device tree's `/psci` node is the Linux
//! binding `arm/psci.yaml`: with `arm,psci-0.2` or `arm,psci-1.0` the function
//! numbers are the standard's, and `method` says which instruction reaches
//! the firmware. It is never assumed.

use core::fmt;

use super::MOST;
use crate::fdt::Fdt;

/// `PSCI_VERSION`.
pub const VERSION: u64 = 0x8400_0000;
/// `CPU_ON` for 64-bit callers.
pub const CPU_ON: u64 = 0xC400_0003;

/// The instruction that reaches the firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Smc,
    Hvc,
}

impl Method {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Smc => "smc",
            Self::Hvc => "hvc",
        }
    }
}

/// Why no further core is started. Not an error: the answer stays on one core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NoPsci,
    HvcWithNothingAbove,
    Version(i64),
    NotListed(u64),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPsci => f.write_str("the device tree has no PSCI of version 0.2 or later"),
            Self::HvcWithNothingAbove => {
                f.write_str("the device tree says hvc, but nothing is above this kernel")
            }
            Self::Version(answer) => write!(f, "PSCI answers version {:#x}", *answer as u32),
            Self::NotListed(own) => {
                write!(f, "the device tree does not list this core ({own:#x})")
            }
        }
    }
}

/// How the firmware is called. `entered_at_el2` says whether this kernel was
/// itself entered at EL2: an `hvc` would then end in its own vectors.
pub fn method(fdt: &Fdt<'_>, entered_at_el2: bool) -> Result<Method, Refusal> {
    let psci = fdt.by_path("/psci").ok_or(Refusal::NoPsci)?;
    if !psci.is_enabled()
        || !(psci.is_compatible("arm,psci-0.2") || psci.is_compatible("arm,psci-1.0"))
    {
        return Err(Refusal::NoPsci);
    }
    match psci.property("method") {
        Some(b"smc\0") => Ok(Method::Smc),
        Some(b"hvc\0") if entered_at_el2 => Err(Refusal::HvcWithNothingAbove),
        Some(b"hvc\0") => Ok(Method::Hvc),
        _ => Err(Refusal::NoPsci),
    }
}

/// Major and minor version from the answer to `PSCI_VERSION`, if it is 0.2 or
/// later. A firmware without the call answers -1, not supported.
///
/// `answer` is all of `x0`. The call is a 32-bit one, so only `w0` is the
/// answer: what is above it is not to be relied on (Arm DEN0028, results of
/// SMC32 calls), and a -1 comes with zeros there.
pub fn version(answer: i64) -> Result<(u32, u32), Refusal> {
    let answer = answer as u32 as i32;
    let (major, minor) = ((answer >> 16) as u32 & 0x7FFF, answer as u32 & 0xFFFF);
    if answer < 0 || (major, minor) < (0, 2) {
        return Err(Refusal::Version(i64::from(answer)));
    }
    Ok((major, minor))
}

/// The affinity fields of `MPIDR_EL1`, which is what `CPU_ON` takes and what a
/// `cpu` node's `reg` holds: bits 39:32 and 23:0.
pub const fn affinity(mpidr: u64) -> u64 {
    mpidr & 0xFF_00FF_FFFF
}

/// The cores of the device tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpus {
    /// All that can be started by PSCI, this one included.
    pub listed: usize,
    /// The affinities of the others, in the tree's order: the first
    /// `MOST - 1` of them.
    pub others: [u64; MOST - 1],
    /// How many of `others` are used.
    pub count: usize,
}

impl Cpus {
    pub fn others(&self) -> &[u64] {
        &self.others[..self.count]
    }
}

/// List the enabled children of `/cpus` with `device_type = "cpu"` and
/// `enable-method = "psci"`. The core that asks must be among the enabled
/// ones; it runs already, so its own `enable-method` is not asked for (QEMU
/// gives a machine with one core none).
pub fn cpus(fdt: &Fdt<'_>, own_mpidr: u64) -> Result<Cpus, Refusal> {
    let own = affinity(own_mpidr);
    let not_listed = Refusal::NotListed(own);
    let cells = fdt
        .by_path("/cpus")
        .and_then(|cpus| cpus.cell("#address-cells", 0))
        .filter(|cells| (1..=2).contains(cells))
        .ok_or(not_listed)? as usize;
    let mut found = Cpus {
        listed: 0,
        others: [0; MOST - 1],
        count: 0,
    };
    let mut own_seen = false;
    // `find` visits every node; none is "wanted", so it goes to the end.
    let _ = fdt.find(|node| {
        if !node.is_child_of("/cpus")
            || !node.is_enabled()
            || node.property("device_type") != Some(b"cpu\0")
        {
            return false;
        }
        let Some(reg) = node.number("reg", cells) else {
            return false;
        };
        if reg == own {
            own_seen = true;
            found.listed += 1;
            return false;
        }
        if !node.has_string("enable-method", "psci") {
            return false;
        }
        found.listed += 1;
        if found.count < MOST - 1 {
            found.others[found.count] = reg;
            found.count += 1;
        }
        false
    });
    if !own_seen {
        return Err(not_listed);
    }
    Ok(found)
}

/// The firmware's answer to `CPU_ON`, in words.
pub const fn answer_name(answer: i64) -> &'static str {
    match answer {
        0 => "success",
        -1 => "not supported",
        -2 => "invalid parameters",
        -3 => "denied",
        -4 => "already on",
        -5 => "on pending",
        -6 => "internal failure",
        -7 => "not present",
        -8 => "disabled",
        -9 => "invalid address",
        _ => "an answer the standard does not have",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::tests::Builder;
    use alloc::format;
    use alloc::vec::Vec;

    /// A tree with `/psci` and `/cpus` as given. A cpu is `(reg, status,
    /// enable-method)`.
    fn tree(
        psci: Option<(&[u8], &[u8])>,
        cells: u32,
        cpus: &[(u64, Option<&[u8]>, &[u8])],
    ) -> Vec<u8> {
        let mut b = Builder::default();
        b.begin("");
        if let Some((compatible, method)) = psci {
            b.begin("psci")
                .bytes("compatible", compatible)
                .bytes("method", method)
                .end();
        }
        b.begin("cpus").cells("#address-cells", &[cells]);
        for (reg, status, enable) in cpus {
            b.begin(&format!("cpu@{reg:x}"));
            if cells == 2 {
                b.cells("reg", &[(reg >> 32) as u32, *reg as u32]);
            } else {
                b.cells("reg", &[*reg as u32]);
            }
            b.bytes("device_type", b"cpu\0")
                .bytes("enable-method", enable);
            if let Some(status) = status {
                b.bytes("status", status);
            }
            // A node below a cpu is no cpu.
            b.begin("cache")
                .bytes("device_type", b"cpu\0")
                .bytes("enable-method", b"psci\0")
                .cells("reg", &[77])
                .end();
            b.end();
        }
        b.begin("cpu-map").end();
        b.end();
        // A cpu elsewhere is none either.
        b.begin("other")
            .begin("cpu@63")
            .cells("reg", &[99])
            .bytes("device_type", b"cpu\0")
            .bytes("enable-method", b"psci\0")
            .end()
            .end();
        b.end();
        b.finish()
    }

    const V1: &[u8] = b"arm,psci-1.0\0arm,psci-0.2\0arm,psci\0";

    #[test]
    fn the_method_is_read_and_never_assumed() {
        let of = |psci, el2| method(&Fdt::new(&tree(psci, 1, &[])).unwrap(), el2);
        assert_eq!(of(Some((V1, b"smc\0")), true), Ok(Method::Smc));
        assert_eq!(of(Some((V1, b"smc\0")), false), Ok(Method::Smc));
        assert_eq!(of(Some((V1, b"hvc\0")), false), Ok(Method::Hvc));
        assert_eq!(
            of(Some((V1, b"hvc\0")), true),
            Err(Refusal::HvcWithNothingAbove)
        );
        assert_eq!(
            of(Some((b"arm,psci-0.2\0", b"smc\0")), true),
            Ok(Method::Smc)
        );
        assert_eq!(of(None, true), Err(Refusal::NoPsci));
        // Version 0.1 has function numbers of its own, in the tree.
        assert_eq!(
            of(Some((b"arm,psci\0", b"smc\0")), true),
            Err(Refusal::NoPsci)
        );
        assert_eq!(of(Some((V1, b"smc")), true), Err(Refusal::NoPsci));
        assert_eq!(of(Some((V1, b"SMC\0")), true), Err(Refusal::NoPsci));
        assert_eq!(of(Some((V1, b"")), true), Err(Refusal::NoPsci));
    }

    #[test]
    fn versions_from_0_2_on_are_taken() {
        assert_eq!(version(0x0001_0001), Ok((1, 1)));
        assert_eq!(version(2), Ok((0, 2)));
        assert_eq!(version(0x0001_0000), Ok((1, 0)));
        for bad in [-1, 0, 1, -2, i64::from(i32::MIN)] {
            assert_eq!(version(bad), Err(Refusal::Version(bad)));
        }
        // Only the lower half is looked at: these are version 0.0.
        for bad in [i64::MIN, 1 << 32] {
            assert_eq!(version(bad), Err(Refusal::Version(0)));
        }
    }

    /// `PSCI_VERSION` is a 32-bit call: its answer is `w0`, and the upper
    /// half of `x0` says nothing (Arm DEN0028, results of SMC32 calls).
    #[test]
    fn the_version_is_read_from_the_lower_half_alone() {
        // "Not supported", -1 in `w0`, with nothing or anything above it.
        for refusal in [0xFFFF_FFFFu64, 0xFFFF_FFFF_FFFF_FFFF, 0x1234_5678_FFFF_FFFF] {
            assert_eq!(
                version(refusal as i64),
                Err(Refusal::Version(-1)),
                "{refusal:#x}"
            );
        }
        assert_eq!(
            version(0x8000_0000),
            Err(Refusal::Version(i64::from(i32::MIN)))
        );
        // A good answer, whatever the firmware left above it.
        assert_eq!(version(0xDEAD_BEEF_0001_0001u64 as i64), Ok((1, 1)));
        assert_eq!(version(0xFFFF_FFFF_0000_0002u64 as i64), Ok((0, 2)));
        assert_eq!(version(0x7FFF_FFFF), Ok((0x7FFF, 0xFFFF)));
        assert_eq!(
            format!("{}", Refusal::Version(-1)),
            "PSCI answers version 0xffffffff"
        );
    }

    #[test]
    fn lists_the_other_cores_in_the_trees_order() {
        let psci: &[u8] = b"psci\0";
        let four: Vec<_> = (0..4u64).map(|n| (n, None, psci)).collect();
        let blob = tree(Some((V1, b"smc\0")), 1, &four);
        let fdt = Fdt::new(&blob).unwrap();
        let cpus_of_0 = cpus(&fdt, 0x8000_0000).unwrap();
        assert_eq!(cpus_of_0.listed, 4);
        assert_eq!(cpus_of_0.others(), [1, 2, 3]);
        // Whichever core asks, the others are the rest.
        assert_eq!(cpus(&fdt, 2).unwrap().others(), [0, 1, 3]);
        assert_eq!(cpus(&fdt, 9), Err(Refusal::NotListed(9)));

        // The Orin: two cells, and the number in the second affinity field.
        let orin: Vec<_> = (0..8u64)
            .map(|n| (n << 8, Some(&b"okay\0"[..]), psci))
            .collect();
        let blob = tree(Some((V1, b"smc\0")), 2, &orin);
        let found = cpus(&Fdt::new(&blob).unwrap(), 0x8100_0000).unwrap();
        assert_eq!(found.listed, 8);
        assert_eq!(
            found.others(),
            [0x100, 0x200, 0x300, 0x400, 0x500, 0x600, 0x700]
        );

        // More than eight: the first seven others, and all are counted.
        let many: Vec<_> = (0..12u64).map(|n| (n, None, psci)).collect();
        let blob = tree(Some((V1, b"smc\0")), 1, &many);
        let found = cpus(&Fdt::new(&blob).unwrap(), 0).unwrap();
        assert_eq!((found.listed, found.count), (12, 7));
        assert_eq!(found.others(), [1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn leaves_out_cores_that_are_disabled_or_started_otherwise() {
        let cpus_in = [
            (0u64, None, &b"psci\0"[..]),
            (1, Some(&b"disabled\0"[..]), b"psci\0"),
            (2, None, b"spin-table\0"),
            (3, Some(&b"okay\0"[..]), b"psci\0"),
        ];
        let blob = tree(Some((V1, b"smc\0")), 1, &cpus_in);
        let fdt = Fdt::new(&blob).unwrap();
        let found = cpus(&fdt, 0).unwrap();
        assert_eq!((found.listed, found.others()), (2, &[3u64][..]));
        // This core runs, however it was started. A disabled one is not listed.
        let found = cpus(&fdt, 2).unwrap();
        assert_eq!((found.listed, found.others()), (3, &[0u64, 3][..]));
        assert_eq!(cpus(&fdt, 1), Err(Refusal::NotListed(1)));
        // QEMU's machine with one core: no `enable-method` at all.
        let blob = tree(Some((V1, b"smc\0")), 1, &[(0, None, b"\0")]);
        let found = cpus(&Fdt::new(&blob).unwrap(), 0).unwrap();
        assert_eq!((found.listed, found.count), (1, 0));
        // Alone.
        let blob = tree(Some((V1, b"smc\0")), 1, &cpus_in[..1]);
        let found = cpus(&Fdt::new(&blob).unwrap(), 0).unwrap();
        assert_eq!((found.listed, found.count), (1, 0));
        // Cells that this reader does not take, and no `/cpus` at all.
        let blob = tree(Some((V1, b"smc\0")), 3, &[]);
        assert_eq!(
            cpus(&Fdt::new(&blob).unwrap(), 0),
            Err(Refusal::NotListed(0))
        );
        let mut b = Builder::default();
        let blob = b.begin("").end().finish();
        assert_eq!(
            cpus(&Fdt::new(&blob).unwrap(), 5),
            Err(Refusal::NotListed(5))
        );
    }

    #[test]
    fn affinity_and_answers() {
        assert_eq!(affinity(0x8100_0000), 0);
        assert_eq!(affinity(0x8100_0300), 0x300);
        assert_eq!(affinity(0xFFFF_FF12_C100_0300), 0x12_0000_0300);
        assert_eq!(answer_name(0), "success");
        assert_eq!(answer_name(-2), "invalid parameters");
        assert_eq!(answer_name(-4), "already on");
        assert_eq!(answer_name(-9), "invalid address");
        assert_eq!(answer_name(-77), "an answer the standard does not have");
        assert_eq!(
            format!("{}", Refusal::NotListed(0x300)),
            "the device tree does not list this core (0x300)"
        );
    }
}
