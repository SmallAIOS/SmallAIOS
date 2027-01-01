#![no_main]
//! The interface layer's whole input function: frames in, frames out (task
//! 4.7 of the OpenSpec change `orin-ethernet-rtl8168-v1`).
//!
//! The input is a list of frames, pauses and link changes. Frames start as
//! correct ones of every kind the layer knows; the fuzzer then changes bytes,
//! cuts or lengthens them, and the checksums are put right again unless it
//! says otherwise. A second, plain reading of each frame says what it may
//! cause. Every frame the layer sends, and every TCP segment it passes on,
//! must be covered by that.

mod common;

use common::{checksum, is_intact, pseudo_header, Input};
use libfuzzer_sys::fuzz_target;
use smallaios_net::ipv4::Ipv4Addr;
use smallaios_net::ipv6::Ipv6Addr;
use smallaios_net::netif::{
    Interface, IpAddress, Ipv4Config, Ipv4Source, Ipv6State, LoopbackDevice, SegmentSink, Status,
    TcpSegment, TcpService, TX_QUEUE_LEN,
};

const MAC: [u8; 6] = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x01];
const PEER_MAC: [u8; 6] = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x02];
const BROADCAST: [u8; 6] = [0xff; 6];
const IP: [u8; 4] = [192, 0, 2, 10];
const PEER_IP: [u8; 4] = [192, 0, 2, 20];
const ROUTER_IP: [u8; 4] = [192, 0, 2, 1];
const FAR_IP: [u8; 4] = [198, 51, 100, 7];
const PEER_IP6: [u8; 16] = [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
const ALL_NODES: [u8; 16] = [0xff, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
const PORT: u16 = 8080;

const ARP: u16 = 0x0806;
const IPV4: u16 = 0x0800;
const IPV6: u16 = 0x86dd;
const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMPV6: u8 = 58;

/// Keeps the slowest input far below the fuzzer's time limit.
const MOST_STEPS: usize = 300;

fuzz_target!(|data: &[u8]| {
    let mut input = Input::new(data);
    let mut bench = Bench::new(&mut input);
    for _ in 0..MOST_STEPS {
        if input.is_empty() {
            return;
        }
        bench.step(&mut input);
    }
});

struct Bench {
    interface: Interface<LoopbackDevice>,
    service: Service,
    now: u64,
    link_up: bool,
    dhcp: bool,
    /// Transaction ID of the last DHCP message the layer sent.
    transaction: [u8; 4],
    allowed: Vec<Answer>,
    injected: u64,
    echoes: u64,
    /// Answers to ARP requests and to neighbour solicitations.
    discoveries: [u64; 2],
}

/// What a received frame may cause.
#[derive(Debug, PartialEq)]
enum Answer {
    /// Exactly this frame.
    Frame(Vec<u8>),
    /// A neighbour advertisement to this address.
    Advertisement([u8; 16]),
}

impl Bench {
    fn new(input: &mut Input) -> Self {
        let setup = input.byte();
        let dhcp = setup & 1 != 0;
        let source = if dhcp {
            Ipv4Source::Dhcp
        } else {
            Ipv4Source::Static(Ipv4Config {
                addr: v4(IP),
                prefix_len: 24,
                gateway: (setup & 2 != 0).then_some(v4(ROUTER_IP)),
            })
        };
        let device = LoopbackDevice::new(MAC);
        let mut interface = Interface::new(device, source, u64::from(setup)).unwrap();
        interface.listen(PORT).unwrap();
        let mut bench = Self {
            interface,
            service: Service::default(),
            now: 0,
            link_up: true,
            dhcp,
            transaction: [0; 4],
            allowed: Vec::new(),
            injected: 0,
            echoes: 0,
            discoveries: [0; 2],
        };
        bench.poll();
        if setup & 4 == 0 {
            // Let the duplicate check pass.
            for _ in 0..3 {
                bench.now += 1_000;
                bench.poll();
            }
        }
        bench
    }

    fn step(&mut self, input: &mut Input) {
        match input.byte() % 16 {
            0 => self.now += u64::from(input.word()),
            1 => self.now += u64::from(input.word()) * 1_000,
            2 => {
                self.link_up = !input.byte().is_multiple_of(4);
                self.interface.device_mut().set_link(self.link_up);
            }
            3 => {
                let room = usize::from(input.byte() % 64);
                self.interface.device_mut().set_room(room);
            }
            4 | 5 => self.service.plan(input, &self.interface.status()),
            _ => {
                let frame = self.craft(input);
                // While the address may change, one frame per poll: what a
                // frame may cause depends on the address at its time.
                let copies = if self.dhcp {
                    1
                } else {
                    1 + input.byte() / 8 % 32
                };
                if self.link_up && !frame.is_empty() {
                    for _ in 0..copies {
                        self.inject(&frame);
                    }
                }
            }
        }
        self.poll();
    }

    fn inject(&mut self, frame: &[u8]) {
        let status = self.interface.status();
        if let Some(reading) = Reading::new(frame, &status) {
            self.allowed.extend(reading.answer());
            self.service.expected.extend(reading.segment());
        }
        self.interface.device_mut().inject(frame);
        self.injected += 1;
    }

    fn poll(&mut self) {
        self.interface.poll(self.now, &mut self.service);
        assert_eq!(self.interface.device().waiting(), 0);
        // Every frame was either used or dropped for one counted reason.
        let counters = self.interface.counters();
        let counted = counters.accepted + counters.dropped_total();
        assert_eq!(counted, self.injected);
        while self.interface.next_event().is_some() {}

        let status = self.interface.status();
        if let Some(config) = status.ipv4 {
            assert!(config.is_usable(), "{config:?}");
        }
        for count in 0.. {
            let Some(frame) = self.interface.device_mut().take_sent() else {
                break;
            };
            assert!(count < TX_QUEUE_LEN, "more frames than one queue");
            self.check_sent(&frame, &status);
        }
        let seconds = self.now / 1_000 + 1;
        assert!(self.echoes <= 32 + 200 * seconds, "too many echo replies");
        assert!(
            self.discoveries.iter().all(|n| *n <= 32 + 100 * seconds),
            "too many answers to neighbours"
        );
    }

    fn check_sent(&mut self, frame: &[u8], status: &Status) {
        assert!((60..=1514).contains(&frame.len()));
        assert_eq!(frame[6..12], MAC);
        let to_group = frame[0] & 1 != 0;
        let packet = &frame[14..];
        match ethertype(frame) {
            ARP => {
                let ours = status.ipv4.expect("ARP without an address").addr;
                assert_eq!(packet[..6], [0, 1, 8, 0, 6, 4]);
                assert_eq!(packet[8..14], MAC);
                assert_eq!(packet[14..18], *ours.as_bytes());
                if packet[7] == 2 {
                    self.discoveries[0] += 1;
                    self.was_allowed(Answer::Frame(frame.to_vec()));
                } else {
                    assert_eq!(packet[7], 1);
                    assert_eq!(frame[..6], BROADCAST);
                    assert_ne!(packet[24..28], *ours.as_bytes());
                }
            }
            IPV4 => {
                let ip = Ip::v4(packet).expect("a damaged IPv4 packet was sent");
                let ours = status.ipv4.map_or([0; 4], |c| *c.addr.as_bytes());
                // A DHCP request may have been waiting since before we had an
                // address.
                assert!(ip.source == ours || ip.protocol == UDP && ip.source == [0; 4]);
                match ip.protocol {
                    ICMP => {
                        assert!(!to_group);
                        self.echoes += 1;
                        self.was_allowed(Answer::Frame(frame.to_vec()));
                    }
                    UDP => self.check_dhcp(&ip),
                    TCP => self.service.check_sent(&ip, to_group),
                    other => panic!("protocol {other} was sent"),
                }
            }
            IPV6 => {
                let ip = Ip::v6(packet).expect("a damaged IPv6 packet was sent");
                let ours = *status.ipv6_addr.as_bytes();
                let ready = status.ipv6_state == Ipv6State::Ready;
                assert!(ip.is_intact());
                match (ip.protocol, ip.body[0]) {
                    (ICMPV6, 129) => {
                        assert!(ready && !to_group);
                        self.echoes += 1;
                        self.was_allowed(Answer::Frame(frame.to_vec()));
                    }
                    (ICMPV6, 135) => {
                        // For a neighbour, or the check of our own address.
                        let for_ours = ip.body[8..24] == ours;
                        let source = if for_ours { [0; 16] } else { ours };
                        assert!(ready || for_ours);
                        assert_eq!(ip.source, source);
                        assert!(to_group && ip.hops == 255);
                    }
                    (ICMPV6, 136) => {
                        assert!(ready && ip.hops == 255);
                        assert_eq!(ip.source, ours);
                        assert_eq!(ip.body[8..24], ours);
                        assert_eq!(ip.body[24..32], [&[2, 1], &MAC[..]].concat());
                        // To all nodes if the asker had no address.
                        let to_all = ip.destination == ALL_NODES;
                        assert_eq!(ip.body[4] & 0x40 == 0, to_all);
                        assert_eq!(to_group, to_all);
                        self.discoveries[1] += 1;
                        let to = ip.destination.try_into().unwrap();
                        self.was_allowed(Answer::Advertisement(to));
                    }
                    (TCP, _) => {
                        assert!(ready);
                        assert_eq!(ip.source, ours);
                        self.service.check_sent(&ip, to_group);
                    }
                    other => panic!("{other:?} was sent"),
                }
            }
            other => panic!("EtherType {other:#06x} was sent"),
        }
    }

    fn was_allowed(&mut self, answer: Answer) {
        let place = self.allowed.iter().position(|a| *a == answer);
        let place = place.unwrap_or_else(|| panic!("nobody asked for {answer:02x?}"));
        self.allowed.swap_remove(place);
    }

    fn check_dhcp(&mut self, ip: &Ip) {
        assert!(self.dhcp);
        assert!(ip.is_intact());
        assert_eq!(ip.body[..4], [0, 68, 0, 67]);
        assert_eq!(ip.body[8], 1, "a request");
        assert_eq!(ip.body[36..42], MAC);
        self.transaction = ip.body[12..16].try_into().unwrap();
    }

    /// Make a frame: a correct one, then changed as the fuzzer likes.
    fn craft(&self, input: &mut Input) -> Vec<u8> {
        let status = self.interface.status();
        let ip = status.ipv4.map_or(IP, |c| *c.addr.as_bytes());
        let ip6 = *status.ipv6_addr.as_bytes();
        let kind = input.byte() % 12;
        let text = |input: &mut Input| {
            let length = usize::from(input.byte());
            input.bytes(length).to_vec()
        };
        let mut frame = match kind {
            0 => arp(BROADCAST, 1, PEER_IP, ip),
            1 => arp(MAC, 2, PEER_IP, ip),
            2 => {
                let body = [&[8, 0, 0, 0][..], &text(input)].concat();
                ethernet(MAC, IPV4, &ipv4(PEER_IP, ip, ICMP, &body))
            }
            3 => ethernet(MAC, IPV4, &ipv4(PEER_IP, ip, TCP, &segment(&text(input)))),
            4 => self.dhcp_answer(input),
            5 => {
                let body = neighbour(135, 0, ip6, Some((1, PEER_MAC)));
                let packet = ipv6(PEER_IP6, solicited(ip6), ICMPV6, 255, &body);
                ethernet(group_mac(solicited(ip6)), IPV6, &packet)
            }
            6 => {
                let body = neighbour(135, 0, ip6, None);
                let packet = ipv6([0; 16], solicited(ip6), ICMPV6, 255, &body);
                ethernet(group_mac(solicited(ip6)), IPV6, &packet)
            }
            7 => {
                let body = neighbour(136, 0x60, PEER_IP6, Some((2, PEER_MAC)));
                ethernet(MAC, IPV6, &ipv6(PEER_IP6, ip6, ICMPV6, 255, &body))
            }
            8 => {
                let body = neighbour(136, 0x20, ip6, Some((2, PEER_MAC)));
                let packet = ipv6(ip6, ALL_NODES, ICMPV6, 255, &body);
                ethernet(group_mac(ALL_NODES), IPV6, &packet)
            }
            9 => {
                let body = [&[128, 0, 0, 0][..], &text(input)].concat();
                let (mac, to) = match input.byte() % 2 {
                    0 => (MAC, ip6),
                    _ => (group_mac(ALL_NODES), ALL_NODES),
                };
                ethernet(mac, IPV6, &ipv6(PEER_IP6, to, ICMPV6, 64, &body))
            }
            10 => {
                let packet = ipv6(PEER_IP6, ip6, TCP, 64, &segment(&text(input)));
                ethernet(MAC, IPV6, &packet)
            }
            _ => text(input),
        };

        let changes = input.byte();
        for _ in 0..changes % 8 {
            let place = usize::from(input.word()) % frame.len().max(1);
            let value = input.byte();
            if let Some(byte) = frame.get_mut(place) {
                *byte = value;
            }
        }
        if changes & 0x10 != 0 {
            frame.truncate(usize::from(input.word()) % (frame.len() + 1));
        }
        if changes & 0x20 != 0 {
            let more = usize::from(input.word()) % 1_700;
            frame.resize(frame.len() + more, changes);
        }
        if changes & 0x40 == 0 {
            put_checksums_right(&mut frame);
        }
        frame
    }

    fn dhcp_answer(&self, input: &mut Input) -> Vec<u8> {
        let choice = input.byte();
        let address = match input.byte() {
            0 => IP,
            1 => PEER_IP,
            last => [IP[0], IP[1], IP[2], last],
        };
        let mut message = vec![0; 240];
        message[..4].copy_from_slice(&[2, 1, 6, 0]);
        message[4..8].copy_from_slice(&self.transaction);
        message[16..20].copy_from_slice(&address);
        message[28..34].copy_from_slice(&MAC);
        message[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
        // Offer, acknowledgement or refusal.
        message.extend_from_slice(&[53, 1, [2, 5, 6, 5][usize::from(choice % 4)]]);
        message.extend_from_slice(&[54, 4]);
        message.extend_from_slice(&ROUTER_IP);
        if choice & 0x04 == 0 {
            message.extend_from_slice(&[1, 4, 255, 255, 255, 0, 3, 4]);
            message.extend_from_slice(&ROUTER_IP);
        }
        message.extend_from_slice(&[51, 4, 0, 0]);
        message.extend_from_slice(&input.word().to_be_bytes());
        message.push(255);
        let to = if choice & 0x08 == 0 {
            [255; 4]
        } else {
            address
        };
        let mac = if choice & 0x08 == 0 { BROADCAST } else { MAC };
        let length = (message.len() + 8) as u16;
        let mut datagram = vec![0, 67, 0, 68];
        datagram.extend_from_slice(&length.to_be_bytes());
        datagram.extend_from_slice(&[0, 0]);
        datagram.extend_from_slice(&message);
        ethernet(mac, IPV4, &ipv4(ROUTER_IP, to, UDP, &datagram))
    }
}

// ---- What a frame may cause, by a second reading of it ----

/// An IP packet with whole headers and a length that fits.
struct Ip<'a> {
    source: &'a [u8],
    destination: &'a [u8],
    protocol: u8,
    hops: u8,
    fragment: bool,
    body: &'a [u8],
}

impl<'a> Ip<'a> {
    fn v4(packet: &'a [u8]) -> Option<Self> {
        let start = packet.first()?;
        let header_len = usize::from(start & 0xf) * 4;
        let header = packet.get(..header_len)?;
        if start >> 4 != 4 || header_len < 20 || !is_intact(&[header]) {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([header[2], header[3]]));
        Some(Self {
            source: &header[12..16],
            destination: &header[16..20],
            protocol: header[9],
            hops: header[8],
            // More to come, or not the first one.
            fragment: u16::from_be_bytes([header[6], header[7]]) & 0x3fff != 0,
            body: packet.get(header_len..length)?,
        })
    }

    fn v6(packet: &'a [u8]) -> Option<Self> {
        let header = packet.get(..40)?;
        if header[0] >> 4 != 6 {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([header[4], header[5]]));
        Some(Self {
            source: &header[8..24],
            destination: &header[24..40],
            protocol: header[6],
            hops: header[7],
            fragment: false,
            body: packet.get(40..40 + length)?,
        })
    }

    /// Whether the checksum of the content is right.
    fn is_intact(&self) -> bool {
        if self.protocol == ICMP {
            return is_intact(&[self.body]);
        }
        let pseudo = pseudo_header(
            self.source,
            self.destination,
            self.protocol,
            self.body.len(),
        );
        is_intact(&[&pseudo, self.body])
    }
}

/// A frame from another station for us or for a group we are in.
struct Reading<'a> {
    from: [u8; 6],
    to_us: bool,
    to_all: bool,
    kind: u16,
    packet: &'a [u8],
    ipv4: Option<Ipv4Config>,
    ipv6: [u8; 16],
    ipv6_ready: bool,
}

impl<'a> Reading<'a> {
    fn new(frame: &'a [u8], status: &Status) -> Option<Self> {
        if !(14..=1514).contains(&frame.len()) {
            return None;
        }
        let from: [u8; 6] = frame[6..12].try_into().unwrap();
        let ipv6 = *status.ipv6_addr.as_bytes();
        let groups = [group_mac(ALL_NODES), group_mac(solicited(ipv6))];
        let (to_us, to_all) = (frame[..6] == MAC, frame[..6] == BROADCAST);
        let for_us = to_us || to_all || groups.iter().any(|g| frame[..6] == *g);
        (for_us && is_station(&from) && from != MAC).then_some(Self {
            from,
            to_us,
            to_all,
            kind: ethertype(frame),
            packet: &frame[14..],
            ipv4: status.ipv4,
            ipv6,
            ipv6_ready: status.ipv6_state == Ipv6State::Ready,
        })
    }

    fn answer(&self) -> Option<Answer> {
        match self.kind {
            ARP => self.answer_to_arp(),
            IPV4 => {
                let ip = self.packet_for_us()?;
                let echo = ip.body.len() >= 8 && ip.body[..2] == [8, 0];
                if ip.protocol != ICMP || !echo || !ip.is_intact() {
                    return None;
                }
                let body = with_checksum(&[&[0, 0, 0, 0], &ip.body[4..]].concat(), 2, &[]);
                let packet = ipv4(
                    ip.destination.try_into().unwrap(),
                    ip.source.try_into().unwrap(),
                    ICMP,
                    &body,
                );
                Some(Answer::Frame(from_us(self.from, IPV4, &packet)))
            }
            IPV6 => self.answer_to_icmpv6(),
            _ => None,
        }
    }

    fn answer_to_arp(&self) -> Option<Answer> {
        let ours = *self.ipv4?.addr.as_bytes();
        let packet = self.packet.get(..28)?;
        let sender: [u8; 6] = packet[8..14].try_into().unwrap();
        let sender_ip: [u8; 4] = packet[14..18].try_into().unwrap();
        let asked = packet[..8] == [0, 1, 8, 0, 6, 4, 0, 1]
            && packet[24..28] == ours
            && (self.to_us || self.to_all)
            && is_station(&sender)
            && sender != MAC
            && sender_ip != ours;
        let mut reply = vec![0, 1, 8, 0, 6, 4, 0, 2];
        reply.extend_from_slice(&MAC);
        reply.extend_from_slice(&ours);
        reply.extend_from_slice(&sender);
        reply.extend_from_slice(&sender_ip);
        asked.then(|| Answer::Frame(from_us(sender, ARP, &reply)))
    }

    /// A whole IPv4 packet from another host to our address.
    fn packet_for_us(&self) -> Option<Ip<'a>> {
        let ip = Ip::v4(self.packet)?;
        let config = self.ipv4?;
        let ours = *config.addr.as_bytes();
        let bits = |a: &[u8]| u32::from_be_bytes(a.try_into().unwrap());
        let host_mask = u32::MAX.checked_shr(config.prefix_len.into()).unwrap_or(0);
        let on_link = (bits(ip.source) ^ bits(&ours)) & !host_mask == 0;
        let host = bits(ip.source) & host_mask;
        // The network's own address and its broadcast address are no hosts.
        let special = on_link && host_mask > 1 && (host == 0 || host == host_mask);
        let fits = self.to_us
            && ip.destination == ours
            && !matches!(ip.source[0], 0 | 127 | 224..)
            && ip.source != ours
            && !special
            && !ip.fragment;
        fits.then_some(ip)
    }

    fn answer_to_icmpv6(&self) -> Option<Answer> {
        let ip = Ip::v6(self.packet)?;
        let solicited = solicited(self.ipv6);
        let (group, all) = (ip.destination == solicited, ip.destination == ALL_NODES);
        let ours = ip.destination == self.ipv6;
        let for_us = !self.to_all && (group || all || ours && self.to_us);
        let from_loopback = ip.source[..15] == [0; 15] && ip.source[15] == 1;
        let bad_source = ip.source[0] == 0xff || from_loopback || ip.source == self.ipv6;
        if !for_us || bad_source || !self.ipv6_ready || ip.protocol != ICMPV6 {
            return None;
        }
        if ip.body.len() < 8 || !ip.is_intact() || ip.body[1] != 0 {
            return None;
        }
        let nobody = ip.source == [0; 16];
        let source: [u8; 16] = ip.source.try_into().unwrap();
        match ip.body[0] {
            128 if !nobody => {
                let pseudo = pseudo_header(&self.ipv6, &source, ICMPV6, ip.body.len());
                let body = [&[129, 0, 0, 0], &ip.body[4..]].concat();
                let body = with_checksum(&body, 2, &pseudo);
                let packet = ipv6(self.ipv6, source, ICMPV6, 64, &body);
                Some(Answer::Frame(from_us(self.from, IPV6, &packet)))
            }
            135 if ip.hops == 255 && ip.body.get(8..24)? == self.ipv6 => {
                let mut options = &ip.body[24..];
                let mut names_sender = false;
                while !options.is_empty() {
                    let length = usize::from(*options.get(1)?) * 8;
                    if length == 0 {
                        return None;
                    }
                    names_sender |= options[0] == 1;
                    options = options.get(length..)?;
                }
                match nobody {
                    true if names_sender || !group => None,
                    true => Some(Answer::Advertisement(ALL_NODES)),
                    false => Some(Answer::Advertisement(source)),
                }
            }
            _ => None,
        }
    }

    /// The TCP segment in the frame that our server may see.
    fn segment(&self) -> Option<Segment> {
        let ip = match self.kind {
            // Without a router only our own network can be answered.
            IPV4 => self.packet_for_us().filter(|ip| {
                self.ipv4.is_some_and(|c| {
                    c.gateway.is_some() || c.is_on_link(v4(ip.source.try_into().unwrap()))
                })
            })?,
            IPV6 => Ip::v6(self.packet).filter(|ip| {
                self.to_us
                    && self.ipv6_ready
                    && ip.destination == self.ipv6
                    && ip.source != self.ipv6
                    && ip.source[0] == 0xfe
                    && ip.source[1] & 0xc0 == 0x80
            })?,
            _ => return None,
        };
        let fits = ip.protocol == TCP
            && ip.body.len() >= 20
            && ip.body[2..4] == PORT.to_be_bytes()
            && ip.is_intact();
        fits.then(|| Segment {
            source: address(ip.source),
            destination: address(ip.destination),
            bytes: ip.body.to_vec(),
        })
    }
}

