// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Where the interface layer and TCP meet.
//!
//! The interface checks that a segment is for us, for a port we listen on, and
//! has a right checksum; connections, order and retransmission are the
//! [`TcpService`]'s business. In the other direction the service hands a
//! finished segment to a [`SegmentSink`] and keeps its own copy for sending
//! again: a segment that could not go out now is simply lost, as on the wire.

use crate::ipv4::{self, PROTOCOL_TCP};
use crate::ipv6::{self, Ipv6Header};
use crate::tcp::MAX_MTU;

use super::queue::Kind;
use super::{IpAddress, Stack, MAX_POLLS_BEHIND};

/// Longest TCP segment, header included, over IPv4.
pub const MAX_SEGMENT_V4: usize = 1480;
/// Longest TCP segment, header included, over IPv6.
pub const MAX_SEGMENT_V6: usize = 1460;

// A connection never makes a longer segment than these, whatever its settings.
const _: () = assert!(
    MAX_SEGMENT_V4 == MAX_MTU as usize - ipv4::HEADER_MIN_LEN
        && MAX_SEGMENT_V6 == MAX_MTU as usize - Ipv6Header::HEADER_LEN
);

/// Shortest TCP header, and the place of the checksum in it.
const TCP_HEADER_LEN: usize = 20;
const TCP_CHECKSUM: core::ops::Range<usize> = 16..18;

/// A received TCP segment. The checksum has been verified and the destination
/// port is one we listen on. The header is at least 20 bytes long, but nothing
/// else in it has been looked at, its data offset included.
#[derive(Debug, Clone, Copy)]
pub struct TcpSegment<'a> {
    /// The peer.
    pub src: IpAddress,
    /// The address of ours it was sent to.
    pub dst: IpAddress,
    /// TCP header and data, without padding.
    pub bytes: &'a [u8],
}

/// The TCP side of the hand-off.
pub trait TcpService {
    /// Take one received segment. Called at most
    /// [`RX_BUDGET`](super::RX_BUDGET) times per poll.
    fn segment(&mut self, now_ms: u64, segment: &TcpSegment<'_>, out: &mut dyn SegmentSink);

    /// Run timers and send what is due. Called once per poll, also while the
    /// link is down, after the received segments. Must return after a bounded
    /// amount of work.
    fn poll(&mut self, now_ms: u64, out: &mut dyn SegmentSink);
}

/// Where a [`TcpService`] sends its segments.
pub trait SegmentSink {
    /// Queue one segment (TCP header and data) from our address `src` to
    /// `dst`. The checksum field is filled in here, whatever it holds.
    ///
    /// # Errors
    ///
    /// The segment was not queued; see [`SendError`] for what may help.
    fn send(&mut self, src: IpAddress, dst: IpAddress, segment: &[u8]) -> Result<(), SendError>;

    /// Whether the queue would take a segment now. Ask before building one.
    fn has_room(&self) -> bool;

    /// Whether `address` is one of ours and in use.
    fn is_ours(&self, address: IpAddress) -> bool;

    /// Whether received frames may be waiting that this poll did not get to.
    /// One of them may be what a peer is about to be given up for, so time
    /// limits should wait. True only for a few polls in a row: under a lasting
    /// flood the limits count again.
    fn is_behind(&self) -> bool;
}

/// Why a segment was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// The link is down. Try later.
    LinkDown,
    /// The queue is full. Try on the next poll.
    QueueFull,
    /// The neighbour's link-layer address is being asked for. Try later.
    Resolving,
    /// `src` is not, or no longer, an address of ours. Give the connection up.
    NotOurAddress,
    /// There is no way to `dst` from here. Give the connection up.
    NoRoute,
    /// Shorter than a TCP header, or longer than fits into one frame.
    BadLength,
}

/// A [`TcpService`] for an interface without TCP.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTcp;

