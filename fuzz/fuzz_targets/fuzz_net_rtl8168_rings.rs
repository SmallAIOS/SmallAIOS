#![no_main]
//! The RTL8168 driver's receive and reclaim paths, with a chip that writes
//! anything into its descriptors and buffers (task 3.13 of the OpenSpec change
//! `orin-ethernet-rtl8168-v1`).
//!
//! The input is a list of things that happen to a running driver. What the
//! driver must do is worked out from the descriptors before each call, by the
//! rules of the chip's facts table and not with the driver's code.

mod common;

use std::collections::BTreeMap;

use common::Input;
use libfuzzer_sys::fuzz_target;
use smallaios_net::rtl8168::model::{Model, MODEL_BUS, MODEL_MAC};
use smallaios_net::rtl8168::status::Link;
use smallaios_net::rtl8168::{
    Error, Progress, Rtl8168, SendError, FRAMES_PER_POLL, MAX_FRAME, MIN_FRAME,
};
use smallaios_net::{LinkSpeed, NetError, NetworkDevice};

const RING: u64 = 256;
const OWN: u32 = 1 << 31;
const END: u32 = 1 << 30;
/// First and last piece of a frame: all of it is in this one buffer.
const WHOLE: u32 = 3 << 28;
/// The four error bits of a received frame.
const ERRORS: u32 = 0xf << 19;
/// Event bit: an access of the chip to memory was refused.
const BUS_ERROR: u16 = 1 << 15;
const RECEIVE_BUFFERS: u64 = MODEL_BUS + 2 * 4096 + RING * 2048;

/// More register accesses in one call than this would be a wait.
const MOST_ACCESSES: u64 = 10;
/// Keeps the slowest input far below the fuzzer's time limit.
const MOST_STEPS: usize = 400;

struct Bench {
    model: Model,
    driver: Rtl8168<Model>,
    /// Received frames and sent ones the driver may still handle in this
    /// poll.
    receive_share: usize,
    send_share: usize,
    /// Receive entries the driver has dealt with, and what became of them.
    looked_at: u64,
    received: u64,
    dropped: u64,
    /// Frames the driver took for sending, and how many it has taken back.
    accepted: u64,
    reclaimed: u64,
    /// Accepted frames that have not been on the cable, by number.
    on_their_way: BTreeMap<u32, Vec<u8>>,
    /// Event bits that may be set in the chip.
    events: u16,
    gone: bool,
    odd_phy_status: Option<u8>,
}

fuzz_target!(|data: &[u8]| {
    let mut input = Input::new(data);
    let mut bench = Bench::new();
    for _ in 0..MOST_STEPS {
        if input.is_empty() || !bench.step(&mut input) {
            return;
        }
    }
});

impl Bench {
    fn new() -> Self {
        let model = Model::new();
        let driver = started(&model);
        Self {
            model,
            driver,
            receive_share: 0,
            send_share: 0,
            looked_at: 0,
            received: 0,
            dropped: 0,
            accepted: 0,
            reclaimed: 0,
            on_their_way: BTreeMap::new(),
            events: 0,
            gone: false,
            odd_phy_status: None,
        }
    }

    /// Let one thing happen. False when the driver has given up.
    fn step(&mut self, input: &mut Input) -> bool {
        match input.byte() % 8 {
            0 => return self.poll(),
            1 => self.chip_receives_a_good_frame(input),
            2 => self.chip_writes_a_receive_entry(input),
            3 => {
                let room = match input.byte() {
                    0 => usize::from(input.word()),
                    1..=127 => MAX_FRAME,
                    _ => 4096,
                };
                for _ in 0..=input.byte() {
                    self.receive(room);
                }
            }
            4 => {
                let length = usize::from(input.word()) % 2000;
                let fill = input.byte();
                for _ in 0..=input.byte() {
                    self.send(length, fill);
                }
            }
            5 => {
                // Near the oldest entry the driver waits for, mostly.
                let index = (self.reclaimed + u64::from(input.byte())) % RING;
                self.model.rewrite_transmit_entry(index, input.long());
            }
            6 => self.model.advance(u64::from(input.word()) * 100),
            _ => self.something_fails(input),
        }
        self.look_at_the_cable();
        true
    }

