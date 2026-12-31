// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The GSP of the pretend Orin, with a pretend ACR on it: part of
//! `simulator.rs`, and like that one written from the documents and not with
//! the driver's constants.
//!
//! It panics at whatever the real chip must never get: a start without its
//! files, with others, or with an address that leads to memory that was not
//! cleaned; any write after the start, and so a second start; an access while
//! it is in reset or clears its memories. What the pretend ACR writes stays in
//! the GPU's cache until that was flushed in the right order.

use alloc::{vec, vec::Vec};

use super::simulator::waits;

/// Start and length.
pub type Ranges = [(u64, u64)];

pub struct Gsp {
    /// ACR's text, data and manifest.
    pub files: [&'static [u8]; 3],
    /// How many reads each takes. `u32::MAX`: for ever.
    pub flush_busy: u32,
    /// The same for each of the three flushes after the start.
    pub flush_busy_after: [u32; 3],
    /// How long one after those takes, by number.
    pub flush_busy_later: Option<(usize, u32)>,
    pub silent: u32,
    pub clearing: u32,
    pub boot: u32,
    pub halt: u32,
    /// What is read while waiting for the boot ROM, and for the halt.
    pub not_yet: [u32; 2],
    /// What is read from the core once ACR has halted.
    pub stopped: u32,
    /// The boot ROM's word before the start, and after it.
    pub results: [u32; 2],
    /// What ACR leaves in the mailboxes. `None`: nothing.
    pub report: Option<[u32; 2]>,
    /// Registers that read so once ACR was started.
    pub after: Vec<(u32, u32)>,
    /// What ACR changes in memory, as offsets into the region.
    pub writes: Vec<u64>,
    /// Bit 13 of the state is always set.
    pub locked: bool,

    pub starts: u32,
    region: u64,
    held_since: Option<u64>,
    ready: bool,
    busy: [u32; 2],
    flushes: u32,
    flushes_after: usize,
    mailboxes: [u32; 2],
    configured: bool,
    code: Vec<u32>,
    data: Vec<u32>,
    places: [u32; 2],
    /// Written by ACR: not flushed at all, or once.
    in_flight: Vec<u64>,
    in_cache: Vec<u64>,
}

impl Gsp {
    pub fn new(region: u64, files: [&'static [u8]; 3]) -> Self {
        Self {
            files,
            flush_busy: 2,
            flush_busy_after: [2; 3],
            flush_busy_later: None,
            flushes_after: 0,
            stopped: 0x10,
            silent: 2,
            clearing: 3,
            boot: 4,
            halt: 5,
            not_yet: [1, 0],
            results: [0, 3],
            report: Some([0, (region >> 32) as u32]),
            after: Vec::new(),
            writes: Vec::new(),
            locked: false,
            starts: 0,
            region,
            held_since: None,
            ready: false,
            busy: [0; 2],
            flushes: 0,
            mailboxes: [0; 2],
            configured: false,
            // 64 KiB each.
            code: vec![0; 0x4000],
            data: vec![0; 0x4000],
            places: [0; 2],
            in_flight: Vec::new(),
            in_cache: Vec::new(),
        }
    }

    /// A register of a good chip, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32) -> Option<u32> {
        if matches!(offset, 0x11_0000..0x11_2000) {
            assert!(self.held_since.is_none(), "{offset:#x} while in reset");
        }
        if self.starts > 0 {
            if let Some((_, value)) = self.after.iter().find(|(o, _)| *o == offset) {
                return Some(*value);
            }
        }
        let started = self.starts > 0;
        Some(match offset {
            0x7_0000 | 0x7_0010 => {
                let busy = &mut self.busy[usize::from(offset == 0x7_0010)];
                // First pending and outstanding, at last only outstanding.
                let last = *busy == 1;
                match waits(busy) {
                    true if last => 2,
                    true => 3,
                    false => 0,
                }
            }
            0x11_00f4 => {
                let lock = u32::from(self.locked) << 13;
                if self.flushes < 2 || self.ready {
                    return Some(lock);
                }
                if waits(&mut self.silent) {
                    return Some(0xbadf_1201);
                }
                let clearing = waits(&mut self.clearing);
                self.ready = !clearing;
                u32::from(clearing) << 12 | lock
            }
            0x11_1388 => match started {
                true if self.boot == 0 && !waits(&mut self.halt) => self.stopped,
                true => self.not_yet[1],
                false => 0x10,
            },
            0x11_165c if started && waits(&mut self.boot) => self.not_yet[0],
            0x11_165c => self.results[usize::from(started)],
            0x11_0040 | 0x11_0044 => {
                let i = (offset as usize - 0x11_0040) / 4;
                match self.report {
                    Some(report) if started => report[i],
                    _ => self.mailboxes[i],
                }
            }
            // 256 times 256 bytes of each.
            0x11_0108 => 256 << 9 | 256,
            0x11_0180 | 0x11_01c0 => self.places[usize::from(offset == 0x11_01c0)] | 0x100_0000,
            0x82_0afc | 0x82_0b1c => 1,
            0x11_0600..0x11_0614 => 5,
            // As our board showed the PMU: halted, and one bit changes.
            0x10_a0f4 if started => 0x1_a733,
            0x10_a0f4 => 0x1_b733,
            0x10_b388 => 0x10,
            0x10_a3c0 | 0x10_b65c | 0x10_a7b0 | 0x10_a988 | 0x10_a990 => 0,
            0x11_0878 | 0x11_0008 | 0x11_1528 | 0x11_152c | 0x11_0168 | 0x11_016c => 0,
            0x11_1668 => 0x11,
            0x10_0e4c..0x10_0e64 | 0x17_e39c | 0xcc8c => 0,
            _ => return None,
        })
    }

