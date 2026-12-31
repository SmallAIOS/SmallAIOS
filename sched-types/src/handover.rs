// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The hand-over of one job from the first core to the others.
//!
//! A job is a closure over the caller's own borrows, cut into parts. The
//! first core takes part 0, each helping core one other part, and
//! [`Pool::lend`] returns when every core has said that it is done with it.
//! Nothing is allocated, and a worker is told nothing but "this job, this
//! part" and "stop".
//!
//! It is here, beside the work gate, because both the kernel and the runtime
//! use it. It needs `unsafe` for one thing: the job's fields are plain memory
//! that one core writes and others read, in turns.
//!
//! ## Every atomic, and why its ordering is enough
//!
//! | Atomic | Writer | Reader | Ordering |
//! |---|---|---|---|
//! | `Slot::state` | first core: off → starting → abandoned. Worker: starting → online → retired; a fault or a panic of its own | both | Stores `Release`, loads `Acquire`: a store publishes what was written just before it (the start record, a report, a fault record, all kept by the machine's code). Exactly one of "online" and "abandoned" wins, by compare-exchange |
//! | `Pool::seq` | first core | workers | `Release` / `Acquire`: publishes the plain fields of the job |
//! | `Slot::done` | that worker | first core | `Release` / `Acquire`: publishes every result the worker wrote through the job |
//! | `Pool::stop` | first core | workers, between two rows | `Relaxed`: it carries no data, and a late look costs one row |
//! | `Pool::retire` | first core | idle workers | `Relaxed`, for the same reason |
//! | `Slot::rows` | that worker (the first core clears it before a job is published, which `seq` orders) | first core, for a message | `Relaxed`: a count for a message |
//! | `Slot::left_out`, `Pool::trusted` | first core | first core | `Relaxed`: one core |
//!
//! ## The invariant of the job's plain fields
//!
//! The first core writes them only while `done == seq` holds for every core
//! that is online, and no core is "starting". A worker reads them only after
//! it has seen a new `seq`, and has stopped reading when it stores `done`. So
//! no read overlaps a write. For the same reason the job may borrow from the
//! caller of `lend`: when `lend` returns [`Lent::Done`], [`Lent::Stopped`] or
//! [`Lent::Overran`], no worker holds the job any more.

#![allow(unsafe_code)] // See SAFETY at each place, and the invariant above.

use core::cell::UnsafeCell;
use core::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

use crate::work_gate::Reason;

/// Most cores that take part, the first one included.
pub const MOST: usize = 8;

/// What a core is doing. The first core's own slot stays `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    Off = 0,
    /// The firmware was asked to start it.
    Starting = 1,
    /// It serves jobs.
    Online = 2,
    /// It did not show up in time. Should it come later, it does nothing.
    Abandoned = 3,
    /// It took an exception. Stored by its vectors.
    Faulted = 4,
    /// Its code panicked.
    Panicked = 5,
    /// It was told to leave, and serves no job again.
    Retired = 6,
}

impl State {
    const fn from_bits(bits: u32) -> Self {
        match bits {
            0 => Self::Off,
            1 => Self::Starting,
            2 => Self::Online,
            3 => Self::Abandoned,
            4 => Self::Faulted,
            5 => Self::Panicked,
            _ => Self::Retired,
        }
    }
}

/// One core's live words. Apart by 128 bytes, so that no two cores write the
/// same cache line.
#[repr(C, align(128))]
struct Slot {
    state: AtomicU32,
    done: AtomicU32,
    rows: AtomicU32,
    left_out: AtomicBool,
}

impl Slot {
    const fn new() -> Self {
        Self {
            state: AtomicU32::new(State::Off as u32),
            done: AtomicU32::new(0),
            rows: AtomicU32::new(0),
            left_out: AtomicBool::new(false),
        }
    }
}

/// What a part of a job is given: whether to stop, and where to count.
pub struct Lane<'a> {
    stop: &'a AtomicBool,
    rows: &'a AtomicU32,
}

impl Lane<'_> {
    /// Ask before each row. `true`: leave the rest undone and return.
    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    /// Say that one more row is written.
    pub fn row_done(&self) {
        self.rows.fetch_add(1, Relaxed);
    }
}

/// A job: called once for each part, with the part's number.
pub type Job<'a> = dyn Fn(usize, &Lane<'_>) + Sync + 'a;

