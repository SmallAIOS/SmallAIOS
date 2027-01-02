// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! UEFI boot path for Tegra234 (Jetson Orin family).
//!
//! Entered via `efi_main(image_handle, system_table) -> Status` from the
//! `aarch64-unknown-uefi` bin target (`smallaios-uefi`).
//!
//! Flow:
//! 1. Print a banner through UEFI's `con_out`.
//! 2. Find the DTB in `system_table.configuration_table[]`.
//! 3. If the DTB says this is a Tegra234, move console output to the TCU
//!    mailbox (`tegra234_uart`), which does not depend on UEFI.
//!    With the `boot-screen` feature, then draw our picture (`boot_screen`).
//! 4. Leave UEFI: `GetMemoryMap` + `ExitBootServices`.
//! 5. Drop from EL2 to EL1 (`uefi_el1`).
//! 6. Jump to `kernel_main(dtb_addr)`.
//!
//! If step 3 fails, steps 4 and 5 are skipped and the kernel runs with boot
//! services still alive, because that is the only console it has. That is
//! also what happens under OVMF in CI, which is not a Tegra234. If step 5
//! refuses, the kernel runs at EL2 without a tick.
//!
//! The page tables and the stack stay the ones UEFI set up.
//!
//! The `uefi-virt-test` feature builds the same path for QEMU's `virt`
//! machine, where CI can run steps 4 to 6.

#![cfg(feature = "uefi")]

use crate::uart;
use crate::uefi::{
    ConfigurationTable, Handle, MemoryDescriptor, Status, SystemTable, EFI_DTB_TABLE_GUID,
};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};

/// Devicetree blob pointer captured during `efi_main`.
///
/// # Safety
/// Only written from `efi_main`, only once, while still under UEFI's
/// boot-services environment (single-threaded, identity-mapped).
pub(crate) static mut DTB_PTR: *const c_void = core::ptr::null();

/// System-table pointer captured during `efi_main`, used by
/// `crate::tegra234_uart` to print through `con_out`.
///
/// # Safety
/// Only written by `efi_main`. Valid only while boot services are running,
/// so it is cleared once `ExitBootServices` is called.
pub(crate) static mut SYSTEM_TABLE: *const SystemTable = core::ptr::null();

/// Memory regions harvested from UEFI's `GetMemoryMap` and exposed
/// to the kernel via [`efi_memory_regions`]. NVIDIA's UEFI rewrites
/// the DTB on Tegra234 and does **not** put `/memory@…` nodes at
/// the standard root depth (the root only holds `/tegra-carveouts`
/// and `/bus@0`); the firmware-blessed source of truth for usable
/// RAM is the EFI memory map, not the FDT. This array is populated
/// during `efi_main` and read from `kernel_main`.
const EFI_MAX_REGIONS: usize = 64;
#[derive(Clone, Copy)]
pub struct EfiMemRegion {
    pub base: u64,
    pub size: u64,
}
static mut EFI_REGIONS: [EfiMemRegion; EFI_MAX_REGIONS] =
    [EfiMemRegion { base: 0, size: 0 }; EFI_MAX_REGIONS];
static mut EFI_REGION_COUNT: usize = 0;

/// `EfiConventionalMemory` (UEFI 2.10 §7.2 Table 7-5) — usable RAM
/// from the kernel's perspective. The other types (BootServicesCode,
/// RuntimeServicesData, ACPI, MemoryMapped IO, Reserved, etc.) are
/// either firmware-owned, MMIO, or reclaimable post-`ExitBootServices`
/// but not yet usable by us. We start by treating ConventionalMemory
/// as the only usable category.
const EFI_CONVENTIONAL_MEMORY: u32 = 7;

/// Walk the system table's configuration entries and return the
/// vendor-table pointer for `EFI_DTB_TABLE_GUID`, or null if not found.
///
/// # Safety
/// Caller must guarantee `system_table` is a valid UEFI system table
/// pointer with `configuration_table` and `number_of_table_entries`
/// set as the firmware provided them. We trust the firmware here —
/// there is no realistic way for the unikernel to validate beyond the
/// header signature, which we don't bother checking.
unsafe fn find_dtb(system_table: *const SystemTable) -> *const c_void {
    let st = unsafe { &*system_table };
    let count = st.number_of_table_entries;
    let table = st.configuration_table;
    for i in 0..count {
        let entry: *const ConfigurationTable = unsafe { table.add(i) };
        let entry = unsafe { &*entry };
        if entry.vendor_guid == EFI_DTB_TABLE_GUID {
            return entry.vendor_table;
        }
    }
    core::ptr::null()
}

