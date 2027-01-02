// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One TCP connection, after RFC 9293, with the checks of RFC 5961 against
//! segments forged by someone who cannot see the traffic.

use super::budget::AnswerBudget;
use super::buffer::{ReceiveBuffer, SendBuffer};
use super::segment::{write_segment, Fields, Outgoing, Segment, TcpEndpoint, MAX_HEADER_LEN};
use super::seq::{distance, SequenceSource};
use super::{TcpFlags, TcpHeader, TcpState};
use crate::NetError;

/// Smallest segment size a peer may ask for. Less would make us send more
/// header than data.
const MIN_PEER_MSS: u16 = 64;

/// Largest window that fits the header without window scaling.
const MAX_WINDOW: usize = u16::MAX as usize;

/// Largest IP packet in an Ethernet frame.
pub const MAX_MTU: u16 = 1500;

/// Largest buffer accepted, far below the 2^31 that sequence arithmetic can
/// tell apart.
const MAX_BUFFER: usize = 1 << 20;

/// How far a reopened connection's numbers start beyond the last one's.
const REOPEN_GAP: u32 = 1 << 16;

/// Sizes and time limits of a connection. Times are in milliseconds.
///
/// The defaults suit a server with few slots on a local network. Where they
/// depart from an RFC, the field says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpConfig {
    /// Bytes received and not yet read by the application.
    pub receive_buffer: usize,
    /// Bytes sent and not yet acknowledged.
    pub send_buffer: usize,
    /// Largest IP packet the link carries, headers included: 576 to
    /// [`MAX_MTU`].
    pub mtu: u16,
    /// Time before unacknowledged data is sent again; doubles each time.
    ///
    /// Default 500 ms. RFC 6298 section 2 says 1 s while no round trip has
    /// been measured, and we never measure one. On a local network round trips
    /// take a few milliseconds, so 500 ms is already generous; a path slower
    /// than that only costs needless repeats.
    pub resend_ms: u64,
    /// Upper limit of that doubling.
    ///
    /// Default 4 s. RFC 6298 section 2 wants such a limit to be at least 60 s,
    /// which is as long as we wait in all (`stall_ms`): a cable that is put
    /// back should be noticed soon after.
    pub resend_max_ms: u64,
    /// Give up when data has waited this long with no acknowledgement of
    /// anything new, whether the peer is gone or keeps its window closed.
    ///
    /// Default 60 s. RFC 9293 wants at least 100 s for a silent peer (section
    /// 3.8.3) and no limit at all for one that answers window probes (section
    /// 3.8.6.1). Without one, a few clients that never read could hold every
    /// slot for ever.
    pub stall_ms: u64,
    /// Give up when the opening handshake takes this long.
    ///
    /// Default 5 s, enough for three resends. RFC 9293 section 3.8.3 wants at
    /// least 3 minutes. Anyone can send a SYN with a forged address, and each
    /// takes a slot for this long; a real client tries again by itself.
    pub opening_ms: u64,
    /// Give up when nothing has moved in either direction for this long.
    ///
    /// Default 60 s. The RFCs know no such limit; it frees the slots of
    /// clients that vanished without a word. An application that needs longer
    /// calls [`TcpConnection::mark_active`].
    pub idle_ms: u64,
    /// Give up when closing takes this long in all. Received data that nobody
    /// has read by then is dropped.
    ///
    /// Default 60 s. RFC 9293 sets no limit for a peer that never closes its
    /// side; here it would hold a slot for ever.
    pub closing_ms: u64,
    /// Time a closed connection is remembered, to answer a repeated FIN.
    ///
    /// Default 30 s, and less when a new connection needs the slot. RFC 9293
    /// section 3.6.1 says twice the longest life of a segment, which is 4
    /// minutes. With few slots that would allow only a few connections per
    /// minute. What the wait protects against, old segments taken for new
    /// ones, is made unlikely by sequence numbers that go on with the clock.
    pub time_wait_ms: u64,
}

impl Default for TcpConfig {
    fn default() -> Self {
        Self {
            receive_buffer: 16 * 1024,
            send_buffer: 16 * 1024,
            mtu: MAX_MTU,
            resend_ms: 500,
            resend_max_ms: 4_000,
            stall_ms: 60_000,
            opening_ms: 5_000,
            idle_ms: 60_000,
            closing_ms: 60_000,
            time_wait_ms: 30_000,
        }
    }
}