const NO_PART: u8 = u8::MAX;

struct Shared {
    job: Option<&'static Job<'static>>,
    /// The part of each core, or [`NO_PART`].
    part: [u8; MOST],
}

/// The cores and their one job.
pub struct Pool {
    seq: AtomicU32,
    stop: AtomicBool,
    retire: AtomicBool,
    trusted: AtomicBool,
    shared: UnsafeCell<Shared>,
    slots: [Slot; MOST],
}

// SAFETY: `shared` is the only part that is not atomic. It is written by the
// first core alone, and only while no worker reads it: the invariant in the
// module's description, which `lend` keeps.
unsafe impl Sync for Pool {}

/// What the first core needs from its machine while it lends.
pub trait Host {
    /// A clock that never goes back, in microseconds.
    fn micros(&self) -> u64;
    /// Why new work is refused, if it is.
    fn refused(&self) -> Option<Reason>;
    /// Look after the machine, and say whether running work must end. Called
    /// about once a millisecond while the first core waits.
    fn boundary(&mut self) -> Result<(), Reason>;
    /// Wake cores that sleep until an event.
    fn wake(&self);
    /// Between two looks at the others.
    fn relax(&self);
}

/// How a worker waits for its next job.
pub trait Idle {
    /// Called after a look that found nothing; `looks` counts them since the
    /// last job. May sleep until [`Host::wake`].
    fn wait(&mut self, looks: u32);
}

/// How long the first core waits for the others.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// After its own part has ended, before it tells the others to stop.
    pub overrun_us: u64,
    /// After it told them to stop.
    pub grace_us: u64,
}

/// Why nothing was handed out. The caller works everything out by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alone {
    /// The cores were retired.
    Retired,
    /// A core overran earlier in this boot.
    NotTrusted,
    /// New work is refused.
    Refused(Reason),
    /// A core is still being started.
    Starting,
    /// There is nobody to hand a part to, or more parts than cores.
    Nobody,
}

/// How a hand-over ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lent {
    /// Every part was worked out.
    Done,
    /// Nothing was started.
    Alone(Alone),
    /// Running work had to end. Every core stopped, `idle_us` after it was
    /// told to; parts are unfinished.
    Stopped { reason: Reason, idle_us: u64 },
    /// This core did not end in time, but stopped when told to, after `rows`
    /// rows. Parts are unfinished, and nothing is handed out again.
    Overran { core: usize, rows: u32 },
    /// This core did not stop within `waited_us`. It may still use the job.
    Stuck {
        core: usize,
        rows: u32,
        waited_us: u64,
    },
    /// This core faulted or panicked, in this job or before it. Others may
    /// still use the job.
    Failed { core: usize, state: State },
}

impl Default for Pool {
    fn default() -> Self {
        Self::new()
    }
}