/// Maximum length of a single `print` call's message, including the
/// trailing NUL. UEFI strings are UCS-2 (UTF-16), so a stack buffer of
/// `[u16; CON_OUT_BUF]` is twice this many bytes. 256 is plenty for
/// the banner + a hex address; if a future caller wants more they can
/// chunk into multiple `print` calls.
const CON_OUT_BUF: usize = 256;

/// Print a 7-bit ASCII string via UEFI's `con_out`. Converts each byte
/// to a UCS-2 code point (one-to-one for ASCII) and appends a NUL,
/// then calls `output_string`. Caller is responsible for any `\r\n`
/// the terminal expects — UEFI converts neither.
///
/// # Safety
/// `system_table` must be a live, well-formed system table pointer
/// (the same one efi_main was called with). `s` must be ASCII; non-ASCII
/// bytes get widened naively, which produces nonsense for the high
/// half but doesn't violate memory safety.
unsafe fn print(system_table: *const SystemTable, s: &str) {
    let st = unsafe { &*system_table };
    let con_out = st.con_out;
    if con_out.is_null() {
        return;
    }
    let mut buf = [0u16; CON_OUT_BUF];
    let mut i = 0;
    for byte in s.bytes() {
        if i + 1 >= CON_OUT_BUF {
            break; // Reserve last slot for NUL.
        }
        buf[i] = byte as u16;
        i += 1;
    }
    buf[i] = 0;
    let f = unsafe { (*con_out).output_string };
    let _ = unsafe { f(con_out, buf.as_ptr()) };
}

/// Print a non-negative integer as decimal via UEFI's `con_out`. Used
/// for short counts (region counts, attempt indices) where the
/// 16-digit zero-padded hex output of `print_hex64` is more noise
/// than signal.
///
/// # Safety
/// Same preconditions as `print`.
unsafe fn print_dec(system_table: *const SystemTable, val: u64) {
    if val == 0 {
        unsafe { print(system_table, "0") };
        return;
    }
    let mut buf = [0u8; 20];
    let mut pos = 0usize;
    let mut v = val;
    while v > 0 {
        buf[pos] = b'0' + (v % 10) as u8;
        v /= 10;
        pos += 1;
    }
    let mut out = [0u8; 20];
    for i in 0..pos {
        out[i] = buf[pos - 1 - i];
    }
    // SAFETY: out is all ASCII '0'..'9'.
    let s = unsafe { core::str::from_utf8_unchecked(&out[..pos]) };
    unsafe { print(system_table, s) };
}

/// Print a 64-bit value as `0x` + 16 hex digits (uppercase, zero-padded)
/// via UEFI's `con_out`. Mirrors `uart::put_hex` shape. Splits the
/// output into one call per digit which is wasteful — UEFI would
/// happily take a 19-character buffer — but keeps this auxiliary tool
/// simple and dependency-free.
///
/// # Safety
/// Same preconditions as `print`.
unsafe fn print_hex64(system_table: *const SystemTable, val: u64) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = [0u8; 18];
    buf[0] = b'0';
    buf[1] = b'x';
    for i in 0..16 {
        let nibble = ((val >> ((15 - i) * 4)) & 0xF) as usize;
        buf[2 + i] = HEX[nibble];
    }
    // SAFETY: buf is all ASCII bytes (`0`, `x`, `0-9A-F`).
    let s = unsafe { core::str::from_utf8_unchecked(&buf) };
    unsafe { print(system_table, s) };
}

