// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Read a model into memory while UEFI can still read files (OpenSpec
//! `orin-baremetal-llm-cpu-v1`).
//!
//! The files come from the directory `model` of the volume the kernel was
//! started from. `SHA256SUMS` in it names them; nothing else is opened. They
//! go into pages of their own, of a type that is not free memory in UEFI's
//! last map, so the heap cannot take them.
//!
//! Whatever is wrong with a model, the boot goes on without it.

#![cfg(all(feature = "model-files", target_os = "uefi"))]

use smallaios_kernel::model_files::{self, Entry, MANIFEST, MAX_FILES, MAX_MANIFEST};

use crate::boot_uefi::{heap_after_exit, HEAP_AT_LEAST};
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_files::{
    milliseconds, put, Bytes, CallError, FileError, Files, Loaded, Opened, Print,
};
use crate::{interrupts, uart};

const TAG: &str = "[model] ";

static mut FILES: Files = Files::NONE;
static mut MANIFEST_TEXT: [u8; MAX_MANIFEST + 1] = [0; MAX_MANIFEST + 1];

/// Name and content of every file of the model, all of them checked. Empty if
/// there is no model.
pub fn files() -> &'static [(&'static str, Bytes)] {
    // SAFETY: written only by `load`, before anything calls this.
    let all = &raw const FILES;
    let all = unsafe { &*all };
    all.all()
}

/// The owner's prompt, if there is one, and whether it was cut.
#[cfg(feature = "llm")]
pub fn prompt() -> Option<(&'static str, bool)> {
    // SAFETY: written only by `load`, before anything calls this.
    unsafe { PROMPT }
}

#[cfg(feature = "llm")]
static mut PROMPT: Option<(&str, bool)> = None;

/// Why the owner's prompt is not used, if there is one.
#[cfg(feature = "llm")]
pub fn prompt_refused() -> Option<&'static str> {
    // SAFETY: as in `prompt`.
    unsafe { PROMPT_REFUSED }
}

#[cfg(feature = "llm")]
static mut PROMPT_REFUSED: Option<&str> = None;

/// Look for the owner's prompt. Whatever is wrong with it, the model stays.
#[cfg(feature = "llm")]
unsafe fn read_prompt(directory: &Opened) {
    use model_files::MAX_PROMPT;
    static mut TEXT: [u8; MAX_PROMPT + 1] = [0; MAX_PROMPT + 1];
    say(&[&model_files::PROMPT]);
    let file = match unsafe { directory.open(model_files::PROMPT) } {
        Ok(file) => file,
        Err(Status::NOT_FOUND) => return uart::puts(": none, so the usual question is asked\n"),
        Err(status) => {
            // SAFETY: nothing reads it yet.
            unsafe { PROMPT_REFUSED = Some("opening failed") };
            uart::puts(": opening failed, status=0x");
            uart::put_hex(status.0 as u64);
            return uart::puts("; the usual question is asked\n");
        }
    };
    let text = &raw mut TEXT;
    // SAFETY: used only here, once; shared from here on.
    let read = unsafe { file.read(&mut *text) };
    // SAFETY: as above, and `read` gives no more than the length.
    let result = match read {
        Ok(length) => model_files::prompt(unsafe { &(&*text)[..length] }),
        Err(_) => Err("reading failed"),
    };
    match result {
        Ok((prompt, cut)) => {
            // SAFETY: nothing reads it yet.
            unsafe { PROMPT = Some((prompt, cut)) };
            put(&[&": ", &(prompt.len() as u64), &" bytes used"]);
            uart::puts(if cut { ", the rest is cut off\n" } else { "\n" });
        }
        Err(why) => {
            // SAFETY: nothing reads it yet.
            unsafe { PROMPT_REFUSED = Some(why) };
            put(&[&": ", &why, &"; the usual question is asked\n"]);
        }
    }
}

enum Failure {
    /// Nothing there, and nothing wrong with that.
    NoModel,
    File(FileError),
    List(&'static str),
    NoHeap,
}

impl From<FileError> for Failure {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

impl From<CallError> for Failure {
    fn from(error: CallError) -> Self {
        Self::File(error.into())
    }
}

/// The directory with the model.
unsafe fn open_directory(services: &BootServices, image: Handle) -> Result<Opened, Failure> {
    unsafe { Opened::root(services, image)?.open("model") }.map_err(|status| {
        if status == Status::NOT_FOUND {
            Failure::NoModel
        } else {
            ("opening the directory", status).into()
        }
    })
}

/// The file being worked on, for the message if it fails.
type Current = &'static str;

unsafe fn load_files(
    system_table: *const SystemTable,
    image: Handle,
    current: &mut Current,
) -> Result<u64, Failure> {
    let services = unsafe { &*(*system_table).boot_services };
    let directory = unsafe { open_directory(services, image)? };
    *current = MANIFEST;
    let list = unsafe { directory.open(MANIFEST) }.map_err(|s| ("opening", s))?;
    // SAFETY: used only here, once; shared from here on.
    let text = &raw mut MANIFEST_TEXT;
    let length = unsafe { list.read(&mut *text)? };
    if length > MAX_MANIFEST {
        return Err(FileError::TooLarge(length as u64).into());
    }
    let text: &'static [u8] = unsafe { &(&*text)[..length] };
    let mut entries = [Entry {
        name: "",
        sha256: [0; 32],
    }; MAX_FILES];
    let count = model_files::parse(text, &mut entries).map_err(Failure::List)?;

    // Dropped, and so given back, if anything fails.
    let wanted = entries[..count].iter().map(|entry| (*entry, None));
    let loaded = unsafe { Loaded::read(services, &directory, wanted, TAG, current)? };
    let total = loaded.total;
    if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
        return Err(Failure::NoHeap);
    }
    // SAFETY: nothing reads it yet.
    unsafe { FILES = loaded.keep() };
    #[cfg(feature = "llm")]
    unsafe {
        read_prompt(&directory)
    };
    Ok(total)
}

/// Read and check the model, if there is one, and say what became of it.
///
/// # Safety
/// Call once. Boot services must be running, `image` and `system_table` be
/// UEFI's, and the console must no longer use UEFI.
pub unsafe fn load(image: Handle, system_table: *const SystemTable) {
    // Should a call never return, this is the last line on serial.
    uart::puts(">> [model] Looking for a model beside the kernel\n");
    uart::flush();
    let began = interrupts::vcounter();
    let mut current = "";
    let result = unsafe { load_files(system_table, image, &mut current) };
    let took = milliseconds(interrupts::vcounter().wrapping_sub(began));
    let failure = match result {
        Ok(total) => {
            say(&[
                &"Model in memory: ",
                &(files().len() as u64),
                &" files, ",
                &total,
                &" bytes, ",
                &took,
                &" ms\n",
            ]);
            return;
        }
        Err(Failure::NoModel) => {
            say(&[&"No directory 'model' on this volume; boot goes on without a model\n"]);
            return;
        }
        Err(failure) => failure,
    };
    say(&[&"No model: "]);
    if !current.is_empty() {
        put(&[&current, &": "]);
    }
    match failure {
        Failure::NoModel => {}
        Failure::File(error) => error.print(),
        Failure::List(why) => uart::puts(why),
        Failure::NoHeap => put(&[
            &"it leaves less than ",
            &(HEAP_AT_LEAST >> 20),
            &" MiB for the heap",
        ]),
    }
    uart::puts("; boot goes on without a model\n");
}

fn say(parts: &[&dyn Print]) {
    uart::puts(TAG);
    put(parts);
}