    /// Returns whether this register is one of these. `cleaned` is the memory
    /// that the CPU's caches hold nothing of, `strayed` the changes in memory
    /// that the CPU does not see yet.
    pub fn write(
        &mut self,
        (offset, value): (u32, u32),
        time: u64,
        cleaned: &Ranges,
        strayed: &mut Vec<u64>,
    ) -> bool {
        let of_gsp = matches!(offset, 0x11_0000..0x11_2000);
        assert!(!of_gsp || self.starts == 0, "{offset:#x} after the start");
        if of_gsp && offset != 0x11_03c0 {
            assert!(self.ready, "{offset:#x} before the GSP is ready");
        }
        match (offset, value) {
            (0x7_0000, 1) => {
                self.busy[0] = self.busy_for();
                self.flushes += 1;
                self.in_cache.append(&mut self.in_flight);
            }
            (0x7_0010, 1) => {
                assert!(self.starts > 0, "nothing to flush yet");
                self.busy[1] = self.busy_for();
                if self.busy[1] != u32::MAX {
                    strayed.append(&mut self.in_cache);
                }
            }
            (0x11_03c0, 1) => {
                assert_eq!(self.flushes, 2, "flushed before the reset");
                assert!(self.held_since.is_none() && !self.ready);
                self.held_since = Some(time);
            }
            (0x11_03c0, 0) => {
                let since = self.held_since.take().expect("the GSP is not held");
                assert!(time - since >= 10, "too short a reset");
            }
            (0x11_0040, _) => self.mailboxes[0] = value,
            (0x11_0044, _) => self.mailboxes[1] = value,
            (0x11_1668, 0x11) => self.configured = true,
            (0x11_0180, 0x1100_0000) => self.places[0] = 0,
            (0x11_01c0, 0x100_0000..0x101_0000) => self.places[1] = value & 0xffff,
            (0x11_0184, _) => {
                self.code[self.places[0] as usize / 4] = value;
                self.places[0] += 4;
            }
            (0x11_01c4, _) => {
                self.data[self.places[1] as usize / 4] = value;
                self.places[1] += 4;
            }
            (0x11_1388, 1) => self.start(cleaned),
            _ => return false,
        }
        true
    }

    /// A program in the GPU writes to memory, at these places of the region.
    pub fn written_by_gpu(&mut self, offsets: &[u64]) {
        let region = self.region;
        self.in_flight.extend(offsets.iter().map(|at| region + at));
    }

    fn busy_for(&mut self) -> u32 {
        if self.starts > 0 {
            self.flushes_after += 1;
            // Those of the next step are not the matter here.
            let of_step_4 = self.flush_busy_after.get(self.flushes_after - 1);
            let later = self.flush_busy_later;
            let later = later.filter(|(number, _)| number + 4 <= self.flushes_after);
            let usual = later.map_or(self.flush_busy, |(_, busy)| busy);
            of_step_4.copied().unwrap_or(usual)
        } else {
            self.flush_busy
        }
    }

    /// The boot ROM and ACR look at what they were given.
    fn start(&mut self, cleaned: &Ranges) {
        assert!(self.configured, "no boot configuration");
        let bytes = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let [text, data, manifest] = self.files;
        let (code, memory) = (bytes(&self.code), bytes(&self.data));
        assert!(code.starts_with(text), "not ACR's text");
        assert!(memory.starts_with(data), "not ACR's data");
        assert!(memory.ends_with(manifest), "not ACR's manifest");

        // SAFETY: as every address that a test's driver hands out, it is in
        // the memory of the test's region: checked first.
        let read = |address: u64, at: usize| unsafe {
            let inside = |(start, length): &(u64, u64)| {
                *start <= address && address + 4096 <= start + length
            };
            assert!(
                (self.region..self.region + (64 << 20)).contains(&address)
                    && cleaned.iter().any(inside),
                "{address:#x} was not cleaned"
            );
            ((address + at as u64) as *const u32).read_volatile()
        };
        let address = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
        let own = address(self.mailboxes[0], self.mailboxes[1]);
        let [image, pmu] = [72, 80].map(|at| address(read(own, at), read(own, at + 4)));
        assert_eq!((read(own, 8), read(own, 68)), (1, 0x4_1100));
        assert_eq!((read(image, 0), read(pmu, 0)), (13, 4));
        // The first MiB behind them, whose zeros are looked at later.
        read(own + (1 << 20), 0);

        self.starts += 1;
        let writes = core::mem::take(&mut self.writes);
        self.written_by_gpu(&writes);
    }
}
