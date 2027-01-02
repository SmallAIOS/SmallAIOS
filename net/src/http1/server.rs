// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The server: one port, a fixed number of connections, one path.

use alloc::vec::Vec;

use super::request::{Limits, Method, Request, RequestParser, Status};
use super::response::{Answer, Refusal, ResponseBuffer};
use crate::tcp::{
    ConnectionId, IpAddress, ListenerCounters, Outgoing, SequenceSource, TcpConfig, TcpConnection,
    TcpListener,
};
use crate::NetError;

/// Settings of an [`HttpServer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpConfig {
    /// TCP port to serve.
    pub port: u16,
    /// Connections at the same time.
    pub connections: usize,
    /// Largest request accepted.
    pub limits: Limits,
    /// Time in milliseconds a client has to send its request.
    pub request_ms: u64,
    /// Buffers and time limits of the connections.
    pub tcp: TcpConfig,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            port: 8080,
            connections: 8,
            limits: Limits::default(),
            request_ms: 10_000,
            tcp: TcpConfig::default(),
        }
    }
}

/// The HTTP side of one connection slot.
struct Session {
    /// The connection being served, if any.
    id: Option<ConnectionId>,
    since: u64,
    parser: RequestParser,
    response: ResponseBuffer,
    /// Bytes of the response handed to TCP, once there is a response.
    sent: Option<usize>,
}

/// An HTTP/1.1 server on its own TCP port. It serves `GET /health`.
///
/// It needs three calls: [`on_segment`](Self::on_segment) for every received
/// TCP segment, then [`poll`](Self::poll), then
/// [`poll_transmit`](Self::poll_transmit) until nothing is left to send. Each
/// does a bounded amount of work and none waits.
pub struct HttpServer {
    listener: TcpListener,
    sessions: Vec<Session>,
    request_ms: u64,
}

impl HttpServer {
    /// Create a server and allocate all its memory.
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if `config` has a size that cannot work.
    pub fn new(config: HttpConfig, numbers: SequenceSource) -> Result<Self, NetError> {
        let listener = TcpListener::new(config.port, config.connections, config.tcp, numbers)?;
        let sessions = (0..config.connections)
            .map(|_| Session {
                id: None,
                since: 0,
                parser: RequestParser::new(config.limits),
                response: ResponseBuffer::new(),
                sent: None,
            })
            .collect();
        Ok(Self {
            listener,
            sessions,
            request_ms: config.request_ms,
        })
    }

    /// The TCP port served.
    pub fn port(&self) -> u16 {
        self.listener.port()
    }

    /// What the TCP side has counted.
    pub fn counters(&self) -> ListenerCounters {
        self.listener.counters()
    }

    /// Process a received TCP segment; see [`TcpListener::on_segment`].
    ///
    /// # Errors
    ///
    /// The reason why the segment was ignored; it is counted.
    pub fn on_segment(
        &mut self,
        now_ms: u64,
        source: IpAddress,
        destination: IpAddress,
        segment: &[u8],
    ) -> Result<(), NetError> {
        self.listener
            .on_segment(now_ms, source, destination, segment)
    }

    /// Read what has arrived and answer complete requests.
    pub fn poll(&mut self, now_ms: u64) {
        let limit = (!self.listener.timers_held()).then_some(self.request_ms);
        while let Some(id) = self.listener.accept() {
            self.sessions[id.slot()].begin(now_ms, id);
        }
        for session in &mut self.sessions {
            let Some(id) = session.id else { continue };
            match self.listener.connection(id) {
                Some(connection) => session.serve(now_ms, limit, connection),
                None => session.id = None,
            }
        }
    }

    /// Write the next TCP segment to send into `out`; see
    /// [`TcpListener::poll_transmit`].
    ///
    /// # Errors
    ///
    /// [`NetError::BufferTooSmall`] if `out` cannot hold any segment.
    pub fn poll_transmit(
        &mut self,
        now_ms: u64,
        out: &mut [u8],
    ) -> Result<Option<Outgoing>, NetError> {
        self.listener.poll_transmit(now_ms, out)
    }

