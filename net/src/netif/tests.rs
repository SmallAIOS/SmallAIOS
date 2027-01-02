// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Tests of the whole layer over a [`LoopbackDevice`]: frames in, frames out.
//! All addresses are from the documentation ranges (RFC 5737, RFC 3849,
//! RFC 7042).

use super::*;
use crate::arp::{self, ArpOperation, ArpPacket};
use crate::dhcp::*;
use crate::http1::{HttpConfig, HttpServer};
use crate::icmp;
use crate::ipv4::{self, Ipv4Addr, Ipv4Header, PROTOCOL_ICMP, PROTOCOL_TCP, PROTOCOL_UDP};
use crate::ipv6::{self, Ipv6Header};
use crate::ndp;
use crate::tcp::{
    Outgoing, TcpConfig, TcpConnection, TcpEndpoint, TcpFlags, TcpListener, TcpState,
};
use crate::udp::UdpHeader;
use alloc::string::ToString;

const OUR_MAC: MacAddress = MacAddress::new(0x00, 0x00, 0x5e, 0x00, 0x53, 0x01);
const PEER_MAC: MacAddress = MacAddress::new(0x00, 0x00, 0x5e, 0x00, 0x53, 0x02);
const OUR_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
const PEER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 20);
const ROUTER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const FAR_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);
const ALL_NODES_MAC: MacAddress = MacAddress::new(0x33, 0x33, 0, 0, 0, 1);
const SOLICITED_MAC: MacAddress = MacAddress::new(0x33, 0x33, 0xff, 0x00, 0x53, 0x01);
const PORT: u16 = 8080;

const STATIC: Ipv4Config = Ipv4Config {
    addr: OUR_IP,
    prefix_len: 24,
    gateway: Some(ROUTER_IP),
};

fn our_v6() -> Ipv6Addr {
    Ipv6Addr::new(0xfe80, 0, 0, 0, 0x0200, 0x5eff, 0xfe00, 0x5301)
}

fn peer_v6() -> Ipv6Addr {
    Ipv6Addr::new(0xfe80, 0, 0, 0, 0x0200, 0x5eff, 0xfe00, 0x5302)
}

// --- A small machine on the other end of the cable --------------------------

struct Bench {
    interface: Interface<LoopbackDevice>,
    now_ms: u64,
}

impl Bench {
    fn new(source: Ipv4Source) -> Self {
        let device = LoopbackDevice::new(*OUR_MAC.as_bytes());
        Bench {
            interface: Interface::new(device, source, 42).unwrap(),
            now_ms: 0,
        }
    }

    /// Static IPv4 address, duplicate check done, nothing on the wire.
    fn ready() -> Self {
        let mut bench = Bench::new(Ipv4Source::Static(STATIC));
        bench.run_for(3_000);
        assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
        while bench.interface.next_event().is_some() {}
        bench
    }

    fn poll(&mut self) -> Vec<Vec<u8>> {
        self.poll_tcp(&mut NoTcp)
    }

    fn poll_tcp(&mut self, tcp: &mut dyn TcpService) -> Vec<Vec<u8>> {
        self.interface.poll(self.now_ms, tcp);
        let device = self.interface.device_mut();
        core::iter::from_fn(|| device.take_sent()).collect()
    }

    /// Poll every 100 ms; returns what was sent, with the time.
    fn run_for(&mut self, ms: u64) -> Vec<(u64, Vec<u8>)> {
        let end = self.now_ms + ms;
        let mut sent = Vec::new();
        while self.now_ms < end {
            self.now_ms += 100;
            let now = self.now_ms;
            sent.extend(self.poll().into_iter().map(|f| (now, f)));
        }
        sent
    }

    /// Deliver one frame and return the answers.
    fn exchange(&mut self, frame: &[u8]) -> Vec<Vec<u8>> {
        self.interface.device_mut().inject(frame);
        self.poll()
    }

    /// Deliver a frame that must be dropped, without an answer, for `reason`.
    fn expect_drop(&mut self, frame: &[u8], reason: DropReason, what: &str) {
        let before = self.interface.counters().clone();
        assert!(self.exchange(frame).is_empty(), "answered: {what}");
        let after = self.interface.counters();
        assert_eq!(
            after.dropped(reason),
            before.dropped(reason) + 1,
            "{what}: {after:?}"
        );
        assert_eq!(after.dropped_total(), before.dropped_total() + 1, "{what}");
        assert_eq!(after.accepted, before.accepted, "{what}");
    }

    fn event(&mut self) -> Option<NetEvent> {
        self.interface.next_event()
    }
}

fn frame(dst: MacAddress, src: MacAddress, ether_type: u16, payload: &[u8]) -> Vec<u8> {
    EthernetFrame {
        dst_mac: dst,
        src_mac: src,
        ether_type,
        payload: payload.to_vec(),
    }
    .serialize()
}

fn ipv4_packet(src: Ipv4Addr, dst: Ipv4Addr, protocol: u8, payload: &[u8]) -> Vec<u8> {
    let header = Ipv4Header {
        version: 4,
        ihl: 5,
        dscp: 0,
        total_length: (20 + payload.len()) as u16,
        identification: 7,
        flags: 0,
        fragment_offset: 0,
        ttl: 64,
        protocol,
        checksum: 0,
        src_addr: src,
        dst_addr: dst,
    };
    [&header.serialize(), payload].concat()
}

fn ipv4_frame(src: Ipv4Addr, dst: Ipv4Addr, protocol: u8, payload: &[u8]) -> Vec<u8> {
    let packet = ipv4_packet(src, dst, protocol, payload);
    frame(OUR_MAC, PEER_MAC, ETHERTYPE_IPV4, &packet)
}

fn ping_v4(src: Ipv4Addr, dst: Ipv4Addr, data: &[u8]) -> Vec<u8> {
    let request = icmp::create_echo_request(0x1234, 5, data).serialize();
    ipv4_frame(src, dst, PROTOCOL_ICMP, &request)
}

fn arp_request(target: Ipv4Addr) -> Vec<u8> {
    let request = arp::create_request(PEER_MAC, *PEER_IP.as_bytes(), *target.as_bytes());
    frame(
        MacAddress::BROADCAST,
        PEER_MAC,
        ETHERTYPE_ARP,
        &request.serialize(),
    )
}

/// An IPv6 frame with the checksum filled in for the upper-layer message.
fn ipv6_frame(
    mac: MacAddress,
    (src, dst): (Ipv6Addr, Ipv6Addr),
    next_header: u8,
    hop_limit: u8,
    message: &[u8],
) -> Vec<u8> {
    let mut message = message.to_vec();
    let at = match next_header {
        58 => 2,
        17 => 6,
        _ => 16,
    };
    if message.len() >= at + 2 {
        message[at..at + 2].fill(0);
        let sum = ipv6::upper_layer_checksum(&src, &dst, next_header, &message);
        message[at..at + 2].copy_from_slice(&sum.to_be_bytes());
    }
    let header = Ipv6Header {
        version: 6,
        traffic_class: 0,
        flow_label: 0,
        payload_length: message.len() as u16,
        next_header,
        hop_limit,
        src_addr: src,
        dst_addr: dst,
    };
    let packet = [&header.serialize()[..], &message].concat();
    frame(mac, PEER_MAC, ETHERTYPE_IPV6, &packet)
}

fn ping_v6(mac: MacAddress, src: Ipv6Addr, dst: Ipv6Addr, data: &[u8]) -> Vec<u8> {
    let message = [&[128, 0, 0, 0, 0x12, 0x34, 0, 5], data].concat();
    ipv6_frame(mac, (src, dst), 58, 64, &message)
}

fn solicitation(src: Ipv6Addr, target: Ipv6Addr) -> Vec<u8> {
    let message = ndp::create_neighbor_solicitation(&src, &target, &PEER_MAC).unwrap();
    let group = Ipv6Addr::solicited_node_multicast(&target);
    let g = group.as_bytes();
    let mac = MacAddress::new(0x33, 0x33, g[12], g[13], g[14], g[15]);
    ipv6_frame(mac, (src, group), 58, 255, &message)
}

fn advertisement(mac: MacAddress, owner: Ipv6Addr, dst: Ipv6Addr, solicited: bool) -> Vec<u8> {
    let message = ndp::create_neighbor_advertisement(&owner, &dst, &PEER_MAC, solicited).unwrap();
    ipv6_frame(mac, (owner, dst), 58, 255, &message)
}

fn tcp_segment(src_port: u16, dst_port: u16, data: &[u8]) -> Vec<u8> {
    let mut segment = alloc::vec![0u8; 20];
    segment[0..2].copy_from_slice(&src_port.to_be_bytes());
    segment[2..4].copy_from_slice(&dst_port.to_be_bytes());
    segment[12] = 5 << 4;
    segment[13] = 0x02;
    segment.extend_from_slice(data);
    segment
}

fn tcp_v4(src: Ipv4Addr, dst: Ipv4Addr, port: u16, data: &[u8]) -> Vec<u8> {
    let mut segment = tcp_segment(40_000, port, data);
    let sum = ipv4::upper_layer_checksum(src, dst, PROTOCOL_TCP, &segment);
    segment[16..18].copy_from_slice(&sum.to_be_bytes());
    ipv4_frame(src, dst, PROTOCOL_TCP, &segment)
}

fn ether_type(frame: &[u8]) -> u16 {
    u16::from_be_bytes([frame[12], frame[13]])
}

/// Parse a sent ICMPv6 frame, checking the checksum.
fn read_icmpv6(frame: &[u8]) -> (Ipv6Header, Vec<u8>) {
    assert_eq!(ether_type(frame), ETHERTYPE_IPV6);
    let (header, payload) = Ipv6Header::parse(&frame[14..]).unwrap();
    assert_eq!(header.next_header, 58);
    let sum = ipv6::upper_layer_checksum(&header.src_addr, &header.dst_addr, 58, payload);
    assert_eq!(sum, 0);
    (header, payload.to_vec())
}

// --- The device and the loop ------------------------------------------------

#[test]
fn refuses_impossible_addresses() {
    for mac in [[0; 6], [0xff; 6], *ALL_NODES_MAC.as_bytes()] {
        let result = Interface::new(LoopbackDevice::new(mac), Ipv4Source::Dhcp, 0);
        assert!(result.is_err());
    }
    let bad = Ipv4Config {
        gateway: Some(FAR_IP),
        ..STATIC
    };
    let device = LoopbackDevice::new(*OUR_MAC.as_bytes());
    assert!(Interface::new(device, Ipv4Source::Static(bad), 0).is_err());
}

#[test]
fn link_down_sends_nothing_keeps_state_and_resumes() {
    let mut bench = Bench::ready();
    bench.interface.device_mut().set_link(false);
    bench.interface.device_mut().inject(&arp_request(OUR_IP));
    assert!(bench.run_for(10_000).is_empty());
    let status = bench.interface.status();
    assert!(!status.link_up);
    assert_eq!(status.ipv4, Some(STATIC));
    assert_eq!(status.ipv6_state, Ipv6State::Ready);
    assert_eq!(bench.event(), Some(NetEvent::LinkDown));

    bench.interface.device_mut().set_link(true);
    let sent = bench.poll();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        ether_type(&sent[0]),
        ETHERTYPE_ARP,
        "the waiting request is answered"
    );
    assert_eq!(&sent[1][0..6], SOLICITED_MAC.as_bytes(), "duplicate check");
    assert_eq!(bench.event(), Some(NetEvent::LinkUp));
    assert_eq!(bench.exchange(&ping_v4(PEER_IP, OUR_IP, b"x")).len(), 1);
}

#[test]
fn queued_frames_survive_a_lost_link() {
    let mut bench = Bench::ready();
    bench.interface.device_mut().set_room(0);
    assert!(bench.exchange(&arp_request(OUR_IP)).is_empty());
    bench.interface.device_mut().set_link(false);
    assert!(bench.run_for(1_000).is_empty());
    assert_eq!(
        bench.interface.counters().send_errors,
        0,
        "nothing was tried"
    );
    bench.interface.device_mut().set_room(1);
    bench.interface.device_mut().set_link(true);
    assert_eq!(bench.poll().len(), 1);
}

#[test]
fn starting_without_link_is_quiet() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    bench.interface.device_mut().set_link(false);
    assert!(bench.run_for(100_000).is_empty());
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Waiting);
    assert_eq!(bench.event(), None);
    bench.interface.device_mut().set_link(true);
    assert_eq!(bench.poll().len(), 2, "duplicate check and DHCP start");
}

