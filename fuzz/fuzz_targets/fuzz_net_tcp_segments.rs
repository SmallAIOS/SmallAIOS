#![no_main]
//! Segment sequences against one TCP connection and against a listener (task
//! 6.4 of the OpenSpec change `orin-ethernet-rtl8168-v1`).
//!
//! The input is a list of segments, pauses and calls of the application. Each
//! byte a peer sends depends only on its sequence number, whatever the segment
//! it is in, and each byte we send only on its place in the stream. So the
//! target knows at every moment what the application may read and what may be
//! on the wire, in any order, overlap and repetition.
//!
//! At the end everybody falls silent: within a few minutes of the connection's
//! clock nothing may be left of any connection.

mod common;

use common::{checksum, is_intact, pseudo_header, Input};
use libfuzzer_sys::fuzz_target;
use smallaios_net::ipv4::Ipv4Addr;
use smallaios_net::ipv6::Ipv6Addr;
use smallaios_net::tcp::{
    ConnectionId, IpAddress, Outgoing, SequenceSource, TcpConfig, TcpConnection, TcpEndpoint,
    TcpListener, TcpState,
};
use smallaios_security::crypto::csprng::{Csprng, CsprngSeed};

const PORT: u16 = 8080;
const SLOTS: usize = 2;
const PEERS: usize = 4;

const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
const ACK: u8 = 0x10;

/// Keeps the slowest input far below the fuzzer's time limit.
const MOST_STEPS: usize = 300;

fuzz_target!(|data: &[u8]| {
    let mut input = Input::new(data);
    let mut bench = Bench::new(&mut input);
    for _ in 0..MOST_STEPS {
        if input.is_empty() {
            break;
        }
        bench.step(&mut input);
    }
    bench.fall_silent();
});

/// What is tested.
#[allow(clippy::large_enum_variant)]
enum Host {
    Listener(TcpListener),
    /// A connection that we open, to peer 0.
    Connection(TcpConnection),
}

/// The other end as the fuzzer plays it.
#[derive(Clone, Copy)]
struct Peer {
    end: TcpEndpoint,
    /// Number the next segment in order starts with.
    next: u32,
    /// First number of ours the peer has not seen.
    ours: u32,
    /// Our initial number, and the peer's, in the connection being made or
    /// open now.
    start: Option<(u32, u32)>,
    /// Highest acknowledgement and window end we have sent there.
    acknowledged: u32,
    window_end: u32,
}

/// A connection as the application sees it.
struct Open {
    id: Option<ConnectionId>,
    peer: usize,
    /// As in [`Peer`], at the time it was opened.
    start: (u32, u32),
    sent: usize,
    read: u32,
}

struct Bench {
    host: Host,
    numbers: SequenceSource,
    config: TcpConfig,
    now: u64,
    peers: [Peer; PEERS],
    open: Vec<Open>,
}

/// The byte a peer sends under a sequence number.
fn theirs(number: u32) -> u8 {
    (number.wrapping_mul(0x9e37_79b9) >> 24) as u8
}

/// The byte we send at a place in our stream.
fn ours(place: usize) -> u8 {
    ((place as u32 ^ 0x5555).wrapping_mul(0x85eb_ca6b) >> 24) as u8
}

/// How far `to` is ahead of `from` on the circle of sequence numbers.
fn ahead(from: u32, to: u32) -> i32 {
    to.wrapping_sub(from) as i32
}

