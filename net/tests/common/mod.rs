// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the integration tests of the network stack share. All addresses are
//! from the ranges set aside for documentation (RFC 5737, RFC 7042).

use smallaios_net::ipv4::Ipv4Addr;
use smallaios_net::netif::Ipv4Config;
use smallaios_net::rtl8168::model::Model;
use smallaios_net::rtl8168::{Progress, Rtl8168};

/// The machine on the other end of the cable.
pub const PEER_MAC: [u8; 6] = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x02];
pub const OUR_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
pub const PEER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 20);

pub fn static_address(addr: Ipv4Addr) -> Ipv4Config {
    Ipv4Config {
        addr,
        prefix_len: 24,
        gateway: None,
    }
}

/// Start the chip as the board will: poll, and switch bus mastering on when
/// the driver asks for it. Then wait for the link.
pub fn started(model: &Model) -> Rtl8168<Model> {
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