impl TcpConfig {
    fn check(&self) -> Result<(), NetError> {
        let sizes_fit = (1..=MAX_BUFFER).contains(&self.receive_buffer)
            && (1..=MAX_BUFFER).contains(&self.send_buffer);
        // 576 is what every IPv4 host must take; it leaves room for data
        // behind the headers of either IP version. A longer segment than fits
        // into a frame would end the connection that sends it.
        if sizes_fit && (576..=MAX_MTU).contains(&self.mtu) && self.resend_ms > 0 {
            Ok(())
        } else {
            Err(NetError::BufferTooSmall)
        }
    }
}

/// What the next segment carries besides its acknowledgement.
#[derive(Clone, Copy)]
struct Plan {
    len: usize,
    fin: bool,
}

/// One TCP connection with its buffers.
///
/// Received segments go in through [`on_segment`](Self::on_segment), segments
/// to send come out of [`poll_transmit`](Self::poll_transmit), which also runs
/// the timers. Use a [`TcpListener`](super::TcpListener) to accept
/// connections; [`connect`](Self::connect) opens one (used by tests; the board
/// opens none).
pub struct TcpConnection {
    config: TcpConfig,
    state: TcpState,
    local: TcpEndpoint,
    remote: TcpEndpoint,

    // Sending. `unacked <= next <= highest` on the sequence circle.
    /// Oldest number not acknowledged.
    unacked: u32,
    /// Number the next segment starts with. Goes back on a resend.
    next: u32,
    /// One past the highest number ever sent.
    highest: u32,
    /// The peer's window, counted from `unacked`.
    window: u32,
    /// Sequence and acknowledgement number of the last window update.
    window_from: (u32, u32),
    /// The peer's segment size or ours, whichever is smaller.
    mss: u16,
    /// Number of our FIN, once the application has closed.
    fin: Option<u32>,
    send: SendBuffer,

    // Receiving.
    /// Number of the SYN that opened the connection.
    peer_start: u32,
    /// Next number expected.
    expected: u32,
    /// End of the window the peer was last told.
    advertised: u32,
    /// Number of the peer's FIN, possibly still beyond a gap.
    peer_fin: Option<u32>,
    /// The peer's FIN was reached: no more data comes.
    peer_done: bool,
    /// The application does not want what still arrives.
    discard: bool,
    receive: ReceiveBuffer,

    // Due for sending.
    ack_due: bool,
    /// Like `ack_due`, for a segment that did not fit and may be forged: waits
    /// until `answers` allows it.
    answer_due: bool,
    /// Kept when the slot is used again, or opening anew would refill it.
    answers: AnswerBudget,
    /// Tell the peer that the connection is gone.
    reset_due: bool,
    /// Answer an impossible acknowledgement with a reset of this number. The
    /// connection itself stays.
    reset_reply: Option<u32>,

    // Time.
    resend_at: Option<u64>,
    resend_ms: u64,
    /// After a timeout: only one segment in flight until something is
    /// acknowledged.
    careful: bool,
    /// Send one byte although the peer's window is closed.
    probe: bool,
    /// Since when data has been waiting without progress.
    stalled_since: Option<u64>,
    last_progress: u64,
    opened_at: u64,
    closing_since: Option<u64>,
    time_wait_since: u64,
}

impl TcpConnection {
    /// Create an unused connection and allocate its buffers.
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if a buffer in `config` is empty or above
    /// one MiB, the MTU is outside 576 to [`MAX_MTU`], or `resend_ms` is zero.
    pub fn new(config: TcpConfig) -> Result<Self, NetError> {
        config.check()?;
        let nowhere = TcpEndpoint {
            address: super::IpAddress::V4(crate::ipv4::Ipv4Addr::ANY),
            port: 0,
        };
        Ok(Self {
            config,
            state: TcpState::Closed,
            local: nowhere,
            remote: nowhere,
            unacked: 0,
            next: 0,
            highest: 0,
            window: 0,
            window_from: (0, 0),
            mss: MIN_PEER_MSS,
            fin: None,
            send: SendBuffer::new(config.send_buffer),
            peer_start: 0,
            expected: 0,
            advertised: 0,
            peer_fin: None,
            peer_done: false,
            discard: false,
            receive: ReceiveBuffer::new(config.receive_buffer),
            ack_due: false,
            answer_due: false,
            answers: AnswerBudget::default(),
            reset_due: false,
            reset_reply: None,
            resend_at: None,
            resend_ms: config.resend_ms,
            careful: false,
            probe: false,
            stalled_since: None,
            last_progress: 0,
            opened_at: 0,
            closing_since: None,
            time_wait_since: 0,
        })
    }

    /// Current state.
    pub fn state(&self) -> TcpState {
        self.state
    }

    /// Our end.
    pub fn local(&self) -> TcpEndpoint {
        self.local
    }

    /// The peer's end.
    pub fn remote(&self) -> TcpEndpoint {
        self.remote
    }

