// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The interface layer: joins one [`NetworkDevice`] to the protocol code.
//!
//! [`Interface::poll`] does everything: it takes received frames from the
//! device, answers address resolution and ping, keeps the addresses, hands TCP
//! segments to a [`TcpService`], and sends what has been queued. It never
//! waits. One call handles at most [`RX_BUDGET`] received frames and sends at
//! most one queue of [`TX_QUEUE_LEN`] frames, so it can share the idle loop
//! with the cooling loop.
//!
//! | File | Content |
//! |------|---------|
//! | `queue` | the transmit queue and its frame buffers |
//! | `v4` | ARP, IPv4 input and output, ICMP echo |
//! | `v6` | link-local address, neighbour discovery, ICMPv6 echo |
//! | `lease` | drives the DHCP client |
//! | `filter` | default drop, and the short list of what is let in |
//! | `tcp_port` | the hand-off of TCP segments in both directions |
//! | `serve` | puts a TCP listener or the HTTP server behind that hand-off |
//! | `file` | parser of the network file |
//! | `show` | addresses for the log, shortened |
//! | `loopback` | a device without hardware, for tests and fuzzing |
//!
//! Everything received is untrusted. A frame is either used or dropped for
//! exactly one [`DropReason`], which is counted. Replies go out at a limited
//! rate. All tables and queues have a fixed size.

mod counters;
mod file;
mod filter;
mod lease;
mod limit;
mod loopback;
mod queue;
mod serve;
mod show;
mod tcp_port;
mod v4;
mod v6;

#[cfg(test)]
mod tests;

use alloc::vec;
use alloc::vec::Vec;

use crate::ethernet::{EthernetFrame, MacAddress, ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV6};
use crate::ipv6::Ipv6Addr;
use crate::{NetError, NetworkDevice};

pub use crate::tcp::IpAddress;
pub use counters::{Counters, DropReason};
pub use file::{parse_network_file, FileError, FileProblem, NetworkFile, MAX_FILE_LEN};
pub use filter::MAX_LISTEN_PORTS;
pub use loopback::LoopbackDevice;
pub use queue::TX_QUEUE_LEN;
pub use serve::{PortServer, PortService};
pub use show::ShownAddr;
pub use tcp_port::{
    NoTcp, SegmentSink, SendError, TcpSegment, TcpService, MAX_SEGMENT_V4, MAX_SEGMENT_V6,
};
pub use v4::Ipv4Config;
pub use v6::Ipv6State;

use filter::Filter;
use lease::LeaseDriver;
use limit::{RateLimit, StationLimit};
use queue::TxQueue;
use tcp_port::StackSink;

/// Most received frames handled in one poll.
pub const RX_BUDGET: usize = 64;

/// Echo replies per second, and the burst allowed on top.
const ECHO_PER_SEC: u32 = 200;
const ECHO_BURST: u32 = 32;
/// Replies per second to ARP requests, and as many to neighbour solicitations.
/// Kept apart from each other and from echo, so that a flood of one kind does
/// not make the board unfindable.
const NEIGHBOUR_PER_SEC: u32 = 100;
const NEIGHBOUR_BURST: u32 = 32;
/// One station's share of each of the two. A station that looks for us asks
/// about once a second.
const STATION_PER_SEC: u32 = 10;
const STATION_BURST: u32 = 10;

/// For how many polls in a row time limits may wait for received frames that
/// have not been read yet. That is enough to read everything that was waiting
/// when the first of these polls began.
const MAX_POLLS_BEHIND: usize = 8;
#[cfg(feature = "rtl8168")]
const _: () = assert!(MAX_POLLS_BEHIND * RX_BUDGET >= crate::rtl8168::memory::RING_ENTRIES);

// A frame longer than we accept must not be cut to one that we do.
const _: () = assert!(crate::MAX_DEVICE_FRAME > EthernetFrame::MAX_FRAME_LEN);

/// How long a learned link-layer address is used without being confirmed.
const NEIGHBOUR_TTL_MS: u64 = 300_000;
/// Pause between two questions for the same neighbour, and how long an answer
/// to one is expected at least (see [`Stack::forget_old_questions`]).
const RESOLVE_PAUSE_MS: u64 = 1_000;
const RESOLVE_VALID_MS: u64 = 3_000;
/// Neighbours being asked for at the same time.
const MAX_RESOLVING: usize = 4;

/// Where the IPv4 address comes from. There is no built-in address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipv4Source {
    /// Ask a DHCP server.
    Dhcp,
    /// Use this one and send no DHCP request.
    Static(Ipv4Config),
}