// ---- The TCP side ----

#[derive(Debug, PartialEq)]
struct Segment {
    source: IpAddress,
    destination: IpAddress,
    bytes: Vec<u8>,
}

/// Checks what it is given, and sends what the fuzzer has planned.
#[derive(Default)]
struct Service {
    expected: Vec<Segment>,
    planned: Vec<Segment>,
    /// Segments the layer has taken and not yet sent.
    taken: Vec<Segment>,
}

impl Service {
    fn plan(&mut self, input: &mut Input, status: &Status) {
        let far6 = Ipv6Addr::from_bytes([0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9]);
        let choice = input.byte();
        let ours = status.ipv4.map_or(v4(IP), |c| c.addr);
        let (mut source, destination) = match choice % 8 {
            0 | 1 => (IpAddress::V4(ours), address(&PEER_IP)),
            2 => (IpAddress::V4(ours), address(&FAR_IP)),
            3 => (IpAddress::V4(ours), address(&[192, 0, 2, input.byte()])),
            4 | 5 => (IpAddress::V6(status.ipv6_addr), address(&PEER_IP6)),
            6 => (IpAddress::V6(status.ipv6_addr), IpAddress::V6(far6)),
            _ => (IpAddress::V4(ours), address(&PEER_IP6)),
        };
        if choice & 0x80 != 0 {
            source = address(&FAR_IP);
        }
        let length = match choice & 0x10 {
            0 => 20 + usize::from(input.byte()),
            _ => usize::from(input.word()) % 1_500,
        };
        for copy in 0..=choice >> 5 & 3 {
            self.planned.push(Segment {
                source,
                destination,
                bytes: vec![copy; length],
            });
        }
    }