    /// Nothing left to do: closed, all data read or dropped, and no reset
    /// waiting to be sent.
    pub(super) fn is_unused(&self) -> bool {
        self.has_ended() && !self.reset_due
    }

    /// Closed, and no received data is waiting for the application.
    pub(super) fn has_ended(&self) -> bool {
        self.state == TcpState::Closed && self.receive.len() == 0
    }

    /// Since when nobody needs this connection any more, if so: it is only
    /// remembered for stragglers, or the peer has everything we sent and only
    /// its FIN is missing, which nobody here waits for. Data the application
    /// may still read keeps the connection.
    pub(super) fn finished_at(&self) -> Option<u64> {
        match self.state {
            TcpState::TimeWait if self.receive.len() == 0 => Some(self.time_wait_since),
            TcpState::FinWait2 if self.discard => self.closing_since,
            _ => None,
        }
    }

    // -- Opening ------------------------------------------------------------

    /// Open a connection to `remote`. The SYN comes out of
    /// [`poll_transmit`](Self::poll_transmit).
    ///
    /// # Errors
    ///
    /// [`NetError::InvalidProtocol`] if this connection is in use.
    pub fn connect(
        &mut self,
        now_ms: u64,
        numbers: &SequenceSource,
        local: TcpEndpoint,
        remote: TcpEndpoint,
    ) -> Result<(), NetError> {
        if !self.is_unused() {
            return Err(NetError::InvalidProtocol);
        }
        let start = numbers.initial(now_ms, local, remote);
        self.restart(now_ms, start, local, remote);
        self.state = TcpState::SynSent;
        Ok(())
    }

    /// Answer a SYN. Any earlier connection in here is forgotten.
    pub(super) fn open_from_syn(
        &mut self,
        now_ms: u64,
        numbers: &SequenceSource,
        local: TcpEndpoint,
        remote: TcpEndpoint,
        syn: &Segment<'_>,
    ) -> Result<(), NetError> {
        let mss = self.agree_mss(remote, syn)?;
        let mut start = numbers.initial(now_ms, local, remote);
        let same_ends = self.local == local && self.remote == remote;
        if same_ends && distance(self.highest, start) <= 0 {
            // RFC 9293 section 3.6.1: go beyond everything the last
            // connection between these ends has used.
            start = self.highest.wrapping_add(REOPEN_GAP);
        }
        self.restart(now_ms, start, local, remote);
        self.mss = mss;
        self.take_syn(syn);
        self.state = TcpState::SynReceived;
        Ok(())
    }

    /// Whether `syn` may replace this connection, which is only remembered
    /// for stragglers: its number has to be beyond all we have received.
    pub(super) fn can_reopen(&self, syn: &Segment<'_>) -> bool {
        self.state == TcpState::TimeWait
            && self.receive.len() == 0
            && distance(self.expected, syn.header.seq_num) > 0
    }

    fn restart(&mut self, now_ms: u64, start: u32, local: TcpEndpoint, remote: TcpEndpoint) {
        self.local = local;
        self.remote = remote;
        self.unacked = start;
        self.next = start;
        self.highest = start;
        self.window = 0;
        self.fin = None;
        self.send.clear();
        self.peer_fin = None;
        self.peer_done = false;
        self.discard = false;
        self.receive.clear();
        self.ack_due = false;
        self.answer_due = false;
        self.reset_due = false;
        self.reset_reply = None;
        self.rest_resend_timer();
        self.last_progress = now_ms;
        self.opened_at = now_ms;
        self.closing_since = None;
    }

    /// Our own segment size: what the link carries without the headers.
    fn own_mss(&self, remote: TcpEndpoint) -> u16 {
        let headers = remote.address.ip_header_len() + TcpHeader::HEADER_MIN_LEN;
        self.config.mtu - headers as u16
    }

    fn agree_mss(&self, remote: TcpEndpoint, syn: &Segment<'_>) -> Result<u16, NetError> {
        let theirs = syn.mss.unwrap_or(remote.address.default_mss());
        if theirs < MIN_PEER_MSS {
            return Err(NetError::InvalidHeader);
        }
        Ok(theirs.min(self.own_mss(remote)))
    }

    fn take_syn(&mut self, syn: &Segment<'_>) {
        self.peer_start = syn.header.seq_num;
        self.expected = self.peer_start.wrapping_add(1);
        self.advertised = self.expected;
        self.window = u32::from(syn.header.window);
        self.window_from = (syn.header.seq_num, syn.header.ack_num);
    }

    // -- The application's side ---------------------------------------------

