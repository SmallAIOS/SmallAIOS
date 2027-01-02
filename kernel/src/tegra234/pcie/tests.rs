// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::{vec, vec::Vec};

/// Two functions' configuration space. Everything else panics, so a refused
/// request that reads anyway fails its test.
struct Fake {
    port: Vec<u32>,
    chip: Vec<u32>,
    /// Offsets read.
    log: Vec<u32>,
    /// Offset that gives no answer.
    dead: Option<u32>,
}

impl Ecam for Fake {
    type Error = &'static str;
    fn read(&mut self, offset: u32) -> Result<u32, &'static str> {
        self.log.push(offset);
        assert!(offset.is_multiple_of(4));
        if self.dead == Some(offset) {
            return Err("fault");
        }
        let (page, word) = (offset >> 12, (offset as usize & 0xFFF) / 4);
        match page {
            0 => Ok(self.port[word]),
            0x100 => Ok(self.chip[word]),
            _ => panic!("read at {offset:#x}"),
        }
    }
}

const WHERE_CHIP: u32 = 1 << 20;

/// The port and the chip as `lspci` shows them on the board, with its
/// addresses in the port's window.
fn board() -> Space<Fake> {
    let mut port = vec![0u32; 1024];
    port[0] = 0x229C_10DE;
    port[1] = 0x0010_0407;
    port[2] = 0x0604_00A1;
    port[3] = 0x0001_0000;
    port[6] = 0x0001_0100;
    port[8] = 0x4000_4000; // passes 0x40000000 to 0x400fffff on
    port[13] = 0x40;
    port[0x40 / 4] = 0x0003_5001; // power, then 0x50
    port[0x50 / 4] = 0x0080_7005; // MSI, then 0x70
    port[0x70 / 4] = 0x0042_0010; // PCI Express, last
    port[0x7C / 4] = 0x0010_0024; // best: speed 4, 2 lanes, reports
    port[0x80 / 4] = 0x2011_0000; // now: active, 1 lane, speed 1
    port[0x100 / 4] = 0x1481_0001;
    port[0x148 / 4] = 0x0001_0019;
    let mut chip = vec![0u32; 1024];
    chip[0] = 0x8168_10EC;
    chip[1] = 0x0010_0407;
    chip[2] = 0x0200_0015;
    chip[4] = 0x0000_1001;
    chip[6] = 0x4000_4004; // region 2, 64 bits
    chip[8] = 0x4000_0004; // region 4, 64 bits
    chip[13] = 0x40;
    chip[0x40 / 4] = 0xFFC3_5001;
    chip[0x50 / 4] = 0x0080_7005;
    chip[0x70 / 4] = 0x0002_B010;
    chip[0x7C / 4] = 0x0000_0011;
    chip[0x80 / 4] = 0x1011_0000;
    chip[0xB0 / 4] = 0x0003_D011;
    chip[0xD0 / 4] = 0x0000_0003;
    Space(Fake {
        port,
        chip,
        log: Vec::new(),
        dead: None,
    })
}

fn headers(space: &mut Space<Fake>) -> (Header, Header) {
    let port = space.header(PORT).unwrap().unwrap();
    let chip = space.header(CHIP).unwrap().unwrap();
    (port, chip)
}

fn ids(list: &Capabilities) -> Vec<(u16, u16)> {
    list.entries().iter().map(|c| (c.id, c.offset)).collect()
}

#[test]
fn reads_a_normal_space() {
    let mut space = board();
    let (port, chip) = headers(&mut space);
    assert_eq!((port.vendor, port.device), (0x10DE, 0x229C));
    assert_eq!((port.class, port.revision, port.kind), (0x06_0400, 0xA1, 1));
    assert_eq!(port.buses, [0, 1, 1]);
    assert!(port.is_memory_on() && port.is_master());
    assert_eq!((chip.vendor, chip.device), (0x10EC, 0x8168));
    assert_eq!((chip.class, chip.revision, chip.kind), (0x02_0000, 0x15, 0));
    assert_eq!((chip.buses, chip.forwards), ([0; 3], 0));
    let memory = |address| Region::Memory {
        address,
        wide: true,
        prefetchable: false,
    };
    assert_eq!(
        regions(&chip.addresses),
        [
            Region::Ports(0x1000),
            Region::Unused,
            memory(0x4000_4000),
            Region::Upper,
            memory(0x4000_0000),
            Region::Upper
        ]
    );

    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!(list.malformed, None);
    assert_eq!(ids(&list), [(1, 0x40), (5, 0x50), (0x10, 0x70)]);
    assert_eq!(space.power_state(PORT, &list), Ok(Some(0)));
    assert_eq!(
        space.link(PORT, &list),
        Ok(Some(Link {
            speed: 1,
            lanes: 1,
            best_speed: 4,
            best_lanes: 2,
            active: true,
            reports: true,
            training: false,
        }))
    );
    let list = space.capabilities(CHIP, &chip).unwrap();
    assert_eq!(
        ids(&list),
        [(1, 0x40), (5, 0x50), (0x10, 0x70), (0x11, 0xB0), (3, 0xD0)]
    );
    assert_eq!(list.find(CAP_MSIX).unwrap().first >> 16, 3);
    let list = space.extended(PORT).unwrap();
    assert_eq!(ids(&list), [(1, 0x100), (0x19, 0x148)]);
    // No list.
    assert_eq!(space.extended(CHIP).unwrap().entries(), []);
}

