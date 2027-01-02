// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The driver against the model of the chip.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::memory::{Ring, END_OF_RING};
use super::model::{
    Cache, Delivery, Entry, Event, Model, MODEL_BUS, MODEL_MAC, SPOILED_ADDRESS, SPOILED_OPTIONS,
};
use super::regs::Width;
use super::*;
use crate::{LinkSpeed, NetError, NetworkDevice};

type Driver = Rtl8168<Model>;

const GIGABIT: Link = Link::Up {
    speed: LinkSpeed::Mbps1000,
    full_duplex: true,
};
const PEER: [u8; 6] = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x02];

fn driver(model: &Model) -> Driver {
    model.driver()
}

/// Poll until running or stopped, checking every call on the way: at most
/// one step, few register accesses, less than a millisecond.
fn start(model: &Model, driver: &mut Driver) -> Result<(), Error> {
    for _ in 0..4000 {
        let (step, time, accesses) = (driver.step, model.time(), model.counters().accesses);
        let outcome = driver.poll();
        assert!(driver.step == step || driver.step == step.next());
        assert!(model.time() - time < 1000, "{step:?} took too long");
        assert!(model.counters().accesses - accesses <= 20, "{step:?}");
        match outcome? {
            Progress::Running => return Ok(()),
            Progress::NeedsBusMaster => {
                model.set_bus_master(true);
                driver.bus_mastering_is_on();
            }
            Progress::Starting(_) => {}
        }
        model.advance(100);
    }
    panic!("start-up never ended, now {:?}", driver.step);
}

/// A running driver with the link up.
fn running() -> (Model, Driver) {
    let model = Model::new();
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    model.advance(10_000);
    assert_eq!(driver.poll(), Ok(Progress::Running));
    assert_eq!(driver.link(), GIGABIT);
    (model, driver)
}

fn frame(to: [u8; 6], length: usize, seed: u8) -> Vec<u8> {
    let mut frame = vec![0; length];
    for (i, byte) in frame.iter_mut().enumerate() {
        *byte = seed.wrapping_add((i * 7) as u8);
    }
    frame[..6].copy_from_slice(&to);
    frame[6..12].copy_from_slice(&PEER);
    frame
}

/// Bus addresses of the first buffer of each ring.
const TX_BUFFERS: u64 = MODEL_BUS + 2 * 4096;
const RX_BUFFERS: u64 = TX_BUFFERS + 256 * 2048;

/// An entry as the driver writes it.
fn fresh(flags: u32, address: u64) -> Entry {
    Entry {
        flags,
        options: 0,
        address,
    }
}

fn receive(driver: &mut Driver) -> Option<Vec<u8>> {
    let mut buf = [0; MAX_FRAME];
    let length = driver.receive(&mut buf).unwrap()?;
    Some(buf[..length].to_vec())
}

fn writes(log: &[Event]) -> Vec<(u16, u32)> {
    log.iter()
        .filter_map(|event| match *event {
            Event::Write { offset, value, .. } => Some((offset, value)),
            Event::Barrier { .. } => None,
        })
        .collect()
}

// ---- identification ----

#[test]
fn a_known_version_is_named_with_its_variant() {
    for (variant, method) in [(0x00, 30), (0x01, 35), (0x03, 36)] {
        let model = Model::new();
        model.set_variant(variant);
        let mut driver = driver(&model);
        start(&model, &mut driver).unwrap();
        let line = driver.status().to_string();
        let expected = format!("RTL8168H (variant {variant:#04x}, Realtek method {method})");
        assert!(line.starts_with(&expected), "{line}");
    }
}

#[test]
fn bits_outside_the_version_do_not_matter() {
    // Bits 24 and 25 are settings; Linux also ignores bit 11 of the number.
    for bits in [0x541, 0x571, 0xd41] {
        let model = Model::new();
        model.set_version(bits);
        let mut driver = driver(&model);
        assert_eq!(driver.poll(), Ok(Progress::Starting(Step::ReadVariant)));
    }
}

#[test]
fn an_unknown_version_is_reported_and_left_alone() {
    for xid in [0x540, 0x6c0, 0x000, 0xfcf] {
        let model = Model::new();
        model.set_version(xid);
        let mut driver = driver(&model);
        assert_eq!(driver.poll(), Err(Error::UnknownVersion(xid)));
        assert_eq!(model.take_log(), [], "something was written");
        // Asking again changes nothing and does not touch the chip.
        let accesses = model.counters().accesses;
        assert_eq!(driver.poll(), Err(Error::UnknownVersion(xid)));
        assert_eq!(model.counters().accesses, accesses);
        assert!(driver.status().to_string().contains(&format!("{xid:#05x}")));
    }
}

#[test]
fn all_ones_is_a_missing_device_not_a_version() {
    let model = Model::new();
    model.set_faults(|f| f.gone = true);
    let mut driver = driver(&model);
    assert_eq!(driver.poll(), Err(Error::DeviceGone));
    assert_eq!(model.take_log(), []);
}

// ---- start-up ----

#[test]
fn start_up_goes_through_every_step_in_order() {
    let model = Model::new();
    let mut driver = driver(&model);
    let mut steps = vec![driver.step];
    for _ in 0..2000 {
        match driver.poll().unwrap() {
            Progress::NeedsBusMaster => {
                model.set_bus_master(true);
                driver.bus_mastering_is_on();
            }
            Progress::Running => break,
            Progress::Starting(step) => assert_eq!(step, driver.step),
        }
        if driver.step != *steps.last().unwrap() {
            steps.push(driver.step);
        }
        model.advance(100);
    }
    steps.push(driver.step);
    assert_eq!(steps, Step::ORDER);
    assert!(steps.is_sorted());
    for (number, step) in steps.iter().enumerate() {
        assert_eq!(*step as usize, number);
    }
    assert_eq!(driver.step, Step::Running);
    assert_eq!(driver.mac_address().unwrap().octets(), MODEL_MAC);
}

