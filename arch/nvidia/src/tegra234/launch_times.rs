// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Stage S0 of OpenSpec `orin-llm-speed-v1`: how long each part of a launch of
//! step 10 takes, and nothing else. No part is done in another way or order.
//!
//! Each launch is cut into parts that follow one another without a gap: a part
//! ends where the next one begins ([`Step::lap`]). So the parts beside the kernel
//! must add up to the time beside a launch that `answer_run.rs` measures with its
//! own two readings. If they do not within 5 %, serial says so, and the split is
//! not to be used.
//!
//! Without the feature `launch-times` nothing here reads the counter or prints.

use core::fmt;

use super::compute::Step;
use super::matrix::Shape;
use super::steps::{Board, Failure};
use super::vector_run::Times;

/// Whether this image measures.
pub(super) const ON: bool = cfg!(feature = "launch-times");

/// So many thousandths may be missing from the whole.
const MARGIN: u128 = 50;

/// What ends with a call of [`Step::lap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lap {
    /// The vector and the signs in each row are written, all is checked by the
    /// second reader, and the work gate asked: up to the doorbell.
    Prepare,
    /// From the doorbell to the look that has found the mark.
    Mark,
    /// One of the three flushes, in their order.
    Flush(usize),
    /// The CPU's copies of what the GPU wrote are dropped.
    Drop,
    /// The results are read and judged.
    Read,
    /// The guard bands beside them.
    Beside,
    /// The error registers.
    Errors,
    /// Not in a launch: a look after the PMU between two of them.
    Pmu,
    /// Nor this: the look at all memory every few seconds.
    Memory,
}

const LAPS: usize = 11;

impl Lap {
    const fn place(self) -> usize {
        match self {
            Self::Prepare => 0,
            Self::Flush(which) => 1 + which % 3,
            Self::Drop => 4,
            Self::Read => 5,
            Self::Beside => 6,
            Self::Errors => 7,
            Self::Mark => 8,
            Self::Pmu => 9,
            Self::Memory => 10,
        }
    }
}

/// The parts beside the kernel are the first so many places.
const BESIDE: usize = 8;
/// A model has five shapes of launches. What comes beyond is counted together.
const SHAPES: usize = 6;

/// The sums of one part of step 10, in counts of the board's counter.
#[derive(Debug, Clone, Copy)]
pub(super) struct Laps {
    last: u64,
    sums: [u64; LAPS],
    /// Flushes that were not done at the first look, for each of the three.
    busy: [u64; 3],
    shapes: [Option<(Shape, Times)>; SHAPES],
}

impl Laps {
    pub const NONE: Self = Self {
        last: 0,
        sums: [0; LAPS],
        busy: [0; 3],
        shapes: [None; SHAPES],
    };

    fn add(&mut self, lap: Lap, now: u64) {
        self.sums[lap.place()] += now.wrapping_sub(self.last);
        self.last = now;
    }

    fn launched(&mut self, shape: Shape, took: u64) {
        // The last place is for every shape that finds no other.
        let found = self.shapes.iter().position(|known| match known {
            Some((known, _)) => *known == shape,
            None => true,
        });
        let place = &mut self.shapes[found.unwrap_or(SHAPES - 1)];
        place.get_or_insert((shape, Times::NONE)).1.add(took);
    }

    /// Microseconds of a launch's part, in the mean and in tenths.
    fn mean(&self, counts: u64, launches: u64, frequency: u64) -> Tenths {
        let all = u128::from(launches.max(1)) * u128::from(frequency.max(1));
        Tenths((u128::from(counts) * 10_000_000 / all) as u64)
    }

    /// Whether the parts add up to what was measured beside the launches, in
    /// microseconds.
    fn adds_up(&self, beside: u64, frequency: u64) -> bool {
        let parts: u64 = self.sums[..BESIDE].iter().sum();
        let parts = u128::from(parts) * 1_000_000 / u128::from(frequency.max(1));
        let whole = u128::from(beside);
        parts.abs_diff(whole) * 1000 <= whole * MARGIN
    }
}

/// A number of tenths as `12.3`.
struct Tenths(u64);

impl fmt::Display for Tenths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0 / 10, self.0 % 10)
    }
}

struct EachShape<'a>(&'a [Option<(Shape, Times)>; SHAPES]);

impl fmt::Display for EachShape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (number, (shape, times)) in self.0.iter().flatten().enumerate() {
            let comma = if number == 0 { "" } else { "," };
            write!(
                f,
                "{comma} {shape} {} times {} us",
                times.count,
                times.mean()
            )?;
        }
        Ok(())
    }
}

impl<B: Board> Step<'_, '_, B> {
    /// A part of step 10 begins.
    pub(super) fn laps_begin(&mut self) {
        if ON {
            self.own.answered.laps = Laps::NONE;
            self.lap_from_here();
        }
    }

    /// The next part begins now. What was since the last one counts nowhere.
    pub(super) fn lap_from_here(&mut self) {
        if ON {
            self.own.answered.laps.last = self.going.board.now();
        }
    }

    /// A part ends, and the next one begins.
    pub(super) fn lap(&mut self, lap: Lap) {
        if ON {
            let now = self.going.board.now();
            self.own.answered.laps.add(lap, now);
        }
    }

    /// One of the three flushes was not done at the first look.
    pub(super) fn flush_was_busy(&mut self, which: usize) {
        if ON {
            self.own.answered.laps.busy[which % 3] += 1;
        }
    }