#[test]
fn a_bridge_has_two_address_registers() {
    let mut space = board();
    space.0.port[4] = 0xA000_0000;
    let (port, _) = headers(&mut space);
    // The third holds its bus numbers.
    assert_eq!(port.addresses, [0xA000_0000, 0, 0, 0, 0, 0]);
}

#[test]
fn an_absent_device_is_nobody() {
    let mut space = board();
    space.0.chip.fill(u32::MAX);
    assert_eq!(space.header(CHIP), Ok(None));
    assert_eq!(space.0.log, [WHERE_CHIP]);
    assert_eq!(space.extended(CHIP).unwrap().entries(), []);
}

#[test]
fn other_functions_and_offsets_are_refused_without_a_read() {
    let mut space = board();
    for bus in 0..=255u8 {
        for slot in 0..=255u8 {
            let function = Function(bus, slot >> 3, slot & 7);
            if function == PORT || function == CHIP {
                continue;
            }
            assert_eq!(space.read(function, 0), Err(ReadError::Refused));
        }
    }
    for function in [PORT, CHIP] {
        for offset in [1, 2, 3, 0xFFE, 0x1000, 0x1004, 1 << 20, u32::MAX - 3] {
            assert_eq!(space.read(function, offset), Err(ReadError::Refused));
        }
    }
    assert_eq!(space.header(Function(0, 1, 0)), Err(ReadError::Refused));
    assert_eq!(space.extended(Function(1, 0, 1)), Err(ReadError::Refused));
    assert!(space.0.log.is_empty());
    assert_eq!(space.read(PORT, 0xFFC), Ok(0));
    assert_eq!(space.read(CHIP, 0xFFC), Ok(0));
    assert_eq!(space.0.log, [0xFFC, WHERE_CHIP + 0xFFC]);
}

#[test]
fn a_list_that_loops_ends() {
    let mut space = board();
    // To an earlier entry, and to itself.
    for back in [0x40, 0x50, 0x70] {
        space.0.port[0x70 / 4] = 0x0042_0010 | back << 8;
        let (port, _) = headers(&mut space);
        space.0.log.clear();
        let list = space.capabilities(PORT, &port).unwrap();
        assert_eq!(list.malformed, Some(Malformed::Loops));
        assert_eq!(list.entries().len(), 3);
        assert_eq!(space.0.log.len(), 5);
        // Nothing in it is used.
        assert_eq!(list.find(CAP_EXPRESS), None);
        assert_eq!(space.link(PORT, &list), Ok(None));
    }
    space.0.port[0x148 / 4] = 0x1001_0019;
    let list = space.extended(PORT).unwrap();
    assert_eq!(list.malformed, Some(Malformed::Loops));
}

#[test]
fn a_list_that_leaves_its_area_ends() {
    let mut space = board();
    // Into the header.
    space.0.port[0x50 / 4] = 0x0080_2005;
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!(list.malformed, Some(Malformed::Outside));
    assert_eq!(list.entries().len(), 2);
    // The other list, into the first one's area.
    space.0.port[0x148 / 4] = 0x0401_0019;
    let list = space.extended(PORT).unwrap();
    assert_eq!(list.malformed, Some(Malformed::Outside));
}

