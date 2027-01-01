// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Drawing for an attached display: no hardware access, no allocation and
//! integers only, so all of it can be tested on a PC.
//!
//! Shapes and text are drawn into a [`Tile`], a small piece of the screen in
//! ordinary memory. The caller copies finished tiles to the display. Display
//! memory may be slow or unsafe to read, and smooth edges need to know the
//! colour below them. [`picture`] is what the boot screen shows, [`panel`]
//! the part of it that changes, [`talk`] a prompt and its answer, and [`framebuffer`] decides whether that part
//! may be written.

pub mod brand;
pub mod font;
pub mod framebuffer;
pub mod panel;
pub mod picture;
pub mod talk;

/// A rectangle of pixels. `x` grows to the right and `y` downwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// The part inside `other`, if there is one.
    pub fn within(&self, other: &Area) -> Option<Area> {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let width = self.right().min(other.right()) - x;
        let height = self.bottom().min(other.bottom()) - y;
        (width > 0 && height > 0).then_some(Area::new(x, y, width, height))
    }

    /// Cut into pieces of at most `width` by `height`.
    pub fn pieces(self, width: i32, height: i32) -> impl Iterator<Item = Area> {
        let rows = (self.y..self.bottom()).step_by(height.max(1) as usize);
        rows.flat_map(move |y| {
            (self.x..self.right())
                .step_by(width.max(1) as usize)
                .filter_map(move |x| Area::new(x, y, width, height).within(&self))
        })
    }
}

/// A piece of the screen in ordinary memory. Colours are `0x00RRGGBB`.
pub struct Tile<'a> {
    area: Area,
    pixels: &'a mut [u32],
}

impl<'a> Tile<'a> {
    /// A tile of one colour. `None` if `pixels` is too small for `area`.
    pub fn new(area: Area, pixels: &'a mut [u32], colour: u32) -> Option<Self> {
        let width = usize::try_from(area.width).ok()?;
        let height = usize::try_from(area.height).ok()?;
        let pixels = pixels.get_mut(..width.checked_mul(height)?)?;
        pixels.fill(colour);
        Some(Self { area, pixels })
    }

    pub fn area(&self) -> Area {
        self.area
    }

    /// Rows one after another, each `area.width` long.
    pub fn pixels(&self) -> &[u32] {
        self.pixels
    }

    /// Mix `colour` into one pixel, `cover` of [`FULL`] parts. Does nothing
    /// outside the tile.
    fn mix(&mut self, x: i32, y: i32, colour: u32, cover: u32) {
        let (column, row) = (x - self.area.x, y - self.area.y);
        if !(0..self.area.width).contains(&column) || !(0..self.area.height).contains(&row) {
            return;
        }
        let pixel = &mut self.pixels[(row * self.area.width + column) as usize];
        let part = |shift: u32| {
            let (below, above) = (*pixel >> shift & 0xFF, colour >> shift & 0xFF);
            ((below * (FULL - cover) + above * cover + FULL / 2) / FULL) << shift
        };
        *pixel = part(16) | part(8) | part(0);
    }

    /// Fill a rectangle.
    pub fn fill(&mut self, area: Area, colour: u32) {
        self.each_pixel(area, colour, |_, _| FULL);
    }

    /// Draw a shape with smooth edges.
    pub fn shape(&mut self, shape: &Shape, colour: u32) {
        self.each_pixel(shape.bounds(), colour, |x, y| shape.cover(x, y));
    }

    /// Draw text on one line, each font pixel `scale` pixels wide and high.
    /// Characters the font does not have become "?".
    pub fn text(&mut self, x: i32, y: i32, scale: i32, text: &str, colour: u32) {
        for (i, c) in (0..).zip(text.chars()) {
            let c = if matches!(c, ' '..='~') {
                c as u8
            } else {
                b'?'
            };
            let left = x + i * font::WIDTH * scale;
            let cell = Area::new(left, y, font::WIDTH * scale, font::HEIGHT * scale);
            let glyph = font::glyph(c);
            self.each_pixel(cell, colour, |px, py| {
                let row = glyph[((py - y) / scale) as usize];
                u32::from(row >> (7 - (px - left) / scale) & 1) * FULL
            });
        }
    }

