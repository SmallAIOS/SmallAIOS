// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Integration tests of the networking a Tegra board gets with `tegra-net`:
//! the RTL8168 driver on the model of its chip, the interface layer on top,
//! and the address from DHCP or fixed. Every frame crosses the chip's rings.

#![cfg(all(
    feature = "rtl8168",
    feature = "netif",
    feature = "dhcp",
    feature = "static-ip"
))]

mod common;

use common::{started, static_address, OUR_IP, PEER_IP, PEER_MAC};
use smallaios_net::arp::{self, ArpOperation, ArpPacket};
use smallaios_net::dhcp::{
    DhcpClient, DhcpMessage, CLIENT_PORT, MSG_TYPE_ACK, MSG_TYPE_DISCOVER, MSG_TYPE_OFFER,
    MSG_TYPE_REQUEST, OPT_LEASE_TIME, OPT_MSG_TYPE, OPT_ROUTER, OPT_SERVER_ID, OPT_SUBNET_MASK,
    SERVER_PORT,
};
use smallaios_net::ethernet::{
    EthernetFrame, MacAddress, ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV6,
};
use smallaios_net::icmp;
use smallaios_net::ipv4::{Ipv4Addr, Ipv4Header, PROTOCOL_ICMP, PROTOCOL_UDP};
use smallaios_net::ipv6::{Ipv6Addr, Ipv6Header};
use smallaios_net::ndp;
use smallaios_net::netif::{Interface, Ipv4Config, Ipv4Source, Ipv6State, NetEvent, NoTcp};
use smallaios_net::rtl8168::attach::Host;
use smallaios_net::rtl8168::model::{Delivery, Event, Model, MODEL_MAC};
use smallaios_net::rtl8168::one_reply::OneReply;
use smallaios_net::rtl8168::{Error, Progress, Rtl8168, Step, FRAMES_PER_POLL};
use smallaios_net::static_ip::{self, InterfaceConfig, StaticIpConfig};
use smallaios_net::udp::UdpHeader;
use smallaios_net::{LinkSpeed, NetError, NetworkDevice};
use std::sync::Mutex;

const SERVER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);

/// Serialize tests that mutate global static IP state.
static STATIC_IP_LOCK: Mutex<()> = Mutex::new(());

// --- A board and the machine at the other end of its cable ------------------

struct Board {
    model: Model,
    interface: Interface<Rtl8168<Model>>,
    now_ms: u64,
}

impl Board {
    fn new(source: Ipv4Source) -> Self {
        let model = Model::new();
        let interface = Interface::new(started(&model), source, 7).unwrap();
        Board {
            model,
            interface,
            now_ms: 0,
        }
    }

    /// Fixed IPv4 address, IPv6 address checked, nothing on the cable.
    fn ready() -> Self {
        let mut board = Board::new(Ipv4Source::Static(static_address(OUR_IP)));
        board.run_for(3_000);
        assert_eq!(board.interface.status().ipv6_state, Ipv6State::Ready);
        board
    }

    /// Let time pass, poll once, and return what came out of the chip.
    fn poll_after(&mut self, ms: u64) -> Vec<Vec<u8>> {
        self.now_ms += ms;
        self.model.advance(ms * 1_000);
        self.interface.poll(self.now_ms, &mut NoTcp);
        std::iter::from_fn(|| self.model.next_sent()).collect()
    }

    fn run_for(&mut self, ms: u64) -> Vec<Vec<u8>> {
        (0..ms / 10).flat_map(|_| self.poll_after(10)).collect()
    }

    fn exchange(&mut self, frame: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!(self.model.deliver(frame), Delivery::Stored);
        self.poll_after(1)
    }

    fn events(&mut self) -> Vec<NetEvent> {
        std::iter::from_fn(|| self.interface.next_event()).collect()
    }
}

fn mac(octets: [u8; 6]) -> MacAddress {
    MacAddress::from_bytes(&octets).unwrap()
}

fn frame(dst: MacAddress, ether_type: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = EthernetFrame {
        dst_mac: dst,
        src_mac: mac(PEER_MAC),
        ether_type,
        payload: payload.to_vec(),
    }
    .serialize();
    bytes.resize(bytes.len().max(EthernetFrame::MIN_FRAME_LEN), 0);
    bytes
}

fn ipv4_frame(addresses: (Ipv4Addr, Ipv4Addr), protocol: u8, payload: &[u8]) -> Vec<u8> {
    let header = Ipv4Header {
        version: 4,
        ihl: 5,
        dscp: 0,
        total_length: (20 + payload.len()) as u16,
        identification: 1,
        flags: 0,
        fragment_offset: 0,
        ttl: 64,
        protocol,
        checksum: 0,
        src_addr: addresses.0,
        dst_addr: addresses.1,
    };
    let packet = [&header.serialize()[..], payload].concat();
    frame(mac(MODEL_MAC), ETHERTYPE_IPV4, &packet)
}

