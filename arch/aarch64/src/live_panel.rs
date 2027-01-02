// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The live part of the boot screen: status, uptime, temperature and fan,
//! written directly into display memory once UEFI is gone (OpenSpec
//! boot-splash-branding-v1, task group 5).
//!
//! Display memory is described by the firmware, so nothing is written before
//! all of `smallaios_kernel::screen::framebuffer` agrees. Writes are single
//! 32-bit stores, never from an interrupt handler, and nothing is read back.
//! Every fault stops them for good.

#![cfg(all(feature = "boot-screen", target_os = "uefi"))]

use core::sync::atomic::{compiler_fence, AtomicBool, Ordering};

use smallaios_kernel::screen::framebuffer::{
    check_pages, check_unused, Description, Refusal, Service, PAGE,
};
use smallaios_kernel::screen::panel::{Facts, Fan, Panel, Status};
use smallaios_kernel::screen::picture::Layout;
#[cfg(feature = "llm")]
use smallaios_kernel::screen::talk::{Talk, Voice};
use smallaios_kernel::screen::{Surface, Tile};
use smallaios_kernel::thermal::{Reading, Rotation, Unknown};
use smallaios_kernel::work_gate;

use crate::{boot_screen, boot_uefi, cooling, heat, mmio, tick, uart};

/// Checked display memory. Written once, by [`start`].
#[derive(Clone, Copy)]
struct Display {
    base: u64,
    surface: Surface,
    layout: Layout,
}

static mut DISPLAY: Option<Display> = None;
/// For [`refresh`] alone.
static mut PANEL: Option<Panel> = None;
/// For [`talk`] alone.
#[cfg(feature = "llm")]
static mut TALK: Option<Talk> = None;
/// While a store to display memory may be under way.
static WRITING: AtomicBool = AtomicBool::new(false);
/// Whether the fan did not turn when it was last shown.
static FAN_FAILED: AtomicBool = AtomicBool::new(false);
/// Once [`stopped`] has begun. It never begins twice.
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Check everything, then draw the panel for the first time. Call once, on
/// the boot CPU, after leaving UEFI, with our exception vectors installed.
pub fn start() {
    // SAFETY: written before UEFI ended, and not since.
    let Some((service, layout)) = (unsafe { boot_screen::SHOWN }) else {
        uart::puts("[scrn] No live panel: there is no picture\n");
        return;
    };
    let display = match open(&service, layout) {
        Ok(display) => display,
        Err(refusal) => {
            uart::puts("[scrn] No live panel: ");
            uart::puts(refusal.name());
            uart::puts(refusal.detail());
            if let Some(address) = refusal.address() {
                uart::puts(", at 0x");
                uart::put_hex(address);
            }
            if let Refusal::InUse(kind, _) = refusal {
                uart::puts(", memory type ");
                uart::put_dec(kind.into());
            }
            uart::puts(". Nothing was written, the picture stays\n");
            return;
        }
    };
    // SAFETY: the only place that writes these, and nothing reads them yet.
    unsafe {
        DISPLAY = Some(display);
        PANEL = Some(Panel::new(layout));
    }
    #[cfg(feature = "llm")]
    unsafe {
        TALK = Talk::new(layout)
    };
    // Should the first write hang the chip, this is the last line.
    uart::puts(">> [scrn] First write to display memory\n");
    uart::flush();
    let began = cooling::counter();
    refresh(tick::uptime_ms() / 1000);
    let took = cooling::counter().wrapping_sub(began);
    uart::puts("[scrn] Live panel on, first drawing took ");
    uart::put_dec(took / (cooling::frequency() / 1_000_000).max(1));
    uart::puts(" us\n");
}

fn open(service: &Service, layout: Layout) -> Result<Display, Refusal> {
    uart::puts("[scrn] Graphics service: ");
    show(service.width, service.height);
    show_number(", pixels per line ", service.pixels_per_line.into());
    show_number(", format ", service.format.into());
    uart::puts(", address 0x");
    uart::put_hex(service.base);
    uart::puts("\n");

    let fdt = cooling::device_tree().ok_or(Refusal::NoNode)?;
    let found = Description::find(&fdt)?;
    uart::puts("[scrn] Device tree: ");
    show(found.width, found.height);
    show_number(", bytes per line ", found.line_bytes.into());
    uart::puts(", format ");
    // Checked to be one we know before it is used; here it is only text.
    for byte in found.format.bytes().take(16) {
        uart::putc(if byte.is_ascii_graphic() { byte } else { b'?' });
    }
    uart::puts(", address 0x");
    uart::put_hex(found.base);
    uart::puts(", size 0x");
    uart::put_hex(found.size);
    uart::puts("\n");

    let surface = found.check(service)?;
    let size = surface.bytes().next_multiple_of(PAGE);
    check_unused(found.base, size, boot_uefi::final_memory_map())?;
    check_pages(found.base, size, mmio::translate)?;
    Ok(Display {
        base: found.base,
        surface,
        layout,
    })
}

fn show(width: u32, height: u32) {
    uart::put_dec(width.into());
    uart::puts("x");
    uart::put_dec(height.into());
}

fn show_number(name: &str, value: u64) {
    uart::puts(name);
    uart::put_dec(value);
}

