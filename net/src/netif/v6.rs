// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! IPv6: the link-local address, its duplicate check, neighbour discovery and
//! ICMPv6 echo.
//!
//! Not done: joining our solicited-node group with a multicast listener report
//! (RFC 3810). A switch that forwards multicast only to ports that joined may
//! then not pass neighbour solicitations on to us. The all-nodes group is
//! passed to every port by all switches.

use crate::ethernet::{MacAddress, ETHERTYPE_IPV6};
use crate::firewall::Protocol;
use crate::icmp::Icmpv6Type;
use crate::ipv6::{upper_layer_checksum, Ipv6Addr, Ipv6Header};
use crate::ndp::{self, NeighborState, NeighborTable};

use super::queue::Kind;
use super::tcp_port::{self, StackSink, TcpSegment, TcpService};
use super::v4::ECHO_HEADER_LEN;
use super::{
    is_station, DropReason, IpAddress, LinkDst, LinkInfo, NetEvent, Stack, NEIGHBOUR_TTL_MS,
};

/// Questions sent in the duplicate check, and the wait after each has gone to
/// the device (RFC 4862 asks for at least one, with one second).
const PROBES: u8 = 2;
const PROBE_WAIT_MS: u64 = 1_000;

/// Hop limit of neighbour discovery. A router lowers it, so a packet that
/// still has it was sent on this link (RFC 4861 section 3.1).
const ON_LINK_HOP_LIMIT: u8 = 255;

/// Where our address stands in an IPv6 header we send.
const IPV6_SOURCE: usize = 8;

/// State of our link-local address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipv6State {
    /// The link has not been up yet, or went down during the first check.
    Waiting,
    /// Asking for the first time whether a neighbour uses the address. Not
    /// used yet.
    Checking,
    /// In use. Checked again each time the link comes up.
    Ready,
    /// A neighbour uses it. Not used until the next start.
    InUse,
}

/// The duplicate check. It is made each time the link comes up, since the
/// cable may then end in another network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// For the link.
    Waiting,
    Checking {
        /// Questions still to be asked.
        left: u8,
        probe: Probe,
    },
    Done,
    /// A neighbour has the address.
    InUse,
}

/// Where the current question of the duplicate check is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// Not in our queue; the next one is due at this time.
    Due(u64),
    /// In our queue, with this mark.
    Queued(u64),
}

pub(super) struct V6 {
    pub(super) addr: Ipv6Addr,
    /// Group that solicitations for our address are sent to.
    solicited: Ipv6Addr,
    check: Check,
    /// The address has passed a check, and no neighbour has claimed it since.
    usable: bool,
    neighbours: NeighborTable,
}

impl V6 {
    pub(super) fn new(mac: &MacAddress) -> Self {
        let addr = Ipv6Addr::link_local_from_mac(mac);
        V6 {
            addr,
            solicited: Ipv6Addr::solicited_node_multicast(&addr),
            check: Check::Waiting,
            usable: false,
            neighbours: NeighborTable::new(),
        }
    }

    pub(super) fn state(&self) -> Ipv6State {
        match self.check {
            _ if self.usable => Ipv6State::Ready,
            Check::InUse => Ipv6State::InUse,
            Check::Checking { .. } => Ipv6State::Checking,
            Check::Waiting | Check::Done => Ipv6State::Waiting,
        }
    }

    /// Our address, once it may be used.
    pub(super) fn ready_addr(&self) -> Option<Ipv6Addr> {
        self.usable.then_some(self.addr)
    }

    /// Whether `mac` belongs to a multicast group we are in.
    pub(super) fn listens_to(&self, mac: &MacAddress) -> bool {
        *mac == group_mac(&Ipv6Addr::ALL_NODES) || *mac == group_mac(&self.solicited)
    }

    pub(super) fn neighbour(&self, ip: Ipv6Addr) -> Option<(MacAddress, u64)> {
        self.neighbours.entry(&ip).map(|e| (e.mac, e.timestamp))
    }

    fn learn(&mut self, ip: Ipv6Addr, mac: MacAddress, now_ms: u64) {
        if ip.is_link_local() && ip != self.addr && is_station(&mac) {
            self.neighbours
                .insert(ip, mac, NeighborState::Reachable, now_ms);
        }
    }

