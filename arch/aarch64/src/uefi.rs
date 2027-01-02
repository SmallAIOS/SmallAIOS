// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Minimal hand-rolled UEFI bindings for the Tegra234 boot path.
//!
//! Only the subset needed by `boot_uefi.rs` is defined: the EFI status
//! type, a few opaque handle/pointer types, the GUID type used for
//! configuration-table lookup, and a flat layout of `EfiSystemTable`
//! covering its first ~13 fields so we can reach `configuration_table`
//! and `boot_services`. Keeping these minimal avoids a `uefi-rs` crate
//! dependency and keeps the bindings auditable from a single file.
//!
//! References:
//!  - UEFI Specification 2.10, §4 (System Table) and §7 (Boot Services)
//!  - Linux ARM64 EFI stub:
//!    `arch/arm64/kernel/efi-header.S` and `drivers/firmware/efi/`
//!  - Devicetree binding GUID:
//!    `b1b621d5-f19c-41a5-830b-d9152c69aae0` (de-facto standard, used by
//!    U-Boot, GRUB, systemd-boot, NVIDIA UEFI on Jetson)

#![cfg(feature = "uefi")]

use core::ffi::c_void;

/// `EFI_STATUS`. Newtype around `usize`; bit 63 is the error indicator
/// (`EFI_ERROR(x)` macro in the spec). We only check `is_success` and
/// fall through to a halt for any non-zero return — the kernel can't do
/// anything useful if the firmware refuses our calls anyway.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(pub usize);

impl Status {
    /// `EFI_SUCCESS` (= 0).
    pub const SUCCESS: Status = Status(0);
    /// `EFI_NOT_FOUND`.
    pub const NOT_FOUND: Status = Status(0x8000_0000_0000_000E);

    /// True if `self == EFI_SUCCESS`.
    pub fn is_success(self) -> bool {
        self.0 == 0
    }
}

/// `EFI_HANDLE` — opaque pointer. UEFI handles are passed by value
/// throughout the spec; deriving `Copy` matches that semantic and
/// avoids ownership churn in code that re-uses a handle across
/// multiple boot-services calls.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Handle(pub *mut c_void);

/// `EFI_GUID` — wire format is little-endian for the first three fields.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Guid {
    pub a: u32,
    pub b: u16,
    pub c: u16,
    pub d: [u8; 8],
}

/// `EFI_DTB_TABLE_GUID` — the de-facto-standard GUID under which a UEFI
/// bootloader exposes the Devicetree blob to the loaded image. Defined
/// outside the UEFI spec proper but supported by U-Boot, GRUB,
/// systemd-boot, and NVIDIA's Jetson UEFI firmware.
pub const EFI_DTB_TABLE_GUID: Guid = Guid {
    a: 0xb1b6_21d5,
    b: 0xf19c,
    c: 0x41a5,
    d: [0x83, 0x0b, 0xd9, 0x15, 0x2c, 0x69, 0xaa, 0xe0],
};

/// `EFI_TABLE_HEADER` (UEFI 2.10 §4.2). Common header at the start of
/// `EFI_SYSTEM_TABLE`, `EFI_BOOT_SERVICES`, etc.
#[repr(C)]
pub struct TableHeader {
    pub signature: u64,
    pub revision: u32,
    pub header_size: u32,
    pub crc32: u32,
    pub reserved: u32,
}

/// `EFI_CONFIGURATION_TABLE` entry (UEFI 2.10 §4.6). The `SystemTable`
/// has an array of these, keyed by GUID.
#[repr(C)]
pub struct ConfigurationTable {
    pub vendor_guid: Guid,
    pub vendor_table: *const c_void,
}