#[test]
fn one_poll_takes_a_bounded_number_of_frames() {
    let mut bench = Bench::ready();
    for _ in 0..RX_BUDGET + 10 {
        bench.interface.device_mut().inject(&arp_request(PEER_IP));
    }
    assert_eq!(bench.interface.poll(bench.now_ms, &mut NoTcp), RX_BUDGET);
    assert_eq!(bench.interface.device().waiting(), 10);
    assert_eq!(bench.interface.poll(bench.now_ms, &mut NoTcp), 10);
}

#[test]
fn full_device_keeps_frames_in_order_and_queue_is_bounded() {
    let mut bench = Bench::ready();
    bench.interface.device_mut().set_room(0);
    for i in 0..60u8 {
        bench.now_ms += 20;
        assert!(bench.exchange(&ping_v4(PEER_IP, OUR_IP, &[i])).is_empty());
    }
    // Echo replies may use half of the queue; a more important one still fits.
    let full = bench.interface.counters().dropped(DropReason::QueueFull);
    assert_eq!(full, 60 - TX_QUEUE_LEN as u64 / 2);
    assert!(bench.exchange(&arp_request(OUR_IP)).is_empty());
    assert_eq!(
        bench.interface.counters().dropped(DropReason::QueueFull),
        full
    );

    bench.interface.device_mut().set_room(100);
    let sent = bench.poll();
    assert_eq!(sent.len(), TX_QUEUE_LEN / 2 + 1);
    for (i, reply) in sent[..TX_QUEUE_LEN / 2].iter().enumerate() {
        assert_eq!(usize::from(reply[14 + 20 + 8]), i);
    }
    assert_eq!(ether_type(&sent[TX_QUEUE_LEN / 2]), ETHERTYPE_ARP);
}

/// A device that loses the first `fail` frames it is given, and says so.
struct LossyDevice {
    inner: LoopbackDevice,
    fail: usize,
}

impl NetworkDevice for LossyDevice {
    fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        if self.fail > 0 {
            self.fail -= 1;
            return Err(NetError::Timeout);
        }
        self.inner.send(frame)
    }
    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        self.inner.receive(buf)
    }
    fn mac_address(&self) -> [u8; 6] {
        self.inner.mac_address()
    }
    fn link_status(&self) -> Option<crate::LinkSpeed> {
        self.inner.link_status()
    }
}

#[test]
fn duplicate_check_counts_only_questions_the_device_took() {
    for (fail, expected) in [(usize::MAX, Ipv6State::Checking), (3, Ipv6State::Ready)] {
        let inner = LoopbackDevice::new(*OUR_MAC.as_bytes());
        let device = LossyDevice { inner, fail };
        let mut interface = Interface::new(device, Ipv4Source::Static(STATIC), 0).unwrap();
        let mut ready_ms = None;
        for now_ms in (0..20_000).step_by(100) {
            interface.poll(now_ms, &mut NoTcp);
            if interface.status().ipv6_state == Ipv6State::Ready {
                ready_ms.get_or_insert(now_ms);
            }
        }
        assert_eq!(interface.status().ipv6_state, expected);
        let counters = interface.counters();
        if expected == Ipv6State::Ready {
            assert_eq!((counters.sent, counters.send_errors), (2, 3));
            // Three lost questions, two asked, a second after each
            assert_eq!(ready_ms, Some(5_000));
        } else {
            assert_eq!(counters.sent, 0);
            assert_eq!(counters.send_errors, 20, "asked once a second");
        }
    }
}

/// A device that lies about lengths and fails without end.
struct LyingDevice(Result<usize, NetError>);

impl NetworkDevice for LyingDevice {
    fn send(&mut self, _: &[u8]) -> Result<(), NetError> {
        Err(NetError::Timeout)
    }
    fn receive(&mut self, _: &mut [u8]) -> Result<usize, NetError> {
        self.0
    }
    fn mac_address(&self) -> [u8; 6] {
        *OUR_MAC.as_bytes()
    }
    fn link_status(&self) -> Option<crate::LinkSpeed> {
        Some(crate::LinkSpeed::Mbps10)
    }
}

#[test]
fn lying_device_cannot_break_or_hold_the_loop() {
    let too_long = crate::MAX_DEVICE_FRAME + 1;
    for answer in [
        Ok(usize::MAX),
        Ok(too_long),
        Err(NetError::ChecksumMismatch),
    ] {
        let mut interface = Interface::new(LyingDevice(answer), Ipv4Source::Dhcp, 0).unwrap();
        assert_eq!(interface.poll(0, &mut NoTcp), RX_BUDGET);
        let counters = interface.counters();
        assert_eq!(counters.dropped(DropReason::DeviceError), RX_BUDGET as u64);
        assert_eq!(counters.send_errors, 2);
        assert_eq!(counters.sent, 0);
    }
}

#[test]
fn a_frame_longer_than_ours_is_dropped_and_not_cut() {
    for length in EthernetFrame::MAX_FRAME_LEN + 1..=crate::MAX_DEVICE_FRAME {
        let mut bench = Bench::ready();
        let mut long = ping_v4(PEER_IP, OUR_IP, b"abc");
        long.resize(length, 0);
        bench.expect_drop(&long, DropReason::BadLength, "too long");
    }
}

#[test]
fn clock_running_backwards_is_harmless() {
    let mut bench = Bench::ready();
    bench.now_ms = 0;
    assert_eq!(bench.exchange(&arp_request(OUR_IP)).len(), 1);
    bench.now_ms = u64::MAX / 2;
    assert_eq!(bench.exchange(&arp_request(OUR_IP)).len(), 1);
}

#[test]
fn old_events_give_way() {
    let mut bench = Bench::ready();
    for i in 0..21 {
        bench.interface.device_mut().set_link(i % 2 == 1);
        bench.poll();
    }
    let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
    assert_eq!(events.len(), 8);
    assert_eq!(events.last(), Some(&NetEvent::LinkDown));
}

// --- ARP and ping over IPv4 -------------------------------------------------

#[test]
fn arp_reply_byte_for_byte() {
    let mut bench = Bench::ready();
    // Written out by hand, so that a shared mistake in parser and builder shows.
    #[rustfmt::skip]
    let request = [
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 0x08, 0x06,
        0, 1, 0x08, 0, 6, 4, 0, 1,
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 192, 0, 2, 20,
        0, 0, 0, 0, 0, 0, 192, 0, 2, 10,
    ];
    #[rustfmt::skip]
    let mut reply = alloc::vec![
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 0x00, 0x00, 0x5e, 0x00, 0x53, 0x01, 0x08, 0x06,
        0, 1, 0x08, 0, 6, 4, 0, 2,
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x01, 192, 0, 2, 10,
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 192, 0, 2, 20,
    ];
    reply.resize(60, 0);
    assert_eq!(bench.exchange(&request), [reply]);
}

#[test]
fn ping_v4_byte_for_byte() {
    let mut bench = Bench::ready();
    #[rustfmt::skip]
    let request = [
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x01, 0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 0x08, 0x00,
        // the header sum is filled in below
        0x45, 0, 0, 30, 0, 0, 0, 0, 64, 1, 0, 0, 192, 0, 2, 20, 192, 0, 2, 10,
        // type 8, id 1234, sequence 1, "hi": 0800+1234+0001+6869 = 829e -> 7d61
        8, 0, 0x7d, 0x61, 0x12, 0x34, 0, 1, b'h', b'i',
    ];
    let mut request = request.to_vec();
    // 4500+001e+4001+c000+0214+c000+020a = 2093d -> 093f -> f6c0
    request[24..26].copy_from_slice(&[0xf6, 0xc0]);
    request.resize(60, 0xee); // padding that must not come back
    let replies = bench.exchange(&request);
    #[rustfmt::skip]
    let mut reply = alloc::vec![
        0x00, 0x00, 0x5e, 0x00, 0x53, 0x02, 0x00, 0x00, 0x5e, 0x00, 0x53, 0x01, 0x08, 0x00,
        // as above with the DF flag: 093f+4000 = 493f -> b6c0
        0x45, 0, 0, 30, 0, 0, 0x40, 0, 64, 1, 0xb6, 0xc0, 192, 0, 2, 10, 192, 0, 2, 20,
        // type 0: 829e-0800 = 7a9e -> 8561
        0, 0, 0x85, 0x61, 0x12, 0x34, 0, 1, b'h', b'i',
    ];
    reply.resize(60, 0);
    assert_eq!(replies, [reply]);
}

#[test]
fn ping_v4_of_every_size() {
    let mut bench = Bench::ready();
    for len in [0, 1, 17, 18, 19, 56, 1471, 1472] {
        bench.now_ms += 100;
        let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let replies = bench.exchange(&ping_v4(PEER_IP, OUR_IP, &data));
        assert_eq!(replies.len(), 1);
        let (header, payload) = Ipv4Header::parse(&replies[0][14..]).unwrap();
        assert_eq!((header.src_addr, header.dst_addr), (OUR_IP, PEER_IP));
        let expected = icmp::create_echo_reply(0x1234, 5, &data).serialize();
        assert_eq!(payload, expected);
    }
}

#[test]
fn ping_from_another_network_goes_back_through_the_router() {
    let mut bench = Bench::ready();
    let replies = bench.exchange(&ping_v4(FAR_IP, OUR_IP, b"x"));
    assert_eq!(&replies[0][0..6], PEER_MAC.as_bytes());
}

#[test]
fn requests_for_another_address_are_not_answered() {
    let mut bench = Bench::ready();
    bench.expect_drop(&arp_request(ROUTER_IP), DropReason::NotForUs, "arp");
    for dst in [
        ROUTER_IP,
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(192, 0, 2, 255),
        Ipv4Addr::new(224, 0, 0, 1),
    ] {
        bench.expect_drop(
            &ping_v4(PEER_IP, dst, b"x"),
            DropReason::NotForUs,
            &dst.to_string(),
        );
    }
    let mut other_mac = ping_v4(PEER_IP, OUR_IP, b"x");
    other_mac[5] ^= 1;
    bench.expect_drop(&other_mac, DropReason::NotForUs, "another station's frame");
    let mut broadcast = ping_v4(PEER_IP, OUR_IP, b"x");
    broadcast[0..6].fill(0xff);
    bench.expect_drop(&broadcast, DropReason::NotForUs, "broadcast frame");
}

#[test]
fn no_answer_to_impossible_senders() {
    let mut bench = Bench::ready();
    for src in [
        OUR_IP,
        Ipv4Addr::ANY,
        Ipv4Addr::LOOPBACK,
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(224, 0, 0, 1),
        Ipv4Addr::new(192, 0, 2, 255),
        Ipv4Addr::new(192, 0, 2, 0),
    ] {
        bench.expect_drop(
            &ping_v4(src, OUR_IP, b"x"),
            DropReason::BadSource,
            &src.to_string(),
        );
    }
    for mac in [OUR_MAC, MacAddress::BROADCAST, ALL_NODES_MAC] {
        let mut ping = ping_v4(PEER_IP, OUR_IP, b"x");
        ping[6..12].copy_from_slice(mac.as_bytes());
        bench.expect_drop(&ping, DropReason::BadSource, "link-layer source");
        let mut request = arp_request(OUR_IP);
        request[22..28].copy_from_slice(mac.as_bytes());
        bench.expect_drop(&request, DropReason::BadSource, "arp sender");
    }
}

#[test]
fn truncated_ipv4_and_arp() {
    let mut bench = Bench::ready();
    let ping = ping_v4(PEER_IP, OUR_IP, b"some data");
    for len in 1..ping.len() {
        bench.expect_drop(&ping[..len], DropReason::BadLength, "ping");
    }
    let request = arp_request(OUR_IP);
    for len in 1..request.len() {
        bench.expect_drop(&request[..len], DropReason::BadLength, "arp");
    }
    // Lengths that agree with each other, but not with the message in them
    let short = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_ICMP, &[8, 0, 0xf7, 0xff, 0, 0, 0]);
    bench.expect_drop(&short, DropReason::BadLength, "seven bytes of ICMP");
    let long = [&ping[..], &[0; 1500]].concat();
    bench.expect_drop(&long[..1515], DropReason::BadLength, "too long a frame");
}

#[test]
fn damaged_ipv4() {
    let mut bench = Bench::ready();
    let ping = ping_v4(PEER_IP, OUR_IP, b"some data");
    // Every single wrong bit after the Ethernet header is noticed.
    for index in 14..ping.len() {
        for bit in 0..8 {
            let mut bad = ping.clone();
            bad[index] ^= 1 << bit;
            assert!(bench.exchange(&bad).is_empty(), "byte {index} bit {bit}");
        }
    }
    for (flags, offset) in [(0b001, 0), (0, 1), (0b001, 100)] {
        let (mut header, payload) = Ipv4Header::parse(&ping[14..]).unwrap();
        header.flags = flags;
        header.fragment_offset = offset;
        let packet = [&header.serialize(), payload].concat();
        let fragment = frame(OUR_MAC, PEER_MAC, ETHERTYPE_IPV4, &packet);
        bench.expect_drop(&fragment, DropReason::Fragment, "fragment");
    }
}