/// Static buffer for the UEFI memory map. UEFI hands you a copy of
/// the in-memory map of every physical region; for Jetson Orin that's
/// typically a few hundred descriptors of 48 bytes each, so 32 KiB is
/// comfortably enough headroom. The buffer must be at least 8-byte
/// aligned because `MemoryDescriptor` contains `u64` fields — wrapping
/// it in `repr(align(8))` guarantees that even though the underlying
/// element type is `u8`. If the firmware reports a larger map
/// `GetMemoryMap` fails with `BUFFER_TOO_SMALL` and we surface the
/// status code on serial.
const MEMORY_MAP_BUF_SIZE: usize = 32 * 1024;
#[repr(C, align(8))]
struct MemoryMapBuf([u8; MEMORY_MAP_BUF_SIZE]);
static mut MEMORY_MAP_BUF: MemoryMapBuf = MemoryMapBuf([0; MEMORY_MAP_BUF_SIZE]);

/// `EFI_INVALID_PARAMETER` — the canonical "memory map changed under
/// you, retry" signal from `ExitBootServices`. Other status codes
/// (`BUFFER_TOO_SMALL`, etc.) are reported by `GetMemoryMap` directly
/// and surface verbatim to the caller, so we don't enumerate them here.
const EFI_INVALID_PARAMETER: usize = 0x8000_0000_0000_0002;

/// `EFI_UNSUPPORTED`.
#[cfg(any(not(feature = "tegra234"), feature = "contained"))]
const EFI_UNSUPPORTED: usize = 0x8000_0000_0000_0003;

/// Leave UEFI: `GetMemoryMap` then `ExitBootServices`, retrying once if the
/// memory map changed between the two calls. On success the machine is
/// ours, and [`efi_memory_region`] describes memory as UEFI left it.
///
/// Prints nothing between the two calls: the map must not change there.
///
/// # Safety
/// `image_handle` and `system_table` must be the ones UEFI gave
/// `efi_main`. The console must already be independent of UEFI, because
/// `con_out` may not be used after the first attempt even if it fails.
unsafe fn exit_boot_services(image_handle: Handle, system_table: *const SystemTable) -> Status {
    let bs = unsafe { &*(*system_table).boot_services };
    unsafe { SYSTEM_TABLE = core::ptr::null() };

    let mut status = Status(EFI_INVALID_PARAMETER);
    for _ in 0..2 {
        let map = match unsafe { get_memory_map(system_table) } {
            Ok(map) => map,
            Err(e) => return e,
        };
        #[cfg(all(feature = "pcie-probe-test", target_os = "uefi"))]
        let map = MemoryMap {
            key: crate::pcie_test::map_key(map.key),
            ..map
        };
        status = unsafe { (bs.exit_boot_services)(image_handle, map.key) };
        if status.is_success() {
            // UEFI used interrupts for its own timer. Nothing here can
            // handle one yet.
            unsafe { core::arch::asm!("msr daifset, #3", options(nostack)) };
            unsafe { record_regions(&map) };
            #[cfg(all(
                any(
                    feature = "boot-screen",
                    feature = "orin-gpu",
                    feature = "memory-watch"
                ),
                target_os = "uefi"
            ))]
            unsafe {
                FINAL_MAP = Some(map)
            };
            return status;
        }
        if status.0 != EFI_INVALID_PARAMETER {
            break;
        }
    }
    status
}

/// The root `compatible` string of the machine this build is for.
#[cfg(feature = "tegra234")]
const MACHINE: &str = "nvidia,tegra234";
#[cfg(not(feature = "tegra234"))]
const MACHINE: &str = "linux,dummy-virt";

/// Whether the device tree describes [`MACHINE`].
///
/// # Safety
/// `dtb` must be null or the device tree UEFI published.
unsafe fn is_our_machine(dtb: *const c_void) -> bool {
    unsafe { dtb_blob(dtb) }
        .is_some_and(|blob| smallaios_kernel::fdt::root_is_compatible(blob, MACHINE))
}

/// What the device tree calls this machine.
///
/// # Safety
/// As for [`is_our_machine`].
#[cfg(all(feature = "boot-screen", target_os = "uefi"))]
unsafe fn model(dtb: *const c_void) -> Option<&'static str> {
    let fdt = smallaios_kernel::fdt::Fdt::new(unsafe { dtb_blob(dtb) }?)?;
    let name = fdt.root()?.property("model")?.split(|&b| b == 0).next()?;
    core::str::from_utf8(name).ok().filter(|n| !n.is_empty())
}

