// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bring-up probe for fan, temperature and screen on Tegra234 (OpenSpec
//! `orin-thermal-fan-v1`, task group 1). Only in `thermal-probe` builds.
//!
//! It answers the questions the fan driver depends on, and changes nothing:
//! it reads registers, asks the MMU, reads the device tree, and with
//! `thermal-probe-bpmp` asks the power controller through UEFI.
//!
//! Rules it keeps:
//! - Nothing happens unless the device tree says `nvidia,tegra234`.
//! - A register is read only if the MMU maps its page at its own address as
//!   writable Device memory, and only after a `>>` line went out. If the
//!   board stops, that line names the culprit.
//! - The fan controller is read only while UEFI still has its clock on.
//!   [`after_exit`] never touches it: reading a block without a clock may
//!   hang the chip.

#![cfg(all(feature = "thermal-probe", target_os = "uefi"))]

use core::arch::asm;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::boot_uefi::dtb_blob;
use crate::uart;
use crate::uefi::{
    BootServices, GraphicsOutput, Handle, SystemTable, GRAPHICS_OUTPUT_GUID, SEARCH_BY_PROTOCOL,
};
use smallaios_kernel::fdt::{Fdt, Node};
use smallaios_kernel::tegra234 as soc;

/// Shared memory with the BPMP: we send in the first page and receive in
/// the second. From the device tree in Linux v6.12; checked against this
/// board's own tree before use.
const BPMP_TX: u64 = 0x4007_0000;
const BPMP_RX: u64 = 0x4007_1000;
/// The block of doorbells between the CPU and the BPMP.
const HSP: u64 = 0x03C0_0000;
const HSP_SIZE: usize = 0xA_0000;
/// Published only for the previous chip; the probe computes it.
const HSP_DOORBELLS_EXPECTED: u64 = 0x03C9_0000;
/// The fan's PWM controller and its speed signal.
#[cfg(feature = "tegra234")]
const PWM3: u64 = 0x032A_0000;
/// QEMU has no such controller. Its clock chip stands in, so that CI and
/// local tests make one successful register read.
#[cfg(not(feature = "tegra234"))]
const PWM3: u64 = 0x0901_0000;
const TACH0: u64 = 0x039C_0000;
/// Pin settings: fan PWM output and fan speed input.
const PIN_PWM: u64 = 0x0243_D098;
const PIN_TACH: u64 = 0x0243_0050;

const PAGES: [(&str, u64); 8] = [
    ("bpmp-tx", BPMP_TX),
    ("bpmp-rx", BPMP_RX),
    ("hsp", HSP),
    ("hsp-doorbells", HSP_DOORBELLS_EXPECTED),
    ("pwm3", PWM3),
    ("tach0", TACH0),
    ("pin-pwm", PIN_PWM),
    ("pin-tach", PIN_TACH),
];

/// How long to wait so that someone can look at the fan, in seconds.
const LOOK_SECONDS: u64 = 10;

/// The framebuffer found before leaving UEFI, for the second look.
static FB_BASE: AtomicU64 = AtomicU64::new(0);
static FB_SIZE: AtomicU64 = AtomicU64::new(0);

/// Everything that needs UEFI, or needs the clocks it keeps on.
///
/// # Safety
/// Boot services must be running, the console must be our own, and `dtb`
/// must be null or the device tree UEFI published.
pub unsafe fn before_exit(system_table: *const SystemTable, dtb: *const c_void) {
    line("before leaving UEFI (reads only)");
    let Some(fdt) = (unsafe { tegra234_tree(dtb) }) else {
        return;
    };
    let bs = unsafe { &*(*system_table).boot_services };

    let bpmp = show_bpmp_node(&fdt);
    show_fan_nodes(&fdt);
    show_framebuffer_nodes(&fdt);
    unsafe { show_graphics_outputs(bs) };
    show_pages();

    read_hsp();
    read("PWM3 control (expect 0x80800000, half speed)", PWM3);
    read("pin setting, fan PWM", PIN_PWM);
    read("pin setting, fan speed", PIN_TACH);

    #[cfg(feature = "thermal-probe-bpmp")]
    unsafe {
        ask_bpmp(bs, bpmp.and_then(|n| n.phandle()))
    };
    #[cfg(not(feature = "thermal-probe-bpmp"))]
    {
        let _ = bpmp;
        line("BPMP questions left out of this build");
    }

    line("LOOK AT THE FAN NOW: it should be turning. It should stop after the countdown");
    for left in (1..=LOOK_SECONDS).rev() {
        uart::puts("[probe] ");
        uart::put_dec(left);
        uart::puts("\n");
        wait_one_second();
    }
}