impl Display {
    fn put(&self, tile: &Tile) {
        let area = tile.area();
        WRITING.store(true, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
        #[cfg(feature = "cooling-test")]
        test::before_write();
        for (i, &colour) in (0..).zip(tile.pixels()) {
            let (x, y) = (area.x + i % area.width, area.y + i / area.width);
            let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
                continue;
            };
            // `None` is off the screen.
            if let Some(offset) = self.surface.offset(x, y) {
                let pixel = self.surface.format().pixel(colour);
                // SAFETY: `open` checked that every page of the surface is
                // display memory, mapped for writing, and used by nobody
                // else. The base and all offsets are multiples of 4.
                unsafe { ((self.base + offset) as *mut u32).write_volatile(pixel) };
            }
        }
        // SAFETY: a barrier: the pixels are on their way before we go on.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
        compiler_fence(Ordering::SeqCst);
        WRITING.store(false, Ordering::Relaxed);
    }
}

/// Draw what changed. Called with the heartbeat, `uptime_s` being its number.
/// Never from an interrupt handler.
pub fn refresh(uptime_s: u64) {
    let panel = &raw mut PANEL;
    // SAFETY: set once by `start`. Only this function uses the panel, it is
    // not called from interrupt handlers, and it does not call itself.
    let (display, panel) = unsafe { (DISPLAY, &mut *panel) };
    let (Some(display), Some(panel)) = (display, panel) else {
        return;
    };
    #[cfg(feature = "cooling-test")]
    test::set_uptime(uptime_s);
    let readings = heat::readings();
    let failed = matches!(readings, Some((_, Rotation::Stopped, _)));
    FAN_FAILED.store(failed, Ordering::Relaxed);
    let facts = Facts {
        status: match work_gate::refused() {
            None => Status::Running,
            Some(_) => Status::NoWork,
        },
        uptime_s,
        temperature: readings.map(|(temperature, ..)| temperature),
        fan: readings.map_or(Fan::NotMonitored, |(_, rotation, rpm)| {
            Fan::Full(rotation, rpm)
        }),
        #[cfg(feature = "orin-net")]
        network: crate::orin_net::for_panel(),
    };
    let buffer = &raw mut boot_screen::TILE;
    // SAFETY: the picture is done, and `stopped` never returns to us.
    let buffer = unsafe { &mut *buffer };
    panel.update(&facts, buffer, |tile| display.put(tile));
    #[cfg(feature = "cooling-test")]
    test::after_refresh();
}

/// Add to the prompt and answer on the screen. Does nothing without a live
/// panel. Never from an interrupt handler, and not from [`refresh`].
#[cfg(feature = "llm")]
pub fn talk(voice: Voice, text: &str) {
    let talk = &raw mut TALK;
    // SAFETY: set once by `start`. Only this function uses it, it is not
    // called from interrupt handlers, and it does not call itself.
    let (display, talk) = unsafe { (DISPLAY, &mut *talk) };
    let (Some(display), Some(talk)) = (display, talk) else {
        return;
    };
    let buffer = &raw mut boot_screen::TILE;
    // SAFETY: the picture is done, `refresh` does not run now, and `stopped`
    // never returns to us.
    let buffer = unsafe { &mut *buffer };
    talk.write(voice, text);
    talk.update(buffer, |tile| display.put(tile));
}

/// Say on the screen that this kernel has ended. The very last thing to do:
/// after the report on the console, and after the fan has its order.
/// `cooled` says whether it has one. Does nothing if the fault may have come
/// from writing to the screen, or if this was tried before.
///
/// Call only if nothing goes on afterwards, and not from an interrupt that
/// will return.
pub fn stopped(cooled: bool) {
    // SAFETY: as in `refresh`, but only read.
    let Some(display) = (unsafe { DISPLAY }) else {
        return;
    };
    // Plain load and store: one core, and nothing runs beside this.
    if STOPPED.load(Ordering::Relaxed) {
        return;
    }
    STOPPED.store(true, Ordering::Relaxed);
    if WRITING.load(Ordering::Relaxed) {
        uart::puts("[scrn] Panel left as it is: the error came during a write to the screen\n");
        return;
    }
    uart::puts(">> [scrn] Panel to STOPPED\n");
    uart::flush();
    let facts = Facts {
        status: Status::Stopped,
        uptime_s: tick::uptime_ms() / 1000,
        // Nobody looks any more, so there is nothing to show.
        temperature: cooled.then_some(Reading::Unknown(Unknown::TooOld)),
        // It has its order. That it does not turn must stay on the screen.
        fan: match (cooled, FAN_FAILED.load(Ordering::Relaxed)) {
            (false, _) => Fan::NotMonitored,
            (true, false) => Fan::Full(Rotation::NotChecked, None),
            (true, true) => Fan::Full(Rotation::Stopped, None),
        },
        #[cfg(feature = "orin-net")]
        network: smallaios_kernel::screen::panel::Network::Stopped,
    };
    // A new panel: the old one may have been in the middle of a change.
    let mut panel = Panel::new(display.layout);
    let buffer = &raw mut boot_screen::TILE;
    // SAFETY: whoever used the buffer before does not run again.
    let buffer = unsafe { &mut *buffer };
    panel.update(&facts, buffer, |tile| display.put(tile));
}

/// TEST BUILDS ON QEMU ONLY.
#[cfg(feature = "cooling-test")]
mod test {
    use crate::cooling_test::{has, point};
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

    static UPTIME: AtomicU64 = AtomicU64::new(0);

    pub fn set_uptime(seconds: u64) {
        UPTIME.store(seconds, Relaxed);
    }

    /// A write to the screen that goes wrong.
    pub fn before_write() {
        const NOTHING: u64 = 1 << 47;
        if UPTIME.load(Relaxed) == 4 && has("screen-bad-write") {
            // SAFETY: not safe at all: it faults, and that is the test.
            unsafe { (NOTHING as *mut u32).write_volatile(0) };
        }
    }

    pub fn after_refresh() {
        match UPTIME.load(Relaxed) {
            4 => point("panel"),
            10 => point("panel-late"),
            _ => {}
        }
    }
}