/// The device tree as bytes, if it looks like one.
///
/// # Safety
/// As for [`is_our_machine`], and nothing may write to it afterwards.
pub(crate) unsafe fn dtb_blob(dtb: *const c_void) -> Option<&'static [u8]> {
    /// Larger than any real device tree.
    const MAX_DTB: usize = 16 * 1024 * 1024;
    if dtb.is_null() {
        return None;
    }
    // The header gives the size, so read that much first.
    let header = unsafe { core::slice::from_raw_parts(dtb as *const u8, 8) };
    let magic = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let size = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if magic != smallaios_kernel::fdt::FDT_MAGIC || size > MAX_DTB {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(dtb as *const u8, size) })
}

/// UEFI image entry point. Called by the firmware after `LoadImage` +
/// `StartImage`. Spec signature: `EFI_STATUS efi_main(EFI_HANDLE,
/// EFI_SYSTEM_TABLE*)`.
///
/// Returns only on the failure paths (so UEFI can free the image and
/// re-prompt for a boot device); the success path tail-calls
/// `kernel_main` which never returns.
///
/// # Safety
/// Called exactly once by UEFI firmware with `image_handle` and
/// `system_table` set per UEFI 2.10 §4.1.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(
    image_handle: Handle,
    system_table: *const SystemTable,
) -> Status {
    // UEFI's console also writes on the screen, over the firmware's logo. So
    // take that away first, and say so on serial alone, where possible.
    // SAFETY: boot services are running.
    #[cfg(all(feature = "boot-screen", target_os = "uefi"))]
    unsafe {
        DTB_PTR = find_dtb(system_table);
        if serial_already_ours(is_our_machine(DTB_PTR)) {
            uart::puts("\n>> [scrn] Clearing the screen\n");
            uart::flush();
        }
        crate::boot_screen::blank(system_table);
    }
    unsafe {
        print(
            system_table,
            "\r\n========================================\r\n",
        );
        print(
            system_table,
            "  Hello, world from SmallAIOS on Tegra234\r\n",
        );
        print(system_table, "========================================\r\n");
    }

    // Locate the Devicetree blob.
    let dtb = unsafe { find_dtb(system_table) };
    unsafe {
        DTB_PTR = dtb;
        SYSTEM_TABLE = system_table;
        if dtb.is_null() {
            print(
                system_table,
                "[boot] DTB lookup via EFI_DTB_TABLE_GUID: not found\r\n",
            );
        } else {
            print(system_table, "[boot] DTB at ");
            print_hex64(system_table, dtb as u64);
            print(system_table, "\r\n");
        }
    }

    // Harvest UEFI's memory map. NVIDIA's UEFI on Tegra234 doesn't
    // expose `/memory@…` nodes in the DTB — only `/tegra-carveouts`
    // and `/bus@0`. The EFI memory map is the firmware-blessed source
    // of truth for usable RAM. The kernel reads
    // [`efi_memory_region_count`] / [`efi_memory_region`] to enumerate.
    unsafe {
        let h = harvest_efi_memory_map(system_table);
        if !h.is_success() {
            print(system_table, "[boot] GetMemoryMap failed, status=");
            print_hex64(system_table, h.0 as u64);
            print(system_table, "\r\n");
        } else {
            print(system_table, "[boot] EFI memory map: ");
            print_dec(system_table, EFI_REGION_COUNT as u64);
            print(system_table, " conventional region(s)\r\n");
        }
    }

    crate::el2::BOOT_ENTRY_EL.store(crate::interrupts::current_el(), Ordering::Relaxed);

    // Leaving UEFI takes `con_out` away, so only do it with a console of
    // our own. The device tree check comes first: on any other machine the
    // console's address is something else.
    let ours = unsafe { is_our_machine(dtb) };
    #[cfg(not(feature = "tegra234"))]
    if !ours {
        // This build's console driver writes to QEMU's UART directly, so
        // it cannot even print here.
        unsafe { print(system_table, "TEST BUILD - QEMU ONLY: wrong machine\r\n") };
        return Status(EFI_UNSUPPORTED);
    }
    #[cfg(all(feature = "contained", target_os = "uefi"))]
    if !crate::contained::may_leave_uefi() {
        unsafe {
            print(
                system_table,
                "[boot] CONTAINED BUILD, but nothing is above it (EL2): back to UEFI\r\n",
            )
        };
        return Status(EFI_UNSUPPORTED);
    }
    if unsafe { take_console(ours) } {
        // `con_out` also drives the HDMI console, which gets nothing after
        // this. Say so, or the screen looks like a hang.
        unsafe {
            print(
                system_table,
                "[boot] Console continues on serial only (115200 8N1)\r\n",
            );
        }
        // SAFETY: boot services are running and the console is our own.
        #[cfg(all(feature = "boot-screen", target_os = "uefi"))]
        unsafe {
            crate::boot_screen::picture(system_table, model(dtb))
        };
        // SAFETY: as above.
        #[cfg(all(feature = "model-files", target_os = "uefi"))]
        unsafe {
            crate::model::load(image_handle, system_table)
        };
        // SAFETY: as above.
        #[cfg(all(feature = "orin-gpu", target_os = "uefi"))]
        unsafe {
            crate::gpu::read_limit(image_handle, system_table)
        };
        // SAFETY: as above.
        #[cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]
        unsafe {
            crate::rates::read_stage(image_handle, system_table)
        };
        // SAFETY: as above.
        #[cfg(feature = "thermal-probe")]
        unsafe {
            crate::thermal_probe::before_exit(system_table, dtb)
        };
        // SAFETY: as above.
        #[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
        unsafe {
            crate::pcie_probe::before_exit(system_table, dtb)
        };
        // SAFETY: as above.
        #[cfg(all(feature = "memory-watch", target_os = "uefi"))]
        unsafe {
            crate::memory_watch::before_exit(system_table)
        };
        // Last, so that nothing in UEFI sees the entry except its exit.
        // SAFETY: as above.
        #[cfg(all(feature = "pcie-keep", target_os = "uefi"))]
        unsafe {
            crate::pcie_keep::install(system_table)
        };
        uart::puts("[boot] Calling ExitBootServices\n");
        let status = unsafe { exit_boot_services(image_handle, system_table) };
        if !status.is_success() {
            // Boot services may be half shut down: not safe to go on, and
            // not safe to return to the firmware.
            uart::puts("[boot] FATAL: could not leave UEFI, status=0x");
            uart::put_hex(status.0 as u64);
            uart::puts("\n");
            // UEFI may already have stopped the fan.
            #[cfg(target_os = "uefi")]
            {
                // SAFETY: `dtb` is what UEFI published.
                unsafe { crate::cooling::take_charge(dtb) };
                crate::cooling::end_fatal();
            }
            #[cfg(not(target_os = "uefi"))]
            crate::halt_loop();
        }
        BOOT_SERVICES_EXITED.store(true, Ordering::Relaxed);
        // First of all, so that a stop after this is not blamed on UEFI.
        #[cfg(all(feature = "memory-watch", target_os = "uefi"))]
        crate::memory_watch::next("UEFI is gone, next: the probe's pattern");
        // SAFETY: `dtb` is what UEFI published.
        #[cfg(target_os = "uefi")]
        unsafe {
            crate::cooling::take_charge(dtb)
        };
        #[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
        crate::pcie_probe::lay_pattern();
        #[cfg(all(feature = "memory-watch", target_os = "uefi"))]
        crate::memory_watch::start();
        uart::puts("[boot] UEFI boot services exited: ");
        uart::put_dec(efi_memory_region_count() as u64);
        uart::puts(" conventional region(s)\n");

        // SAFETY: boot services are gone and the machine is the right one.
        #[cfg(target_os = "uefi")]
        unsafe {
            crate::uefi_el1::enter(dtb as u64, heap_region().map(|heap| heap.base));
        }
    }

    crate::kernel_main(dtb as u64);
}