/// `EFI_SYSTEM_TABLE` (UEFI 2.10 §4.3) — only the prefix we need to
/// reach `boot_services` and `configuration_table`. Fields after
/// `configuration_table` are omitted; pointer arithmetic stays correct
/// because we never index past the declared end.
#[repr(C)]
pub struct SystemTable {
    pub header: TableHeader,
    pub firmware_vendor: *const u16,
    pub firmware_revision: u32,
    pub console_in_handle: Handle,
    pub con_in: *const c_void,
    pub console_out_handle: Handle,
    pub con_out: *mut SimpleTextOutputProtocol,
    pub standard_error_handle: Handle,
    pub std_err: *mut SimpleTextOutputProtocol,
    /// Not for use, and nobody outside this file can: behind it are the calls
    /// that store firmware settings and restart the machine.
    _runtime_services: *const c_void,
    pub boot_services: *const BootServices,
    pub number_of_table_entries: usize,
    pub configuration_table: *const ConfigurationTable,
}

/// `EFI_MEMORY_DESCRIPTOR` (UEFI 2.10 §7.2). One entry in the memory
/// map returned by `GetMemoryMap`. Real implementations are allowed to
/// return descriptors *larger* than this struct — the spec hands you
/// the actual stride via `descriptor_size`. We never index into the
/// descriptor array with native Rust indexing for that reason; we walk
/// it byte-by-byte using the spec-given size.
#[repr(C)]
pub struct MemoryDescriptor {
    pub typ: u32,
    pub _padding: u32,
    pub physical_start: u64,
    pub virtual_start: u64,
    pub number_of_pages: u64,
    pub attribute: u64,
}

/// `EFI_BOOT_SERVICES` (UEFI 2.10 §7). Layout up to and including
/// `ExitBootServices` is required so the field offsets match the
/// firmware-provided table. We type only the fn pointers we actually
/// invoke (`get_memory_map`, `exit_boot_services`); the rest are kept
/// as `usize` placeholders so the `#[repr(C)]` layout still matches
/// the spec offsets without forcing us to declare every fn signature.
///
/// Spec field order (UEFI 2.10 Table 7-1):
///   Hdr, RaiseTPL, RestoreTPL, AllocatePages, FreePages,
///   **GetMemoryMap**, AllocatePool, FreePool, CreateEvent, SetTimer,
///   WaitForEvent, SignalEvent, CloseEvent, CheckEvent,
///   InstallProtocolInterface, ReinstallProtocolInterface,
///   UninstallProtocolInterface, HandleProtocol, Reserved,
///   RegisterProtocolNotify, LocateHandle, LocateDevicePath,
///   InstallConfigurationTable, LoadImage, StartImage, Exit,
///   UnloadImage, **ExitBootServices**, GetNextMonotonicCount, Stall,
///   SetWatchdogTimer, ConnectController, DisconnectController,
///   OpenProtocol, CloseProtocol, OpenProtocolInformation,
///   ProtocolsPerHandle, **LocateHandleBuffer**, **LocateProtocol**,
///   ... (more after).
///
/// We stop at `LocateProtocol` because nothing past it is used.
#[repr(C)]
pub struct BootServices {
    pub header: TableHeader,

    // Task Priority Services (2 fn ptrs).
    pub raise_tpl: usize,
    pub restore_tpl: usize,

    // Memory Services (5 fn ptrs).
    pub allocate_pages: unsafe extern "efiapi" fn(
        allocate_type: u32,
        memory_type: u32,
        pages: usize,
        address: *mut u64,
    ) -> Status,
    pub free_pages: unsafe extern "efiapi" fn(address: u64, pages: usize) -> Status,
    pub get_memory_map: unsafe extern "efiapi" fn(
        memory_map_size: *mut usize,
        memory_map: *mut MemoryDescriptor,
        map_key: *mut usize,
        descriptor_size: *mut usize,
        descriptor_version: *mut u32,
    ) -> Status,
    pub allocate_pool: usize,
    pub free_pool: usize,

    // Event & Timer Services (6 fn ptrs).
    pub create_event: usize,
    pub set_timer: usize,
    pub wait_for_event: usize,
    pub signal_event: usize,
    pub close_event: usize,
    pub check_event: usize,

