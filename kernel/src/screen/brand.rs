// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The SmallAIOS logo as numbers. Made by `tools/brand/generate.py` from
//! `tools/brand/brand.json`. Do not edit: CI compares this file.

pub const INK: u32 = 0x000D_1220;
pub const PALE: u32 = 0x00EE_F1F7;
pub const SLATE: u32 = 0x005B_6B8C;
pub const MUTED: u32 = 0x008C_9ABA;
pub const SIGNAL: u32 = 0x00FF_6A3D;

/// The mark's box is this wide and high. Its other lengths use the same unit.
pub const BOX: i32 = 1000;
pub const LINE_WIDTH: i32 = 50;
/// x and y of one end, x and y of the other.
pub const LINES: [[i32; 4]; 6] = [
    [180, 180, 500, 340],
    [180, 500, 500, 340],
    [180, 500, 500, 660],
    [180, 820, 500, 660],
    [500, 340, 820, 500],
    [500, 660, 820, 500],
];
/// x, y and radius.
pub const DOTS: [[i32; 3]; 5] = [
    [180, 180, 85],
    [180, 500, 85],
    [180, 820, 85],
    [500, 340, 85],
    [500, 660, 85],
];
pub const OUTPUT_DOT: [i32; 3] = [820, 500, 120];

/// "SmallAIOS" as 4-bit coverage, two columns to a byte, the left one in
/// the high half.
pub static WORDMARK: &[u8; 17280] = include_bytes!("wordmark.bin");
pub const WORDMARK_WIDTH: i32 = 480;
pub const WORDMARK_HEIGHT: i32 = 72;
/// Columns of the letters in the accent colour, first and one past the last.
pub const WORDMARK_ACCENT: (i32, i32) = (251, 341);
