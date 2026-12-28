// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Framebuffer text console for HDMI output.
//!
//! Renders text to a linear RGBA8888 framebuffer using the 8x16
//! bitmap font it shares with the boot screen. Provides a simple text console with cursor
//! tracking, line wrap, newline handling, and vertical scrolling.
//!
//! Designed for single-core early boot use — uses a `static mut` global
//! instance (safe because only one CPU core is running at boot time).

#![allow(dead_code)]

use smallaios_kernel::screen::font;

// ─── FbConsole struct ──────────────────────────────────────────────────────

/// Framebuffer text console state.
pub struct FbConsole {
    /// Framebuffer base address.
    fb_addr: usize,
    /// Display width in pixels.
    width: usize,
    /// Display height in pixels.
    height: usize,
    /// Framebuffer line stride in bytes.
    stride: usize,
    /// Current cursor row (character grid).
    cursor_row: usize,
    /// Current cursor column (character grid).
    cursor_col: usize,
    /// Number of text columns (width / 8).
    cols: usize,
    /// Number of text rows (height / 16).
    rows: usize,
    /// Whether the console has been initialized.
    initialized: bool,
}

impl FbConsole {
    /// Create an uninitialized console instance.
    const fn new() -> Self {
        Self {
            fb_addr: 0,
            width: 0,
            height: 0,
            stride: 0,
            cursor_row: 0,
            cursor_col: 0,
            cols: 0,
            rows: 0,
            initialized: false,
        }
    }
}

// ─── Global instance ───────────────────────────────────────────────────────

/// Global framebuffer console instance.
///
/// Safe to use `static mut` because this is only accessed during single-core
/// early boot before any secondary CPUs are started.
static mut FB_CONSOLE: FbConsole = FbConsole::new();

// ─── Console operations ────────────────────────────────────────────────────

/// Initialize the framebuffer console.
///
/// Zeroes the framebuffer memory, sets cursor to (0, 0), and computes the
/// text grid dimensions from pixel dimensions.
///
/// # Safety
/// `addr` must be a valid, mapped memory address with at least
/// `stride * height` bytes available. Must be called before any fb_putc/fb_puts.
pub unsafe fn fb_console_init(addr: usize, width: usize, height: usize, stride: usize) {
    // Zero the framebuffer
    let fb_size = stride * height;
    let fb_ptr = addr as *mut u8;
    core::ptr::write_bytes(fb_ptr, 0, fb_size);

    let console = &raw mut FB_CONSOLE;
    (*console).fb_addr = addr;
    (*console).width = width;
    (*console).height = height;
    (*console).stride = stride;
    (*console).cursor_row = 0;
    (*console).cursor_col = 0;
    (*console).cols = width / 8;
    (*console).rows = height / 16;
    (*console).initialized = true;
}

/// Render a single glyph at the given character grid position.
///
/// Writes 8x16 pixels into the framebuffer at pixel position (col*8, row*16).
/// Set bits in the font bitmap produce white (0xFFFFFFFF) pixels;
/// clear bits produce black (0x00000000) pixels.
///
/// # Safety
/// The framebuffer console must be initialized and the position must be within bounds.
unsafe fn render_glyph(row: usize, col: usize, byte: u8) {
    let console = &raw const FB_CONSOLE;
    let fb_addr = (*console).fb_addr;
    let stride = (*console).stride;

    let glyph = font::glyph(byte);
    let px_x = col * 8;
    let px_y = row * 16;

    for font_row in 0..16 {
        let font_byte = glyph[font_row];
        let row_addr = fb_addr + (px_y + font_row) * stride + px_x * 4;

        for bit in 0..8 {
            let pixel_ptr = (row_addr + bit * 4) as *mut u32;
            let color = if (font_byte >> (7 - bit)) & 1 != 0 {
                0xFFFF_FFFF // White
            } else {
                0x0000_0000 // Black
            };
            core::ptr::write_volatile(pixel_ptr, color);
        }
    }
}

/// Write a single byte to the framebuffer console.
///
/// Handles:
/// - `\n`: move to next row, column 0
/// - Printable chars (0x20-0x7E): render glyph, advance cursor
/// - Line wrap at end of row
/// - Scroll when past last row
///
/// # Safety
/// The framebuffer console must be initialized.
pub unsafe fn fb_putc(byte: u8) {
    let console = &raw mut FB_CONSOLE;
    if !(*console).initialized {
        return;
    }

    if byte == b'\n' {
        (*console).cursor_col = 0;
        (*console).cursor_row += 1;
    } else if byte == b'\r' {
        // Carriage return: just reset column
        (*console).cursor_col = 0;
        return;
    } else {
        let row = (*console).cursor_row;
        let col = (*console).cursor_col;
        let cols = (*console).cols;

        if row < (*console).rows {
            render_glyph(row, col, byte);
        }

        (*console).cursor_col += 1;
        if (*console).cursor_col >= cols {
            (*console).cursor_col = 0;
            (*console).cursor_row += 1;
        }
    }

    // Check if we need to scroll
    if (*console).cursor_row >= (*console).rows {
        scroll_up();
        (*console).cursor_row = (*console).rows - 1;
    }
}