/// The last entry begins in the last four bytes, so its contents would be
/// past the 4 KiB.
#[test]
fn a_list_that_runs_past_the_end_reads_nothing_there() {
    let mut space = board();
    space.0.port[0x148 / 4] = 0xFFC1_0019;
    space.0.port[0xFFC / 4] = 0x0001_0003;
    let list = space.extended(PORT).unwrap();
    assert_eq!(ids(&list).last(), Some(&(3, 0xFFC)));
    assert_eq!(list.malformed, None);
    space.0.log.clear();
    assert_eq!(space.read(PORT, 0xFFC + 4), Err(ReadError::Refused));
    // The same for the capabilities this reader looks into.
    space.0.port[0x50 / 4] = 0x0080_F405;
    space.0.port[0xF4 / 4] = 0x0042_FC10;
    space.0.port[0xFC / 4] = 0x0000_0001;
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!(ids(&list)[2..], [(0x10, 0xF4), (1, 0xFC)]);
    space.0.log.clear();
    assert_eq!(space.link(PORT, &list), Ok(None));
    assert!(space.0.log.is_empty());
}

#[test]
fn a_list_without_end_stops_at_the_limit() {
    let mut space = board();
    // Every entry points to the next 16 bytes.
    for at in (0x100..0xFF0).step_by(16) {
        space.0.port[at / 4] = ((at as u32 + 16) << 20) | 0x1_0002;
    }
    space.0.log.clear();
    let list = space.extended(PORT).unwrap();
    assert_eq!(list.malformed, Some(Malformed::TooLong));
    assert_eq!(list.entries().len(), MOST);
    assert_eq!(space.0.log.len(), MOST + 1);
    // All words of the first 256 bytes: exactly the limit, and no more.
    for at in (0x40..0xFC).step_by(4) {
        space.0.port[at / 4] = (at as u32 + 4) << 8 | 2;
    }
    space.0.port[0xFC / 4] = 2;
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!((list.entries().len(), list.malformed), (MOST, None));
}

#[test]
fn a_read_without_answer_ends_everything() {
    for dead in [0, 4, 8, 0xC, 0x10, 0x18, 0x20, 0x34, 0x50, 0x7C, 0x80, 0x44] {
        let mut space = board();
        space.0.dead = Some(dead);
        let mut all = || {
            let port = space.header(PORT)?.unwrap();
            let list = space.capabilities(PORT, &port)?;
            space.link(PORT, &list)?;
            space.power_state(PORT, &list)
        };
        assert_eq!(all(), Err(ReadError::Failed("fault")), "{dead:#x}");
        // And nothing was read after it.
        assert_eq!(space.0.log.last(), Some(&dead));
    }
}

#[test]
fn no_list_if_the_header_has_none() {
    let mut space = board();
    space.0.chip[1] = 0x0000_0407;
    let (_, chip) = headers(&mut space);
    space.0.log.clear();
    assert_eq!(space.capabilities(CHIP, &chip).unwrap().entries(), []);
    assert!(space.0.log.is_empty());
}

#[test]
fn the_boards_chip_is_identified() {
    let mut space = board();
    let (port, chip) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    let link = space.link(PORT, &list).unwrap();
    assert_eq!(may_read_device(&port, link), Ok(()));
    // The address another kernel reports for it on an Orin Nano.
    assert_eq!(identify(&chip, &RTL8168, &WINDOW), Ok(0x35_2800_4000));
    for state in [None, Some(0)] {
        assert_eq!(may_read_registers(&port, &chip, state, &RTL8168), Ok(()));
    }
}

#[test]
fn every_way_not_to_reach_the_device() {
    let mut space = board();
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    let link = space.link(PORT, &list).unwrap().unwrap();
    let down = Link {
        active: false,
        ..link
    };
    let silent = Link {
        reports: false,
        ..link
    };
    assert_eq!(may_read_device(&port, Some(down)), Err(Problem::LinkDown));
    assert_eq!(
        may_read_device(&port, Some(silent)),
        Err(Problem::LinkUnknown)
    );
    assert_eq!(may_read_device(&port, None), Err(Problem::LinkUnknown));
    for buses in [[0, 0, 0], [0, 2, 2], [1, 1, 1]] {
        let port = Header { buses, ..port };
        assert_eq!(may_read_device(&port, Some(link)), Err(Problem::NotRouted));
    }
    let port = Header { kind: 0, ..port };
    assert_eq!(may_read_device(&port, Some(link)), Err(Problem::NotRouted));
}

