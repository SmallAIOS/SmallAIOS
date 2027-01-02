// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The boot screen: the logo, the name, a few lines of facts and a note at
//! the bottom.

use super::talk::{MAX_COLUMNS, MAX_LINES};
use super::{brand, font, Area, Shape, Tile, PIXEL};

/// The colour of the empty screen.
pub const BACKGROUND: u32 = brand::INK;

/// Smallest screen the picture is made for.
pub const MIN_WIDTH: u32 = 640;
pub const MIN_HEIGHT: u32 = 480;
/// Anything larger is taken for a wrong value.
pub const MAX_SIDE: u32 = 8192;
/// More lines than this do not fit on the smallest screen.
pub const MAX_ROWS: usize = if cfg!(feature = "orin-net") { 7 } else { 6 };

/// Characters for the names of the facts, with the space after them.
pub(super) const LABEL_COLUMNS: usize = 13;
/// Narrowest space for the facts themselves, so that short ones stand still.
pub(super) const MIN_VALUE_COLUMNS: usize = 16;

/// A named fact, such as "Version" and "0.2.1".
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub label: &'a str,
    pub value: &'a str,
}

/// What the screen says. Text that is too long is cut off.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    pub rows: &'a [Row<'a>],
    pub note: &'a str,
}

/// Where everything goes on a screen of a certain size.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub mark: Area,
    pub wordmark: Area,
    pub rows: Area,
    pub note: Area,
    /// For a prompt and its answer. Empty unless asked for.
    pub talk: Area,
    /// Size of a font pixel.
    scale: i32,
}

impl Layout {
    /// `None` if the screen is too small or its size makes no sense, or if
    /// there are too many rows.
    pub fn new(width: u32, height: u32, picture: &Picture) -> Option<Self> {
        Self::arrange(width, height, picture, false)
    }

    /// As [`Self::new`], but with a smaller logo, and the space won by that
    /// below the facts, for [`super::talk::Talk`].
    pub fn with_talk(width: u32, height: u32, picture: &Picture) -> Option<Self> {
        Self::arrange(width, height, picture, true)
    }

    fn arrange(width: u32, height: u32, picture: &Picture, talk: bool) -> Option<Self> {
        if !(MIN_WIDTH..=MAX_SIDE).contains(&width)
            || !(MIN_HEIGHT..=MAX_SIDE).contains(&height)
            || picture.rows.len() > MAX_ROWS
        {
            return None;
        }
        let (width, height) = (width as i32, height as i32);
        // Lengths follow the shorter side, seen as a 4:3 screen.
        let part = |per_mille: i32| height.min(width * 3 / 4) * per_mille / 1000;
        let centred = |y: i32, w: i32, h: i32| Area::new((width - w) / 2, y, w, h);

        let scale = (width / MIN_WIDTH as i32).min(height / MIN_HEIGHT as i32);
        let (column, line) = (font::WIDTH * scale, font::HEIGHT * scale);
        let most_columns = (width / column - 4) as usize;

        let note_columns = picture.note.chars().count().min(most_columns);
        let note_y = height - part(50) - line;
        let note = centred(note_y, note_columns as i32 * column, line);

        let value_columns = picture
            .rows
            .iter()
            .map(|row| row.value.chars().count())
            .fold(MIN_VALUE_COLUMNS, usize::max)
            .min(most_columns - LABEL_COLUMNS);
        let rows_width = (LABEL_COLUMNS + value_columns) as i32 * column;
        let rows_height = picture.rows.len() as i32 * row_height(scale);

        let (mark, gap, word_height, rows_gap) = if talk {
            (part(170), part(20), part(60), part(30))
        } else {
            (part(330), part(35), part(75), part(60))
        };
        let word_width = word_height * brand::WORDMARK_WIDTH / brand::WORDMARK_HEIGHT;
        let stack = mark + gap + word_height + rows_gap + rows_height;
        // The logo and the facts together sit in the middle of what the note
        // leaves free, or at the top if text follows.
        let mark_y = if talk { part(40) } else { (note_y - stack) / 2 };
        let word_y = mark_y + mark + gap;
        let rows_y = word_y + word_height + rows_gap;
        let talk = if talk {
            let top = mark_y + stack + part(30);
            let lines = ((note_y - part(25) - top) / talk_height(scale)).min(MAX_LINES as i32);
            let columns = most_columns.min(MAX_COLUMNS) as i32;
            centred(top, columns * column, lines * talk_height(scale))
        } else {
            Area::new(0, 0, 0, 0)
        };
        Some(Self {
            mark: centred(mark_y, mark, mark),
            wordmark: centred(word_y, word_width, word_height),
            rows: centred(rows_y, rows_width, rows_height),
            note,
            talk,
            scale,
        })
    }

