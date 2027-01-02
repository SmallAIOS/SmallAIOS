// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! ARP, IPv4 and ICMP echo.

use crate::arp::{self, ArpOperation, ArpPacket, ArpTable};
use crate::dhcp;
use crate::ethernet::{MacAddress, ETHERTYPE_ARP, ETHERTYPE_IPV4};
use crate::firewall::Protocol;
use crate::icmp::{icmp_checksum, IcmpType};
use crate::ipv4::{
    upper_layer_checksum, Ipv4Addr, Ipv4Header, HEADER_MIN_LEN, PROTOCOL_ICMP, PROTOCOL_TCP,
    PROTOCOL_UDP,
};
use crate::udp::UdpHeader;

use super::queue::Kind;
use super::tcp_port::{self, StackSink, TcpSegment, TcpService};
use super::{
    is_station, DropReason, IpAddress, LinkDst, LinkInfo, NetEvent, Stack, NEIGHBOUR_TTL_MS,
};

/// Length of an echo header: type, code, checksum, identifier, sequence.
pub(super) const ECHO_HEADER_LEN: usize = 8;

/// Where our address stands in an IPv4 header and in an ARP packet we send.
const IPV4_SOURCE: usize = 12;
const ARP_SENDER: usize = 14;

/// An IPv4 address with its network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Config {
    /// Our address.
    pub addr: Ipv4Addr,
    /// Length of the network part in bits, 1 to 32.
    pub prefix_len: u8,
    /// Router for addresses outside the network, if there is one.
    pub gateway: Option<Ipv4Addr>,
}

impl Ipv4Config {
    /// Whether a host can have this address in this network, and reach the
    /// gateway if one is given.
    pub fn is_usable(&self) -> bool {
        (1..=32).contains(&self.prefix_len)
            && is_host(self.addr)
            && self.is_host_here(self.addr)
            && self.gateway.is_none_or(|g| {
                is_host(g) && g != self.addr && self.is_on_link(g) && self.is_host_here(g)
            })
    }

    /// Whether `other` is in our network.
    pub fn is_on_link(&self, other: Ipv4Addr) -> bool {
        (bits(self.addr) ^ bits(other)) & !self.host_mask() == 0
    }

    /// The address to hand a packet for `dst` to. `None` if it cannot be
    /// reached.
    pub(super) fn next_hop(&self, dst: Ipv4Addr) -> Option<Ipv4Addr> {
        if !is_host(dst) || dst == self.addr {
            None
        } else if self.is_on_link(dst) {
            self.is_host_here(dst).then_some(dst)
        } else {
            self.gateway
        }
    }

    fn host_mask(&self) -> u32 {
        u32::MAX
            .checked_shr(u32::from(self.prefix_len))
            .unwrap_or(0)
    }

    /// Whether the host part of `addr` is neither all zeros (the network) nor
    /// all ones (its broadcast address). Networks of one or two addresses have
    /// no such special addresses.
    fn is_host_here(&self, addr: Ipv4Addr) -> bool {
        let host = bits(addr) & self.host_mask();
        self.prefix_len >= 31 || (host != 0 && host != self.host_mask())
    }
}

fn bits(addr: Ipv4Addr) -> u32 {
    u32::from_be_bytes(*addr.as_bytes())
}

/// Whether `addr` can belong to one host somewhere: not 0/8 or 127/8, not
/// multicast, not reserved, not the limited broadcast address.
pub(super) fn is_host(addr: Ipv4Addr) -> bool {
    !matches!(addr.as_bytes()[0], 0 | 127 | 224..=255)
}

pub(super) struct V4 {
    pub(super) config: Option<Ipv4Config>,
    arp: ArpTable,
}

impl V4 {
    pub(super) fn new(config: Option<Ipv4Config>) -> Self {
        V4 {
            config,
            arp: ArpTable::new(),
        }
    }

    pub(super) fn neighbour(&self, ip: Ipv4Addr) -> Option<(MacAddress, u64)> {
        self.arp.entry(ip.as_bytes()).map(|e| (e.mac, e.timestamp))
    }

    /// Note a neighbour's address from ARP itself.
    fn learn(&mut self, ip: Ipv4Addr, mac: MacAddress, now_ms: u64) {
        let on_link = |c: Ipv4Config| c.is_on_link(ip) && c.is_host_here(ip) && ip != c.addr;
        if is_host(ip) && self.config.is_some_and(on_link) {
            self.arp
                .insert_or_replace_oldest(*ip.as_bytes(), mac, now_ms);
        }
    }

    /// Note a neighbour's address from a packet it sent. Weaker evidence than
    /// ARP: it confirms or fills in, and never replaces an entry in use.
    fn learn_from_packet(&mut self, ip: Ipv4Addr, mac: MacAddress, now_ms: u64) {
        let in_use = |(known, at): (MacAddress, u64)| {
            known != mac && now_ms.saturating_sub(at) < NEIGHBOUR_TTL_MS
        };
        if !self.neighbour(ip).is_some_and(in_use) {
            self.learn(ip, mac, now_ms);
        }
    }
}