    /// End every connection between these two addresses without telling the
    /// peer; see [`TcpListener::give_up`].
    pub fn give_up(&mut self, local: IpAddress, remote: IpAddress) {
        self.listener.give_up(local, remote);
    }

    /// Let all time limits stand still, or run again; see
    /// [`TcpListener::hold_timers`].
    pub fn hold_timers(&mut self, hold: bool) {
        self.listener.hold_timers(hold);
    }

    /// Run the timers while nothing can be sent, as when the link is down.
    pub fn on_tick(&mut self, now_ms: u64) {
        self.listener.on_tick(now_ms);
    }
}

impl Session {
    fn begin(&mut self, now_ms: u64, id: ConnectionId) {
        self.id = Some(id);
        self.since = now_ms;
        self.parser.reset();
        self.sent = None;
    }

    /// `request_ms` is the time limit, or `None` while it does not count.
    fn serve(&mut self, now_ms: u64, request_ms: Option<u64>, connection: &mut TcpConnection) {
        if self.sent.is_none() {
            let ended = self.read(connection);
            let late = request_ms.is_some_and(|ms| now_ms.saturating_sub(self.since) >= ms);
            let answer = match self.answer() {
                Some(answer) => answer,
                None if late && self.parser.has_started() => Answer::Refused(Refusal::Timeout),
                None if ended => return self.end(now_ms, connection),
                None if late => {
                    // Never said a word and may be gone: free the slot now.
                    connection.abort();
                    self.id = None;
                    return;
                }
                None => return,
            };
            self.response.set(answer, self.parser.method());
            self.sent = Some(0);
        }
        self.write(now_ms, connection);
    }

    /// Feed the parser with everything that has arrived. Returns whether the
    /// client has closed its side.
    fn read(&mut self, connection: &mut TcpConnection) -> bool {
        let mut piece = [0u8; 512];
        // Ends: reading empties a fixed buffer that nothing refills meanwhile.
        loop {
            match connection.receive(&mut piece) {
                Ok(0) => return true,
                Ok(count) => {
                    self.parser.feed(&piece[..count]);
                }
                Err(_) => return false,
            }
        }
    }

    /// The answer, as soon as it is certain. No path served so far has a use
    /// for a body, so none is waited for.
    fn answer(&self) -> Option<Answer> {
        match self.parser.status() {
            Status::Head => None,
            Status::Refused(refusal) => Some(Answer::Refused(refusal)),
            Status::Body | Status::Complete => self.parser.request().map(|r| route(&r)),
        }
    }

    fn write(&mut self, now_ms: u64, connection: &mut TcpConnection) {
        let sent = self.sent.unwrap_or(0);
        let rest = &self.response.as_bytes()[sent..];
        match connection.send(rest) {
            Ok(count) if count < rest.len() => self.sent = Some(sent + count),
            _ => self.end(now_ms, connection),
        }
    }

    /// Close the connection. TCP still delivers what was handed to it.
    fn end(&mut self, now_ms: u64, connection: &mut TcpConnection) {
        // Fails only if the connection is closed already.
        let _ = connection.finish(now_ms);
        self.id = None;
    }
}