#[test]
fn every_way_not_to_be_the_chip() {
    let mut space = board();
    let (_, good) = headers(&mut space);
    let check = |chip: Header| identify(&chip, &RTL8168, &WINDOW);
    let with = |register: usize, value: u32| {
        let mut chip = good;
        chip.addresses[register] = value;
        check(chip)
    };
    let vendor = Header {
        vendor: 0x8086,
        ..good
    };
    assert_eq!(check(vendor), Err(Problem::OtherDevice));
    let device = Header {
        device: 0x8139,
        ..good
    };
    assert_eq!(check(device), Err(Problem::OtherDevice));
    for class in [0x01_0802, 0x02_8000, 0] {
        assert_eq!(check(Header { class, ..good }), Err(Problem::OtherClass));
    }
    assert_eq!(check(Header { kind: 1, ..good }), Err(Problem::OtherClass));
    // No address, a port address, an address register of the one before.
    assert_eq!(with(2, 4), Err(Problem::NoRegion(2)));
    assert_eq!(with(2, 0x1001), Err(Problem::NoRegion(2)));
    assert_eq!(with(4, 0), Err(Problem::NoRegion(4)));
    // Below, above, just past the end, and with an upper half.
    for address in [0x3FFF_F004, 0x4800_0004, 0xFFFF_F004, 0x1004] {
        assert_eq!(with(2, address), Err(Problem::RegionOutside(2)));
    }
    assert_eq!(with(3, 1), Err(Problem::RegionOutside(2)));
    assert_eq!(with(4, 0x47FF_D004), Err(Problem::RegionOutside(4)));
    // The very end is inside.
    assert_eq!(with(2, 0x47FF_F004), Ok(0x35_2FFF_F000));
    assert!(with(4, 0x47FF_C004).is_ok());
    for address in [0x4000_0004, 0x4000_1004, 0x4000_3004] {
        assert_eq!(with(2, address), Err(Problem::RegionsOverlap));
    }
    assert_eq!(with(4, 0x4000_1004), Err(Problem::RegionsOverlap));
}

#[test]
fn every_way_the_registers_would_not_answer() {
    let mut space = board();
    let (port, chip) = headers(&mut space);
    let check = |port, chip, state| may_read_registers(&port, &chip, state, &RTL8168);
    let off = |header: Header| Header {
        command: header.command & !2,
        ..header
    };
    assert_eq!(check(off(port), chip, None), Err(Problem::PortMemoryOff));
    assert_eq!(check(port, off(chip), None), Err(Problem::MemoryOff));
    for state in 1..4 {
        assert_eq!(check(port, chip, Some(state)), Err(Problem::Asleep));
        // "Memory access is off" is said only if nothing else is wrong.
        assert_eq!(check(port, off(chip), Some(state)), Err(Problem::Asleep));
    }
    // Another megabyte, and the usual way to say "nothing": first above last.
    for forwards in [0x4010_4010, 0x3FF0_3FF0, 0x0000_FFF0, 0] {
        let port = Header { forwards, ..port };
        assert_eq!(check(port, chip, None), Err(Problem::NotForwarded(2)));
        assert_eq!(check(port, off(chip), None), Err(Problem::NotForwarded(2)));
    }
}

#[test]
fn only_a_clear_yes_opens_the_port() {
    assert_eq!(port_power(Some(1), Some(1)), PortPower::On);
    assert_eq!(port_power(Some(1), Some(u32::MAX)), PortPower::On);
    for clock in [None, Some(0), Some(1)] {
        let domain = PortPower::Off("its power domain is off");
        assert_eq!(port_power(Some(0), clock), domain);
    }
    for power in [None, Some(1), Some(2)] {
        let clock = PortPower::Off("its clock is off");
        assert_eq!(port_power(power, Some(0)), clock);
    }
    // No answer is not "off".
    for power in [None, Some(2), Some(3), Some(u32::MAX)] {
        assert_eq!(port_power(power, Some(1)), PortPower::Unknown);
        assert_eq!(port_power(power, None), PortPower::Unknown);
    }
    assert_eq!(port_power(Some(1), None), PortPower::Unknown);
}

// What a broken or hostile device could answer.

#[test]
fn the_last_address_register_has_no_upper_half() {
    for (last, address) in [(0x4, 0), (0xFFFF_FFFC, 0xFFFF_FFF0)] {
        let found = regions(&[0, 0, 0, 0, 0, last]);
        let wanted = if address == 0 {
            Region::Unused
        } else {
            Region::Memory {
                address,
                wide: false,
                prefetchable: true,
            }
        };
        assert_eq!(found[5], wanted);
    }
}