#[test]
fn echo_flood_is_limited_and_leaves_room_for_arp() {
    let mut bench = Bench::ready();
    let ping = ping_v4(PEER_IP, OUR_IP, b"flood");
    let mut replies = 0;
    let mut arp_replies = 0;
    for ms in 0..1000 {
        bench.now_ms += 1;
        for _ in 0..20 {
            bench.interface.device_mut().inject(&ping);
        }
        if ms % 100 == 0 {
            bench.interface.device_mut().inject(&arp_request(OUR_IP));
        }
        for frame in bench.poll() {
            match ether_type(&frame) {
                ETHERTYPE_ARP => arp_replies += 1,
                _ => replies += 1,
            }
        }
    }
    assert_eq!(arp_replies, 10);
    let most = ECHO_PER_SEC + ECHO_BURST;
    assert!((ECHO_PER_SEC..=most).contains(&replies), "{replies}");
    let counters = bench.interface.counters();
    let not_answered =
        counters.dropped(DropReason::RateLimited) + counters.dropped(DropReason::QueueFull);
    assert_eq!(not_answered, 20_000 - u64::from(replies));
}

/// The same frame from another station.
fn sent_from(mut frame: Vec<u8>, station: u16) -> Vec<u8> {
    frame[6..8].copy_from_slice(&[0x02, 0]);
    frame[10..12].copy_from_slice(&station.to_be_bytes());
    frame
}

#[test]
fn arp_flood_is_limited() {
    let mut bench = Bench::ready();
    let mut replies = 0;
    for ms in 0..1000 {
        bench.now_ms += 1;
        // More stations than the table holds
        for i in 0..5 {
            let request = sent_from(arp_request(OUR_IP), (ms * 5 + i) % 100);
            bench.interface.device_mut().inject(&request);
        }
        replies += bench.poll().len() as u32;
    }
    assert!(replies <= NEIGHBOUR_PER_SEC + NEIGHBOUR_BURST, "{replies}");
    assert!(replies >= NEIGHBOUR_PER_SEC);
}

#[test]
fn one_station_cannot_use_up_the_answers_for_others() {
    let floods = [arp_request(OUR_IP), solicitation(peer_v6(), our_v6())];
    for flood in floods {
        let flood = sent_from(flood, 1);
        for per_ms in [1, 20] {
            let mut bench = Bench::ready();
            let mut to_flooder = 0;
            for ms in 0..5_000 {
                bench.now_ms += 1;
                for _ in 0..per_ms {
                    bench.interface.device_mut().inject(&flood);
                }
                let asks = ms % 1_000 == 500;
                if asks {
                    let device = bench.interface.device_mut();
                    device.inject(&sent_from(arp_request(OUR_IP), 2));
                    device.inject(&sent_from(solicitation(peer_v6(), our_v6()), 3));
                }
                let sent = bench.poll().len() as u32;
                assert!(!asks || sent >= 2, "no answer after {ms} ms");
                to_flooder += sent - 2 * u32::from(asks);
            }
            let most = STATION_BURST + 5 * STATION_PER_SEC;
            assert!((most - 10..=most).contains(&to_flooder), "{to_flooder}");
        }
    }
}

/// Invented addresses get no more than the common limit, and only of their
/// own kind: the board can still be found over the other IP version.
#[test]
fn a_flood_from_invented_stations_leaves_the_other_ip_version_alone() {
    let mut bench = Bench::ready();
    for ms in 0..5_000u16 {
        bench.now_ms += 1;
        let flood = sent_from(arp_request(OUR_IP), ms);
        bench.interface.device_mut().inject(&flood);
        if ms % 1_000 == 500 {
            let question = solicitation(peer_v6(), our_v6());
            bench.interface.device_mut().inject(&question);
            let sent = bench.poll();
            assert!(sent.iter().any(|f| ether_type(f) == ETHERTYPE_IPV6));
        }
        bench.poll();
    }
}

#[test]
fn another_station_with_our_ipv4_address_is_counted() {
    let mut bench = Bench::ready();
    let claim = arp::create_request(PEER_MAC, *OUR_IP.as_bytes(), *OUR_IP.as_bytes());
    let claim = frame(
        MacAddress::BROADCAST,
        PEER_MAC,
        ETHERTYPE_ARP,
        &claim.serialize(),
    );
    bench.expect_drop(&claim, DropReason::AddressConflict, "claim");
}

#[test]
fn arp_to_a_multicast_group_is_dropped() {
    let mut bench = Bench::ready();
    let mut request = arp_request(OUR_IP);
    request[0..6].copy_from_slice(ALL_NODES_MAC.as_bytes());
    bench.expect_drop(&request, DropReason::NotForUs, "arp to all nodes");
}

// --- IPv6 -------------------------------------------------------------------

#[test]
fn duplicate_check_then_ready() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    let first = bench.poll();
    assert_eq!(first.len(), 1);
    assert_eq!(&first[0][0..6], SOLICITED_MAC.as_bytes());
    let (header, message) = read_icmpv6(&first[0]);
    assert!(header.src_addr.is_unspecified());
    assert_eq!(
        header.dst_addr,
        Ipv6Addr::solicited_node_multicast(&our_v6())
    );
    assert_eq!(header.hop_limit, 255);
    let question = ndp::parse_neighbor_solicitation(&message).unwrap();
    assert_eq!(question.target, our_v6());
    assert_eq!(question.link_layer, None);

    // Not used before the check is over
    let ping = ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x");
    bench.expect_drop(&ping, DropReason::AddressNotReady, "ping during the check");
    let ask = solicitation(peer_v6(), our_v6());
    bench.expect_drop(&ask, DropReason::AddressNotReady, "question during it");

    assert_eq!(bench.run_for(3_000).len(), 1, "the second question");
    let status = bench.interface.status();
    assert_eq!(status.ipv6_state, Ipv6State::Ready);
    assert_eq!(status.ipv6_addr, our_v6());
    assert_eq!(bench.exchange(&ping).len(), 1);
    let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
    assert!(events.contains(&NetEvent::Ipv6Ready));
}

#[test]
fn address_already_in_use() {
    let all_nodes = Ipv6Addr::ALL_NODES;
    let mut own_mac = advertisement(ALL_NODES_MAC, our_v6(), all_nodes, false);
    own_mac[6..12].copy_from_slice(OUR_MAC.as_bytes());
    for conflict in [
        advertisement(ALL_NODES_MAC, our_v6(), all_nodes, false),
        // somebody else checks the same address at the same time
        solicitation(Ipv6Addr::UNSPECIFIED, our_v6()),
        // somebody has the same MAC address too
        own_mac,
    ] {
        let mut bench = Bench::new(Ipv4Source::Static(STATIC));
        bench.poll();
        while bench.event().is_some() {}
        bench.expect_drop(&conflict, DropReason::AddressConflict, "conflict");
        assert_eq!(bench.event(), Some(NetEvent::Ipv6InUse));
        // Also not after the link was lost
        for up in [true, false, true] {
            bench.interface.device_mut().set_link(up);
            assert!(bench.run_for(10_000).is_empty());
            assert_eq!(bench.interface.status().ipv6_state, Ipv6State::InUse);
        }
        for frame in [
            ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x"),
            ping_v6(ALL_NODES_MAC, peer_v6(), all_nodes, b"x"),
            solicitation(peer_v6(), our_v6()),
        ] {
            bench.expect_drop(&frame, DropReason::AddressNotReady, "not ours");
        }
        // IPv4 is not affected
        assert_eq!(bench.exchange(&ping_v4(PEER_IP, OUR_IP, b"x")).len(), 1);
    }
}

#[test]
fn own_question_coming_back_is_no_conflict() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    let question = bench.poll().remove(0);
    bench.expect_drop(&question, DropReason::BadSource, "reflection");
    bench.run_for(3_000);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
}

#[test]
fn duplicate_check_waits_for_the_question_to_leave() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    bench.interface.device_mut().set_room(0);
    assert!(bench.run_for(10_000).is_empty());
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Checking);
    bench.interface.device_mut().set_room(10);
    assert_eq!(bench.run_for(3_000).len(), 2);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
}

#[test]
fn duplicate_check_starts_again_after_the_link_was_lost() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    bench.poll();
    bench.interface.device_mut().set_link(false);
    assert!(bench.run_for(10_000).is_empty());
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Waiting);
    bench.interface.device_mut().set_link(true);
    assert_eq!(bench.run_for(3_000).len(), 2);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
}

#[test]
fn duplicate_check_waits_a_full_second_after_the_last_question() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    bench.poll();
    bench.interface.device_mut().set_room(0);
    bench.run_for(5_000);
    bench.interface.device_mut().set_room(10);
    assert_eq!(bench.poll().len(), 1, "the last question leaves late");
    bench.run_for(900);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Checking);
    bench.run_for(100);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
}

#[test]
fn objection_behind_many_other_frames_is_heard() {
    // The answer is beyond one receive budget, or the last frame within it.
    for others in [RX_BUDGET, 2 * RX_BUDGET + 5, RX_BUDGET - 1] {
        let mut bench = Bench::new(Ipv4Source::Static(STATIC));
        bench.run_for(1_500);
        for _ in 0..others {
            bench.interface.device_mut().inject(&arp_request(PEER_IP));
        }
        let objection = advertisement(ALL_NODES_MAC, our_v6(), Ipv6Addr::ALL_NODES, false);
        bench.interface.device_mut().inject(&objection);
        bench.now_ms += 10_000;
        for _ in 0..4 {
            bench.poll();
            assert_ne!(bench.interface.status().ipv6_state, Ipv6State::Ready);
        }
        assert_eq!(bench.interface.status().ipv6_state, Ipv6State::InUse);
    }
}

#[test]
fn address_is_checked_again_when_the_link_comes_back() {
    let relinked = || {
        let mut bench = Bench::ready();
        bench.interface.device_mut().set_link(false);
        bench.run_for(1_000);
        assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
        bench.interface.device_mut().set_link(true);
        assert_eq!(bench.poll().len(), 1, "a question");
        while bench.event().is_some() {}
        bench
    };
    let ping = ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x");

    // Nobody objects: in use all the time, and no second event.
    let mut bench = relinked();
    assert_eq!(bench.exchange(&ping).len(), 1);
    // Another station's check is objected to, and is not one to ours.
    let other = solicitation(Ipv6Addr::UNSPECIFIED, our_v6());
    let answer = bench.exchange(&other).remove(0);
    assert_eq!(&answer[0..6], ALL_NODES_MAC.as_bytes());
    bench.expect_drop(&answer, DropReason::BadSource, "our own answer sent back");
    assert_eq!(bench.run_for(5_000).len(), 1, "the second question");
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
    assert_eq!(bench.event(), None);

    // Somebody has it there: given up, also by what waits to be sent.
    let mut bench = relinked();
    bench.interface.device_mut().set_room(0);
    assert!(bench.exchange(&ping).is_empty());
    let objection = advertisement(ALL_NODES_MAC, our_v6(), Ipv6Addr::ALL_NODES, false);
    bench.expect_drop(&objection, DropReason::AddressConflict, "objection");
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::InUse);
    assert_eq!(bench.event(), Some(NetEvent::Ipv6InUse));
    bench.interface.device_mut().set_room(10);
    assert!(bench.run_for(5_000).is_empty());
    bench.expect_drop(&ping, DropReason::AddressNotReady, "ping");
}

#[test]
fn invalid_objections_do_not_stop_the_duplicate_check() {
    let all_nodes = Ipv6Addr::ALL_NODES;
    let claim =
        ndp::create_neighbor_advertisement(&our_v6(), &all_nodes, &PEER_MAC, false).unwrap();
    let mut solicited = claim.clone();
    solicited[4] |= 0x40;
    let question =
        ndp::create_neighbor_solicitation(&Ipv6Addr::UNSPECIFIED, &our_v6(), &PEER_MAC).unwrap();
    let group = Ipv6Addr::solicited_node_multicast(&our_v6());
    let nobody = Ipv6Addr::UNSPECIFIED;
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    bench.poll();
    for (mac, src, dst, hop_limit, message, what) in [
        (ALL_NODES_MAC, peer_v6(), all_nodes, 254, &claim, "routed"),
        (ALL_NODES_MAC, nobody, all_nodes, 255, &claim, "no source"),
        (
            ALL_NODES_MAC,
            peer_v6(),
            all_nodes,
            255,
            &solicited,
            "solicited to a group",
        ),
        (
            SOLICITED_MAC,
            nobody,
            group,
            254,
            &question,
            "routed question",
        ),
        (
            ALL_NODES_MAC,
            nobody,
            all_nodes,
            255,
            &question,
            "question to all nodes",
        ),
        (
            OUR_MAC,
            nobody,
            our_v6(),
            255,
            &question,
            "question to one station",
        ),
    ] {
        let frame = ipv6_frame(mac, (src, dst), 58, hop_limit, message);
        bench.expect_drop(&frame, DropReason::BadHeader, what);
        assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Checking);
    }
    bench.run_for(3_000);
    assert_eq!(bench.interface.status().ipv6_state, Ipv6State::Ready);
}