impl Stack {
    /// Change the address, and say so. What was learned belongs to the old
    /// network, and what waits to be sent from the old address is withdrawn.
    pub(super) fn set_ipv4(&mut self, config: Option<Ipv4Config>) {
        if config == self.v4.config {
            return;
        }
        if let Some(old) = self.v4.config {
            let old = old.addr;
            self.tx
                .withdraw(ETHERTYPE_IPV4, IPV4_SOURCE, old.as_bytes());
            self.tx.withdraw(ETHERTYPE_ARP, ARP_SENDER, old.as_bytes());
        }
        self.events.push(match config {
            Some(_) => NetEvent::Ipv4Ready,
            None => NetEvent::Ipv4Lost,
        });
        self.v4 = V4::new(config);
    }

    pub(super) fn input_arp(&mut self, link: LinkInfo, payload: &[u8]) -> Result<(), DropReason> {
        if link.dst == LinkDst::Multicast {
            return Err(DropReason::NotForUs);
        }
        let packet = ArpPacket::parse(payload)?;
        if link.src == self.mac || packet.sender_hw == self.mac || !is_station(&packet.sender_hw) {
            return Err(DropReason::BadSource);
        }
        let Some(config) = self.v4.config else {
            return Err(DropReason::AddressNotReady);
        };
        let ours = *config.addr.as_bytes();
        if packet.sender_ip == ours {
            return Err(DropReason::AddressConflict);
        }
        if packet.target_ip != ours {
            return Err(DropReason::NotForUs);
        }
        let sender = Ipv4Addr::from_bytes(&packet.sender_ip)?;
        match packet.operation {
            ArpOperation::Request => {
                if !self.arp_limit.allow(self.now_ms, link.src) {
                    return Err(DropReason::RateLimited);
                }
                self.v4.learn(sender, packet.sender_hw, self.now_ms);
                let reply = arp::create_reply(self.mac, ours, packet.sender_hw, packet.sender_ip);
                self.send_arp(packet.sender_hw, &reply)
                    .ok_or(DropReason::QueueFull)
            }
            ArpOperation::Reply => {
                if !self.was_resolving(IpAddress::V4(sender)) {
                    return Err(DropReason::Unexpected);
                }
                self.v4.learn(sender, packet.sender_hw, self.now_ms);
                Ok(())
            }
        }
    }

    pub(super) fn send_arp_request(&mut self, target: Ipv4Addr) {
        if let Some(config) = self.v4.config {
            let request =
                arp::create_request(self.mac, *config.addr.as_bytes(), *target.as_bytes());
            // If the queue is full the question is repeated a second later.
            let _ = self.send_arp(MacAddress::BROADCAST, &request);
        }
    }

    fn send_arp(&mut self, dst: MacAddress, packet: &ArpPacket) -> Option<()> {
        let bytes = packet.serialize();
        self.tx
            .push(Kind::Control, self.mac, dst, ETHERTYPE_ARP, bytes.len())?
            .copy_from_slice(&bytes);
        Some(())
    }

    pub(super) fn input_v4(
        &mut self,
        link: LinkInfo,
        packet: &[u8],
        tcp: &mut dyn TcpService,
    ) -> Result<(), DropReason> {
        let (header, payload) = Ipv4Header::parse(packet)?;
        let (src, dst) = (header.src_addr, header.dst_addr);
        let ours = self.v4.config.is_some_and(|c| c.addr == dst);
        let for_us = match link.dst {
            LinkDst::Us => ours || (self.v4.config.is_none() && is_host(dst)),
            LinkDst::Broadcast => dst.is_broadcast(),
            LinkDst::Multicast => false,
        };
        if !for_us {
            return Err(DropReason::NotForUs);
        }
        let not_a_peer = self
            .v4
            .config
            .is_some_and(|c| c.addr == src || (c.is_on_link(src) && !c.is_host_here(src)));
        if link.src == self.mac || !is_host(src) || not_a_peer {
            return Err(DropReason::BadSource);
        }
        // More fragments to come, or not the first one
        if header.flags & 0b001 != 0 || header.fragment_offset != 0 {
            return Err(DropReason::Fragment);
        }

        // Broadcasts, and packets while we have no address, can only be DHCP.
        match header.protocol {
            PROTOCOL_UDP => self.input_udp(src, dst, payload),
            PROTOCOL_ICMP if ours => self.input_echo_v4(link, src, dst, payload),
            PROTOCOL_TCP if ours => {
                let ports = tcp_port::ports(payload).ok_or(DropReason::BadLength)?;
                self.filter.check_v4(Protocol::Tcp, src, dst, Some(ports))?;
                // Nobody we could answer: not worth a connection slot.
                if self.v4.config.and_then(|c| c.next_hop(src)).is_none() {
                    return Err(DropReason::BadSource);
                }
                if upper_layer_checksum(src, dst, PROTOCOL_TCP, payload) != 0 {
                    return Err(DropReason::BadChecksum);
                }
                self.v4.learn_from_packet(src, link.src, self.now_ms);
                let segment = TcpSegment {
                    src: IpAddress::V4(src),
                    dst: IpAddress::V4(dst),
                    bytes: payload,
                };
                tcp.segment(self.now_ms, &segment, &mut StackSink { stack: self });
                Ok(())
            }
            _ => self.filter.check_v4(Protocol::Any, src, dst, None),
        }
    }