#[test]
fn a_chip_left_running_is_stopped_and_reset_first() {
    let model = Model::left_running_by_firmware();
    let mut driver = driver(&model);
    assert!(model.has_traffic_on());
    start(&model, &mut driver).unwrap();
    assert!(model.belongs_to_driver());

    let log = writes(&model.take_log());
    let position = |offset: u16, value: u32| {
        log.iter()
            .position(|&w| w == (offset, value))
            .unwrap_or_else(|| panic!("no write of {value:#x} to {offset:#x}"))
    };
    let mask = position(0x3c, 0);
    let acknowledge = position(0x3e, 0x25);
    let stop = position(0x37, 0);
    let reset = position(0x37, 0x10);
    let run = position(0x37, 0x0c);
    assert!(mask < acknowledge && acknowledge < reset);
    assert!(mask < stop && stop < reset && reset < run);
    // After it only what the chip accepts, in Linux's order: main.c:3957.
    let after: Vec<u16> = log[run + 1..].iter().map(|&(offset, _)| offset).collect();
    assert_eq!(after, [0x08, 0x0c, 0x40, 0x44]);
}

#[test]
fn traffic_waits_for_bus_mastering() {
    let model = Model::new();
    let mut driver = driver(&model);
    // Too early to count.
    driver.bus_mastering_is_on();
    for _ in 0..2000 {
        driver.poll().unwrap();
        model.advance(100);
    }
    assert_eq!(driver.poll(), Ok(Progress::NeedsBusMaster));
    assert!(!model.has_traffic_on());
    model.set_bus_master(true);
    driver.bus_mastering_is_on();
    start(&model, &mut driver).unwrap();
    assert!(model.has_traffic_on());
}

#[test]
fn a_reset_that_never_completes_ends_in_an_error() {
    let model = Model::left_running_by_firmware();
    model.set_faults(|f| f.reset_never_completes = true);
    let mut driver = driver(&model);
    let began = model.time();
    assert_eq!(start(&model, &mut driver), Err(Error::ResetTimeout));
    let took = model.time() - began;
    assert!((100_000..110_000).contains(&took), "{took}");
    assert!(!model.has_traffic_on());
    let line = driver.status().to_string();
    assert!(line.contains("did not finish its reset"), "{line}");
}

#[test]
fn a_chip_that_just_keeps_its_limits_is_not_given_up() {
    let model = Model::new();
    model.set_faults(|f| (f.reset_takes, f.phy_takes) = (99_000, 900));
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
}

#[test]
fn a_slow_caller_does_not_turn_success_into_a_timeout() {
    let model = Model::new();
    let mut driver = driver(&model);
    for _ in 0..2000 {
        match driver.poll().unwrap() {
            Progress::Running => return,
            Progress::NeedsBusMaster => {
                model.set_bus_master(true);
                driver.bus_mastering_is_on();
            }
            Progress::Starting(_) => {}
        }
        model.advance(10_000_000);
    }
    panic!("start-up never ended");
}

#[test]
fn unusable_addresses_are_refused() {
    let group = [0x01, 0x00, 0x5e, 0x90, 0x10, 0x00];
    for mac in [[0; 6], [0xff; 6], group] {
        let model = Model::new();
        model.set_mac(mac);
        let mut driver = driver(&model);
        assert_eq!(start(&model, &mut driver), Err(Error::UnusableAddress));
        assert_eq!(driver.mac_address(), None);
        assert!(!model.has_traffic_on());
    }
}

#[test]
fn a_chip_that_vanishes_at_any_step_is_noticed() {
    // After so many polls the chip is gone.
    for polls in (0..1000).step_by(if cfg!(miri) { 97 } else { 1 }) {
        let model = Model::new();
        let mut driver = driver(&model);
        for _ in 0..polls {
            if driver.poll().unwrap() == Progress::NeedsBusMaster {
                model.set_bus_master(true);
                driver.bus_mastering_is_on();
            }
            model.advance(100);
        }
        model.set_faults(|f| f.gone = true);
        let error = (0..1000).find_map(|_| {
            model.advance(100);
            driver.poll().err()
        });
        assert_eq!(error, Some(Error::DeviceGone), "after {polls} polls");
        assert_eq!(driver.link(), Link::Down);
        assert_eq!(driver.send(&[0; 60]), Err(SendError::NotRunning));
    }
}

#[test]
fn rings_are_complete_before_the_chip_is_told_about_them() {
    let model = Model::new();
    let mut driver = driver(&model);
    while driver.step != Step::SetUpRings {
        driver.poll().unwrap();
        model.advance(100);
    }
    model.take_log();
    driver.poll().unwrap();
    let log = model.take_log();
    // One barrier before the entries of each line are given away.
    assert_eq!(log.len(), RING_ENTRIES / 4);
    let last = RX_BUFFERS + 2048 * 255;
    assert!(matches!(log[63], Event::Barrier { receive, .. }
        if receive.address == last && receive.flags & OWN == 0));
    // And all of it is where the chip looks, before it may look.
    while driver.step != Step::BusMaster {
        driver.poll().unwrap();
        model.advance(100);
    }
    for i in 0..256 {
        let end = if i == 255 { END_OF_RING } else { 0 };
        let receive = fresh(OWN | end | 2048, RX_BUFFERS + 2048 * i);
        assert_eq!(model.receive_entry(i), receive);
        assert_eq!(model.transmit_entry(i), fresh(end, TX_BUFFERS + 2048 * i));
    }
}

/// The memory comes full of entries that the chip owns and that lead out of
/// the block. A chip that reads it early must find none of them.
#[test]
fn nothing_of_the_memorys_last_user_is_left_for_the_chip() {
    for cache in [Cache::Coherent, Cache::Kept, Cache::Evicting] {
        let model = Model::new();
        model.set_cache(cache);
        assert!(model.memory().iter().all(|byte| *byte == 0xff));
        let _driver = driver(&model);
        assert!(model.memory().iter().all(|byte| *byte == 0), "{cache:?}");
    }
}

// ---- register programming ----

#[test]
fn registers_are_programmed_in_the_planned_order() {
    let model = Model::new();
    let mut driver = driver(&model);
    while driver.step != Step::Program {
        driver.poll().unwrap();
        model.advance(100);
    }
    model.take_log();
    driver.poll().unwrap();
    let bus = MODEL_BUS;
    let (high, low) = ((bus >> 32) as u32, bus as u32);
    assert_eq!(
        writes(&model.take_log()),
        [
            (0xda, 2048),       // largest received frame
            (0x24, high),       // transmit ring, high half first
            (0x20, low),        //
            (0xe8, high),       // receive ring, high half first
            (0xe4, low + 4096), //
            (0x50, 0x00),       // lock
        ]
    );
}

