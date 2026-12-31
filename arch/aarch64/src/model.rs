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

use core::ffi::c_void;
use core::ptr::NonNull;

use smallaios_kernel::model_files::{self, Entry, Sha256, MANIFEST, MAX_FILES, MAX_MANIFEST};
use smallaios_kernel::sched::timer::read_cntfrq;

use crate::boot_uefi::heap_after_exit;
use crate::uefi::{
    BootServices, File, FileInfo, Handle, LoadedImage, SimpleFileSystem, Status, SystemTable,
    ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, FILE_INFO_GUID, LOADED_IMAGE_GUID, OPEN_READ,
    SIMPLE_FILE_SYSTEM_GUID,
};
use crate::{interrupts, uart};

/// One call has no time limit, so none asks for more than this.
const PIECE: usize = 16 * 1024 * 1024;
/// UEFI resets the board if this much time passes in one piece.
const WATCHDOG_SECONDS: usize = 300;
const PROGRESS_SECONDS: u64 = 5;
/// Free memory in one region that a model must leave for the heap.
const HEAP_AT_LEAST: u64 = 256 * 1024 * 1024;
const PAGE: usize = 4096;

type Bytes = &'static [u8];

struct Files {
    files: [(&'static str, Bytes); MAX_FILES],
    count: usize,
}
static mut FILES: Files = Files {
    files: [("", &[]); MAX_FILES],
    count: 0,
};
static mut MANIFEST_TEXT: [u8; MAX_MANIFEST + 1] = [0; MAX_MANIFEST + 1];

/// Name and content of every file of the model, all of them checked. Empty if
/// there is no model.
pub fn files() -> &'static [(&'static str, Bytes)] {
    // SAFETY: written only by `load`, before anything calls this.
    let all = &raw const FILES;
    let all = unsafe { &*all };
    &all.files[..all.count]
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
    Call(&'static str, Status),
    List(&'static str),
    TooLarge(u64),
    NoMemory(u64),
    NoHeap,
    EndsEarly,
    Damaged,
}

/// An open file or directory.
struct Opened(*mut File);

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: open, and boot services are running: see `load`.
        unsafe { ((*self.0).close)(self.0) };
    }
}

impl Opened {
    unsafe fn open(&self, name: &str) -> Result<Self, Status> {
        let mut wide = [0u16; model_files::MAX_NAME + 1];
        for (to, from) in wide.iter_mut().zip(name.bytes()) {
            *to = u16::from(from);
        }
        // None is the null pointer, so UEFI can fill this in.
        let mut found: Option<NonNull<File>> = None;
        let status = unsafe {
            ((*self.0).open)(self.0, (&raw mut found).cast(), wide.as_ptr(), OPEN_READ, 0)
        };
        match found.filter(|_| status.is_success()) {
            Some(found) => Ok(Self(found.as_ptr())),
            None => Err(status),
        }
    }

    unsafe fn size(&self) -> Result<u64, Failure> {
        // The fixed part and the name, which is at most 255 characters.
        let mut info = [0u64; 80];
        let mut length = size_of_val(&info);
        let status = unsafe {
            ((*self.0).get_info)(
                self.0,
                &FILE_INFO_GUID,
                &mut length,
                info.as_mut_ptr() as *mut c_void,
            )
        };
        if !status.is_success() || length < size_of::<FileInfo>() {
            return Err(Failure::Call("asking for the size", status));
        }
        Ok(unsafe { (*(info.as_ptr() as *const FileInfo)).file_size })
    }

    /// Up to `buffer.len()` bytes; fewer only where the file ends.
    unsafe fn read(&self, buffer: &mut [u8]) -> Result<usize, Failure> {
        let mut length = buffer.len();
        let status =
            unsafe { ((*self.0).read)(self.0, &mut length, buffer.as_mut_ptr() as *mut c_void) };
        if status.is_success() {
            Ok(length.min(buffer.len()))
        } else {
            Err(Failure::Call("reading", status))
        }
    }
}