/// Whether [`uart`] can print without UEFI's console, before the kernel
/// moves to it for good in [`take_console`]. Says nothing.
///
/// # Safety
/// `ours` must be the result of [`is_our_machine`].
#[cfg(all(feature = "boot-screen", target_os = "uefi"))]
unsafe fn serial_already_ours(ours: bool) -> bool {
    #[cfg(feature = "tegra234")]
    return ours && unsafe { crate::tegra234_uart::enable_mailbox() }.is_ok();
    #[cfg(not(feature = "tegra234"))]
    {
        if ours {
            uart::init();
        }
        ours
    }
}

/// Move the console off UEFI. Returns whether it is independent now.
///
/// # Safety
/// `ours` must be the result of [`is_our_machine`].
#[cfg(feature = "tegra234")]
unsafe fn take_console(ours: bool) -> bool {
    if !ours {
        uart::puts("[uart] Not a Tegra234: staying on the UEFI console\n");
        return false;
    }
    if let Err(e) = unsafe { crate::tegra234_uart::enable_mailbox() } {
        uart::puts("[uart] TCU mailbox unusable: ");
        uart::puts(e.name());
        uart::puts(" par=0x");
        uart::put_hex(e.par());
        uart::puts("; staying on the UEFI console\n");
        return false;
    }
    uart::puts("[uart] TCU mailbox @ 0x");
    uart::put_hex(crate::platform::UART_BASE as u64);
    uart::puts(": console no longer uses UEFI\n");
    true
}