    fn check_sent(&mut self, ip: &Ip, to_group: bool) {
        assert!(!to_group);
        assert!(ip.is_intact());
        let mut sent = Segment {
            source: address(ip.source),
            destination: address(ip.destination),
            bytes: ip.body.to_vec(),
        };
        sent.bytes[16..18].fill(0);
        let place = self.taken.iter().position(|s| *s == sent);
        self.taken
            .remove(place.expect("a segment nobody handed over was sent"));
    }
}

impl TcpService for Service {
    fn segment(&mut self, _: u64, segment: &TcpSegment<'_>, out: &mut dyn SegmentSink) {
        assert!(out.is_ours(segment.dst));
        let given = Segment {
            source: segment.src,
            destination: segment.dst,
            bytes: segment.bytes.to_vec(),
        };
        let place = self.expected.iter().position(|s| *s == given);
        let place = place.unwrap_or_else(|| panic!("not for the server: {given:02x?}"));
        self.expected.swap_remove(place);
    }

    fn poll(&mut self, _: u64, out: &mut dyn SegmentSink) {
        for mut segment in self.planned.drain(..) {
            let (source, destination) = (segment.source, segment.destination);
            if out.send(source, destination, &segment.bytes).is_ok() {
                assert!(out.is_ours(source));
                segment.bytes[16..18].fill(0);
                self.taken.push(segment);
            }
        }
    }
}

