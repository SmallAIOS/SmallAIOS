// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The part of the boot screen that changes while the kernel runs. Only
//! characters that differ from what is on the screen are drawn.

use core::fmt::Write;

use super::picture::{Layout, Row, LABEL_COLUMNS, MAX_ROWS, MIN_VALUE_COLUMNS};
use super::{brand, Tile};
use crate::thermal::{tenths, Reading, Rotation};

/// Rows above the panel's own: version and machine.
const FIRST_ROW: usize = 2;
#[cfg(not(feature = "orin-net"))]
const LABELS: [&str; 4] = ["Status", "Uptime", "Temperature", "Fan"];
#[cfg(feature = "orin-net")]
const LABELS: [&str; 5] = ["Status", "Uptime", "Temperature", "Fan", "Network"];
/// Every value fits into this, whatever the machine is called.
const COLUMNS: usize = MIN_VALUE_COLUMNS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Alive, but no inference is accepted. The console says why.
    NoWork,
    /// A fatal error. Nothing changes after this.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fan {
    NotMonitored,
    /// Told to run at full speed, and what its speed signal says.
    Full(Rotation, Option<u32>),
}

#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub status: Status,
    pub uptime_s: u64,
    /// `None` if this kernel does not watch the temperature.
    pub temperature: Option<Reading>,
    pub fan: Fan,
    #[cfg(feature = "orin-net")]
    pub network: Network,
}

/// What the network driver says.
#[cfg(feature = "orin-net")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    /// No driver was started.
    Off,
    Starting,
    /// It gave up. The console says why.
    Stopped,
    NoLink,
    /// Speed in Mb/s, and frames received.
    Link(u32, u64),
}

/// One line of text, filled up with spaces. Longer text is cut off.
struct Line {
    text: [u8; COLUMNS],
    used: usize,
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &byte in s.as_bytes() {
            let place = self.text.get_mut(self.used).ok_or(core::fmt::Error)?;
            *place = byte;
            self.used += 1;
        }
        Ok(())
    }
}

fn line(write: impl FnOnce(&mut Line) -> core::fmt::Result) -> [u8; COLUMNS] {
    let mut line = Line {
        text: [b' '; COLUMNS],
        used: 0,
    };
    // Fails only when the line is full, and then it is cut off.
    let _ = write(&mut line);
    line.text
}

impl Facts {
    pub(super) fn lines(&self) -> [[u8; COLUMNS]; LABELS.len()] {
        let status = line(|l| {
            l.write_str(match self.status {
                Status::Running => "running",
                Status::NoWork => "no work accepted",
                Status::Stopped => "STOPPED",
            })
        });
        let uptime = line(|l| {
            let (minutes, seconds) = (self.uptime_s / 60, self.uptime_s % 60);
            write!(l, "{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds)
        });
        let temperature = line(|l| match self.temperature {
            None => l.write_str("not monitored"),
            Some(Reading::Unknown(_)) => l.write_str("unknown"),
            Some(Reading::Known(value, _)) => {
                let (negative, whole, tenth) = tenths(value);
                write!(l, "{}{whole}.{tenth} C", if negative { "-" } else { "" })
            }
        });
        let fan = line(|l| match self.fan {
            Fan::NotMonitored => l.write_str("not monitored"),
            Fan::Full(Rotation::Stopped, _) => l.write_str("NOT TURNING"),
            Fan::Full(Rotation::NotChecked, _) => l.write_str("full, unchecked"),
            Fan::Full(Rotation::Turning, Some(rpm)) => write!(l, "full, {rpm} rpm"),
            Fan::Full(Rotation::Turning, None) => l.write_str("full"),
        });
        #[cfg(feature = "orin-net")]
        let network = line(|l| match self.network {
            Network::Off => l.write_str("off"),
            Network::Starting => l.write_str("starting"),
            Network::Stopped => l.write_str("STOPPED"),
            Network::NoLink => l.write_str("no link"),
            Network::Link(speed, received) => write!(l, "{speed}, in {received}"),
        });
        [
            status,
            uptime,
            temperature,
            fan,
            #[cfg(feature = "orin-net")]
            network,
        ]
    }
}

/// The rows of the picture before the panel runs: no labels yet for what
/// nobody has measured, but room for them.
pub fn rows_before<'a>(version: &'a str, machine: &'a str) -> [Row<'a>; MAX_ROWS] {
    const EMPTY: Row = Row {
        label: "",
        value: "",
    };
    let row = |label, value| Row { label, value };
    [
        row("Version", version),
        row("Machine", machine),
        // The last word on this screen may come before the kernel has
        // started, so it must not promise more.
        row(LABELS[0], "starting"),
        EMPTY,
        EMPTY,
        EMPTY,
        #[cfg(feature = "orin-net")]
        EMPTY,
    ]
}

/// What the panel has drawn so far.
pub struct Panel {
    layout: Layout,
    /// 0 for a character that is not known.
    shown: [[u8; LABEL_COLUMNS + COLUMNS]; LABELS.len()],
}

impl Panel {
    /// `layout` must be that of a picture with [`rows_before`].
    pub const fn new(layout: Layout) -> Self {
        Self {
            layout,
            shown: [[0; LABEL_COLUMNS + COLUMNS]; LABELS.len()],
        }
    }

    /// Draw what changed, in pieces that fit into `buffer`, and hand each one
    /// to `put`.
    pub fn update(&mut self, facts: &Facts, buffer: &mut [u32], mut put: impl FnMut(&Tile)) {
        for (i, value) in facts.lines().iter().enumerate() {
            let label = LABELS[i].as_bytes();
            for column in 0..LABEL_COLUMNS + COLUMNS {
                let (wanted, colour) = match column.checked_sub(LABEL_COLUMNS) {
                    None => (label.get(column).copied().unwrap_or(b' '), brand::MUTED),
                    Some(column) => (value[column], brand::PALE),
                };
                if self.shown[i][column] == wanted {
                    continue;
                }
                let cell = self.layout.character(FIRST_ROW + i, column);
                let rows = buffer.len() as i32 / cell.width;
                for piece in cell.pieces(cell.width, rows) {
                    if let Some(mut tile) = Tile::new(piece, buffer, super::picture::BACKGROUND) {
                        self.layout.letter(&mut tile, cell, wanted, colour);
                        put(&tile);
                    }
                }
                self.shown[i][column] = wanted;
            }
        }
    }
}