#[test]
fn nobody_is_known_by_the_vendor_alone() {
    let mut space = board();
    space.0.chip[0] = 0x1234_FFFF;
    assert_eq!(space.header(CHIP), Ok(None));
}

#[test]
fn a_header_of_an_unknown_kind_has_no_list_and_no_addresses() {
    let mut space = board();
    space.0.port[3] = 0x0002_0000;
    let (port, _) = headers(&mut space);
    assert_eq!((port.kind, port.addresses), (2, [0; 6]));
    space.0.log.clear();
    assert_eq!(space.capabilities(PORT, &port).unwrap().entries(), []);
    assert!(space.0.log.is_empty());
}

#[test]
fn reserved_bits_in_a_list_do_not_count() {
    let mut space = board();
    space.0.port[13] = 0x43;
    space.0.port[0x40 / 4] |= 0x0300;
    space.0.port[0x100 / 4] |= 0x0030_0000;
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!(ids(&list), [(1, 0x40), (5, 0x50), (0x10, 0x70)]);
    let list = space.extended(PORT).unwrap();
    assert_eq!(ids(&list), [(1, 0x100), (0x19, 0x148)]);
}

#[test]
fn a_power_capability_without_room_is_not_read() {
    let mut space = board();
    space.0.port[13] = 0xFC;
    space.0.port[0xFC / 4] = 1;
    let (port, _) = headers(&mut space);
    let list = space.capabilities(PORT, &port).unwrap();
    assert_eq!(ids(&list), [(1, 0xFC)]);
    space.0.log.clear();
    assert_eq!(space.power_state(PORT, &list), Ok(None));
    assert!(space.0.log.is_empty());
}

#[test]
fn a_region_larger_than_the_window_is_outside() {
    let mut space = board();
    let (_, chip) = headers(&mut space);
    let window = Window {
        size: 0x800,
        bus: 0x4000_4000,
        ..WINDOW
    };
    assert_eq!(
        identify(&chip, &RTL8168, &window),
        Err(Problem::RegionOutside(2))
    );
}

#[test]
fn control_block_and_smmu() {
    let (low, high) = (0x3000_0000, 0x35);
    assert!(is_ecam_on(low, high, 0x8FFF_FFFF, ECAM));
    assert!(!is_ecam_on(low, high, 0x0FFF_FFFF, ECAM));
    assert!(!is_ecam_on(0, 0, 0x8FFF_FFFF, ECAM));
    assert!(!is_ecam_on(low, 0, 0x8FFF_FFFF, ECAM));
    assert!(control_says_link_up(1) && !control_says_link_up(0xFE));
    assert_eq!(training_state(0x11 << 3 | 0b111 | 1 << 21), 0x11);
    let mode = |control| smmu_mode(control).split(',').next().unwrap();
    assert_eq!(mode(1), "switched off");
    assert_eq!(mode(1 | 1 << 10), "switched off");
    assert!(smmu_mode(1 << 10).contains("BLOCKED"));
    assert!(smmu_mode(0).ends_with("pass"));
    assert!(smmu_mode(u32::MAX).contains("not to be trusted"));
}

#[test]
fn chip_registers() {
    // Bits 28 and 29 do not count.
    assert_eq!(version(0x5410_0000), 0x541);
    assert_eq!(version(0x6C0F_FFFF), 0x6C0);
    assert_eq!(version(0x5710_0000), 0x541);
    assert_eq!(mac_state(0, 0xABCD_0000), "all zero");
    assert_eq!(mac_state(u32::MAX, u32::MAX), "all ones");
    assert_eq!(mac_state(0, 1), "set");
    assert_eq!(mac_state(2, 0), "set");
    assert_eq!(running(0x08), (true, false));
    assert_eq!(running(0x04), (false, true));
    assert_eq!(running(0x10), (false, false));
    assert_eq!(cable(0x11), None);
    assert_eq!(cable(0x13), Some(1000));
    assert_eq!(cable(0x0B), Some(100));
    assert_eq!(cable(0x07), Some(10));
    assert_eq!(cable(0x02), Some(0));
}

#[cfg(feature = "orin-net")]
mod writes {
    use super::*;

