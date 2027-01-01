// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Files on the volume the kernel was started from, while UEFI runs: opening
//! them, and reading a list of them into memory with their checksums
//! compared. The list and the directory are the caller's.
//!
//! What is read goes into pages of its own, of a type that is not free memory
//! in UEFI's last map, so the heap cannot take them.

#![cfg(all(any(feature = "model-files", feature = "orin-gpu"), target_os = "uefi"))]

use core::ffi::c_void;
use core::ptr::NonNull;

use smallaios_kernel::model_files::{Entry, Sha256, MAX_FILES, MAX_NAME};
use smallaios_kernel::sched::timer::read_cntfrq;

#[cfg(feature = "orin-gpu")]
use crate::uefi::ALLOCATE_BELOW;
use crate::uefi::{
    BootServices, File, FileInfo, Handle, LoadedImage, SimpleFileSystem, Status,
    ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, FILE_INFO_GUID, LOADED_IMAGE_GUID, OPEN_READ,
    SIMPLE_FILE_SYSTEM_GUID,
};
use crate::{interrupts, uart};

/// One call has no time limit, so none asks for more than this.
const PIECE: usize = 16 * 1024 * 1024;
/// UEFI resets the board if this much time passes in one piece.
const WATCHDOG_SECONDS: usize = 300;
const PROGRESS_SECONDS: u64 = 5;
const PAGE: usize = 4096;

/// The UEFI call that failed, in words, and its answer.
pub(crate) type CallError = (&'static str, Status);

/// An open file or directory. Must not outlive UEFI's boot services.
pub(crate) struct Opened(*mut File);

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: open, and boot services are running: see `root`.
        unsafe { ((*self.0).close)(self.0) };
    }
}

impl Opened {
    /// The directory all others are in, of the volume the kernel itself was
    /// started from.
    ///
    /// # Safety
    /// Boot services must be running, for as long as the result or anything
    /// opened from it exists. `image` must be the handle UEFI gave us.
    pub(crate) unsafe fn root(services: &BootServices, image: Handle) -> Result<Self, CallError> {
        let protocol = |handle, guid, what| {
            // None is the null pointer, so UEFI can fill this in.
            let mut found: Option<NonNull<c_void>> = None;
            let status =
                unsafe { (services.handle_protocol)(handle, guid, (&raw mut found).cast()) };
            found.filter(|_| status.is_success()).ok_or((what, status))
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
            return Err(("opening the volume", status));
        };
        Ok(Self(root.as_ptr()))
    }

    /// Open a file or directory in this one, for reading.
    pub(crate) unsafe fn open(&self, name: &str) -> Result<Self, Status> {
        let mut wide = [0u16; MAX_NAME + 1];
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

    pub(crate) unsafe fn size(&self) -> Result<u64, CallError> {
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
            return Err(("asking for the size", status));
        }
        Ok(unsafe { (*(info.as_ptr() as *const FileInfo)).file_size })
    }

    /// Up to `buffer.len()` bytes; fewer only where the file ends.
    pub(crate) unsafe fn read(&self, buffer: &mut [u8]) -> Result<usize, CallError> {
        let mut length = buffer.len();
        let status =
            unsafe { ((*self.0).read)(self.0, &mut length, buffer.as_mut_ptr() as *mut c_void) };
        if status.is_success() {
            Ok(length.min(buffer.len()))
        } else {
            Err(("reading", status))
        }
    }
}

/// Why a file is not used.
pub(crate) enum FileError {
    Call(&'static str, Status),
    TooLarge(u64),
    /// Its size, and the one it should have.
    WrongSize(u64, u64),
    NoMemory(u64),
    EndsEarly,
    Damaged,
}

impl From<CallError> for FileError {
    fn from((what, status): CallError) -> Self {
        Self::Call(what, status)
    }
}

impl FileError {
    pub(crate) fn print(&self) {
        match self {
            Self::Call(what, status) => {
                put(&[what, &" failed, status=0x"]);
                uart::put_hex(status.0 as u64);
            }
            Self::TooLarge(size) => put(&[&"too large, ", size, &" bytes"]),
            Self::WrongSize(size, wanted) => {
                put(&[size, &" bytes long, wanted ", wanted, &" bytes"])
            }
            Self::NoMemory(size) => put(&[&"UEFI has no room for ", size, &" bytes"]),
            Self::EndsEarly => uart::puts("ends before its stated size"),
            Self::Damaged => uart::puts("damaged, the checksum differs"),
        }
    }
}

/// Pages from UEFI. Given back when dropped.
pub(crate) struct Pages<'a> {
    services: &'a BootServices,
    start: u64,
    count: usize,
}

impl<'a> Pages<'a> {
    /// Pages wherever UEFI likes.
    ///
    /// # Safety
    /// Boot services must be running, for as long as the result exists.
    pub(crate) unsafe fn new(services: &'a BootServices, bytes: u64) -> Result<Self, FileError> {
        unsafe { Self::ask(services, bytes, ALLOCATE_ANY_PAGES, 0) }
    }

    /// Pages that all lie below the address `end`.
    ///
    /// # Safety
    /// Boot services must be running, for as long as the result exists.
    #[cfg(feature = "orin-gpu")]
    pub(crate) unsafe fn below(
        services: &'a BootServices,
        bytes: u64,
        end: u64,
    ) -> Result<Self, FileError> {
        unsafe { Self::ask(services, bytes, ALLOCATE_BELOW, end - 1) }
    }