// ---- Making frames ----

fn ethertype(frame: &[u8]) -> u16 {
    u16::from_be_bytes([frame[12], frame[13]])
}

fn is_station(mac: &[u8; 6]) -> bool {
    mac[0] & 1 == 0 && *mac != [0; 6]
}

fn v4([a, b, c, d]: [u8; 4]) -> Ipv4Addr {
    Ipv4Addr::new(a, b, c, d)
}

fn address(bytes: &[u8]) -> IpAddress {
    match <[u8; 16]>::try_from(bytes) {
        Ok(bytes) => IpAddress::V6(Ipv6Addr::from_bytes(bytes)),
        Err(_) => IpAddress::V4(v4(bytes.try_into().unwrap())),
    }
}

fn solicited(address: [u8; 16]) -> [u8; 16] {
    let mut group = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, 0, 0, 0];
    group[13..].copy_from_slice(&address[13..]);
    group
}

fn group_mac(group: [u8; 16]) -> [u8; 6] {
    [0x33, 0x33, group[12], group[13], group[14], group[15]]
}

fn ethernet(to: [u8; 6], kind: u16, packet: &[u8]) -> Vec<u8> {
    [&to[..], &PEER_MAC, &kind.to_be_bytes(), packet].concat()
}

/// A frame as the layer sends it, filled up to the shortest length.
fn from_us(to: [u8; 6], kind: u16, packet: &[u8]) -> Vec<u8> {
    let mut frame = [&to[..], &MAC, &kind.to_be_bytes(), packet].concat();
    frame.resize(frame.len().max(60), 0);
    frame
}