/// What is left once UEFI is gone. Does not touch the fan controller.
///
/// # Safety
/// Boot services must be gone, the exception vectors installed, and `dtb`
/// must be null or the device tree UEFI published.
pub unsafe fn after_exit(dtb: *const c_void) {
    line("after leaving UEFI (reads only)");
    let Some(fdt) = (unsafe { tegra234_tree(dtb) }) else {
        return;
    };
    show_pages();
    if bpmp_pages_match(&fdt) {
        for (name, page) in [("we send", BPMP_TX), ("we receive", BPMP_RX)] {
            uart::puts("[probe] channel 0, page where ");
            uart::puts(name);
            uart::puts("\n");
            read("  write count", page);
            read("  state (0 established, 1 sync, 2 ack)", page + 4);
            read("  read count", page + 0x40);
        }
    } else {
        line("channel headers not read: the device tree gives other addresses");
    }
    read_hsp();
    line("TAKE A PHOTO OF THE SCREEN NOW, and another at heartbeat 30");
    line("done");
}

/// The device tree, if it describes the chip these addresses belong to.
unsafe fn tegra234_tree(dtb: *const c_void) -> Option<Fdt<'static>> {
    let fdt = unsafe { dtb_blob(dtb) }.and_then(Fdt::new).filter(|fdt| {
        fdt.root()
            .is_some_and(|r| r.is_compatible("nvidia,tegra234"))
    });
    if fdt.is_none() {
        line("not a Tegra234: nothing read");
    }
    fdt
}

// ─── Device tree ─────────────────────────────────────────────────────────────

fn show_bpmp_node<'a>(fdt: &Fdt<'a>) -> Option<Node<'a>> {
    let node = fdt.by_compatible("nvidia,tegra234-bpmp");
    let Some(bpmp) = node else {
        line("no bpmp node");
        return None;
    };
    show_node("bpmp node", &bpmp);
    for index in 0..2 {
        show_reference(fdt, &bpmp, "shmem", index);
    }
    show_reference(fdt, &bpmp, "memory-region", 0);
    show_cells(&bpmp, "mboxes");
    line(if bpmp_pages_match(fdt) {
        "shared memory is where we expect it"
    } else {
        "WARN: shared memory is NOT where we expect it"
    });
    node
}

/// Whether this board's tree gives the two addresses in this file.
fn bpmp_pages_match(fdt: &Fdt) -> bool {
    let page = |index| {
        let bpmp = fdt.by_compatible("nvidia,tegra234-bpmp")?;
        fdt.by_phandle(bpmp.cell("shmem", index)?)?.address(0)
    };
    page(0).is_some_and(|(a, _)| a == BPMP_TX) && page(1).is_some_and(|(a, _)| a == BPMP_RX)
}

fn show_fan_nodes(fdt: &Fdt) {
    if let Some(fan) = fdt.by_compatible("pwm-fan") {
        show_node("fan node", &fan);
        show_reference(fdt, &fan, "pwms", 0);
        show_cells(&fan, "pwms");
        show_cells(&fan, "cooling-levels");
    } else {
        line("no fan node");
    }
    match fdt.by_compatible("nvidia,pwm-tegra234-tachometer") {
        Some(tach) => show_node("fan speed node", &tach),
        None => line("no fan speed node"),
    }
}

