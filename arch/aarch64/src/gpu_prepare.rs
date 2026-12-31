// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the GPU's steps from 3 on need, while UEFI can still read files and
//! hand out memory (OpenSpec `orin-ga10b-compute-v1`, design decisions 7 and
//! 12): the firmware files from `\gpu\firmware`, checked against the list in
//! the kernel, and one region of memory with guard bands.
//!
//! Both or neither. If anything is missing or wrong, all memory goes back to
//! UEFI and the step limit falls to 2.
//!
//! For step 6 also what the person at the board has chosen, from
//! `\gpu\copy.txt` and `\gpu\launch.txt`, and if that needs it a little high
//! memory. If anything is wrong there, the step limit falls to 5: another
//! choice than the one that was meant would waste a visit. `\gpu\probe.txt` asks
//! for the probe after step 6. If anything is wrong with that, there is none.
//!
//! Step 7 begins where the usual copy of step 6 has ended. With another case the
//! step limit falls to 6, and the probe is left out when step 7 follows. Step 8
//! needs our own kernels as well: `gpu_kernels.rs`.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use smallaios_arch_nvidia::tegra234::firmware::{self, FIRST_STEP};
use smallaios_arch_nvidia::tegra234::region::{High, Region, ASK, HIGH_ASK, SIZE};
use smallaios_arch_nvidia::tegra234::{
    highest_step, parse_choice, parse_probe, Case, Choice, COPY_STEP, MAX_CHOICE_FILE,
    MAX_PROBE_FILE,
};

use crate::boot_uefi::{heap_after_exit, HEAP_AT_LEAST};
use crate::gpu::{hardware, read_small, say, say_next};
use crate::gpu_kernels;
use crate::uart;
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_files::{put, CallError, FileError, Files, Loaded, Opened, Pages};

const TAG: &str = "[gpu]  ";

static mut FIRMWARE: Files = Files::NONE;
static mut REGION: Option<Region> = None;
static mut HIGH: Option<High> = None;
static mut CHOICE: Choice = Choice::USUAL;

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

/// The memory for case 3 of step 6, once. None in every other case.
pub fn take_high() -> Option<High> {
    let high = &raw mut HIGH;
    // SAFETY: as in `take_region`.
    unsafe { (*high).take() }
}

/// What step 6 has to do.
pub fn choice() -> Choice {
    // SAFETY: written only by `before_exit`, before anything calls this.
    unsafe { CHOICE }
}

enum Failure {
    List(&'static str),
    /// Of a file, or of the directory if there is no name.
    File(&'static str, FileError),
    NoRoom(FileError),
    BadRoom(&'static str),
    NoHeap,
    /// One of the two files for step 6.
    ChoiceFile(&'static str, CallError),
    Choice(&'static str),
    NoHigh(FileError),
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
            Self::ChoiceFile(name, (what, status)) => {
                put(&[&"\\gpu\\", name, &": "]);
                FileError::Call(what, *status).print();
            }
            Self::Choice(why) => put(&[&"\\gpu\\copy.txt or \\gpu\\launch.txt: ", why]),
            Self::NoHigh(why) => {
                uart::puts("high memory for the GPU: ");
                why.print();
            }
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
    let (why, lower) = unsafe {
        if let Err(why) = prepare(image, system_table, limit) {
            (why, FIRST_STEP - 1)
        } else if limit < COPY_STEP {
            return limit;
        } else {
            match choose(image, system_table, limit) {
                Ok(limit) => return gpu_kernels::before_exit(image, system_table, limit),
                Err(why) => (why, COPY_STEP - 1),
            }
        }
    };
    uart::puts(TAG);
    why.print();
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

/// Whether `\gpu\probe.txt` asks for the probe. It is no reason to do without
/// step 6.
///
/// # Safety
/// As for [`before_exit`].
unsafe fn is_probe_wanted(services: &BootServices, image: Handle) -> bool {
    let mut buffer = [0; MAX_PROBE_FILE + 1];
    // SAFETY: as the caller promises.
    let content = match unsafe { read_small(services, image, "probe.txt", &mut buffer) } {
        Ok(length) => Some(&buffer[..length]),
        Err((_, Status::NOT_FOUND)) => None,
        Err((what, status)) => {
            say(format_args!(
                "NOTE: \\gpu\\probe.txt: {what} failed, status={:#x}: no probe",
                status.0
            ));
            return false;
        }
    };
    parse_probe(content).unwrap_or_else(|why| {
        say(format_args!("NOTE: \\gpu\\probe.txt: {why}: no probe"));
        false
    })
}

/// What the files for step 6 say, and the memory for it. Returns the limit that
/// this choice permits.
///
/// # Safety
/// As for [`before_exit`].
unsafe fn choose(
    image: Handle,
    system_table: *const SystemTable,
    limit: u32,
) -> Result<u32, Failure> {
    // SAFETY: as the caller promises.
    let services = unsafe { &*(*system_table).boot_services };
    let mut contents = [[0; MAX_CHOICE_FILE + 1]; 2];
    let mut lengths = [None; 2];
    for ((name, buffer), length) in ["copy.txt", "launch.txt"]
        .into_iter()
        .zip(&mut contents)
        .zip(&mut lengths)
    {
        // SAFETY: as above.
        *length = match unsafe { read_small(services, image, name, buffer) } {
            Ok(length) => Some(length),
            Err((_, Status::NOT_FOUND)) => None,
            Err(why) => return Err(Failure::ChoiceFile(name, why)),
        };
    }
    let content = |i: usize| lengths[i].map(|length| &contents[i][..length]);
    let mut choice = parse_choice(content(0), content(1)).map_err(Failure::Choice)?;
    // SAFETY: as above.
    choice.probe = unsafe { is_probe_wanted(services, image) };
    say(format_args!("Step 6 will be: {choice}"));
    let highest = highest_step(limit, choice);
    if highest < limit {
        say(format_args!(
            "NOTE: step 7 follows only case 1 of step 6: step limit {highest} instead of {limit}"
        ));
    } else if limit > COPY_STEP && choice.probe {
        say(format_args!(
            "NOTE: the probe comes only when step 6 is the last one. It will be left out"
        ));
    }
    let mut high = None;
    if choice.case == Case::High {
        // UEFI gives the highest memory that is free, on our board above
        // 0x280000000. If not, the question cannot be asked.
        // SAFETY: as above.
        let pages = unsafe { Pages::new(services, HIGH_ASK) }.map_err(Failure::NoHigh)?;
        let (start, length) = pages.place();
        High::check(start, length).map_err(Failure::BadRoom)?;
        // SAFETY: as above.
        if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
            return Err(Failure::NoHeap);
        }
        // SAFETY: as for the region in `prepare`.
        let got = unsafe { High::new(start, length) }.map_err(Failure::BadRoom)?;
        pages.keep();
        let (first, end) = got.span();
        say(format_args!(
            "High memory for the GPU: {first:#x} to {end:#x}, guards included"
        ));
        high = Some(got);
    }
    // SAFETY: nothing reads them yet.
    unsafe {
        CHOICE = choice;
        HIGH = high;
    }
    Ok(highest)
}
