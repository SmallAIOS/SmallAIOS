// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The part of the boot screen that shows a prompt and its answer while it is
//! produced. Text wraps at words and scrolls. It never leaves its area, and
//! only characters that differ from what is on the screen are drawn.

use super::picture::{Layout, BACKGROUND};
use super::{brand, Tile};

/// More would be hard to read, whatever the screen's width.
pub(super) const MAX_COLUMNS: usize = 100;
pub(super) const MAX_LINES: usize = 24;

/// Who speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// The prompt, and what the kernel says about the answer.
    Kernel,
    /// The model.
    Model,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Letter(u8, Voice);

const EMPTY: Letter = Letter(b' ', Voice::Model);

type Page = [[Letter; MAX_COLUMNS]; MAX_LINES];

/// The text, and what of it has been drawn.
pub struct Talk {
    layout: Layout,
    columns: usize,
    lines: usize,
    wanted: Page,
    shown: Page,
    line: usize,
    /// Where the next character goes; `columns` if the line is full.
    column: usize,
}

impl Talk {
    /// `None` if the picture has no room for text: see
    /// [`Layout::with_talk`].
    pub fn new(layout: Layout) -> Option<Self> {
        let (columns, lines) = layout.talk_size()?;
        Some(Self {
            layout,
            columns: columns.min(MAX_COLUMNS),
            lines: lines.min(MAX_LINES),
            wanted: [[EMPTY; MAX_COLUMNS]; MAX_LINES],
            shown: [[EMPTY; MAX_COLUMNS]; MAX_LINES],
            line: 0,
            column: 0,
        })
    }

