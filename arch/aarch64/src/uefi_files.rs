// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Files on the volume the kernel was started from, while UEFI runs.

#![cfg(all(any(feature = "model-files", feature = "orin-gpu"), target_os = "uefi"))]

use core::ffi::c_void;

use smallaios_kernel::model_files::MAX_NAME;

use crate::uefi::{
    BootServices, File, Handle, LoadedImage, SimpleFileSystem, Status, LOADED_IMAGE_GUID,
    OPEN_READ, SIMPLE_FILE_SYSTEM_GUID,
};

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
            let mut found = core::ptr::null_mut();
            let status = unsafe { (services.handle_protocol)(handle, guid, &mut found) };
            if status.is_success() && !found.is_null() {
                Ok(found)
            } else {
                Err((what, status))
            }
        };
        let loaded = protocol(image, &LOADED_IMAGE_GUID, "asking where we started from")?;
        let device = unsafe { (*(loaded as *const LoadedImage)).device_handle };
        let volume = protocol(
            device,
            &SIMPLE_FILE_SYSTEM_GUID,
            "looking for a file system",
        )? as *mut SimpleFileSystem;
        let mut root = core::ptr::null_mut();
        let status = unsafe { ((*volume).open_volume)(volume, &mut root) };
        if !status.is_success() || root.is_null() {
            return Err(("opening the volume", status));
        }
        Ok(Self(root))
    }

    /// Open a file or directory in this one, for reading.
    pub(crate) unsafe fn open(&self, name: &str) -> Result<Self, Status> {
        let mut wide = [0u16; MAX_NAME + 1];
        for (to, from) in wide.iter_mut().zip(name.bytes()) {
            *to = u16::from(from);
        }
        let mut found = core::ptr::null_mut();
        let status = unsafe { ((*self.0).open)(self.0, &mut found, wide.as_ptr(), OPEN_READ, 0) };
        if status.is_success() && !found.is_null() {
            Ok(Self(found))
        } else {
            Err(status)
        }
    }

    #[cfg(feature = "model-files")]
    pub(crate) unsafe fn size(&self) -> Result<u64, CallError> {
        use crate::uefi::{FileInfo, FILE_INFO_GUID};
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