fn with_checksum(bytes: &[u8], place: usize, pseudo: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[place..place + 2].fill(0);
    let sum = checksum(&[pseudo, &bytes]);
    bytes[place..place + 2].copy_from_slice(&sum.to_be_bytes());
    bytes
}

fn ipv4(source: [u8; 4], destination: [u8; 4], protocol: u8, body: &[u8]) -> Vec<u8> {
    let [high, low] = (20 + body.len() as u16).to_be_bytes();
    let mut header = vec![0x45, 0, high, low, 0, 0, 0x40, 0, 64, protocol, 0, 0];
    header.extend_from_slice(&source);
    header.extend_from_slice(&destination);
    [&with_checksum(&header, 10, &[]), body].concat()
}

fn ipv6(from: [u8; 16], to: [u8; 16], protocol: u8, hops: u8, body: &[u8]) -> Vec<u8> {
    let [high, low] = (body.len() as u16).to_be_bytes();
    let start = [0x60, 0, 0, 0, high, low, protocol, hops];
    [&start[..], &from, &to, body].concat()
}

fn arp(to: [u8; 6], operation: u8, sender: [u8; 4], target: [u8; 4]) -> Vec<u8> {
    let start = [0, 1, 8, 0, 6, 4, 0, operation];
    let packet = [&start[..], &PEER_MAC, &sender, &MAC, &target].concat();
    ethernet(to, ARP, &packet)
}

