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
            let screen = Area::new(0, 0, width as i32, height as i32);
            let layouts = [
                Layout::new(width, height, &picture).unwrap(),
                Layout::with_talk(width, height, &picture).unwrap(),
            ];
            assert_eq!(layouts[0].talk.width, 0);
            assert!(layouts[1].talk.width > 0);
            for layout in layouts {
                let [a, b, c, d] = layout.parts();
                let parts = [a, b, c, d, layout.talk];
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

// ── Display memory ──────────────────────────────────────────────────────

mod memory {
    use super::super::framebuffer::*;
    use super::*;
    use crate::fdt::Fdt;

    /// A blob with these nodes under the root. Numbers in properties are
    /// 32-bit cells.
    #[derive(Default)]
    struct Tree {
        structure: Vec<u8>,
        strings: Vec<u8>,
    }

    impl Tree {
        fn word(&mut self, w: u32) {
            self.structure.extend(w.to_be_bytes());
        }
        fn open(&mut self, name: &str) {
            self.word(1);
            self.structure.extend(name.as_bytes());
            self.structure.push(0);
            self.align();
        }
        fn close(&mut self) {
            self.word(2);
        }
        fn align(&mut self) {
            while self.structure.len() % 4 != 0 {
                self.structure.push(0);
            }
        }
        fn property(&mut self, name: &str, value: &[u8]) {
            self.word(3);
            self.word(value.len() as u32);
            self.word(self.strings.len() as u32);
            self.strings.extend(name.as_bytes());
            self.strings.push(0);
            self.structure.extend(value);
            self.align();
        }
        fn cells(&mut self, name: &str, cells: &[u32]) {
            let bytes: Vec<u8> = cells.iter().flat_map(|c| c.to_be_bytes()).collect();
            self.property(name, &bytes);
        }
        fn blob(mut self) -> Vec<u8> {
            self.word(9);
            let (structure, strings) = (self.structure.len() as u32, self.strings.len() as u32);
            let header = [0xD00D_FEED, 40 + structure + strings, 40, 40 + structure];
            let mut blob: Vec<u8> = header.iter().flat_map(|w| w.to_be_bytes()).collect();
            blob.resize(40, 0);
            blob.extend(self.structure);
            blob.extend(self.strings);
            blob
        }
    }

    /// The Orin's tree, reduced to what matters here. `edit` may change or
    /// drop a property of the framebuffer node; `copies` is how often that
    /// node is there.
    fn orin(copies: usize, edit: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) -> Vec<u8> {
        let cell = |v: u32| v.to_be_bytes().to_vec();
        let mut t = Tree::default();
        t.open("");
        t.cells("#address-cells", &[2]);
        t.cells("#size-cells", &[2]);
        t.open("reserved-memory");
        t.cells("#address-cells", &[2]);
        t.cells("#size-cells", &[2]);
        t.property("ranges", b"");
        t.open("framebuffer@4,7DE00000");
        t.cells("reg", &[4, 0x7DE0_0000, 0, 0x80_0000]);
        t.cells("phandle", &[0x1F4]);
        t.close();
        t.close();
        for _ in 0..copies {
            t.open("framebuffer");
            for (name, value) in [
                ("compatible", b"simple-framebuffer\0".to_vec()),
                ("status", b"okay\0".to_vec()),
                ("memory-region", cell(0x1F4)),
                ("width", cell(1280)),
                ("height", cell(1024)),
                ("stride", cell(8192)),
                ("format", b"x8r8g8b8\0".to_vec()),
            ] {
                if let Some(value) = edit(name, value) {
                    t.property(name, &value);
                }
            }
            t.close();
        }
        t.close();
        t.blob()
    }

    const ORIN: Description = Description {
        base: 0x4_7DE0_0000,
        size: 0x80_0000,
        width: 1280,
        height: 1024,
        line_bytes: 8192,
        format: "x8r8g8b8",
    };
    const SERVICE: Service = Service {
        width: 1280,
        height: 1024,
        pixels_per_line: 2048,
        format: 3,
        base: 0,
    };

    fn find(blob: &[u8]) -> Result<Description<'_>, Refusal> {
        Description::find(&Fdt::new(blob).ok_or(Refusal::NoNode)?)
    }

    #[test]
    fn the_orins_framebuffer_is_found() {
        assert_eq!(find(&orin(1, |_, v| Some(v))), Ok(ORIN));
    }

    #[test]
    fn missing_disabled_and_doubled_nodes_are_refused() {
        assert_eq!(find(&orin(0, |_, v| Some(v))), Err(Refusal::NoNode));
        assert_eq!(find(&orin(2, |_, v| Some(v))), Err(Refusal::SeveralNodes));
        for status in [&b"disabled\0"[..], b"", b"okayish\0"] {
            let blob = orin(1, |n, v| {
                Some(if n == "status" { status.to_vec() } else { v })
            });
            assert_eq!(find(&blob), Err(Refusal::NoNode));
        }
    }

    #[test]
    fn missing_and_malformed_properties_are_refused() {
        for (name, bad) in [
            ("width", "width"),
            ("height", "height"),
            ("stride", "stride"),
            ("format", "format"),
            ("memory-region", "address"),
        ] {
            let missing = orin(1, |n, v| (n != name).then_some(v));
            assert_eq!(find(&missing), Err(Refusal::Property(bad)));
            let short = orin(1, |n, v| Some(if n == name { v[..3].to_vec() } else { v }));
            assert_eq!(find(&short), Err(Refusal::Property(bad)));
        }
        let not_text = orin(1, |n, v| {
            Some(if n == "format" { vec![0xFF, 0] } else { v })
        });
        assert_eq!(find(&not_text), Err(Refusal::Property("format")));
        let dangling = orin(1, |n, v| {
            Some(if n == "memory-region" { vec![0; 4] } else { v })
        });
        assert_eq!(find(&dangling), Err(Refusal::Property("address")));
    }

    #[test]
    fn a_tree_that_is_cut_off_gives_the_truth_or_nothing() {
        let blob = orin(1, |_, v| Some(v));
        for length in (0..blob.len()).step_by(if cfg!(miri) { 37 } else { 1 }) {
            // As it is, and with a header that claims to be whole.
            assert!(find(&blob[..length]).is_err());
            let mut cut = blob[..length].to_vec();
            if length >= 8 {
                cut[4..8].copy_from_slice(&(length as u32).to_be_bytes());
            }
            assert!(find(&cut).is_ok_and(|d| d == ORIN) || find(&cut).is_err());
        }
    }

    #[test]
    fn what_agrees_is_accepted() {
        let surface = ORIN.check(&SERVICE).unwrap();
        assert_eq!(surface.bytes(), 0x80_0000);
        let with_address = Service {
            base: ORIN.base,
            format: 1,
            ..SERVICE
        };
        assert_eq!(ORIN.check(&with_address), Ok(surface));
    }

    #[test]
    fn every_disagreement_is_refused() {
        let service = |edit: fn(&mut Service)| {
            let mut s = SERVICE;
            edit(&mut s);
            ORIN.check(&s).unwrap_err()
        };
        assert_eq!(service(|s| s.width = 1920), Refusal::Disagree("width"));
        assert_eq!(service(|s| s.height = 1080), Refusal::Disagree("height"));
        let line = Refusal::Disagree("line length");
        assert_eq!(service(|s| s.pixels_per_line = 1280), line);
        // Times four this would wrap around to the right value.
        assert_eq!(service(|s| s.pixels_per_line = 2048 + (1 << 30)), line);
        assert_eq!(service(|s| s.base = 4096), Refusal::Disagree("address"));
        for format in [0, 2, 4] {
            let mut s = SERVICE;
            s.format = format;
            assert_eq!(ORIN.check(&s), Err(Refusal::Disagree("pixel format")));
        }
    }

    #[test]
    fn descriptions_that_make_no_sense_are_refused() {
        let check = |edit: fn(&mut Description)| {
            let mut d = ORIN;
            edit(&mut d);
            let service = Service {
                width: d.width,
                height: d.height,
                pixels_per_line: d.line_bytes / 4,
                ..SERVICE
            };
            d.check(&service).unwrap_err()
        };
        use SurfaceError::*;
        assert_eq!(check(|d| d.size -= 1), Refusal::Surface(TooSmall));
        assert_eq!(check(|d| d.width = 0), Refusal::Surface(Empty));
        assert_eq!(check(|d| d.line_bytes = 5116), Refusal::Surface(LineLength));
        assert_eq!(
            check(|d| d.format = "r5g6b5"),
            Refusal::Surface(UnknownFormat)
        );
        assert_eq!(
            check(|d| (d.line_bytes, d.size) = (1 << 20, 1 << 40)),
            Refusal::Surface(LineLength)
        );
        assert_eq!(check(|d| d.base = 0), Refusal::Address);
        assert_eq!(check(|d| d.base += 4), Refusal::Address);
        assert_eq!(check(|d| d.base = (1 << 48) - 4096), Refusal::Address);
        assert_eq!(check(|d| d.base = u64::MAX - 4095), Refusal::Address);
    }

    #[test]
    fn memory_in_use_is_refused() {
        let (base, size) = (0x8000_0000, 0x1_0000);
        let check =
            |kind, start, pages| check_unused(base, size, [(kind, start, pages)].into_iter());
        // Loader (our image), boot services (page tables, stack),
        // conventional (heap), runtime services, ACPI.
        for kind in [1, 2, 3, 4, 5, 6, 7, 9, 10] {
            for (start, pages) in [
                (base, 16),
                (base - 4096, 2),
                (base + size - 4096, 100),
                (base + 4096, 1),
                (0, u64::MAX),
            ] {
                assert_eq!(check(kind, start, pages), Err(Refusal::InUse(kind, start)));
            }
            assert_eq!(check(kind, base - 4096, 1), Ok(()));
            assert_eq!(check(kind, base + size, 1), Ok(()));
        }
        assert_eq!(check(0, base, 16), Ok(()));
        let empty = check_unused(base, size, [].into_iter());
        assert_eq!(empty, Err(Refusal::NoMemoryMap));
        assert_eq!(check(11, base, 16), Ok(()));
    }

    #[test]
    fn one_bad_page_is_enough() {
        const DEVICE: u64 = 0xB00;
        const NOT_CACHED: u64 = 0x44 << 56 | 0xB80;
        // Fewer pages under Miri, which is slow.
        let size = if cfg!(miri) { 0x1_0000 } else { ORIN.size };
        let base = ORIN.base;
        assert_eq!(check_pages(base, size, |va| va | DEVICE), Ok(()));
        assert_eq!(check_pages(base, size, |va| va | NOT_CACHED), Ok(()));
        for bad in [base, base + size / 2, base + size - 4096] {
            let check =
                |par: u64| check_pages(base, size, |va| if va == bad { par } else { va | DEVICE });
            assert_eq!(check(0x80F), Err(Refusal::NotWritable(bad)));
            assert_eq!(
                check((bad + 4096) | DEVICE),
                Err(Refusal::MappedElsewhere(bad))
            );
            // Write-back, write-through, and cached in one place only.
            for cached in [0xFF, 0xBB, 0x4F, 0xF4] {
                assert_eq!(check(cached << 56 | bad), Err(Refusal::Cached(bad)));
            }
        }
    }
}