    fn poll(&mut self) -> bool {
        // Worked out first: the poll makes the chip look at its ring again.
        let mut taken = 0;
        let given = self.accepted - self.driver.held() as u64;
        while taken < FRAMES_PER_POLL as u64
            && self.reclaimed + taken < given
            && self.transmit_flags(self.reclaimed + taken) & OWN == 0
        {
            taken += 1;
        }
        let may_wait = self.the_next_line_is_in_use(given);
        let held_before = self.driver.held();
        let accesses = self.model.counters().accesses;
        let result = self.driver.poll();
        assert!(self.model.counters().accesses - accesses <= MOST_ACCESSES);

        // A register with every bit set means that nobody answers.
        let looks_gone = self.gone || self.events == u16::MAX || self.odd_phy_status == Some(0xff);
        match result {
            Ok(Progress::Running) => {
                assert!(!self.gone, "a missing chip was not noticed");
                assert!(
                    self.events & BUS_ERROR == 0,
                    "a failed access was not noticed"
                );
            }
            Err(Error::DeviceGone) => {
                assert!(looks_gone, "the chip is there");
                self.after_the_end(Error::DeviceGone);
                return false;
            }
            Err(Error::BusError) => {
                assert!(self.events & BUS_ERROR != 0, "no access failed");
                assert!(!self.model.has_traffic_on());
                self.after_the_end(Error::BusError);
                return false;
            }
            other => panic!("{other:?} while running"),
        }
        self.reclaimed += taken;
        let held = self.driver.held();
        assert!(
            may_wait || held == 0 || held < held_before,
            "frames wait for nothing"
        );
        assert_eq!(self.driver.counters().sent, self.reclaimed);
        self.receive_share = FRAMES_PER_POLL;
        self.send_share = FRAMES_PER_POLL;
        self.events = 0;
        self.look_at_the_cable();
        true
    }

    /// Whether the chip owns an entry in the four that hold the first frame
    /// it has not been given yet.
    fn the_next_line_is_in_use(&self, first: u64) -> bool {
        (first / 4 * 4..first / 4 * 4 + 4)
            .filter_map(|n| {
                if n < first {
                    Some(n)
                } else {
                    n.checked_sub(RING)
                }
            })
            .any(|n| n >= self.reclaimed && self.transmit_flags(n) & OWN != 0)
    }

    /// A driver that has given up touches the chip no more.
    fn after_the_end(&mut self, error: Error) {
        let accesses = self.model.counters().accesses;
        assert_eq!(self.driver.poll(), Err(error));
        let received = self.driver.receive(&mut [0; MAX_FRAME]);
        assert!(received.is_err());
        assert_eq!(self.driver.send(&[0; 60]), Err(SendError::NotRunning));
        assert_eq!(self.driver.link(), Link::Down);
        assert_eq!(self.model.counters().accesses, accesses);
    }

    fn chip_receives_a_good_frame(&mut self, input: &mut Input) {
        let length = 60 + usize::from(input.word()) % (MAX_FRAME - 59);
        let fill = input.byte();
        let mut frame = vec![fill; length];
        frame[..6].copy_from_slice(&MODEL_MAC);
        for copy in 0..=input.byte() {
            frame[14] = copy;
            self.model.deliver(&frame);
        }
    }

    /// The flags are the chip's word; the bytes need not fit them.
    fn chip_writes_a_receive_entry(&mut self, input: &mut Input) {
        let flags = match input.byte() % 4 {
            // Any length, in an entry that is fine otherwise.
            0 => WHOLE | u32::from(input.word()) & 0x3fff,
            // Around the two limits.
            1 => WHOLE | (60 + u32::from(input.byte() % 8)),
            2 => WHOLE | (1518 + u32::from(input.byte() % 8)),
            _ => input.long(),
        };
        let length = usize::from(input.byte());
        self.model.deliver_raw(input.bytes(length), flags);
    }

    fn something_fails(&mut self, input: &mut Input) {
        match input.byte() % 8 {
            0 => self.model.set_faults(|f| f.holds_transmit = true),
            1 => self.model.set_faults(|f| f.holds_transmit = false),
            2 => {
                let speeds = [LinkSpeed::Mbps10, LinkSpeed::Mbps100, LinkSpeed::Mbps1000];
                let choice = usize::from(input.byte());
                let cable = speeds.get(choice % 4).map(|s| (*s, choice & 4 != 0));
                self.model.set_cable(cable);
            }
            3 => {
                let period = u64::from(input.word());
                self.model.set_faults(|f| f.flaps_every = Some(period));
            }
            4 => {
                self.odd_phy_status = Some(input.byte());
                self.model
                    .set_faults(|f| f.phy_status = self.odd_phy_status);
            }
            5 => {
                self.odd_phy_status = None;
                self.model.set_faults(|f| {
                    f.phy_status = None;
                    f.flaps_every = None;
                });
            }
            6 => {
                // The model sets some by itself as well.
                let events = input.word();
                self.events |= events | 0x0035;
                self.model.raise_events(events);
            }
            _ => {
                self.gone = input.byte() == 0;
                self.model.set_faults(|f| f.gone = self.gone);
            }
        }
    }