/// A correct segment with the data that belongs to its number.
fn build(
    end: TcpEndpoint,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    options: &[u8],
    length: usize,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(60 + length);
    bytes.extend_from_slice(&end.port.to_be_bytes());
    bytes.extend_from_slice(&PORT.to_be_bytes());
    bytes.extend_from_slice(&seq.to_be_bytes());
    bytes.extend_from_slice(&ack.to_be_bytes());
    bytes.extend_from_slice(&[(5 + options.len() as u8 / 4) << 4, flags]);
    bytes.extend_from_slice(&window.to_be_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(options);
    bytes.extend((0..length as u32).map(|i| theirs(seq.wrapping_add(i))));
    let pseudo = pseudo(end.address, our_address(end.address), bytes.len());
    let sum = checksum(&[&pseudo, &bytes]);
    bytes[16..18].copy_from_slice(&sum.to_be_bytes());
    bytes
}

impl Bench {
    fn new(input: &mut Input) -> Self {
        let setup = input.byte();
        // Small buffers fill up sooner, and make gaps and wraps common.
        let size = |bits: u8| [37, 300, 2_000, 16 * 1024][usize::from(bits & 3)];
        let config = TcpConfig {
            receive_buffer: size(setup >> 1),
            send_buffer: size(setup >> 3),
            ..TcpConfig::default()
        };
        let mut rng = Csprng::new();
        rng.seed(&CsprngSeed::from_bytes([7; 32])).unwrap();
        let numbers = SequenceSource::new(&mut rng).unwrap();
        let host = if setup & 1 == 0 {
            let numbers = SequenceSource::new(&mut rng).unwrap();
            Host::Listener(TcpListener::new(PORT, SLOTS, config, numbers).unwrap())
        } else {
            Host::Connection(TcpConnection::new(config).unwrap())
        };
        let v4 = IpAddress::V4(Ipv4Addr::new(192, 0, 2, 20));
        let v6 = IpAddress::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 2));
        let first = u32::from(setup >> 5) << 29 | 0x1fff_ff00;
        let peer = |address, port| Peer {
            end: TcpEndpoint { address, port },
            next: first,
            ours: 0,
            start: None,
            acknowledged: 0,
            window_end: 0,
        };
        let mut bench = Self {
            host,
            numbers,
            config,
            now: 1_000,
            peers: [
                peer(v4, 4_000),
                peer(v4, 4_001),
                peer(v6, 4_000),
                peer(v6, 4_001),
            ],
            open: Vec::new(),
        };
        bench.connect();
        bench
    }

    /// Open the connection under test again, if it is free.
    fn connect(&mut self) {
        let Host::Connection(connection) = &mut self.host else {
            return;
        };
        let remote = self.peers[0].end;
        let local = TcpEndpoint {
            address: our_address(remote.address),
            port: PORT,
        };
        if connection
            .connect(self.now, &self.numbers, local, remote)
            .is_ok()
        {
            self.peers[0].start = None;
            self.open.clear();
        }
    }

    fn step(&mut self, input: &mut Input) {
        match input.byte() % 16 {
            0 => self.now += u64::from(input.word()),
            1 => self.now += u64::from(input.byte()),
            2..=4 => self.application(input),
            5 => self.garbage(input),
            6 => self.connect(),
            // A handshake in one go, so that the fuzzer gets past it easily.
            7 | 8 => self.shake_hands(usize::from(input.byte()) % PEERS),
            9 | 10 => self.data_in_order(input),
            _ => self.any_segment(input),
        }
        // Mostly send everything; sometimes the device takes little or nothing.
        let (count, room) = match input.byte() {
            sends @ 0..=7 => (usize::from(sends), 1_480),
            8..=15 => (usize::MAX, 25 + usize::from(input.byte())),
            _ => (usize::MAX, 1_480),
        };
        self.transmit(count, room);
    }

    // ---- The peers' side ----

    fn shake_hands(&mut self, peer: usize) {
        let syn = match self.host {
            Host::Listener(_) => SYN,
            Host::Connection(_) => {
                self.transmit(usize::MAX, 1_480);
                SYN | ACK
            }
        };
        let number = self.peers[peer].next;
        self.segment(peer, number, self.peers[peer].ours, syn, 8_000, &[], 0);
        self.transmit(usize::MAX, 1_480);
        let Peer { next, ours, .. } = self.peers[peer];
        self.segment(peer, next, ours, ACK, 8_000, &[], 0);
    }

    fn data_in_order(&mut self, input: &mut Input) {
        let peer = usize::from(input.byte()) % PEERS;
        let length = usize::from(input.word()) % 1_461;
        let Peer { next, ours, .. } = self.peers[peer];
        self.segment(peer, next, ours, ACK, 8_000, &[], length);
    }

    fn any_segment(&mut self, input: &mut Input) {
        let choice = input.byte();
        let peer = usize::from(choice) % PEERS;
        let Peer { next, ours, .. } = self.peers[peer];
        let near = |input: &mut Input, number: u32, how: u8| match how & 3 {
            0 => number,
            1 => number.wrapping_add(input.byte() as i8 as u32),
            2 => number.wrapping_add(input.word() as i16 as u32),
            _ => input.long(),
        };
        let seq = near(input, next, choice >> 2);
        let ack = near(input, ours, choice >> 4);
        let flags = match input.byte() {
            0..=127 => ACK,
            flags => flags & 0x3f,
        };
        let window = input.word();
        let options = match choice >> 6 {
            0 => vec![2, 4, 2, 24],
            1 => {
                let words = usize::from(input.byte() % 11);
                let mut options = input.bytes(words * 4).to_vec();
                options.resize(words * 4, 0);
                options
            }
            _ => Vec::new(),
        };
        let length = match input.byte() {
            0..=199 => usize::from(input.byte()),
            _ => usize::from(input.word()) % 1_461,
        };
        self.segment(peer, seq, ack, flags, window, &options, length);
    }

    #[allow(clippy::too_many_arguments)]
    fn segment(
        &mut self,
        peer: usize,
        seq: u32,
        ack: u32,
        flags: u8,
        window: u16,
        options: &[u8],
        length: usize,
    ) {
        let end = self.peers[peer].end;
        let bytes = build(end, seq, ack, flags, window, options, length);
        if seq == self.peers[peer].next {
            let ends = u32::from(flags & SYN != 0) + u32::from(flags & FIN != 0);
            self.peers[peer].next = seq.wrapping_add(length as u32 + ends);
        }
        self.give(peer, &bytes, seq);
    }

    /// A segment with a wrong checksum: one that would fit, with one bit
    /// turned over, or any bytes at all. Nothing may come of it.
    fn garbage(&mut self, input: &mut Input) {
        let choice = input.byte();
        let peer = usize::from(choice) % PEERS;
        let length = usize::from(input.byte());
        let address = self.peers[peer].end.address;
        let bytes = if choice & 4 == 0 {
            let mut bytes = input.bytes(length).to_vec();
            let pseudo = pseudo(address, our_address(address), bytes.len());
            if bytes.len() >= 18 && is_intact(&[&pseudo, &bytes]) {
                bytes[17] ^= 1;
            }
            bytes
        } else {
            let Peer {
                end, next, ours, ..
            } = self.peers[peer];
            let mut bytes = build(end, next, ours, ACK, 8_000, &[], length);
            let bit = usize::from(input.word()) % (bytes.len() * 8);
            bytes[bit / 8] ^= 1 << (bit % 8);
            bytes
        };
        self.forget_ended();
        let before = self.states();
        self.give(peer, &bytes, 0);
        assert_eq!(self.states(), before, "a damaged segment had an effect");
    }

    fn states(&mut self) -> Vec<Option<(TcpState, usize, usize)>> {
        let mut states = Vec::new();
        for index in 0..self.open.len() {
            let connection = self.connection(index);
            states.push(connection.map(|c| (c.state(), c.receive_len(), c.send_room())));
        }
        states
    }

    fn give(&mut self, peer: usize, bytes: &[u8], seq: u32) {
        let end = self.peers[peer].end;
        match &mut self.host {
            Host::Listener(listener) => {
                let to = our_address(end.address);
                let _ = listener.on_segment(self.now, end.address, to, bytes);
                while let Some(id) = listener.accept() {
                    let connection = listener.connection(id).expect("just accepted");
                    let remote = connection.remote();
                    let peer = self.peers.iter().position(|p| p.end == remote).unwrap();
                    let start = self.peers[peer].start.expect("accepted unasked");
                    self.open.push(Open {
                        id: Some(id),
                        peer,
                        start,
                        sent: 0,
                        read: 0,
                    });
                }
            }
            Host::Connection(connection) => {
                let opening = connection.state() == TcpState::SynSent;
                let _ = connection.on_segment(self.now, bytes);
                if opening && connection.state() == TcpState::Established {
                    let (first, _) = self.peers[0].start.expect("no SYN was sent");
                    self.peers[0].start = Some((first, seq));
                    self.peers[0].acknowledged = seq;
                    self.peers[0].window_end = seq;
                    self.open.push(Open {
                        id: None,
                        peer: 0,
                        start: (first, seq),
                        sent: 0,
                        read: 0,
                    });
                }
            }
        }
        self.forget_ended();
        assert!(self.open.len() <= SLOTS, "more connections than slots");
    }

    fn forget_ended(&mut self) {
        for index in (0..self.open.len()).rev() {
            if self.connection(index).is_none() {
                self.open.remove(index);
            }
        }
    }

    // ---- Our side ----

    fn connection(&mut self, index: usize) -> Option<&mut TcpConnection> {
        match (&mut self.host, self.open[index].id) {
            (Host::Listener(listener), Some(id)) => listener.connection(id),
            (Host::Connection(connection), _) => {
                let ended = connection.state() == TcpState::Closed;
                (!ended || connection.receive_len() > 0).then_some(connection)
            }
            _ => None,
        }
    }

    fn application(&mut self, input: &mut Input) {
        if self.open.is_empty() {
            return;
        }
        let choice = input.byte();
        let index = usize::from(choice >> 4) % self.open.len();
        let now = self.now;
        let length = usize::from(input.word()) % 5_000;
        let Open {
            start, sent, read, ..
        } = self.open[index];
        let Some(connection) = self.connection(index) else {
            return;
        };
        match choice % 16 {
            0..=6 => {
                let mut buffer = vec![0; length];
                let waiting = connection.receive_len();
                let Ok(count) = connection.receive(&mut buffer) else {
                    return;
                };
                assert_eq!(count, waiting.min(length));
                // The stream begins after the peer's SYN.
                let first = start.1.wrapping_add(1).wrapping_add(read);
                let expected = (0..count as u32).map(|i| theirs(first.wrapping_add(i)));
                assert!(expected.eq(buffer[..count].iter().copied()), "wrong data");
                self.open[index].read += count as u32;
            }
            7..=11 => {
                let data: Vec<u8> = (sent..sent + length).map(ours).collect();
                let room = connection.send_room();
                if let Ok(count) = connection.send(&data) {
                    assert_eq!(count, length.min(room));
                    self.open[index].sent += count;
                }
            }
            12 => drop(connection.close(now)),
            13 => drop(connection.finish(now)),
            14 => connection.abort(),
            _ => connection.mark_active(now),
        }
    }

    /// Let the host send up to `count` segments of at most `room` bytes.
    fn transmit(&mut self, count: usize, room: usize) {
        let mut out = vec![0; room];
        // Every byte of every buffer alone, and a few more without data.
        let most = SLOTS * (self.config.send_buffer + 32);
        for sent in 0..count {
            assert!(sent < most, "no end of sending");
            let next = match &mut self.host {
                Host::Listener(listener) => listener.poll_transmit(self.now, &mut out),
                Host::Connection(connection) => connection.poll_transmit(self.now, &mut out),
            };
            let Some(next) = next.expect("there is room for a segment") else {
                return;
            };
            self.check_sent(&next, &out);
        }
    }

    fn check_sent(&mut self, sent: &Outgoing, out: &[u8]) {
        let bytes = &out[..sent.len];
        assert!(is_intact(&[
            &pseudo(sent.source, sent.destination, bytes.len()),
            bytes
        ]));
        assert_eq!(sent.source, our_address(sent.destination));
        assert_eq!(bytes[..2], PORT.to_be_bytes());
        let end = TcpEndpoint {
            address: sent.destination,
            port: u16::from_be_bytes([bytes[2], bytes[3]]),
        };
        let long = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        let (seq, ack, flags) = (long(4), long(8), bytes[13]);
        let window = u32::from(u16::from_be_bytes([bytes[14], bytes[15]]));
        let data = &bytes[usize::from(bytes[12] >> 4) * 4..];
        if flags & RST != 0 {
            assert!(data.is_empty());
            return;
        }
        let peer = self
            .peers
            .iter()
            .position(|p| p.end == end)
            .expect("sent to nobody we know");
        let known = &mut self.peers[peer];
        if flags & SYN != 0 {
            assert!(data.is_empty());
            let start = Some((seq, ack.wrapping_sub(1)));
            if known.start != start {
                known.start = start;
                known.acknowledged = ack;
                known.window_end = ack;
            }
            known.ours = seq.wrapping_add(1);
            return;
        }

        let (first, theirs) = known.start.expect("sent before the opening");
        // Neither the acknowledgement nor the window's end goes back, and the
        // window is never larger than the buffer.
        assert!(ahead(known.acknowledged, ack) >= 0);
        assert!(ahead(known.window_end, ack.wrapping_add(window)) >= 0);
        assert!(window as usize <= self.config.receive_buffer);
        known.acknowledged = ack;
        known.window_end = ack.wrapping_add(window);
        let seen = seq.wrapping_add(data.len() as u32 + u32::from(flags & FIN != 0));
        if ahead(known.ours, seen) > 0 {
            known.ours = seen;
        }

        // Only what the application handed over goes out, and our FIN is the
        // only thing after it.
        let place = ahead(first.wrapping_add(1), seq);
        let connection = self.open.iter().rev().find(|o| o.peer == peer);
        let connection = connection.filter(|o| o.start == (first, theirs));
        let handed_over = connection.map_or(0, |o| o.sent);
        if place == -1 && data.is_empty() && flags & FIN == 0 {
            // An acknowledgement before the opening is complete, to a peer
            // whose SYN came with a closed window: it has the SYN's number.
            return;
        }
        assert!(place >= 0, "sent from before the start");
        let end = place as usize + data.len();
        assert!(end <= handed_over + 1, "sent from beyond the end");
        assert!(data.is_empty() || end <= handed_over, "sent made-up data");
        let expected = (place as usize..end).map(ours);
        assert!(expected.eq(data.iter().copied()), "wrong data sent");
    }

    /// Nobody says anything more, and the application does nothing. Every time
    /// limit is a minute or less, and no two of them in a row take longer than
    /// this.
    fn fall_silent(&mut self) {
        for _ in 0..200 {
            self.now += 1_000;
            self.transmit(usize::MAX, 1_480);
        }
        for index in 0..self.open.len() {
            assert!(self.connection(index).is_none(), "a connection stays");
        }
        match &mut self.host {
            Host::Connection(connection) => assert_eq!(connection.state(), TcpState::Closed),
            Host::Listener(_) => {
                // And there is room for all slots at once.
                self.open.clear();
                for peer in 0..SLOTS {
                    self.shake_hands(peer);
                }
                assert_eq!(self.open.len(), SLOTS, "a slot is lost");
            }
        }
    }
}

fn our_address(peer: IpAddress) -> IpAddress {
    match peer {
        IpAddress::V4(_) => IpAddress::V4(Ipv4Addr::new(192, 0, 2, 10)),
        IpAddress::V6(_) => IpAddress::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
    }
}

fn pseudo(source: IpAddress, destination: IpAddress, length: usize) -> Vec<u8> {
    match (source, destination) {
        (IpAddress::V4(s), IpAddress::V4(d)) => {
            pseudo_header(s.as_bytes(), d.as_bytes(), 6, length)
        }
        (IpAddress::V6(s), IpAddress::V6(d)) => {
            pseudo_header(s.as_bytes(), d.as_bytes(), 6, length)
        }
        _ => panic!("a segment between IPv4 and IPv6"),
    }
}
