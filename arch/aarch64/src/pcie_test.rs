// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Lets the PCIe probe run against QEMU's own PCI
//! Express host bridge.
//!
//! Real there: UEFI's answers, configuration space of a root port and the
//! device behind it, and the faults. Pretended: what the port's control block
//! and the SMMU hold, and the power controller. Flags in the device tree, as
//! in `cooling_test.rs`:
//!
//! | Flag | Effect |
//! |---|---|
//! | `pcie-clock-off`, `pcie-power-off`, `pcie-refuses`, `pcie-silent` | that answer of the power controller |
//! | `pcie-dead` | the port's control block faults after leaving UEFI |
//! | `pcie-dead-early` | the port's configuration space faults before |
//! | `pcie-unmapped` | the control block is not mapped |
//! | `pcie-not-device` | the control block's start is mapped as it should be, its first register to be read is in ordinary memory |
//! | `pcie-ecam-off` | the control block no longer offers configuration space |
//! | `pcie-control-down` | the control block says that the link is down |
//! | `pcie-link-down` | the port says that its link is not active, before and after leaving UEFI |
//! | `pcie-memory` | the device's memory access is on, as if it had a driver |
//! | `pcie-abort`, `pcie-abort-late` | an abort is pending when the kernel enters EL1; with `late` nobody looks for it before the first read of the probe, or of the memory watch |
//! | `pcie-unmarked` | an ordinary read of an address that faults |
//! | `pcie-spoil` | a word of the memory pattern changes |
//! | `pcie-running` | with `pcie-memory`: the chip's receiver and transmitter are on, as if UEFI had left them so |
//! | `watch-spoil` | with `memory-watch`: a word of UEFI's old memory changes while the probe runs |
//! | `watch-soon` | the last look comes after 15 seconds |
//! | `keep-there` | with `pcie-keep`: somebody else has installed an ACPI entry |
//! | `keep-refused` | UEFI refuses to install ours |
//! | `net-not-known` | with `orin-net`: no exception for a chip without a PCI Express capability |
//! | `net-stuck` | writes to the chip's PCI command go nowhere |
//! | `net-unleash` | when the driver has stopped, the chip may use memory again; then `panic@net` or `brk@net` |
//! | `net-hangs` | the last write to the chip's PCI command never ends, as on a port that is dead |
//! | `exit-twice` | UEFI refuses the first try to leave it |

#![cfg(all(feature = "pcie-probe-test", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use smallaios_kernel::tegra234::pcie::{self, Function, Model, Window};

use crate::cooling_test::has;
use crate::marked_read::{self, NoAnswer, Width};
use crate::pcie_probe::{line, Machine};
use crate::uart;

/// QEMU's general purpose pins: registers that answer at any offset. The
/// firmware leaves them alone.
const PINS: u64 = 0x0903_0000;
/// Its identification, of which every register holds a byte.
const PINS_ID: (u64, u32) = (PINS + 0xFE0, 0x61);
/// Mapped by the firmware as device memory, and nothing is there.
const NOTHING: u64 = 0x0B00_0000;

pub(crate) const MACHINE: Machine = Machine {
    segment: 0,
    control: PINS,
    ecam: 0x40_1000_0000,
    smmu: 0x0900_0000,
    window: Window {
        cpu: 0x1000_0000,
        bus: 0x1000_0000,
        size: 0x2EFF_0000,
    },
    // An older relative of the board's chip: the registers the probe reads
    // are at the same offsets, except the PHY status.
    model: Model {
        vendor: 0x10EC,
        device: 0x8139,
        memory: &[(1, 0x100)],
        registers: 1,
    },
    port: Function(0, 1, 0),
};

/// The root port is not at 0:0.0 here, where QEMU has its host bridge.
pub(crate) fn place(offset: u32) -> u32 {
    if offset < 1 << 20 {
        offset + (1 << 15)
    } else {
        offset
    }
}

static LEFT_UEFI: AtomicBool = AtomicBool::new(false);

pub(crate) fn divert(address: u64) -> u64 {
    let late = LEFT_UEFI.load(Relaxed);
    let is_control = address & !0xFFF == MACHINE.control;
    if late && is_control && has("pcie-dead") || !late && has("pcie-dead-early") {
        NOTHING
    } else {
        address
    }
}