    /// Draw the wordmark, stretched to `area`, with the accent letters in
    /// their own colour.
    pub fn wordmark(&mut self, area: Area, colour: u32, accent: u32) {
        use brand::{WORDMARK_ACCENT, WORDMARK_HEIGHT, WORDMARK_WIDTH};
        // Smaller than the mask: average it. Larger: mix neighbours, or its
        // pixels show as blocks.
        let smooth = area.height > WORDMARK_HEIGHT;
        // Position in the mask of sample `i` of 4 in pixel `at`, in 1/256
        // columns or rows, from the middle of the first one.
        let sample = |at: i32, i: i32, mask: i32, size: i32| {
            ((i64::from(at * 8 + 2 * i + 1) * i64::from(mask) * 32) / i64::from(size)) as i32 - 128
        };
        for (middle, colour) in [(false, colour), (true, accent)] {
            self.each_pixel(area, colour, |x, y| {
                let (x, y) = (x - area.x, y - area.y);
                let column = (2 * x + 1) * WORDMARK_WIDTH / (2 * area.width);
                if (WORDMARK_ACCENT.0..WORDMARK_ACCENT.1).contains(&column) != middle {
                    return 0;
                }
                let mut sum = 0;
                for i in 0..4 {
                    let my = sample(y, i, WORDMARK_HEIGHT, area.height);
                    for j in 0..4 {
                        sum += mask_at(sample(x, j, WORDMARK_WIDTH, area.width), my, smooth);
                    }
                }
                // 16 samples of at most 15 * 256 * 256.
                (sum / (15 * 16)) * FULL / (256 * 256)
            });
        }
    }

    fn each_pixel(&mut self, area: Area, colour: u32, cover: impl Fn(i32, i32) -> u32) {
        let Some(area) = area.within(&self.area) else {
            return;
        };
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                match cover(x, y) {
                    0 => {}
                    cover => self.mix(x, y, colour, cover),
                }
            }
        }
    }
}

/// The wordmark's mask at a point given in 1/256 columns and rows, mixed
/// from its four neighbours if `smooth`. Up to 15 * 256 * 256.
fn mask_at(x: i32, y: i32, smooth: bool) -> u32 {
    let level = |column: i32, row: i32| {
        if !(0..brand::WORDMARK_WIDTH).contains(&column)
            || !(0..brand::WORDMARK_HEIGHT).contains(&row)
        {
            return 0;
        }
        let at = row * brand::WORDMARK_WIDTH + column;
        let byte = brand::WORDMARK[(at / 2) as usize];
        u32::from(if at % 2 == 0 { byte >> 4 } else { byte & 15 })
    };
    if !smooth {
        return level((x + 128) >> 8, (y + 128) >> 8) * 256 * 256;
    }
    let (column, row) = (x >> 8, y >> 8);
    let (right, down) = ((x & 0xFF) as u32, (y & 0xFF) as u32);
    let mix = |row| level(column, row) * (256 - right) + level(column + 1, row) * right;
    mix(row) * (256 - down) + mix(row + 1) * down
}

/// A pixel that is covered completely. Edges are smoothed with 8 by 8
/// samples in each pixel.
const FULL: u32 = SAMPLES * SAMPLES;
const SAMPLES: u32 = 8;

/// Shapes are placed in 1/64 of a pixel.
pub const PIXEL: i32 = 64;

/// Everything within `radius` of the straight line from `from` to `to`: a
/// thick line with round ends, or a dot if both are the same point. Lengths
/// are in [`PIXEL`]ths.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub from: (i32, i32),
    pub to: (i32, i32),
    pub radius: i32,
}

impl Shape {
    /// The pixels the shape can touch.
    fn bounds(&self) -> Area {
        let span = |a: i32, b: i32| {
            let first = (a.min(b) - self.radius).div_euclid(PIXEL);
            let last = (a.max(b) + self.radius).div_euclid(PIXEL);
            (first, last - first + 1)
        };
        let (x, width) = span(self.from.0, self.to.0);
        let (y, height) = span(self.from.1, self.to.1);
        Area::new(x, y, width, height)
    }