    // Protocol Handler Services (9 slots — one is a Reserved field).
    pub install_protocol_interface: usize,
    pub reinstall_protocol_interface: usize,
    pub uninstall_protocol_interface: usize,
    pub handle_protocol: unsafe extern "efiapi" fn(
        handle: Handle,
        protocol: *const Guid,
        interface: *mut *mut c_void,
    ) -> Status,
    pub _reserved: usize,
    pub register_protocol_notify: usize,
    pub locate_handle: usize,
    pub locate_device_path: usize,
    /// Callable only in the one build that uses it.
    #[cfg(not(feature = "pcie-keep"))]
    pub install_configuration_table: usize,
    #[cfg(feature = "pcie-keep")]
    pub install_configuration_table:
        unsafe extern "efiapi" fn(kind: *const Guid, table: *const c_void) -> Status,

    // Image Services (5 fn ptrs).
    pub load_image: usize,
    pub start_image: usize,
    pub exit: usize,
    pub unload_image: usize,
    pub exit_boot_services:
        unsafe extern "efiapi" fn(image_handle: Handle, map_key: usize) -> Status,

    // Miscellaneous, driver support and protocol services (9 slots).
    pub get_next_monotonic_count: usize,
    pub stall: usize,
    /// Reset the machine after so many seconds; 0 switches the timer off.
    pub set_watchdog_timer: unsafe extern "efiapi" fn(
        seconds: usize,
        code: u64,
        data_size: usize,
        data: *const u16,
    ) -> Status,
    pub connect_controller: usize,
    pub disconnect_controller: usize,
    pub open_protocol: usize,
    pub close_protocol: usize,
    pub open_protocol_information: usize,
    pub protocols_per_handle: usize,
    pub locate_handle_buffer: unsafe extern "efiapi" fn(
        search_type: u32,
        protocol: *const Guid,
        search_key: *const c_void,
        count: *mut usize,
        handles: *mut *mut Handle,
    ) -> Status,
    pub locate_protocol: unsafe extern "efiapi" fn(
        protocol: *const Guid,
        registration: *const c_void,
        interface: *mut *mut c_void,
    ) -> Status,
}

/// `LocateHandleBuffer` search type: handles that have a protocol.
pub const SEARCH_BY_PROTOCOL: u32 = 2;

// The firmware's table is an array of pointers after a 24-byte header, so a
// missing or extra slot would call the wrong function.
const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(BootServices, allocate_pages) == 40);
    assert!(offset_of!(BootServices, get_memory_map) == 56);
    assert!(offset_of!(BootServices, set_watchdog_timer) == 256);
    assert!(offset_of!(LoadedImage, device_handle) == 24);
    assert!(offset_of!(File, read) == 32);
    assert!(offset_of!(File, get_info) == 64);
    assert!(offset_of!(FileInfo, file_size) == 8);
    assert!(size_of::<FileInfo>() == 80);
    assert!(offset_of!(BootServices, handle_protocol) == 152);
    assert!(offset_of!(BootServices, install_configuration_table) == 192);
    assert!(offset_of!(BootServices, exit_boot_services) == 232);
    assert!(offset_of!(BootServices, locate_handle_buffer) == 312);
    assert!(offset_of!(BootServices, locate_protocol) == 320);
    assert!(offset_of!(SystemTable, console_out_handle) == 56);
    assert!(offset_of!(SystemTable, boot_services) == 96);
    assert!(offset_of!(GraphicsOutput, blt) == 16);
    assert!(offset_of!(GraphicsOutput, mode) == 24);
    assert!(offset_of!(GraphicsMode, info) == 8);
    assert!(offset_of!(GraphicsMode, frame_buffer_base) == 24);
    assert!(offset_of!(GraphicsMode, frame_buffer_size) == 32);
    assert!(offset_of!(GraphicsModeInfo, width) == 4);
    assert!(offset_of!(GraphicsModeInfo, pixel_format) == 12);
    assert!(offset_of!(GraphicsModeInfo, pixels_per_scan_line) == 32);
};

