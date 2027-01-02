// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The driver together with what the chip sits behind: whether it may use
//! memory, and whether everything around it is still in order.
//!
//! The chip may use memory only from the moment it is reset and knows nothing
//! but the driver's rings, until the first thing that goes wrong. Nothing in
//! hardware confines it: see [`Rtl8168`].

use super::memory::DmaBlock;
use super::regs::Registers;
use super::status::Status;
use super::{Error, Progress, Rtl8168};
use crate::{LinkSpeed, NetError, NetworkDevice};

/// The chip's surroundings, as the board knows them.
pub trait Host {
    /// Let the chip answer, and forbid it to use memory by itself. Returns
    /// only once it is so.
    fn forbid_memory(&mut self) -> Result<(), &'static str>;

    /// Let it use memory, too.
    fn allow_memory(&mut self) -> Result<(), &'static str>;

    /// Look around: has something happened that the driver cannot see?
    /// Called once a second while the chip may use memory.
    fn look(&mut self) -> Result<(), &'static str>;

    /// Forbidding has failed again and again, and nobody will try any more.
    /// Tell the people beside the board, as loudly as it can be done: the chip
    /// may still use memory. Called once at most.
    fn cannot_forbid(&mut self);
}

/// How often it is tried to take the chip's access to memory away, and how
/// long after the last time. A link that fails for a moment may be back.
pub const TRIES: u32 = 10;
pub const TRY_AGAIN_US: u64 = 10_000;

const LOOK_INTERVAL_US: u64 = 1_000_000;

/// A driver that looks after its surroundings by itself.
pub struct Attached<R: Registers, H: Host> {
    driver: Rtl8168<R>,
    host: H,
    begun: bool,
    /// When somebody last looked around. `Some` while the chip may use
    /// memory.
    looked_at: Option<u64>,
    /// It failed, and the chip may still use memory: how many tries are left,
    /// and when the next one is due.
    still_open: Option<(u32, u64)>,
}

impl<R: Registers, H: Host> Attached<R, H> {
    /// Nothing has been touched yet. `receive_only` as in
    /// [`Rtl8168::receive_only`].
    pub fn new(regs: R, memory: DmaBlock, host: H, receive_only: bool) -> Self {
        let driver = if receive_only {
            Rtl8168::receive_only(regs, memory)
        } else {
            Rtl8168::new(regs, memory)
        };
        Self {
            driver,
            host,
            begun: false,
            looked_at: None,
            still_open: None,
        }
    }

    /// As [`Rtl8168::poll`], with everything done that it asks for. Go on
    /// calling it after a failure: it may not have been possible at once to
    /// take the chip's access to memory away.
    pub fn poll(&mut self) -> Result<Progress, Error> {
        if let Some(error) = self.driver.failure {
            self.try_again();
            return Err(error);
        }
        let outcome = self.advance();
        if outcome.is_err() {
            // Whatever the chip still does, it does not do it to memory.
            self.looked_at = None;
            self.close(TRIES);
        }
        outcome
    }

    /// Take the access away, with this many tries left.
    fn close(&mut self, tries: u32) {
        self.still_open = match self.host.forbid_memory() {
            Ok(()) => None,
            Err(_) if tries <= 1 => {
                self.host.cannot_forbid();
                None
            }
            Err(_) => Some((tries - 1, self.driver.regs.now() + TRY_AGAIN_US)),
        };
    }

    fn try_again(&mut self) {
        let Some((tries, due)) = self.still_open else {
            return;
        };
        if self.driver.regs.now() >= due {
            // A chip that did not answer was not told to stop either.
            self.driver.stop("it failed before");
            self.close(tries);
        }
    }

    fn advance(&mut self) -> Result<Progress, Error> {
        if !self.begun {
            self.begun = true;
            let forbidden = self.host.forbid_memory();
            self.unless(forbidden)?;
        }
        let now = self.driver.regs.now();
        if let Some(at) = self.looked_at {
            if now.saturating_sub(at) >= LOOK_INTERVAL_US {
                self.looked_at = Some(now);
                let look = self.host.look();
                self.unless(look)?;
            }
        }
        let progress = self.driver.poll()?;
        if progress == Progress::NeedsBusMaster {
            let allowed = self.host.allow_memory();
            self.unless(allowed)?;
            self.looked_at = Some(now);
            self.driver.bus_mastering_is_on();
        }
        Ok(progress)
    }