fn arp_request(target: Ipv4Addr) -> Vec<u8> {
    let request = arp::create_request(mac(PEER_MAC), *PEER_IP.as_bytes(), *target.as_bytes());
    frame(MacAddress::BROADCAST, ETHERTYPE_ARP, &request.serialize())
}

/// A neighbour tells everyone that it has this address.
fn objection(address: Ipv6Addr) -> Vec<u8> {
    let (group, peer) = (Ipv6Addr::ALL_NODES, mac(PEER_MAC));
    let message = ndp::create_neighbor_advertisement(&address, &group, &peer, false).unwrap();
    let header = Ipv6Header {
        version: 6,
        traffic_class: 0,
        flow_label: 0,
        payload_length: message.len() as u16,
        next_header: 58,
        hop_limit: 255,
        src_addr: address,
        dst_addr: group,
    };
    let packet = [&header.serialize()[..], &message].concat();
    frame(mac([0x33, 0x33, 0, 0, 0, 1]), ETHERTYPE_IPV6, &packet)
}

// --- The driver below the interface layer -----------------------------------

#[test]
fn an_unknown_chip_is_refused_and_gives_no_interface() {
    let model = Model::new();
    model.set_version(0x6c0);
    let mut driver = model.driver();
    for _ in 0..10 {
        assert!(matches!(driver.poll(), Err(Error::UnknownVersion(0x6c0))));
    }
    driver.upkeep();
    assert_eq!(driver.link_status(), None);
    let writes = |event: &Event| matches!(event, Event::Write { .. });
    assert!(!model.take_log().iter().any(writes), "the chip was written");
    // No interface either: there is no address to build it on.
    let interface = Interface::new(driver, Ipv4Source::Dhcp, 0);
    assert!(matches!(interface, Err(NetError::InvalidAddress)));
}

#[test]
fn an_interface_needs_a_started_driver() {
    let model = Model::new();
    let driver = model.driver();
    assert_eq!(driver.status().step, Step::Identify);
    let interface = Interface::new(driver, Ipv4Source::Dhcp, 0);
    assert!(matches!(interface, Err(NetError::InvalidAddress)));
}

#[test]
fn arp_and_ping_are_answered_through_the_rings() {
    let mut board = Board::ready();
    // More than one turn of the ring
    let rounds = if cfg!(miri) { 3 } else { 300 };
    for round in 0..rounds {
        let sent = board.exchange(&arp_request(OUR_IP));
        assert_eq!(sent.len(), 1, "round {round}");
        let reply = ArpPacket::parse(&sent[0][14..]).unwrap();
        assert_eq!(reply.operation, ArpOperation::Reply);
        assert_eq!(reply.sender_hw, mac(MODEL_MAC));
        assert_eq!(reply.sender_ip, *OUR_IP.as_bytes());

        let data: Vec<u8> = (0..round * 4).map(|i: u16| i as u8).collect();
        let ping = icmp::create_echo_request(5, round, &data).serialize();
        let sent = board.exchange(&ipv4_frame((PEER_IP, OUR_IP), PROTOCOL_ICMP, &ping));
        assert_eq!(sent.len(), 1, "round {round}");
        assert_eq!(sent[0][..6], PEER_MAC);
        let (_, reply) = Ipv4Header::parse(&sent[0][14..]).unwrap();
        assert_eq!(reply, icmp::create_echo_reply(5, round, &data).serialize());
        board.poll_after(100); // stay below the limit on replies to one station
    }
    assert!(board.exchange(&arp_request(PEER_IP)).is_empty());
}

/// The surroundings of a model: nothing ever goes wrong there.
struct Calm(Model);

impl Host for Calm {
    fn forbid_memory(&mut self) -> Result<(), &'static str> {
        self.0.set_bus_master(false);
        Ok(())
    }
    fn allow_memory(&mut self) -> Result<(), &'static str> {
        self.0.set_bus_master(true);
        Ok(())
    }
    fn look(&mut self) -> Result<(), &'static str> {
        Ok(())
    }
    fn cannot_forbid(&mut self) {
        unreachable!("taking the access away always works here");
    }
}

