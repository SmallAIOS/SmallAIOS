// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

use super::picture::{Layout, Picture, Row, BACKGROUND};
use super::*;
extern crate std;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const PANEL: Picture = Picture {
    rows: &[
        Row {
            label: "Version",
            value: "0.2.1",
        },
        Row {
            label: "Machine",
            value: "NVIDIA Jetson Orin NX Engineering Reference Developer Kit",
        },
        Row {
            label: "Status",
            value: "starting",
        },
        Row {
            label: "Uptime",
            value: "12345 s",
        },
        Row {
            label: "Temperature",
            value: "unknown",
        },
        Row {
            label: "Fan",
            value: "not monitored",
        },
    ],
    note: "Console continues on serial, 115200 8N1",
};

fn draw(area: Area, f: impl Fn(&mut Tile)) -> Vec<u32> {
    let mut pixels = vec![0; (area.width * area.height) as usize];
    f(&mut Tile::new(area, &mut pixels, BACKGROUND).unwrap());
    pixels
}

// ── Surface ─────────────────────────────────────────────────────────────

const BOARD: (u32, u32, u32, &str, u64) = (1280, 1024, 8192, "x8r8g8b8", 0x80_0000);

fn surface(d: (u32, u32, u32, &str, u64)) -> Result<Surface, SurfaceError> {
    Surface::new(d.0, d.1, d.2, d.3, d.4)
}

#[test]
fn the_boards_own_description_is_accepted() {
    let s = surface(BOARD).unwrap();
    assert_eq!(s.offset(0, 1), Some(8192));
    assert_eq!(s.offset(1279, 1023), Some(1023 * 8192 + 1279 * 4));
    assert_eq!(s.offset(1280, 0), None);
    assert_eq!(s.offset(0, 1024), None);
    assert_eq!(s.format(), Format::Xrgb);
}

#[test]
fn bad_descriptions_are_refused() {
    use SurfaceError::*;
    let (w, h, line, format, size) = BOARD;
    for (description, why) in [
        ((0, h, line, format, size), Empty),
        ((w, 0, line, format, size), Empty),
        ((w, h, line, "r5g6b5", size), UnknownFormat),
        ((w, h, line, "", size), UnknownFormat),
        ((w, h, w * 4 - 4, format, size), LineLength),
        ((w, h, w * 4 + 2, format, size), LineLength),
        ((w, h, line, format, 1024 * 8192 - 1), TooSmall),
        // Width times 4, or height times line length, needs more than 32 bits.
        ((0x4000_0001, 1, 4, format, u64::MAX), LineLength),
        ((1, u32::MAX, u32::MAX - 3, format, 0xFFFF_FFFC), TooSmall),
    ] {
        assert_eq!(surface(description), Err(why), "{description:?}");
    }
    assert!(surface((w, h, w * 4, format, 1024 * 1280 * 4)).is_ok());
}

#[test]
fn no_pixel_of_a_checked_surface_is_outside_it() {
    for size in [4, 64, 100, 4096] {
        for (w, h, line) in [(1, 1, 4), (3, 5, 12), (3, 5, 20), (16, 16, 256)] {
            if let Ok(s) = surface((w, h, line, "x8r8g8b8", size)) {
                assert!(s.offset(w - 1, h - 1).unwrap() + 4 <= size);
            }
        }
    }
}

#[test]
fn colours_are_put_in_the_right_order() {
    assert_eq!(Format::Xrgb.pixel(0x0011_2233), 0xFF11_2233);
    assert_eq!(Format::Xbgr.pixel(0x0011_2233), 0xFF33_2211);
}

// ── Shapes and clipping ─────────────────────────────────────────────────

#[test]
fn a_tile_needs_room_for_its_area() {
    assert!(Tile::new(Area::new(0, 0, 4, 4), &mut [0; 15], 0).is_none());
    assert!(Tile::new(Area::new(0, 0, -4, 4), &mut [0; 16], 0).is_none());
    assert!(Tile::new(Area::new(0, 0, 4, 4), &mut [0; 17], 0).is_some());
}