    /// Add text. Characters the font does not have become "?".
    pub fn write(&mut self, voice: Voice, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => self.next_line(),
                // Between two words one of which ends the line.
                ' ' if self.column == self.columns => self.next_line(),
                _ => {
                    if self.column == self.columns {
                        self.wrap();
                    }
                    let c = if matches!(c, ' '..='~') {
                        c as u8
                    } else {
                        b'?'
                    };
                    self.wanted[self.line][self.column] = Letter(c, voice);
                    self.column += 1;
                }
            }
        }
    }

    /// The line is full, and its last word goes on: move that word down. A
    /// word as long as the line is cut.
    fn wrap(&mut self) {
        let full = self.wanted[self.line];
        let word = full[..self.columns]
            .iter()
            .rposition(|l| l.0 == b' ')
            .map_or(self.columns, |space| space + 1);
        self.wanted[self.line][word..].fill(EMPTY);
        self.next_line();
        let moved = &full[word..self.columns];
        self.wanted[self.line][..moved.len()].copy_from_slice(moved);
        self.column = moved.len();
    }

    fn next_line(&mut self) {
        if self.line + 1 < self.lines {
            self.line += 1;
        } else {
            self.wanted.copy_within(1..self.lines, 0);
            self.wanted[self.line] = [EMPTY; MAX_COLUMNS];
        }
        self.column = 0;
    }

    /// Draw what changed, in pieces that fit into `buffer`, and hand each one
    /// to `put`.
    pub fn update(&mut self, buffer: &mut [u32], mut put: impl FnMut(&Tile)) {
        for line in 0..self.lines {
            for column in 0..self.columns {
                let wanted = self.wanted[line][column];
                if self.shown[line][column] == wanted {
                    continue;
                }
                let colour = match wanted.1 {
                    Voice::Kernel => brand::MUTED,
                    Voice::Model => brand::PALE,
                };
                let cell = self.layout.talk_character(line, column);
                let rows = buffer.len() as i32 / cell.width;
                for piece in cell.pieces(cell.width, rows) {
                    if let Some(mut tile) = Tile::new(piece, buffer, BACKGROUND) {
                        self.layout.letter(&mut tile, cell, wanted.0, colour);
                        put(&tile);
                    }
                }
                self.shown[line][column] = wanted;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::super::panel::rows_before;
    use super::super::picture::Picture;
    use super::super::Area;
    use super::*;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    fn talk(width: u32, height: u32) -> Talk {
        let rows = rows_before("0.2.1", "x");
        let picture = Picture {
            rows: &rows,
            note: "a note",
        };
        Talk::new(Layout::with_talk(width, height, &picture).unwrap()).unwrap()
    }

    /// Lines without the spaces at their ends, up to the last with text.
    fn text(t: &Talk) -> Vec<String> {
        let mut all: Vec<String> = t.wanted[..t.lines]
            .iter()
            .map(|l| {
                let line: String = l.iter().map(|l| l.0 as char).collect();
                line.trim_end().into()
            })
            .collect();
        while all.last().is_some_and(|l| l.is_empty()) {
            all.pop();
        }
        all
    }

    #[test]
    fn the_orins_screen_holds_the_longest_answer() {
        let t = talk(1280, 1024);
        // The network's row takes one.
        let lines = if cfg!(feature = "orin-net") { 8 } else { 9 };
        assert_eq!((t.columns, t.lines), (76, lines));
        let t = talk(640, 480);
        assert!(t.columns >= 70 && t.lines >= 6, "{} {}", t.columns, t.lines);
        for (width, height) in [(8192, 480), (640, 8192), (3840, 2160), (8192, 8192)] {
            let t = talk(width, height);
            assert!((40..=MAX_COLUMNS).contains(&t.columns));
            assert!((6..=MAX_LINES).contains(&t.lines));
        }
        let picture = Picture {
            rows: &[],
            note: "",
        };
        assert!(Talk::new(Layout::new(1280, 1024, &picture).unwrap()).is_none());
    }

    #[test]
    fn words_wrap_and_long_ones_are_cut() {
        let mut t = talk(640, 480);
        t.columns = 10;
        t.write(Voice::Model, "The capital of France");
        assert_eq!(text(&t), ["The", "capital of", "France"]);

        let mut t = talk(640, 480);
        t.columns = 10;
        // Exactly full, then a space, a line end, or nothing.
        t.write(Voice::Model, "0123456789 abc\n0123456789\n\nx");
        assert_eq!(text(&t), ["0123456789", "abc", "0123456789", "", "x"]);

        let mut t = talk(640, 480);
        t.columns = 10;
        t.write(Voice::Model, "a 0123456789ABCDEF");
        assert_eq!(text(&t), ["a", "0123456789", "ABCDEF"]);
    }

    #[test]
    fn pieces_give_the_same_as_the_whole() {
        let whole = "One two, three four-five six\nseven eightnineteneleven twelve  x ";
        let mut expected = talk(640, 480);
        expected.columns = 11;
        expected.write(Voice::Model, whole);
        for size in 1..7 {
            let mut t = talk(640, 480);
            t.columns = 11;
            let bytes: Vec<char> = whole.chars().collect();
            for piece in bytes.chunks(size) {
                t.write(Voice::Model, &piece.iter().collect::<String>());
            }
            assert_eq!(text(&t), text(&expected), "{size}");
        }
    }

    #[test]
    fn what_does_not_fit_scrolls_away_and_odd_characters_are_marked() {
        let mut t = talk(640, 480);
        for i in 0..100 {
            t.write(Voice::Model, &std::format!("\nline {i}"));
        }
        let shown = text(&t);
        assert_eq!(shown.len(), t.lines);
        assert_eq!(shown[0], std::format!("line {}", 100 - t.lines));
        assert_eq!(shown[t.lines - 1], "line 99");

        let mut t = talk(640, 480);
        t.write(Voice::Kernel, "a\tb\u{1b}[2J\u{e9}\u{4e2d}\r\u{7f}\0");
        assert_eq!(text(&t), ["a?b?[2J?????"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "whole screens are too slow")]
    fn drawing_stays_inside_and_only_draws_changes() {
        for (width, height) in [(640, 480), (1280, 1024), (1920, 1080)] {
            let mut t = talk(width, height);
            let area = t.layout.talk;
            let screen = Area::new(0, 0, width as i32, height as i32);
            let mut pixels = vec![BACKGROUND; (width * height) as usize];
            // Smaller than a character.
            let mut buffer = vec![0; 100];
            let mut written = 0;
            let mut draw = |t: &mut Talk, pixels: &mut Vec<u32>| {
                written = 0;
                t.update(&mut buffer, |tile| {
                    let at = tile.area();
                    assert_eq!(at.within(&area), Some(at));
                    for (i, &p) in (0..).zip(tile.pixels()) {
                        let (x, y) = (at.x + i % at.width, at.y + i / at.width);
                        pixels[(y * screen.width + x) as usize] = p;
                        written += 1;
                    }
                });
                written
            };
            assert_eq!(draw(&mut t, &mut pixels), 0);
            // Fill it to every edge, and go on.
            t.write(Voice::Kernel, &"W".repeat(t.columns * t.lines));
            draw(&mut t, &mut pixels);
            t.write(Voice::Model, "\n\nThe end");
            draw(&mut t, &mut pixels);
            assert_eq!(draw(&mut t, &mut pixels), 0);

            // The same page drawn at once.
            let mut at_once = vec![BACKGROUND; pixels.len()];
            t.shown = [[EMPTY; MAX_COLUMNS]; MAX_LINES];
            draw(&mut t, &mut at_once);
            assert!(pixels == at_once);
            assert!(pixels.contains(&brand::MUTED) && pixels.contains(&brand::PALE));

            let cell = t.layout.talk_character(0, 0);
            t.write(Voice::Model, ".");
            assert_eq!(draw(&mut t, &mut pixels), cell.width * cell.height);
        }
    }
}