fn show_framebuffer_nodes(fdt: &Fdt) {
    let mut found = 0;
    // `find` visits every node; never accepting one lists them all.
    fdt.find(|node| {
        if node.is_compatible("simple-framebuffer") {
            found += 1;
            show_node("framebuffer node", node);
            for name in ["width", "height", "stride"] {
                show_cells(node, name);
            }
            uart::puts("[probe]   format=");
            put_text(node.property("format").unwrap_or(b"?"));
            uart::puts("\n");
            show_reference(fdt, node, "memory-region", 0);
            // On the J4012 this is the only source of the address: the
            // graphics outputs report none.
            let region = node
                .cell("memory-region", 0)
                .and_then(|phandle| fdt.by_phandle(phandle))
                .and_then(|region| region.address(0));
            if let (true, Some((base, size))) = (node.is_enabled(), region) {
                FB_BASE.store(base, Ordering::Relaxed);
                FB_SIZE.store(size, Ordering::Relaxed);
            }
        }
        false
    });
    if found == 0 {
        line("no framebuffer node");
    }
}

/// A node's name, status, phandle and address.
fn show_node(what: &str, node: &Node) {
    uart::puts("[probe] ");
    uart::puts(what);
    uart::puts(" ");
    put_text(node.name());
    uart::puts(if node.is_enabled() {
        " enabled"
    } else {
        " DISABLED"
    });
    if let Some(p) = node.phandle() {
        show(" phandle", p as u64);
    }
    if let Some((address, size)) = node.address(0) {
        show(" address", address);
        show(" size", size);
    }
    uart::puts("\n");
}

/// The node that entry `index` of a property points to.
fn show_reference(fdt: &Fdt, node: &Node, property: &str, index: usize) {
    let Some(phandle) = node.cell(property, index) else {
        return;
    };
    match fdt.by_phandle(phandle) {
        Some(target) => {
            uart::puts("[probe]   ");
            uart::puts(property);
            uart::puts(" ->\n");
            show_node("   ", &target);
        }
        None => {
            uart::puts("[probe]   ");
            uart::puts(property);
            show(" -> nothing has phandle", phandle as u64);
            uart::puts("\n");
        }
    }
}

/// A property's first cells, as they are.
fn show_cells(node: &Node, property: &str) {
    const MOST: usize = 12;
    if node.property(property).is_none() {
        return;
    }
    uart::puts("[probe]   ");
    uart::puts(property);
    uart::puts("=");
    for index in 0..MOST {
        let Some(cell) = node.cell(property, index) else {
            break;
        };
        uart::puts(" 0x");
        uart::put_hex(cell as u64);
    }
    uart::puts("\n");
}

// ─── Screen ──────────────────────────────────────────────────────────────────

/// Every graphics output, because the one behind the console may be virtual
/// and then has no framebuffer address.
unsafe fn show_graphics_outputs(bs: &BootServices) {
    let mut count = 0usize;
    let mut handles: *mut Handle = core::ptr::null_mut();
    let status = unsafe {
        (bs.locate_handle_buffer)(
            SEARCH_BY_PROTOCOL,
            &GRAPHICS_OUTPUT_GUID,
            core::ptr::null(),
            &mut count,
            &mut handles,
        )
    };
    if !status.is_success() || handles.is_null() {
        line("no graphics output");
        return;
    }
    for i in 0..count {
        let mut interface: *mut c_void = core::ptr::null_mut();
        // SAFETY: UEFI filled `handles` with `count` handles. The buffer is
        // UEFI's memory and disappears with it.
        let status =
            unsafe { (bs.handle_protocol)(*handles.add(i), &GRAPHICS_OUTPUT_GUID, &mut interface) };
        uart::puts("[probe] graphics output ");
        uart::put_dec(i as u64);
        if !status.is_success() || interface.is_null() {
            uart::puts(": not available\n");
            continue;
        }
        // SAFETY: the interface has this layout (UEFI 2.10 §12.9).
        let mode = unsafe { (*(interface as *const GraphicsOutput)).mode };
        if mode.is_null() || unsafe { (*mode).info }.is_null() {
            uart::puts(": no mode set\n");
            continue;
        }
        let (mode, info) = unsafe { (&*mode, &*(*mode).info) };
        uart::puts(": ");
        uart::put_dec(info.width as u64);
        uart::puts("x");
        uart::put_dec(info.height as u64);
        uart::puts(" pixels_per_line=");
        uart::put_dec(info.pixels_per_scan_line as u64);
        uart::puts(" format=");
        uart::put_dec(info.pixel_format as u64);
        show(" base", mode.frame_buffer_base);
        show(" size", mode.frame_buffer_size as u64);
        uart::puts("\n");
        if FB_SIZE.load(Ordering::Relaxed) == 0 && mode.frame_buffer_base != 0 {
            FB_BASE.store(mode.frame_buffer_base, Ordering::Relaxed);
            FB_SIZE.store(mode.frame_buffer_size as u64, Ordering::Relaxed);
        }
    }
}