    unsafe fn ask(
        services: &'a BootServices,
        bytes: u64,
        how: u32,
        mut start: u64,
    ) -> Result<Self, FileError> {
        let count = usize::try_from(bytes.div_ceil(PAGE as u64))
            .map_err(|_| FileError::TooLarge(bytes))?
            .max(1);
        let status = unsafe { (services.allocate_pages)(how, EFI_LOADER_DATA, count, &mut start) };
        if !status.is_success() || start == 0 {
            return Err(FileError::NoMemory(bytes));
        }
        Ok(Self {
            services,
            start,
            count,
        })
    }

    /// The first `length` bytes.
    pub(crate) fn bytes(&mut self, length: usize) -> &mut [u8] {
        assert!(length <= self.count * PAGE);
        // SAFETY: ours alone, mapped at its own address, and any content is
        // a valid byte.
        unsafe { core::slice::from_raw_parts_mut(self.start as *mut u8, length) }
    }

    /// First address and length.
    #[cfg(feature = "orin-gpu")]
    pub(crate) fn place(&self) -> (u64, u64) {
        (self.start, (self.count * PAGE) as u64)
    }

    /// Never give them back. Returns the first address.
    pub(crate) fn keep(self) -> u64 {
        let start = self.start;
        core::mem::forget(self);
        start
    }
}

impl Drop for Pages<'_> {
    fn drop(&mut self) {
        // SAFETY: allocated by `ask`, and boot services are running.
        unsafe { (self.services.free_pages)(self.start, self.count) };
    }
}

pub(crate) fn milliseconds(ticks: u64) -> u64 {
    ticks.saturating_mul(1000) / read_cntfrq().max(1)
}

unsafe fn feed_watchdog(services: &BootServices) {
    // A firmware without this service has no watchdog to feed.
    unsafe { (services.set_watchdog_timer)(WATCHDOG_SECONDS, 0, 0, core::ptr::null()) };
}

/// A file to read: name, checksum, and its size if that is known beforehand.
pub(crate) type Wanted = (Entry<'static>, Option<u64>);

/// Read one file and compare its checksum. `tag` begins each line on serial.
unsafe fn read_checked<'a>(
    services: &'a BootServices,
    directory: &Opened,
    (entry, wanted): &Wanted,
    tag: &'static str,
) -> Result<(Pages<'a>, usize), FileError> {
    let file = unsafe { directory.open(entry.name) }.map_err(|s| FileError::Call("opening", s))?;
    let size = unsafe { file.size()? };
    if let Some(wanted) = wanted.filter(|wanted| *wanted != size) {
        return Err(FileError::WrongSize(size, wanted));
    }
    let length = usize::try_from(size).map_err(|_| FileError::TooLarge(size))?;
    put(&[&tag, &entry.name, &": ", &size, &" bytes\n"]);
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
            return Err(FileError::EndsEarly);
        }
        hash.update(&buffer[done..done + got]);
        let now = interrupts::vcounter();
        reading += between.wrapping_sub(start);
        hashing += now.wrapping_sub(between);
        done += got;
        if now.wrapping_sub(told) >= PROGRESS_SECONDS * read_cntfrq() && done < length {
            told = now;
            put(&[
                &tag,
                &"  ",
                &(done as u64 >> 20),
                &" of ",
                &(size >> 20),
                &" MiB\n",
            ]);
        }
    }
    if hash.finalize() != entry.sha256 {
        return Err(FileError::Damaged);
    }
    put(&[
        &tag,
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

pub(crate) type Bytes = &'static [u8];

/// Files that stay in memory: name and content.
pub(crate) struct Files {
    files: [(&'static str, Bytes); MAX_FILES],
    count: usize,
}

impl Files {
    pub(crate) const NONE: Self = Self {
        files: [("", &[]); MAX_FILES],
        count: 0,
    };

    pub(crate) fn all(&self) -> &[(&'static str, Bytes)] {
        &self.files[..self.count]
    }
}

/// Files that were read and checked, all of a list. Their memory is given
/// back when this is dropped.
pub(crate) struct Loaded<'a> {
    files: [Option<(&'static str, Pages<'a>, usize)>; MAX_FILES],
    /// Of all files together, in bytes.
    pub(crate) total: u64,
}

impl<'a> Loaded<'a> {
    /// Read these files from `directory`, at most [`MAX_FILES`]. If one is
    /// wrong, none is kept. `current` is the file being worked on, for the
    /// message if it fails.
    ///
    /// # Safety
    /// Boot services must be running, for as long as the result exists.
    pub(crate) unsafe fn read(
        services: &'a BootServices,
        directory: &Opened,
        wanted: impl Iterator<Item = Wanted>,
        tag: &'static str,
        current: &mut &'static str,
    ) -> Result<Self, FileError> {
        let mut loaded = Self {
            files: [const { None }; MAX_FILES],
            total: 0,
        };
        for (wanted, slot) in wanted.zip(&mut loaded.files) {
            let name = wanted.0.name;
            *current = name;
            let (pages, length) = unsafe { read_checked(services, directory, &wanted, tag)? };
            loaded.total += length as u64;
            *slot = Some((name, pages, length));
        }
        *current = "";
        Ok(loaded)
    }

    /// Keep them for good.
    pub(crate) fn keep(self) -> Files {
        let mut kept = Files::NONE;
        for (name, pages, length) in self.files.into_iter().flatten() {
            // SAFETY: never given back, and never written again.
            let content = unsafe { core::slice::from_raw_parts(pages.keep() as *const u8, length) };
            kept.files[kept.count] = (name, content);
            kept.count += 1;
        }
        kept
    }
}

/// Text or a number, for the console.
pub(crate) trait Print {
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

pub(crate) fn put(parts: &[&dyn Print]) {
    for part in parts {
        part.print();
    }
}