    impl EcamWrite for Fake {
        /// Only the chip's command register can be written, and its status
        /// register in the upper half must get zeros.
        fn write(&mut self, offset: u32, value: u32) -> Result<(), &'static str> {
            assert_eq!(offset, WHERE_CHIP + 4, "written at {offset:#x}");
            assert_eq!(value >> 16, 0, "status bits would be cleared");
            if self.dead == Some(offset) {
                return Err("fault");
            }
            self.chip[1] = self.chip[1] & 0xFFFF_0000 | value;
            Ok(())
        }
    }

    #[test]
    fn the_two_grants_are_all_that_is_written() {
        let mut space = board();
        let before = space.state().unwrap();
        // As UEFI leaves it: bus mastering on.
        assert!(before.is(Grant::RegistersAndMemory));
        space.grant(Grant::Registers).unwrap();
        assert_eq!(space.0.chip[1], 0x0010_0402);
        assert!(space.state().unwrap().is(Grant::Registers));
        assert!(!space.state().unwrap().is(Grant::RegistersAndMemory));
        space.grant(Grant::RegistersAndMemory).unwrap();
        assert_eq!(space.0.chip[1], 0x0010_0406);
        assert!(space.state().unwrap().is(Grant::RegistersAndMemory));
        // Memory access off is neither.
        space.0.chip[1] = 0x0010_0400;
        assert!(!space.state().unwrap().is(Grant::Registers));
        // Nobody there.
        space.0.chip[1] = u32::MAX;
        assert!(!space.state().is_ok_and(|s| s.is(Grant::RegistersAndMemory)));
        space.0.dead = Some(WHERE_CHIP + 4);
        assert_eq!(space.grant(Grant::Registers), Err("fault"));
        assert_eq!(space.state(), Err(ReadError::Failed("fault")));
    }

    #[test]
    fn a_refused_access_shows_in_the_status() {
        let mut space = board();
        space.0.chip[1] |= 1 << 31;
        let before = space.state().unwrap();
        assert!(
            !before.was_refused_since(before),
            "an old one does not count"
        );
        for bit in 16..32 {
            space.0.chip[1] = 0x8010_0406 | 1 << bit;
            let counts = matches!(bit - 16, 8 | 11 | 12 | 13 | 14);
            let now = space.state().unwrap();
            assert_eq!(now.was_refused_since(before), counts, "bit {bit}");
        }
    }

    #[test]
    fn a_link_of_which_nothing_is_known_does_not_count_as_awake() {
        assert_eq!(stays_awake(Some(false), false), Ok(()));
        let asleep = Err("the PCIe link may go to sleep by itself");
        assert_eq!(stays_awake(Some(true), false), asleep);
        assert_eq!(stays_awake(Some(true), true), asleep, "no exception");
        let unknown = Err("it is not known that the PCIe link stays awake");
        assert_eq!(stays_awake(None, false), unknown);
        assert_eq!(stays_awake(None, true), Ok(()), "QEMU's stand-in");
        // One odd entry makes the whole list worthless.
        let mut space = board();
        space.0.chip[0x34 / 4] = 0x0C;
        let header = space.header(CHIP).unwrap().unwrap();
        let list = space.capabilities(CHIP, &header).unwrap();
        assert!(list.malformed.is_some());
        let found = space.link_may_sleep(CHIP, &list).unwrap();
        assert_eq!(stays_awake(found, false), unknown);
    }

    #[test]
    fn the_last_write_is_made_once_and_forbids_memory() {
        let last = LastWrite::new();
        assert_eq!(last.take(), None, "nothing was begun");
        last.arm(0x28_0000_0000);
        assert_eq!(last.take(), Some((0x28_0010_0004, 0x0402)));
        assert_eq!(last.take(), None, "an error in it does not repeat it");
    }

    #[test]
    fn a_link_that_may_sleep_is_noticed() {
        for function in [PORT, CHIP] {
            let mut space = board();
            let header = space.header(function).unwrap().unwrap();
            let list = space.capabilities(function, &header).unwrap();
            assert_eq!(space.link_may_sleep(function, &list), Ok(Some(false)));
            for (bits, sleeps) in [(1, true), (2, true), (0x100, true), (0x40, false)] {
                let space_of = if function == PORT {
                    &mut space.0.port
                } else {
                    &mut space.0.chip
                };
                space_of[0x80 / 4] = 0x1011_0000 | bits;
                assert_eq!(space.link_may_sleep(function, &list), Ok(Some(sleeps)));
            }
            let none = Capabilities::EMPTY;
            assert_eq!(space.link_may_sleep(function, &none), Ok(None));
        }
    }
}