/// What the chip holds when start-up is over, against a list that was written
/// down from the rows by hand. What the model starts with is in `model.rs`.
#[test]
fn every_start_up_setting_arrives_and_survives_the_reset() {
    let (model, _driver) = running();
    assert_eq!(
        model.settings(),
        [
            ("direct", 0xd0, 0x03),
            ("direct", 0xd3, 0x32),
            ("direct", 0xf0, 0),
            ("ocp", 0xc094, 0),
            ("ocp", 0xc09e, 0),
            ("ocp", 0xd412, 0xf7d0),
            ("ocp", 0xd420, 0xf47f),
            ("ocp", 0xe052, 0x8009),
            ("ocp", 0xe056, 0x0f7f),
            ("ocp", 0xe0d6, 0x037f),
            ("ocp", 0xe63e, 0),
            // Changed before the reset, so the model has its old value again.
            ("ocp", 0xe8de, 0x4001),
            ("extended", 0x0b8, 0x1111_0000),
            ("extended", 0x0c0, 0x3333_0000),
            ("extended", 0x0c8, 0x0008_0002),
            ("extended", 0x0cc, 0x7777_8838),
            ("extended", 0x0d0, 0x9999_aa48),
            ("extended", 0x0dc, 0xbbbb_cc1f),
            ("extended", 0x0e8, 0x0010_0006),
            ("extended", 0x1b0, 0x0001_0000),
            ("extended", 0x5f0, 0xffff_4f87),
            ("pcie phy", 0x01, 0x068b),
            ("pcie phy", 0x04, 0x854a),
            ("pcie phy", 0x05, 0x2089),
            ("pcie phy", 0x06, 0x5881),
            ("pcie phy", 0x1d, 0x4800),
            ("pcie phy", 0x1e, 0x2001),
        ]
    );
    assert_eq!(model.phy_word(0x808a), Some(0x100a));
    assert_eq!(model.phy_word(0x0811), Some(0x0801));
    assert_eq!(model.phy_word(0x801e), Some(0), "the patch's word");
    assert_eq!(model.phy_register(0xa42c), Some(0x4002));
    assert_eq!(model.phy_register(0xa430), Some(0x1102));
    assert_eq!(model.phy_register(0xa442), Some(0x0a01));
    assert_eq!(model.phy_register(0xbcde), Some(0x6666));
}

/// Everything that is written before the reset, in order.
#[test]
fn nothing_but_the_command_is_written_to_a_busy_chip() {
    let model = Model::left_running_by_firmware();
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    let log = writes(&model.take_log());
    let before: Vec<u16> = log
        .iter()
        .take_while(|&&write| write != (0x37, 0x10))
        .map(|&(offset, _)| offset)
        .collect();
    assert_eq!(
        before,
        // The variant is asked for; then mask, acknowledge, gate, stop,
        // hand-over, and twice ask and change of the buffer list.
        [0xb0, 0x3c, 0x3e, 0xf0, 0x37, 0xd3, 0xb0, 0xb0, 0xb0, 0xb0]
    );
}

#[test]
fn a_controller_that_is_never_ready_is_waited_for_and_then_passed_by() {
    let model = Model::new();
    model.set_faults(|f| f.controller_never_ready = true);
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    assert_eq!(driver.status().waits_given_up, 4);
    let line = driver.status().to_string();
    assert!(line.contains(", 4 start-up waits given up,"), "{line}");
    let (_model, driver) = running();
    assert_eq!(driver.status().waits_given_up, 0);
}

#[test]
fn a_window_that_never_answers_names_the_setting() {
    type Break = fn(&mut super::model::Faults);
    let cases: [(Break, &str, u64); 2] = [
        (|f| f.pcie_phy_never_ready = true, "main.c:3396", 5_000),
        (|f| f.extended_never_ready = true, "main.c:3026", 20_000),
    ];
    for (fault, source, limit) in cases {
        let model = Model::new();
        model.set_faults(fault);
        let mut driver = driver(&model);
        while driver.step != Step::MacSettings {
            driver.poll().unwrap();
            model.advance(100);
        }
        let began = model.time();
        let error = Err(Error::SettingTimeout(source));
        assert_eq!(start(&model, &mut driver), error);
        assert!(model.time() - began > limit);
        assert!(!model.has_traffic_on());
        assert!(driver.status().to_string().contains(source));
    }
}

#[test]
fn a_phy_that_never_ends_its_restart_is_given_up() {
    let model = Model::new();
    model.set_faults(|f| f.phy_restarts_forever = true);
    let mut driver = driver(&model);
    while driver.step != Step::PhyRestartDone {
        driver.poll().unwrap();
        model.advance(100);
    }
    let began = model.time();
    let error = loop {
        match driver.poll() {
            Ok(_) => model.advance(1_000),
            Err(error) => break error,
        }
    };
    assert_eq!(error, Error::PhyTimeout(Step::PhyRestartDone));
    let took = model.time() - began;
    assert!((600_000..750_000).contains(&took), "{took}");
}

#[test]
fn a_phy_that_gives_no_count_keeps_the_timing() {
    let model = Model::new();
    model.set_phy_count(0);
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    assert!(model.settings().contains(&("ocp", 0xd412, 0xf123)));
}

#[test]
fn a_failed_memory_access_stops_the_chip() {
    let (model, mut driver) = running();
    model.raise_events(1 << 15);
    assert_eq!(driver.poll(), Err(Error::BusError));
    assert!(!model.has_traffic_on());
    assert_eq!(driver.link(), Link::Down);
    let line = driver.status().to_string();
    assert!(line.contains("failed memory access"), "{line}");
}

// ---- receive only ----

#[test]
fn a_receive_only_driver_never_switches_the_transmitter_on() {
    let model = Model::left_running_by_firmware();
    let mut driver = model.receive_only_driver();
    let before = driver.send(&frame(PEER, 60, 1));
    assert_eq!(before, Err(SendError::ReceiveOnly));
    start(&model, &mut driver).unwrap();
    model.advance(10_000);
    for i in 0..100 {
        driver.poll().unwrap();
        model.deliver(&frame(MODEL_MAC, 60, i));
        assert_eq!(receive(&mut driver), Some(frame(MODEL_MAC, 60, i)));
        let refused = driver.send(&frame(PEER, 60, 1));
        assert_eq!(refused, Err(SendError::ReceiveOnly));
    }
    for (offset, value) in writes(&model.take_log()) {
        assert!(offset != 0x37 || value & 0x04 == 0, "transmitter on");
        assert!(offset != 0x38, "asked to send");
    }
    assert_eq!(model.counters().sent, 0);
    let line = driver.status().to_string();
    assert!(
        line.contains(", receive only, sent 0, received 100"),
        "{line}"
    );
}