/// Scroll the framebuffer up by one text line (16 pixel rows).
///
/// Moves all framebuffer content up by `stride * 16` bytes using memmove,
/// then zeroes the bottom 16 rows of pixels.
///
/// # Safety
/// The framebuffer console must be initialized.
unsafe fn scroll_up() {
    let console = &raw const FB_CONSOLE;
    let fb_addr = (*console).fb_addr;
    let stride = (*console).stride;
    let height = (*console).height;

    let line_bytes = stride * 16; // One text line = 16 pixel rows
    let total_bytes = stride * height;

    // Move everything up by one text line
    let src = (fb_addr + line_bytes) as *const u8;
    let dst = fb_addr as *mut u8;
    let move_bytes = total_bytes - line_bytes;
    core::ptr::copy(src, dst, move_bytes);

    // Zero the bottom text line
    let bottom = (fb_addr + total_bytes - line_bytes) as *mut u8;
    core::ptr::write_bytes(bottom, 0, line_bytes);
}

/// Write a string to the framebuffer console.
///
/// Iterates bytes and calls `fb_putc` for each one.
///
/// # Safety
/// The framebuffer console must be initialized.
pub unsafe fn fb_puts(s: &str) {
    for byte in s.bytes() {
        fb_putc(byte);
    }
}

/// Returns whether the framebuffer console has been initialized.
pub fn is_initialized() -> bool {
    // Safe: single-core early boot, only reading a bool
    unsafe {
        let console = &raw const FB_CONSOLE;
        (*console).initialized
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── Console geometry ──────────────────────────────────────────────

    #[test]
    fn test_cols_rows_1080p() {
        // 1920 / 8 = 240 columns
        assert_eq!(1920 / 8, 240);
        // 1080 / 16 = 67 rows (integer division)
        assert_eq!(1080 / 16, 67);
    }

    #[test]
    fn test_cols_rows_720p() {
        assert_eq!(1280 / 8, 160);
        assert_eq!(720 / 16, 45);
    }

    // ─── FbConsole struct ──────────────────────────────────────────────

    #[test]
    fn test_fb_console_new() {
        let c = FbConsole::new();
        assert_eq!(c.fb_addr, 0);
        assert_eq!(c.width, 0);
        assert_eq!(c.height, 0);
        assert_eq!(c.stride, 0);
        assert_eq!(c.cursor_row, 0);
        assert_eq!(c.cursor_col, 0);
        assert_eq!(c.cols, 0);
        assert_eq!(c.rows, 0);
        assert!(!c.initialized);
    }

    // ─── Cursor advancement logic (simulated) ──────────────────────────

    /// Simulate cursor advancement for a given grid size.
    fn simulate_cursor(cols: usize, rows: usize, input: &[u8]) -> (usize, usize, usize) {
        let mut row = 0usize;
        let mut col = 0usize;
        let mut scrolls = 0usize;

        for &byte in input {
            if byte == b'\n' {
                col = 0;
                row += 1;
            } else {
                col += 1;
                if col >= cols {
                    col = 0;
                    row += 1;
                }
            }
            if row >= rows {
                scrolls += 1;
                row = rows - 1;
            }
        }
        (row, col, scrolls)
    }

    #[test]
    fn test_cursor_single_char() {
        let (row, col, scrolls) = simulate_cursor(240, 67, b"A");
        assert_eq!(row, 0);
        assert_eq!(col, 1);
        assert_eq!(scrolls, 0);
    }

    #[test]
    fn test_cursor_line_wrap() {
        // 240 characters should wrap to the next line
        let input: [u8; 240] = [b'A'; 240];
        let (row, col, scrolls) = simulate_cursor(240, 67, &input);
        assert_eq!(row, 1);
        assert_eq!(col, 0);
        assert_eq!(scrolls, 0);
    }

    #[test]
    fn test_cursor_newline_resets_col() {
        let (row, col, scrolls) = simulate_cursor(240, 67, b"ABC\n");
        assert_eq!(row, 1);
        assert_eq!(col, 0);
        assert_eq!(scrolls, 0);
    }

    #[test]
    fn test_cursor_newline_at_last_row_triggers_scroll() {
        // Fill rows 0..66 with newlines (66 newlines to reach row 66)
        // Then one more newline should trigger scroll
        let mut input = [b'\n'; 67];
        // 67 newlines: rows 0->1->2->...->66->67(scroll)
        let (row, col, scrolls) = simulate_cursor(240, 67, &input);
        assert_eq!(row, 66); // Last row after scroll
        assert_eq!(col, 0);
        assert_eq!(scrolls, 1);

        // 68 newlines: two scrolls
        input = [b'\n'; 67]; // reuse; test 68 below
        let mut input68 = [b'\n'; 68];
        let (row, col, scrolls) = simulate_cursor(240, 67, &input68);
        assert_eq!(row, 66);
        assert_eq!(col, 0);
        assert_eq!(scrolls, 2);
    }

    #[test]
    fn test_scroll_detection_exact_boundary() {
        // Row 66 is the last row (0-indexed, rows=67).
        // Being at row 66, col 0 and typing \n should trigger scroll.
        // Simulate: 66 newlines puts us at row 66, then one more newline
        let input: Vec<u8> = core::iter::repeat(b'\n').take(67).collect();
        let (row, _col, scrolls) = simulate_cursor(240, 67, &input);
        assert_eq!(row, 66);
        assert_eq!(scrolls, 1);
    }
}