    pub(super) fn launched(&mut self, shape: Shape, took: u64) {
        if ON {
            self.own.answered.laps.launched(shape, took);
        }
    }

    /// The split of a part of step 10. `beside`: what its launches took beside
    /// their kernels by the other measurement. Somebody looks after the PMU
    /// between two lines, as each takes the serial port some 20 ms.
    #[inline(never)]
    pub(super) fn tell_laps(&mut self, name: &str, beside: Times) -> Result<(), Failure> {
        if !ON || beside.count == 0 {
            return Ok(());
        }
        let laps = self.own.answered.laps;
        let frequency = self.going.board.frequency();
        let count = beside.count;
        let mean = |lap: Lap| laps.mean(laps.sums[lap.place()], count, frequency);
        self.going.tell(format_args!(
            "{name}, us beside each launch: prepare {}, flushes {} {} {}, drop the CPU's copies \
             {}, read the results {}, look beside them {}, look for errors {}. Together {} of {}",
            mean(Lap::Prepare),
            mean(Lap::Flush(0)),
            mean(Lap::Flush(1)),
            mean(Lap::Flush(2)),
            mean(Lap::Drop),
            mean(Lap::Read),
            mean(Lap::Beside),
            mean(Lap::Errors),
            laps.mean(laps.sums[..BESIDE].iter().sum(), count, frequency),
            Tenths(beside.sum * 10 / count)
        ));
        self.serve()?;
        if !laps.adds_up(beside.sum, frequency) {
            self.going.tell(format_args!(
                "NOTE: THE PARTS DO NOT ADD UP to the time beside a launch within 5 %. Do not plan \
                 with this split"
            ));
            self.serve()?;
        }
        let [first, second, third] = laps.busy;
        let ms = |lap: Lap| laps.sums[lap.place()].saturating_mul(1000) / frequency.max(1);
        self.going.tell(format_args!(
            "{name}: flushes not done at the first look: {first}, {second} and {third} of {count} \
             each. Between the launches {} ms of looks after the PMU and {} ms of looks at all memory",
            ms(Lap::Pmu),
            ms(Lap::Memory)
        ));
        self.serve()?;
        self.going.tell(format_args!(
            "{name}, from doorbell to mark in the mean:{}",
            EachShape(&laps.shapes)
        ));
        self.serve()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    const SHAPE: Shape = Shape {
        rows: 256,
        cols: 1024,
    };

    #[test]
    fn each_part_has_a_place_of_its_own_and_those_beside_come_first() {
        let beside = [
            Lap::Prepare,
            Lap::Flush(0),
            Lap::Flush(1),
            Lap::Flush(2),
            Lap::Drop,
            Lap::Read,
            Lap::Beside,
            Lap::Errors,
        ];
        for (place, lap) in beside.into_iter().enumerate() {
            assert_eq!(lap.place(), place);
        }
        let others = [Lap::Mark, Lap::Pmu, Lap::Memory].map(Lap::place);
        assert_eq!(others, [BESIDE, BESIDE + 1, LAPS - 1]);
    }

    #[test]
    fn parts_follow_one_another_without_a_gap() {
        let mut laps = Laps {
            last: 100,
            ..Laps::NONE
        };
        laps.add(Lap::Prepare, 150);
        laps.add(Lap::Mark, 1150);
        laps.add(Lap::Errors, 1200);
        laps.add(Lap::Prepare, 1210);
        assert_eq!(laps.sums.iter().sum::<u64>(), 1210 - 100);
        assert_eq!(laps.sums[Lap::Prepare.place()], 60);
        // The counter may go over its end.
        let mut laps = Laps {
            last: u64::MAX,
            ..Laps::NONE
        };
        laps.add(Lap::Read, 4);
        assert_eq!(laps.sums[Lap::Read.place()], 5);
    }

    #[test]
    fn the_margin_is_five_percent_to_either_side() {
        // A counter of 1 MHz: a count is a microsecond.
        let with = |parts| {
            let mut laps = Laps::NONE;
            laps.sums[Lap::Prepare.place()] = parts;
            // The kernel and what is between the launches do not count.
            laps.sums[BESIDE] = 1_000_000;
            laps.adds_up(1000, 1_000_000)
        };
        assert!(with(950) && with(1000) && with(1050));
        assert!(!with(949) && !with(1051) && !with(0));
    }

    #[test]
    fn a_mean_is_told_in_tenths_of_a_microsecond() {
        // The board's counter: 31.25 MHz. 7520 launches of 221.4 us.
        let mean = Laps::NONE.mean(7520 * 2214 * 3125 / 1000, 7520, 31_250_000);
        assert_eq!(mean.to_string(), "221.4");
        assert_eq!(Laps::NONE.mean(5, 0, 0).to_string(), "5000000.0");
    }

    #[test]
    fn shapes_are_kept_apart_up_to_the_last_place() {
        let mut laps = Laps::NONE;
        for took in [100, 200] {
            laps.launched(SHAPE, took);
        }
        for more in 1..=6 {
            laps.launched(
                Shape {
                    rows: 256 + 128 * more,
                    ..SHAPE
                },
                10,
            );
        }
        let counts = laps
            .shapes
            .map(|shape| shape.map_or(0, |(_, times)| times.count));
        assert_eq!(counts, [2, 1, 1, 1, 1, 2]);
        let told = EachShape(&laps.shapes).to_string();
        assert!(
            told.starts_with(" 256x1024 2 times 150 us, 384x1024 1 times 10 us,"),
            "{told}"
        );
    }
}
