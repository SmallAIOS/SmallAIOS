// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The SmallAIOS picture on an attached screen, drawn through UEFI before
//! the kernel leaves it (OpenSpec boot-splash-branding-v1).
//!
//! Uses only the firmware's graphics service: no display driver, and no
//! access to display memory; `live_panel` does that, once UEFI is gone. Nothing
//! here can stop the boot, except a call
//! that never returns: UEFI offers no way to limit one. Between calls the
//! time is limited to [`LIMIT_MS`].

#![cfg(all(feature = "boot-screen", target_os = "uefi"))]

use core::ffi::c_void;
use core::ptr::NonNull;

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::screen::framebuffer::Service;
use smallaios_kernel::screen::panel::rows_before;
use smallaios_kernel::screen::picture::{Layout, Picture, BACKGROUND};
use smallaios_kernel::screen::{Area, Tile};

use crate::uefi::{
    BootServices, GraphicsOutput, SystemTable, BLT_BUFFER_TO_VIDEO, BLT_VIDEO_FILL,
    GRAPHICS_OUTPUT_GUID,
};
use crate::{interrupts, uart};

const LIMIT_MS: u64 = 2000;

const TILE_WIDTH: usize = 256;
const TILE_HEIGHT: usize = 64;
/// For [`picture`], and for `live_panel` after it.
pub(crate) static mut TILE: [u32; TILE_WIDTH * TILE_HEIGHT] = [0; TILE_WIDTH * TILE_HEIGHT];

const BLACK: u32 = 0;

/// The finished picture, and the screen it is on. `None` if there is none.
pub(crate) static mut SHOWN: Option<(Service, Layout)> = None;

enum Failure {
    NoService,
    /// The service describes no screen a picture fits on.
    Size(u32, u32),
    Call(usize),
    TooSlow,
}

struct Screen {
    service: *mut GraphicsOutput,
    width: u32,
    height: u32,
    began: u64,
}

impl Screen {
    /// # Safety
    /// Boot services must be running, here and in every other method.
    unsafe fn open(system_table: *const SystemTable) -> Result<Self, Failure> {
        let bs: &BootServices = unsafe { &*(*system_table).boot_services };
        // None is the null pointer, so UEFI can fill this in.
        let mut found: Option<NonNull<c_void>> = None;
        // The console's own graphics output comes first: it stands for all
        // screens the firmware uses.
        let console = unsafe { (*system_table).console_out_handle };
        let mut status = crate::uefi::Status(usize::MAX);
        if !console.0.is_null() {
            status = unsafe {
                (bs.handle_protocol)(console, &GRAPHICS_OUTPUT_GUID, (&raw mut found).cast())
            };
        }
        if !status.is_success() || found.is_none() {
            found = None;
            status = unsafe {
                (bs.locate_protocol)(
                    &GRAPHICS_OUTPUT_GUID,
                    core::ptr::null(),
                    (&raw mut found).cast(),
                )
            };
        }
        let Some(found) = found.filter(|_| status.is_success()) else {
            return Err(Failure::NoService);
        };
        let service = found.cast::<GraphicsOutput>().as_ptr();
        let mode = unsafe { (*service).mode };
        if mode.is_null() || unsafe { (*mode).info }.is_null() {
            return Err(Failure::NoService);
        }
        let info = unsafe { &*(*mode).info };
        Ok(Self {
            service,
            width: info.width,
            height: info.height,
            began: interrupts::vcounter(),
        })
    }

    fn elapsed_ms(&self) -> u64 {
        let ticks = interrupts::vcounter().wrapping_sub(self.began);
        ticks.saturating_mul(1000) / read_cntfrq().max(1)
    }

    /// `pixels` holds one colour for a fill, or the whole of `area`.
    unsafe fn put(&self, operation: u32, pixels: &[u32], area: Area) -> Result<(), Failure> {
        if self.elapsed_ms() > LIMIT_MS {
            return Err(Failure::TooSlow);
        }
        #[cfg(feature = "cooling-test")]
        test::before_call()?;
        let status = unsafe {
            ((*self.service).blt)(
                self.service,
                pixels.as_ptr(),
                operation,
                0,
                0,
                area.x as usize,
                area.y as usize,
                area.width as usize,
                area.height as usize,
                0,
            )
        };
        if status.is_success() {
            Ok(())
        } else {
            Err(Failure::Call(status.0))
        }
    }