// ── Live panel ──────────────────────────────────────────────────────────

mod live {
    use super::super::panel::*;
    use super::*;
    use crate::thermal::{Reading, Rotation, Unknown};

    const NOTE: &str = "Console continues on serial, 115200 8N1";
    const FACTS: Facts = Facts {
        status: Status::Running,
        uptime_s: 59,
        temperature: Some(Reading::Known(36_040, 0)),
        fan: Fan::Full(Rotation::Turning, Some(6247)),
        #[cfg(feature = "orin-net")]
        network: Network::Starting,
    };

    struct Screen {
        size: (i32, i32),
        pixels: Vec<u32>,
        written: usize,
    }

    impl Screen {
        fn put(&mut self, tile: &Tile) {
            let area = tile.area();
            let screen = Area::new(0, 0, self.size.0, self.size.1);
            assert_eq!(area.within(&screen), Some(area));
            for (i, &pixel) in (0..).zip(tile.pixels()) {
                let (x, y) = (area.x + i % area.width, area.y + i / area.width);
                self.pixels[(y * self.size.0 + x) as usize] = pixel;
                self.written += 1;
            }
        }
    }

    fn start(size: (i32, i32), machine: &str) -> (Screen, Panel) {
        let rows = rows_before("0.2.1", machine);
        let picture = Picture {
            rows: &rows,
            note: NOTE,
        };
        let layout = Layout::new(size.0 as u32, size.1 as u32, &picture).unwrap();
        let all = Area::new(0, 0, size.0, size.1);
        let screen = Screen {
            size,
            pixels: draw(all, |t| layout.draw(&picture, t)),
            written: 0,
        };
        (screen, Panel::new(layout))
    }

