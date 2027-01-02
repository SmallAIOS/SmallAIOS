// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Helpers for the TCP and HTTP tests: a repeatable source of chance, and a
//! link between a client and a listener that loses, repeats and reorders.

use alloc::vec;
use alloc::vec::Vec;

use smallaios_security::crypto::csprng::{Csprng, CsprngSeed};

use super::segment::{write_segment, Fields, Segment};
use super::*;
use crate::ipv4::Ipv4Addr;

pub(crate) const PORT: u16 = 8080;

/// An end at a documentation address.
pub(crate) fn server_end() -> TcpEndpoint {
    TcpEndpoint {
        address: IpAddress::V4(Ipv4Addr::new(192, 0, 2, 1)),
        port: PORT,
    }
}

/// An end at another documentation address.
pub(crate) fn client_end(port: u16) -> TcpEndpoint {
    TcpEndpoint {
        address: IpAddress::V4(Ipv4Addr::new(192, 0, 2, 2)),
        port,
    }
}

pub(crate) fn sequence_source(seed: u8) -> SequenceSource {
    let mut rng = Csprng::new();
    rng.seed(&CsprngSeed::from_bytes([seed; 32])).unwrap();
    SequenceSource::new(&mut rng).unwrap()
}

pub(crate) fn listener(slots: usize, config: TcpConfig) -> TcpListener {
    TcpListener::new(PORT, slots, config, sequence_source(7)).unwrap()
}

/// Repeatable chance (xorshift).
pub(crate) struct Lottery(u64);

impl Lottery {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(crate) fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % limit as u64) as usize
    }
}

/// Anything that takes segments in and gives segments out.
pub(crate) trait Host {
    fn take(&mut self, now: u64, source: IpAddress, destination: IpAddress, bytes: &[u8]);
    fn give(&mut self, now: u64, out: &mut [u8]) -> Option<Outgoing>;
}

impl Host for TcpConnection {
    fn take(&mut self, now: u64, _: IpAddress, _: IpAddress, bytes: &[u8]) {
        let _ = self.on_segment(now, bytes);
    }
    fn give(&mut self, now: u64, out: &mut [u8]) -> Option<Outgoing> {
        self.poll_transmit(now, out).unwrap()
    }
}

impl Host for TcpListener {
    fn take(&mut self, now: u64, source: IpAddress, destination: IpAddress, bytes: &[u8]) {
        let _ = TcpListener::on_segment(self, now, source, destination, bytes);
    }
    fn give(&mut self, now: u64, out: &mut [u8]) -> Option<Outgoing> {
        self.poll_transmit(now, out).unwrap()
    }
}

/// Chances in percent, per direction (to the server, to the client).
#[derive(Clone, Copy, Default)]
pub(crate) struct Faults {
    pub(crate) lose: [usize; 2],
    pub(crate) repeat: usize,
    /// Largest extra delay in milliseconds; segments overtake each other.
    pub(crate) jitter: usize,
}

struct Packet {
    arrives: u64,
    to_server: bool,
    source: IpAddress,
    destination: IpAddress,
    bytes: Vec<u8>,
}

/// The link, its clock and its chances.
pub(crate) struct Link {
    pub(crate) now: u64,
    pub(crate) faults: Faults,
    lottery: Lottery,
    packets: Vec<Packet>,
}

impl Link {
    pub(crate) fn new(seed: u64, faults: Faults) -> Self {
        Self {
            now: 1_000,
            faults,
            lottery: Lottery::new(seed),
            packets: Vec::new(),
        }
    }

    /// One millisecond: collect what both sides send, deliver what is due.
    pub(crate) fn step(&mut self, client: &mut dyn Host, server: &mut dyn Host) {
        self.collect(client, true);
        self.collect(server, false);
        self.now += 1;
        let (due, later): (Vec<Packet>, _) = core::mem::take(&mut self.packets)
            .into_iter()
            .partition(|p| p.arrives <= self.now);
        self.packets = later;
        for packet in due {
            let host: &mut dyn Host = if packet.to_server { server } else { client };
            host.take(self.now, packet.source, packet.destination, &packet.bytes);
        }
    }

    fn collect(&mut self, from: &mut dyn Host, to_server: bool) {
        let mut out = vec![0u8; 1500];
        for round in 0.. {
            assert!(round < 1_000, "a host that never stops sending");
            let Some(sent) = from.give(self.now, &mut out) else {
                return;
            };
            if self.lottery.below(100) < self.faults.lose[usize::from(!to_server)] {
                continue;
            }
            let copies = 1 + usize::from(self.lottery.below(100) < self.faults.repeat);
            for _ in 0..copies {
                let delay = self.lottery.below(self.faults.jitter + 1);
                self.packets.push(Packet {
                    arrives: self.now + 1 + delay as u64,
                    to_server,
                    source: sent.source,
                    destination: sent.destination,
                    bytes: out[..sent.len].to_vec(),
                });
            }
        }
    }
}

