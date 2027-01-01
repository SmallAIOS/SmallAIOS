// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Puts a TCP port with its server behind the interface's hand-off.

use crate::http1::HttpServer;
use crate::tcp::{Outgoing, TcpListener};
use crate::NetError;

use super::{
    IpAddress, SegmentSink, SendError, TcpSegment, TcpService, MAX_SEGMENT_V4, TX_QUEUE_LEN,
};

/// What a [`PortService`] needs from the code that serves a TCP port. Each
/// call does a bounded amount of work and none waits.
pub trait PortServer {
    /// Process a received segment for one of our addresses.
    ///
    /// # Errors
    ///
    /// The reason why it was ignored. The server counts it itself.
    fn on_segment(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        segment: &[u8],
    ) -> Result<(), NetError>;

    /// Whether the time limits wait from now on, because received segments
    /// may not have been handed over yet; see [`SegmentSink::is_behind`].
    /// Called before [`run`](Self::run) in every poll.
    fn hold_timers(&mut self, hold: bool);

    /// Run the timers and the application. Called in every poll, also while
    /// nothing can be sent.
    fn run(&mut self, now_ms: u64);

    /// Write the next segment that is due into `out`.
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if `out` cannot hold any segment.
    fn poll_transmit(&mut self, now_ms: u64, out: &mut [u8]) -> Result<Option<Outgoing>, NetError>;

    /// Forget all connections between these two addresses.
    fn give_up(&mut self, local: IpAddress, remote: IpAddress);
}

/// The application uses the connections itself, between two polls.
impl PortServer for TcpListener {
    fn on_segment(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        segment: &[u8],
    ) -> Result<(), NetError> {
        TcpListener::on_segment(self, now_ms, source, destination, segment)
    }

    fn hold_timers(&mut self, hold: bool) {
        TcpListener::hold_timers(self, hold);
    }

    fn run(&mut self, now_ms: u64) {
        self.on_tick(now_ms);
    }

    fn poll_transmit(&mut self, now_ms: u64, out: &mut [u8]) -> Result<Option<Outgoing>, NetError> {
        TcpListener::poll_transmit(self, now_ms, out)
    }

    fn give_up(&mut self, local: IpAddress, remote: IpAddress) {
        TcpListener::give_up(self, local, remote);
    }
}

impl PortServer for HttpServer {
    fn on_segment(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        segment: &[u8],
    ) -> Result<(), NetError> {
        HttpServer::on_segment(self, now_ms, source, destination, segment)
    }

    fn hold_timers(&mut self, hold: bool) {
        HttpServer::hold_timers(self, hold);
    }

    fn run(&mut self, now_ms: u64) {
        self.on_tick(now_ms);
        self.poll(now_ms);
    }

    fn poll_transmit(&mut self, now_ms: u64, out: &mut [u8]) -> Result<Option<Outgoing>, NetError> {
        HttpServer::poll_transmit(self, now_ms, out)
    }

    fn give_up(&mut self, local: IpAddress, remote: IpAddress) {
        HttpServer::give_up(self, local, remote);
    }
}

/// A [`TcpService`] that serves one port with a [`TcpListener`] or an
/// [`HttpServer`]. Open the same port with
/// [`Interface::listen`](super::Interface::listen).
///
/// A segment that cannot go out now is lost, as on the wire, and TCP sends it
/// again. This also happens to the first answer to a peer behind a router
/// whose link-layer address has to be asked for.
pub struct PortService<S> {
    server: S,
    segment: [u8; MAX_SEGMENT_V4],
    misdirected: u64,
}

impl<S: PortServer> PortService<S> {
    /// Put `server` behind the hand-off.
    pub fn new(server: S) -> Self {
        Self {
            server,
            segment: [0; MAX_SEGMENT_V4],
            misdirected: 0,
        }
    }

    /// The server.
    pub fn server(&self) -> &S {
        &self.server
    }

    /// The server, for its application.
    pub fn server_mut(&mut self) -> &mut S {
        &mut self.server
    }

    /// Segments dropped because their destination was not an address of ours.
    /// The interface lets none of these through, so this stays zero.
    pub fn misdirected(&self) -> u64 {
        self.misdirected
    }
}

impl<S: PortServer> TcpService for PortService<S> {
    fn segment(&mut self, now_ms: u64, segment: &TcpSegment<'_>, out: &mut dyn SegmentSink) {
        // TCP takes the destination for its own address, so this is checked
        // here as well and not left to whoever calls.
        if !out.is_ours(segment.dst) {
            self.misdirected += 1;
            return;
        }
        // Why a segment was ignored is counted by the server.
        let _ = self
            .server
            .on_segment(now_ms, segment.src, segment.dst, segment.bytes);
    }

    fn poll(&mut self, now_ms: u64, out: &mut dyn SegmentSink) {
        self.server.hold_timers(out.is_behind());
        self.server.run(now_ms);
        // A segment that is not queued leaves the room as it is, hence the
        // limit.
        for _ in 0..TX_QUEUE_LEN {
            if !out.has_room() {
                return;
            }
            let next = self.server.poll_transmit(now_ms, &mut self.segment);
            let Ok(Some(Outgoing {
                source,
                destination,
                len,
            })) = next
            else {
                return;
            };
            match out.send(source, destination, &self.segment[..len]) {
                // The last three pass.
                Ok(()) | Err(SendError::LinkDown | SendError::QueueFull | SendError::Resolving) => {
                }
                Err(SendError::NotOurAddress | SendError::NoRoute | SendError::BadLength) => {
                    self.server.give_up(source, destination);
                }
            }
        }
    }
}