/// Whatever crosses the edge of a tile must look like the same drawing on a
/// larger one, cut out: nothing moves, wraps round or is written outside.
#[test]
fn shapes_and_text_across_every_edge_are_cut() {
    let whole = Area::new(-40, -40, 120, 120);
    for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31), (-3, 14), (14, 34)] {
        let scene = |tile: &mut Tile| {
            let at = |dx, dy| ((x + dx) * PIXEL + 13, (y + dy) * PIXEL + 27);
            let (from, to) = (at(-6, -4), at(9, 5));
            let thick = Shape {
                from,
                to,
                radius: 5 * PIXEL / 2,
            };
            tile.shape(&thick, brand::SLATE);
            let dot = Shape {
                from,
                to: from,
                radius: 6 * PIXEL,
            };
            tile.shape(&dot, brand::SIGNAL);
            tile.text(x - 9, y - 5, 2, "g%", brand::PALE);
            tile.wordmark(Area::new(x - 20, y - 6, 60, 9), brand::PALE, brand::SIGNAL);
            tile.fill(Area::new(x + 3, y + 3, 4, 2), brand::MUTED);
        };
        let large = draw(whole, scene);
        let area = Area::new(0, 0, 32, 32);
        let small = draw(area, scene);
        assert!(small.iter().any(|&p| p != BACKGROUND));
        for (i, &pixel) in small.iter().enumerate() {
            let (px, py) = (i as i32 % 32, i as i32 / 32);
            let same = large[((py + 40) * 120 + px + 40) as usize];
            assert_eq!(pixel, same, "scene at {x},{y}, pixel {px},{py}");
        }
    }
}

#[test]
fn a_dot_has_the_area_of_a_circle() {
    let at = (20 * PIXEL + 11, 20 * PIXEL - 5);
    for radius in [1, 2, 5, 12] {
        let dot = Shape {
            from: at,
            to: at,
            radius: radius * PIXEL,
        };
        let mut cover = 0;
        for y in 0..40 {
            for x in 0..40 {
                cover += dot.cover(x, y);
            }
        }
        let area = f64::from(cover) / f64::from(FULL);
        let want = core::f64::consts::PI * f64::from(radius * radius);
        assert!(
            (area - want).abs() < want * 0.02,
            "{radius}: {area}, not {want}"
        );
    }
}

#[test]
fn pieces_cover_an_area_once() {
    let area = Area::new(5, 7, 70, 33);
    let mut seen = vec![0; 100 * 100];
    for piece in area.pieces(32, 16) {
        assert!(piece.width <= 32 && piece.height <= 16);
        for y in piece.y..piece.bottom() {
            for x in piece.x..piece.right() {
                seen[(y * 100 + x) as usize] += 1;
            }
        }
    }
    for y in 0..100 {
        for x in 0..100 {
            let inside = (5..75).contains(&x) && (7..40).contains(&y);
            assert_eq!(seen[(y * 100 + x) as usize], i32::from(inside));
        }
    }
}

// ── The logo against a web browser's drawing of the SVG ─────────────────

/// Largest difference of one colour value, and the mean, both out of 255.
fn compare(ppm: &[u8], ours: &[u32]) -> (i32, f64) {
    let pixels = &ppm[ppm.len() - ours.len() * 3..];
    let (mut most, mut sum) = (0, 0i64);
    for (theirs, &ours) in pixels.chunks(3).zip(ours) {
        for (&a, shift) in theirs.iter().zip([16, 8, 0]) {
            let difference = (i32::from(a) - (ours >> shift & 0xFF) as i32).abs();
            most = most.max(difference);
            sum += i64::from(difference);
        }
    }
    (most, sum as f64 / pixels.len() as f64)
}

/// The browser rounds the edges its own way: an exact calculation of the mark
/// differs from its picture by up to 63 and 0.62 on average. So single values
/// may be far off, but not the average.
fn looks_like(reference: &[u8], ours: &[u32]) -> bool {
    let (most, mean) = compare(reference, ours);
    std::println!("off by up to {most}, mean {mean:.2}");
    most <= 96 && mean <= 1.7
}

#[test]
#[cfg_attr(miri, ignore = "draws large pictures, too slow for Miri")]
fn the_mark_looks_like_its_svg() {
    let reference = include_bytes!("../../tests/data/mark.ppm");
    let area = Area::new(0, 0, 96, 96);
    let at = |x| draw(area, |t| picture::mark(Area::new(x, 0, 96, 96), t));
    assert!(looks_like(reference, &at(0)));
    assert!(!looks_like(reference, &at(1)), "a shift goes unnoticed");
}

#[test]
#[cfg_attr(miri, ignore = "draws large pictures, too slow for Miri")]
fn the_wordmark_looks_like_its_svg() {
    let reference = include_bytes!("../../tests/data/wordmark.ppm");
    let area = Area::new(0, 0, 240, 36);
    let at = |x| {
        let word = Area::new(x, 0, 240, 36);
        draw(area, |t| t.wordmark(word, brand::PALE, brand::SIGNAL))
    };
    assert!(looks_like(reference, &at(0)));
    assert!(!looks_like(reference, &at(1)), "a shift goes unnoticed");
}

// ── Layout ──────────────────────────────────────────────────────────────