#[test]
fn lock_and_filter_only_ever_take_allowed_values() {
    let (model, mut driver) = running();
    for i in 0..300 {
        model.deliver(&frame(MODEL_MAC, 100, i as u8));
        driver.poll().unwrap();
        receive(&mut driver);
        driver.send(&frame(PEER, 100, i as u8)).unwrap();
        model.advance(10_000);
    }
    let log = writes(&model.take_log());
    let mut locks = 0;
    for (offset, value) in log {
        match offset {
            0x50 => {
                assert!(matches!(value, 0x00 | 0xc0));
                locks += 1;
            }
            0x44 => assert_eq!(value & 0x3f, 0x0e),
            _ => {}
        }
    }
    assert_eq!(locks, 2);
    // And what the filter means on the chip.
    let other = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x77];
    assert_eq!(model.deliver(&frame(other, 60, 0)), Delivery::Filtered);
    assert_eq!(model.deliver(&frame([0xff; 6], 60, 0)), Delivery::Stored);
    let all_nodes = [0x33, 0x33, 0, 0, 0, 1];
    assert_eq!(model.deliver(&frame(all_nodes, 60, 0)), Delivery::Stored);
}

// ---- PHY and link ----

#[test]
fn a_silent_phy_ends_start_up_with_an_error() {
    let model = Model::new();
    model.set_faults(|f| f.phy_never_ready = true);
    let mut driver = driver(&model);
    while driver.step != Step::PhyIdHigh {
        driver.poll().unwrap();
        model.advance(100);
    }
    let began = model.time();
    let error = Error::PhyTimeout(Step::PhyIdHigh);
    assert_eq!(start(&model, &mut driver), Err(error));
    let took = model.time() - began;
    assert!((1_000..1_300).contains(&took), "{took}");
    assert!(!model.has_traffic_on());
    let line = driver.status().to_string();
    assert!(line.contains("the PHY did not answer"), "{line}");
}

#[test]
fn a_phy_that_falls_silent_later_is_named_with_its_step() {
    let model = Model::new();
    let mut driver = driver(&model);
    while driver.step != Step::PhyNegotiate {
        driver.poll().unwrap();
        model.advance(100);
    }
    model.set_faults(|f| f.phy_never_ready = true);
    let error = Error::PhyTimeout(Step::PhyNegotiate);
    assert_eq!(start(&model, &mut driver), Err(error));
}

#[test]
fn an_unknown_phy_is_refused() {
    for id in [0, 0xffff_ffff, 0x0141_0c00] {
        let model = Model::new();
        model.set_phy_id(id);
        let mut driver = driver(&model);
        assert_eq!(start(&model, &mut driver), Err(Error::UnknownPhy(id)));
    }
}

#[test]
fn the_phy_offers_all_speeds_with_energy_saving_off() {
    let (model, _driver) = running();
    assert_eq!(model.phy_register(0xa408), Some(0x01e1));
    assert_eq!(model.phy_register(0xa412), Some(0x0200));
    assert_eq!(model.phy_register(0xa400), Some(0x1200));
    assert_eq!(model.phy_register(0xa5d0), Some(0));
}

#[test]
fn a_patched_phy_is_reported_and_works_the_same() {
    let model = Model::new();
    model.set_patch_word(0x0019);
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    model.advance(10_000);
    driver.poll().unwrap();
    let line = driver.status().to_string();
    assert!(line.contains("PHY patch present (word 0x0019)"), "{line}");
    driver.send(&frame(PEER, 60, 1)).unwrap();
    assert!(model.next_sent().is_some());

    let (_model, driver) = running();
    assert!(driver.status().to_string().contains("no PHY patch"));
}

#[test]
fn the_link_is_reported_at_each_speed() {
    let speeds = [LinkSpeed::Mbps10, LinkSpeed::Mbps100, LinkSpeed::Mbps1000];
    for speed in speeds {
        for full_duplex in [false, true] {
            let model = Model::new();
            model.set_cable(Some((speed, full_duplex)));
            let mut driver = driver(&model);
            start(&model, &mut driver).unwrap();
            model.advance(10_000);
            driver.poll().unwrap();
            assert_eq!(driver.link(), Link::Up { speed, full_duplex });
        }
    }
}

#[test]
fn no_cable_at_start_is_not_an_error() {
    let model = Model::new();
    model.set_cable(None);
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    assert_eq!(driver.poll(), Ok(Progress::Running));
    assert_eq!(driver.link(), Link::Down);
    assert_eq!(driver.send(&frame(PEER, 60, 0)), Err(SendError::LinkDown));

    model.set_cable(Some((LinkSpeed::Mbps100, true)));
    model.advance(1_100_000);
    driver.poll().unwrap();
    assert_ne!(driver.link(), Link::Down);
    driver.send(&frame(PEER, 60, 0)).unwrap();
}

#[test]
fn negotiation_may_take_seconds() {
    let model = Model::new();
    model.set_negotiation_time(3_000_000);
    let mut driver = driver(&model);
    start(&model, &mut driver).unwrap();
    for _ in 0..2_900 {
        let began = model.time();
        assert_eq!(driver.poll(), Ok(Progress::Running));
        assert!(model.time() - began < 1000);
        assert_eq!(driver.link(), Link::Down);
        model.advance(1_000);
    }
    model.advance(1_000_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), GIGABIT);
}

#[test]
fn a_pulled_cable_is_noticed_and_traffic_resumes_when_it_is_back() {
    let (model, mut driver) = running();
    model.set_cable(None);
    model.advance(1_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), Link::Down);
    assert_eq!(driver.send(&frame(PEER, 60, 0)), Err(SendError::LinkDown));

    model.set_cable(Some((LinkSpeed::Mbps1000, true)));
    model.advance(10_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), GIGABIT);
    driver.send(&frame(PEER, 60, 0)).unwrap();
    assert!(model.next_sent().is_some());
    model.deliver(&frame(MODEL_MAC, 60, 1));
    assert_eq!(receive(&mut driver), Some(frame(MODEL_MAC, 60, 1)));
    assert_eq!(driver.counters().link_changes, 3);
}

#[test]
fn the_link_is_read_once_a_second_without_an_event() {
    let (model, mut driver) = running();
    // A status byte without the event bit: only the clock can find it.
    model.set_faults(|f| f.phy_status = Some(0));
    model.advance(900_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), GIGABIT);
    model.advance(200_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), Link::Down);
}