    /// The parts of the screen that are not just [`BACKGROUND`], the most
    /// useful first: if drawing ends early, the note about the serial
    /// console should be there.
    pub fn parts(&self) -> [Area; 4] {
        [self.note, self.rows, self.wordmark, self.mark]
    }

    /// The place of one character of a row. Column 0 is the label's first.
    pub(super) fn character(&self, row: usize, column: usize) -> Area {
        let (width, height) = (font::WIDTH * self.scale, font::HEIGHT * self.scale);
        Area::new(
            self.rows.x + column as i32 * width,
            self.rows.y + row as i32 * row_height(self.scale),
            width,
            height,
        )
    }

    /// Columns and lines of [`Self::talk`], if there is one.
    pub(super) fn talk_size(&self) -> Option<(usize, usize)> {
        let columns = self.talk.width / (font::WIDTH * self.scale);
        let lines = self.talk.height / talk_height(self.scale);
        (columns > 0 && lines > 0).then_some((columns as usize, lines as usize))
    }

    /// The place of one character of a prompt or an answer.
    pub(super) fn talk_character(&self, line: usize, column: usize) -> Area {
        let (width, height) = (font::WIDTH * self.scale, font::HEIGHT * self.scale);
        Area::new(
            self.talk.x + column as i32 * width,
            self.talk.y + line as i32 * talk_height(self.scale),
            width,
            height,
        )
    }

    /// Draw one character at a place from [`Self::character`] or
    /// [`Self::talk_character`].
    pub(super) fn letter(&self, tile: &mut Tile, place: Area, letter: u8, colour: u32) {
        let text = [letter];
        let text = core::str::from_utf8(&text).unwrap_or("?");
        tile.text(place.x, place.y, self.scale, text, colour);
    }

    /// Draw what falls into `tile`, which has the background colour already.
    pub fn draw(&self, picture: &Picture, tile: &mut Tile) {
        mark(self.mark, tile);
        tile.wordmark(self.wordmark, brand::PALE, brand::SIGNAL);

        let column = font::WIDTH * self.scale;
        let value_x = self.rows.x + LABEL_COLUMNS as i32 * column;
        for (i, row) in (0..).zip(picture.rows) {
            let y = self.rows.y + i * row_height(self.scale);
            let mut text = |x, end, text, colour| {
                tile.text(x, y, self.scale, cut(text, (end - x) / column), colour)
            };
            text(self.rows.x, value_x - column, row.label, brand::MUTED);
            text(value_x, self.rows.right(), row.value, brand::PALE);
        }

        let note = cut(picture.note, self.note.width / column);
        tile.text(self.note.x, self.note.y, self.scale, note, brand::MUTED);
    }
}

const fn row_height(scale: i32) -> i32 {
    (font::HEIGHT + 4) * scale
}

const fn talk_height(scale: i32) -> i32 {
    (font::HEIGHT + 2) * scale
}

/// The first `columns` characters of a text.
fn cut(text: &str, columns: i32) -> &str {
    match text.char_indices().nth(columns.max(0) as usize) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// The logo's mark in a square area: the lines, then the dots on them.
pub fn mark(area: Area, tile: &mut Tile) {
    let length =
        |v: i32| (i64::from(v) * i64::from(area.width * PIXEL) / i64::from(brand::BOX)) as i32;
    let point = |x, y| (area.x * PIXEL + length(x), area.y * PIXEL + length(y));
    let mut line = |from, to, radius, colour| {
        tile.shape(
            &Shape {
                from,
                to,
                radius: length(radius),
            },
            colour,
        )
    };
    for [x0, y0, x1, y1] in brand::LINES {
        line(
            point(x0, y0),
            point(x1, y1),
            brand::LINE_WIDTH / 2,
            brand::SLATE,
        );
    }
    for [x, y, radius] in brand::DOTS {
        line(point(x, y), point(x, y), radius, brand::PALE);
    }
    let [x, y, radius] = brand::OUTPUT_DOT;
    line(point(x, y), point(x, y), radius, brand::SIGNAL);
}