#[test]
fn ipv6_floods_are_limited() {
    let ping = ping_v6(OUR_MAC, peer_v6(), our_v6(), b"flood");
    let question = solicitation(peer_v6(), our_v6());
    for (frame, per_sec, burst) in [
        (ping, ECHO_PER_SEC, ECHO_BURST),
        (question, NEIGHBOUR_PER_SEC, NEIGHBOUR_BURST),
    ] {
        let mut bench = Bench::ready();
        let mut replies = 0;
        for ms in 0..1000 {
            bench.now_ms += 1;
            for i in 0..5 {
                let frame = sent_from(frame.clone(), (ms * 5 + i) % 100);
                bench.interface.device_mut().inject(&frame);
            }
            replies += bench.poll().len() as u32;
        }
        assert!((per_sec..=per_sec + burst).contains(&replies), "{replies}");
    }
}

#[test]
fn no_answer_to_our_own_mac_address_over_ipv6() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let segment = tcp_segment(1, PORT, b"");
    for (mut frame, what) in [
        (ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x"), "echo"),
        (solicitation(peer_v6(), our_v6()), "question"),
        (
            ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &segment),
            "TCP",
        ),
    ] {
        frame[6..12].copy_from_slice(OUR_MAC.as_bytes());
        bench.expect_drop(&frame, DropReason::BadSource, what);
    }
}

#[test]
fn answers_neighbour_solicitations() {
    let mut bench = Bench::ready();
    let replies = bench.exchange(&solicitation(peer_v6(), our_v6()));
    assert_eq!(replies.len(), 1);
    assert_eq!(&replies[0][0..6], PEER_MAC.as_bytes());
    let (header, message) = read_icmpv6(&replies[0]);
    assert_eq!((header.src_addr, header.dst_addr), (our_v6(), peer_v6()));
    assert_eq!(header.hop_limit, 255);
    let answer = ndp::parse_neighbor_advertisement(&message).unwrap();
    assert_eq!(answer.target, our_v6());
    assert_eq!(answer.link_layer, Some(OUR_MAC));
    assert!(answer.solicited);

    // Somebody checks whether our address is free: tell everyone it is not.
    let replies = bench.exchange(&solicitation(Ipv6Addr::UNSPECIFIED, our_v6()));
    assert_eq!(&replies[0][0..6], ALL_NODES_MAC.as_bytes());
    let (header, message) = read_icmpv6(&replies[0]);
    assert_eq!(header.dst_addr, Ipv6Addr::ALL_NODES);
    assert!(
        !ndp::parse_neighbor_advertisement(&message)
            .unwrap()
            .solicited
    );
}

#[test]
fn bad_neighbour_messages() {
    let mut bench = Bench::ready();
    let group = Ipv6Addr::solicited_node_multicast(&our_v6());
    let good = ndp::create_neighbor_solicitation(&peer_v6(), &our_v6(), &PEER_MAC).unwrap();
    let from_far = ipv6_frame(SOLICITED_MAC, (peer_v6(), group), 58, 254, &good);
    bench.expect_drop(&from_far, DropReason::BadHeader, "crossed a router");
    let with_option = ipv6_frame(
        SOLICITED_MAC,
        (Ipv6Addr::UNSPECIFIED, group),
        58,
        255,
        &good,
    );
    bench.expect_drop(&with_option, DropReason::BadHeader, "option without source");
    let mut bad_option = good.clone();
    bad_option[25] = 0;
    let bad_option = ipv6_frame(SOLICITED_MAC, (peer_v6(), group), 58, 255, &bad_option);
    bench.expect_drop(&bad_option, DropReason::BadHeader, "option of length zero");
    let mut wrong_sum = solicitation(peer_v6(), our_v6());
    *wrong_sum.last_mut().unwrap() ^= 1;
    bench.expect_drop(&wrong_sum, DropReason::BadChecksum, "checksum");

    // The same solicited-node group, but another address
    let neighbour = Ipv6Addr::new(0xfe80, 0, 0, 0, 1, 2, 3, 0x5301);
    let other = solicitation(peer_v6(), neighbour);
    bench.expect_drop(&other, DropReason::NotForUs, "another address");

    let from_us = solicitation(our_v6(), our_v6());
    bench.expect_drop(&from_us, DropReason::BadSource, "from our address");
    let mut group_option = good.clone();
    group_option[26..32].copy_from_slice(ALL_NODES_MAC.as_bytes());
    let group_option = ipv6_frame(SOLICITED_MAC, (peer_v6(), group), 58, 255, &group_option);
    bench.expect_drop(&group_option, DropReason::BadSource, "answer to a group");

    // Answers to a question of ours that cannot be true
    bench.poll_tcp(&mut Sender {
        src: IpAddress::V6(our_v6()),
        dst: IpAddress::V6(peer_v6()),
        len: 20,
        result: None,
    });
    let answer = ndp::create_neighbor_advertisement(&peer_v6(), &our_v6(), &ALL_NODES_MAC, true);
    let answer = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 58, 255, &answer.unwrap());
    bench.expect_drop(&answer, DropReason::BadSource, "a group's address");
    let mut answer = advertisement(OUR_MAC, peer_v6(), our_v6(), true);
    answer[6..12].copy_from_slice(OUR_MAC.as_bytes());
    bench.expect_drop(&answer, DropReason::BadSource, "from our MAC address");
    bench.run_for(4_000);

    let unasked = advertisement(OUR_MAC, peer_v6(), our_v6(), true);
    bench.expect_drop(&unasked, DropReason::Unexpected, "answer nobody asked for");
}

#[test]
fn ping_v6_to_us_and_to_all_nodes() {
    let mut bench = Bench::ready();
    for (mac, dst) in [(OUR_MAC, our_v6()), (ALL_NODES_MAC, Ipv6Addr::ALL_NODES)] {
        for len in [0, 1, 56, 1452] {
            bench.now_ms += 100;
            let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let replies = bench.exchange(&ping_v6(mac, peer_v6(), dst, &data));
            assert_eq!(replies.len(), 1);
            assert_eq!(&replies[0][0..6], PEER_MAC.as_bytes());
            let (header, message) = read_icmpv6(&replies[0]);
            assert_eq!((header.src_addr, header.dst_addr), (our_v6(), peer_v6()));
            assert_eq!(message[0..2], [129, 0]);
            assert_eq!(message[4..8], [0x12, 0x34, 0, 5]);
            assert_eq!(message[8..], data);
        }
    }
    for src in [
        Ipv6Addr::UNSPECIFIED,
        Ipv6Addr::LOOPBACK,
        Ipv6Addr::ALL_NODES,
        our_v6(),
    ] {
        let ping = ping_v6(ALL_NODES_MAC, src, Ipv6Addr::ALL_NODES, b"x");
        bench.expect_drop(&ping, DropReason::BadSource, &src.to_string());
    }
    let ping = ping_v6(OUR_MAC, peer_v6(), peer_v6(), b"x");
    bench.expect_drop(&ping, DropReason::NotForUs, "another address");
}

#[test]
fn truncated_and_damaged_ipv6() {
    let mut bench = Bench::ready();
    for good in [
        ping_v6(OUR_MAC, peer_v6(), our_v6(), b"some data"),
        solicitation(peer_v6(), our_v6()),
    ] {
        for len in 1..good.len() {
            bench.expect_drop(&good[..len], DropReason::BadLength, "truncated");
        }
    }
    let short = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 58, 64, &[128, 0, 0, 0, 0]);
    bench.expect_drop(&short, DropReason::BadLength, "five bytes of ICMPv6");
}

// --- The filter -------------------------------------------------------------

#[test]
fn every_other_kind_of_frame_is_dropped_without_a_reply() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();

    // All EtherTypes but three, and the 802.3 length form among them
    for ether_type in 0..=0xffff {
        if ![ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV6].contains(&ether_type) {
            for dst in [OUR_MAC, MacAddress::BROADCAST, ALL_NODES_MAC] {
                let other = frame(dst, PEER_MAC, ether_type, &[0; 46]);
                bench.expect_drop(&other, DropReason::Filtered, "EtherType");
            }
        }
    }
    // All IP protocols but those with a parser
    for protocol in 0..=255 {
        if ![PROTOCOL_ICMP, PROTOCOL_TCP, PROTOCOL_UDP].contains(&protocol) {
            let other = ipv4_frame(PEER_IP, OUR_IP, protocol, &[0; 40]);
            bench.expect_drop(&other, DropReason::Filtered, "IPv4 protocol");
        }
        // UDP and all extension headers included
        if ![PROTOCOL_TCP, 58].contains(&protocol) {
            let other = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), protocol, 64, &[0; 40]);
            bench.expect_drop(&other, DropReason::Filtered, "IPv6 next header");
        }
    }
    // All ICMP types but the echo request, and that with another code
    for kind in 0..=255u8 {
        for code in [0, 1] {
            if (kind, code) != (8, 0) {
                let mut message = [kind, code, 0, 0, 0, 0, 0, 0];
                let sum = icmp::icmp_checksum(&message);
                message[2..4].copy_from_slice(&sum.to_be_bytes());
                let other = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_ICMP, &message);
                bench.expect_drop(&other, DropReason::Filtered, "ICMP type");
            }
            if (kind, code) != (128, 0) && ![135, 136].contains(&kind) {
                let mut message = [0; 40];
                message[0..2].copy_from_slice(&[kind, code]);
                let other = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 58, 255, &message);
                bench.expect_drop(&other, DropReason::Filtered, "ICMPv6 type");
            }
        }
    }
    // UDP, also the DHCP ports: with a static address no request is open
    for (src_port, dst_port) in [(53, 53), (67, 68), (68, 67), (67, 67), (5353, 5353)] {
        let datagram = UdpHeader::build_datagram(src_port, dst_port, &[0; 300]);
        let other = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_UDP, &datagram);
        bench.expect_drop(&other, DropReason::Filtered, "UDP");
    }
    // TCP to ports nobody listens on
    for port in [0, 1, 22, PORT - 1, PORT + 1, 65535] {
        let other = tcp_v4(PEER_IP, OUR_IP, port, b"");
        bench.expect_drop(&other, DropReason::Filtered, "TCP over IPv4");
        let segment = tcp_segment(40_000, port, b"");
        let other = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &segment);
        bench.expect_drop(&other, DropReason::Filtered, "TCP over IPv6");
    }
}

#[test]
fn listen_ports_are_limited() {
    let mut bench = Bench::ready();
    for port in 0..MAX_LISTEN_PORTS as u16 {
        bench.interface.listen(1000 + port).unwrap();
    }
    assert_eq!(bench.interface.listen(1000), Ok(()), "already listening");
    assert_eq!(bench.interface.listen(2000), Err(NetError::TableFull));
}

/// No input makes the layer panic, answer more than once, or grow. Frames are
/// valid ones with a few bytes changed, so that they get past the first
/// checks; checksums are repaired half of the time for the same reason.
#[test]
fn random_damage_never_panics() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    bench.interface.listen(PORT).unwrap();
    bench.poll();
    let seg = tcp_segment(1, PORT, b"data");
    let dhcp = server_message(0, MSG_TYPE_OFFER, OUR_IP, 100);
    let seeds = [
        arp_request(OUR_IP),
        ping_v4(PEER_IP, OUR_IP, b"data"),
        ping_v6(OUR_MAC, peer_v6(), our_v6(), b"data"),
        solicitation(peer_v6(), our_v6()),
        advertisement(OUR_MAC, peer_v6(), our_v6(), true),
        tcp_v4(PEER_IP, OUR_IP, PORT, b"data"),
        ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &seg),
        dhcp_frame(&dhcp),
    ];
    let mut random = 0x1234_5678_9abc_def1_u64;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random as usize
    };
    let rounds = if cfg!(miri) { 200 } else { 100_000 };
    for _ in 0..rounds {
        let mut bytes = seeds[next() % seeds.len()].clone();
        for _ in 0..next() % 4 {
            let index = 12 + next() % (bytes.len() - 12);
            bytes[index] = next() as u8;
        }
        if next() % 4 == 0 {
            bytes.truncate(1 + next() % bytes.len());
        }
        if next() % 2 == 0 && bytes.len() >= 34 && ether_type(&bytes) == ETHERTYPE_IPV4 {
            bytes[24..26].fill(0);
            let sum = ipv4::checksum(&bytes[14..34]);
            bytes[24..26].copy_from_slice(&sum.to_be_bytes());
        }
        bench.now_ms += (next() % 50) as u64;
        bench.interface.device_mut().inject(&bytes);
        let mut echo = EchoTcp::default();
        assert!(bench.poll_tcp(&mut echo).len() <= 3);
    }
    let counters = bench.interface.counters();
    assert_eq!(counters.accepted + counters.dropped_total(), rounds as u64);
    assert!(counters.accepted > 0);
}