const SCREENS: [(u32, u32); 10] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 800),
    (1280, 1024),
    (1920, 1080),
    (3840, 2160),
    (1080, 1920),
    (640, 8192),
    (8192, 480),
];

#[test]
fn nothing_overlaps_or_leaves_the_screen() {
    let start = Picture {
        rows: &PANEL.rows[..3],
        ..PANEL
    };
    for (width, height) in SCREENS {
        for picture in [
            PANEL,
            start,
            Picture {
                rows: &[],
                note: "",
            },
        ] {
            let layout = Layout::new(width, height, &picture).unwrap();
            let screen = Area::new(0, 0, width as i32, height as i32);
            let parts = layout.parts();
            for (i, a) in parts.iter().enumerate() {
                if a.width == 0 || a.height == 0 {
                    continue;
                }
                assert_eq!(a.within(&screen), Some(*a), "{width}x{height}");
                for b in &parts[i + 1..] {
                    assert_eq!(a.within(b), None, "{width}x{height}: {a:?} {b:?}");
                }
                let left = a.x;
                let right = screen.width - a.right();
                assert!((left - right).abs() <= 1, "{width}x{height}: not centred");
            }
            assert_eq!(layout.mark.width, layout.mark.height);
        }
    }
}

/// The parts must hold everything that is drawn: only they reach the screen.
#[test]
#[cfg_attr(miri, ignore = "draws large pictures, too slow for Miri")]
fn nothing_is_drawn_outside_the_parts() {
    for (width, height) in &SCREENS[..5] {
        let layout = Layout::new(*width, *height, &PANEL).unwrap();
        let screen = Area::new(0, 0, *width as i32, *height as i32);
        let mut parts_drawn = [false; 4];
        let whole = draw(screen, |tile| layout.draw(&PANEL, tile));
        for (i, _) in whole.iter().enumerate().filter(|(_, &p)| p != BACKGROUND) {
            let at = Area::new(i as i32 % screen.width, i as i32 / screen.width, 1, 1);
            let part = layout.parts().iter().position(|p| at.within(p).is_some());
            parts_drawn[part.unwrap_or_else(|| panic!("{at:?} on {width}x{height}"))] = true;
        }
        assert_eq!(parts_drawn, [true; 4]);
    }
}

#[test]
#[cfg_attr(miri, ignore = "draws large pictures, too slow for Miri")]
fn tiles_together_give_the_whole_picture() {
    let (width, height) = (800, 600);
    let layout = Layout::new(width, height, &PANEL).unwrap();
    let screen = Area::new(0, 0, width as i32, height as i32);
    let whole = draw(screen, |tile| layout.draw(&PANEL, tile));
    let mut joined = vec![BACKGROUND; whole.len()];
    for piece in layout.parts().into_iter().flat_map(|p| p.pieces(61, 17)) {
        let pixels = draw(piece, |tile| layout.draw(&PANEL, tile));
        for (i, pixel) in pixels.into_iter().enumerate() {
            let (x, y) = (i as i32 % piece.width, i as i32 / piece.width);
            joined[((piece.y + y) * screen.width + piece.x + x) as usize] = pixel;
        }
    }
    assert!(whole == joined);
}

#[test]
fn odd_screens_and_too_many_rows_are_refused() {
    for (width, height) in [
        (639, 480),
        (640, 479),
        (0, 0),
        (8193, 1080),
        (1920, u32::MAX),
    ] {
        assert!(Layout::new(width, height, &PANEL).is_none());
    }
    let rows = [PANEL.rows[0]; picture::MAX_ROWS + 1];
    let long = Picture {
        rows: &rows,
        note: "",
    };
    assert!(Layout::new(1280, 1024, &long).is_none());
}

#[test]
#[cfg_attr(miri, ignore = "draws large pictures, too slow for Miri")]
fn text_that_is_too_long_is_cut_and_odd_characters_are_marked() {
    let long: String = "ä\n".repeat(500);
    let rows = [Row {
        label: &long,
        value: &long,
    }];
    let picture = Picture {
        rows: &rows,
        note: &long,
    };
    let layout = Layout::new(640, 480, &picture).unwrap();
    let screen = Area::new(0, 0, 640, 480);
    for part in layout.parts() {
        assert_eq!(part.within(&screen), Some(part));
    }
    let odd = draw(screen, |tile| layout.draw(&picture, tile));
    let marks = "?".repeat(1000);
    let rows = [Row {
        label: &marks,
        value: &marks,
    }];
    let picture = Picture {
        rows: &rows,
        note: &marks,
    };
    assert!(odd == draw(screen, |tile| layout.draw(&picture, tile)));
}
