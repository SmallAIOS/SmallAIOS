// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Health requests from one instance of the network stack to another, over a
//! cable that loses and reorders frames: interface layer, TCP and HTTP
//! together (task 6.7 of `orin-ethernet-rtl8168-v1`). Once between two
//! loop-back devices, and once with the server behind the RTL8168 driver and
//! the model of its chip, so that every frame crosses the DMA rings.

#![cfg(all(feature = "rtl8168", feature = "netif"))]

mod common;

use common::{started, static_address, OUR_IP, PEER_IP, PEER_MAC};
use smallaios_net::http1::{HttpConfig, HttpServer};
use smallaios_net::netif::{
    Interface, IpAddress, Ipv4Source, Ipv6State, LoopbackDevice, PortService, SegmentSink,
    TcpSegment, TcpService,
};
use smallaios_net::rtl8168::model::{Delivery, Model, MODEL_MAC};
use smallaios_net::tcp::{SequenceSource, TcpConfig, TcpConnection, TcpEndpoint, TcpState};
use smallaios_net::{NetError, NetworkDevice};
use smallaios_security::crypto::csprng::{Csprng, CsprngSeed};

const REQUESTS: usize = 1_000;
const LOSS_PERCENT: u64 = 5;
/// Largest delay on the cable in milliseconds. One millisecond passes between
/// two polls, so frames overtake each other.
const MAX_DELAY_MS: u64 = 10;

const PORT: u16 = 8080;
/// The client's ports, used in turn: as many as an interface can open.
const CLIENT_PORTS: [u16; 4] = [40_000, 40_001, 40_002, 40_003];