    /// The same picture drawn at once.
    fn expected(size: (i32, i32), machine: &str, values: [&str; 4], net: &str) -> Vec<u32> {
        let labels = [
            "Version",
            "Machine",
            "Status",
            "Uptime",
            "Temperature",
            "Fan",
            #[cfg(feature = "orin-net")]
            "Network",
        ];
        // One more than there are labels, without the network.
        let values = [&["0.2.1", machine], &values[..], &[net]].concat();
        let rows: Vec<Row> = labels
            .iter()
            .zip(values)
            .map(|(label, value)| Row { label, value })
            .collect();
        let picture = Picture {
            rows: &rows,
            note: NOTE,
        };
        let layout = Layout::new(size.0 as u32, size.1 as u32, &picture).unwrap();
        draw(Area::new(0, 0, size.0, size.1), |t| {
            layout.draw(&picture, t)
        })
    }

    #[test]
    #[cfg_attr(miri, ignore = "whole screens are too slow")]
    fn the_panel_looks_like_the_picture_drawn_at_once() {
        let long = "NVIDIA Jetson Orin NX Engineering Reference Developer Kit";
        for (size, machine) in [((1280, 1024), long), ((640, 480), "x"), ((800, 600), long)] {
            let (mut screen, mut panel) = start(size, machine);
            // A buffer smaller than a character.
            let mut buffer = vec![0; 100];
            panel.update(&FACTS, &mut buffer, |t| screen.put(t));
            let first = ["running", "0:00:59", "36.0 C", "full, 6247 rpm"];
            assert!(screen.pixels == expected(size, machine, first, "starting"));

            let later = Facts {
                status: Status::NoWork,
                uptime_s: 36_000,
                temperature: Some(Reading::Unknown(Unknown::TooOld)),
                fan: Fan::Full(Rotation::Stopped, Some(0)),
                #[cfg(feature = "orin-net")]
                network: Network::Link(1000, 7),
            };
            panel.update(&later, &mut buffer, |t| screen.put(t));
            let then = ["no work accepted", "10:00:00", "unknown", "NOT TURNING"];
            assert!(screen.pixels == expected(size, machine, then, "1000, in 7"));
        }
    }