    /// Hand over data to send. Returns how many bytes were taken; 0 means the
    /// send buffer is full and the rest has to be offered again later.
    ///
    /// # Errors
    ///
    /// [`NetError::InvalidProtocol`] if the connection is not open for
    /// sending.
    pub fn send(&mut self, data: &[u8]) -> Result<usize, NetError> {
        if !self.state.can_send() {
            return Err(NetError::InvalidProtocol);
        }
        Ok(self.send.push(data))
    }

    /// Free room in the send buffer.
    pub fn send_room(&self) -> usize {
        self.send.free()
    }

    /// Bytes ready for [`receive`](Self::receive).
    pub fn receive_len(&self) -> usize {
        self.receive.len()
    }

    /// Read received data. `Ok(0)` means the peer has closed its side and
    /// everything has been read.
    ///
    /// # Errors
    ///
    /// [`NetError::NoData`] if there is nothing to read yet,
    /// [`NetError::BufferTooSmall`] if `out` is empty, and
    /// [`NetError::InvalidProtocol`] if the connection is not open or was
    /// reset.
    pub fn receive(&mut self, out: &mut [u8]) -> Result<usize, NetError> {
        match self.state {
            // After an orderly end the rest can still be read.
            TcpState::Closed if self.peer_done => {}
            TcpState::Closed | TcpState::Listen | TcpState::SynSent | TcpState::SynReceived => {
                return Err(NetError::InvalidProtocol)
            }
            _ if out.is_empty() => return Err(NetError::BufferTooSmall),
            _ => {}
        }
        let count = self.receive.read(out);
        if count == 0 && !self.peer_done {
            return Err(NetError::NoData);
        }
        // The peer may be waiting for room.
        let told = distance(self.expected, self.advertised);
        let small = told < self.window_limit() as i64 / 2;
        if !self.peer_done && small && self.window_growth().is_some() {
            self.ack_due = true;
        }
        Ok(count)
    }

    /// Close our side: what was handed to [`send`](Self::send) still goes out,
    /// then the FIN.
    ///
    /// Received data can still be read, also after the peer has closed its
    /// side and the state is [`TcpState::Closed`], until `closing_ms` after
    /// this call. Until it is read, it keeps the connection's slot in a
    /// [`TcpListener`](super::TcpListener) taken; use [`finish`](Self::finish)
    /// if nobody will read it. A reset by the peer drops it.
    ///
    /// # Errors
    ///
    /// [`NetError::InvalidProtocol`] if the connection is not open.
    pub fn close(&mut self, now_ms: u64) -> Result<(), NetError> {
        self.state = match self.state {
            TcpState::Established => TcpState::FinWait1,
            TcpState::CloseWait => TcpState::LastAck,
            _ => return Err(NetError::InvalidProtocol),
        };
        self.fin = Some(self.unacked.wrapping_add(self.send.len() as u32));
        self.closing_since = Some(now_ms);
        Ok(())
    }

    /// [`close`](Self::close), and throw away everything that still arrives.
    /// Use this when nobody will read any more: unread data would otherwise
    /// keep the peer from finishing.
    ///
    /// # Errors
    ///
    /// As [`close`](Self::close).
    pub fn finish(&mut self, now_ms: u64) -> Result<(), NetError> {
        self.close(now_ms)?;
        self.discard = true;
        self.receive.discard();
        Ok(())
    }

    /// End the connection at once. The peer gets a reset, unless the
    /// connection was closed already. Data not yet acknowledged or not yet
    /// read is lost.
    pub fn abort(&mut self) {
        if !matches!(self.state, TcpState::Closed | TcpState::Listen) {
            // A SYN nobody has answered needs no reset.
            self.reset_due = self.state != TcpState::SynSent;
        }
        self.cut_off();
    }

    /// End the connection without a word to the peer, who cannot be reached.
    pub(super) fn give_up(&mut self) {
        self.cut_off();
        self.reset_due = false;
    }

    /// Closed without an orderly end: what was received is not complete.
    fn cut_off(&mut self) {
        self.state = TcpState::Closed;
        self.peer_done = false;
        self.receive.clear();
    }

    /// The application is still working on an answer: start the idle time
    /// afresh.
    pub fn mark_active(&mut self, now_ms: u64) {
        self.last_progress = now_ms;
    }

    // -- Segments in --------------------------------------------------------

    /// Process a received TCP segment (no IP header) of this connection.
    ///
    /// # Errors
    ///
    /// The reason why the segment was ignored. An answer may still be due, so
    /// [`poll_transmit`](Self::poll_transmit) follows in either case.
    pub fn on_segment(&mut self, now_ms: u64, bytes: &[u8]) -> Result<(), NetError> {
        let segment = Segment::parse(self.remote.address, self.local.address, bytes)?;
        if segment.header.src_port != self.remote.port || segment.header.dst_port != self.local.port
        {
            return Err(NetError::NotFound);
        }
        self.process(now_ms, &segment)
    }