/// As above, for QEMU: the UART is ours for the taking.
#[cfg(not(feature = "tegra234"))]
unsafe fn take_console(ours: bool) -> bool {
    if ours {
        uart::init();
        uart::puts("[boot] TEST BUILD - QEMU ONLY\n");
    }
    // A console that needs UEFI, as on a Jetson with a different firmware.
    #[cfg(all(feature = "cooling-test", target_os = "uefi"))]
    if crate::cooling_test::has("stay-in-uefi") {
        return false;
    }
    ours
}

/// Where the heap goes: the largest region UEFI left free. Neither a model
/// nor the kernel nor the display is in any of them.
pub fn heap_region() -> Option<EfiMemRegion> {
    (0..efi_memory_region_count())
        .filter_map(efi_memory_region)
        .max_by_key(|region| region.size)
}

/// Free memory in one region that must be left for the heap, whatever else is
/// read or set aside before leaving UEFI.
#[cfg(all(any(feature = "model-files", feature = "orin-gpu"), target_os = "uefi"))]
pub(crate) const HEAP_AT_LEAST: u64 = 256 * 1024 * 1024;

/// How much memory the heap could have if the kernel left UEFI now.
///
/// # Safety
/// As for [`get_memory_map`].
#[cfg(all(any(feature = "model-files", feature = "orin-gpu"), target_os = "uefi"))]
pub(crate) unsafe fn heap_after_exit(system_table: *const SystemTable) -> u64 {
    if !unsafe { harvest_efi_memory_map(system_table) }.is_success() {
        return 0;
    }
    heap_region().map_or(0, |heap| heap.size)
}

static BOOT_SERVICES_EXITED: AtomicBool = AtomicBool::new(false);

/// Whether the kernel has left UEFI. `false` means it is running as a UEFI
/// application, printing through the firmware.
pub fn boot_services_exited() -> bool {
    BOOT_SERVICES_EXITED.load(Ordering::Relaxed)
}

/// What `GetMemoryMap` returned. The descriptors are in `MEMORY_MAP_BUF`.
#[derive(Clone, Copy)]
struct MemoryMap {
    size: usize,
    key: usize,
    desc_size: usize,
}

/// The map UEFI left behind. Nothing writes to its buffer after this is set.
#[cfg(all(
    any(
        feature = "boot-screen",
        feature = "orin-gpu",
        feature = "memory-watch"
    ),
    target_os = "uefi"
))]
static mut FINAL_MAP: Option<MemoryMap> = None;