/// The address whose mapping is looked at instead.
pub(crate) fn page(address: u64) -> u64 {
    /// Above everything that QEMU has at these addresses.
    const UNMAPPED: u64 = 0x60_0000_0000;
    const RAM: u64 = 0x4800_0000;
    const CONTROL: u64 = MACHINE.control;
    const FIRST: u64 = CONTROL + pcie::CONTROL_LINK_STATUS;
    match address {
        CONTROL if has("pcie-unmapped") => UNMAPPED,
        FIRST if has("pcie-not-device") => RAM,
        _ => address,
    }
}

/// The link's state in the configuration space of QEMU's root port: its PCI
/// Express capability is at 0x54.
const PORT_LINK: u64 = MACHINE.ecam + (1 << 15) + 0x54 + 0x10;

/// What the blocks that QEMU does not have would hold.
pub(crate) fn replace(address: u64, value: u32) -> u32 {
    const CONTROL: u64 = MACHINE.control;
    match address.wrapping_sub(CONTROL) {
        pcie::CONTROL_LINK_STATUS => !has("pcie-control-down") as u32,
        pcie::CONTROL_DEBUG => 0x11 << 3,
        pcie::CONTROL_ECAM_LOW => MACHINE.ecam as u32,
        pcie::CONTROL_ECAM_HIGH => (MACHINE.ecam >> 32) as u32,
        pcie::CONTROL_ECAM_CONFIG => (!has("pcie-ecam-off") as u32) << 31,
        _ if address == PORT_LINK && has("pcie-link-down") => value & !(1 << 29),
        _ if address == MACHINE.smmu => 1 << 10,
        _ => value,
    }
}

pub(crate) fn before_exit() {
    line("TEST: a stand-in for the control block, the SMMU and the power controller");
    try_marked_reads();
    if has("pcie-memory") {
        // What a driver of UEFI would do. The probe itself cannot write.
        let command = (MACHINE.ecam + (1 << 20) + 4) as *mut u32;
        // SAFETY: the command register of QEMU's device.
        unsafe { command.write_volatile(command.read_volatile() & 0xFFFF | 0b10) };
        if has("net-stuck") {
            // SAFETY: as above. Bus mastering too, as on the board.
            unsafe { command.write_volatile(command.read_volatile() & 0xFFFF | 0b100) };
        }
        if has("pcie-running") {
            // SAFETY: as above. Its second address register, whose bus
            // addresses are the CPU's, and the command register there.
            unsafe {
                let registers = command.add(4).read_volatile() & !0xF;
                let running = registers as u64 + pcie::COMMAND_8;
                (running as *mut u8).write_volatile(0xC)
            };
        }
    }
}

pub(crate) fn after_exit() {
    LEFT_UEFI.store(true, Relaxed);
    // Without touching an abort that is there already.
    if !has("pcie-abort") && !has("pcie-abort-late") {
        try_marked_reads();
    }
    if has("pcie-unmarked") {
        line("TEST: an ordinary read where nothing is");
        uart::flush();
        // SAFETY: it is not. This must end in the kernel's fault report.
        unsafe { core::ptr::read_volatile(NOTHING as *const u32) };
        line("TEST FAILED: it went on");
    }
}

fn try_marked_reads() {
    let (address, wanted) = PINS_ID;
    // SAFETY: QEMU's devices, and an address made for this.
    let (word, byte, nothing, again) = unsafe {
        (
            marked_read::read(address, Width::Word),
            marked_read::read(address, Width::Byte),
            marked_read::read(NOTHING, Width::Word),
            marked_read::read(address, Width::Word),
        )
    };
    let is_right = |answer| matches!(answer, Ok(value) if value == wanted);
    // Exception class 0x25: a data abort at the same level.
    let is_fault = matches!(nothing, Err(NoAnswer::Fault { syndrome, address })
        if syndrome >> 26 == 0x25 && address == NOTHING);
    uart::puts("[pcie] TEST: marked reads at EL");
    uart::put_dec(crate::interrupts::current_el());
    uart::puts(if is_right(word) && is_right(byte) {
        ", good address: its value"
    } else {
        ", good address: WRONG"
    });
    uart::puts(if is_fault {
        ", bad address: no answer"
    } else {
        ", bad address: WRONG"
    });
    uart::puts(if is_right(again) {
        ", and goes on\n"
    } else {
        ", and then WRONG\n"
    });
}