    unsafe fn fill(&self, colour: u32) -> Result<(), Failure> {
        let (Ok(width), Ok(height)) = (i32::try_from(self.width), i32::try_from(self.height))
        else {
            return Err(Failure::Size(self.width, self.height));
        };
        unsafe { self.put(BLT_VIDEO_FILL, &[colour], Area::new(0, 0, width, height)) }
    }

    /// What the service says about display memory, for later.
    unsafe fn describe(&self) -> Service {
        // SAFETY: `open` found both.
        let mode = unsafe { &*(*self.service).mode };
        let info = unsafe { &*mode.info };
        Service {
            width: self.width,
            height: self.height,
            pixels_per_line: info.pixels_per_scan_line,
            format: info.pixel_format,
            base: mode.frame_buffer_base,
        }
    }

    unsafe fn draw(&self, picture: &Picture) -> Result<Layout, Failure> {
        // A kernel that answers prompts needs room for them.
        let arrange = if cfg!(feature = "llm") {
            Layout::with_talk
        } else {
            Layout::new
        };
        let layout = arrange(self.width, self.height, picture)
            .ok_or(Failure::Size(self.width, self.height))?;
        unsafe { self.fill(BACKGROUND)? };
        // SAFETY: only `picture` below comes here, and it runs once.
        let buffer = &raw mut TILE;
        let buffer = unsafe { &mut *buffer };
        for part in layout.parts() {
            for piece in part.pieces(TILE_WIDTH as i32, TILE_HEIGHT as i32) {
                // Always there: no piece is larger than the buffer.
                if let Some(mut tile) = Tile::new(piece, buffer, BACKGROUND) {
                    layout.draw(picture, &mut tile);
                    unsafe { self.put(BLT_BUFFER_TO_VIDEO, tile.pixels(), piece)? };
                }
            }
        }
        Ok(layout)
    }
}

/// Take the firmware's picture away, so that no text of ours is written over
/// another company's logo. Says nothing: the console is still UEFI's, and
/// [`picture`] will report what is wrong with the screen.
///
/// # Safety
/// Boot services must be running, and `system_table` be UEFI's.
pub unsafe fn blank(system_table: *const SystemTable) {
    if let Ok(screen) = unsafe { Screen::open(system_table) } {
        let _ = unsafe { screen.fill(BLACK) };
    }
}

/// Draw the picture. After this nothing may be printed through UEFI: its
/// console writes on the same screen.
///
/// # Safety
/// Call once. Boot services must be running, `system_table` and `model` must
/// be UEFI's, and the console must no longer use UEFI.
pub unsafe fn picture(system_table: *const SystemTable, model: Option<&str>) {
    let picture = Picture {
        rows: &rows_before(smallaios_kernel::VERSION, model.unwrap_or("unknown")),
        note: "Console continues on serial, 115200 8N1",
    };
    // Should a call never return, this is the last line on serial.
    uart::puts(">> [scrn] Drawing the picture\n");
    uart::flush();
    let result = unsafe { Screen::open(system_table) }.and_then(|screen| {
        let layout = unsafe { screen.draw(&picture)? };
        // SAFETY: the only place that writes it, and it runs once.
        unsafe { SHOWN = Some((screen.describe(), layout)) };
        Ok((screen.width, screen.height, screen.elapsed_ms()))
    });
    uart::puts("[scrn] ");
    match result {
        Ok((width, height, ms)) => {
            uart::puts("SmallAIOS picture shown: ");
            size(width, height);
            uart::puts(" in ");
            uart::put_dec(ms);
            uart::puts(" ms\n");
        }
        Err(failure) => {
            uart::puts("No picture: ");
            match failure {
                Failure::NoService => uart::puts("the firmware offers no graphics (no screen?)"),
                Failure::Size(width, height) => {
                    uart::puts("cannot use a screen of ");
                    size(width, height);
                }
                Failure::Call(status) => {
                    uart::puts("a graphics call failed, status=0x");
                    uart::put_hex(status as u64);
                }
                Failure::TooSlow => uart::puts("drawing took too long"),
            }
            uart::puts("; boot goes on\n");
        }
    }
    #[cfg(feature = "cooling-test")]
    // SAFETY: as for this function.
    unsafe {
        test::after_picture(system_table)
    };
}