/// What the image for the first reply does: the whole stack runs, and one
/// answer to a ping leaves the board, whatever else it wants to say.
#[test]
fn the_image_for_the_first_reply_sends_one_answer_and_a_few_arp_replies() {
    let model = Model::left_running_by_firmware();
    let mut chip = model.attached(Calm(model.clone()), false);
    while chip.poll().unwrap() != Progress::Running {
        model.advance(100);
    }
    let source = Ipv4Source::Static(static_address(OUR_IP));
    let mut interface = Interface::new(OneReply::new(chip), source, 1).unwrap();
    let mut sent = Vec::new();
    for round in 0..50u16 {
        model.deliver(&arp_request(OUR_IP));
        let ping = icmp::create_echo_request(5, round, b"ping").serialize();
        model.deliver(&ipv4_frame((PEER_IP, OUR_IP), PROTOCOL_ICMP, &ping));
        for _ in 0..100 {
            model.advance(10_000);
            interface.poll(model.time() / 1000, &mut NoTcp);
        }
        sent.extend(core::iter::from_fn(|| model.next_sent()));
    }
    let is = |kind: u16| move |f: &&Vec<u8>| f[12..14] == kind.to_be_bytes();
    assert_eq!(sent.iter().filter(is(ETHERTYPE_ARP)).count(), 4);
    assert_eq!(sent.iter().filter(is(ETHERTYPE_IPV4)).count(), 1);
    assert_eq!(sent.len(), 5, "and nothing else");
    let held_back = interface.device().let_out().held_back;
    assert!(held_back > 90, "{held_back}");
}

/// The driver hands out a fixed number of frames per poll and counts bad ones
/// too. The address check must not take that for "nobody has objected".
#[test]
fn an_objection_behind_many_bad_frames_is_heard() {
    let mut board = Board::new(Ipv4Source::Dhcp);
    board.run_for(1_500);
    assert_ne!(board.interface.status().ipv6_state, Ipv6State::Ready);
    for _ in 0..FRAMES_PER_POLL {
        // No first and last mark: dropped by the driver
        board.model.deliver_raw(&[0; 64], 64);
    }
    let ours = board.interface.status().ipv6_addr;
    assert_eq!(board.model.deliver(&objection(ours)), Delivery::Stored);
    board.poll_after(10_000);
    assert_ne!(board.interface.status().ipv6_state, Ipv6State::Ready);
    board.poll_after(1);
    assert_eq!(board.interface.status().ipv6_state, Ipv6State::InUse);
}

#[test]
fn a_pulled_cable_stops_the_interface_and_it_resumes() {
    let mut board = Board::ready();
    board.events();
    board.model.set_cable(None);
    board.run_for(1_100);
    assert!(!board.interface.status().link_up);
    assert_eq!(board.events(), [NetEvent::LinkDown]);

    board.model.set_cable(Some((LinkSpeed::Mbps100, true)));
    board.run_for(1_100);
    assert_eq!(board.events(), [NetEvent::LinkUp]);
    let link = board.interface.device().link_status();
    assert_eq!(link, Some(LinkSpeed::Mbps100));
    let sent = board.exchange(&arp_request(OUR_IP));
    assert!(sent.iter().any(|f| f[12..14] == [0x08, 0x06]), "no answer");
}

#[test]
fn a_chip_that_vanishes_ends_the_link_and_nothing_else() {
    let mut board = Board::ready();
    board.events();
    board.model.set_faults(|f| f.gone = true);
    assert!(board.run_for(1_000).is_empty());
    assert_eq!(board.events(), [NetEvent::LinkDown]);
    let failure = board.interface.device().status().failure;
    assert_eq!(failure, Some(Error::DeviceGone));
}

// --- DHCP -------------------------------------------------------------------

/// What the board's DHCP client has sent, if this frame is from it.
fn dhcp_sent(frame: &[u8]) -> Option<DhcpMessage> {
    if frame[12..14] != ETHERTYPE_IPV4.to_be_bytes() {
        return None;
    }
    let (header, datagram) = Ipv4Header::parse(&frame[14..]).unwrap();
    assert_eq!(header.protocol, PROTOCOL_UDP);
    let (udp, payload) = UdpHeader::parse(datagram).unwrap();
    assert_eq!((udp.src_port, udp.dst_port), (CLIENT_PORT, SERVER_PORT));
    Some(DhcpMessage::parse(payload).unwrap())
}

fn dhcp_reply(to: &DhcpMessage, kind: u8) -> Vec<u8> {
    let mut reply = DhcpMessage {
        op: 2,
        xid: to.xid,
        yiaddr: *OUR_IP.as_bytes(),
        chaddr: to.chaddr,
        ..DhcpMessage::default()
    };
    reply.add_option(OPT_MSG_TYPE, &[kind]).unwrap();
    for (option, address) in [
        (OPT_SERVER_ID, *SERVER_IP.as_bytes()),
        (OPT_SUBNET_MASK, [255, 255, 255, 0]),
        (OPT_ROUTER, *SERVER_IP.as_bytes()),
        (OPT_LEASE_TIME, 3_600u32.to_be_bytes()),
    ] {
        reply.add_option(option, &address).unwrap();
    }
    reply.add_end_option().unwrap();
    let mut bytes = [0; 576];
    let length = reply.serialize(&mut bytes).unwrap();
    let datagram = UdpHeader::build_datagram(SERVER_PORT, CLIENT_PORT, &bytes[..length]);
    ipv4_frame((SERVER_IP, OUR_IP), PROTOCOL_UDP, &datagram)
}