    #[test]
    fn only_changed_characters_are_drawn() {
        let rows = rows_before("0.2.1", "x");
        let picture = Picture {
            rows: &rows,
            note: NOTE,
        };
        let mut panel = Panel::new(Layout::new(640, 480, &picture).unwrap());
        // What is below the panel does not matter here.
        let mut screen = Screen {
            size: (640, 480),
            pixels: vec![0; 640 * 480],
            written: 0,
        };
        let mut buffer = vec![0; 128];
        panel.update(&FACTS, &mut buffer, |t| screen.put(t));
        screen.written = 0;
        panel.update(&FACTS, &mut buffer, |t| screen.put(t));
        assert_eq!(screen.written, 0);
        // 0:00:59 to 0:01:00 changes three digits.
        let next = Facts {
            uptime_s: 60,
            ..FACTS
        };
        panel.update(&next, &mut buffer, |t| screen.put(t));
        assert_eq!(screen.written, 3 * 8 * 16);
    }

    #[test]
    fn no_value_is_cut_off_and_none_is_invented() {
        use Rotation::*;
        let text = |facts: Facts| {
            facts
                .lines()
                .map(|l| String::from(core::str::from_utf8(&l).unwrap().trim_end()))
        };
        let with = |temperature, fan| {
            let [_, _, t, f, ..] = text(Facts {
                temperature,
                fan,
                ..FACTS
            });
            (t, f)
        };
        let pair = |a: &str, b: &str| (String::from(a), String::from(b));
        assert_eq!(
            with(None, Fan::NotMonitored),
            pair("not monitored", "not monitored")
        );
        for why in [Unknown::TooOld, Unknown::Implausible, Unknown::NotSupplied] {
            let unknown = Some(Reading::Unknown(why));
            assert_eq!(
                with(unknown, Fan::Full(Stopped, None)),
                pair("unknown", "NOT TURNING")
            );
        }
        assert_eq!(
            with(Some(Reading::Known(-5_250, 0)), Fan::Full(NotChecked, None)),
            pair("-5.2 C", "full, unchecked")
        );
        assert_eq!(
            with(
                Some(Reading::Known(104_990, 0)),
                Fan::Full(Turning, Some(99_999))
            ),
            pair("104.9 C", "full, 99999 rpm")
        );
        assert_eq!(with(None, Fan::Full(Turning, None)).1, "full");
        let status = |status| text(Facts { status, ..FACTS })[0].clone();
        assert_eq!(status(Status::NoWork), "no work accepted");
        assert_eq!(status(Status::Stopped), "STOPPED");
        #[cfg(feature = "orin-net")]
        {
            let network = |network| text(Facts { network, ..FACTS })[4].clone();
            assert_eq!(network(Network::Off), "off");
            assert_eq!(network(Network::Stopped), "STOPPED");
            assert_eq!(network(Network::NoLink), "no link");
            assert_eq!(network(Network::Link(1000, 1_234_567)), "1000, in 1234567");
        }
        // Ten years.
        let uptime_s = 315_360_000 + 61;
        assert_eq!(text(Facts { uptime_s, ..FACTS })[1], "87600:01:01");
    }
}