const REQUEST: &[u8] = b"GET /health HTTP/1.1\r\nHost: board\r\n\r\n";
/// The request goes out in pieces of this size, one per millisecond, so that
/// several segments of a connection are under way and change places.
const PIECE: usize = 8;
const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
    Content-Length: 20\r\nConnection: close\r\n\r\n{\"status\":\"healthy\"}";

fn sequence_source(seed: u8) -> SequenceSource {
    let mut rng = Csprng::new();
    rng.seed(&CsprngSeed::from_bytes([seed; 32])).unwrap();
    SequenceSource::new(&mut rng).unwrap()
}

/// One direction of the cable, with repeatable chance (xorshift).
struct Direction {
    chance: u64,
    /// Frames under way: when they arrive, and the order they were sent in.
    under_way: Vec<(u64, u64, Vec<u8>)>,
    sent: u64,
    lost: u64,
    last_arrived: u64,
    overtaken: u64,
}

impl Direction {
    fn new(seed: u64) -> Self {
        Direction {
            chance: seed,
            under_way: Vec::new(),
            sent: 0,
            lost: 0,
            last_arrived: 0,
            overtaken: 0,
        }
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.chance ^= self.chance << 13;
        self.chance ^= self.chance >> 7;
        self.chance ^= self.chance << 17;
        (self.chance >> 20) % limit
    }

    fn send(&mut self, now: u64, frame: Vec<u8>) {
        self.sent += 1;
        if self.below(100) < LOSS_PERCENT {
            self.lost += 1;
            return;
        }
        let arrives = now + 1 + self.below(MAX_DELAY_MS);
        self.under_way.push((arrives, self.sent, frame));
    }

    /// The next frame that has arrived by now.
    fn arrived(&mut self, now: u64) -> Option<Vec<u8>> {
        let next = (0..self.under_way.len()).min_by_key(|&i| self.under_way[i].0)?;
        if self.under_way[next].0 > now {
            return None;
        }
        let (_, number, frame) = self.under_way.swap_remove(next);
        self.overtaken += u64::from(number < self.last_arrived);
        self.last_arrived = self.last_arrived.max(number);
        Some(frame)
    }

    fn assert_was_bad(&self) {
        let percent = |count: u64| count as f64 * 100.0 / self.sent as f64;
        let (lost, overtaken) = (percent(self.lost), percent(self.overtaken));
        assert!((4.0..6.0).contains(&lost), "lost {lost} %");
        assert!(overtaken > 10.0, "overtaken only {overtaken} %");
    }
}

/// Opens one connection after the other, over IPv4 and IPv6 in turn, and asks
/// for the health page on each. It never repeats a request: one that is not
/// answered in full fails the test.
struct Client {
    numbers: SequenceSource,
    /// Client and server address of each IP version.
    ways: [(IpAddress, IpAddress); 2],
    connection: TcpConnection,
    /// What is left of the request.
    to_ask: &'static [u8],
    got: Vec<u8>,
    started: usize,
    answered: usize,
}

impl Client {
    fn new(ways: [(IpAddress, IpAddress); 2]) -> Self {
        let config = TcpConfig {
            opening_ms: 30_000,
            ..TcpConfig::default()
        };
        Client {
            numbers: sequence_source(1),
            ways,
            connection: TcpConnection::new(config).unwrap(),
            to_ask: REQUEST,
            got: Vec::new(),
            started: 0,
            answered: 0,
        }
    }

    fn open_next(&mut self, now_ms: u64) {
        let (client, server) = self.ways[self.started % 2];
        let local = TcpEndpoint {
            address: client,
            port: CLIENT_PORTS[self.started % CLIENT_PORTS.len()],
        };
        let remote = TcpEndpoint {
            address: server,
            port: PORT,
        };
        self.connection
            .connect(now_ms, &self.numbers, local, remote)
            .unwrap();
        self.started += 1;
        self.to_ask = REQUEST;
        self.got.clear();
    }

    fn talk(&mut self, now_ms: u64) {
        if !self.to_ask.is_empty() && self.connection.state().can_send() {
            let (piece, rest) = self.to_ask.split_at(PIECE.min(self.to_ask.len()));
            assert_eq!(self.connection.send(piece), Ok(piece.len()));
            self.to_ask = rest;
        }
        let mut piece = [0; 256];
        loop {
            match self.connection.receive(&mut piece) {
                Ok(0) => break,
                Ok(count) => self.got.extend_from_slice(&piece[..count]),
                Err(NetError::NoData) => return,
                Err(error) => {
                    let state = self.connection.state();
                    assert_eq!(state, TcpState::SynSent, "{}: {error}", self.started);
                    return;
                }
            }
        }
        // The server is done. Close our side too, once.
        if self.connection.finish(now_ms).is_ok() {
            assert_eq!(self.got, ANSWER, "request {}", self.started);
            self.answered += 1;
        }
    }
}

impl TcpService for Client {
    fn segment(&mut self, now_ms: u64, segment: &TcpSegment<'_>, _: &mut dyn SegmentSink) {
        if segment.src == self.connection.remote().address {
            // Damaged or late segments are refused, and that is fine.
            let _ = self.connection.on_segment(now_ms, segment.bytes);
        }
    }

    fn poll(&mut self, now_ms: u64, out: &mut dyn SegmentSink) {
        if self.connection.state() == TcpState::Closed {
            assert_eq!(self.answered, self.started, "a request was cut off");
            if self.started == REQUESTS {
                return;
            }
            self.open_next(now_ms);
        }
        self.talk(now_ms);
        let mut segment = [0; 1480];
        while let Some(next) = self.connection.poll_transmit(now_ms, &mut segment).unwrap() {
            // One that cannot go out now is lost, and repeated later.
            let _ = out.send(next.source, next.destination, &segment[..next.len]);
        }
    }
}

/// How frames get from the cable into the server's device and back.
trait Plug<D> {
    fn put(&self, device: &mut D, frame: &[u8]);
    fn take(&self, device: &mut D) -> Option<Vec<u8>>;
    fn let_a_millisecond_pass(&self) {}
}

struct Direct;

impl Plug<LoopbackDevice> for Direct {
    fn put(&self, device: &mut LoopbackDevice, frame: &[u8]) {
        device.inject(frame);
    }
    fn take(&self, device: &mut LoopbackDevice) -> Option<Vec<u8>> {
        device.take_sent()
    }
}

/// The chip reads and writes its rings; the driver is never touched here.
impl<D> Plug<D> for Model {
    fn put(&self, _: &mut D, frame: &[u8]) {
        assert_ne!(self.deliver(frame), Delivery::Lost, "a full ring");
    }
    fn take(&self, _: &mut D) -> Option<Vec<u8>> {
        self.next_sent()
    }
    fn let_a_millisecond_pass(&self) {
        self.advance(1_000);
    }
}

/// Run all requests. Returns the server's interface for a last look.
fn thousand_requests<D: NetworkDevice>(device: D, plug: &impl Plug<D>) -> Interface<D> {
    let of = |addr| Ipv4Source::Static(static_address(addr));
    let mut server = Interface::new(device, of(OUR_IP), 1).unwrap();
    let client_device = LoopbackDevice::new(PEER_MAC);
    let mut client = Interface::new(client_device, of(PEER_IP), 2).unwrap();
    server.listen(PORT).unwrap();
    for port in CLIENT_PORTS {
        client.listen(port).unwrap();
    }
    let config = HttpConfig {
        port: PORT,
        ..HttpConfig::default()
    };
    let mut http = PortService::new(HttpServer::new(config, sequence_source(2)).unwrap());
    let mut asking = Client::new([
        (IpAddress::V4(PEER_IP), IpAddress::V4(OUR_IP)),
        (
            IpAddress::V6(client.status().ipv6_addr),
            IpAddress::V6(server.status().ipv6_addr),
        ),
    ]);

    let (mut to_server, mut to_client) = (Direction::new(0x1234_5678), Direction::new(0x8765_4321));
    let mut now = 0;
    while asking.answered < REQUESTS || asking.connection.state() != TcpState::Closed {
        now += 1;
        assert!(now < 3_600_000, "only {} answers", asking.answered);
        plug.let_a_millisecond_pass();
        while let Some(frame) = to_server.arrived(now) {
            plug.put(server.device_mut(), &frame);
        }
        while let Some(frame) = to_client.arrived(now) {
            client.device_mut().inject(&frame);
        }
        server.poll(now, &mut http);
        // Until both have their IPv6 address the client waits.
        let ready = |status: smallaios_net::netif::Status| status.ipv6_state == Ipv6State::Ready;
        if ready(server.status()) && ready(client.status()) {
            client.poll(now, &mut asking);
        } else {
            client.poll(now, &mut smallaios_net::netif::NoTcp);
        }
        while let Some(frame) = plug.take(server.device_mut()) {
            to_client.send(now, frame);
        }
        while let Some(frame) = client.device_mut().take_sent() {
            to_server.send(now, frame);
        }
    }

    to_server.assert_was_bad();
    to_client.assert_was_bad();
    let counters = http.server().counters();
    assert_eq!(counters.accepted, REQUESTS as u64);
    assert_eq!((counters.no_slot, counters.given_up), (0, 0));
    assert_eq!(http.misdirected(), 0);
    println!(
        "{REQUESTS} requests in {} s of cable time; lost {} of {} and {} of {} frames, \
         {} and {} overtaken",
        now / 1_000,
        to_server.lost,
        to_server.sent,
        to_client.lost,
        to_client.sent,
        to_server.overtaken,
        to_client.overtaken,
    );
    server
}

#[test]
#[cfg_attr(miri, ignore = "hundreds of thousands of polls")]
fn a_thousand_health_requests_between_two_instances() {
    thousand_requests(LoopbackDevice::new(MODEL_MAC), &Direct);
}

#[test]
#[cfg_attr(miri, ignore = "hundreds of thousands of polls")]
fn a_thousand_health_requests_through_the_chip_driver() {
    let model = Model::new();
    let server = thousand_requests(started(&model), &model);

    // Every frame went through the rings, many times around.
    let (chip, driver) = (model.counters(), server.device().counters());
    assert_eq!(driver.received, chip.stored);
    assert_eq!(server.counters().sent, chip.sent);
    assert!(chip.stored > 10 * 256 && chip.sent > 10 * 256);
    assert_eq!((driver.dropped(), driver.overruns), (0, 0));
    assert_eq!((driver.busy, driver.stalls), (0, 0));
}