/// All of the memory map as UEFI left it: type, first address and number of
/// pages. Empty while UEFI is running.
#[cfg(all(
    any(
        feature = "boot-screen",
        feature = "orin-gpu",
        feature = "memory-watch"
    ),
    target_os = "uefi"
))]
pub fn final_memory_map() -> impl Iterator<Item = (u32, u64, u64)> {
    // SAFETY: set once, before anything calls this.
    let (count, step) = match unsafe { FINAL_MAP } {
        Some(map) => (map.size / map.desc_size, map.desc_size),
        None => (0, 0),
    };
    let buffer = (&raw const MEMORY_MAP_BUF) as *const u8;
    (0..count).map(move |i| {
        // SAFETY: as in `record_regions`; the buffer does not change now.
        let entry = unsafe { &*(buffer.add(i * step) as *const MemoryDescriptor) };
        (entry.typ, entry.physical_start, entry.number_of_pages)
    })
}

/// Fetch UEFI's memory map into `MEMORY_MAP_BUF`.
///
/// # Safety
/// Boot services must be running, and nothing else may be using
/// `MEMORY_MAP_BUF`.
unsafe fn get_memory_map(system_table: *const SystemTable) -> Result<MemoryMap, Status> {
    let bs = unsafe { &*(*system_table).boot_services };
    let mut map = MemoryMap {
        size: MEMORY_MAP_BUF_SIZE,
        key: 0,
        desc_size: 0,
    };
    let mut desc_version: u32 = 0;
    let status = unsafe {
        (bs.get_memory_map)(
            &mut map.size,
            (&raw mut MEMORY_MAP_BUF) as *mut MemoryDescriptor,
            &mut map.key,
            &mut map.desc_size,
            &mut desc_version,
        )
    };
    if !status.is_success() {
        return Err(status);
    }
    if map.desc_size < core::mem::size_of::<MemoryDescriptor>() {
        return Err(Status(EFI_INVALID_PARAMETER));
    }
    Ok(map)
}

/// Record the `EfiConventionalMemory` regions of `map` in [`EFI_REGIONS`].
/// On Tegra234 this is the only description of usable RAM: this firmware's
/// DTB has no `/memory@…` nodes.
///
/// # Safety
/// `map` must describe the current contents of `MEMORY_MAP_BUF`.
/// Single-threaded boot code only.
unsafe fn record_regions(map: &MemoryMap) {
    let mut written: usize = 0;
    let buf = (&raw const MEMORY_MAP_BUF) as *const u8;
    for i in 0..map.size / map.desc_size {
        // Step by `desc_size`: UEFI's descriptors may be larger than ours.
        let desc = unsafe { &*(buf.add(i * map.desc_size) as *const MemoryDescriptor) };
        if desc.typ == EFI_CONVENTIONAL_MEMORY
            && desc.number_of_pages > 0
            && written < EFI_MAX_REGIONS
        {
            unsafe {
                EFI_REGIONS[written] = EfiMemRegion {
                    base: desc.physical_start,
                    size: desc.number_of_pages * 4096,
                };
            }
            written += 1;
        }
    }
    unsafe { EFI_REGION_COUNT = written };
}

/// Fetch the memory map and record its usable regions.
///
/// # Safety
/// As for [`get_memory_map`].
unsafe fn harvest_efi_memory_map(system_table: *const SystemTable) -> Status {
    match unsafe { get_memory_map(system_table) } {
        Ok(map) => {
            unsafe { record_regions(&map) };
            Status::SUCCESS
        }
        Err(e) => e,
    }
}

/// Iterator-style access to the harvested EFI memory regions. Returns
/// the number of regions populated; pass an index < count to
/// [`efi_memory_region`] to read each entry. Callable from anywhere
/// in the lib once `efi_main` has run.
pub fn efi_memory_region_count() -> usize {
    unsafe { EFI_REGION_COUNT }
}

/// Read one harvested EFI memory region. Returns `None` if `index >=
/// efi_memory_region_count()`.
pub fn efi_memory_region(index: usize) -> Option<EfiMemRegion> {
    unsafe {
        if index < EFI_REGION_COUNT {
            Some(EFI_REGIONS[index])
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile-test only: confirms the function pointer for `find_dtb`
    /// has the expected ABI and that the GUID comparison links cleanly.
    /// No runtime side effect — UEFI types can't be constructed in a
    /// host test environment without violating safety preconditions.
    #[test]
    fn find_dtb_signature_compiles() {
        let _: unsafe fn(*const SystemTable) -> *const c_void = find_dtb;
    }
}
