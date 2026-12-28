// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the GPU's steps from 3 on need, while UEFI can still read files and
//! hand out memory (OpenSpec `orin-ga10b-compute-v1`, design decisions 7 and
//! 12): the firmware files from `\gpu\firmware`, checked against the list in
//! the kernel, and one region of memory with guard bands.
//!
//! Both or neither. If anything is missing or wrong, all memory goes back to
//! UEFI and the step limit falls to 2.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use smallaios_arch_nvidia::tegra234::firmware::{self, FIRST_STEP};
use smallaios_arch_nvidia::tegra234::region::{Region, ASK, SIZE};

use crate::boot_uefi::{heap_after_exit, HEAP_AT_LEAST};
use crate::gpu::{hardware, say, say_next};
use crate::uart;
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_files::{put, FileError, Files, Loaded, Opened, Pages};

const TAG: &str = "[gpu]  ";

static mut FIRMWARE: Files = Files::NONE;
static mut REGION: Option<Region> = None;

/// The content of a firmware file that the permitted steps need.
pub fn firmware(name: &str) -> Option<&'static [u8]> {
    let files = &raw const FIRMWARE;
    // SAFETY: written only by `before_exit`, before anything calls this.
    let files = unsafe { &*files };
    let found = files.all().iter().find(|(known, _)| *known == name);
    found.map(|(_, content)| *content)
}

/// The memory for the GPU, once.
pub fn take_region() -> Option<Region> {
    let region = &raw mut REGION;
    // SAFETY: one core, and only `before_exit` writes it, long before.
    unsafe { (*region).take() }
}

enum Failure {
    List(&'static str),
    /// Of a file, or of the directory if there is no name.
    File(&'static str, FileError),
    NoRoom(FileError),
    BadRoom(&'static str),
    NoHeap,
}

impl Failure {
    fn print(&self) {
        match self {
            Self::List(why) => put(&[&"the firmware list in this image: ", why]),
            Self::File("", why) => {
                uart::puts("\\gpu\\firmware: ");
                why.print();
            }
            Self::File(name, why) => {
                put(&[&"firmware ", name, &": "]);
                why.print();
            }
            Self::NoRoom(why) => {
                uart::puts("memory for the GPU: ");
                why.print();
            }
            Self::BadRoom(why) => put(&[&"memory for the GPU: ", why]),
            Self::NoHeap => put(&[
                &"memory for the GPU: it leaves less than ",
                &(HEAP_AT_LEAST >> 20),
                &" MiB for the heap",
            ]),
        }
    }
}

/// Get ready for the steps up to `limit`. Returns the limit that holds, and
/// for one below 3 does nothing.
///
/// # Safety
/// Call once. Boot services must be running, `image` and `system_table` be
/// UEFI's, and the console must no longer use UEFI.
pub unsafe fn before_exit(image: Handle, system_table: *const SystemTable, limit: u32) -> u32 {
    if limit < FIRST_STEP {
        return limit;
    }
    // SAFETY: as the caller promises.
    let Err(why) = (unsafe { prepare(image, system_table, limit) }) else {
        return limit;
    };
    uart::puts(TAG);
    why.print();
    let lower = FIRST_STEP - 1;
    put(&[
        &": step limit ",
        &u64::from(lower),
        &" instead of ",
        &u64::from(limit),
        &"\n",
    ]);
    lower
}

/// # Safety
/// As for [`before_exit`].
unsafe fn prepare(
    image: Handle,
    system_table: *const SystemTable,
    limit: u32,
) -> Result<(), Failure> {
    // SAFETY: as the caller promises.
    let services = unsafe { &*(*system_table).boot_services };
    // Each is given back when dropped, so both if either fails.
    // SAFETY: as above.
    let files = unsafe { read(services, image, limit)? };
    let pages = unsafe { reserve(services, system_table)? };

    let (start, length) = pages.place();
    // SAFETY: from UEFI, so mapped at its own address and ours alone; kept
    // below. The heap takes only what UEFI's last map says is free.
    let region = unsafe { Region::new(start, length) }.map_err(Failure::BadRoom)?;
    pages.keep();
    let (first, end) = region.span();
    say(format_args!(
        "Memory for the GPU: {} MiB at {:#x}, with guards {first:#x} to {end:#x}",
        SIZE >> 20,
        region.base()
    ));
    // SAFETY: nothing reads them yet.
    unsafe {
        FIRMWARE = files.keep();
        REGION = Some(region);
    }
    Ok(())
}

/// # Safety
/// As for [`before_exit`].
unsafe fn read(services: &BootServices, image: Handle, limit: u32) -> Result<Loaded<'_>, Failure> {
    let needed = firmware::needed(hardware::FIRMWARE_LIST, limit).map_err(Failure::List)?;
    say_next(format_args!(
        "Reading the firmware for steps up to {limit} from \\gpu\\firmware"
    ));
    uart::flush();
    let failed = |what| move |status: Status| Failure::File("", FileError::Call(what, status));
    let mut current = "";
    // SAFETY: as the caller promises.
    let loaded = unsafe {
        let directory = Opened::root(services, image)
            .map_err(|(what, status)| failed(what)(status))?
            .open("gpu")
            .and_then(|gpu| gpu.open("firmware"))
            .map_err(failed("opening"))?;
        let wanted = needed.map(|file| (file.entry, Some(file.size)));
        Loaded::read(services, &directory, wanted, TAG, &mut current)
    };
    loaded.map_err(|why| Failure::File(current, why))
}

/// # Safety
/// As for [`before_exit`].
unsafe fn reserve(
    services: &BootServices,
    system_table: *const SystemTable,
) -> Result<Pages<'_>, Failure> {
    // SAFETY: as the caller promises.
    let pages = unsafe { Pages::below(services, ASK, hardware::region_below()) }
        .map_err(Failure::NoRoom)?;
    let (start, length) = pages.place();
    // UEFI's word is not enough.
    Region::check(start, length).map_err(Failure::BadRoom)?;
    // SAFETY: as above.
    if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
        return Err(Failure::NoHeap);
    }
    Ok(pages)
}