// --- The hand-off to TCP ----------------------------------------------------

/// Sends every segment back with the ports swapped, and keeps a copy.
#[derive(Default)]
struct EchoTcp {
    seen: Vec<(IpAddress, IpAddress, Vec<u8>)>,
    results: Vec<Result<(), SendError>>,
}

impl TcpService for EchoTcp {
    fn segment(&mut self, _: u64, segment: &TcpSegment<'_>, out: &mut dyn SegmentSink) {
        let mut reply = segment.bytes.to_vec();
        reply[0..2].copy_from_slice(&segment.bytes[2..4]);
        reply[2..4].copy_from_slice(&segment.bytes[0..2]);
        self.results
            .push(out.send(segment.dst, segment.src, &reply));
        self.seen
            .push((segment.src, segment.dst, segment.bytes.to_vec()));
    }
    fn poll(&mut self, _: u64, _: &mut dyn SegmentSink) {}
}

/// Tries to send one segment per poll.
struct Sender {
    src: IpAddress,
    dst: IpAddress,
    len: usize,
    result: Option<Result<(), SendError>>,
}

impl Sender {
    fn v4(src: Ipv4Addr, dst: Ipv4Addr) -> Self {
        Sender {
            src: IpAddress::V4(src),
            dst: IpAddress::V4(dst),
            len: 20,
            result: None,
        }
    }
}

impl TcpService for Sender {
    fn segment(&mut self, _: u64, _: &TcpSegment<'_>, _: &mut dyn SegmentSink) {}
    fn poll(&mut self, _: u64, out: &mut dyn SegmentSink) {
        let segment = alloc::vec![0xffu8; self.len];
        self.result = Some(out.send(self.src, self.dst, &segment));
    }
}

#[test]
fn tcp_segments_in_and_out() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut tcp = EchoTcp::default();

    let request = tcp_v4(PEER_IP, OUR_IP, PORT, b"abc");
    bench.interface.device_mut().inject(&request);
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(tcp.results, [Ok(())]);
    assert_eq!(tcp.seen[0].0, IpAddress::V4(PEER_IP));
    assert_eq!(tcp.seen[0].1, IpAddress::V4(OUR_IP));
    assert_eq!(tcp.seen[0].2, request[34..], "no padding, whole header");
    let (header, payload) = Ipv4Header::parse(&sent[0][14..]).unwrap();
    assert_eq!((header.src_addr, header.dst_addr), (OUR_IP, PEER_IP));
    assert_eq!(&payload[20..], b"abc");
    assert_eq!(
        ipv4::upper_layer_checksum(OUR_IP, PEER_IP, PROTOCOL_TCP, payload),
        0
    );

    let segment = tcp_segment(40_000, PORT, b"defg");
    let request = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &segment);
    bench.interface.device_mut().inject(&request);
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(tcp.results, [Ok(()), Ok(())]);
    let (header, payload) = Ipv6Header::parse(&sent[0][14..]).unwrap();
    assert_eq!((header.src_addr, header.dst_addr), (our_v6(), peer_v6()));
    assert_eq!(&payload[20..], b"defg");
    assert_eq!(
        ipv6::upper_layer_checksum(&our_v6(), &peer_v6(), 6, payload),
        0
    );
}

#[test]
fn bad_tcp_segments_do_not_reach_the_service() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut wrong_sum = tcp_v4(PEER_IP, OUR_IP, PORT, b"abc");
    *wrong_sum.last_mut().unwrap() ^= 1;
    bench.expect_drop(&wrong_sum, DropReason::BadChecksum, "IPv4 checksum");
    let short = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_TCP, &[0; 19]);
    bench.expect_drop(&short, DropReason::BadLength, "19 bytes of TCP");

    let segment = tcp_segment(1, PORT, b"");
    let to_group = ipv6_frame(
        ALL_NODES_MAC,
        (peer_v6(), Ipv6Addr::ALL_NODES),
        6,
        64,
        &segment,
    );
    bench.expect_drop(&to_group, DropReason::NotForUs, "TCP to a group");
    let mut wrong_sum = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &segment);
    *wrong_sum.last_mut().unwrap() ^= 1;
    bench.expect_drop(&wrong_sum, DropReason::BadChecksum, "IPv6 checksum");
    let from_us = ipv6_frame(OUR_MAC, (our_v6(), our_v6()), 6, 64, &segment);
    bench.expect_drop(&from_us, DropReason::BadSource, "our own address");
    let global = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
    let from_far = ipv6_frame(OUR_MAC, (global, our_v6()), 6, 64, &segment);
    bench.expect_drop(&from_far, DropReason::BadSource, "cannot be answered");
}

#[test]
fn unknown_neighbour_is_asked_for_first() {
    let mut bench = Bench::ready();
    let mut sender = Sender::v4(OUR_IP, PEER_IP);
    let sent = bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Err(SendError::Resolving)));
    let question = ArpPacket::parse(&sent[0][14..]).unwrap();
    assert_eq!(question.operation, ArpOperation::Request);
    assert_eq!(question.target_ip, *PEER_IP.as_bytes());
    assert!(
        bench.poll_tcp(&mut sender).is_empty(),
        "asked once a second"
    );
    bench.now_ms += 1_000;
    assert_eq!(bench.poll_tcp(&mut sender).len(), 1, "asked again");

    let answer = |ip: Ipv4Addr| {
        let reply = arp::create_reply(PEER_MAC, *ip.as_bytes(), OUR_MAC, *OUR_IP.as_bytes());
        frame(OUR_MAC, PEER_MAC, ETHERTYPE_ARP, &reply.serialize())
    };
    bench.expect_drop(&answer(ROUTER_IP), DropReason::Unexpected, "not asked");
    bench.interface.device_mut().inject(&answer(PEER_IP));
    let sent = bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Ok(())));
    assert_eq!(&sent[0][0..6], PEER_MAC.as_bytes());

    // The answer is not believed for ever.
    bench.now_ms += NEIGHBOUR_TTL_MS;
    bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Err(SendError::Resolving)));
}

fn arp_answer() -> Vec<u8> {
    let reply = arp::create_reply(PEER_MAC, *PEER_IP.as_bytes(), OUR_MAC, *OUR_IP.as_bytes());
    frame(OUR_MAC, PEER_MAC, ETHERTYPE_ARP, &reply.serialize())
}

#[test]
fn answers_are_found_when_polls_are_far_apart() {
    let v6 = Sender {
        src: IpAddress::V6(our_v6()),
        dst: IpAddress::V6(peer_v6()),
        len: 20,
        result: None,
    };
    for (mut sender, answer) in [
        (Sender::v4(OUR_IP, PEER_IP), arp_answer()),
        (v6, advertisement(OUR_MAC, peer_v6(), our_v6(), true)),
    ] {
        for others in [0, RX_BUDGET + 5] {
            let mut bench = Bench::ready();
            assert_eq!(bench.poll_tcp(&mut sender).len(), 1, "asks");
            // Other traffic first, so much that it takes more than one poll
            for _ in 0..others {
                bench.interface.device_mut().inject(&arp_request(ROUTER_IP));
            }
            bench.interface.device_mut().inject(&answer);
            for _ in 0..=others / RX_BUDGET {
                bench.now_ms += 60_000;
                bench.poll_tcp(&mut sender);
            }
            assert_eq!(sender.result, Some(Ok(())));
        }
    }
}

#[test]
fn question_stays_open_while_received_frames_wait() {
    let mut bench = Bench::ready();
    let mut sender = Sender::v4(OUR_IP, PEER_IP);
    bench.poll_tcp(&mut sender);
    for _ in 0..RX_BUDGET {
        bench.interface.device_mut().inject(&arp_request(ROUTER_IP));
    }
    bench.interface.device_mut().inject(&arp_answer());
    bench.now_ms += 60_000;
    bench.poll(); // does not reach the answer, and nobody asks again
    bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Ok(())));
}

#[test]
fn late_answers_are_not_believed() {
    let mut bench = Bench::ready();
    bench.poll_tcp(&mut Sender::v4(OUR_IP, PEER_IP));
    bench.run_for(RESOLVE_VALID_MS + 100);
    bench.expect_drop(&arp_answer(), DropReason::Unexpected, "late");
}

#[test]
fn unknown_ipv6_neighbour_is_asked_for_first() {
    let mut bench = Bench::ready();
    let mut sender = Sender {
        src: IpAddress::V6(our_v6()),
        dst: IpAddress::V6(peer_v6()),
        len: MAX_SEGMENT_V6,
        result: None,
    };
    let sent = bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Err(SendError::Resolving)));
    let (header, message) = read_icmpv6(&sent[0]);
    assert_eq!(header.src_addr, our_v6());
    let question = ndp::parse_neighbor_solicitation(&message).unwrap();
    assert_eq!(question.target, peer_v6());
    assert_eq!(question.link_layer, Some(OUR_MAC));

    let answer = advertisement(OUR_MAC, peer_v6(), our_v6(), true);
    bench.interface.device_mut().inject(&answer);
    let sent = bench.poll_tcp(&mut sender);
    assert_eq!(sender.result, Some(Ok(())));
    assert_eq!(sent[0].len(), EthernetFrame::MAX_FRAME_LEN);
}

#[test]
fn packets_do_not_replace_a_known_neighbour() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    bench.exchange(&arp_request(OUR_IP));
    let mut forged = tcp_v4(PEER_IP, OUR_IP, PORT, b"");
    forged[11] = 0x66;
    bench.interface.device_mut().inject(&forged);
    let sent = bench.poll_tcp(&mut Sender::v4(OUR_IP, PEER_IP));
    assert_eq!(&sent[0][0..6], PEER_MAC.as_bytes());

    bench.exchange(&solicitation(peer_v6(), our_v6()));
    let segment = tcp_segment(1, PORT, b"");
    let mut forged = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &segment);
    forged[11] = 0x66;
    bench.interface.device_mut().inject(&forged);
    let accepted = bench.interface.counters().accepted;
    let sent = bench.poll_tcp(&mut Sender {
        src: IpAddress::V6(our_v6()),
        dst: IpAddress::V6(peer_v6()),
        len: 20,
        result: None,
    });
    assert_eq!(bench.interface.counters().accepted, accepted + 1);
    assert_eq!(&sent[0][0..6], PEER_MAC.as_bytes());
}

#[test]
fn reasons_for_not_sending() {
    let mut bench = Bench::ready();
    let try_send = |bench: &mut Bench, mut sender: Sender| {
        bench.poll_tcp(&mut sender);
        sender.result.unwrap().unwrap_err()
    };
    let to_peer = || Sender::v4(OUR_IP, PEER_IP);
    let wrong_src = Sender::v4(ROUTER_IP, PEER_IP);
    assert_eq!(try_send(&mut bench, wrong_src), SendError::NotOurAddress);
    for dst in [
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(192, 0, 2, 255),
        Ipv4Addr::LOOPBACK,
        OUR_IP,
    ] {
        let sender = Sender::v4(OUR_IP, dst);
        assert_eq!(try_send(&mut bench, sender), SendError::NoRoute);
    }
    for len in [0, 19, MAX_SEGMENT_V4 + 1] {
        let sender = Sender { len, ..to_peer() };
        assert_eq!(try_send(&mut bench, sender), SendError::BadLength);
    }
    bench.interface.device_mut().set_link(false);
    assert_eq!(try_send(&mut bench, to_peer()), SendError::LinkDown);
    bench.interface.device_mut().set_link(true);
    bench.run_for(3_000);

    // Far addresses go to the router: it is the one asked for.
    let sent = bench.poll_tcp(&mut Sender::v4(OUR_IP, FAR_IP));
    let question = ArpPacket::parse(&sent[0][14..]).unwrap();
    assert_eq!(question.target_ip, *ROUTER_IP.as_bytes());

    // Full queue
    bench.exchange(&arp_request(OUR_IP));
    bench.interface.device_mut().set_room(0);
    let mut sender = to_peer();
    for _ in 0..TX_QUEUE_LEN {
        bench.poll_tcp(&mut sender);
    }
    assert_eq!(sender.result, Some(Err(SendError::QueueFull)));
}