fn size(width: u32, height: u32) {
    uart::put_dec(width.into());
    uart::puts("x");
    uart::put_dec(height.into());
}

/// TEST BUILDS ON QEMU ONLY: failures the firmware there does not have.
#[cfg(feature = "cooling-test")]
mod test {
    use super::{interrupts, read_cntfrq, Failure, SystemTable, SHOWN};
    use crate::cooling_test::has;
    use crate::uefi::{Guid, Status};
    use core::ptr::NonNull;
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use smallaios_kernel::screen::framebuffer::PAGE;

    fn wait_ms(ms: u64) {
        let began = interrupts::vcounter();
        while interrupts::vcounter().wrapping_sub(began) < read_cntfrq() * ms / 1000 {
            core::hint::spin_loop();
        }
    }

    pub fn before_call() -> Result<(), Failure> {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        // The first call only takes the firmware's picture away.
        let call = CALLS.fetch_add(1, Relaxed);
        if call >= 4 && has("screen-fails") {
            return Err(Failure::Call(0x8000_0000_0000_0007)); // EFI_DEVICE_ERROR
        }
        if has("screen-slow") {
            wait_ms(300);
        }
        Ok(())
    }

    /// `EFI_CPU_ARCH_PROTOCOL` (UEFI Platform Initialization 1.8, vol. 2,
    /// 12.3), up to the function used here.
    #[repr(C)]
    struct CpuArch {
        before: [usize; 7],
        set_memory_attributes:
            unsafe extern "efiapi" fn(*mut Self, base: u64, length: u64, attributes: u64) -> Status,
    }
    const CPU_ARCH_GUID: Guid = Guid {
        a: 0x26ba_ccb1,
        b: 0x6f42,
        c: 0x11d4,
        d: [0xbc, 0xe7, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81],
    };

    /// Time to take a screenshot: some of QEMU's screens go dark when UEFI
    /// ends. Then map display memory as the Orin does.
    ///
    /// # Safety
    /// As for `picture`.
    pub unsafe fn after_picture(system_table: *const SystemTable) {
        if has("screen-hold") {
            wait_ms(4000);
        }
        // QEMU's display memory is ordinary cached memory, which the live
        // panel refuses. This asks the firmware to change that.
        const NOT_CACHED: u64 = 0x2; // EFI_MEMORY_WC
        const READ_ONLY: u64 = 0x2_0000; // EFI_MEMORY_RO
        let Some((service, _)) = (unsafe { SHOWN }) else {
            return;
        };
        if service.base == 0 || !has("screen-uncached") {
            return;
        }
        let bytes = u64::from(service.pixels_per_line) * 4 * u64::from(service.height);
        let middle = service.base + bytes / 2 / PAGE * PAGE;
        let mut cpu: Option<NonNull<CpuArch>> = None;
        unsafe {
            let bs = &*(*system_table).boot_services;
            let found =
                (bs.locate_protocol)(&CPU_ARCH_GUID, core::ptr::null(), (&raw mut cpu).cast());
            assert!(found.is_success());
            let cpu = cpu.expect("no CPU service").as_ptr();
            let set = (*cpu).set_memory_attributes;
            let all = set(cpu, service.base, bytes.next_multiple_of(PAGE), NOT_CACHED);
            assert!(all.is_success());
            if has("screen-one-page") {
                assert!(set(cpu, middle, PAGE, NOT_CACHED | READ_ONLY).is_success());
            }
        }
    }
}
