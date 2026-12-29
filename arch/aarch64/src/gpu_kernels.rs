// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Our own compiled GPU kernels, for the steps from 8 on (OpenSpec
//! `orin-ga10b-compute-v1`), read from `\\gpu` while UEFI still runs: the image
//! and its manifest, which `just gpu-kernels` makes.
//!
//! If one of them is missing, damaged, or has other kernels than the step needs,
//! the step limit falls to 7. Nobody has seen the GPU by then.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use core::fmt;

use smallaios_arch_nvidia::tegra234::image::{Image, MOST_BYTES, MOST_MANIFEST};
use smallaios_arch_nvidia::tegra234::steps::CONTEXT_STEP;
use smallaios_arch_nvidia::tegra234::vector::check_kernels;
use smallaios_kernel::model_files::Sha256;

use crate::boot_uefi::{heap_after_exit, HEAP_AT_LEAST};
use crate::gpu::{say, say_next};
use crate::uart;
use crate::uefi::{BootServices, Handle, SystemTable};
use crate::uefi_files::{FileError, Opened, Pages};

/// The GPU of the Orin runs no code for another version.
const IMAGE: &str = "kernels-sm_87.cubin";
const MANIFEST: &str = "kernels-sm_87.manifest";

static mut KERNELS: Option<Image<'static>> = None;

/// The kernels, if all is well with them.
pub fn kernels() -> Option<Image<'static>> {
    // SAFETY: written only by `before_exit`, before anything calls this.
    unsafe { KERNELS }
}

/// Read the kernels if the steps up to `limit` need them. Returns the limit that
/// holds.
///
/// # Safety
/// Call once. Boot services must be running, and `image` and `system_table` be
/// UEFI's.
pub unsafe fn before_exit(image: Handle, system_table: *const SystemTable, limit: u32) -> u32 {
    if limit <= CONTEXT_STEP {
        return limit;
    }
    say_next(format_args!(
        "Reading our kernels, \\gpu\\{IMAGE} and \\gpu\\{MANIFEST}"
    ));
    uart::flush();
    // SAFETY: as the caller promises.
    if unsafe { load(image, system_table) } {
        return limit;
    }
    say(format_args!(
        "NOTE: without our kernels nothing beyond step {CONTEXT_STEP} is done: step limit \
         {CONTEXT_STEP} instead of {limit}"
    ));
    CONTEXT_STEP
}

/// False after a line that says what is wrong. Then nothing is kept.
///
/// # Safety
/// As for [`before_exit`].
#[inline(never)]
unsafe fn load(image: Handle, system_table: *const SystemTable) -> bool {
    // SAFETY: as the caller promises.
    let services = unsafe { &*(*system_table).boot_services };
    // SAFETY: as above.
    let (Some((image_pages, image)), Some((manifest_pages, manifest))) = (unsafe {
        (
            read(services, image, IMAGE, MOST_BYTES),
            read(services, image, MANIFEST, MOST_MANIFEST),
        )
    }) else {
        return false;
    };
    let refused = |why: fmt::Arguments<'_>| {
        say(format_args!("our kernels: {why}"));
        false
    };
    let sha256 = |bytes: &[u8]| {
        let mut hash = Sha256::new();
        hash.update(bytes);
        hash.finalize()
    };
    let checked = match Image::check(image, manifest, sha256) {
        Ok(checked) => checked,
        Err(why) => return refused(format_args!("{why}")),
    };
    if let Err(why) = check_kernels(&checked) {
        return refused(format_args!("{why}"));
    }
    // SAFETY: as above.
    if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
        return refused(format_args!("they leave too little memory for the heap"));
    }
    image_pages.keep();
    manifest_pages.keep();
    say(format_args!(
        "Our kernels: {} bytes at {:#x}, {} in it, checksum and shape right",
        image.len(),
        image.as_ptr() as u64,
        checked.kernels().count()
    ));
    // SAFETY: nothing reads them yet.
    unsafe { KERNELS = Some(checked) };
    true
}

/// One of the two files in full. None after a line that says why.
///
/// The content must not be used after the pages were given back.
///
/// # Safety
/// As for [`before_exit`].
unsafe fn read<'a>(
    services: &'a BootServices,
    image: Handle,
    name: &str,
    most: usize,
) -> Option<(Pages<'a>, &'static [u8])> {
    // SAFETY: as the caller promises.
    let read = || unsafe {
        let opening = |status| FileError::Call("opening", status);
        let directory = Opened::root(services, image)?
            .open("gpu")
            .map_err(opening)?;
        let file = directory.open(name).map_err(opening)?;
        let size = file.size()?;
        if size > most as u64 {
            return Err(FileError::TooLarge(size));
        }
        let length = size as usize;
        let mut pages = Pages::new(services, size)?;
        let buffer = pages.bytes(length);
        let mut done = 0;
        while done < length {
            match file.read(&mut buffer[done..])? {
                0 => return Err(FileError::EndsEarly),
                more => done += more,
            }
        }
        // SAFETY: the pages are kept, or nothing looks at this any more.
        let content = core::slice::from_raw_parts(pages.place().0 as *const u8, length);
        Ok((pages, content))
    };
    read()
        .map_err(|why| {
            uart::puts("[gpu]  \\gpu\\");
            uart::puts(name);
            uart::puts(": ");
            why.print();
            uart::puts("\n");
        })
        .ok()
}