// --- A server behind the hand-off --------------------------------------------

fn sequence_source() -> crate::tcp::SequenceSource {
    crate::tcp::testutil::sequence_source(1)
}

fn http() -> PortService<HttpServer> {
    PortService::new(HttpServer::new(HttpConfig::default(), sequence_source()).unwrap())
}

/// A connection request without options, checksum filled in.
fn syn_v4(src: Ipv4Addr, src_port: u16) -> Vec<u8> {
    let mut segment = tcp_segment(src_port, PORT, b"");
    segment[13] = TcpFlags::SYN;
    segment[16..18].fill(0);
    let sum = ipv4::upper_layer_checksum(src, OUR_IP, PROTOCOL_TCP, &segment);
    segment[16..18].copy_from_slice(&sum.to_be_bytes());
    segment
}

/// The flags of a TCP segment in an IPv4 frame, if it is one.
fn tcp_flags(frame: &[u8]) -> Option<u8> {
    (ether_type(frame) == ETHERTYPE_IPV4 && frame[23] == PROTOCOL_TCP).then(|| frame[47])
}

const SYN_ACK: Option<u8> = Some(TcpFlags::SYN | TcpFlags::ACK);

#[test]
fn a_port_service_takes_only_segments_for_our_addresses() {
    let mut bench = Bench::ready();
    let mut tcp = http();
    let syn = syn_v4(PEER_IP, 40_000);
    let mut deliver = |bench: &mut Bench, dst: IpAddress| {
        // The checksum covers the sum of both addresses, so an exchanged pair
        // passes TCP's own check: only the address check can refuse it.
        let src = match dst {
            IpAddress::V4(OUR_IP) => PEER_IP,
            _ => OUR_IP,
        };
        let segment = TcpSegment {
            src: IpAddress::V4(src),
            dst,
            bytes: &syn,
        };
        let stack = &mut bench.interface.stack;
        tcp.segment(bench.now_ms, &segment, &mut StackSink { stack });
        (tcp.misdirected(), tcp.server().counters().dropped)
    };
    assert_eq!(deliver(&mut bench, IpAddress::V4(PEER_IP)), (1, 0));
    assert_eq!(deliver(&mut bench, IpAddress::V6(peer_v6())), (2, 0));
    assert_eq!(deliver(&mut bench, IpAddress::V4(OUR_IP)), (2, 0));
    bench.exchange(&arp_request(OUR_IP));
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(sent.len(), 1, "one answer, to the one that was for us");
    assert_eq!(tcp_flags(&sent[0]), SYN_ACK);
}

#[test]
fn our_ipv6_address_is_ours_only_after_its_check() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    bench.poll();
    let is_ours = |bench: &mut Bench, address| {
        let stack = &mut bench.interface.stack;
        StackSink { stack }.is_ours(address)
    };
    assert!(is_ours(&mut bench, IpAddress::V4(OUR_IP)));
    assert!(!is_ours(&mut bench, IpAddress::V6(our_v6())));
    bench.run_for(3_000);
    assert!(is_ours(&mut bench, IpAddress::V6(our_v6())));
    assert!(!is_ours(&mut bench, IpAddress::V6(peer_v6())));
    assert!(!is_ours(&mut bench, IpAddress::V4(ROUTER_IP)));
}

#[test]
fn a_listener_works_behind_the_hand_off_too() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let listener = TcpListener::new(PORT, 2, TcpConfig::default(), sequence_source()).unwrap();
    let mut tcp = PortService::new(listener);
    let syn = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_TCP, &syn_v4(PEER_IP, 40_000));
    bench.interface.device_mut().inject(&syn);
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(tcp_flags(&sent[0]), SYN_ACK);
    assert!(tcp.server_mut().accept().is_none(), "not open yet");
}

/// The address goes while a connection is open, as when a lease ends. Nothing
/// can be sent from it any more, so the slot is given back at once.
#[test]
fn connections_of_a_lost_address_are_given_up() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut tcp = http();
    for port in 40_000..40_003 {
        let syn = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_TCP, &syn_v4(PEER_IP, port));
        bench.interface.device_mut().inject(&syn);
    }
    assert_eq!(bench.poll_tcp(&mut tcp).len(), 3);
    let syn = tcp_segment(40_000, PORT, b"");
    let syn = ipv6_frame(OUR_MAC, (peer_v6(), our_v6()), 6, 64, &syn);
    bench.interface.device_mut().inject(&syn);
    assert_eq!(bench.poll_tcp(&mut tcp).len(), 1);

    bench.interface.stack.v4.config = None;
    bench.now_ms += 500; // the answers are due again
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(tcp.server().counters().given_up, 3);
    assert_eq!(sent.len(), 1, "the other address still works");
    assert_eq!(ether_type(&sent[0]), ETHERTYPE_IPV6);
    bench.now_ms += 60_000;
    assert!(bench.poll_tcp(&mut tcp).is_empty());
    assert_eq!(tcp.server().counters().timed_out, 1, "the other one");
}

#[test]
fn time_limits_hold_while_the_link_is_down() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut tcp = http();
    let syn = ipv4_frame(PEER_IP, OUR_IP, PROTOCOL_TCP, &syn_v4(PEER_IP, 40_000));
    bench.interface.device_mut().inject(&syn);
    assert_eq!(bench.poll_tcp(&mut tcp).len(), 1);
    bench.interface.device_mut().set_link(false);
    for _ in 0..60 {
        bench.now_ms += 100;
        assert!(bench.poll_tcp(&mut tcp).is_empty());
    }
    assert_eq!(tcp.server().counters().timed_out, 1);
}

/// The router's link-layer address is not learned from a packet that came
/// through it. So it is asked for, and TCP repeats the answer that was lost.
#[test]
fn a_client_behind_the_router_is_answered() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut tcp = http();
    let syn = ipv4_frame(FAR_IP, OUR_IP, PROTOCOL_TCP, &syn_v4(FAR_IP, 40_000));
    bench.interface.device_mut().inject(&syn);
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(sent.len(), 1);
    let question = ArpPacket::parse(&sent[0][14..]).unwrap();
    assert_eq!(question.target_ip, *ROUTER_IP.as_bytes());
    let answer = arp::create_reply(PEER_MAC, *ROUTER_IP.as_bytes(), OUR_MAC, *OUR_IP.as_bytes());
    let answer = frame(OUR_MAC, PEER_MAC, ETHERTYPE_ARP, &answer.serialize());
    bench.interface.device_mut().inject(&answer);
    assert!(bench.poll_tcp(&mut tcp).is_empty());
    bench.now_ms += 500;
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(tcp_flags(&sent[0]), SYN_ACK);
    assert_eq!(&sent[0][0..6], PEER_MAC.as_bytes());
}

/// A connection to a far address could not be answered without a router. It
/// must not take a slot, not even until the next poll.
#[test]
fn a_far_client_takes_no_slot_when_there_is_no_router() {
    let mut bench = Bench::new(Ipv4Source::Static(Ipv4Config {
        gateway: None,
        ..STATIC
    }));
    bench.run_for(3_000);
    bench.interface.listen(PORT).unwrap();
    let config = HttpConfig {
        connections: 1,
        ..HttpConfig::default()
    };
    let mut tcp = PortService::new(HttpServer::new(config, sequence_source()).unwrap());
    for (src, port) in [(FAR_IP, 40_000), (PEER_IP, 40_001)] {
        let syn = ipv4_frame(src, OUR_IP, PROTOCOL_TCP, &syn_v4(src, port));
        bench.interface.device_mut().inject(&syn);
    }
    let sent = bench.poll_tcp(&mut tcp);
    assert_eq!(sent.len(), 1);
    assert_eq!(tcp_flags(&sent[0]), SYN_ACK);
    let counters = tcp.server().counters();
    assert_eq!((counters.no_slot, counters.given_up), (0, 0));
    let dropped = bench.interface.counters().dropped(DropReason::BadSource);
    assert_eq!(dropped, 1);
}

/// A client on the cable, with the real TCP.
struct Client {
    connection: TcpConnection,
    ip: IpAddress,
    got: Vec<u8>,
}

impl Client {
    fn new(bench: &Bench, ip: IpAddress) -> Self {
        let server = match ip {
            IpAddress::V4(_) => IpAddress::V4(OUR_IP),
            IpAddress::V6(_) => IpAddress::V6(our_v6()),
        };
        let end = |address, port| TcpEndpoint { address, port };
        let (local, remote) = (end(ip, 40_000), end(server, PORT));
        let mut connection = TcpConnection::new(TcpConfig::default()).unwrap();
        connection
            .connect(bench.now_ms, &sequence_source(), local, remote)
            .unwrap();
        Client {
            connection,
            ip,
            got: Vec::new(),
        }
    }

    /// Put everything the client has to send on the cable.
    fn send(&mut self, bench: &mut Bench) {
        let mut out = [0; 1480];
        while let Some(sent) = self
            .connection
            .poll_transmit(bench.now_ms, &mut out)
            .unwrap()
        {
            let segment = &out[..sent.len];
            let frame = match self.ip {
                IpAddress::V4(ip) => ipv4_frame(ip, OUR_IP, PROTOCOL_TCP, segment),
                IpAddress::V6(ip) => ipv6_frame(OUR_MAC, (ip, our_v6()), 6, 64, segment),
            };
            bench.interface.device_mut().inject(&frame);
        }
    }

    /// Poll the server once; take what it sent. Returns the number of frames.
    fn poll_server(&mut self, bench: &mut Bench, tcp: &mut dyn TcpService) -> usize {
        let sent = bench.poll_tcp(tcp);
        for frame in &sent {
            let segment = match ether_type(frame) {
                ETHERTYPE_IPV4 => Ipv4Header::parse(&frame[14..]).unwrap().1,
                ETHERTYPE_IPV6 => Ipv6Header::parse(&frame[14..]).unwrap().1,
                other => panic!("{other:#06x} was sent"),
            };
            self.connection.on_segment(bench.now_ms, segment).unwrap();
        }
        let mut piece = [0; 512];
        while let Ok(count @ 1..) = self.connection.receive(&mut piece) {
            self.got.extend_from_slice(&piece[..count]);
        }
        sent.len()
    }

    /// Several exchanges without delay, a millisecond each.
    fn talk(&mut self, bench: &mut Bench, tcp: &mut dyn TcpService) {
        for _ in 0..10 {
            self.send(bench);
            bench.now_ms += 1;
            self.poll_server(bench, tcp);
        }
    }
}

const HEALTH: &[u8] = b"GET /health HTTP/1.1\r\nHost: board\r\n\r\n";

/// Nobody polls for a while. What the client sent in time stands in the
/// device behind more frames than one poll takes.
#[test]
fn a_request_behind_many_other_frames_is_in_time() {
    for others in [0, RX_BUDGET - 1, RX_BUDGET, 4 * RX_BUDGET - 1] {
        for gap_ms in [10_500, 70_000] {
            let mut bench = Bench::ready();
            bench.interface.listen(PORT).unwrap();
            let mut tcp = http();
            let mut client = Client::new(&bench, IpAddress::V4(PEER_IP));
            client.talk(&mut bench, &mut tcp);
            assert_eq!(client.connection.state(), TcpState::Established);

            for _ in 0..others {
                bench.interface.device_mut().inject(&arp_request(PEER_IP));
            }
            client.connection.send(HEALTH).unwrap();
            client.send(&mut bench);
            bench.now_ms += gap_ms;
            for _ in 0..6 {
                client.poll_server(&mut bench, &mut tcp);
            }
            assert!(
                client.got.starts_with(b"HTTP/1.1 200 "),
                "{others} frames, {gap_ms} ms"
            );
            assert_eq!(tcp.server().counters().timed_out, 0);
        }
    }
}

/// The same for the end of the handshake: neither is the answer repeated nor
/// the connection given up.
#[test]
fn an_acknowledgement_behind_many_other_frames_is_in_time() {
    for gap_ms in [600, 5_500] {
        let mut bench = Bench::ready();
        bench.interface.listen(PORT).unwrap();
        let mut tcp = http();
        let mut client = Client::new(&bench, IpAddress::V4(PEER_IP));
        client.send(&mut bench);
        assert_eq!(client.poll_server(&mut bench, &mut tcp), 1);
        for _ in 0..2 * RX_BUDGET {
            bench.interface.device_mut().inject(&arp_request(PEER_IP));
        }
        client.send(&mut bench);
        bench.now_ms += gap_ms;
        for _ in 0..4 {
            assert_eq!(client.poll_server(&mut bench, &mut tcp), 0, "{gap_ms} ms");
        }
        let counters = tcp.server().counters();
        assert_eq!((counters.accepted, counters.timed_out), (1, 0));
    }
}

