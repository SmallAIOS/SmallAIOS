// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! How much memory this process can expect to use.
//!
//! Feeds the model memory budget ([`MemoryBudget`]): a model larger
//! than a share of this figure is refused before it is loaded. Lives on
//! the binary side because it asks the host operating system; a
//! bare-metal build uses [`MemoryBudget::BARE_METAL_RAM_BYTES`] instead.
//!
//! [`MemoryBudget`]: smallaios_container::config::MemoryBudget
//! [`MemoryBudget::BARE_METAL_RAM_BYTES`]: smallaios_container::config::MemoryBudget::BARE_METAL_RAM_BYTES

/// Bytes of memory available to this process, or `None` when the
/// platform gives no answer.
///
/// - Linux: `MemAvailable` from `/proc/meminfo` (`MemTotal` on kernels
///   without it), capped by the control-group memory limit when one is
///   set — inside a container `/proc/meminfo` describes the host.
/// - macOS: installed memory, `hw.memsize`.
/// - Elsewhere, and as the fallback: physical pages × page size.
pub fn available_ram_bytes() -> Option<u64> {
    platform_ram_bytes().or_else(physical_ram_bytes)
}

#[cfg(target_os = "linux")]
fn platform_ram_bytes() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let available = parse_meminfo(&meminfo)?;
    Some(match cgroup_limit_bytes() {
        Some(limit) => available.min(limit),
        None => available,
    })
}

#[cfg(target_os = "macos")]
fn platform_ram_bytes() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut len = core::mem::size_of::<u64>();
    // SAFETY: the name is NUL-terminated, `bytes` is a valid buffer of
    // `len` bytes for the 64-bit value `hw.memsize` returns, and no new
    // value is being set.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut bytes as *mut u64).cast(),
            &mut len,
            core::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && bytes > 0).then_some(bytes)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn platform_ram_bytes() -> Option<u64> {
    None
}

/// Physical pages × page size, from `sysconf`.
#[cfg(unix)]
fn physical_ram_bytes() -> Option<u64> {
    // SAFETY: `sysconf` only reads its integer argument.
    let (pages, page_size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    if pages <= 0 || page_size <= 0 {
        return None;
    }
    (pages as u64).checked_mul(page_size as u64)
}

#[cfg(not(unix))]
fn physical_ram_bytes() -> Option<u64> {
    None
}

/// Reads `MemAvailable` (or, failing that, `MemTotal`) from the text of
/// `/proc/meminfo`, in bytes.
///
/// A field that reads zero counts as missing: downstream `0` means
/// "unknown", which would switch the memory budget off exactly when
/// memory is shortest.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_meminfo(text: &str) -> Option<u64> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| {
                let rest = line.strip_prefix(name)?.strip_prefix(':')?;
                let mut parts = rest.split_whitespace();
                let value: u64 = parts.next()?.parse().ok()?;
                match parts.next() {
                    Some("kB") => value.checked_mul(1024),
                    None => Some(value),
                    Some(_) => None,
                }
            })
            .filter(|&bytes| bytes > 0)
    };
    field("MemAvailable").or_else(|| field("MemTotal"))
}

/// Parses a control-group memory limit file: a byte count, or `max`
/// (version 2) or a huge number (version 1) when there is no limit.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_cgroup_limit(text: &str) -> Option<u64> {
    /// Version 1 reports "no limit" as the largest page-aligned i64.
    const UNLIMITED: u64 = 1 << 62;
    let value: u64 = text.trim().parse().ok()?;
    (value > 0 && value < UNLIMITED).then_some(value)
}

#[cfg(target_os = "linux")]
fn cgroup_limit_bytes() -> Option<u64> {
    [
        "/sys/fs/cgroup/memory.max",
        "/sys/fs/cgroup/memory/memory.limit_in_bytes",
    ]
    .iter()
    .find_map(|path| parse_cgroup_limit(&std::fs::read_to_string(path).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "MemTotal:       16303412 kB\n\
                           MemFree:         1203948 kB\n\
                           MemAvailable:    9876543 kB\n\
                           Buffers:          123456 kB\n";

    #[test]
    fn meminfo_prefers_mem_available() {
        assert_eq!(parse_meminfo(MEMINFO), Some(9_876_543 * 1024));
    }

    #[test]
    fn meminfo_falls_back_to_mem_total() {
        let old_kernel = "MemTotal:       16303412 kB\nMemFree:         1203948 kB\n";
        assert_eq!(parse_meminfo(old_kernel), Some(16_303_412 * 1024));
        // A longer field with the same prefix is not a match.
        assert_eq!(parse_meminfo("MemTotalExtra: 5 kB\n"), None);
    }

    #[test]
    fn meminfo_without_usable_fields() {
        assert_eq!(parse_meminfo(""), None);
        assert_eq!(parse_meminfo("MemAvailable: lots kB\n"), None);
        assert_eq!(parse_meminfo("MemAvailable: 5 MB\n"), None);
        assert_eq!(parse_meminfo("MemAvailable: 4096\n"), Some(4096));
    }

    #[test]
    fn meminfo_zero_is_not_an_answer() {
        // A zero MemAvailable falls back to MemTotal…
        let exhausted = "MemTotal:       16303412 kB\nMemAvailable:          0 kB\n";
        assert_eq!(parse_meminfo(exhausted), Some(16_303_412 * 1024));
        // …and with nothing else to go on there is no answer, so the
        // caller falls back to the physical page count.
        assert_eq!(parse_meminfo("MemAvailable:       0 kB\n"), None);
        assert_eq!(parse_meminfo("MemTotal: 0 kB\nMemAvailable: 0\n"), None);
    }

    #[test]
    fn cgroup_limits() {
        assert_eq!(parse_cgroup_limit("8589934592\n"), Some(8 << 30));
        assert_eq!(parse_cgroup_limit("max\n"), None);
        assert_eq!(parse_cgroup_limit("9223372036854771712\n"), None);
        assert_eq!(parse_cgroup_limit("0\n"), None);
        assert_eq!(parse_cgroup_limit(""), None);
    }

    #[test]
    fn this_machine_reports_its_memory() {
        // Every platform the container runs on has an answer, and no
        // test host has less than 64 MiB.
        let bytes = available_ram_bytes().expect("available memory");
        assert!(bytes > 64 << 20, "{}", bytes);
        assert!(physical_ram_bytes().is_some());
    }
}