/// Something the caller may want to say in the log. Carries no address; ask
/// [`Interface::status`] and print it with [`ShownAddr`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetEvent {
    /// The link came up.
    LinkUp,
    /// The link went down.
    LinkDown,
    /// The IPv6 link-local address passed its duplicate check.
    Ipv6Ready,
    /// A neighbour already uses our IPv6 link-local address; we do not.
    Ipv6InUse,
    /// An IPv4 address is in use, from DHCP or from the network file.
    Ipv4Ready,
    /// The IPv4 lease ended or was withdrawn; the address is gone.
    Ipv4Lost,
    /// No DHCP server has answered so far; still asking.
    DhcpSilent,
    /// The DHCP server refused the request; asking again later.
    DhcpRefused,
}

/// Snapshot for the log and the live panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// Whether the device reports a link.
    pub link_up: bool,
    /// Our IPv4 address, if there is one.
    pub ipv4: Option<Ipv4Config>,
    /// Our IPv6 link-local address, derived from the MAC address.
    pub ipv6_addr: Ipv6Addr,
    /// Whether that address is in use.
    pub ipv6_state: Ipv6State,
}

/// How a received frame was addressed on the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkDst {
    Us,
    Broadcast,
    Multicast,
}

/// The two facts of a frame's Ethernet header the protocol code still needs.
#[derive(Debug, Clone, Copy)]
struct LinkInfo {
    dst: LinkDst,
    src: MacAddress,
}

/// One network interface over one device.
pub struct Interface<D: NetworkDevice> {
    device: D,
    rx: Vec<u8>,
    stack: Stack,
}

impl<D: NetworkDevice> Interface<D> {
    /// Set up the interface. Nothing is sent before the first poll with the
    /// link up.
    ///
    /// `seed` feeds the DHCP transaction IDs and the jitter of its pauses. It
    /// should be hard to guess from the link and differ between boots; the
    /// layer works with any value.
    ///
    /// # Errors
    ///
    /// [`NetError::InvalidAddress`] if the device's MAC address cannot be that
    /// of one station, or a static IPv4 configuration is not usable.
    pub fn new(device: D, ipv4: Ipv4Source, seed: u64) -> Result<Self, NetError> {
        let m = device.mac_address();
        let mac = MacAddress::new(m[0], m[1], m[2], m[3], m[4], m[5]);
        let stack = Stack::new(mac, ipv4, seed)?;
        Ok(Interface {
            device,
            // Longer than what we accept, so that a longer frame shows.
            rx: vec![0; crate::MAX_DEVICE_FRAME],
            stack,
        })
    }

    /// Let TCP segments to `port` in. Without this every segment is dropped.
    ///
    /// # Errors
    ///
    /// [`NetError::TableFull`] after [`MAX_LISTEN_PORTS`] different ports.
    pub fn listen(&mut self, port: u16) -> Result<(), NetError> {
        self.stack.filter.listen(port)
    }

    /// Do all work that is due, within the fixed limits, and return. Calls the
    /// device's [`NetworkDevice::upkeep`] first.
    ///
    /// `now_ms` is a clock that does not run backwards; if it does, the last
    /// value is used. Returns how many frames were received, so a caller can
    /// tell whether more may be waiting (`== RX_BUDGET`).
    pub fn poll(&mut self, now_ms: u64, tcp: &mut dyn TcpService) -> usize {
        self.device.upkeep();
        let stack = &mut self.stack;
        stack.now_ms = stack.now_ms.max(now_ms);
        stack.set_link(self.device.link_status().is_some());

        let mut received = 0;
        // Whether every frame that had arrived has been looked at.
        let mut emptied = false;
        while stack.link_up && received < RX_BUDGET {
            match self.device.receive(&mut self.rx) {
                Ok(0) | Err(NetError::NoData) => {
                    emptied = true;
                    break;
                }
                Err(NetError::DeviceNotReady) => break,
                Ok(len) => match self.rx.get(..len) {
                    Some(frame) => stack.input(frame, tcp),
                    None => stack.counters.drop_frame(DropReason::DeviceError),
                },
                Err(_) => stack.counters.drop_frame(DropReason::DeviceError),
            }
            received += 1;
        }

        if emptied {
            stack.forget_old_questions();
        }
        stack.polls_behind = if emptied {
            0
        } else {
            stack.polls_behind.saturating_add(1)
        };
        stack.run_duplicate_check(emptied);
        // After the received frames, so that a renewal among them counts. If
        // the lease has ended, replies just queued are withdrawn.
        stack.run_lease();
        tcp.poll(stack.now_ms, &mut StackSink { stack });

        while stack.link_up {
            let Some(frame) = stack.tx.front() else {
                break;
            };
            let sent = match self.device.send(frame) {
                // No room in the device: the frame keeps its place.
                Err(NetError::RingFull) => break,
                result => result.is_ok(),
            };
            if sent {
                stack.counters.sent += 1;
            } else {
                stack.counters.send_errors += 1;
            }
            stack.tx.pop();
            stack.probe_may_have_left(sent);
        }
        received
    }