    /// As [`on_segment`](Self::on_segment), for a segment already checked.
    pub(super) fn process(&mut self, now_ms: u64, segment: &Segment<'_>) -> Result<(), NetError> {
        match self.state {
            TcpState::Closed | TcpState::Listen => return Err(NetError::InvalidProtocol),
            TcpState::SynSent => return self.handle_syn_sent(now_ms, segment),
            _ => {}
        }
        self.check_sequence(now_ms, segment)?;
        if self.state == TcpState::Closed {
            return Ok(()); // It was a reset.
        }
        if self.state == TcpState::SynReceived {
            self.handle_syn_received(now_ms, segment)?;
        }
        self.handle_acknowledgement(now_ms, segment)?;
        self.handle_data(now_ms, segment);
        Ok(())
    }

    /// Our SYN is out: only a SYN-ACK or a refusal of it counts.
    fn handle_syn_sent(&mut self, now_ms: u64, segment: &Segment<'_>) -> Result<(), NetError> {
        let ack = segment.header.ack_num;
        let answers_ours =
            segment.has(TcpFlags::ACK) && self.highest != self.unacked && ack == self.highest;
        if !answers_ours {
            if segment.has(TcpFlags::ACK) && !segment.has(TcpFlags::RST) {
                self.reset_reply = Some(ack);
            }
            return Err(NetError::InvalidHeader);
        }
        if segment.has(TcpFlags::RST) {
            self.cut_off();
            return Ok(());
        }
        if !segment.has(TcpFlags::SYN) {
            return Err(NetError::InvalidHeader);
        }
        self.mss = self.agree_mss(self.remote, segment)?;
        self.take_syn(segment);
        self.opened(now_ms, ack);
        // Data in a SYN is not taken; the peer sends it again.
        self.ack_due = true;
        Ok(())
    }

    /// The peer has acknowledged our SYN.
    fn opened(&mut self, now_ms: u64, ack: u32) {
        self.unacked = ack;
        self.next = ack;
        self.state = TcpState::Established;
        self.last_progress = now_ms;
        self.rest_resend_timer();
    }

    /// Checks every state after the SYN has in common: is the segment where
    /// the window is, and is it a reset or a stray SYN?
    fn check_sequence(&mut self, now_ms: u64, segment: &Segment<'_>) -> Result<(), NetError> {
        let offset = distance(self.expected, segment.header.seq_num);
        let reset = segment.has(TcpFlags::RST);
        if !self.in_window(offset, segment.sequence_len()) {
            if !reset {
                self.answer_out_of_window(now_ms, segment);
            }
            return Err(NetError::InvalidHeader);
        }
        if reset && offset == 0 {
            if self.state == TcpState::TimeWait {
                // Both sides had finished: the data is complete.
                self.state = TcpState::Closed;
            } else {
                self.cut_off();
            }
            return Ok(());
        }
        if reset || segment.has(TcpFlags::SYN) {
            // RFC 5961: a real peer answers our acknowledgement with a reset
            // that has the exact number. A forger never sees it.
            self.answer_due = true;
            return Err(NetError::InvalidHeader);
        }
        Ok(())
    }

    /// Does any part of a segment lie where we still expect data? A segment
    /// right at the edge of a closed window counts, because its
    /// acknowledgement is wanted; its data is cut off later.
    fn in_window(&self, offset: i64, len: i64) -> bool {
        if offset < 0 {
            offset + len > 0
        } else {
            offset <= self.receive.free() as i64
        }
    }

    fn answer_out_of_window(&mut self, now_ms: u64, segment: &Segment<'_>) {
        let repeated_syn = segment.has(TcpFlags::SYN) && segment.header.seq_num == self.peer_start;
        if self.state == TcpState::SynReceived && repeated_syn {
            // Our SYN-ACK was lost. Beyond the limit the resend timer has to
            // do: the sender's address may be forged.
            if self.answers.take(now_ms) {
                self.next = self.unacked;
            }
            return;
        }
        if self.state == TcpState::TimeWait && segment.has(TcpFlags::FIN) {
            // Our last acknowledgement was lost.
            self.time_wait_since = now_ms;
        }
        self.answer_due = true;
    }

    /// Our SYN-ACK is out: an acknowledgement of exactly it opens the
    /// connection.
    fn handle_syn_received(&mut self, now_ms: u64, segment: &Segment<'_>) -> Result<(), NetError> {
        if !segment.has(TcpFlags::ACK) {
            return Err(NetError::InvalidHeader);
        }
        let ack = segment.header.ack_num;
        if self.highest == self.unacked || ack != self.highest {
            self.reset_reply = Some(ack);
            return Err(NetError::InvalidHeader);
        }
        self.opened(now_ms, ack);
        Ok(())
    }