#[test]
fn a_flapping_link_is_followed_and_counted() {
    let (model, mut driver) = running();
    model.set_faults(|f| f.flaps_every = Some(5_000));
    let mut seen = [0u32; 2];
    for _ in 0..1_000 {
        assert_eq!(driver.poll(), Ok(Progress::Running));
        let up = driver.link() != Link::Down;
        seen[usize::from(up)] += 1;
        let sent = driver.send(&frame(PEER, 60, 0));
        assert!(up || sent == Err(SendError::LinkDown));
        model.advance(1_000);
    }
    assert!(seen[0] > 300 && seen[1] > 300, "{seen:?}");
    assert!(driver.counters().link_changes > 100);
    model.set_faults(|f| f.flaps_every = None);
    model.advance(1_100_000);
    driver.poll().unwrap();
    assert_eq!(driver.link(), GIGABIT);
}

#[test]
fn a_link_report_that_makes_no_sense_counts_as_down() {
    for status in [0x02, 0x1e, 0x1a] {
        let (model, mut driver) = running();
        model.set_faults(|f| f.phy_status = Some(status));
        model.advance(1_100_000);
        driver.poll().unwrap();
        assert_eq!(driver.link(), Link::Down, "{status:#x}");
        assert_eq!(driver.counters().odd_link, 1);
    }
}

// ---- receive ----

#[test]
fn good_frames_arrive_unchanged_and_in_order() {
    let (model, mut driver) = running();
    let lengths = [60, 61, 63, 64, 65, 128, 1000, 1514, MAX_FRAME];
    for (i, &length) in lengths.iter().enumerate() {
        let sent = frame(MODEL_MAC, length, i as u8);
        assert_eq!(model.deliver(&sent), Delivery::Stored);
    }
    for (i, &length) in lengths.iter().enumerate() {
        assert_eq!(
            receive(&mut driver),
            Some(frame(MODEL_MAC, length, i as u8))
        );
    }
    assert_eq!(receive(&mut driver), None);
    assert_eq!(driver.counters().received, lengths.len() as u64);
    assert_eq!(driver.counters().dropped(), 0);
}

#[test]
fn bad_descriptors_are_dropped_counted_and_handed_back() {
    const WHOLE: u32 = FIRST | LAST;
    const ERROR: u32 = 1 << 21;
    type Count = fn(&Counters) -> u64;
    let cases: [(u32, Count); 14] = [
        (WHOLE | ERROR | 1 << 19 | 64, |c| c.bad_checksum),
        (WHOLE | ERROR | 1 << 20 | 64, |c| c.bad_length),
        (WHOLE | ERROR | 1 << 22 | 64, |c| c.bad_length),
        (WHOLE | ERROR | 64, |c| c.other_error),
        // A cause without the summary bit counts as an error too.
        (WHOLE | 1 << 19 | 64, |c| c.bad_checksum),
        (FIRST | 64, |c| c.split),
        (LAST | 64, |c| c.split),
        (64, |c| c.split),
        (WHOLE | 0x3fff, |c| c.too_long),
        (WHOLE | 2049, |c| c.too_long),
        (WHOLE | (MAX_FRAME as u32 + 5), |c| c.too_long),
        (WHOLE, |c| c.too_short),
        (WHOLE | 3, |c| c.too_short),
        (WHOLE | 63, |c| c.too_short),
    ];
    for (i, (flags, count)) in cases.into_iter().enumerate() {
        let (model, mut driver) = running();
        model.deliver_raw(&[0xee; 2048], flags);
        for seed in 0..3 {
            let good = frame(MODEL_MAC, 80, seed);
            model.deliver(&good);
            assert_eq!(receive(&mut driver), Some(good), "case {i}");
        }
        let c = driver.counters();
        assert_eq!((count(&c), c.dropped(), c.received), (1, 1, 3), "case {i}");
        let back = fresh(OWN | 2048, RX_BUFFERS);
        assert_eq!(model.receive_entry(0), back, "case {i}");
    }
}

#[test]
fn one_poll_hands_out_a_fixed_number_of_frames() {
    let (model, mut driver) = running();
    for i in 0..256 {
        let stored = model.deliver(&frame(MODEL_MAC, 60, i as u8));
        assert_eq!(stored, Delivery::Stored);
    }
    // The ring is full.
    for _ in 0..5 {
        assert_eq!(model.deliver(&frame(MODEL_MAC, 60, 0)), Delivery::Lost);
    }
    let mut next = 0u8;
    for _ in 0..4 {
        driver.poll().unwrap();
        for _ in 0..FRAMES_PER_POLL {
            assert_eq!(receive(&mut driver), Some(frame(MODEL_MAC, 60, next)));
            next = next.wrapping_add(1);
        }
        assert_eq!(receive(&mut driver), None);
    }
    driver.poll().unwrap();
    assert_eq!(receive(&mut driver), None);
    assert_eq!(driver.counters().overruns, 1);
    assert_eq!(model.counters().lost, 5);
    // And it goes on.
    model.deliver(&frame(MODEL_MAC, 60, 42));
    assert_eq!(receive(&mut driver), Some(frame(MODEL_MAC, 60, 42)));
}

#[test]
fn bad_frames_use_up_the_share_too() {
    let (model, mut driver) = running();
    for _ in 0..FRAMES_PER_POLL + 10 {
        model.deliver_raw(&[0; 64], 64);
    }
    assert_eq!(receive(&mut driver), None);
    assert_eq!(driver.counters().split, FRAMES_PER_POLL as u64);
    driver.poll().unwrap();
    assert_eq!(receive(&mut driver), None);
    assert_eq!(driver.counters().split, FRAMES_PER_POLL as u64 + 10);
}

#[test]
fn a_ring_refilled_while_it_is_drained_keeps_its_order() {
    let (model, mut driver) = running();
    for i in 0..200u32 {
        model.deliver(&frame(MODEL_MAC, 60, i as u8));
    }
    let mut expected = 0u32;
    let mut delivered = 200u32;
    for _ in 0..40 {
        driver.poll().unwrap();
        for _ in 0..FRAMES_PER_POLL {
            let got = receive(&mut driver).unwrap();
            assert_eq!(got, frame(MODEL_MAC, 60, expected as u8));
            expected += 1;
            let refill = frame(MODEL_MAC, 60, delivered as u8);
            assert_eq!(model.deliver(&refill), Delivery::Stored);
            delivered += 1;
        }
        assert_eq!(receive(&mut driver), None, "the share is the limit");
    }
    assert!(expected > 2048, "several turns of the ring");
}