/// Pages from UEFI. Given back when dropped.
struct Pages<'a> {
    services: &'a BootServices,
    start: u64,
    count: usize,
}

impl<'a> Pages<'a> {
    unsafe fn new(services: &'a BootServices, bytes: u64) -> Result<Self, Failure> {
        let count = usize::try_from(bytes.div_ceil(PAGE as u64))
            .map_err(|_| Failure::TooLarge(bytes))?
            .max(1);
        let mut start = 0;
        let status = unsafe {
            (services.allocate_pages)(ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, count, &mut start)
        };
        if !status.is_success() || start == 0 {
            return Err(Failure::NoMemory(bytes));
        }
        Ok(Self {
            services,
            start,
            count,
        })
    }

    /// The first `length` bytes.
    fn bytes(&mut self, length: usize) -> &mut [u8] {
        assert!(length <= self.count * PAGE);
        // SAFETY: ours alone, mapped at its own address, and any content is
        // a valid byte.
        unsafe { core::slice::from_raw_parts_mut(self.start as *mut u8, length) }
    }
}

impl Drop for Pages<'_> {
    fn drop(&mut self) {
        // SAFETY: allocated by `new`, and boot services are running.
        unsafe { (self.services.free_pages)(self.start, self.count) };
    }
}

fn milliseconds(ticks: u64) -> u64 {
    ticks.saturating_mul(1000) / read_cntfrq().max(1)
}

unsafe fn feed_watchdog(services: &BootServices) {
    // A firmware without this service has no watchdog to feed.
    unsafe { (services.set_watchdog_timer)(WATCHDOG_SECONDS, 0, 0, core::ptr::null()) };
}

/// Read one file and compare its checksum.
unsafe fn read_checked<'a>(
    services: &'a BootServices,
    directory: &Opened,
    entry: &Entry,
) -> Result<(Pages<'a>, usize), Failure> {
    let file = unsafe { directory.open(entry.name) }.map_err(|s| Failure::Call("opening", s))?;
    let size = unsafe { file.size()? };
    let length = usize::try_from(size).map_err(|_| Failure::TooLarge(size))?;
    say(&[&entry.name, &": ", &size, &" bytes\n"]);
    let mut pages = unsafe { Pages::new(services, size)? };
    let buffer = pages.bytes(length);
    let mut hash = Sha256::new();
    let (mut reading, mut hashing, mut done) = (0, 0, 0);
    let mut told = interrupts::vcounter();
    while done < length {
        unsafe { feed_watchdog(services) };
        let end = length.min(done + PIECE);
        let start = interrupts::vcounter();
        let got = unsafe { file.read(&mut buffer[done..end])? };
        let between = interrupts::vcounter();
        if got == 0 {
            return Err(Failure::EndsEarly);
        }
        hash.update(&buffer[done..done + got]);
        let now = interrupts::vcounter();
        reading += between.wrapping_sub(start);
        hashing += now.wrapping_sub(between);
        done += got;
        if now.wrapping_sub(told) >= PROGRESS_SECONDS * read_cntfrq() && done < length {
            told = now;
            say(&[
                &"  ",
                &(done as u64 >> 20),
                &" of ",
                &(size >> 20),
                &" MiB\n",
            ]);
        }
    }
    if hash.finalize() != entry.sha256 {
        return Err(Failure::Damaged);
    }
    say(&[
        &"  read in ",
        &milliseconds(reading),
        &" ms, checksum right, computed in ",
        &milliseconds(hashing),
        &" ms, at 0x",
    ]);
    uart::put_hex(pages.start);
    uart::puts("\n");
    Ok((pages, length))
}