impl Pool {
    pub const fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            retire: AtomicBool::new(false),
            trusted: AtomicBool::new(true),
            shared: UnsafeCell::new(Shared {
                job: None,
                part: [NO_PART; MOST],
            }),
            slots: [const { Slot::new() }; MOST],
        }
    }

    // ── The first core ──────────────────────────────────────────────────────

    /// Before the firmware is asked for core `core` (1 to `MOST - 1`).
    pub fn starting(&self, core: usize) {
        self.slots[core]
            .state
            .store(State::Starting as u32, Release);
    }

    /// Give up on a core that is starting. `false` if it came after all: then
    /// it is online.
    pub fn abandon(&self, core: usize) -> bool {
        let state = &self.slots[core].state;
        state
            .compare_exchange(
                State::Starting as u32,
                State::Abandoned as u32,
                AcqRel,
                Acquire,
            )
            .is_ok()
    }

    pub fn state(&self, core: usize) -> State {
        State::from_bits(self.slots[core].state.load(Acquire))
    }

    /// The word a core's vectors store [`State::Faulted`] into, with a store
    /// that releases.
    pub fn state_word(&self, core: usize) -> &AtomicU32 {
        &self.slots[core].state
    }

    /// Give this core no part from now on. It still answers every job.
    pub fn leave_out(&self, core: usize) {
        self.slots[core].left_out.store(true, Relaxed);
    }

    fn takes_part(&self, core: usize) -> bool {
        self.state(core) == State::Online && !self.slots[core].left_out.load(Relaxed)
    }

    /// How many cores a job can be cut for, the first one included.
    ///
    /// A core that faulted or panicked still counts, whatever else is so: the
    /// caller then comes to [`Self::lend`] with two parts or more, and is
    /// told [`Lent::Failed`]. Left out, a failure of the only other core
    /// would make this 1, and nobody would ever ask again.
    pub fn cores(&self) -> usize {
        let failed = (1..MOST)
            .filter(|&core| matches!(self.state(core), State::Faulted | State::Panicked))
            .count();
        if failed > 0 {
            return 1 + failed;
        }
        if self.retire.load(Relaxed) || !self.trusted.load(Relaxed) {
            return 1;
        }
        1 + (1..MOST).filter(|&core| self.takes_part(core)).count()
    }

    /// The numbers of the cores that take part, the first one (0) included.
    pub fn taking_part(&self) -> impl Iterator<Item = usize> + '_ {
        (0..MOST).filter(|&core| core == 0 || self.takes_part(core))
    }

    /// The first core that faulted or panicked, and which of the two.
    pub fn failed(&self) -> Option<(usize, State)> {
        (1..MOST).find_map(|core| match self.state(core) {
            state @ (State::Faulted | State::Panicked) => Some((core, state)),
            _ => None,
        })
    }

    /// Rows that a core has counted in the job it last had a part of.
    pub fn rows(&self, core: usize) -> u32 {
        self.slots[core].rows.load(Relaxed)
    }

    /// Tell idle workers to leave for good. Not during a hand-over.
    pub fn retire(&self, host: &impl Host) {
        self.retire.store(true, Relaxed);
        host.wake();
    }

    pub fn is_retired(&self) -> bool {
        self.retire.load(Relaxed)
    }

    /// For a fatal error of any core: every worker leaves its job at the next
    /// row and then for good.
    pub fn stop_all(&self) {
        self.stop.store(true, Relaxed);
        self.retire.store(true, Relaxed);
    }

    /// Cores that came online, and how many of them no longer compute:
    /// retired, or parked after a fault or a panic.
    pub fn stopped(&self) -> (usize, usize) {
        let (mut came, mut stopped) = (0, 0);
        for core in 1..MOST {
            match self.state(core) {
                State::Online => came += 1,
                State::Retired | State::Faulted | State::Panicked => {
                    came += 1;
                    stopped += 1;
                }
                State::Off | State::Starting | State::Abandoned => {}
            }
        }
        (came, stopped)
    }

    /// Hand `job` out in `parts` parts, work part 0 out here, and wait for the
    /// others. Part `i` goes to the `i`-th of [`Self::taking_part`].
    ///
    /// # Safety
    /// Only the first core calls this, and not from inside a job. After
    /// [`Lent::Stuck`] and [`Lent::Failed`] a worker may still call `job`: the
    /// caller must then keep everything alive that `job` borrows, for ever. On
    /// a machine that means it never returns.
    pub unsafe fn lend(
        &self,
        parts: usize,
        job: &Job<'_>,
        host: &mut impl Host,
        limits: Limits,
    ) -> Lent {
        // First of all, and whatever was asked for: a core may have failed
        // while it had no job, where no hand-over was there to notice.
        if let Some((core, state)) = self.failed() {
            return Lent::Failed { core, state };
        }
        if self.retire.load(Relaxed) {
            return Lent::Alone(Alone::Retired);
        }
        if !self.trusted.load(Relaxed) {
            return Lent::Alone(Alone::NotTrusted);
        }
        if (1..MOST).any(|core| self.state(core) == State::Starting) {
            return Lent::Alone(Alone::Starting);
        }
        if parts < 2 || parts > self.cores() {
            return Lent::Alone(Alone::Nobody);
        }
        if let Some(reason) = host.refused() {
            return Lent::Alone(Alone::Refused(reason));
        }

        let seq = self.seq.load(Relaxed).wrapping_add(1);
        // SAFETY: the invariant. Every online core has stored `done == seq`
        // of the job before (the loop below returns only then, or with an
        // answer after which the caller never comes back here: `trusted` and
        // the caller's promise), and none is starting. So no worker reads
        // these fields now. The lifetime is erased: no worker uses the job
        // after its `done`, which this function waits for.
        unsafe {
            let shared = &mut *self.shared.get();
            shared.job = Some(core::mem::transmute::<&Job<'_>, &'static Job<'static>>(job));
            shared.part = [NO_PART; MOST];
            for (part, core) in self.taking_part().enumerate().take(parts) {
                shared.part[core] = part as u8;
            }
        }
        for slot in &self.slots {
            slot.rows.store(0, Relaxed);
        }
        self.stop.store(false, Relaxed);
        self.seq.store(seq, Release);
        host.wake();

        job(
            0,
            &Lane {
                stop: &self.stop,
                rows: &self.slots[0].rows,
            },
        );

        let own_end = host.micros();
        let mut looked = own_end;
        let mut deadline = own_end.saturating_add(limits.overrun_us);
        let mut told = None::<(u64, Option<Reason>, usize, u32)>;
        let ended = loop {
            let mut waiting = None;
            for core in 1..MOST {
                match self.state(core) {
                    State::Online if self.slots[core].done.load(Acquire) != seq => {
                        waiting = Some(core);
                    }
                    state @ (State::Faulted | State::Panicked) => {
                        return Lent::Failed { core, state };
                    }
                    _ => {}
                }
            }
            let now = host.micros();
            let Some(core) = waiting else {
                break match told {
                    None => Lent::Done,
                    Some((since, Some(reason), _, _)) => Lent::Stopped {
                        reason,
                        idle_us: now.saturating_sub(since),
                    },
                    Some((_, None, core, rows)) => Lent::Overran { core, rows },
                };
            };
            match told {
                None => {
                    let mut stop = None;
                    if now.saturating_sub(looked) >= 1000 {
                        looked = now;
                        if let Err(reason) = host.boundary() {
                            stop = Some(Some(reason));
                        }
                    }
                    if stop.is_none() && now >= deadline {
                        self.trusted.store(false, Relaxed);
                        stop = Some(None);
                    }
                    if let Some(reason) = stop {
                        self.stop.store(true, Relaxed);
                        told = Some((now, reason, core, self.rows(core)));
                        deadline = now.saturating_add(limits.grace_us);
                    }
                }
                Some((since, ..)) if now >= deadline => {
                    self.trusted.store(false, Relaxed);
                    return Lent::Stuck {
                        core,
                        rows: self.rows(core),
                        waited_us: now.saturating_sub(since),
                    };
                }
                Some(_) => {}
            }
            host.relax();
        };
        // SAFETY: every online core has stored `done == seq`, so none reads.
        unsafe { (*self.shared.get()).job = None };
        ended
    }

    /// Call `part` with the first core's own lane, outside any hand-over: for
    /// code that works a part out without lending.
    pub fn with_lane<R>(&self, part: impl FnOnce(&Lane<'_>) -> R) -> R {
        part(&Lane {
            stop: &self.stop,
            rows: &self.slots[0].rows,
        })
    }

    // ── A worker ────────────────────────────────────────────────────────────

    /// Core `core` is ready. `false` if the first core gave up on it: then it
    /// must never call [`Self::serve`].
    pub fn arrive(&self, core: usize) -> bool {
        let slot = &self.slots[core];
        // No job is published while a core is starting, so this is the
        // number of the last one, which this core has no part in.
        slot.done.store(self.seq.load(Acquire), Release);
        slot.state
            .compare_exchange(
                State::Starting as u32,
                State::Online as u32,
                AcqRel,
                Acquire,
            )
            .is_ok()
    }

    /// Serve jobs until told to leave. Call after [`Self::arrive`] said yes.
    pub fn serve(&self, core: usize, idle: &mut impl Idle) {
        let slot = &self.slots[core];
        let mut last = slot.done.load(Relaxed);
        loop {
            let mut looks = 0;
            let seq = loop {
                let seq = self.seq.load(Acquire);
                if seq != last {
                    break seq;
                }
                if self.retire.load(Relaxed) {
                    // Not over a fault or a panic of this core's own.
                    let _ = slot.state.compare_exchange(
                        State::Online as u32,
                        State::Retired as u32,
                        AcqRel,
                        Acquire,
                    );
                    return;
                }
                idle.wait(looks);
                looks = looks.saturating_add(1);
            };
            // SAFETY: the invariant. This core has seen a new `seq` and has
            // not stored `done` for it yet, so the first core does not write
            // these fields, and what the job borrows is alive.
            let (job, part) = unsafe {
                let shared = &*self.shared.get();
                (shared.job, shared.part[core])
            };
            if let (Some(job), true) = (job, part != NO_PART) {
                job(
                    usize::from(part),
                    &Lane {
                        stop: &self.stop,
                        rows: &slot.rows,
                    },
                );
            }
            last = seq;
            slot.done.store(seq, Release);
        }
    }
}

/// Cut `rows` rows into parts for `cores` cores: how many rows a part has,
/// and how many parts are not empty. Part `i` is the rows from `i * per` up to
/// `min((i + 1) * per, rows)`.
pub const fn split(rows: usize, cores: usize) -> (usize, usize) {
    if rows == 0 || cores == 0 {
        return (0, 0);
    }
    let per = rows.div_ceil(cores);
    (per, rows.div_ceil(per))
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::sync::atomic::{AtomicU64, AtomicUsize};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use std::vec::Vec;

    /// The first core of a test: a clock, and a gate that the test sets.
    struct TestHost {
        start: Instant,
        refused: Option<Reason>,
        /// Running work must end from this many calls of `boundary` on.
        stop_after: Option<u32>,
        boundaries: u32,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                start: Instant::now(),
                refused: None,
                stop_after: None,
                boundaries: 0,
            }
        }
    }

    impl Host for TestHost {
        fn micros(&self) -> u64 {
            self.start.elapsed().as_micros() as u64
        }
        fn refused(&self) -> Option<Reason> {
            self.refused
        }
        fn boundary(&mut self) -> Result<(), Reason> {
            self.boundaries += 1;
            match self.stop_after {
                Some(after) if self.boundaries > after => Err(Reason::TooHot),
                _ => Ok(()),
            }
        }
        fn wake(&self) {}
        fn relax(&self) {
            std::thread::yield_now();
        }
    }

    struct Yield;
    impl Idle for Yield {
        fn wait(&mut self, looks: u32) {
            if looks > 100 {
                std::thread::yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
    }

    const LIMITS: Limits = Limits {
        overrun_us: 2_000_000,
        grace_us: 1_000_000,
    };

    /// Threads stand in for cores 1 to `workers`.
    fn start(workers: usize) -> (Arc<Pool>, Vec<std::thread::JoinHandle<()>>) {
        let pool = Arc::new(Pool::new());
        let threads = (1..=workers)
            .map(|core| {
                pool.starting(core);
                let pool = Arc::clone(&pool);
                std::thread::spawn(move || {
                    assert!(pool.arrive(core));
                    pool.serve(core, &mut Yield);
                })
            })
            .collect();
        while (1..=workers).any(|core| pool.state(core) != State::Online) {
            std::thread::yield_now();
        }
        (pool, threads)
    }

    /// Retire the cores and wait for their threads. With the last of them the
    /// pool is freed: nothing of a test stays behind for a leak checker.
    fn end(pool: &Arc<Pool>, threads: Vec<std::thread::JoinHandle<()>>) {
        pool.retire(&TestHost::new());
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(Arc::strong_count(pool), 1, "a thread still holds the pool");
    }

    #[test]
    fn slots_are_128_bytes_apart() {
        assert_eq!(core::mem::size_of::<Slot>(), 128);
        assert_eq!(core::mem::align_of::<Slot>(), 128);
    }

    #[test]
    fn parts_cover_every_row_once() {
        for rows in 0..200 {
            for cores in 1..=16 {
                let (per, parts) = split(rows, cores);
                assert!(parts <= cores);
                let mut seen = 0;
                for part in 0..parts {
                    let (first, last) = (part * per, ((part + 1) * per).min(rows));
                    assert!(first < last, "an empty part: {rows} rows, {cores} cores");
                    assert_eq!(first, seen);
                    seen = last;
                }
                assert_eq!(seen, rows);
            }
        }
        // As the host's threads cut them.
        assert_eq!(split(49155, 8), (6145, 8));
        assert_eq!(split(3, 8), (1, 3));
    }

    #[test]
    fn every_part_runs_once_on_its_own_core() {
        for workers in [1usize, 2, 3, 7] {
            let (pool, threads) = start(workers);
            assert_eq!(pool.cores(), workers + 1);
            let mut host = TestHost::new();
            for parts in 2..=workers + 1 {
                let calls: Vec<AtomicUsize> = (0..MOST).map(|_| AtomicUsize::new(0)).collect();
                let ids: Vec<std::sync::Mutex<Option<std::thread::ThreadId>>> =
                    (0..MOST).map(|_| std::sync::Mutex::new(None)).collect();
                let job = |part: usize, lane: &Lane<'_>| {
                    calls[part].fetch_add(1, Relaxed);
                    *ids[part].lock().unwrap() = Some(std::thread::current().id());
                    lane.row_done();
                };
                // SAFETY: the test's thread is the first core.
                let lent = unsafe { pool.lend(parts, &job, &mut host, LIMITS) };
                assert_eq!(lent, Lent::Done);
                for (part, count) in calls.iter().enumerate() {
                    assert_eq!(count.load(Relaxed), usize::from(part < parts));
                }
                assert_eq!(
                    *ids[0].lock().unwrap(),
                    Some(std::thread::current().id()),
                    "part 0 is the caller's"
                );
                let mut distinct: Vec<_> =
                    ids.iter().filter_map(|id| *id.lock().unwrap()).collect();
                distinct.sort_by_key(|id| std::format!("{id:?}"));
                distinct.dedup();
                assert_eq!(distinct.len(), parts);
                assert_eq!(pool.rows(0), 1);
            }
            end(&pool, threads);
        }
    }

    /// Many short jobs, each writing through borrows that end with it. A lost
    /// wake-up, a part run twice, or a worker that reads a job after its `done`
    /// would show as a wrong sum or, under a sanitizer, as a use after free.
    #[test]
    fn stress_many_jobs_borrow_and_return() {
        let rounds = if cfg!(miri) { 20 } else { 20_000 };
        let (pool, threads) = start(3);
        let mut host = TestHost::new();
        for round in 0..rounds {
            let parts = 2 + round % 3;
            let cells: Vec<AtomicU64> = (0..parts).map(|_| AtomicU64::new(0)).collect();
            let seed = round as u64;
            {
                let cells = &cells;
                let job = move |part: usize, _: &Lane<'_>| {
                    cells[part].fetch_add(seed * 8 + part as u64 + 1, Relaxed);
                };
                // SAFETY: the test's thread is the first core.
                assert_eq!(
                    unsafe { pool.lend(parts, &job, &mut host, LIMITS) },
                    Lent::Done
                );
            }
            for (part, cell) in cells.iter().enumerate() {
                assert_eq!(cell.load(Relaxed), seed * 8 + part as u64 + 1);
            }
        }
        end(&pool, threads);
    }

    #[test]
    fn nothing_is_handed_out_when_it_must_not_be() {
        let (pool, threads) = start(2);
        let mut host = TestHost::new();
        let never = |_: usize, _: &Lane<'_>| panic!("nothing may run");
        // SAFETY (all calls below): the test's thread is the first core.
        let lend = |parts, host: &mut TestHost| unsafe { pool.lend(parts, &never, host, LIMITS) };
        assert_eq!(lend(1, &mut host), Lent::Alone(Alone::Nobody));
        assert_eq!(lend(4, &mut host), Lent::Alone(Alone::Nobody));
        host.refused = Some(Reason::TooHot);
        assert_eq!(
            lend(2, &mut host),
            Lent::Alone(Alone::Refused(Reason::TooHot))
        );
        host.refused = None;
        // A core that is left out still answers, and gets no part.
        pool.leave_out(1);
        assert_eq!(pool.cores(), 2);
        assert_eq!(pool.taking_part().collect::<Vec<_>>(), [0, 2]);
        let on: Vec<AtomicUsize> = (0..3).map(|_| AtomicUsize::new(usize::MAX)).collect();
        let job = |part: usize, _: &Lane<'_>| {
            on[part].store(part, Relaxed);
        };
        assert_eq!(unsafe { pool.lend(2, &job, &mut host, LIMITS) }, Lent::Done);
        assert_eq!(on[1].load(Relaxed), 1);
        assert_eq!(lend(3, &mut host), Lent::Alone(Alone::Nobody));
        // A core that is being started.
        pool.starting(5);
        assert_eq!(lend(2, &mut host), Lent::Alone(Alone::Starting));
        assert!(pool.abandon(5));
        assert!(!pool.arrive(5), "an abandoned core must not come online");
        assert_eq!(pool.state(5), State::Abandoned);
        assert_eq!(unsafe { pool.lend(2, &job, &mut host, LIMITS) }, Lent::Done);
        // Retired.
        end(&pool, threads);
        assert_eq!(pool.cores(), 1);
        assert_eq!(lend(2, &mut host), Lent::Alone(Alone::Retired));
        assert_eq!(pool.stopped(), (2, 2));
    }

    #[test]
    fn exactly_one_of_online_and_abandoned_wins() {
        for _ in 0..if cfg!(miri) { 10 } else { 2000 } {
            let pool = Arc::new(Pool::new());
            pool.starting(1);
            let other = Arc::clone(&pool);
            let worker = std::thread::spawn(move || other.arrive(1));
            let abandoned = pool.abandon(1);
            let arrived = worker.join().unwrap();
            assert_ne!(abandoned, arrived);
            let expected = if arrived {
                State::Online
            } else {
                State::Abandoned
            };
            assert_eq!(pool.state(1), expected);
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "waits for real time")]
    fn a_stop_from_the_gate_ends_every_part_within_a_row() {
        let (pool, threads) = start(3);
        let mut host = TestHost::new();
        host.stop_after = Some(3);
        let rows: Vec<AtomicUsize> = (0..4).map(|_| AtomicUsize::new(0)).collect();
        let job = |part: usize, lane: &Lane<'_>| {
            // The caller's part is short; the others would take 100 s.
            let most = if part == 0 { 3 } else { 100_000 };
            for _ in 0..most {
                if lane.stopped() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
                rows[part].fetch_add(1, Relaxed);
                lane.row_done();
            }
        };
        let began = Instant::now();
        // SAFETY: the test's thread is the first core.
        let lent = unsafe { pool.lend(4, &job, &mut host, LIMITS) };
        let Lent::Stopped { reason, idle_us } = lent else {
            panic!("{lent:?}");
        };
        assert_eq!(reason, Reason::TooHot);
        assert!(idle_us < 500_000, "idle only after {idle_us} us");
        assert!(began.elapsed() < Duration::from_secs(5));
        for part in 1..4 {
            let done = rows[part].load(Relaxed);
            assert!(done > 0 && done < 100_000, "part {part}: {done} rows");
        }
        // The cores are still trusted, and serve the next job.
        let again = |_: usize, lane: &Lane<'_>| assert!(!lane.stopped());
        assert_eq!(
            unsafe { pool.lend(4, &again, &mut host_ok(), LIMITS) },
            Lent::Done
        );
        end(&pool, threads);
    }

    fn host_ok() -> TestHost {
        TestHost::new()
    }

    #[test]
    #[cfg_attr(miri, ignore = "waits for real time")]
    fn a_core_that_overruns_and_stops_ends_the_sharing() {
        let (pool, threads) = start(2);
        let mut host = TestHost::new();
        let limits = Limits {
            overrun_us: 50_000,
            grace_us: 1_000_000,
        };
        let job = |part: usize, lane: &Lane<'_>| {
            if part == 2 {
                while !lane.stopped() {
                    std::thread::sleep(Duration::from_millis(1));
                    lane.row_done();
                }
            }
        };
        // SAFETY: the test's thread is the first core.
        let lent = unsafe { pool.lend(3, &job, &mut host, limits) };
        let Lent::Overran { core, rows } = lent else {
            panic!("{lent:?}");
        };
        assert_eq!(core, 2);
        assert!(rows > 0);
        assert!(host.boundaries >= 10, "the machine was looked after");
        assert_eq!(pool.cores(), 1);
        let lent = unsafe { pool.lend(2, &job, &mut host, limits) };
        assert_eq!(lent, Lent::Alone(Alone::NotTrusted));
        end(&pool, threads);
    }

    #[test]
    #[cfg_attr(miri, ignore = "waits for real time")]
    fn a_core_that_does_not_stop_is_named() {
        let (pool, threads) = start(2);
        let mut host = TestHost::new();
        let limits = Limits {
            overrun_us: 30_000,
            grace_us: 30_000,
        };
        // Lives for ever, as the caller of `lend` must promise after `Stuck`.
        let release: &'static AtomicBool =
            std::boxed::Box::leak(std::boxed::Box::new(AtomicBool::new(false)));
        let job: &'static Job<'static> =
            std::boxed::Box::leak(std::boxed::Box::new(move |part: usize, lane: &Lane<'_>| {
                if part == 1 {
                    lane.row_done();
                    while !release.load(Relaxed) {
                        std::thread::yield_now();
                    }
                }
            }));
        // SAFETY: the test's thread is the first core, and the job is leaked.
        let lent = unsafe { pool.lend(3, job, &mut host, limits) };
        let Lent::Stuck {
            core,
            rows,
            waited_us,
        } = lent
        else {
            panic!("{lent:?}");
        };
        assert_eq!((core, rows), (1, 1));
        assert!(waited_us >= 30_000);
        assert_eq!(pool.cores(), 1);
        release.store(true, Relaxed);
        end(&pool, threads);
    }

    /// A core that fails while it has no job: there is no product to notice
    /// it in. With one worker the job could then be cut for one core only,
    /// and nothing would ever be said.
    #[test]
    fn a_core_that_fails_without_a_job_is_named_at_the_next_one() {
        for (workers, failing, state) in [
            (1, 1, State::Faulted),
            (1, 1, State::Panicked),
            (3, 2, State::Faulted),
        ] {
            let (pool, threads) = start(workers);
            let mut host = TestHost::new();
            let ran = AtomicUsize::new(0);
            let job = |_: usize, _: &Lane<'_>| {
                ran.fetch_add(1, Relaxed);
            };
            // SAFETY (both calls): the test's thread is the first core.
            assert_eq!(
                unsafe { pool.lend(workers + 1, &job, &mut host, LIMITS) },
                Lent::Done
            );
            assert_eq!(pool.failed(), None);
            // What its vectors or its panic path do, between two jobs.
            pool.state_word(failing).store(state as u32, Release);
            let failed = Lent::Failed {
                core: failing,
                state,
            };
            assert_eq!(pool.failed(), Some((failing, state)));
            // More than one, so the caller comes to `lend`.
            assert_eq!(pool.cores(), 2);
            ran.store(0, Relaxed);
            for parts in 1..=workers + 1 {
                assert_eq!(unsafe { pool.lend(parts, &job, &mut host, LIMITS) }, failed);
            }
            assert_eq!(ran.load(Relaxed), 0, "no part of a job after a failure");
            // Not hidden by what else ends the sharing.
            pool.leave_out(failing);
            host.refused = Some(Reason::TooHot);
            assert_eq!(pool.cores(), 2);
            assert_eq!(unsafe { pool.lend(2, &job, &mut host, LIMITS) }, failed);
            // The others leave; the failed one keeps its state.
            pool.stop_all();
            for thread in threads {
                thread.join().unwrap();
            }
            assert_eq!(pool.cores(), 2, "also when retired");
            assert_eq!(unsafe { pool.lend(2, &job, &mut host, LIMITS) }, failed);
            assert_eq!(pool.state(failing), state);
            assert_eq!(pool.stopped(), (workers, workers));
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "waits for real time")]
    fn a_core_that_faults_is_named_at_once() {
        let (pool, threads) = start(3);
        let mut host = TestHost::new();
        let release: &'static AtomicBool =
            std::boxed::Box::leak(std::boxed::Box::new(AtomicBool::new(false)));
        let faulting = Arc::clone(&pool);
        let job: &'static Job<'static> =
            std::boxed::Box::leak(std::boxed::Box::new(move |part: usize, _: &Lane<'_>| {
                if part == 2 {
                    // What its vectors do, and then it never comes back.
                    faulting.state_word(2).store(State::Faulted as u32, Release);
                    while !release.load(Relaxed) {
                        std::thread::yield_now();
                    }
                }
            }));
        let began = Instant::now();
        // SAFETY: the test's thread is the first core, and the job is leaked.
        let lent = unsafe { pool.lend(4, job, &mut host, LIMITS) };
        assert_eq!(
            lent,
            Lent::Failed {
                core: 2,
                state: State::Faulted
            }
        );
        assert!(began.elapsed() < Duration::from_secs(1));
        // What a fatal error does next: the others stop, the faulted one is
        // counted as stopped and keeps its state.
        pool.stop_all();
        release.store(true, Relaxed);
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(pool.stopped(), (3, 3));
        assert_eq!(pool.state(2), State::Faulted);
        assert_eq!(pool.state(1), State::Retired);
    }
}