    fn unless(&mut self, result: Result<(), &'static str>) -> Result<(), Error> {
        result.map_err(|why| {
            self.driver.stop(why);
            self.driver.failure.unwrap_or(Error::Stopped(why))
        })
    }

    pub fn status(&self) -> Status {
        self.driver.status()
    }
}

/// The block stays the chip's after this, so its access has to end here.
impl<R: Registers, H: Host> Drop for Attached<R, H> {
    fn drop(&mut self) {
        if self.looked_at.is_some() || self.still_open.is_some() {
            self.driver.stop("its driver was dropped");
            for tries in (1..=TRIES).rev() {
                self.close(tries);
                if self.still_open.is_none() {
                    return;
                }
            }
        }
    }
}

impl<R: Registers, H: Host> NetworkDevice for Attached<R, H> {
    fn upkeep(&mut self) {
        // The driver keeps the error and shows it in its status.
        let _ = self.poll();
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        NetworkDevice::send(&mut self.driver, frame)
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        NetworkDevice::receive(&mut self.driver, buf)
    }

    fn mac_address(&self) -> [u8; 6] {
        NetworkDevice::mac_address(&self.driver)
    }

    fn link_status(&self) -> Option<LinkSpeed> {
        self.driver.link_status()
    }
}

#[cfg(test)]
mod tests {
    use alloc::rc::Rc;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    use super::super::model::{Delivery, Event, Model, MODEL_MAC};
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Did {
        Forbid,
        Allow,
        Look,
        /// Told the people beside it.
        Alarm,
        /// A write to the chip: where, and what.
        Wrote(u16, u32),
    }

    /// Records what happened around the chip and in it, in one list.
    #[derive(Clone)]
    struct Board {
        model: Model,
        did: Rc<RefCell<Vec<Did>>>,
        refuses: Option<Did>,
    }

    impl Board {
        fn new(model: &Model) -> Self {
            Self {
                model: model.clone(),
                did: Rc::default(),
                refuses: None,
            }
        }

        fn take_writes(&self) {
            let log = self.model.take_log().into_iter();
            self.did.borrow_mut().extend(log.filter_map(|e| match e {
                Event::Write { offset, value, .. } => Some(Did::Wrote(offset, value)),
                Event::Barrier { .. } => None,
            }));
        }