    /// Link and addresses as they are now.
    pub fn status(&self) -> Status {
        Status {
            link_up: self.stack.link_up,
            ipv4: self.stack.v4.config,
            ipv6_addr: self.stack.v6.addr,
            ipv6_state: self.stack.v6.state(),
        }
    }

    /// Counters since start.
    pub fn counters(&self) -> &Counters {
        &self.stack.counters
    }

    /// The oldest event not yet taken. At most eight are kept; when more
    /// happen between two calls, the oldest are lost.
    pub fn next_event(&mut self) -> Option<NetEvent> {
        self.stack.events.take()
    }

    /// The device below.
    pub fn device(&self) -> &D {
        &self.device
    }

    /// The device below, for its own housekeeping.
    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }
}

/// The last few events, oldest first.
#[derive(Default)]
struct Events {
    list: [Option<NetEvent>; 8],
}

impl Events {
    fn push(&mut self, event: NetEvent) {
        if self.list.iter().all(Option::is_some) {
            self.take();
        }
        if let Some(free) = self.list.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(event);
        }
    }

    fn take(&mut self) -> Option<NetEvent> {
        self.list.rotate_left(1);
        self.list[7].take()
    }
}

/// A question for a neighbour's link-layer address that is under way.
#[derive(Clone, Copy)]
struct Resolving {
    target: IpAddress,
    asked_ms: u64,
}

/// Everything except the device and the receive buffer.
struct Stack {
    mac: MacAddress,
    now_ms: u64,
    link_up: bool,
    tx: TxQueue,
    counters: Counters,
    events: Events,
    filter: Filter,
    echo_limit: RateLimit,
    arp_limit: StationLimit,
    solicitation_limit: StationLimit,
    /// Polls in a row that did not get to the last waiting frame.
    polls_behind: usize,
    resolving: [Option<Resolving>; MAX_RESOLVING],
    random: u64,
    v4: v4::V4,
    v6: v6::V6,
    lease: Option<LeaseDriver>,
}