impl TcpService for NoTcp {
    fn segment(&mut self, _: u64, _: &TcpSegment<'_>, _: &mut dyn SegmentSink) {}
    fn poll(&mut self, _: u64, _: &mut dyn SegmentSink) {}
}

/// Source and destination port of a TCP segment, if it has a whole header.
pub(super) fn ports(segment: &[u8]) -> Option<(u16, u16)> {
    if segment.len() < TCP_HEADER_LEN {
        return None;
    }
    Some((
        u16::from_be_bytes([segment[0], segment[1]]),
        u16::from_be_bytes([segment[2], segment[3]]),
    ))
}

pub(super) struct StackSink<'a> {
    pub(super) stack: &'a mut Stack,
}

impl SegmentSink for StackSink<'_> {
    fn send(&mut self, src: IpAddress, dst: IpAddress, segment: &[u8]) -> Result<(), SendError> {
        let stack = &mut *self.stack;
        if !stack.link_up {
            return Err(SendError::LinkDown);
        }
        let max = match dst {
            IpAddress::V4(_) => MAX_SEGMENT_V4,
            IpAddress::V6(_) => MAX_SEGMENT_V6,
        };
        if segment.len() < TCP_HEADER_LEN || segment.len() > max {
            return Err(SendError::BadLength);
        }
        let next_hop = match (src, dst) {
            (IpAddress::V4(src), IpAddress::V4(dst)) => match stack.v4.config {
                Some(config) if config.addr == src => {
                    IpAddress::V4(config.next_hop(dst).ok_or(SendError::NoRoute)?)
                }
                _ => return Err(SendError::NotOurAddress),
            },
            (IpAddress::V6(src), IpAddress::V6(dst)) => {
                if stack.v6.ready_addr() != Some(src) {
                    return Err(SendError::NotOurAddress);
                }
                if !dst.is_link_local() {
                    return Err(SendError::NoRoute);
                }
                IpAddress::V6(dst)
            }
            _ => return Err(SendError::NoRoute),
        };
        if !stack.tx.has_room(Kind::Tcp) {
            return Err(SendError::QueueFull);
        }
        let mac = stack.resolve(next_hop).ok_or(SendError::Resolving)?;

        let len = segment.len();
        let packet = match (src, dst) {
            (IpAddress::V4(src), IpAddress::V4(dst)) => {
                stack.packet_v4(Kind::Tcp, mac, src, dst, PROTOCOL_TCP, len)
            }
            (IpAddress::V6(src), IpAddress::V6(dst)) => stack.packet_v6(
                Kind::Tcp,
                mac,
                src,
                dst,
                Ipv6Header::NEXT_HEADER_TCP,
                64,
                len,
            ),
            _ => None,
        };
        let packet = packet.ok_or(SendError::QueueFull)?;
        packet.copy_from_slice(segment);
        packet[TCP_CHECKSUM].fill(0);
        let sum = match (src, dst) {
            (IpAddress::V4(src), IpAddress::V4(dst)) => {
                ipv4::upper_layer_checksum(src, dst, PROTOCOL_TCP, packet)
            }
            (IpAddress::V6(src), IpAddress::V6(dst)) => {
                ipv6::upper_layer_checksum(&src, &dst, Ipv6Header::NEXT_HEADER_TCP, packet)
            }
            _ => 0,
        };
        packet[TCP_CHECKSUM].copy_from_slice(&sum.to_be_bytes());
        Ok(())
    }

    fn has_room(&self) -> bool {
        self.stack.link_up && self.stack.tx.has_room(Kind::Tcp)
    }

    fn is_ours(&self, address: IpAddress) -> bool {
        match address {
            IpAddress::V4(a) => self.stack.v4.config.is_some_and(|c| c.addr == a),
            IpAddress::V6(a) => self.stack.v6.ready_addr() == Some(a),
        }
    }

    fn is_behind(&self) -> bool {
        (1..=MAX_POLLS_BEHIND).contains(&self.stack.polls_behind)
    }
}