#[test]
fn a_received_frame_is_copied_out_before_its_entry_goes_back() {
    let (model, mut driver) = running();
    let sent = |seed| frame(MODEL_MAC, 500, seed);
    for seed in 0..4 {
        model.deliver(&sent(seed));
    }
    // Entries go back four at a time.
    for seed in 0..3 {
        assert_eq!(receive(&mut driver), Some(sent(seed)));
        assert_eq!(model.receive_entry(0).address, SPOILED_ADDRESS);
    }
    model.take_log();
    driver.memory.given.clear();
    // The model overwrites the buffers at the barrier before the hand-back.
    assert_eq!(receive(&mut driver), Some(sent(3)));
    let flags = FIRST | LAST | 504;
    let as_received = Entry {
        flags,
        options: SPOILED_OPTIONS,
        address: SPOILED_ADDRESS,
    };
    let seen: Vec<Entry> = model
        .take_log()
        .into_iter()
        .map(|event| match event {
            Event::Barrier { receive, .. } => receive,
            Event::Write { .. } => panic!("receiving needs no register"),
        })
        .collect();
    // One between the look at the flags and the copy, one between the
    // rewritten entry and the change of owner.
    assert_eq!(seen, [as_received, fresh(flags, RX_BUFFERS)]);
    // The entry at which the chip waits was given to it last.
    assert_eq!(
        driver.memory.given,
        [3, 2, 1, 0].map(|i| (Ring::Receive, i))
    );
    for i in 0..3 {
        let back = fresh(OWN | 2048, RX_BUFFERS + 2048 * i);
        assert_eq!(model.receive_entry(i), back);
    }
}

#[test]
fn either_overrun_bit_is_counted() {
    for bit in [4, 6] {
        let (model, mut driver) = running();
        model.raise_events(1 << bit);
        driver.poll().unwrap();
        assert_eq!(driver.counters().overruns, 1, "bit {bit}");
        driver.poll().unwrap();
        assert_eq!(driver.counters().overruns, 1, "acknowledged");
    }
}

#[test]
fn a_short_buffer_is_refused_without_losing_the_frame() {
    let (model, mut driver) = running();
    let sent = frame(MODEL_MAC, 60, 3);
    model.deliver(&sent);
    let mut short = [0; MAX_FRAME - 1];
    let refused = driver.receive(&mut short);
    assert_eq!(refused, Err(ReceiveError::BufferTooSmall));
    assert_eq!(receive(&mut driver), Some(sent));
}

#[test]
fn a_long_gap_between_polls_needs_no_restart() {
    let (model, mut driver) = running();
    for i in 0..1_000 {
        model.deliver(&frame(MODEL_MAC, 60, i as u8));
        model.advance(10_000);
    }
    for _ in 0..5 {
        driver.poll().unwrap();
        while receive(&mut driver).is_some() {}
    }
    assert_eq!(driver.counters().received, 256);
    model.deliver(&frame(MODEL_MAC, 60, 7));
    assert_eq!(receive(&mut driver), Some(frame(MODEL_MAC, 60, 7)));
}

// ---- transmit ----

#[test]
fn frames_go_out_unchanged_and_short_ones_are_filled_with_zeros() {
    let (model, mut driver) = running();
    // Leave something in the buffers first.
    for _ in 0..4 {
        for _ in 0..FRAMES_PER_POLL {
            driver.send(&frame(PEER, 200, 0x55)).unwrap();
        }
        driver.poll().unwrap();
    }
    while model.next_sent().is_some() {}
    for length in [14, 15, 42, 59, 60, 61, 1000, 1514, MAX_FRAME] {
        let sent = frame(PEER, length, 1);
        driver.send(&sent).unwrap();
        let mut expected = sent;
        expected.resize(length.max(MIN_FRAME), 0);
        assert_eq!(model.next_sent(), Some(expected));
    }
    driver.poll().unwrap();
    assert_eq!(driver.counters().sent, 4 * 64 + 9);
}

#[test]
fn a_transmit_entry_is_complete_before_the_chip_owns_it() {
    let (model, mut driver) = running();
    model.set_faults(|f| f.holds_transmit = true);
    model.take_log();
    driver.send(&frame(PEER, 100, 1)).unwrap();
    let flags = FIRST | LAST | 100;
    let receive = model.receive_entry(255);
    let barrier = |flags| Event::Barrier {
        transmit: fresh(flags, TX_BUFFERS),
        receive,
    };
    assert_eq!(
        model.take_log(),
        [
            barrier(flags),
            Event::Write {
                offset: 0x38,
                width: Width::Bits8,
                value: 0x40
            },
        ]
    );
    // What the chip is told to look at is there.
    assert_eq!(model.transmit_entry(0), fresh(flags | OWN, TX_BUFFERS));
}

/// Four entries share a line of the cache, and the CPU can only write all
/// four. While the chip owns one, it may write to it at any time.
#[test]
fn a_line_in_which_the_chip_owns_an_entry_is_left_alone() {
    let (model, mut driver) = running();
    model.set_faults(|f| f.holds_transmit = true);
    for i in 0..6 {
        driver.send(&frame(PEER, 60, i)).unwrap();
        assert_eq!(driver.held(), i as usize);
        assert_ne!(model.transmit_entry(0).flags & OWN, 0);
        assert_eq!(model.transmit_entry(1).flags & OWN, 0);
    }
    driver.memory.given.clear();
    // The chip is done with the first one and says so.
    model.set_faults(|f| f.holds_transmit = false);
    driver.poll().unwrap();
    for _ in 0..3 {
        driver.poll().unwrap();
    }
    assert_eq!((driver.held(), driver.counters().sent), (0, 6));
    // In each line the entry at which the chip waits was given to it last.
    assert_eq!(
        driver.memory.given,
        [3, 2, 1, 5, 4].map(|i| (Ring::Transmit, i))
    );
    for i in 0..6 {
        assert_eq!(model.next_sent(), Some(frame(PEER, 60, i)));
    }
}