    fn handle_acknowledgement(
        &mut self,
        now_ms: u64,
        segment: &Segment<'_>,
    ) -> Result<(), NetError> {
        if !segment.has(TcpFlags::ACK) {
            return Err(NetError::InvalidHeader);
        }
        let ack = segment.header.ack_num;
        let ahead = distance(self.unacked, ack);
        if ahead > distance(self.unacked, self.highest) || ahead < -(MAX_WINDOW as i64) {
            // For something never sent, or older than any real straggler.
            self.answer_due = true;
            return Err(NetError::InvalidHeader);
        }
        if ahead > 0 {
            self.take_acknowledgement(now_ms, ack, ahead as usize);
        }
        if ahead >= 0 {
            self.update_window(segment);
        }
        Ok(())
    }

    fn take_acknowledgement(&mut self, now_ms: u64, ack: u32, count: usize) {
        self.send.acknowledge(count);
        self.unacked = ack;
        if distance(self.next, ack) > 0 {
            self.next = ack;
        }
        self.rest_resend_timer();
        self.last_progress = now_ms;
        if self.fin.is_some_and(|fin| ack == fin.wrapping_add(1)) {
            match self.state {
                TcpState::FinWait1 => self.state = TcpState::FinWait2,
                TcpState::Closing => self.enter_time_wait(now_ms),
                TcpState::LastAck => self.state = TcpState::Closed,
                _ => {}
            }
        }
    }

    fn update_window(&mut self, segment: &Segment<'_>) {
        let (seq, ack) = (segment.header.seq_num, segment.header.ack_num);
        let newer = distance(self.window_from.0, seq);
        if newer < 0 || (newer == 0 && distance(self.window_from.1, ack) < 0) {
            return;
        }
        let was_closed = self.window == 0;
        self.window = u32::from(segment.header.window);
        self.window_from = (seq, ack);
        if was_closed && self.window > 0 {
            if self.probe {
                // The probe's byte may have been thrown away: start there.
                self.next = self.unacked;
            }
            // The waiting so far was for room, not because of a loss. How
            // long it has lasted in all still counts.
            let stalled_since = self.stalled_since;
            self.rest_resend_timer();
            self.stalled_since = stalled_since;
        }
    }

    fn handle_data(&mut self, now_ms: u64, segment: &Segment<'_>) {
        if segment.sequence_len() == 0 {
            return;
        }
        self.ack_due = true;
        if !self.state.can_receive() {
            return;
        }
        self.store(now_ms, segment);
        if segment.has(TcpFlags::FIN) {
            self.note_fin(segment);
        }
        if self.peer_fin == Some(self.expected) {
            self.reach_fin(now_ms);
        }
        if self.discard {
            self.receive.discard();
        }
    }

    fn store(&mut self, now_ms: u64, segment: &Segment<'_>) {
        let offset = distance(self.expected, segment.header.seq_num);
        // Cut off what was received before ...
        let old = usize::try_from(-offset).unwrap_or(0);
        let fresh = segment.payload.get(old..).unwrap_or(&[]);
        let offset = usize::try_from(offset).unwrap_or(0);
        // ... and what lies beyond the peer's own end.
        let end = match self.peer_fin {
            Some(fin) => usize::try_from(distance(self.expected, fin)).unwrap_or(0),
            None => usize::MAX,
        };
        let fresh = &fresh[..fresh.len().min(end.saturating_sub(offset))];
        let gained = self.receive.insert(offset, fresh);
        if gained > 0 {
            self.expected = self.expected.wrapping_add(gained as u32);
            self.last_progress = now_ms;
        }
    }

    /// Remember where the peer's data ends, if that fits what it sent before.
    fn note_fin(&mut self, segment: &Segment<'_>) {
        let fin = segment
            .header
            .seq_num
            .wrapping_add(segment.payload.len() as u32);
        let offset = distance(self.expected, fin);
        let fits = offset >= self.receive.farthest() as i64 && offset <= self.receive.free() as i64;
        if self.peer_fin.is_none() && fits {
            self.peer_fin = Some(fin);
        }
    }

    fn reach_fin(&mut self, now_ms: u64) {
        self.expected = self.expected.wrapping_add(1);
        self.peer_done = true;
        self.last_progress = now_ms;
        match self.state {
            TcpState::Established => self.state = TcpState::CloseWait,
            TcpState::FinWait1 => self.state = TcpState::Closing,
            TcpState::FinWait2 => self.enter_time_wait(now_ms),
            _ => {}
        }
    }