// ─── MMU ─────────────────────────────────────────────────────────────────────

/// How the MMU would translate a write, as `PAR_EL1` reports it. Makes no
/// access, so it cannot fault.
fn translate(va: u64) -> u64 {
    let par: u64;
    // SAFETY: address translation instructions only write PAR_EL1. The EL2
    // form is used only at EL2, where it is defined.
    unsafe {
        if crate::interrupts::current_el() == 2 {
            asm!("at s1e2w, {}", in(reg) va, options(nostack, preserves_flags));
        } else {
            asm!("at s1e1w, {}", in(reg) va, options(nostack, preserves_flags));
        }
        asm!("isb", "mrs {}, par_el1", out(reg) par, options(nostack, preserves_flags));
    }
    par
}

/// Whether `par` says `va` is mapped at its own address as Device memory.
const fn is_device(par: u64, va: u64) -> bool {
    const PAGE: u64 = 0x000F_FFFF_FFFF_F000;
    par & 1 == 0 && par & PAGE == va & PAGE && par >> 60 == 0
}

const _: () = {
    assert!(is_device(PWM3, PWM3));
    assert!(is_device(0x0400_0000_0243_D000, PIN_PWM));
    assert!(!is_device(0x032A_0001, 0x032A_0000)); // faults
    assert!(!is_device(0x032B_0000, 0x032A_0000)); // elsewhere
    assert!(!is_device(0xFF00_0000_032A_0000, 0x032A_0000)); // cached
    assert!(!is_device(0x4400_0000_032A_0000, 0x032A_0000)); // normal
};

fn show_translation(name: &str, va: u64) {
    let par = translate(va);
    uart::puts("[probe] mmu ");
    uart::puts(name);
    show(" va", va);
    show(" par", par);
    uart::puts(match (par & 1, is_device(par, va), par >> 56) {
        (1, ..) => " NOT MAPPED\n",
        (_, true, _) => " device\n",
        (_, _, 0x44) => " normal, not cached\n",
        (_, _, 0xFF) => " normal, cached\n",
        _ => " other\n",
    });
}

fn show_pages() {
    for (name, va) in PAGES {
        show_translation(name, va);
    }
    let (base, size) = (
        FB_BASE.load(Ordering::Relaxed),
        FB_SIZE.load(Ordering::Relaxed),
    );
    if let Some(end) = base.checked_add(size).filter(|_| size != 0) {
        show_translation("screen, first page", base);
        show_translation("screen, middle page", base + size / 2);
        show_translation("screen, last page", end - 4);
    }
}

// ─── Registers ───────────────────────────────────────────────────────────────

/// Read one 32-bit register and print it. `None` if its page is not usable.
fn read(what: &str, address: u64) -> Option<u32> {
    uart::puts(">> [probe] ");
    uart::puts(what);
    show(" @", address);
    if !is_device(translate(address), address) || !address.is_multiple_of(4) {
        uart::puts(" SKIPPED: not usable device memory\n");
        return None;
    }
    uart::flush();
    // SAFETY: the machine is a Tegra234 and the page is Device memory. The
    // registers read here have no read side effects.
    let value = unsafe { core::ptr::read_volatile(address as *const u32) };
    show(" value", value as u64);
    uart::puts("\n");
    Some(value)
}