fn neighbour(kind: u8, flags: u8, target: [u8; 16], option: Option<(u8, [u8; 6])>) -> Vec<u8> {
    let mut message = vec![kind, 0, 0, 0, flags, 0, 0, 0];
    message.extend_from_slice(&target);
    if let Some((kind, mac)) = option {
        message.extend_from_slice(&[kind, 1]);
        message.extend_from_slice(&mac);
    }
    message
}

/// A SYN to our port with some data.
fn segment(data: &[u8]) -> Vec<u8> {
    let [high, low] = PORT.to_be_bytes();
    let start = [0x0f, 0xa0, high, low, 0, 0, 0, 1, 0, 0, 0, 0, 0x50, 2];
    [&start[..], &[0x20, 0, 0, 0, 0, 0], data].concat()
}

/// Write right checksums wherever the headers leave room for them.
fn put_checksums_right(frame: &mut [u8]) {
    if frame.len() < 34 {
        return;
    }
    let kind = ethertype(frame);
    let packet = &mut frame[14..];
    let (pseudo, protocol, body) = if kind == IPV4 {
        let header_len = (usize::from(packet[0] & 0xf) * 4).max(20);
        let length = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
        let Some(header) = packet.get_mut(..header_len) else {
            return;
        };
        let right = with_checksum(header, 10, &[]);
        header.copy_from_slice(&right);
        let Some(body) = packet.get(header_len..length) else {
            return;
        };
        let pseudo = match right[9] {
            ICMP => Vec::new(),
            protocol => pseudo_header(&right[12..16], &right[16..20], protocol, body.len()),
        };
        (pseudo, right[9], header_len..length)
    } else if kind == IPV6 && packet.len() >= 40 {
        let length = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
        let pseudo = pseudo_header(&packet[8..24], &packet[24..40], packet[6], length);
        (pseudo, packet[6], 40..40 + length)
    } else {
        return;
    };
    let place = match protocol {
        ICMP | ICMPV6 => 2,
        TCP => 16,
        UDP => 6,
        _ => return,
    };
    let Some(body) = packet.get_mut(body).filter(|b| b.len() >= place + 2) else {
        return;
    };
    let right = with_checksum(body, place, &pseudo);
    body.copy_from_slice(&right);
}