fn route(request: &Request<'_>) -> Answer {
    match (request.path, request.method) {
        ("/health", Method::Get) => Answer::Healthy,
        ("/health", _) => Answer::Refused(Refusal::MethodNotAllowed),
        _ => Answer::Refused(Refusal::NotFound),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tcp::testutil::*;
    use crate::tcp::TcpState;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    const HEALTH: &str = "GET /health HTTP/1.1\r\nHost: board\r\n\r\n";
    const HEALTHY: &str = r#"{"status":"healthy"}"#;

    impl Host for HttpServer {
        fn take(&mut self, now: u64, source: IpAddress, destination: IpAddress, bytes: &[u8]) {
            let _ = self.on_segment(now, source, destination, bytes);
        }
        fn give(&mut self, now: u64, out: &mut [u8]) -> Option<Outgoing> {
            self.poll(now);
            self.poll_transmit(now, out).unwrap()
        }
    }

    fn server(config: HttpConfig) -> HttpServer {
        let config = HttpConfig {
            port: PORT,
            ..config
        };
        HttpServer::new(config, sequence_source(3)).unwrap()
    }

    fn connect(link: &Link, port: u16) -> TcpConnection {
        let config = TcpConfig {
            opening_ms: 20_000,
            ..TcpConfig::default()
        };
        let mut client = TcpConnection::new(config).unwrap();
        let numbers = sequence_source(9);
        client
            .connect(link.now, &numbers, client_end(port), server_end())
            .unwrap();
        client
    }

    /// Send `request` in pieces of `piece` bytes, one per millisecond, and
    /// read until the server closes.
    fn fetch(
        link: &mut Link,
        server: &mut HttpServer,
        port: u16,
        request: &[u8],
        piece: usize,
    ) -> String {
        let mut client = connect(link, port);
        let mut pieces = request.chunks(piece);
        let (mut got, mut out) = (Vec::new(), [0u8; 300]);
        let started = link.now;
        loop {
            assert!(link.now < started + 60_000, "no end");
            link.step(&mut client, server);
            if client.state().can_send() {
                if let Some(piece) = pieces.next() {
                    assert_eq!(client.send(piece), Ok(piece.len()));
                }
            }
            match client.receive(&mut out) {
                Ok(0) => break,
                Ok(count) => got.extend_from_slice(&out[..count]),
                Err(NetError::NoData) => {}
                Err(_) => assert_eq!(client.state(), TcpState::SynSent, "cut off"),
            }
        }
        client.finish(link.now).unwrap();
        while client.state() != TcpState::Closed {
            assert!(link.now < started + 60_000, "no end");
            link.step(&mut client, server);
        }
        String::from_utf8(got).unwrap()
    }

    fn fetch_once(request: &str, piece: usize) -> String {
        let mut link = Link::new(1, Faults::default());
        let mut server = server(HttpConfig::default());
        fetch(&mut link, &mut server, 4000, request.as_bytes(), piece)
    }

    #[test]
    fn a_good_request() {
        let answer = fetch_once(HEALTH, 1000);
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
        assert!(answer.contains("Content-Type: application/json\r\n"));
        assert!(answer.ends_with(&format!("\r\n\r\n{HEALTHY}")), "{answer}");
    }

    #[test]
    fn one_byte_per_segment() {
        assert_eq!(fetch_once(HEALTH, 1), fetch_once(HEALTH, 1000));
    }

    #[test]
    fn other_methods_and_paths() {
        for (line, status) in [
            ("POST /health", "405"),
            ("DELETE /health", "405"),
            ("GET /", "404"),
            ("GET /healthz", "404"),
            ("GET /health/", "404"),
            ("POST /v1/chat/completions", "404"),
            ("GET /health?verbose", "200"),
        ] {
            let answer = fetch_once(&format!("{line} HTTP/1.1\r\nHost: b\r\n\r\n"), 1000);
            let start = format!("HTTP/1.1 {status} ");
            assert!(answer.starts_with(&start), "{line}: {answer}");
        }
    }

    #[test]
    fn head_gets_no_body() {
        let answer = fetch_once("HEAD /health HTTP/1.1\r\nHost: b\r\n\r\n", 1000);
        assert!(answer.starts_with("HTTP/1.1 405 "));
        assert!(answer.ends_with("\r\n\r\n"), "{answer}");
    }

    /// The error arrives although the client goes on sending far more than
    /// the server would store.
    #[test]
    fn oversized_requests_are_answered_and_not_read() {
        let long = "x".repeat(15_000);
        for (request, status) in [
            (format!("GET /{long} HTTP/1.1\r\n\r\n"), "414"),
            (format!("GET / HTTP/1.1\r\nA: {long}\r\n\r\n"), "431"),
            (
                format!("POST / HTTP/1.1\r\nHost: b\r\nContent-Length: 1000000\r\n\r\n{long}"),
                "413",
            ),
        ] {
            let answer = fetch_once(&request, 1000);
            let start = format!("HTTP/1.1 {status} ");
            assert!(answer.starts_with(&start), "{answer}");
            assert!(answer.ends_with("\"}"), "{answer}");
        }
    }

    #[test]
    fn a_slow_request_times_out() {
        let answer = fetch_once("GET /health HTTP/1.1\r\nHost:", 1000);
        assert!(answer.starts_with("HTTP/1.1 408 "), "{answer}");
    }

    #[test]
    fn a_client_that_says_nothing_is_cut_off() {
        let mut link = Link::new(1, Faults::default());
        let mut server = server(HttpConfig::default());
        let mut client = connect(&link, 4000);
        let started = link.now;
        while client.state() != TcpState::Closed {
            link.step(&mut client, &mut server);
            assert!(link.now < started + 10_100);
        }
        assert!(link.now >= started + 10_000);
    }

    #[test]
    fn a_client_that_closes_early_gets_nothing() {
        let mut link = Link::new(1, Faults::default());
        let mut server = server(HttpConfig::default());
        let mut client = connect(&link, 4000);
        while client.state() != TcpState::Established {
            link.step(&mut client, &mut server);
        }
        client.send(b"GET /hea").unwrap();
        client.close(link.now).unwrap();
        for _ in 0..10 {
            link.step(&mut client, &mut server);
        }
        assert_eq!(client.receive_len(), 0);
        assert_eq!(client.state(), TcpState::TimeWait);
    }

    /// Clients that connect and stay silent fill every slot, yet only for the
    /// request time.
    #[test]
    fn silent_clients_do_not_block_the_server_for_good() {
        let mut link = Link::new(1, Faults::default());
        let mut server = server(HttpConfig {
            connections: 3,
            ..HttpConfig::default()
        });
        let mut silent: Vec<TcpConnection> = (0..3).map(|i| connect(&link, 5000 + i)).collect();
        for client in &mut silent {
            for _ in 0..5 {
                link.step(client, &mut server);
            }
            assert_eq!(client.state(), TcpState::Established);
        }
        let started = link.now;
        let answer = fetch(&mut link, &mut server, 4000, HEALTH.as_bytes(), 1000);
        assert!(answer.ends_with(HEALTHY));
        assert!(link.now - started > 9_000, "there was a free slot");
    }

    /// A client that keeps its side open gives up its slot once it has the
    /// answer.
    #[test]
    fn a_client_that_never_closes_does_not_keep_the_slot() {
        let mut link = Link::new(1, Faults::default());
        let mut server = server(HttpConfig {
            connections: 1,
            ..HttpConfig::default()
        });
        let mut lazy = connect(&link, 4000);
        while lazy.state() != TcpState::CloseWait {
            link.step(&mut lazy, &mut server);
            if lazy.state() == TcpState::Established && lazy.send_room() == 16 * 1024 {
                lazy.send(HEALTH.as_bytes()).unwrap();
            }
            assert!(link.now < 2_000);
        }
        link.step(&mut lazy, &mut server);
        link.step(&mut lazy, &mut server);
        let started = link.now;
        let answer = fetch(&mut link, &mut server, 4001, HEALTH.as_bytes(), 1000);
        assert!(answer.ends_with(HEALTHY));
        assert!(link.now - started < 1_000, "had to wait for the slot");
    }

    /// More requests than slots, one after the other, on a link that loses,
    /// repeats and reorders.
    #[test]
    fn many_requests_over_a_bad_link() {
        let faults = Faults {
            lose: [5, 5],
            repeat: 5,
            jitter: 5,
        };
        let mut link = Link::new(11, faults);
        let mut server = server(HttpConfig::default());
        for port in 4000..4200 {
            let answer = fetch(&mut link, &mut server, port, HEALTH.as_bytes(), 20);
            assert!(answer.ends_with(HEALTHY), "{port}: {answer}");
        }
    }
}