fn read_hsp() {
    let Some(dimensions) = read("HSP dimensions", HSP + soc::HSP_DIMENSIONING as u64) else {
        return;
    };
    let Some(offset) = soc::hsp_doorbell_offset(dimensions, soc::HSP_DOORBELL_BPMP, HSP_SIZE)
    else {
        line("no BPMP doorbell in these dimensions");
        return;
    };
    let doorbell = HSP + offset as u64;
    uart::puts("[probe] BPMP doorbell");
    show(" @", doorbell);
    uart::puts(if doorbell & !0xFFFF == HSP_DOORBELLS_EXPECTED {
        " as expected\n"
    } else {
        " NOT where expected\n"
    });
    if let Some(enable) = read(
        "BPMP doorbell enable",
        doorbell + soc::HSP_DOORBELL_ENABLE as u64,
    ) {
        line(if enable & soc::HSP_ENABLE_CPU != 0 {
            "the CPU may ring the BPMP"
        } else {
            "the CPU may NOT ring the BPMP"
        });
    }
}

// ─── Asking the BPMP through UEFI ────────────────────────────────────────────

/// Questions only: none of these messages changes a setting. The call has
/// no time limit, so this is the last thing before the countdown.
#[cfg(feature = "thermal-probe-bpmp")]
unsafe fn ask_bpmp(bs: &BootServices, phandle: Option<u32>) {
    use crate::uefi::{BpmpIpc, BPMP_IPC_GUID};

    let Some(phandle) = phandle else {
        line("BPMP not asked: its node has no phandle");
        return;
    };
    let mut interface: *mut c_void = core::ptr::null_mut();
    let status = unsafe { (bs.locate_protocol)(&BPMP_IPC_GUID, core::ptr::null(), &mut interface) };
    #[cfg(not(feature = "tegra234"))]
    if interface.is_null() {
        line("QEMU TEST: a stand-in answers for the BPMP");
        interface = (&raw mut fake_bpmp::SERVICE) as *mut c_void;
    }
    if interface.is_null() || !(status.is_success() || cfg!(not(feature = "tegra234"))) {
        line("BPMP not asked: UEFI does not offer the service");
        return;
    }
    let ipc = interface as *mut BpmpIpc;

    // The answer's first two words, or `None` after printing the error.
    let ask = |what: &str, message: u32, tx: &[u32], rx_words: usize| -> Option<[u32; 2]> {
        uart::puts(">> [probe] ask BPMP: ");
        uart::puts(what);
        uart::flush();
        let mut rx = [0u32; 2];
        let mut error = 0i32;
        // SAFETY: the interface has this layout, and both buffers are as
        // long as stated.
        let status = unsafe {
            ((*ipc).communicate)(
                ipc,
                core::ptr::null_mut(),
                phandle,
                message,
                tx.as_ptr() as *const c_void,
                core::mem::size_of_val(tx),
                rx.as_mut_ptr() as *mut c_void,
                rx_words.min(rx.len()) * 4,
                &mut error,
            )
        };
        if !status.is_success() || error != 0 {
            show(" FAILED status", status.0 as u64);
            uart::puts(" error=");
            put_signed(error as i64);
            uart::puts("\n");
            return None;
        }
        uart::puts(" -> ");
        Some(rx)
    };

    const CHALLENGE: u32 = 0x1234_5678;
    if let Some([reply, _]) = ask("ping", soc::MRQ_PING, &[CHALLENGE], 1) {
        uart::puts(if reply == soc::ping_reply(CHALLENGE) {
            "right answer\n"
        } else {
            "WRONG ANSWER\n"
        });
    }
    if let Some([zones, _]) = ask(
        "number of temperature zones",
        soc::MRQ_THERMAL,
        &[soc::THERMAL_GET_NUM_ZONES],
        1,
    ) {
        uart::put_dec(zones as u64);
        uart::puts("\n");
    }
    for (what, command) in [
        ("temperature, 1/1000 C", soc::THERMAL_GET_TEMP),
        ("cut-off temperature, 1/1000 C", soc::THERMAL_GET_THERMTRIP),
    ] {
        if let Some([value, _]) = ask(what, soc::MRQ_THERMAL, &[command, soc::ZONE_TJ_MAX], 1) {
            put_signed(value as i32 as i64);
            uart::puts("\n");
        }
    }
    if let Some([low, high]) = ask(
        "fan clock rate, Hz",
        soc::MRQ_CLK,
        &[soc::clk_get_rate(soc::CLK_PWM3)],
        2,
    ) {
        put_signed(((high as u64) << 32 | low as u64) as i64);
        uart::puts("\n");
    }
}