/// The same traffic whatever the cache does.
#[test]
fn traffic_does_not_rest_on_what_the_cache_does() {
    for cache in [Cache::Coherent, Cache::Kept, Cache::Evicting] {
        let model = Model::new();
        model.set_cache(cache);
        let mut driver = driver(&model);
        start(&model, &mut driver).unwrap();
        model.advance(10_000);
        driver.poll().unwrap();
        let (mut came, mut went) = (0u32, 0u32);
        let (mut received, mut sent) = (0, 0);
        let rounds = if cfg!(miri) { 20 } else { 400 };
        for round in 0..rounds {
            model.set_faults(|f| f.holds_transmit = round % 5 == 0);
            for _ in 0..round % 7 {
                let length = 60 + (came * 37 % 1450) as usize;
                let arriving = frame(MODEL_MAC, length, came as u8);
                assert_eq!(model.deliver(&arriving), Delivery::Stored);
                came += 1;
                let leaving = frame(PEER, length, went as u8);
                driver.send(&leaving).unwrap();
                went += 1;
            }
            while let Some(got) = receive(&mut driver) {
                let length = 60 + (received * 37 % 1450) as usize;
                assert_eq!(got, frame(MODEL_MAC, length, received as u8), "{cache:?}");
                received += 1;
            }
            driver.poll().unwrap();
            while let Some(got) = model.next_sent() {
                let length = 60 + (sent * 37 % 1450) as usize;
                assert_eq!(got, frame(PEER, length, sent as u8), "{cache:?}");
                sent += 1;
            }
        }
        model.set_faults(|f| f.holds_transmit = false);
        for _ in 0..3 {
            driver.poll().unwrap();
        }
        while model.next_sent().is_some() {
            sent += 1;
        }
        assert_eq!((received, sent), (came, went), "{cache:?}");
        assert_eq!(driver.counters().dropped(), 0);
        assert_eq!(driver.counters().sent, u64::from(went));
    }
}

#[test]
fn sent_entries_are_taken_back_behind_a_barrier() {
    let (model, mut driver) = running();
    driver.send(&frame(PEER, 100, 1)).unwrap();
    model.take_log();
    driver.poll().unwrap();
    assert_eq!(driver.counters().sent, 1);
    let log = model.take_log();
    assert!(
        matches!(
            log[..],
            [Event::Write { offset: 0x3e, .. }, Event::Barrier { .. }]
        ),
        "{log:?}"
    );
}

#[test]
fn bad_lengths_are_not_sent() {
    let (model, mut driver) = running();
    for length in [0, 13, MAX_FRAME + 1, 4096, 0x1_0000] {
        let refused = driver.send(&vec![0; length]);
        assert_eq!(refused, Err(SendError::BadLength), "{length}");
    }
    assert_eq!(model.next_sent(), None);
}

#[test]
fn a_chip_that_keeps_every_entry_makes_sending_busy() {
    let (model, mut driver) = running();
    model.set_faults(|f| f.holds_transmit = true);
    for i in 0..256 {
        if i % FRAMES_PER_POLL == 0 {
            driver.poll().unwrap();
        }
        driver.send(&frame(PEER, 60, i as u8)).unwrap();
    }
    for _ in 0..3 {
        driver.poll().unwrap();
        assert_eq!(driver.send(&frame(PEER, 60, 0)), Err(SendError::Busy));
    }
    assert_eq!(driver.counters().busy, 3);
    assert_eq!(driver.counters().stalls, 0);
    for _ in 0..3 {
        model.advance(1_000_000);
        assert_eq!(driver.poll(), Ok(Progress::Running));
    }
    assert_eq!(driver.counters().stalls, 3);
    assert_eq!(driver.counters().sent, 0);

    // When the chip wakes up, everything goes out in order.
    model.set_faults(|f| f.holds_transmit = false);
    driver.poll().unwrap();
    // The first frame went to the chip alone, so the others waited for it.
    driver.poll().unwrap();
    assert_eq!((driver.counters().sent, driver.held()), (1, 0));
    for polls in 1..=4 {
        driver.poll().unwrap();
        let share = FRAMES_PER_POLL as u64;
        let expected = (1 + polls * share).min(256);
        assert_eq!(driver.counters().sent, expected, "one share a poll");
    }
    for i in 0..256 {
        assert_eq!(model.next_sent(), Some(frame(PEER, 60, i as u8)));
    }
    assert_eq!(driver.counters().sent, 256);
    driver.send(&frame(PEER, 60, 1)).unwrap();
}

/// The chip may write anything over a transmit entry. Only the ownership bit
/// counts, and the next frame rewrites the entry in full.
#[test]
fn what_the_chip_writes_over_a_transmit_entry_does_no_harm() {
    for garbage in [0, END_OF_RING, LENGTH, OWN - 1] {
        let (model, mut driver) = running();
        model.set_faults(|f| f.holds_transmit = true);
        driver.send(&frame(PEER, 60, 1)).unwrap();
        // Given back unsent.
        model.rewrite_transmit_entry(0, garbage);
        driver.poll().unwrap();
        assert_eq!(driver.counters().sent, 1);
        // Claimed again, before it was ever used for the next frame.
        model.rewrite_transmit_entry(1, garbage | OWN);
        model.set_faults(|f| f.holds_transmit = false);
        driver.poll().unwrap();
        assert_eq!((driver.counters().sent, model.next_sent()), (1, None));

        for i in 0..256 {
            driver.poll().unwrap();
            driver.send(&frame(PEER, 60, i as u8)).unwrap();
        }
        assert_eq!(model.counters().sent, 256);
        assert_eq!(model.transmit_entry(0).flags & END_OF_RING, 0);
        for i in 0..256 {
            assert_eq!(model.next_sent(), Some(frame(PEER, 60, i as u8)));
        }
    }
}

#[test]
fn one_poll_allows_a_fixed_number_of_sends() {
    let (_model, mut driver) = running();
    for _ in 0..FRAMES_PER_POLL {
        driver.send(&frame(PEER, 60, 0)).unwrap();
    }
    assert_eq!(driver.send(&frame(PEER, 60, 0)), Err(SendError::Busy));
    driver.poll().unwrap();
    driver.send(&frame(PEER, 60, 0)).unwrap();
}

#[test]
fn sending_runs_around_the_ring() {
    let (model, mut driver) = running();
    let frames = if cfg!(miri) { 300 } else { 1_000 };
    for i in 0..frames {
        driver.poll().unwrap();
        let sent = frame(PEER, 60 + i % 1400, i as u8);
        driver.send(&sent).unwrap();
        assert_eq!(model.next_sent(), Some(sent));
    }
    assert_eq!(driver.counters().sent, frames as u64 - 1);
}

#[test]
fn nothing_is_sent_or_received_before_start_up_is_done() {
    let model = Model::new();
    let mut driver = driver(&model);
    assert_eq!(driver.send(&[0; 60]), Err(SendError::NotRunning));
    let mut buf = [0; MAX_FRAME];
    assert_eq!(driver.receive(&mut buf), Err(ReceiveError::NotRunning));
}