    /// The next good frame among the entries the chip has given back, by our
    /// own reading of them. Counts the bad ones in front of it.
    fn expect_frame(&mut self) -> Option<Vec<u8>> {
        while self.receive_share > 0 {
            let index = self.looked_at % RING;
            let flags = self.model.receive_entry(index).flags;
            if flags & OWN != 0 {
                return None;
            }
            self.receive_share -= 1;
            self.looked_at += 1;
            // With the four check bytes, from the shortest to the longest
            // frame with one VLAN tag.
            let length = (flags & 0x3fff) as usize;
            if flags & WHOLE == WHOLE && flags & ERRORS == 0 && (64..=1522).contains(&length) {
                self.received += 1;
                let mut frame = self.model.receive_buffer(index);
                frame.truncate(length - 4);
                return Some(frame);
            }
            self.dropped += 1;
        }
        None
    }

    fn receive(&mut self, room: usize) {
        let mut buffer = vec![0x5a; room];
        if room < MAX_FRAME {
            let result = NetworkDevice::receive(&mut self.driver, &mut buffer);
            assert_eq!(result, Err(NetError::BufferTooSmall));
            return;
        }
        let first = self.looked_at;
        let accesses = self.model.counters().accesses;
        let expected = self.expect_frame();
        match NetworkDevice::receive(&mut self.driver, &mut buffer) {
            Ok(length) => assert_eq!(Some(&buffer[..length]), expected.as_deref()),
            Err(error) => {
                assert_eq!(expected, None);
                let why = match self.receive_share {
                    0 => NetError::DeviceNotReady,
                    _ => NetError::NoData,
                };
                assert_eq!(error, why);
            }
        }
        let counters = self.driver.counters();
        assert_eq!(
            (counters.received, counters.dropped()),
            (self.received, self.dropped)
        );
        assert_eq!(self.model.counters().accesses, accesses);
        // Every entry went back to the chip, with nothing of what it wrote.
        // Four at a time, so up to three wait.
        for entry in first / 4 * 4..self.looked_at / 4 * 4 {
            let index = entry % RING;
            let back = self.model.receive_entry(index);
            let end = if index == RING - 1 { END } else { 0 };
            assert_eq!(back.flags, OWN | end | 2048);
            assert_eq!(back.options, 0);
            assert_eq!(back.address, RECEIVE_BUFFERS + index * 2048);
        }
    }

    fn send(&mut self, length: usize, fill: u8) {
        let number = self.accepted as u32;
        let mut frame = vec![fill; length];
        if let Some(place) = frame.get_mut(6..10) {
            place.copy_from_slice(&number.to_be_bytes());
        }
        let expected = if !(14..=MAX_FRAME).contains(&length) {
            Err(SendError::BadLength)
        } else if self.driver.link() == Link::Down {
            Err(SendError::LinkDown)
        } else if self.send_share == 0 || self.accepted - self.reclaimed == RING {
            Err(SendError::Busy)
        } else {
            Ok(())
        };
        // The chip may send at once, so the frame is noted before.
        if expected.is_ok() {
            frame.resize(length.max(MIN_FRAME), 0);
            self.on_their_way.insert(number, frame.clone());
            self.accepted += 1;
            self.send_share -= 1;
        }
        assert_eq!(self.driver.send(&frame[..length]), expected);
    }

    /// What goes out is what was handed in, and each frame goes out once.
    fn look_at_the_cable(&mut self) {
        while let Some(frame) = self.model.next_sent() {
            let number = u32::from_be_bytes([frame[6], frame[7], frame[8], frame[9]]);
            assert_eq!(self.on_their_way.remove(&number), Some(frame));
        }
    }

    fn transmit_flags(&self, number: u64) -> u32 {
        self.model.transmit_entry(number % RING).flags
    }
}

/// Start the chip as the board will, and wait for the link.
fn started(model: &Model) -> Rtl8168<Model> {
    let mut driver = model.driver();
    for _ in 0..1_000 {
        match driver.poll().expect("start-up fails") {
            Progress::NeedsBusMaster => {
                model.set_bus_master(true);
                driver.bus_mastering_is_on();
            }
            Progress::Running => {
                model.advance(1_000_000);
                return driver;
            }
            Progress::Starting(_) => model.advance(100),
        }
    }
    panic!("start-up never ends");
}
