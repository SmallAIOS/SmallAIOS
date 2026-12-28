// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The SmallAIOS picture on an attached screen, drawn through UEFI before
//! the kernel leaves it (OpenSpec boot-splash-branding-v1).
//!
//! Uses only the firmware's graphics service: no display driver, and no
//! access to display memory. Nothing here can stop the boot, except a call
//! that never returns: UEFI offers no way to limit one. Between calls the
//! time is limited to [`LIMIT_MS`].

#![cfg(all(feature = "boot-screen", target_os = "uefi"))]

use core::ffi::c_void;

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::screen::picture::{Layout, Picture, Row, BACKGROUND};
use smallaios_kernel::screen::{Area, Tile};

use crate::uefi::{
    BootServices, GraphicsOutput, SystemTable, BLT_BUFFER_TO_VIDEO, BLT_VIDEO_FILL,
    GRAPHICS_OUTPUT_GUID,
};
use crate::{interrupts, uart};

const LIMIT_MS: u64 = 2000;

const TILE_WIDTH: usize = 256;
const TILE_HEIGHT: usize = 64;
static mut TILE: [u32; TILE_WIDTH * TILE_HEIGHT] = [0; TILE_WIDTH * TILE_HEIGHT];

const BLACK: u32 = 0;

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
        let mut found: *mut c_void = core::ptr::null_mut();
        // The console's own graphics output comes first: it stands for all
        // screens the firmware uses.
        let console = unsafe { (*system_table).console_out_handle };
        let mut status = crate::uefi::Status(usize::MAX);
        if !console.0.is_null() {
            status = unsafe { (bs.handle_protocol)(console, &GRAPHICS_OUTPUT_GUID, &mut found) };
        }
        if !status.is_success() || found.is_null() {
            found = core::ptr::null_mut();
            status = unsafe {
                (bs.locate_protocol)(&GRAPHICS_OUTPUT_GUID, core::ptr::null(), &mut found)
            };
        }
        if !status.is_success() || found.is_null() {
            return Err(Failure::NoService);
        }
        let service = found as *mut GraphicsOutput;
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

    unsafe fn draw(&self, picture: &Picture) -> Result<(), Failure> {
        let layout = Layout::new(self.width, self.height, picture)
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
        Ok(())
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
        rows: &[
            Row {
                label: "Version",
                value: smallaios_kernel::VERSION,
            },
            Row {
                label: "Machine",
                value: model.unwrap_or("unknown"),
            },
            // The last word on this screen comes before the kernel has
            // started, so it must not promise more.
            Row {
                label: "Status",
                value: "starting",
            },
        ],
        note: "Console continues on serial, 115200 8N1",
    };
    // Should a call never return, this is the last line on serial.
    uart::puts(">> [scrn] Drawing the picture\n");
    uart::flush();
    let result = unsafe { Screen::open(system_table) }.and_then(|screen| {
        unsafe { screen.draw(&picture)? };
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
    test::after_picture();
}

fn size(width: u32, height: u32) {
    uart::put_dec(width.into());
    uart::puts("x");
    uart::put_dec(height.into());
}

/// TEST BUILDS ON QEMU ONLY: failures the firmware there does not have.
#[cfg(feature = "cooling-test")]
mod test {
    use super::{interrupts, read_cntfrq, Failure};
    use crate::cooling_test::has;
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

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

    /// Time to take a screenshot: some of QEMU's screens go dark when UEFI
    /// ends.
    pub fn after_picture() {
        if has("screen-hold") {
            wait_ms(4000);
        }
    }
}