pub(crate) fn hides_old_abort() -> bool {
    LEFT_UEFI.load(Relaxed) && has("pcie-abort-late")
}

/// The memory watch looks before [`after_exit`] runs.
#[cfg(feature = "memory-watch")]
pub(crate) fn hides_abort_from_watch() -> bool {
    has("pcie-abort-late")
}

/// Bits for `HCR_EL2`: route aborts to EL2, and make a virtual one pending at
/// EL1 (`AMO` and `VSE`).
pub(crate) fn pending_abort() -> u64 {
    if has("pcie-abort") || has("pcie-abort-late") {
        1 << 5 | 1 << 8
    } else {
        0
    }
}

pub(crate) fn spoil(pattern: u64) {
    if has("pcie-spoil") {
        // SAFETY: the probe's own memory.
        unsafe { ((pattern + 0x12_3450) as *mut u64).write_volatile(0) };
    }
}

/// A wrong key for the first try, as if the memory map had changed.
pub(crate) fn map_key(key: usize) -> usize {
    static TRIED: AtomicBool = AtomicBool::new(false);
    if TRIED.swap(true, Relaxed) || !has("exit-twice") {
        return key;
    }
    // Our own console, so this allocates nothing.
    line("TEST: a wrong key for the first try to leave UEFI");
    !key
}

/// Change one word in the last page of UEFI's largest old data block.
#[cfg(feature = "memory-watch")]
pub(crate) fn spoil_old_memory(when: &str) {
    const BOOT_DATA: u32 = 4;
    if when != "while the probe ran" || !has("watch-spoil") {
        return;
    }
    let largest = crate::boot_uefi::final_memory_map()
        .filter(|(kind, ..)| *kind == BOOT_DATA)
        .max_by_key(|(.., pages)| *pages);
    if let Some((_, start, pages)) = largest {
        let address = start + pages * 4096 - 8;
        crate::pcie_probe::show("[pcie] TEST: writing to UEFI's old memory @", address);
        uart::puts("\n");
        // SAFETY: nobody uses UEFI's old data any more, except the stack and
        // the page tables, which are not in the last page of that block.
        unsafe {
            let word = address as *mut u64;
            word.write_volatile(!word.read_volatile())
        };
    }
}

/// Somebody else's entry. Points to nothing that anyone may follow.
#[cfg(feature = "pcie-keep")]
pub(crate) unsafe fn before_install(system_table: *const crate::uefi::SystemTable) {
    static OTHER: [u8; 64] = [0; 64];
    if has("keep-there") {
        let services = unsafe { &*(*system_table).boot_services };
        // SAFETY: boot services are running.
        let status = unsafe {
            (services.install_configuration_table)(
                &crate::pcie_firmware::ACPI_20,
                OTHER.as_ptr().cast(),
            )
        };
        line(if status.is_success() {
            "TEST: an ACPI entry of somebody else"
        } else {
            "TEST FAILED: no ACPI entry of somebody else"
        });
    }
}

/// Without a kind UEFI refuses to install a table.
#[cfg(feature = "pcie-keep")]
pub(crate) fn kind_of_table(kind: *const crate::uefi::Guid) -> *const crate::uefi::Guid {
    if has("keep-refused") {
        core::ptr::null()
    } else {
        kind
    }
}

/// The power controller's answers: error and first word. `None` if the
/// question is another one, `Some(None)` for silence.
pub(crate) fn answer(number: u32, first: u32, second: u32) -> Option<Option<(i32, u32)>> {
    let value = match (number, first, second) {
        (22, 0x0600_00AC, _) => !has("pcie-clock-off") as u32,
        (66, 2, 13) => !has("pcie-power-off") as u32,
        _ => return None,
    };
    Some(if has("pcie-silent") {
        None
    } else if has("pcie-refuses") {
        Some((-22, 0))
    } else {
        Some((0, value))
    })
}