#[test]
fn an_address_is_leased_through_the_chip() {
    let mut board = Board::new(Ipv4Source::Dhcp);
    assert_eq!(board.interface.status().ipv4, None);

    let sent = board.run_for(1_000);
    let discover = sent.iter().find_map(|f| dhcp_sent(f)).expect("no request");
    assert_eq!(discover.get_message_type(), Some(MSG_TYPE_DISCOVER));
    assert_eq!(discover.chaddr[..6], MODEL_MAC);

    let sent = board.exchange(&dhcp_reply(&discover, MSG_TYPE_OFFER));
    let request = sent.iter().find_map(|f| dhcp_sent(f)).expect("no request");
    assert_eq!(request.get_message_type(), Some(MSG_TYPE_REQUEST));
    assert_eq!(request.get_server_id(), Some(*SERVER_IP.as_bytes()));

    board.exchange(&dhcp_reply(&request, MSG_TYPE_ACK));
    let leased = Ipv4Config {
        addr: OUR_IP,
        prefix_len: 24,
        gateway: Some(SERVER_IP),
    };
    assert_eq!(board.interface.status().ipv4, Some(leased));
    assert!(board.events().contains(&NetEvent::Ipv4Ready));
    let sent = board.exchange(&arp_request(OUR_IP));
    assert!(sent.iter().any(|f| f[12..14] == [0x08, 0x06]), "no answer");
}

#[test]
fn a_fixed_address_sends_no_dhcp_request() {
    let mut board = Board::new(Ipv4Source::Static(static_address(OUR_IP)));
    let sent = board.run_for(5_000);
    assert!(!sent.is_empty(), "the IPv6 address is checked");
    assert!(sent.iter().all(|f| dhcp_sent(f).is_none()));
}

#[test]
fn test_dhcp_message_serialize_roundtrip() {
    let mut client = DhcpClient::new(MODEL_MAC);
    let discover = client.start_discover();

    let mut buf = [0u8; 576];
    let len = discover.serialize(&mut buf).unwrap();
    assert!(len >= 240); // BOOTP fixed + magic cookie

    let parsed = DhcpMessage::parse(&buf[..len]).unwrap();
    assert_eq!(parsed.op, 1);
    assert_eq!(parsed.xid, discover.xid);
    assert_eq!(parsed.chaddr[..6], MODEL_MAC);
}

// --- The static address holder ----------------------------------------------

fn static_config() -> StaticIpConfig {
    StaticIpConfig::new(
        *OUR_IP.as_bytes(),
        [255, 255, 255, 0],
        *SERVER_IP.as_bytes(),
        *SERVER_IP.as_bytes(),
    )
}

#[test]
fn test_static_ip_config_applied() {
    let _lock = STATIC_IP_LOCK.lock().unwrap();
    static_ip::clear_config();
    static_ip::apply_static_config(&static_config());
    let applied = static_ip::get_applied_config().unwrap();
    assert_eq!(applied.ipv4_addr, *OUR_IP.as_bytes());
    assert_eq!(applied.subnet_mask, [255, 255, 255, 0]);
    assert_eq!(applied.gateway, *SERVER_IP.as_bytes());
    static_ip::clear_config();
}

#[test]
fn test_static_ip_with_ipv6_dual_stack() {
    let _lock = STATIC_IP_LOCK.lock().unwrap();
    static_ip::clear_config();
    static_ip::apply_static_config(&static_config());
    let v6_addr = [0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    static_ip::apply_static_ipv6(v6_addr);
    assert_eq!(static_ip::get_applied_ipv6(), Some(v6_addr));
    static_ip::clear_config();
}

#[test]
fn test_static_overrides_dhcp() {
    match static_ip::resolve_config(Some(static_config())) {
        InterfaceConfig::Static(c) => assert_eq!(c.ipv4_addr, *OUR_IP.as_bytes()),
        InterfaceConfig::Dhcp => panic!("expected the static address"),
    }
}

#[test]
fn test_dhcp_fallback_when_no_static() {
    let resolved = static_ip::resolve_config(None);
    assert!(matches!(resolved, InterfaceConfig::Dhcp));
}