/// `AllocatePages`: wherever there is room.
pub const ALLOCATE_ANY_PAGES: u32 = 0;
/// `AllocateMaxAddress`: no byte above the address given.
pub const ALLOCATE_BELOW: u32 = 1;
/// `EfiLoaderData`: memory that belongs to the program UEFI started.
pub const EFI_LOADER_DATA: u32 = 2;
/// `EfiACPIReclaimMemory`: where ACPI tables belong (UEFI 2.10 §2.3.6).
#[cfg(feature = "pcie-keep")]
pub const ACPI_RECLAIM_MEMORY: u32 = 9;

/// `EFI_LOADED_IMAGE_PROTOCOL_GUID` (UEFI 2.10 §9.1).
pub const LOADED_IMAGE_GUID: Guid = Guid {
    a: 0x5b1b_31a1,
    b: 0x9562,
    c: 0x11d2,
    d: [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

/// The beginning of `EFI_LOADED_IMAGE_PROTOCOL`.
#[repr(C)]
pub struct LoadedImage {
    pub revision: u32,
    pub parent: Handle,
    pub system_table: *const SystemTable,
    /// The device the image was read from.
    pub device_handle: Handle,
}

/// `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID` (UEFI 2.10 §13.4).
pub const SIMPLE_FILE_SYSTEM_GUID: Guid = Guid {
    a: 0x964e_5b22,
    b: 0x6459,
    c: 0x11d2,
    d: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

/// `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL`.
#[repr(C)]
pub struct SimpleFileSystem {
    pub revision: u64,
    pub open_volume: unsafe extern "efiapi" fn(this: *mut Self, root: *mut *mut File) -> Status,
}

/// `EFI_FILE_MODE_READ`.
pub const OPEN_READ: u64 = 1;

/// The beginning of `EFI_FILE_PROTOCOL` (UEFI 2.10 §13.5): a file or a
/// directory.
#[repr(C)]
pub struct File {
    pub revision: u64,
    pub open: unsafe extern "efiapi" fn(
        this: *mut Self,
        found: *mut *mut Self,
        name: *const u16,
        mode: u64,
        attributes: u64,
    ) -> Status,
    pub close: unsafe extern "efiapi" fn(this: *mut Self) -> Status,
    pub delete: usize,
    pub read:
        unsafe extern "efiapi" fn(this: *mut Self, size: *mut usize, buffer: *mut c_void) -> Status,
    pub write: usize,
    pub get_position: usize,
    pub set_position: usize,
    pub get_info: unsafe extern "efiapi" fn(
        this: *mut Self,
        kind: *const Guid,
        size: *mut usize,
        buffer: *mut c_void,
    ) -> Status,
}

/// `EFI_FILE_INFO_ID` (UEFI 2.10 §13.5).
pub const FILE_INFO_GUID: Guid = Guid {
    a: 0x0957_6e92,
    b: 0x6d3f,
    c: 0x11d2,
    d: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

/// `EFI_FILE_INFO`, without the name that follows it.
#[repr(C)]
pub struct FileInfo {
    pub size: u64,
    pub file_size: u64,
    pub physical_size: u64,
    pub times: [[u64; 2]; 3],
    pub attribute: u64,
}

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID` (UEFI 2.10 §12.9).
pub const GRAPHICS_OUTPUT_GUID: Guid = Guid {
    a: 0x9042_a9de,
    b: 0x23dc,
    c: 0x4a38,
    d: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
};

/// `EFI_GRAPHICS_OUTPUT_BLT_OPERATION`: one pixel into an area of the screen.
pub const BLT_VIDEO_FILL: u32 = 0;
/// A picture in memory onto the screen.
pub const BLT_BUFFER_TO_VIDEO: u32 = 2;

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL`. Modes are left as the firmware set them.
#[repr(C)]
pub struct GraphicsOutput {
    pub query_mode: usize,
    pub set_mode: usize,
    /// `Blt`. A pixel in `buffer` is `0x00RRGGBB`. `delta` is the length of a
    /// line of `buffer` in bytes, or 0 if it is as wide as the area.
    pub blt: unsafe extern "efiapi" fn(
        this: *mut Self,
        buffer: *const u32,
        operation: u32,
        source_x: usize,
        source_y: usize,
        destination_x: usize,
        destination_y: usize,
        width: usize,
        height: usize,
        delta: usize,
    ) -> Status,
    pub mode: *const GraphicsMode,
}

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL_MODE`.
#[repr(C)]
pub struct GraphicsMode {
    pub max_mode: u32,
    pub mode: u32,
    pub info: *const GraphicsModeInfo,
    pub size_of_info: usize,
    pub frame_buffer_base: u64,
    pub frame_buffer_size: usize,
}

/// `EFI_GRAPHICS_OUTPUT_MODE_INFORMATION`.
#[repr(C)]
pub struct GraphicsModeInfo {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    /// 0 is RGB, 1 is BGR, 2 is described by `masks`, 3 has no framebuffer.
    pub pixel_format: u32,
    pub masks: [u32; 4],
    pub pixels_per_scan_line: u32,
}

/// `NVIDIA_BPMP_IPC_PROTOCOL_GUID`, from `edk2-nvidia` r36.4.5
/// `Silicon/NVIDIA/Include/Protocol/BpmpIpc.h`.
pub const BPMP_IPC_GUID: Guid = Guid {
    a: 0x2b56_0a1f,
    b: 0x8e7b,
    c: 0x45a0,
    d: [0x96, 0x8f, 0x7c, 0xa8, 0x2b, 0xd2, 0xb5, 0x99],
};

/// `NVIDIA_BPMP_IPC_PROTOCOL`: send the BPMP a message through UEFI.
///
/// With a null `token` the call waits for the answer, **without a time
/// limit**. It exists only while boot services are running.
#[repr(C)]
pub struct BpmpIpc {
    pub communicate: unsafe extern "efiapi" fn(
        this: *mut Self,
        token: *mut c_void,
        bpmp_phandle: u32,
        message: u32,
        tx: *const c_void,
        tx_size: usize,
        rx: *mut c_void,
        rx_size: usize,
        message_error: *mut i32,
    ) -> Status,
}

/// `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` (UEFI 2.10 §12.4). The
/// `SystemTable.con_out` field points to one of these. On Jetson Orin
/// the firmware routes `con_out` through the TCU mailbox, so calling
/// `output_string` here lands on whatever serial console the user has
/// attached to the J-class carrier's UART header — which is exactly
/// what we need for the "first observable signal" milestone before any
/// kernel-side TCU driver exists.
///
/// Layout: `Reset` is the first slot, `OutputString` the second; spec
/// guarantees stable ordering. We only call `output_string` here.
/// `TestString`, `QueryMode`, `SetMode`, `SetAttribute`, `ClearScreen`,
/// `SetCursorPosition`, `EnableCursor`, and the `Mode` pointer are
/// defined by the spec but unused — declaring the trailing fields would
/// require more spec types we don't need yet, so we deliberately stop
/// at the second fn pointer. Pointer arithmetic stays correct because
/// we never index past the declared end.
#[repr(C)]
pub struct SimpleTextOutputProtocol {
    pub reset: unsafe extern "efiapi" fn(this: *mut Self, extended_verification: bool) -> Status,
    pub output_string: unsafe extern "efiapi" fn(this: *mut Self, string: *const u16) -> Status,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtb_guid_bytes_match_spec_string() {
        // Spec string: b1b621d5-f19c-41a5-830b-d9152c69aae0
        // Little-endian first three fields, big-endian remainder.
        let g = EFI_DTB_TABLE_GUID;
        assert_eq!(g.a, 0xb1b6_21d5);
        assert_eq!(g.b, 0xf19c);
        assert_eq!(g.c, 0x41a5);
        assert_eq!(g.d, [0x83, 0x0b, 0xd9, 0x15, 0x2c, 0x69, 0xaa, 0xe0]);
    }

    #[test]
    fn status_success_is_zero() {
        assert_eq!(Status::SUCCESS.0, 0);
        assert!(Status::SUCCESS.is_success());
        assert!(!Status(1).is_success());
    }
}