/// Where the kernel itself was started from.
unsafe fn open_directory(services: &BootServices, image: Handle) -> Result<Opened, Failure> {
    let protocol = |handle, guid, what| {
        let mut found: Option<NonNull<c_void>> = None;
        let status = unsafe { (services.handle_protocol)(handle, guid, (&raw mut found).cast()) };
        found
            .filter(|_| status.is_success())
            .ok_or(Failure::Call(what, status))
    };
    let loaded = protocol(image, &LOADED_IMAGE_GUID, "asking where we started from")?;
    let device = unsafe { loaded.cast::<LoadedImage>().as_ref().device_handle };
    let volume = protocol(
        device,
        &SIMPLE_FILE_SYSTEM_GUID,
        "looking for a file system",
    )?
    .cast::<SimpleFileSystem>()
    .as_ptr();
    let mut root: Option<NonNull<File>> = None;
    let status = unsafe { ((*volume).open_volume)(volume, (&raw mut root).cast()) };
    let Some(root) = root.filter(|_| status.is_success()) else {
        return Err(Failure::Call("opening the volume", status));
    };
    unsafe { Opened(root.as_ptr()).open("model") }.map_err(|status| {
        if status == Status::NOT_FOUND {
            Failure::NoModel
        } else {
            Failure::Call("opening the directory", status)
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
    let list = unsafe { directory.open(MANIFEST) }.map_err(|s| Failure::Call("opening", s))?;
    // SAFETY: used only here, once; shared from here on.
    let text = &raw mut MANIFEST_TEXT;
    let length = unsafe { list.read(&mut *text)? };
    if length > MAX_MANIFEST {
        return Err(Failure::TooLarge(length as u64));
    }
    let text: &'static [u8] = unsafe { &(&*text)[..length] };
    let mut entries = [Entry {
        name: "",
        sha256: [0; 32],
    }; MAX_FILES];
    let count = model_files::parse(text, &mut entries).map_err(Failure::List)?;

    // Dropped, and so given back, if any file fails.
    let mut loaded: [Option<(Pages, usize)>; MAX_FILES] = [const { None }; MAX_FILES];
    let mut total = 0;
    for (entry, slot) in entries[..count].iter().zip(&mut loaded) {
        *current = entry.name;
        let (pages, length) = unsafe { read_checked(services, &directory, entry)? };
        total += length as u64;
        *slot = Some((pages, length));
    }
    *current = "";
    if unsafe { heap_after_exit(system_table) } < HEAP_AT_LEAST {
        return Err(Failure::NoHeap);
    }
    // SAFETY: nothing reads it yet.
    let all = &raw mut FILES;
    let all = unsafe { &mut *all };
    for (i, slot) in loaded.iter_mut().enumerate() {
        if let Some((pages, length)) = slot.take() {
            // SAFETY: never given back, and never written again.
            let content = unsafe { core::slice::from_raw_parts(pages.start as *const u8, length) };
            core::mem::forget(pages);
            all.files[i] = (entries[i].name, content);
        }
    }
    all.count = count;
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
        Failure::Call(what, status) => {
            put(&[&what, &" failed, status=0x"]);
            uart::put_hex(status.0 as u64);
        }
        Failure::List(why) => uart::puts(why),
        Failure::TooLarge(size) => put(&[&"too large, ", &size, &" bytes"]),
        Failure::NoMemory(size) => put(&[&"UEFI has no room for ", &size, &" bytes"]),
        Failure::NoHeap => put(&[
            &"it leaves less than ",
            &(HEAP_AT_LEAST >> 20),
            &" MiB for the heap",
        ]),
        Failure::EndsEarly => uart::puts("ends before its stated size"),
        Failure::Damaged => uart::puts("damaged, the checksum differs"),
    }
    uart::puts("; boot goes on without a model\n");
}

trait Print {
    fn print(&self);
}
impl Print for &str {
    fn print(&self) {
        uart::puts(self);
    }
}
impl Print for u64 {
    fn print(&self) {
        uart::put_dec(*self);
    }
}

fn put(parts: &[&dyn Print]) {
    for part in parts {
        part.print();
    }
}

fn say(parts: &[&dyn Print]) {
    uart::puts("[model] ");
    put(parts);
}