impl Stack {
    fn new(mac: MacAddress, ipv4: Ipv4Source, seed: u64) -> Result<Self, NetError> {
        if !is_station(&mac) {
            return Err(NetError::InvalidAddress);
        }
        let (config, lease) = match ipv4 {
            Ipv4Source::Dhcp => (None, Some(LeaseDriver::new(*mac.as_bytes()))),
            Ipv4Source::Static(config) if config.is_usable() => (Some(config), None),
            Ipv4Source::Static(_) => return Err(NetError::InvalidAddress),
        };
        let mut events = Events::default();
        if config.is_some() {
            events.push(NetEvent::Ipv4Ready);
        }
        let random = mac.as_bytes().iter().fold(seed, |sum, b| {
            (sum ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        });
        Ok(Stack {
            mac,
            now_ms: 0,
            link_up: false,
            tx: TxQueue::new(),
            counters: Counters::default(),
            events,
            filter: Filter::new(),
            echo_limit: RateLimit::new(ECHO_PER_SEC, ECHO_BURST),
            arp_limit: neighbour_limit(),
            solicitation_limit: neighbour_limit(),
            polls_behind: 0,
            resolving: [None; MAX_RESOLVING],
            // The generator below stays at zero for ever if it starts there.
            random: random.max(1),
            v4: v4::V4::new(config),
            v6: v6::V6::new(&mac),
            lease,
        })
    }

    fn set_link(&mut self, up: bool) {
        if up == self.link_up {
            return;
        }
        self.link_up = up;
        self.polls_behind = 0;
        self.events.push(if up {
            NetEvent::LinkUp
        } else {
            NetEvent::LinkDown
        });
        self.link_changed_v6();
        if let (true, Some(lease)) = (up, self.lease.as_mut()) {
            lease.link_is_up(self.now_ms);
        }
    }

    /// Handle one received frame and count what became of it.
    fn input(&mut self, frame: &[u8], tcp: &mut dyn TcpService) {
        match self.accept(frame, tcp) {
            Ok(()) => self.counters.accepted += 1,
            Err(reason) => self.counters.drop_frame(reason),
        }
    }

    fn accept(&mut self, frame: &[u8], tcp: &mut dyn TcpService) -> Result<(), DropReason> {
        if frame.len() > EthernetFrame::MAX_FRAME_LEN {
            return Err(DropReason::BadLength);
        }
        let Some((header, payload)) = frame.split_at_checked(EthernetFrame::HEADER_LEN) else {
            return Err(DropReason::BadLength);
        };
        let dst = MacAddress::from_bytes(&header[0..6])?;
        let src = MacAddress::from_bytes(&header[6..12])?;
        if !is_station(&src) {
            return Err(DropReason::BadSource);
        }
        let link = LinkInfo {
            src,
            dst: if dst == self.mac {
                LinkDst::Us
            } else if dst.is_broadcast() {
                LinkDst::Broadcast
            } else if self.v6.listens_to(&dst) {
                LinkDst::Multicast
            } else {
                return Err(DropReason::NotForUs);
            },
        };
        match u16::from_be_bytes([header[12], header[13]]) {
            ETHERTYPE_ARP => self.input_arp(link, payload),
            ETHERTYPE_IPV4 => self.input_v4(link, payload, tcp),
            ETHERTYPE_IPV6 => self.input_v6(link, payload, tcp),
            _ => Err(DropReason::Filtered),
        }
    }

    /// Link-layer address of a neighbour. When it is not known, asks for it,
    /// at most once a second, and returns `None`: the caller tries again later.
    fn resolve(&mut self, target: IpAddress) -> Option<MacAddress> {
        let (mac, learned_ms) = match target {
            IpAddress::V4(ip) => self.v4.neighbour(ip),
            IpAddress::V6(ip) => self.v6.neighbour(ip),
        }
        .unwrap_or((MacAddress::BROADCAST, 0));
        if mac.is_unicast() && self.now_ms.saturating_sub(learned_ms) < NEIGHBOUR_TTL_MS {
            return Some(mac);
        }

        let now = self.now_ms;
        let asked = |slot: &Option<Resolving>| slot.map_or(0, |r| r.asked_ms);
        let same = self
            .resolving
            .iter()
            .position(|slot| slot.is_some_and(|r| r.target == target));
        if let Some(index) = same {
            if now.saturating_sub(asked(&self.resolving[index])) < RESOLVE_PAUSE_MS {
                return None;
            }
        }
        let index = same.or_else(|| self.resolving.iter().position(Option::is_none));
        let index = index.unwrap_or_else(|| {
            let oldest = self.resolving.iter().enumerate();
            oldest.min_by_key(|(_, s)| asked(s)).map_or(0, |(i, _)| i)
        });
        self.resolving[index] = Some(Resolving {
            target,
            asked_ms: now,
        });
        match target {
            IpAddress::V4(ip) => self.send_arp_request(ip),
            IpAddress::V6(ip) => self.send_neighbour_solicitation(ip),
        }
        None
    }

    /// Whether we asked for `target` a moment ago. Forgets the question.
    fn was_resolving(&mut self, target: IpAddress) -> bool {
        self.resolving
            .iter_mut()
            .find(|slot| slot.is_some_and(|r| r.target == target))
            .and_then(Option::take)
            .is_some()
    }

    /// Stop expecting answers to questions asked long ago. Called only when
    /// all frames that had arrived have been read: between two polls that are
    /// far apart an answer can wait longer than it is valid for.
    fn forget_old_questions(&mut self) {
        for slot in &mut self.resolving {
            slot.take_if(|r| self.now_ms.saturating_sub(r.asked_ms) > RESOLVE_VALID_MS);
        }
    }

    /// The next pseudo-random number (xorshift64). Not for keys.
    fn next_random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }
}

fn neighbour_limit() -> StationLimit {
    StationLimit::new(
        RateLimit::new(NEIGHBOUR_PER_SEC, NEIGHBOUR_BURST),
        RateLimit::new(STATION_PER_SEC, STATION_BURST),
    )
}

/// Whether `mac` can be the address of one station.
fn is_station(mac: &MacAddress) -> bool {
    mac.is_unicast() && mac.as_bytes() != &[0; 6]
}
