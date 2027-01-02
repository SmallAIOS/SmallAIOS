// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One listening port with a fixed number of connection slots.

use alloc::vec::Vec;

use super::budget::AnswerBudget;
use super::connection::{TcpConfig, TcpConnection};
use super::segment::{
    write_segment, Fields, IpAddress, Outgoing, Segment, TcpEndpoint, MAX_HEADER_LEN,
};
use super::seq::SequenceSource;
use super::{TcpFlags, TcpState};
use crate::NetError;

/// Refusals of stray segments that wait for sending at once. More are dropped.
const MAX_REFUSALS: usize = 4;

/// Names an accepted connection. It stops working when the connection ends,
/// even if the slot is used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionId {
    slot: usize,
    generation: u64,
}

impl ConnectionId {
    /// Number of the slot, below [`TcpListener::slots`]. Two connections that
    /// are open together have different slots.
    pub fn slot(&self) -> usize {
        self.slot
    }
}

/// What a listener has counted since it was created.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListenerCounters {
    /// Connections that were opened completely.
    pub accepted: u64,
    /// Connection requests dropped because every slot was taken.
    pub no_slot: u64,
    /// Segments ignored: damaged, for no connection, or outside the window.
    pub dropped: u64,
    /// Connections ended by a time limit.
    pub timed_out: u64,
    /// Connections ended by [`TcpListener::give_up`].
    pub given_up: u64,
}

struct Slot {
    connection: TcpConnection,
    generation: u64,
    accepted: bool,
}

/// A reset for a segment that belongs to no connection.
#[derive(Clone, Copy)]
struct Refusal {
    local: TcpEndpoint,
    remote: TcpEndpoint,
    seq: u32,
}

/// A listening TCP port.
///
/// All memory is allocated in [`new`](Self::new). When every slot is taken, a
/// further request is dropped without an answer: its sender tries again by
/// itself, and open connections are not disturbed.
pub struct TcpListener {
    port: u16,
    numbers: SequenceSource,
    slots: Vec<Slot>,
    refusals: [Option<Refusal>; MAX_REFUSALS],
    /// Limits the refusals per second.
    answers: AnswerBudget,
    /// Slot that may send next, so that no connection keeps others waiting.
    turn: usize,
    /// The timers stand still.
    hold: bool,
    counters: ListenerCounters,
}

