// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Write the boot screen as a PPM picture, as the kernel draws it. Used by
//! `scripts/test-boot-screen.sh` and for a look at it on a PC.
//!
//! Build it with `--features no-global-alloc`.
//!
//! Usage: `boot_picture <width> <height> <note> [<label> <value>]... > file.ppm`

use smallaios_kernel::screen::picture::{Layout, Picture, Row, BACKGROUND};
use smallaios_kernel::screen::{Area, Tile};
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let size = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok());
    let (Some(width), Some(height), Some(note)) = (size(0), size(1), args.get(2)) else {
        eprintln!("usage: boot_picture <width> <height> <note> [<label> <value>]...");
        std::process::exit(2);
    };
    let rows: Vec<Row> = args[3..]
        .chunks_exact(2)
        .map(|pair| Row {
            label: &pair[0],
            value: &pair[1],
        })
        .collect();
    let picture = Picture { rows: &rows, note };
    let Some(layout) = Layout::new(width, height, &picture) else {
        eprintln!("boot_picture: no picture for {width}x{height}");
        std::process::exit(1);
    };
    let screen = Area::new(0, 0, width as i32, height as i32);
    let mut pixels = vec![0; (width * height) as usize];
    let mut tile = Tile::new(screen, &mut pixels, BACKGROUND).expect("the buffer has this size");
    layout.draw(&picture, &mut tile);

    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.extend(pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()));
    std::io::stdout()
        .write_all(&out)
        .expect("writing the picture");
}