    /// As for IPv4: a packet confirms or fills in, and replaces nothing.
    fn learn_from_packet(&mut self, ip: Ipv6Addr, mac: MacAddress, now_ms: u64) {
        let in_use = |(known, at): (MacAddress, u64)| {
            known != mac && now_ms.saturating_sub(at) < NEIGHBOUR_TTL_MS
        };
        if !self.neighbour(ip).is_some_and(in_use) {
            self.learn(ip, mac, now_ms);
        }
    }
}

/// Ethernet address of an IPv6 multicast group (RFC 2464 section 7).
fn group_mac(group: &Ipv6Addr) -> MacAddress {
    let g = group.as_bytes();
    MacAddress::new(0x33, 0x33, g[12], g[13], g[14], g[15])
}

impl Stack {
    /// The link went up or down. With the link the check starts from the
    /// beginning. An address in use stays in use meanwhile: after a short loss
    /// of the link connections go on.
    pub(super) fn link_changed_v6(&mut self) {
        if self.v6.check == Check::InUse {
            return;
        }
        self.v6.check = if self.link_up {
            Check::Checking {
                left: PROBES,
                probe: Probe::Due(self.now_ms),
            }
        } else {
            Check::Waiting
        };
    }

    /// Ask the next question of the duplicate check, or end it. `emptied` says
    /// that no received frame is waiting; one that is could be the objection.
    pub(super) fn run_duplicate_check(&mut self, emptied: bool) {
        let Check::Checking {
            left,
            probe: Probe::Due(due_ms),
        } = self.v6.check
        else {
            return;
        };
        if self.now_ms < due_ms {
            return;
        }
        if left == 0 {
            if emptied {
                self.v6.check = Check::Done;
                if !self.v6.usable {
                    self.v6.usable = true;
                    self.events.push(NetEvent::Ipv6Ready);
                }
            }
            return;
        }
        let (target, group) = (self.v6.addr, self.v6.solicited);
        let sent = ndp::create_neighbor_solicitation(&Ipv6Addr::UNSPECIFIED, &target, &self.mac)
            .ok()
            .and_then(|m| self.send_discovery(group_mac(&group), Ipv6Addr::UNSPECIFIED, group, &m));
        if sent.is_some() {
            self.v6.check = Check::Checking {
                left,
                probe: Probe::Queued(self.tx.mark()),
            };
        }
    }

    /// A frame has left our queue. If it was the question of the duplicate
    /// check, the wait for objections starts now. A question the device did
    /// not take has not been asked and is repeated after the same wait.
    pub(super) fn probe_may_have_left(&mut self, sent: bool) {
        if let Check::Checking {
            left,
            probe: Probe::Queued(mark),
        } = self.v6.check
        {
            if self.tx.has_left(mark) {
                self.v6.check = Check::Checking {
                    left: left - u8::from(sent),
                    probe: Probe::Due(self.now_ms + PROBE_WAIT_MS),
                };
            }
        }
    }