impl TcpListener {
    /// Listen on `port` with room for `slots` connections.
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if `slots` is zero or `config` has a size
    /// that cannot work.
    pub fn new(
        port: u16,
        slots: usize,
        config: TcpConfig,
        numbers: SequenceSource,
    ) -> Result<Self, NetError> {
        if slots == 0 {
            return Err(NetError::BufferTooSmall);
        }
        let slots = (0..slots)
            .map(|_| {
                Ok(Slot {
                    connection: TcpConnection::new(config)?,
                    generation: 0,
                    accepted: false,
                })
            })
            .collect::<Result<_, NetError>>()?;
        Ok(Self {
            port,
            numbers,
            slots,
            refusals: [None; MAX_REFUSALS],
            answers: AnswerBudget::default(),
            turn: 0,
            hold: false,
            counters: ListenerCounters::default(),
        })
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Number of connection slots.
    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// What has been counted so far.
    pub fn counters(&self) -> ListenerCounters {
        self.counters
    }

    /// Process a TCP segment (no IP header) received from `source` for
    /// `destination`, which has to be one of our addresses.
    ///
    /// # Errors
    ///
    /// The reason why the segment was ignored; it is counted.
    /// [`NetError::NotFound`] means the segment is for another port.
    pub fn on_segment(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        bytes: &[u8],
    ) -> Result<(), NetError> {
        let result = self.dispatch(now_ms, source, destination, bytes);
        if result.is_err() {
            self.counters.dropped += 1;
        }
        result
    }

    fn dispatch(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        bytes: &[u8],
    ) -> Result<(), NetError> {
        let segment = Segment::parse(source, destination, bytes)?;
        if segment.header.dst_port != self.port {
            return Err(NetError::NotFound);
        }
        let local = TcpEndpoint {
            address: destination,
            port: self.port,
        };
        let remote = TcpEndpoint {
            address: source,
            port: segment.header.src_port,
        };
        let opens = segment.header.flags & OPENING_FLAGS == TcpFlags::SYN;
        let known = self.slots.iter().position(|slot| {
            slot.connection.state() != TcpState::Closed
                && slot.connection.remote() == remote
                && slot.connection.local() == local
        });
        match known {
            Some(index) if opens && self.slots[index].connection.can_reopen(&segment) => {
                self.open(now_ms, index, local, remote, &segment)
            }
            Some(index) => self.deliver(now_ms, index, &segment),
            None if opens => {
                if !source.is_single_host() || remote.port == 0 {
                    return Err(NetError::InvalidAddress);
                }
                let Some(index) = self.free_slot() else {
                    self.counters.no_slot += 1;
                    return Err(NetError::TableFull);
                };
                self.open(now_ms, index, local, remote, &segment)
            }
            None => {
                self.refuse(now_ms, local, remote, &segment);
                Err(NetError::NotFound)
            }
        }
    }

    fn deliver(
        &mut self,
        now_ms: u64,
        index: usize,
        segment: &Segment<'_>,
    ) -> Result<(), NetError> {
        let connection = &mut self.slots[index].connection;
        let opening = connection.state() == TcpState::SynReceived;
        let result = connection.process(now_ms, segment);
        if opening && !matches!(connection.state(), TcpState::SynReceived | TcpState::Closed) {
            self.counters.accepted += 1;
        }
        result
    }

    /// An unused slot, or else the one whose connection has been finished for
    /// longest.
    fn free_slot(&self) -> Option<usize> {
        let unused = self.slots.iter().position(|s| s.connection.is_unused());
        unused.or_else(|| {
            (0..self.slots.len())
                .filter_map(|i| Some((self.slots[i].connection.finished_at()?, i)))
                .min()
                .map(|(_, i)| i)
        })
    }

    fn open(
        &mut self,
        now_ms: u64,
        index: usize,
        local: TcpEndpoint,
        remote: TcpEndpoint,
        syn: &Segment<'_>,
    ) -> Result<(), NetError> {
        let slot = &mut self.slots[index];
        slot.connection
            .open_from_syn(now_ms, &self.numbers, local, remote, syn)?;
        slot.generation += 1;
        slot.accepted = false;
        Ok(())
    }

    /// Tell the sender of a stray segment that there is no such connection.
    /// A reset is never answered, and without an acknowledgement number there
    /// is nothing worth answering.
    fn refuse(
        &mut self,
        now_ms: u64,
        local: TcpEndpoint,
        remote: TcpEndpoint,
        segment: &Segment<'_>,
    ) {
        if segment.has(TcpFlags::RST)
            || !segment.has(TcpFlags::ACK)
            || !remote.address.is_single_host()
        {
            return;
        }
        let Some(free) = self.refusals.iter_mut().find(|r| r.is_none()) else {
            return;
        };
        if self.answers.take(now_ms) {
            *free = Some(Refusal {
                local,
                remote,
                seq: segment.header.ack_num,
            });
        }
    }

    /// The next connection that has been opened and not yet handed out.
    pub fn accept(&mut self) -> Option<ConnectionId> {
        let slot = self
            .slots
            .iter()
            .position(|s| !s.accepted && s.connection.state().is_connected())?;
        self.slots[slot].accepted = true;
        Some(ConnectionId {
            slot,
            generation: self.slots[slot].generation,
        })
    }

    /// The connection `id` names, or `None` once it has ended: it is closed
    /// and no received data is left to read.
    pub fn connection(&mut self, id: ConnectionId) -> Option<&mut TcpConnection> {
        let slot = self.slots.get_mut(id.slot)?;
        (slot.generation == id.generation && !slot.connection.has_ended())
            .then_some(&mut slot.connection)
    }

    /// End every connection between these two addresses without telling the
    /// peer: our address is gone, or there is no way to the peer.
    pub fn give_up(&mut self, local: IpAddress, remote: IpAddress) {
        for slot in &mut self.slots {
            let connection = &mut slot.connection;
            if connection.state() != TcpState::Closed
                && connection.local().address == local
                && connection.remote().address == remote
            {
                connection.give_up();
                self.counters.given_up += 1;
            }
        }
    }

    /// Let the timers of all connections stand still, or run again. For a
    /// caller that knows of received segments it has not handed over yet: one
    /// of them may be just what a time limit waits for. Limits that pass
    /// meanwhile take effect afterwards, unless such a segment came.
    pub fn hold_timers(&mut self, hold: bool) {
        self.hold = hold;
    }

    /// Whether the timers stand still.
    pub fn timers_held(&self) -> bool {
        self.hold
    }

    /// Run the timers of all connections. [`poll_transmit`](Self::poll_transmit)
    /// does this too; call it directly only while nothing can be sent, as
    /// when the link is down.
    pub fn on_tick(&mut self, now_ms: u64) {
        if self.hold {
            return;
        }
        for slot in &mut self.slots {
            if slot.connection.on_tick(now_ms) {
                self.counters.timed_out += 1;
            }
        }
    }

    /// Run the timers and write the next segment that is due into `out`. Call
    /// it until it returns `None` or the device is busy; connections take
    /// turns.
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if `out` has no room for headers and one
    /// byte; nothing is lost then.
    pub fn poll_transmit(
        &mut self,
        now_ms: u64,
        out: &mut [u8],
    ) -> Result<Option<Outgoing>, NetError> {
        if out.len() <= MAX_HEADER_LEN {
            return Err(NetError::BufferTooSmall);
        }
        self.on_tick(now_ms);
        if let Some(refusal) = self.refusals.iter_mut().find_map(Option::take) {
            let fields = Fields {
                seq: refusal.seq,
                flags: TcpFlags::RST,
                ..Fields::default()
            };
            return write_segment(out, refusal.local, refusal.remote, fields, 0, |_| {}).map(Some);
        }
        for _ in 0..self.slots.len() {
            let index = self.turn;
            self.turn = (index + 1) % self.slots.len();
            let sent = self.slots[index].connection.transmit(now_ms, out)?;
            if sent.is_some() {
                return Ok(sent);
            }
        }
        Ok(None)
    }
}

/// The flags that decide whether a segment asks for a new connection.
const OPENING_FLAGS: u8 = TcpFlags::SYN | TcpFlags::ACK | TcpFlags::RST | TcpFlags::FIN;
