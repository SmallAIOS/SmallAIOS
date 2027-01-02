// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What UEFI knows about the PCIe port of the network chip, asked before
//! leaving it (OpenSpec `orin-ethernet-rtl8168-v1`, design D1 step 1). Only
//! in `pcie-probe` builds.
//!
//! Questions to the firmware's own services. None of them starts a driver,
//! connects a device or writes anything. One of them reaches the hardware:
//! UEFI reads configuration space for us, with an ordinary load that nobody
//! can catch. It made the same reads when it listed the device.
//!
//! The layouts are those of the UEFI specification 2.10, §14.2 (root bridge)
//! and §14.4 (device).

#![cfg(all(feature = "pcie-probe", target_os = "uefi"))]

use core::ffi::c_void;
use core::ptr::NonNull;

use smallaios_kernel::tegra234::pcie::{regions, Function, Region, CHIP};

use crate::pcie_probe::{line, put_bits, put_ids, show, show_region, Machine};
use crate::uart;
use crate::uefi::{BootServices, Guid, Handle, Status, SystemTable, SEARCH_BY_PROTOCOL};

/// `EFI_ACPI_20_TABLE_GUID`, the one NVIDIA's exit code looks for
/// (`gEfiAcpiTableGuid` in `PcieControllerDxe.c`), and the older one.
pub(crate) const ACPI_20: Guid = Guid {
    a: 0x8868_e871,
    b: 0xe4f1,
    c: 0x11d3,
    d: [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81],
};
const ACPI_10: Guid = Guid {
    a: 0xeb9d_2d30,
    b: 0x2d88,
    c: 0x11d3,
    d: [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
};

const ROOT_BRIDGE: Guid = Guid {
    a: 0x2f70_7ebb,
    b: 0x4a1a,
    c: 0x11d4,
    d: [0x9a, 0x38, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
};

/// The one field of `EFI_PCI_ROOT_BRIDGE_IO_PROTOCOL` of interest here.
#[repr(C)]
struct RootBridge {
    _before: [usize; 18],
    segment: u32,
}

const PCI_IO: Guid = Guid {
    a: 0x4cf5_b200,
    b: 0x68b8,
    c: 0x4ca5,
    d: [0x9e, 0xec, 0xb2, 0x3e, 0x3f, 0x50, 0x02, 0x9a],
};

/// `EfiPciIoWidthUint32`.
const WIDTH_32: u32 = 2;

/// `EFI_PCI_IO_PROTOCOL` up to what is used. The function that writes is
/// there as a number only, so it cannot be called.
#[repr(C)]
struct PciIo {
    _poll_and_access: [usize; 6],
    read_configuration: unsafe extern "efiapi" fn(
        this: *mut Self,
        width: u32,
        offset: u32,
        count: usize,
        buffer: *mut u32,
    ) -> Status,
    _write_configuration: usize,
    _memory: [usize; 6],
    location: unsafe extern "efiapi" fn(
        this: *mut Self,
        segment: *mut usize,
        bus: *mut usize,
        device: *mut usize,
        function: *mut usize,
    ) -> Status,
}

/// `EFI_SIMPLE_NETWORK_PROTOCOL_GUID`.
const NETWORK: Guid = Guid {
    a: 0xa198_32b9,
    b: 0xac25,
    c: 0x11d3,
    d: [0x9a, 0x2d, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
};

const DEVICE_PATH: Guid = Guid {
    a: 0x0957_6e91,
    b: 0x6d3f,
    c: 0x11d2,
    d: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(RootBridge, segment) == 144);
    assert!(offset_of!(PciIo, read_configuration) == 48);
    assert!(offset_of!(PciIo, location) == 112);
};

/// Ask, and print the answers. Returns whether UEFI lists the device right
/// behind the port: only then did it start the port.
///
/// # Safety
/// Boot services must be running.
pub(crate) unsafe fn ask(system_table: *const SystemTable, machine: &Machine) -> bool {
    let services = unsafe { &*(*system_table).boot_services };
    unsafe { show_acpi(system_table) };
    unsafe { show_root_bridges(services) };

    let (mut all, mut port, mut chip) = (0, false, None);
    for handle in unsafe { handles(services, &PCI_IO) } {
        let Some(device) = (unsafe { protocol::<PciIo>(services, handle, &PCI_IO) }) else {
            continue;
        };
        all += 1;
        let mut at = [usize::MAX; 4];
        let [a, b, c, d] = &mut at;
        let device = device.as_ptr();
        // SAFETY: the interface has this layout.
        let status = unsafe { ((*device).location)(device, a, b, c, d) };
        if !status.is_success() || at[0] != machine.segment as usize {
            continue;
        }
        unsafe { show_device(device, &at) };
        let is = |f: Function| at[1..] == [f.0 as usize, f.1 as usize, f.2 as usize];
        port |= is(machine.port);
        if is(CHIP) {
            chip = Some(handle);
        }
    }
    uart::puts("[pcie] UEFI lists ");
    uart::put_dec(all);
    uart::puts(" PCI devices in all segments; in ours the port: ");
    uart::puts(if port { "yes" } else { "no" });
    uart::puts(", a device behind it: ");
    uart::puts(if chip.is_some() { "yes\n" } else { "none\n" });
    if let Some(chip) = chip {
        unsafe { show_network_services(services, chip) };
    }
    chip.is_some()
}

unsafe fn show_acpi(system_table: *const SystemTable) {
    let table = unsafe { &*system_table };
    let has = |wanted: &Guid| {
        (0..table.number_of_table_entries).any(|i| {
            // SAFETY: UEFI says there are this many entries.
            unsafe { (*table.configuration_table.add(i)).vendor_guid == *wanted }
        })
    };
    uart::puts("[pcie] ACPI table installed: ");
    uart::puts(if has(&ACPI_20) {
        "YES, so UEFI should leave its ports alone\n"
    } else {
        "no, so UEFI should switch its ports off\n"
    });
    if has(&ACPI_10) {
        line("there is an ACPI 1.0 table as well, which does not count");
    }
}

/// How many ACPI 2.0 entries UEFI's table has, and where the first points.
///
/// # Safety
/// `system_table` must be UEFI's. Works after leaving UEFI as well.
#[cfg(feature = "memory-watch")]
pub(crate) unsafe fn acpi_entries(system_table: *const SystemTable) -> (u64, *const c_void) {
    let (mut count, mut first) = (0, core::ptr::null());
    // SAFETY: as the caller promises. Nobody changes the table meanwhile, but
    // it may have changed since an earlier call.
    let table = unsafe { system_table.read_volatile() };
    for i in 0..table.number_of_table_entries {
        // SAFETY: UEFI says there are this many entries.
        let entry = unsafe { &*table.configuration_table.add(i) };
        if entry.vendor_guid == ACPI_20 {
            if count == 0 {
                first = entry.vendor_table;
            }
            count += 1;
        }
    }
    (count, first)
}

/// A port that was started has a root bridge, even with nothing behind it.
unsafe fn show_root_bridges(services: &BootServices) {
    uart::puts("[pcie] UEFI started the ports of segments:");
    let mut any = false;
    for handle in unsafe { handles(services, &ROOT_BRIDGE) } {
        if let Some(bridge) = unsafe { protocol::<RootBridge>(services, handle, &ROOT_BRIDGE) } {
            uart::puts(" ");
            // SAFETY: the interface has this layout.
            uart::put_dec(unsafe { (*bridge.as_ptr()).segment } as u64);
            any = true;
        }
    }
    uart::puts(if any { "\n" } else { " none\n" });
}

unsafe fn show_device(device: *mut PciIo, at: &[usize; 4]) {
    let put_place = || {
        for (i, number) in at.iter().enumerate() {
            uart::puts(["", ":", ":", "."][i]);
            uart::put_dec(*number as u64);
        }
    };
    uart::puts(">> [pcie] UEFI reads the configuration space of ");
    put_place();
    uart::puts("\n");
    uart::flush();
    let mut words = [0u32; 16];
    // SAFETY: the interface has this layout, and there is room for 16 words.
    let status = unsafe {
        ((*device).read_configuration)(device, WIDTH_32, 0, words.len(), words.as_mut_ptr())
    };
    uart::puts("[pcie] UEFI lists ");
    put_place();
    if !status.is_success() {
        show(" configuration space not readable, status", status.0 as u64);
        uart::puts("\n");
        return;
    }
    uart::puts(" ");
    put_ids(words[0]);
    uart::puts(" class 0x");
    put_bits(words[2] >> 8, 24);
    uart::puts(" command 0x");
    put_bits(words[1] & 0xFFFF, 16);
    uart::puts("\n");
    // A bridge has two address registers.
    let mut registers = [0u32; 6];
    let count = if words[3] >> 16 & 0x7F == 0 { 6 } else { 2 };
    registers[..count].copy_from_slice(&words[4..4 + count]);
    for (i, region) in regions(&registers).into_iter().enumerate() {
        if !matches!(region, Region::Unused | Region::Upper) {
            show_region(i, region);
        }
    }
}

/// Whether one of UEFI's network services sits on this device: its device
/// path then begins with that of the device. The rest of such a path holds
/// the MAC address, so none is printed.
unsafe fn show_network_services(services: &BootServices, chip: Handle) {
    let path = |handle| unsafe {
        protocol::<u8>(services, handle, &DEVICE_PATH).and_then(|path| path_bytes(path.as_ptr()))
    };
    let (mut all, mut ours) = (0, 0);
    let chip = path(chip);
    for handle in unsafe { handles(services, &NETWORK) } {
        all += 1;
        if let (Some(chip), Some(service)) = (chip, path(handle)) {
            ours += service.starts_with(chip) as u64;
        }
    }
    uart::puts("[pcie] UEFI's network services: ");
    uart::put_dec(all);
    uart::puts(", on this device: ");
    uart::put_dec(ours);
    uart::puts(if chip.is_some() {
        "\n"
    } else {
        " (it has no device path, so this is not known)\n"
    });
    #[cfg(feature = "memory-watch")]
    unsafe {
        show_layer(services, chip)
    };
}

/// Say whether the chip's driver sits under EDK2's own network layer
/// (`SnpDxe`). That one tells the driver to shut the device down when UEFI
/// ends; a driver without it has to see to that by itself.
#[cfg(feature = "memory-watch")]
unsafe fn show_layer(services: &BootServices, chip: Option<&[u8]>) {
    /// `gEfiNetworkInterfaceIdentifierProtocolGuid_31`.
    const DRIVER: Guid = Guid {
        a: 0x1ace_d566,
        b: 0x76ed,
        c: 0x4218,
        d: [0xbc, 0x81, 0x76, 0x7f, 0x1f, 0x97, 0x7a, 0x89],
    };
    let mut ours = 0;
    for handle in unsafe { handles(services, &DRIVER) } {
        let path = unsafe {
            protocol::<u8>(services, handle, &DEVICE_PATH)
                .and_then(|path| path_bytes(path.as_ptr()))
        };
        if let (Some(chip), Some(driver)) = (chip, path) {
            ours += driver.starts_with(chip) as u64;
        }
    }
    uart::puts("[watch] drivers on this device that EDK2's network layer stops when UEFI ends: ");
    uart::put_dec(ours);
    uart::puts("\n");
}

/// A device path without its end mark. `None` if it does not end.
unsafe fn path_bytes(path: *const u8) -> Option<&'static [u8]> {
    const END: u8 = 0x7F;
    const MOST: usize = 4096;
    let mut length = 0;
    while length < MOST {
        // SAFETY: a device path is a row of nodes, each with its type and its
        // length in the first four bytes, up to one of type "end".
        let node = unsafe { core::slice::from_raw_parts(path.add(length), 4) };
        if node[0] & 0x7F == END {
            return Some(unsafe { core::slice::from_raw_parts(path, length) });
        }
        let step = u16::from_le_bytes([node[2], node[3]]) as usize;
        if step < 4 {
            return None;
        }
        length += step;
    }
    None
}

/// All handles with a protocol. The list is UEFI's memory and goes with it.
unsafe fn handles(services: &BootServices, wanted: &Guid) -> impl Iterator<Item = Handle> + use<> {
    let mut count = 0usize;
    let mut list: *mut Handle = core::ptr::null_mut();
    let status = unsafe {
        (services.locate_handle_buffer)(
            SEARCH_BY_PROTOCOL,
            wanted,
            core::ptr::null(),
            &mut count,
            &mut list,
        )
    };
    if !status.is_success() || list.is_null() {
        count = 0;
    }
    // SAFETY: UEFI filled the list with this many.
    (0..count).map(move |i| unsafe { *list.add(i) })
}

unsafe fn protocol<T>(
    services: &BootServices,
    handle: Handle,
    wanted: &Guid,
) -> Option<NonNull<T>> {
    // None is the null pointer, so UEFI can fill this in.
    let mut found: Option<NonNull<c_void>> = None;
    let status = unsafe { (services.handle_protocol)(handle, wanted, (&raw mut found).cast()) };
    found.filter(|_| status.is_success()).map(NonNull::cast)
}
