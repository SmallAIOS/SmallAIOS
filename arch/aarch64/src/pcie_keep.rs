// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Keep the network chip's PCIe port on while leaving UEFI (OpenSpec
//! `orin-ethernet-rtl8168-v1`, design D2, way B). Only in `pcie-keep` builds,
//! for a board with someone beside it.
//!
//! NVIDIA's UEFI switches its PCIe ports off when it ends, unless its table
//! of tables has an ACPI entry. So this installs one that describes nothing.
//! It is in memory only: a power cycle undoes it. It changes more than the
//! port. USB, the other ports and whatever else UEFI started stay on, too.
//!
//! Nothing here writes to a device register, and the one service called is
//! `InstallConfigurationTable`, besides the one that gives the memory. After
//! it the kernel never goes back to UEFI: if UEFI cannot be left, the boot
//! ends. So UEFI's own code that looks for the entry and stores settings,
//! which runs before a system is started, never sees it.

#![cfg(all(feature = "pcie-keep", target_os = "uefi"))]

use core::ffi::c_void;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use smallaios_kernel::tegra234::empty_acpi::{build, is_intact, BYTES};

use crate::pcie_firmware::{acpi_entries, ACPI_20};
use crate::pcie_probe::show;
use crate::uart;
use crate::uefi::{Status, SystemTable, ACPI_RECLAIM_MEMORY, ALLOCATE_ANY_PAGES};

/// Where our tables are. 0 if none is installed.
static OURS: AtomicU64 = AtomicU64::new(0);

enum Failure {
    /// Somebody else's entry does the same. It is left alone.
    AlreadyThere,
    Call(&'static str, Status),
    BadAddress,
}

/// Install the entry. Whatever goes wrong, the boot goes on without it.
///
/// Call once, as the last thing before leaving UEFI: this may allocate
/// memory, so the memory map has to be read after it.
///
/// # Safety
/// Boot services must be running, and the console must be our own.
#[inline(never)]
pub unsafe fn install(system_table: *const SystemTable) {
    uart::puts(">> [keep] installing an empty ACPI entry in UEFI's table, in memory only\n");
    uart::flush();
    let failure = match unsafe { try_install(system_table) } {
        Ok(address) => {
            OURS.store(address, Relaxed);
            show("[keep] INSTALLED, ACPI entry @", address);
            uart::puts(". UEFI should leave its ports on, and USB and others, too\n");
            return;
        }
        Err(failure) => failure,
    };
    uart::puts("[keep] NOT INSTALLED: ");
    match failure {
        Failure::AlreadyThere => uart::puts("there is an ACPI entry already, left as it is"),
        Failure::BadAddress => uart::puts("UEFI gave memory at an impossible address"),
        Failure::Call(what, status) => {
            uart::puts(what);
            show(" failed, status", status.0 as u64);
        }
    }
    uart::puts(". The boot goes on as an ordinary probe\n");
}

unsafe fn try_install(system_table: *const SystemTable) -> Result<u64, Failure> {
    #[cfg(feature = "pcie-probe-test")]
    unsafe {
        crate::pcie_test::before_install(system_table)
    };
    if unsafe { acpi_entries(system_table) }.0 != 0 {
        return Err(Failure::AlreadyThere);
    }
    let services = unsafe { &*(*system_table).boot_services };
    let mut address = 0;
    // SAFETY: boot services are running. The memory is never given back, and
    // its type keeps it out of the kernel's heap.
    let status = unsafe {
        (services.allocate_pages)(ALLOCATE_ANY_PAGES, ACPI_RECLAIM_MEMORY, 1, &mut address)
    };
    if !status.is_success() {
        return Err(Failure::Call("allocating a page", status));
    }
    let tables = build(address).ok_or(Failure::BadAddress)?;
    // SAFETY: the page is ours and holds more than this.
    unsafe { (address as *mut [u8; BYTES]).write(tables) };

    let kind: *const _ = &ACPI_20;
    #[cfg(feature = "pcie-probe-test")]
    let kind = crate::pcie_test::kind_of_table(kind);
    // SAFETY: boot services are running, and the tables stay.
    let status = unsafe { (services.install_configuration_table)(kind, address as *const c_void) };
    if status.is_success() {
        Ok(address)
    } else {
        Err(Failure::Call("installing the entry", status))
    }
}

/// Say what became of it. `count` and `first` are what UEFI's table lists
/// now.
pub(crate) fn after_exit(count: u64, first: u64) {
    let ours = OURS.load(Relaxed);
    uart::puts(if ours == 0 {
        "[keep] THIS BOOT RAN WITHOUT OUR ACPI ENTRY\n"
    } else if count != 1 || first != ours {
        "[keep] our ACPI entry is NOT in the table any more\n"
    // SAFETY: our page, which is mapped and not free memory.
    } else if is_intact(ours, unsafe { &*(ours as *const [u8; BYTES]) }) {
        "[keep] THIS BOOT RAN WITH THE ACPI ENTRY: it was there at the handover, and it is valid\n"
    } else {
        "[keep] our ACPI entry is there, but its tables are DAMAGED\n"
    });
}