/// A flood that fills every poll delays the time limits only for a few polls.
#[test]
fn a_lasting_flood_does_not_stop_the_time_limits() {
    let mut bench = Bench::ready();
    bench.interface.listen(PORT).unwrap();
    let mut tcp = http();
    let mut client = Client::new(&bench, IpAddress::V4(PEER_IP));
    client.talk(&mut bench, &mut tcp);
    bench.now_ms += 10_500;
    for poll in 1.. {
        for _ in 0..RX_BUDGET {
            bench.interface.device_mut().inject(&arp_request(PEER_IP));
        }
        client.poll_server(&mut bench, &mut tcp);
        if client.connection.state() == TcpState::Closed {
            assert_eq!(poll, MAX_POLLS_BEHIND + 1);
            break;
        }
        assert!(poll <= MAX_POLLS_BEHIND, "never cut off");
    }
}

/// A peer on a link with larger frames may offer more than ours carries.
#[test]
fn the_largest_segments_fit_over_both_ip_versions() {
    for ip in [IpAddress::V4(PEER_IP), IpAddress::V6(peer_v6())] {
        let mut bench = Bench::ready();
        bench.interface.listen(PORT).unwrap();
        let config = TcpConfig {
            mtu: crate::tcp::MAX_MTU,
            ..TcpConfig::default()
        };
        let listener = TcpListener::new(PORT, 1, config, sequence_source()).unwrap();
        let mut tcp = PortService::new(listener);
        // By hand, since our own TCP offers no more than fits.
        let mut syn = tcp_segment(40_000, PORT, &[2, 4, 0x22, 0xec]);
        (syn[7], syn[12]) = (1, 6 << 4);
        syn[14..16].fill(0xff);
        let mut ack = tcp_segment(40_000, PORT, b"");
        (ack[7], ack[13]) = (2, TcpFlags::ACK);
        ack[14..16].fill(0xff);
        let deliver = |bench: &mut Bench, tcp: &mut PortService<_>, mut segment: Vec<u8>| {
            let frame = match ip {
                IpAddress::V4(ip) => {
                    segment[16..18].fill(0);
                    let sum = ipv4::upper_layer_checksum(ip, OUR_IP, PROTOCOL_TCP, &segment);
                    segment[16..18].copy_from_slice(&sum.to_be_bytes());
                    ipv4_frame(ip, OUR_IP, PROTOCOL_TCP, &segment)
                }
                IpAddress::V6(ip) => ipv6_frame(OUR_MAC, (ip, our_v6()), 6, 64, &segment),
            };
            bench.interface.device_mut().inject(&frame);
            bench.poll_tcp(tcp)
        };
        let answer = deliver(&mut bench, &mut tcp, syn).remove(0);
        let start = if matches!(ip, IpAddress::V4(_)) {
            34
        } else {
            54
        };
        let number = u32::from_be_bytes(answer[start + 4..start + 8].try_into().unwrap());
        ack[8..12].copy_from_slice(&(number + 1).to_be_bytes());
        deliver(&mut bench, &mut tcp, ack);
        let id = tcp.server_mut().accept().unwrap();
        let connection = tcp.server_mut().connection(id).unwrap();
        assert_eq!(connection.send(&[7; 8_000]), Ok(8_000));
        let sent = bench.poll_tcp(&mut tcp);
        assert_eq!(sent[0].len(), EthernetFrame::MAX_FRAME_LEN);
        let data: usize = sent.iter().map(|f| f.len() - start - 20).sum();
        assert_eq!(data, 8_000);
        assert_eq!(tcp.server().counters().given_up, 0);
    }
}

/// Work per poll is bounded even if every segment finds the way closed.
#[test]
fn a_server_that_always_has_something_to_send_cannot_hold_the_poll() {
    struct Chatterbox(usize, Outgoing);
    impl PortServer for Chatterbox {
        fn on_segment(
            &mut self,
            _: u64,
            _: IpAddress,
            _: IpAddress,
            _: &[u8],
        ) -> Result<(), NetError> {
            Ok(())
        }
        fn hold_timers(&mut self, _: bool) {}
        fn run(&mut self, _: u64) {}
        fn poll_transmit(&mut self, _: u64, _: &mut [u8]) -> Result<Option<Outgoing>, NetError> {
            self.0 += 1;
            Ok(Some(self.1))
        }
        fn give_up(&mut self, _: IpAddress, _: IpAddress) {}
    }
    let mut bench = Bench::ready();
    for (source, destination) in [(OUR_IP, PEER_IP), (ROUTER_IP, PEER_IP)] {
        let outgoing = Outgoing {
            source: IpAddress::V4(source),
            destination: IpAddress::V4(destination),
            len: 20,
        };
        let mut tcp = PortService::new(Chatterbox(0, outgoing));
        bench.poll_tcp(&mut tcp);
        assert_eq!(tcp.server().0, TX_QUEUE_LEN);
    }
}

// --- DHCP -------------------------------------------------------------------

const SERVER_IP: Ipv4Addr = ROUTER_IP;

fn server_message(xid: u32, kind: u8, address: Ipv4Addr, lease_secs: u32) -> DhcpMessage {
    let mut message = DhcpMessage {
        op: BOOT_REPLY,
        xid,
        yiaddr: *address.as_bytes(),
        ..DhcpMessage::default()
    };
    message.chaddr[..6].copy_from_slice(OUR_MAC.as_bytes());
    message.add_option(OPT_MSG_TYPE, &[kind]).unwrap();
    message
        .add_option(OPT_SERVER_ID, SERVER_IP.as_bytes())
        .unwrap();
    if kind != MSG_TYPE_NAK {
        message
            .add_option(OPT_SUBNET_MASK, &[255, 255, 255, 0])
            .unwrap();
        message
            .add_option(OPT_ROUTER, ROUTER_IP.as_bytes())
            .unwrap();
        message
            .add_option(OPT_LEASE_TIME, &lease_secs.to_be_bytes())
            .unwrap();
    }
    message.add_end_option().unwrap();
    message
}

fn dhcp_frame(message: &DhcpMessage) -> Vec<u8> {
    let mut data = [0; 600];
    let len = message.serialize(&mut data).unwrap();
    let mut datagram = UdpHeader::build_datagram(SERVER_PORT, CLIENT_PORT, &data[..len]);
    let dst = Ipv4Addr::BROADCAST;
    let sum = ipv4::upper_layer_checksum(SERVER_IP, dst, PROTOCOL_UDP, &datagram);
    datagram[6..8].copy_from_slice(&sum.to_be_bytes());
    let packet = ipv4_packet(SERVER_IP, dst, PROTOCOL_UDP, &datagram);
    frame(MacAddress::BROADCAST, PEER_MAC, ETHERTYPE_IPV4, &packet)
}

/// A DHCP message the board sent, with how it was addressed.
struct Request {
    at_ms: u64,
    message: DhcpMessage,
    mac: MacAddress,
    src: Ipv4Addr,
    dst: Ipv4Addr,
}

impl Request {
    fn kind(&self) -> u8 {
        self.message.get_message_type().unwrap()
    }

    fn read(at_ms: u64, frame: &[u8]) -> Option<Self> {
        if ether_type(frame) != ETHERTYPE_IPV4 {
            return None;
        }
        let (ip, datagram) = Ipv4Header::parse(&frame[14..]).unwrap();
        assert_eq!(ip.protocol, PROTOCOL_UDP);
        assert_eq!(
            ipv4::upper_layer_checksum(ip.src_addr, ip.dst_addr, PROTOCOL_UDP, datagram),
            0
        );
        let (udp, payload) = UdpHeader::parse(datagram).unwrap();
        assert_eq!((udp.src_port, udp.dst_port), (68, 67));
        assert!(payload.len() >= 300);
        Some(Request {
            at_ms,
            message: DhcpMessage::parse(payload).unwrap(),
            mac: MacAddress::from_bytes(&frame[0..6]).unwrap(),
            src: ip.src_addr,
            dst: ip.dst_addr,
        })
    }
}

/// How the simulated server behaves.
#[derive(Clone, Copy, PartialEq)]
enum Server {
    Answers {
        lease_secs: u32,
    },
    Silent,
    /// Offers an address, then refuses the request for it.
    Refuses,
    /// Offers an address, then says nothing more.
    OffersOnly,
}

impl Bench {
    /// Run with a server on the wire, which also answers ARP. Returns the DHCP
    /// messages the board sent.
    fn run_with_server(&mut self, server: Server, ms: u64) -> Vec<Request> {
        let end = self.now_ms + ms;
        let mut requests = Vec::new();
        while self.now_ms < end {
            self.now_ms += 100;
            for sent in self.poll() {
                if ether_type(&sent) == ETHERTYPE_ARP {
                    let question = ArpPacket::parse(&sent[14..]).unwrap();
                    if server != Server::Silent
                        && question.operation == ArpOperation::Request
                        && question.target_ip == *SERVER_IP.as_bytes()
                    {
                        let reply = arp::create_reply(
                            PEER_MAC,
                            question.target_ip,
                            OUR_MAC,
                            question.sender_ip,
                        );
                        let reply = frame(OUR_MAC, PEER_MAC, ETHERTYPE_ARP, &reply.serialize());
                        self.interface.device_mut().inject(&reply);
                    }
                }
                let Some(request) = Request::read(self.now_ms, &sent) else {
                    continue;
                };
                let xid = request.message.xid;
                let answer = match (server, request.kind()) {
                    (Server::Answers { lease_secs }, MSG_TYPE_DISCOVER) => {
                        Some((MSG_TYPE_OFFER, lease_secs))
                    }
                    (Server::Answers { lease_secs }, MSG_TYPE_REQUEST) => {
                        Some((MSG_TYPE_ACK, lease_secs))
                    }
                    (Server::Refuses | Server::OffersOnly, MSG_TYPE_DISCOVER) => {
                        Some((MSG_TYPE_OFFER, 100))
                    }
                    (Server::Refuses, MSG_TYPE_REQUEST) => Some((MSG_TYPE_NAK, 0)),
                    _ => None,
                };
                if let Some((kind, secs)) = answer {
                    let answer = server_message(xid, kind, OUR_IP, secs);
                    self.interface.device_mut().inject(&dhcp_frame(&answer));
                }
                requests.push(request);
            }
        }
        requests
    }

    fn bound(lease_secs: u32) -> Self {
        let mut bench = Bench::new(Ipv4Source::Dhcp);
        bench.run_with_server(Server::Answers { lease_secs }, 3_000);
        assert_eq!(bench.interface.status().ipv4, Some(STATIC));
        while bench.event().is_some() {}
        bench
    }
}

#[test]
fn dhcp_server_answers() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    bench.expect_drop_before_lease();
    let requests = bench.run_with_server(Server::Answers { lease_secs: 1000 }, 3_000);
    let kinds: Vec<_> = requests.iter().map(Request::kind).collect();
    assert_eq!(kinds, [MSG_TYPE_REQUEST]);
    for request in &requests {
        assert!(request.mac.is_broadcast());
        assert_eq!(
            (request.src, request.dst),
            (Ipv4Addr::ANY, Ipv4Addr::BROADCAST)
        );
        assert_eq!(request.message.chaddr[..6], *OUR_MAC.as_bytes());
    }
    assert_eq!(
        requests[0].message.get_option_ipv4(OPT_REQUESTED_IP),
        Some(*OUR_IP.as_bytes())
    );
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
    let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
    assert!(events.contains(&NetEvent::Ipv4Ready));
    assert_eq!(bench.exchange(&ping_v4(PEER_IP, OUR_IP, b"x")).len(), 1);
}