/// Answers the probe's questions in QEMU, where there is no BPMP.
#[cfg(all(feature = "thermal-probe-bpmp", not(feature = "tegra234")))]
mod fake_bpmp {
    use super::*;
    use crate::uefi::{BpmpIpc, Status};

    pub static mut SERVICE: BpmpIpc = BpmpIpc { communicate };

    unsafe extern "efiapi" fn communicate(
        _this: *mut BpmpIpc,
        token: *mut c_void,
        phandle: u32,
        message: u32,
        tx: *const c_void,
        tx_size: usize,
        rx: *mut c_void,
        rx_size: usize,
        message_error: *mut i32,
    ) -> Status {
        // SAFETY: called only by `ask_bpmp`, with buffers of these sizes.
        let tx = unsafe { core::slice::from_raw_parts(tx as *const u32, tx_size / 4) };
        let rx = unsafe { core::slice::from_raw_parts_mut(rx as *mut u32, rx_size / 4) };
        let error = match (message, tx, rx) {
            _ if !token.is_null() || phandle != 0x9004 => -22,
            (soc::MRQ_PING, [challenge], [reply]) => {
                *reply = challenge << 1;
                0
            }
            (soc::MRQ_THERMAL, [soc::THERMAL_GET_NUM_ZONES], [reply]) => {
                *reply = 9;
                0
            }
            // Below zero, to see the sign survive.
            (soc::MRQ_THERMAL, [soc::THERMAL_GET_TEMP, soc::ZONE_TJ_MAX], [reply]) => {
                *reply = -1500i32 as u32;
                0
            }
            (soc::MRQ_CLK, [0x0100_006B], [low, high]) => {
                (*low, *high) = (19_200_000, 0);
                0
            }
            // The cut-off question: firmware may not support it.
            _ => -38,
        };
        unsafe { *message_error = error };
        Status(if error == 0 { 0 } else { 1 << 63 | 24 })
    }
}

// ─── Printing ────────────────────────────────────────────────────────────────

fn line(text: &str) {
    uart::puts("[probe] ");
    uart::puts(text);
    uart::puts("\n");
}

fn show(name: &str, value: u64) {
    uart::puts(name);
    uart::puts("=0x");
    uart::put_hex(value);
}

#[cfg(feature = "thermal-probe-bpmp")]
fn put_signed(value: i64) {
    if value < 0 {
        uart::puts("-");
    }
    uart::put_dec(value.unsigned_abs());
}

/// Text from the device tree. Anything unprintable shows as `.`.
fn put_text(text: &[u8]) {
    for &byte in text.iter().take(64).take_while(|&&b| b != 0) {
        uart::putc(if byte.is_ascii_graphic() { byte } else { b'.' });
    }
}

fn wait_one_second() {
    let (start, frequency): (u64, u64);
    // SAFETY: reading the counter and its frequency has no side effects.
    unsafe {
        asm!("isb", "mrs {}, cntvct_el0", "mrs {}, cntfrq_el0", out(reg) start, out(reg) frequency, options(nostack, preserves_flags))
    };
    loop {
        let now: u64;
        // SAFETY: as above.
        unsafe {
            asm!("isb", "mrs {}, cntvct_el0", out(reg) now, options(nostack, preserves_flags))
        };
        if now.wrapping_sub(start) >= frequency {
            return;
        }
        core::hint::spin_loop();
    }
}