    /// How much of a pixel the shape covers, up to [`FULL`].
    fn cover(&self, x: i32, y: i32) -> u32 {
        let (x, y) = (x * PIXEL, y * PIXEL);
        // Most pixels are far from the edge. No point of a pixel is a whole
        // pixel away from its middle.
        let middle = (x + PIXEL / 2, y + PIXEL / 2);
        if !self.contains(middle, self.radius + PIXEL) {
            return 0;
        }
        if self.radius > PIXEL && self.contains(middle, self.radius - PIXEL) {
            return FULL;
        }
        let step = PIXEL / SAMPLES as i32;
        let mut cover = 0;
        for i in 0..SAMPLES as i32 {
            for j in 0..SAMPLES as i32 {
                let point = (x + i * step + step / 2, y + j * step + step / 2);
                cover += u32::from(self.contains(point, self.radius));
            }
        }
        cover
    }

    fn contains(&self, point: (i32, i32), radius: i32) -> bool {
        let away = |from: (i32, i32), to: (i32, i32)| {
            (
                i64::from(to.0) - i64::from(from.0),
                i64::from(to.1) - i64::from(from.1),
            )
        };
        let square = |v: (i64, i64)| i128::from(v.0 * v.0 + v.1 * v.1);
        let reach = i128::from(radius) * i128::from(radius);
        let (line, start) = (away(self.from, self.to), away(self.from, point));
        let along = i128::from(line.0 * start.0 + line.1 * start.1);
        let length = square(line);
        if along <= 0 {
            square(start) <= reach
        } else if along >= length {
            square(away(self.to, point)) <= reach
        } else {
            let across = i128::from(line.0 * start.1 - line.1 * start.0);
            across * across <= reach * length
        }
    }
}

/// Order of the colours in a 32-bit pixel of display memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Blue in the lowest byte.
    Xrgb,
    /// Red in the lowest byte.
    Xbgr,
}

impl Format {
    /// From the `format` property of a `simple-framebuffer` node.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "x8r8g8b8" | "a8r8g8b8" => Some(Self::Xrgb),
            "x8b8g8r8" | "a8b8g8r8" => Some(Self::Xbgr),
            _ => None,
        }
    }

    /// The value to store for a `0x00RRGGBB` colour. The unused byte is set,
    /// in case the display takes it for opacity.
    pub fn pixel(self, colour: u32) -> u32 {
        0xFF00_0000
            | match self {
                Self::Xrgb => colour & 0xFF_FFFF,
                Self::Xbgr => colour.swap_bytes() >> 8,
            }
    }
}

/// Display memory as the firmware describes it, checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    width: u32,
    height: u32,
    line_bytes: u32,
    format: Format,
}

/// Why a description of display memory cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceError {
    Empty,
    UnknownFormat,
    /// Shorter than a line of pixels, or no whole number of them.
    LineLength,
    /// The lines do not fit into the stated size.
    TooSmall,
}

impl Surface {
    /// `size` is the length of the display memory in bytes.
    pub fn new(
        width: u32,
        height: u32,
        line_bytes: u32,
        format: &str,
        size: u64,
    ) -> Result<Self, SurfaceError> {
        if width == 0 || height == 0 {
            return Err(SurfaceError::Empty);
        }
        let format = Format::from_name(format).ok_or(SurfaceError::UnknownFormat)?;
        if u64::from(line_bytes) < u64::from(width) * 4 || !line_bytes.is_multiple_of(4) {
            return Err(SurfaceError::LineLength);
        }
        // Two 32-bit numbers: their product fits.
        if u64::from(height) * u64::from(line_bytes) > size {
            return Err(SurfaceError::TooSmall);
        }
        Ok(Self {
            width,
            height,
            line_bytes,
            format,
        })
    }

    /// Bytes from the first line to the end of the last one.
    pub fn bytes(&self) -> u64 {
        u64::from(self.height) * u64::from(self.line_bytes)
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Where a pixel is, in bytes from the start. `None` off the screen.
    pub fn offset(&self, x: u32, y: u32) -> Option<u64> {
        (x < self.width && y < self.height)
            .then(|| u64::from(y) * u64::from(self.line_bytes) + u64::from(x) * 4)
    }
}

#[cfg(test)]
mod tests;