/// A hand-made segment from a peer under the test's control.
#[derive(Clone, Copy)]
pub(crate) struct Crafted<'a> {
    pub(crate) from: TcpEndpoint,
    pub(crate) seq: u32,
    pub(crate) ack: u32,
    pub(crate) flags: u8,
    pub(crate) window: u16,
    pub(crate) mss: Option<u16>,
    pub(crate) data: &'a [u8],
}

impl Crafted<'_> {
    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.bytes_to(server_end())
    }

    fn bytes_to(&self, to: TcpEndpoint) -> Vec<u8> {
        let mut out = vec![0u8; 24 + self.data.len()];
        let fields = Fields {
            seq: self.seq,
            ack: self.ack,
            flags: self.flags,
            window: self.window,
            mss: self.mss,
        };
        let sent = write_segment(&mut out, self.from, to, fields, self.data.len(), |room| {
            room.copy_from_slice(self.data)
        })
        .unwrap();
        out.truncate(sent.len);
        out
    }

    pub(crate) fn give_to(&self, now: u64, listener: &mut TcpListener) -> Result<(), NetError> {
        self.give_at(now, listener, server_end().address)
    }

    /// As [`give_to`](Self::give_to), sent to another address of ours.
    pub(crate) fn give_at(
        &self,
        now: u64,
        listener: &mut TcpListener,
        address: IpAddress,
    ) -> Result<(), NetError> {
        let to = TcpEndpoint {
            address,
            port: PORT,
        };
        listener.on_segment(now, self.from.address, address, &self.bytes_to(to))
    }
}

/// A segment as the test looks at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) from: IpAddress,
    pub(crate) to_port: u16,
    pub(crate) seq: u32,
    pub(crate) ack: u32,
    pub(crate) flags: u8,
    pub(crate) window: u16,
    pub(crate) mss: Option<u16>,
    pub(crate) data: Vec<u8>,
}

/// Everything the listener has to send now.
pub(crate) fn sent_by(listener: &mut TcpListener, now: u64) -> Vec<Seen> {
    let mut out = vec![0u8; 1500];
    let mut seen = Vec::new();
    while let Some(sent) = listener.poll_transmit(now, &mut out).unwrap() {
        let segment = Segment::parse(sent.source, sent.destination, &out[..sent.len]).unwrap();
        seen.push(Seen {
            from: sent.source,
            to_port: segment.header.dst_port,
            seq: segment.header.seq_num,
            ack: segment.header.ack_num,
            flags: segment.header.flags,
            window: segment.header.window,
            mss: segment.mss,
            data: segment.payload.to_vec(),
        });
        assert!(seen.len() < 1_000, "a listener that never stops sending");
    }
    seen
}

/// A connection to a listener whose client side the test plays by hand.
pub(crate) struct Peer {
    pub(crate) end: TcpEndpoint,
    /// The next number the peer sends with.
    pub(crate) seq: u32,
    /// The next number the peer expects.
    pub(crate) ack: u32,
    pub(crate) window: u16,
}

impl Peer {
    /// Send a SYN with number `start` and take the SYN-ACK.
    pub(crate) fn half_open(listener: &mut TcpListener, now: u64, port: u16, start: u32) -> Self {
        let mut peer = Self {
            end: client_end(port),
            seq: start,
            ack: 0,
            window: 60_000,
        };
        let syn = Crafted {
            mss: Some(1460),
            ..peer.segment(TcpFlags::SYN, b"")
        };
        syn.give_to(now, listener).unwrap();
        let answer = sent_by(listener, now);
        assert_eq!(answer.len(), 1);
        assert_eq!(answer[0].flags, TcpFlags::SYN | TcpFlags::ACK);
        assert_eq!(answer[0].ack, start.wrapping_add(1));
        assert_eq!(answer[0].mss, Some(1460));
        peer.seq = start.wrapping_add(1);
        peer.ack = answer[0].seq.wrapping_add(1);
        peer
    }

    /// The whole handshake.
    pub(crate) fn open(
        listener: &mut TcpListener,
        now: u64,
        port: u16,
        start: u32,
    ) -> (Self, ConnectionId) {
        let peer = Self::half_open(listener, now, port, start);
        peer.segment(TcpFlags::ACK, b"")
            .give_to(now, listener)
            .unwrap();
        let id = listener.accept().unwrap();
        (peer, id)
    }

    pub(crate) fn segment<'a>(&self, flags: u8, data: &'a [u8]) -> Crafted<'a> {
        Crafted {
            from: self.end,
            seq: self.seq,
            ack: self.ack,
            flags,
            window: self.window,
            mss: None,
            data,
        }
    }

    /// Like [`segment`](Self::segment), `offset` bytes further on.
    pub(crate) fn at<'a>(&self, offset: i32, flags: u8, data: &'a [u8]) -> Crafted<'a> {
        Crafted {
            seq: self.seq.wrapping_add(offset as u32),
            ..self.segment(flags, data)
        }
    }
}