    pub(super) fn input_v6(
        &mut self,
        link: LinkInfo,
        packet: &[u8],
        tcp: &mut dyn TcpService,
    ) -> Result<(), DropReason> {
        let (header, payload) = Ipv6Header::parse(packet)?;
        let (src, dst) = (header.src_addr, header.dst_addr);
        let for_us = match link.dst {
            LinkDst::Us => {
                dst == self.v6.addr || dst == self.v6.solicited || dst == Ipv6Addr::ALL_NODES
            }
            LinkDst::Multicast => dst == self.v6.solicited || dst == Ipv6Addr::ALL_NODES,
            LinkDst::Broadcast => false,
        };
        if !for_us {
            return Err(DropReason::NotForUs);
        }
        if src.is_multicast() || src.is_loopback() {
            return Err(DropReason::BadSource);
        }
        match header.next_header {
            Ipv6Header::NEXT_HEADER_ICMPV6 => {
                self.filter.check_v6(Protocol::Icmpv6, None)?;
                if payload.len() < ECHO_HEADER_LEN {
                    return Err(DropReason::BadLength);
                }
                if upper_layer_checksum(&src, &dst, Ipv6Header::NEXT_HEADER_ICMPV6, payload) != 0 {
                    return Err(DropReason::BadChecksum);
                }
                match Icmpv6Type::from_u8(payload[0]) {
                    Some(Icmpv6Type::EchoRequest) if payload[1] == 0 => {
                        self.input_echo_v6(link, src, payload)
                    }
                    Some(Icmpv6Type::NeighborSolicitation) => {
                        self.input_solicitation(link, &header, payload)
                    }
                    Some(Icmpv6Type::NeighborAdvertisement) => {
                        self.input_advertisement(link, &header, payload)
                    }
                    // Router advertisements and redirects too: we take no
                    // configuration from the link besides DHCP.
                    _ => Err(DropReason::Filtered),
                }
            }
            Ipv6Header::NEXT_HEADER_TCP => {
                let ports = tcp_port::ports(payload).ok_or(DropReason::BadLength)?;
                self.filter.check_v6(Protocol::Tcp, Some(ports))?;
                if dst != self.v6.addr {
                    return Err(DropReason::NotForUs);
                }
                if self.v6.ready_addr().is_none() {
                    return Err(DropReason::AddressNotReady);
                }
                // We have no router, so nobody further away can be answered.
                if link.src == self.mac || !src.is_link_local() || src == dst {
                    return Err(DropReason::BadSource);
                }
                if upper_layer_checksum(&src, &dst, Ipv6Header::NEXT_HEADER_TCP, payload) != 0 {
                    return Err(DropReason::BadChecksum);
                }
                self.v6.learn_from_packet(src, link.src, self.now_ms);
                let segment = TcpSegment {
                    src: IpAddress::V6(src),
                    dst: IpAddress::V6(dst),
                    bytes: payload,
                };
                tcp.segment(self.now_ms, &segment, &mut StackSink { stack: self });
                Ok(())
            }
            // UDP, and every extension header
            _ => self.filter.check_v6(Protocol::Any, None),
        }
    }

    fn input_echo_v6(
        &mut self,
        link: LinkInfo,
        src: Ipv6Addr,
        message: &[u8],
    ) -> Result<(), DropReason> {
        let Some(ours) = self.v6.ready_addr() else {
            return Err(DropReason::AddressNotReady);
        };
        if link.src == self.mac || src.is_unspecified() || src == ours {
            return Err(DropReason::BadSource);
        }
        if !self.echo_limit.allow(self.now_ms) {
            return Err(DropReason::RateLimited);
        }
        let reply = self
            .packet_v6(
                Kind::Echo,
                link.src,
                ours,
                src,
                Ipv6Header::NEXT_HEADER_ICMPV6,
                64,
                message.len(),
            )
            .ok_or(DropReason::QueueFull)?;
        reply.copy_from_slice(message);
        reply[0] = Icmpv6Type::EchoReply as u8;
        reply[2..4].fill(0);
        let sum = upper_layer_checksum(&ours, &src, Ipv6Header::NEXT_HEADER_ICMPV6, reply);
        reply[2..4].copy_from_slice(&sum.to_be_bytes());
        Ok(())
    }

    /// A neighbour asks for an address (RFC 4861 section 7.2.3), or checks
    /// whether its own is free (RFC 4862 section 5.4.3).
    fn input_solicitation(
        &mut self,
        link: LinkInfo,
        header: &Ipv6Header,
        message: &[u8],
    ) -> Result<(), DropReason> {
        if header.hop_limit != ON_LINK_HOP_LIMIT {
            return Err(DropReason::BadHeader);
        }
        let question = ndp::parse_neighbor_solicitation(message)?;
        let asks_for_itself = header.src_addr.is_unspecified();
        // RFC 4861 section 7.1.1
        if asks_for_itself
            && (header.dst_addr != self.v6.solicited || question.link_layer.is_some())
        {
            return Err(DropReason::BadHeader);
        }
        if question.target != self.v6.addr {
            return Err(DropReason::NotForUs);
        }
        // Some devices and switches send our own multicasts back to us.
        if link.src == self.mac || header.src_addr == self.v6.addr {
            return Err(DropReason::BadSource);
        }
        if !self.v6.usable {
            if let (Check::Checking { .. }, true) = (self.v6.check, asks_for_itself) {
                // Both are checking the same address; neither may have it.
                self.address_in_use();
                return Err(DropReason::AddressConflict);
            }
            return Err(DropReason::AddressNotReady);
        }
        if !self.solicitation_limit.allow(self.now_ms, link.src) {
            return Err(DropReason::RateLimited);
        }

        let mac = question.link_layer.unwrap_or(link.src);
        if !is_station(&mac) {
            return Err(DropReason::BadSource);
        }
        let (mac, dst) = if asks_for_itself {
            (group_mac(&Ipv6Addr::ALL_NODES), Ipv6Addr::ALL_NODES)
        } else {
            self.v6.learn(header.src_addr, mac, self.now_ms);
            (mac, header.src_addr)
        };
        let ours = self.v6.addr;
        let answer = ndp::create_neighbor_advertisement(&ours, &dst, &self.mac, !asks_for_itself)?;
        self.send_discovery(mac, ours, dst, &answer)
            .ok_or(DropReason::QueueFull)
    }