impl Bench {
    /// Without an address nothing but the DHCP exchange is answered. Leaves
    /// the exchange after the offer.
    fn expect_drop_before_lease(&mut self) {
        let first = self.poll();
        let discover = first.iter().find_map(|f| Request::read(0, f)).unwrap();
        assert_eq!(discover.kind(), MSG_TYPE_DISCOVER);
        self.expect_drop(&arp_request(OUR_IP), DropReason::AddressNotReady, "arp");
        let ping = ping_v4(PEER_IP, OUR_IP, b"x");
        self.expect_drop(&ping, DropReason::Filtered, "ping");

        let xid = discover.message.xid;
        let other_exchange = server_message(xid ^ 1, MSG_TYPE_OFFER, OUR_IP, 100);
        let frame = dhcp_frame(&other_exchange);
        self.expect_drop(&frame, DropReason::Unexpected, "another exchange");
        let mut other_client = server_message(xid, MSG_TYPE_OFFER, OUR_IP, 100);
        other_client.chaddr[5] ^= 1;
        let frame = dhcp_frame(&other_client);
        self.expect_drop(&frame, DropReason::NotForUs, "another client");
        let mut damaged = dhcp_frame(&server_message(xid, MSG_TYPE_OFFER, OUR_IP, 100));
        damaged[100] ^= 1;
        self.expect_drop(&damaged, DropReason::BadChecksum, "damaged");
        let no_cookie = dhcp_frame(&server_message(xid, MSG_TYPE_OFFER, OUR_IP, 100));
        let truncated = UdpHeader::build_datagram(67, 68, &no_cookie[42..142]);
        let truncated = ipv4_frame(SERVER_IP, OUR_IP, PROTOCOL_UDP, &truncated);
        self.expect_drop(&truncated, DropReason::BadHeader, "no DHCP message");

        let offer = dhcp_frame(&server_message(xid, MSG_TYPE_OFFER, OUR_IP, 1000));
        self.interface.device_mut().inject(&offer);
    }
}

#[test]
fn dhcp_server_silent() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    let requests = bench.run_with_server(Server::Silent, 600_000);
    assert!(requests.iter().all(|r| r.kind() == MSG_TYPE_DISCOVER));
    let pauses: Vec<u64> = requests
        .windows(2)
        .map(|pair| pair[1].at_ms - pair[0].at_ms)
        .collect();
    for (index, pause) in pauses.iter().enumerate() {
        let base = 4_000 << index.min(4);
        // Up to a second of jitter, and the 100 ms between polls
        assert!((base..=base + 1_100).contains(pause), "{pauses:?}");
    }
    assert!(pauses.len() >= 10, "never gives up: {pauses:?}");
    assert_eq!(bench.interface.status().ipv4, None);
    let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
    let silent = events.iter().filter(|e| **e == NetEvent::DhcpSilent);
    assert_eq!(silent.count(), 1, "said once: {events:?}");

    // IPv6 works meanwhile, and a server that appears later is used.
    let ping = ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x");
    assert_eq!(bench.exchange(&ping).len(), 1);
    bench.run_with_server(Server::Answers { lease_secs: 1000 }, 70_000);
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
}

#[test]
fn dhcp_server_refuses() {
    for server in [Server::Refuses, Server::OffersOnly] {
        let mut bench = Bench::new(Ipv4Source::Dhcp);
        let requests = bench.run_with_server(server, 600_000);
        assert_eq!(bench.interface.status().ipv4, None);
        let discovers: Vec<u64> = requests
            .iter()
            .filter(|r| r.kind() == MSG_TYPE_DISCOVER)
            .map(|r| r.at_ms)
            .collect();
        let pauses: Vec<u64> = discovers.windows(2).map(|p| p[1] - p[0]).collect();
        assert!(pauses.len() >= 4, "{pauses:?}");
        assert!(pauses.len() <= 20, "does not hurry: {pauses:?}");
        assert!(pauses[0] >= 4_000 && pauses[1] >= 8_000 && pauses[2] >= 16_000);
        let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
        assert_eq!(
            events.contains(&NetEvent::DhcpRefused),
            server == Server::Refuses
        );
        // At worst: four unanswered requests, then the longest pause
        bench.run_with_server(Server::Answers { lease_secs: 1000 }, 130_000);
        assert_eq!(bench.interface.status().ipv4, Some(STATIC));
    }
}

#[test]
fn dhcp_renews_in_time() {
    let mut bench = Bench::bound(1000);
    let started = bench.now_ms;
    let requests = bench.run_with_server(Server::Answers { lease_secs: 1000 }, 5_000_000);
    // About every 500 s, straight to the server, from our own address
    assert!((9..=11).contains(&requests.len()), "{}", requests.len());
    assert!(requests[0].at_ms - started >= 495_000);
    for request in &requests {
        assert_eq!(request.kind(), MSG_TYPE_REQUEST);
        assert_eq!(request.mac, PEER_MAC);
        assert_eq!((request.src, request.dst), (OUR_IP, SERVER_IP));
        assert_eq!(request.message.ciaddr, *OUR_IP.as_bytes());
    }
    assert_eq!(bench.event(), None, "the address never went away");
}

#[test]
fn dhcp_lease_ends_without_renewal() {
    let mut bench = Bench::bound(1000);
    let bound_at = bench.now_ms;
    // Silent, except that it still answers ARP: run in two halves
    let until_loss = |bench: &mut Bench, server| {
        let mut requests = Vec::new();
        while bench.interface.status().ipv4.is_some() {
            assert!(bench.now_ms < bound_at + 1_001_000, "used after its end");
            requests.extend(bench.run_with_server(server, 100));
        }
        requests
    };
    let requests = until_loss(&mut bench, Server::Silent);
    // Roughly; dhcp_lease_counts_from_the_request has the exact end.
    assert!(bench.now_ms <= bound_at + 1_000_000);
    assert!(bench.now_ms >= bound_at + 990_000, "{}", bench.now_ms);
    let broadcasts = requests.iter().filter(|r| r.mac.is_broadcast());
    assert!(broadcasts.count() >= 1, "asks every server at the end");
    assert!(requests.len() <= 10, "{}", requests.len());
    assert_eq!(bench.event(), Some(NetEvent::Ipv4Lost));
    bench.expect_drop(&arp_request(OUR_IP), DropReason::AddressNotReady, "arp");

    // It looks for a server again.
    let requests = bench.run_with_server(Server::Answers { lease_secs: 1000 }, 5_000);
    assert_eq!(requests[0].kind(), MSG_TYPE_DISCOVER);
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
}

/// The DHCP message among the frames sent.
fn dhcp_sent(at_ms: u64, sent: &[Vec<u8>]) -> Request {
    sent.iter().find_map(|f| Request::read(at_ms, f)).unwrap()
}

#[test]
fn dhcp_lease_counts_from_the_request() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    let xid = dhcp_sent(0, &bench.poll()).message.xid;
    bench.now_ms = 1_000;
    let offer = server_message(xid, MSG_TYPE_OFFER, OUR_IP, 100);
    let request = dhcp_sent(1_000, &bench.exchange(&dhcp_frame(&offer)));
    assert_eq!(request.kind(), MSG_TYPE_REQUEST);
    // The server's answer takes three seconds.
    bench.now_ms = 4_000;
    let ack = server_message(xid, MSG_TYPE_ACK, OUR_IP, 100);
    bench.exchange(&dhcp_frame(&ack));
    bench.now_ms = 100_999;
    bench.poll();
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
    bench.now_ms = 101_000;
    bench.poll();
    assert_eq!(bench.interface.status().ipv4, None);
}

#[test]
fn nothing_is_answered_from_an_address_whose_lease_has_ended() {
    let mut bench = Bench::bound(1000);
    // Queued while the lease ran, but the device had no room
    bench.interface.device_mut().set_room(0);
    assert!(bench.exchange(&ping_v4(PEER_IP, OUR_IP, b"x")).is_empty());
    assert!(bench.exchange(&arp_request(OUR_IP)).is_empty());
    // Received long ago, looked at after the end
    let device = bench.interface.device_mut();
    device.inject(&ping_v4(PEER_IP, OUR_IP, b"x"));
    device.inject(&arp_request(OUR_IP));
    device.set_room(100);
    bench.now_ms += 2_000_000;
    let sent = bench.poll();
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(bench.interface.status().ipv4, None);
    assert_eq!(bench.event(), Some(NetEvent::Ipv4Lost));
    assert_eq!(bench.event(), None, "said once");
    // The queue is in order afterwards.
    let ping = ping_v6(OUR_MAC, peer_v6(), our_v6(), b"x");
    assert_eq!(bench.exchange(&ping).len(), 1);
}

#[test]
fn waiting_renewal_is_used_after_a_long_gap() {
    for (lease_secs, usable) in [(1000, true), (100, false)] {
        let mut bench = Bench::bound(1000);
        // The first message finds the server's link-layer address.
        let requests = loop {
            let requests = bench.run_with_server(Server::OffersOnly, 100);
            if !requests.is_empty() {
                break requests;
            }
        };
        let xid = requests[0].message.xid;
        let ack = server_message(xid, MSG_TYPE_ACK, OUR_IP, lease_secs);
        let device = bench.interface.device_mut();
        device.inject(&dhcp_frame(&ack));
        device.inject(&ping_v4(PEER_IP, OUR_IP, b"x"));
        // The old lease is over by then; the short new one is as well.
        bench.now_ms += 700_000;
        let sent = bench.poll();
        let is_ping = |f: &&Vec<u8>| ether_type(f) == ETHERTYPE_IPV4 && f[23] == PROTOCOL_ICMP;
        assert_eq!(sent.iter().filter(is_ping).count(), usize::from(usable));
        let expected = usable.then_some(STATIC);
        assert_eq!(bench.interface.status().ipv4, expected);
    }
}

#[test]
fn dhcp_lease_ends_while_the_link_is_down() {
    let mut bench = Bench::bound(1000);
    bench.interface.device_mut().set_link(false);
    bench.now_ms += 900_000;
    assert!(bench.poll().is_empty());
    assert!(bench.interface.status().ipv4.is_some());
    bench.now_ms += 100_000;
    assert!(bench.poll().is_empty());
    assert!(bench.interface.status().ipv4.is_none());
}

#[test]
fn dhcp_renewal_refused_takes_the_address_away() {
    let mut bench = Bench::bound(1000);
    bench.run_with_server(Server::Refuses, 510_000);
    assert_eq!(bench.interface.status().ipv4, None);
    let events: Vec<_> = core::iter::from_fn(|| bench.event()).collect();
    assert_eq!(events[..2], [NetEvent::DhcpRefused, NetEvent::Ipv4Lost]);
}

#[test]
fn dhcp_replies_are_let_in_only_while_a_request_is_open() {
    let mut bench = Bench::bound(1000);
    for kind in [MSG_TYPE_OFFER, MSG_TYPE_ACK, MSG_TYPE_NAK] {
        let message = server_message(0, kind, FAR_IP, 100);
        bench.expect_drop(&dhcp_frame(&message), DropReason::Filtered, "no request");
    }
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
}

#[test]
fn dhcp_leases_of_no_length_do_not_keep_us_busy() {
    let mut bench = Bench::new(Ipv4Source::Dhcp);
    let requests = bench.run_with_server(Server::Answers { lease_secs: 1 }, 60_000);
    assert!(requests.len() <= 130, "{}", requests.len());
}

#[test]
fn static_address_sends_no_dhcp() {
    let mut bench = Bench::new(Ipv4Source::Static(STATIC));
    let requests = bench.run_with_server(Server::Answers { lease_secs: 9 }, 100_000);
    assert!(requests.is_empty());
    assert_eq!(bench.interface.status().ipv4, Some(STATIC));
}

#[test]
fn transaction_ids_follow_the_seed() {
    let first_xid = |seed| {
        let device = LoopbackDevice::new(*OUR_MAC.as_bytes());
        let mut interface = Interface::new(device, Ipv4Source::Dhcp, seed).unwrap();
        interface.poll(0, &mut NoTcp);
        let device = interface.device_mut();
        core::iter::from_fn(|| device.take_sent())
            .find_map(|f| Request::read(0, &f))
            .unwrap()
            .message
            .xid
    };
    assert_ne!(first_xid(1), first_xid(2));
}

// --- Addresses in the log ---------------------------------------------------

#[test]
fn addresses_are_shortened_unless_asked_for() {
    let status = Bench::ready().interface.status();
    let config = status.ipv4.unwrap();
    assert_eq!(ShownAddr::ipv4(&config, false).to_string(), "192.0.2.x/24");
    assert_eq!(ShownAddr::ipv4(&config, true).to_string(), "192.0.2.10/24");
    let narrow = Ipv4Config {
        prefix_len: 32,
        ..config
    };
    assert_eq!(ShownAddr::ipv4(&narrow, false).to_string(), "192.0.2.x/32");
    let wide = Ipv4Config {
        prefix_len: 20,
        ..config
    };
    assert_eq!(ShownAddr::ipv4(&wide, false).to_string(), "192.0.x.x/20");
    assert_eq!(ShownAddr::ipv6(&status, false).to_string(), "fe80::x");
    assert_eq!(
        ShownAddr::ipv6(&status, true).to_string(),
        "fe80:0:0:0:200:5eff:fe00:5301"
    );
}
