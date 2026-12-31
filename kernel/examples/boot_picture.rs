// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Write the boot screen as a PPM picture, as the kernel draws it. Used by
//! `scripts/test-boot-screen.sh` and for a look at it on a PC.
//!
//! Build it with `--features no-global-alloc`.
//!
//! Usage: `boot_picture [--talk <file>] <width> <height> <note> [<label> <value>]... > file.ppm`
//!
//! With `--talk` there is room for a prompt and its answer, and the file is
//! what they say: lines starting with `k` for the kernel, with `m` for the
//! model, and with `+` for more of the same without a new line.

use smallaios_kernel::screen::picture::{Layout, Picture, Row, BACKGROUND};
use smallaios_kernel::screen::talk::{Talk, Voice};
use smallaios_kernel::screen::{Area, Tile};
use std::io::Write;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let talk = (args.first().map(String::as_str) == Some("--talk") && args.len() > 1).then(|| {
        let file = args.drain(..2).nth(1).expect("two arguments");
        std::fs::read_to_string(file).expect("the text for the screen")
    });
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
    let arrange = if talk.is_some() {
        Layout::with_talk
    } else {
        Layout::new
    };
    let Some(layout) = arrange(width, height, &picture) else {
        eprintln!("boot_picture: no picture for {width}x{height}");
        std::process::exit(1);
    };
    let screen = Area::new(0, 0, width as i32, height as i32);
    let mut pixels = vec![0; (width * height) as usize];
    let mut tile = Tile::new(screen, &mut pixels, BACKGROUND).expect("the buffer has this size");
    layout.draw(&picture, &mut tile);
    if let Some(text) = talk {
        let mut talk = Talk::new(layout).expect("room for text");
        let mut voice = Voice::Kernel;
        for (i, line) in text.lines().enumerate() {
            match line.as_bytes().first() {
                Some(b'+') => {}
                Some(b'm') => voice = Voice::Model,
                _ => voice = Voice::Kernel,
            }
            if i > 0 && !line.starts_with('+') {
                talk.write(voice, "\n");
            }
            talk.write(voice, line.get(1..).unwrap_or(""));
        }
        talk.update(&mut [0; 4096], |tile| {
            let area = tile.area();
            for (i, &pixel) in (0..).zip(tile.pixels()) {
                let (x, y) = (area.x + i % area.width, area.y + i / area.width);
                pixels[(y * width as i32 + x) as usize] = pixel;
            }
        });
    }

    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.extend(pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()));
    std::io::stdout()
        .write_all(&out)
        .expect("writing the picture");
}