    /// A neighbour says which link-layer address an address has.
    fn input_advertisement(
        &mut self,
        link: LinkInfo,
        header: &Ipv6Header,
        message: &[u8],
    ) -> Result<(), DropReason> {
        if header.hop_limit != ON_LINK_HOP_LIMIT || header.src_addr.is_unspecified() {
            return Err(DropReason::BadHeader);
        }
        let answer = ndp::parse_neighbor_advertisement(message)?;
        if answer.solicited && header.dst_addr.is_multicast() {
            return Err(DropReason::BadHeader);
        }
        if answer.target == self.v6.addr {
            // Our own advertisement, sent back to us. Before the address is
            // usable we send none, so then another station has our MAC address.
            if self.v6.usable && link.src == self.mac {
                return Err(DropReason::BadSource);
            }
            if let Check::Checking { .. } = self.v6.check {
                self.address_in_use();
            }
            return Err(DropReason::AddressConflict);
        }
        if link.src == self.mac {
            return Err(DropReason::BadSource);
        }
        let mac = answer.link_layer.ok_or(DropReason::BadHeader)?;
        if !is_station(&mac) {
            return Err(DropReason::BadSource);
        }
        if !self.was_resolving(IpAddress::V6(answer.target)) {
            return Err(DropReason::Unexpected);
        }
        self.v6.learn(answer.target, mac, self.now_ms);
        Ok(())
    }

    fn address_in_use(&mut self) {
        self.v6.check = Check::InUse;
        self.v6.usable = false;
        let ours = self.v6.addr;
        self.tx
            .withdraw(ETHERTYPE_IPV6, IPV6_SOURCE, ours.as_bytes());
        self.events.push(NetEvent::Ipv6InUse);
    }

    pub(super) fn send_neighbour_solicitation(&mut self, target: Ipv6Addr) {
        let Some(ours) = self.v6.ready_addr() else {
            return;
        };
        let group = Ipv6Addr::solicited_node_multicast(&target);
        if let Ok(message) = ndp::create_neighbor_solicitation(&ours, &target, &self.mac) {
            // If the queue is full the question is repeated a second later.
            let _ = self.send_discovery(group_mac(&group), ours, group, &message);
        }
    }

    fn send_discovery(
        &mut self,
        mac: MacAddress,
        src: Ipv6Addr,
        dst: Ipv6Addr,
        message: &[u8],
    ) -> Option<()> {
        self.packet_v6(
            Kind::Control,
            mac,
            src,
            dst,
            Ipv6Header::NEXT_HEADER_ICMPV6,
            ON_LINK_HOP_LIMIT,
            message.len(),
        )?
        .copy_from_slice(message);
        Some(())
    }

    /// Queue an IPv6 packet and return its payload to fill in, all zero.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn packet_v6(
        &mut self,
        kind: Kind,
        mac: MacAddress,
        src: Ipv6Addr,
        dst: Ipv6Addr,
        next_header: u8,
        hop_limit: u8,
        payload_len: usize,
    ) -> Option<&mut [u8]> {
        let header = Ipv6Header {
            version: 6,
            traffic_class: 0,
            flow_label: 0,
            payload_length: u16::try_from(payload_len).ok()?,
            next_header,
            hop_limit,
            src_addr: src,
            dst_addr: dst,
        };
        let total = Ipv6Header::HEADER_LEN + payload_len;
        let packet = self.tx.push(kind, self.mac, mac, ETHERTYPE_IPV6, total)?;
        let (head, payload) = packet.split_at_mut(Ipv6Header::HEADER_LEN);
        head.copy_from_slice(&header.serialize());
        Some(payload)
    }
}