    fn enter_time_wait(&mut self, now_ms: u64) {
        self.state = TcpState::TimeWait;
        self.time_wait_since = now_ms;
    }

    // -- Time ---------------------------------------------------------------

    /// Run the timers. [`poll_transmit`](Self::poll_transmit) does this too;
    /// call it directly only while nothing can be sent. Returns whether a time
    /// limit ended the connection.
    pub fn on_tick(&mut self, now_ms: u64) -> bool {
        if self.state == TcpState::Closed {
            let too_long = self.receive.len() > 0 && self.is_hopeless(now_ms);
            if too_long {
                self.cut_off();
            }
            return too_long;
        }
        if self.state == TcpState::TimeWait {
            if passed(now_ms, self.time_wait_since, self.config.time_wait_ms) {
                self.state = TcpState::Closed;
            }
            return false;
        }
        if matches!(self.state, TcpState::SynSent | TcpState::SynReceived) {
            if passed(now_ms, self.opened_at, self.config.opening_ms) {
                // Silently: the sender's address may be forged.
                self.cut_off();
                return true;
            }
        } else if self.is_hopeless(now_ms) {
            self.abort();
            return true;
        }
        self.run_resend_timer(now_ms);
        false
    }

    fn is_hopeless(&self, now_ms: u64) -> bool {
        let over = |since: Option<u64>, limit| since.is_some_and(|s| passed(now_ms, s, limit));
        let idle = self.state.is_connected()
            && self.stalled_since.is_none()
            && passed(now_ms, self.last_progress, self.config.idle_ms);
        idle || over(self.stalled_since, self.config.stall_ms)
            || over(self.closing_since, self.config.closing_ms)
    }

    fn run_resend_timer(&mut self, now_ms: u64) {
        if !self.has_unacknowledged() {
            return;
        }
        self.stalled_since.get_or_insert(now_ms);
        let due = *self
            .resend_at
            .get_or_insert(now_ms.saturating_add(self.resend_ms));
        if now_ms >= due {
            self.next = self.unacked;
            self.careful = true;
            self.probe = self.window == 0;
            self.resend_ms = self
                .resend_ms
                .saturating_mul(2)
                .min(self.config.resend_max_ms.max(self.config.resend_ms));
            self.resend_at = Some(now_ms.saturating_add(self.resend_ms));
        }
    }

    /// Is there anything the peer still has to acknowledge, sent or not?
    fn has_unacknowledged(&self) -> bool {
        match self.state {
            TcpState::SynSent | TcpState::SynReceived => true,
            _ => self.send.len() > 0 || self.fin.is_some_and(|fin| self.unacked == fin),
        }
    }

    fn rest_resend_timer(&mut self) {
        self.resend_at = None;
        self.resend_ms = self.config.resend_ms;
        self.careful = false;
        self.probe = false;
        self.stalled_since = None;
    }

    // -- Segments out -------------------------------------------------------