// ---- status line ----

/// Whether the text holds six hex pairs in a row, with any or no separator,
/// that spell the model's address, or its last three bytes.
fn holds_address(text: &str) -> bool {
    let digits: String = text
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect();
    let lists = [format!("{MODEL_MAC:?}"), format!("{MODEL_MAC:x?}")];
    digits.contains("00005e005301") || lists.iter().any(|list| text.contains(list))
}

#[test]
fn the_status_line_shows_state_and_counters_but_not_the_address() {
    let (model, mut driver) = running();
    model.deliver(&frame(MODEL_MAC, 60, 0));
    receive(&mut driver);
    model.deliver_raw(&[0; 64], 64);
    receive(&mut driver);
    driver.send(&frame(PEER, 60, 0)).unwrap();
    driver.poll().unwrap();
    assert_eq!(
        driver.status().to_string(),
        "RTL8168H (variant 0x00, Realtek method 30), link 1000 Mb/s full duplex, \
         sent 1, received 1, dropped 1 (checksum 0, length 0, other 0, too long 0, \
         too short 0, split 1), overruns 0, busy 0, stalls 0, link changes 1, \
         odd link reports 0, no PHY patch (word 0x0000), MAC 00:00:5e:xx:xx:xx"
    );
}

#[test]
fn no_way_of_printing_gives_the_full_address() {
    // The check itself finds an address in each spelling.
    assert!(holds_address("mac 00:00:5E:00:53:01"));
    assert!(holds_address("00-00-5e-00-53-01"));
    assert!(holds_address(&format!("{MODEL_MAC:?}")));

    let (_model, driver) = running();
    let mac = driver.mac_address().unwrap();
    let status = driver.status();
    for text in [
        format!("{mac}"),
        format!("{mac:?}"),
        format!("{status}"),
        format!("{status:?}"),
        format!("{status:#?}"),
    ] {
        assert!(!holds_address(&text), "an address was printed");
        assert!(text.contains("00:00:5e:xx:xx:xx"));
    }
}

#[test]
fn the_status_line_before_and_during_start_up() {
    let model = Model::new();
    let mut driver = driver(&model);
    let line = driver.status().to_string();
    let expected = "network chip not identified, starting: reading the chip version";
    assert!(line.starts_with(expected), "{line}");
    driver.poll().unwrap();
    driver.poll().unwrap();
    let line = driver.status().to_string();
    assert!(line.contains("starting: masking interrupts"), "{line}");
}

// --- As a network device ----------------------------------------------------

#[test]
fn as_a_device_it_has_no_address_and_no_link_before_start_up() {
    let model = Model::new();
    let mut device = driver(&model);
    assert_eq!(NetworkDevice::mac_address(&device), [0; 6]);
    assert_eq!(device.link_status(), None);
    let nothing = NetworkDevice::receive(&mut device, &mut [0; MAX_FRAME]);
    assert_eq!(nothing, Err(NetError::DeviceNotReady));
    let sent = NetworkDevice::send(&mut device, &frame(PEER, 60, 1));
    assert_eq!(sent, Err(NetError::DeviceNotReady));
}

#[test]
fn as_a_device_it_sends_and_receives() {
    let (model, mut device) = running();
    device.upkeep();
    assert_eq!(NetworkDevice::mac_address(&device), MODEL_MAC);
    assert_eq!(device.link_status(), Some(LinkSpeed::Mbps1000));

    let out = frame(PEER, 100, 1);
    assert_eq!(NetworkDevice::send(&mut device, &out), Ok(()));
    assert_eq!(model.next_sent(), Some(out));
    for (length, what) in [(HEADER - 1, "short"), (MAX_FRAME + 1, "long")] {
        let sent = NetworkDevice::send(&mut device, &vec![0; length]);
        assert_eq!(sent, Err(NetError::InvalidHeader), "{what}");
    }

    let longest = frame(MODEL_MAC, MAX_FRAME, 2);
    model.deliver(&longest);
    let mut buf = [0; crate::MAX_DEVICE_FRAME];
    let mut take = |buf: &mut [u8]| NetworkDevice::receive(&mut device, buf);
    assert_eq!(take(&mut buf[1..]), Err(NetError::BufferTooSmall));
    assert_eq!(take(&mut buf), Ok(MAX_FRAME));
    assert_eq!(buf[..], longest);
    assert_eq!(take(&mut buf), Err(NetError::NoData));
}

/// Whoever reads "no data" may conclude that nobody has objected to an
/// address, so it must not be said while frames may be waiting.
#[test]
fn as_a_device_it_tells_an_empty_ring_from_a_used_up_share() {
    let (model, mut device) = running();
    let mut buf = [0; MAX_FRAME];
    for _ in 0..FRAMES_PER_POLL {
        model.deliver_raw(&[0; 64], 64);
    }
    model.deliver(&frame(MODEL_MAC, 60, 9));
    device.upkeep();
    let mut take = |device: &mut Driver| NetworkDevice::receive(device, &mut buf);
    assert_eq!(take(&mut device), Err(NetError::DeviceNotReady));
    device.upkeep();
    assert_eq!(take(&mut device), Ok(60));
    assert_eq!(take(&mut device), Err(NetError::NoData));
}

#[test]
fn as_a_device_it_is_full_when_busy_and_down_without_a_cable() {
    let (model, mut device) = running();
    device.upkeep();
    for _ in 0..FRAMES_PER_POLL {
        NetworkDevice::send(&mut device, &frame(PEER, 60, 0)).unwrap();
    }
    let sent = NetworkDevice::send(&mut device, &frame(PEER, 60, 0));
    assert_eq!(sent, Err(NetError::RingFull));

    model.set_cable(None);
    device.upkeep();
    assert_eq!(device.link_status(), None);
    let sent = NetworkDevice::send(&mut device, &frame(PEER, 60, 0));
    assert_eq!(sent, Err(NetError::DeviceNotReady));
}

#[test]
fn as_a_device_its_link_is_down_once_the_chip_is_gone() {
    let (model, mut device) = running();
    model.set_faults(|f| f.gone = true);
    device.upkeep();
    assert_eq!(device.link_status(), None);
    assert_eq!(device.status().failure, Some(Error::DeviceGone));
    let nothing = NetworkDevice::receive(&mut device, &mut [0; MAX_FRAME]);
    assert_eq!(nothing, Err(NetError::DeviceNotReady));
}