    fn input_udp(
        &mut self,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        datagram: &[u8],
    ) -> Result<(), DropReason> {
        let (udp, payload) = UdpHeader::parse(datagram)?;
        let ports = (udp.src_port, udp.dst_port);
        self.filter.check_v4(Protocol::Udp, src, dst, Some(ports))?;
        // Zero means that the sender did not compute one (RFC 768).
        let covered = &datagram[..usize::from(udp.length)];
        if udp.checksum != 0 && upper_layer_checksum(src, dst, PROTOCOL_UDP, covered) != 0 {
            return Err(DropReason::BadChecksum);
        }
        // The filter lets in nothing but replies to our DHCP client.
        self.input_lease(payload)
    }

    /// Queue a UDP datagram of `len` data bytes; `fill` writes them.
    pub(super) fn send_dhcp_datagram(
        &mut self,
        mac: MacAddress,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        len: usize,
        fill: impl FnOnce(&mut [u8]),
    ) -> Option<()> {
        let udp_len = crate::udp::HEADER_LEN + len;
        let header = UdpHeader {
            src_port: dhcp::CLIENT_PORT,
            dst_port: dhcp::SERVER_PORT,
            length: u16::try_from(udp_len).ok()?,
            checksum: 0,
        };
        let packet = self.packet_v4(Kind::Control, mac, src, dst, PROTOCOL_UDP, udp_len)?;
        let (head, data) = packet.split_at_mut(crate::udp::HEADER_LEN);
        head.copy_from_slice(&header.serialize());
        fill(data);
        // A sum of zero is sent as all ones; zero would mean "none".
        let sum = match upper_layer_checksum(src, dst, PROTOCOL_UDP, packet) {
            0 => 0xFFFF,
            sum => sum,
        };
        packet[6..8].copy_from_slice(&sum.to_be_bytes());
        Some(())
    }

    fn input_echo_v4(
        &mut self,
        link: LinkInfo,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        message: &[u8],
    ) -> Result<(), DropReason> {
        self.filter.check_v4(Protocol::Icmp, src, dst, None)?;
        if message.len() < ECHO_HEADER_LEN {
            return Err(DropReason::BadLength);
        }
        if icmp_checksum(message) != 0 {
            return Err(DropReason::BadChecksum);
        }
        if message[0] != IcmpType::EchoRequest as u8 || message[1] != 0 {
            return Err(DropReason::Filtered);
        }
        if !self.echo_limit.allow(self.now_ms) {
            return Err(DropReason::RateLimited);
        }
        // Back the way it came: no address resolution, so nothing to wait for.
        let reply = self
            .packet_v4(Kind::Echo, link.src, dst, src, PROTOCOL_ICMP, message.len())
            .ok_or(DropReason::QueueFull)?;
        reply.copy_from_slice(message);
        reply[0] = IcmpType::EchoReply as u8;
        reply[2..4].fill(0);
        let sum = icmp_checksum(reply);
        reply[2..4].copy_from_slice(&sum.to_be_bytes());
        Ok(())
    }

    /// Queue an IPv4 packet and return its payload to fill in, all zero.
    pub(super) fn packet_v4(
        &mut self,
        kind: Kind,
        mac: MacAddress,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        protocol: u8,
        payload_len: usize,
    ) -> Option<&mut [u8]> {
        let total = HEADER_MIN_LEN + payload_len;
        let header = Ipv4Header {
            version: 4,
            ihl: 5,
            dscp: 0,
            total_length: u16::try_from(total).ok()?,
            // Never fragmented, so it needs no identification (RFC 6864).
            identification: 0,
            flags: 0b010,
            fragment_offset: 0,
            ttl: 64,
            protocol,
            checksum: 0,
            src_addr: src,
            dst_addr: dst,
        };
        let packet = self.tx.push(kind, self.mac, mac, ETHERTYPE_IPV4, total)?;
        let (head, payload) = packet.split_at_mut(HEADER_MIN_LEN);
        head.copy_from_slice(&header.serialize());
        Some(payload)
    }
}