    /// Run the timers and write the next segment that is due into `out`.
    /// Call it until it returns `None`. The payload is cut to fit `out`, which
    /// should have room for the MTU without the IP header.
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
        self.transmit(now_ms, out)
    }

    /// As [`poll_transmit`](Self::poll_transmit), without the timers. `out`
    /// has room for more than the headers.
    pub(super) fn transmit(
        &mut self,
        now_ms: u64,
        out: &mut [u8],
    ) -> Result<Option<Outgoing>, NetError> {
        if let Some(fields) = self.take_reset(now_ms) {
            return write_segment(out, self.local, self.remote, fields, 0, |_| {}).map(Some);
        }
        if self.answer_due && !self.ack_due {
            // If none is allowed now, it stays due and goes out later.
            self.ack_due = self.answers.take(now_ms);
        }
        match self.state {
            TcpState::Closed | TcpState::Listen => Ok(None),
            TcpState::SynSent | TcpState::SynReceived if self.next == self.unacked => {
                self.write_syn(out).map(Some)
            }
            _ => match self.plan_data(out.len() - TcpHeader::HEADER_MIN_LEN) {
                Some(plan) => self.write_data(out, plan).map(Some),
                None if self.ack_due => {
                    let seq = self.acknowledgement_number();
                    self.write(out, seq, 0, Plan { len: 0, fin: false })
                        .map(Some)
                }
                None => Ok(None),
            },
        }
    }

    fn take_reset(&mut self, now_ms: u64) -> Option<Fields> {
        if core::mem::take(&mut self.reset_due) {
            return Some(Fields {
                seq: self.acknowledgement_number(),
                ack: self.expected,
                flags: TcpFlags::RST | TcpFlags::ACK,
                ..Fields::default()
            });
        }
        let seq = self.reset_reply.take()?;
        self.answers.take(now_ms).then(|| Fields {
            seq,
            flags: TcpFlags::RST,
            ..Fields::default()
        })
    }

    /// Number for a segment without data: the highest one the peer's window
    /// lets through, or the peer would ignore the segment.
    fn acknowledgement_number(&self) -> u32 {
        let sent = self.highest.wrapping_sub(self.unacked);
        self.unacked.wrapping_add(sent.min(self.window))
    }

    fn write_syn(&mut self, out: &mut [u8]) -> Result<Outgoing, NetError> {
        let answer = self.state == TcpState::SynReceived;
        let fields = Fields {
            seq: self.next,
            ack: if answer { self.expected } else { 0 },
            flags: TcpFlags::SYN | if answer { TcpFlags::ACK } else { 0 },
            window: if answer {
                self.advertise()
            } else {
                self.window_limit() as u16
            },
            mss: Some(self.own_mss(self.remote)),
        };
        let sent = write_segment(out, self.local, self.remote, fields, 0, |_| {})?;
        self.next = self.next.wrapping_add(1);
        self.highest = self.next;
        self.ack_due = false;
        self.answer_due = false;
        Ok(sent)
    }

    /// Decide what the next segment carries, if one with data or FIN may go.
    fn plan_data(&self, room: usize) -> Option<Plan> {
        if matches!(self.state, TcpState::SynSent | TcpState::SynReceived) {
            return None;
        }
        let in_flight = self.next.wrapping_sub(self.unacked) as usize;
        // None if the FIN is already out.
        let available = self.send.len().checked_sub(in_flight)?;
        let mss = usize::from(self.mss);
        let mut window = self.window as usize;
        if self.probe {
            window = window.max(1);
        }
        if self.careful {
            window = window.min(mss);
        }
        let usable = window.saturating_sub(in_flight);
        let limit = mss.min(room);
        let len = available.min(usable).min(limit);
        let end = self.next.wrapping_add(len as u32);
        let fin = self.fin == Some(end) && usable > len;
        // A small piece goes only if it is the last one or nothing is under
        // way; otherwise a slowly opening window would cut data into crumbs.
        let worth_it = len == limit || len == available || in_flight == 0;
        ((len > 0 && worth_it) || fin).then_some(Plan { len, fin })
    }

    fn write_data(&mut self, out: &mut [u8], plan: Plan) -> Result<Outgoing, NetError> {
        let offset = self.next.wrapping_sub(self.unacked) as usize;
        let sent = self.write(out, self.next, offset, plan)?;
        let len = plan.len as u32 + u32::from(plan.fin);
        self.next = self.next.wrapping_add(len);
        if distance(self.highest, self.next) > 0 {
            self.highest = self.next;
        }
        Ok(sent)
    }

    fn write(
        &mut self,
        out: &mut [u8],
        seq: u32,
        offset: usize,
        plan: Plan,
    ) -> Result<Outgoing, NetError> {
        let mut flags = TcpFlags::ACK;
        if plan.len > 0 && offset + plan.len == self.send.len() {
            flags |= TcpFlags::PSH;
        }
        if plan.fin {
            flags |= TcpFlags::FIN;
        }
        let fields = Fields {
            seq,
            ack: self.expected,
            flags,
            window: self.advertise(),
            mss: None,
        };
        let send = &self.send;
        let sent = write_segment(out, self.local, self.remote, fields, plan.len, |room| {
            send.copy_out(offset, room);
        })?;
        self.ack_due = false;
        self.answer_due = false;
        Ok(sent)
    }

    // -- Our window ---------------------------------------------------------

    fn window_limit(&self) -> usize {
        self.config.receive_buffer.min(MAX_WINDOW)
    }

    /// The window's new end, if it has moved far enough to be worth telling
    /// (RFC 9293 section 3.8.6.2.2). It never moves back.
    fn window_growth(&self) -> Option<u32> {
        let room = self.receive.free().min(MAX_WINDOW);
        let end = self.expected.wrapping_add(room as u32);
        let step = usize::from(self.mss).min(self.window_limit() / 2).max(1);
        (distance(self.advertised, end) >= step as i64).then_some(end)
    }

    /// The window to put into a segment sent now.
    fn advertise(&mut self) -> u16 {
        if let Some(end) = self.window_growth() {
            self.advertised = end;
        }
        u16::try_from(distance(self.expected, self.advertised)).unwrap_or(0)
    }
}

/// Has `limit` passed since `since`? A clock that goes back counts as no time.
fn passed(now_ms: u64, since: u64, limit: u64) -> bool {
    now_ms.saturating_sub(since) >= limit
}