        fn note(&self, what: Did) -> Result<(), &'static str> {
            self.take_writes();
            self.did.borrow_mut().push(what);
            if self.refuses == Some(what) {
                return Err("the board says no");
            }
            Ok(())
        }
    }

    impl Host for Board {
        fn forbid_memory(&mut self) -> Result<(), &'static str> {
            self.note(Did::Forbid)?;
            self.model.set_bus_master(false);
            Ok(())
        }
        fn allow_memory(&mut self) -> Result<(), &'static str> {
            self.note(Did::Allow)?;
            // Panics unless the chip was reset and has the driver's rings.
            self.model.set_bus_master(true);
            Ok(())
        }
        fn look(&mut self) -> Result<(), &'static str> {
            self.note(Did::Look)
        }
        fn cannot_forbid(&mut self) {
            let _ = self.note(Did::Alarm);
        }
    }

    fn run(model: &Model, chip: &mut Attached<Model, Board>) -> Result<(), Error> {
        for _ in 0..4000 {
            if chip.poll()? == Progress::Running {
                return Ok(());
            }
            model.advance(100);
        }
        panic!("start-up never ended");
    }

    /// The recorded sequence: from what the firmware leaves to traffic.
    #[test]
    fn memory_is_allowed_only_between_ring_addresses_and_traffic() {
        for receive_only in [false, true] {
            let model = Model::left_running_by_firmware();
            let board = Board::new(&model);
            assert!(model.is_bus_master(), "as the firmware leaves it");
            let mut chip = model.attached(board.clone(), receive_only);
            run(&model, &mut chip).unwrap();
            board.take_writes();
            let did = board.did.borrow();
            assert_eq!(did[0], Did::Forbid, "before any write to the chip");
            assert_eq!(did.iter().filter(|d| **d == Did::Allow).count(), 1);
            let at = |wanted: &dyn Fn(&Did) -> bool| did.iter().position(wanted).unwrap();
            let reset = at(&|d| *d == Did::Wrote(0x37, 0x10));
            let last_ring = did
                .iter()
                .rposition(|d| matches!(d, Did::Wrote(0x20 | 0x24 | 0xe4 | 0xe8, _)))
                .unwrap();
            let allow = at(&|d| *d == Did::Allow);
            let traffic = at(&|d| matches!(d, Did::Wrote(0x37, command) if command & 0x0c != 0));
            assert!(reset < last_ring && last_ring < allow && allow < traffic);
            assert_eq!(
                did[traffic],
                Did::Wrote(0x37, if receive_only { 8 } else { 12 })
            );
            assert_eq!(allow + 1, traffic, "nothing comes between");
        }
    }

    #[test]
    fn a_chip_it_does_not_know_may_not_use_memory_and_is_not_written() {
        let model = Model::left_running_by_firmware();
        model.set_version(0x6c0);
        let board = Board::new(&model);
        let mut chip = model.attached(board.clone(), false);
        assert_eq!(run(&model, &mut chip), Err(Error::UnknownVersion(0x6c0)));
        board.take_writes();
        assert_eq!(*board.did.borrow(), [Did::Forbid, Did::Forbid]);
        assert!(!model.is_bus_master());
        // And it stays so.
        assert_eq!(chip.poll(), Err(Error::UnknownVersion(0x6c0)));
        assert_eq!(board.did.borrow().len(), 2);
    }

    #[test]
    fn a_board_that_cannot_forbid_memory_stops_everything() {
        let model = Model::left_running_by_firmware();
        let mut board = Board::new(&model);
        board.refuses = Some(Did::Forbid);
        let mut chip = model.attached(board.clone(), false);
        let stopped = Err(Error::Stopped("the board says no"));
        assert_eq!(run(&model, &mut chip), stopped);
        board.take_writes();
        assert_eq!(*board.did.borrow(), [Did::Forbid, Did::Forbid]);
        // It goes on trying for a while, then says so once.
        for _ in 0..1_000 {
            model.advance(1_000);
            assert_eq!(chip.poll(), stopped.map(|()| Progress::Running));
        }
        board.take_writes();
        let did = board.did.borrow();
        let tries = did.iter().filter(|d| **d == Did::Forbid).count();
        assert_eq!(tries, 1 + TRIES as usize);
        assert_eq!(did.iter().filter(|d| **d == Did::Alarm).count(), 1);
        assert_eq!(did.last(), Some(&Did::Alarm));
    }

    /// The link fails while the chip runs, and comes back a little later.
    #[test]
    fn access_that_could_not_be_taken_away_at_once_is_taken_away_later() {
        let model = Model::new();
        let board = Board::new(&model);
        let mut chip = model.attached(board.clone(), false);
        run(&model, &mut chip).unwrap();
        model.set_faults(|f| f.gone = true);
        chip.host.refuses = Some(Did::Forbid);
        assert_eq!(chip.poll(), Err(Error::DeviceGone));
        assert!(model.is_bus_master() && model.has_traffic_on());
        model.advance(TRY_AGAIN_US);
        assert_eq!(chip.poll(), Err(Error::DeviceGone));
        assert!(model.is_bus_master());

        model.set_faults(|f| f.gone = false);
        chip.host.refuses = None;
        assert_eq!(chip.poll(), Err(Error::DeviceGone), "not due yet");
        assert!(model.is_bus_master());
        model.advance(TRY_AGAIN_US);
        assert_eq!(chip.poll(), Err(Error::DeviceGone));
        assert!(!model.is_bus_master() && !model.has_traffic_on());
        assert!(!board.did.borrow().contains(&Did::Alarm));
        board.did.borrow_mut().clear();
        model.advance(1_000_000);
        let _ = chip.poll();
        assert!(board.did.borrow().is_empty(), "nothing is left to do");
    }

    #[test]
    fn a_driver_dropped_on_a_board_that_cannot_forbid_memory_says_so() {
        let model = Model::new();
        let board = Board::new(&model);
        let mut chip = model.attached(board.clone(), false);
        run(&model, &mut chip).unwrap();
        chip.host.refuses = Some(Did::Forbid);
        board.did.borrow_mut().clear();
        drop(chip);
        let did = board.did.borrow();
        let tries = did.iter().filter(|d| **d == Did::Forbid).count();
        assert_eq!((tries, did.last()), (TRIES as usize, Some(&Did::Alarm)));
    }

    #[test]
    fn a_board_that_does_not_allow_memory_gets_no_traffic() {
        let model = Model::new();
        let mut board = Board::new(&model);
        board.refuses = Some(Did::Allow);
        let mut chip = model.attached(board.clone(), false);
        let stopped = Err(Error::Stopped("the board says no"));
        assert_eq!(run(&model, &mut chip), stopped);
        assert!(!model.has_traffic_on() && !model.is_bus_master());
        board.take_writes();
        let did = board.did.borrow();
        assert_eq!(
            did[did.len() - 3..],
            [Did::Allow, Did::Wrote(0x37, 0), Did::Forbid]
        );
    }

    #[test]
    fn it_looks_around_once_a_second_and_stops_at_what_it_finds() {
        let model = Model::new();
        let board = Board::new(&model);
        let mut chip = model.attached(board.clone(), false);
        run(&model, &mut chip).unwrap();
        for _ in 0..10_000 {
            model.advance(1_000);
            chip.upkeep();
        }
        let looks = board
            .did
            .borrow()
            .iter()
            .filter(|d| **d == Did::Look)
            .count();
        assert!((9..=10).contains(&looks), "{looks}");

        chip.host.refuses = Some(Did::Look);
        board.did.borrow_mut().clear();
        model.take_log();
        model.advance(1_000_000);
        assert_eq!(chip.poll(), Err(Error::Stopped("the board says no")));
        assert!(!model.has_traffic_on() && !model.is_bus_master());
        assert_eq!(
            *board.did.borrow(),
            [Did::Look, Did::Wrote(0x37, 0), Did::Forbid]
        );
        assert_eq!(chip.link_status(), None);
    }

    #[test]
    fn a_failure_while_running_takes_memory_away() {
        let model = Model::new();
        let board = Board::new(&model);
        let mut chip = model.attached(board, false);
        run(&model, &mut chip).unwrap();
        model.raise_events(1 << 15);
        assert_eq!(chip.poll(), Err(Error::BusError));
        assert!(!model.is_bus_master() && !model.has_traffic_on());
    }

    #[test]
    fn a_driver_that_is_dropped_takes_memory_away() {
        let model = Model::new();
        let mut chip = model.attached(Board::new(&model), false);
        run(&model, &mut chip).unwrap();
        drop(chip);
        assert!(!model.is_bus_master() && !model.has_traffic_on());
    }

    #[test]
    fn it_is_the_same_device_as_the_driver_alone() {
        let model = Model::new();
        let mut chip = model.attached(Board::new(&model), false);
        run(&model, &mut chip).unwrap();
        model.advance(10_000);
        chip.upkeep();
        assert_eq!(NetworkDevice::mac_address(&chip), MODEL_MAC);
        assert_eq!(chip.link_status(), Some(LinkSpeed::Mbps1000));
        let mut frame = [0x11; 60];
        frame[..6].copy_from_slice(&MODEL_MAC);
        assert_eq!(model.deliver(&frame), Delivery::Stored);
        let mut buf = [0; crate::MAX_DEVICE_FRAME];
        assert_eq!(chip.receive(&mut buf), Ok(60));
        assert_eq!(buf[..60], frame);
        chip.send(&frame).unwrap();
        assert_eq!(model.next_sent().unwrap(), frame);
        assert_eq!(chip.status().counters.received, 1);
    }
}
