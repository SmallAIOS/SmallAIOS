// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Our own compiled GPU kernels, for the steps from 8 on (OpenSpec
//! `orin-ga10b-compute-v1`), read from `\\gpu` while UEFI still runs: the image
//! and its manifest, which `just gpu-kernels` makes.
//!
//! If one of them is missing, damaged, or has other kernels than step 8 needs,
//! the step limit falls to 7. Step 9 needs one kernel more, and `\gpu\matrix.txt`
//! must not say anything but a case that we know: otherwise the limit falls to 8.
//! Case 3 also needs 675 MiB of high memory for its weights, and without them it
//! falls to 8, too. Step 10 goes with case 1, and needs the same memory for the
//! weights of a model, and an image that has a language model: otherwise the limit
//! falls to 9. Nobody has seen the GPU by then.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use core::fmt;

use smallaios_arch_nvidia::tegra234::image::{Image, MOST_BYTES, MOST_MANIFEST};
use smallaios_arch_nvidia::tegra234::matrix::{check_kernel, parse_matrix, Case, MAX_MATRIX_FILE};
use smallaios_arch_nvidia::tegra234::region::Window;
use smallaios_arch_nvidia::tegra234::steps::{ANSWER_STEP, CONTEXT_STEP, KERNEL_STEP};
use smallaios_arch_nvidia::tegra234::vector::check_kernels;
use smallaios_kernel::model_files::Sha256;

use crate::boot_uefi::{heap_after_exit, HEAP_AT_LEAST};
use crate::gpu::{hardware, read_small, say, say_next};
use crate::uart;
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_files::{FileError, Opened, Pages};

/// The GPU of the Orin runs no code for another version.
const IMAGE: &str = "kernels-sm_87.cubin";
const MANIFEST: &str = "kernels-sm_87.manifest";

static mut KERNELS: Option<Image<'static>> = None;

/// Case 1 without a file.
static mut CASE: Case = Case::Products;
static mut WINDOW: Option<Window> = None;

/// What step 9 has to do.
pub fn matrix_case() -> Case {
    // SAFETY: written only by `before_exit`, before anything calls this.
    unsafe { CASE }
}

/// The memory for the weights of case 3 or of step 10, once. None in every other
/// case.
pub fn take_window() -> Option<Window> {
    let window = &raw mut WINDOW;
    // SAFETY: one core, and only `before_exit` writes it, long before.
    unsafe { (*window).take() }
}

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
        // SAFETY: as above.
        if limit > KERNEL_STEP && !unsafe { is_step_9_ready(image, system_table) } {
            say(format_args!(
                "NOTE: step 9 is left out: step limit {KERNEL_STEP} instead of {limit}"
            ));
            return KERNEL_STEP;
        }
        // SAFETY: as above.
        if limit >= ANSWER_STEP && !unsafe { is_step_10_ready(system_table) } {
            let most = ANSWER_STEP - 1;
            say(format_args!(
                "NOTE: step 10 is left out: step limit {most} instead of {limit}"
            ));
            return most;
        }
        return limit;
    }
    say(format_args!(
        "NOTE: without our kernels nothing beyond step {CONTEXT_STEP} is done: step limit \
         {CONTEXT_STEP} instead of {limit}"
    ));
    CONTEXT_STEP
}

/// Whether the kernels that were read have the one for matrix products, and the
/// file for step 9 asks for what we can do. False after a line that says why.
///
/// # Safety
/// As for [`before_exit`].
#[inline(never)]
unsafe fn is_step_9_ready(image: Handle, system_table: *const SystemTable) -> bool {
    let checked = kernels().ok_or("they are not there");
    if let Err(why) = checked.and_then(|image| check_kernel(&image)) {
        say(format_args!("our kernels, for step 9: {why}"));
        return false;
    }
    let mut buffer = [0; MAX_MATRIX_FILE + 1];
    // SAFETY: as the caller promises.
    let read = unsafe {
        let services = &*(*system_table).boot_services;
        read_small(services, image, "matrix.txt", &mut buffer)
    };
    let content = match read {
        Ok(length) => Some(&buffer[..length]),
        Err((_, Status::NOT_FOUND)) => None,
        Err((what, status)) => {
            say(format_args!(
                "\\gpu\\matrix.txt: {what} failed, status={:#x}",
                status.0
            ));
            return false;
        }
    };
    let case = match parse_matrix(content) {
        Ok(case) => case,
        Err(why) => {
            say(format_args!("\\gpu\\matrix.txt: {why}"));
            return false;
        }
    };
    say(format_args!(
        "Step 9 will be: {}",
        match case {
            Case::Products => "case 1, matrix products of made-up numbers",
            Case::Minute => "case 2, the same and then a minute of Granite's launches",
            Case::Window => "case 3, matrix products with weights in high memory",
        }
    ));
    // SAFETY: nothing reads it yet.
    unsafe { CASE = case };
    // SAFETY: as the caller promises.
    case != Case::Window || unsafe { get_window(system_table) }
}

/// Whether step 10 can have its memory. The model answers on the CPU later, and
/// if it does not, the steps end with 9. False after a line that says why.
///
/// # Safety
/// As for [`before_exit`].
#[inline(never)]
unsafe fn is_step_10_ready(system_table: *const SystemTable) -> bool {
    if !cfg!(feature = "llm") {
        say(format_args!("this kernel has no language model"));
        return false;
    }
    if matrix_case() != Case::Products {
        say(format_args!(
            "\\gpu\\matrix.txt: step 10 goes only with case 1 of step 9"
        ));
        return false;
    }
    // SAFETY: as the caller promises.
    unsafe { get_window(system_table) }
}

/// Memory for the weights of case 3 or of a model. UEFI gives the highest that is free, on our
/// board above 0x280000000. False after a line that says what is wrong. Then
/// nothing is kept.
///
/// # Safety
/// As for [`before_exit`].
#[inline(never)]
unsafe fn get_window(system_table: *const SystemTable) -> bool {
    // SAFETY: as the caller promises.
    let services = unsafe { &*(*system_table).boot_services };
    let refused = |why: &str| {
        say(format_args!("high memory for the weights: {why}"));
        false
    };
    // SAFETY: as above.
    let pages = match unsafe { Pages::new(services, hardware::WINDOW_ASK) } {
        Ok(pages) => pages,
        Err(why) => {
            uart::puts("[gpu]  high memory for the weights: ");
            why.print();
            uart::puts("\n");
            return false;
        }
    };
    let (start, length) = pages.place();
    if let Err(why) = Window::check(start, length) {
        return refused(why);
    }
    // SAFETY: as above.
    if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
        return refused("it leaves too little memory for the heap");
    }
    // SAFETY: from UEFI, so mapped at its own address and ours alone; kept below.
    // The heap takes only what UEFI's last map says is free.
    let window = match unsafe { Window::new(start, length) } {
        Ok(window) => window,
        Err(why) => return refused(why),
    };
    pages.keep();
    let (first, end) = window.span();
    say(format_args!(
        "Weights in high memory: {first:#x} to {end:#x}, guards included"
    ));
    // SAFETY: nothing reads it yet.
    unsafe { WINDOW = Some(window) };
    true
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
