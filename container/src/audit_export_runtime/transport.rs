// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! `TlsGrpcTransport` — implements
//! `audit_export::immudb::transport::GrpcTransport` over
//! `smallaios-net::http2` framing and an abstract
//! [`TlsStreamLike`] stream.
//!
//! This module is the integration seam between the audit-export
//! pipeline and the TLS 1.3 client. The concrete implementation is
//! [`tls_client::std_io::TcpTlsStream`] (`tls-tcp-client-v1`
//! Phase 7), bridged onto [`TlsStreamLike`] by the `impl` below;
//! [`connect_immudb`] builds one from an operator [`Config`].
//! Tests still drive the trait over an in-memory mock stream so the
//! HTTP/2 framing logic is exercised without a live peer.
//!
//! ## Wire protocol
//!
//! For each `unary_call`:
//!
//! 1. If this is the first call on the connection, write the
//!    HTTP/2 connection preface and SETTINGS disabling dynamic
//!    header tables and server push.
//! 2. Build the request HEADERS block via
//!    `net::http2::hpack::encode_block` with the four
//!    pseudo-headers (`:method POST`, `:scheme https`,
//!    `:authority`, `:path`) followed by the regular headers
//!    the caller provided.
//! 3. Send HEADERS (END_HEADERS, no END_STREAM) + DATA (with
//!    END_STREAM) on the next odd stream id.
//! 4. Read response frames: HEADERS (initial response,
//!    END_HEADERS), one or more DATA frames concatenated,
//!    HEADERS (trailers, END_STREAM). A single HEADERS frame with
//!    END_STREAM is a trailers-only response: it is both the
//!    initial headers and the trailers, so its `grpc-status`
//!    counts. It may arrive before the request is fully sent.
//! 5. Decode response HEADERS blocks; build a `UnaryResponse`.
//!
//! A connection that ends early (EOF, GOAWAY, a reset of the
//! request stream) is a retryable [`TransportError::Io`]. The class
//! of every failure, with its source, is in `docs/tls-client.md` (TLS)
//! and `docs/verifiable-audit-log.md` (HTTP/2 and gRPC).
//!
//! Anything that arrives outside this dance — server push,
//! PRIORITY, unknown frame types, dynamic-table HPACK — is
//! refused per the `net::http2` design.

use audit_export::immudb::transport::{
    GrpcTransport, Header as GrpcHeader, TransportError, UnaryResponse,
};
use smallaios_audit_export as audit_export;
use smallaios_audit_export::config::Config;
use smallaios_net::http2::{
    frame::{
        build_data, build_goaway, build_headers, build_rst_stream, build_settings,
        build_window_update, flags, FrameHeader, FrameType,
    },
    grpc::{DEFAULT_MAX_MESSAGE_LEN, PREFIX_LEN},
    hpack::{decode_block, encode_block, Header as HpackHeader},
    stream::Stream,
    Http2Error, CONNECTION_PREFACE, DEFAULT_INITIAL_WINDOW_SIZE, MAX_FRAME_PAYLOAD,
};
use smallaios_tls_client as tls_client;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tls_client::cert::verify::TrustStoreVerifier;
use tls_client::handshake::driver::ClientConfig;
use tls_client::std_io::{TcpTlsStream, TlsStream, TlsTimeouts};
use tls_client::trust::TrustStore;
use tls_client::TlsClientError;

/// immudb's default gRPC port, used when `endpoint` omits one.
const DEFAULT_IMMUDB_PORT: u16 = 3322;

/// RFC 9113 §7 GOAWAY error code for a protocol violation.
const PROTOCOL_ERROR: u32 = 0x1;

/// RFC 9113 §7 RST_STREAM error code for a stream the client gives up.
const CANCEL: u32 = 0x8;

/// Deadlines for the immudb TLS connection.
///
/// The exporter is a background pipeline with its own backoff, so the
/// right failure mode for an unresponsive endpoint is a prompt
/// transient error, not a blocked thread. A timeout maps to the
/// transient class, so the endpoint is retried under the operator's
/// `backoff_*_ms` policy instead of wedging export.
///
/// These bound a *single* attempt and are deliberately independent of
/// `backoff_*_ms`, which paces the interval *between* attempts.
///
/// Not operator-configurable yet: making these `immudb.toml` keys
/// means new schema, validation bounds, and spec deltas, which is
/// tracked as a follow-on rather than folded into Phase 8.
const TLS_TIMEOUTS: TlsTimeouts = TlsTimeouts {
    connect: Duration::from_secs(10),
    read: Duration::from_secs(30),
    write: Duration::from_secs(30),
};

/// Longest one TLS handshake or one unary RPC may take in total.
///
/// [`TLS_TIMEOUTS`] bounds each socket read and write, so a peer that keeps
/// sending something (HTTP/2 PING frames, single bytes) could hold an RPC open
/// forever, and with it `Running::stop`, which joins the worker thread.
///
/// Two minutes does not cut off a legitimate slow reply. A server that is
/// silent for 30 seconds already fails the read timeout, which leaves at least
/// 90 seconds to move the request. The largest one is 4 MiB, so it needs an
/// uplink of about 0.4 Mbit/s; the default 100-record batch needs a tenth of
/// that. An RPC cut off here is retried like any other timeout.
///
/// One exporter operation makes at most five RPCs over one new connection: a
/// write after a lost connection authenticates the saved state again first.
const RPC_DEADLINE: Duration = Duration::from_secs(120);

/// A TCP socket whose reads and writes all end by one deadline.
///
/// It sits below TLS because the TLS stream itself loops on the socket until
/// it has a complete record.
pub struct DeadlineSocket {
    sock: TcpStream,
    deadline: Instant,
    /// Timeouts currently installed on `sock`.
    read_timeout: Duration,
    write_timeout: Duration,
}

impl DeadlineSocket {
    /// `sock` must already carry the timeouts of [`TLS_TIMEOUTS`].
    fn new(sock: TcpStream, deadline: Instant) -> Self {
        Self {
            sock,
            deadline,
            read_timeout: TLS_TIMEOUTS.read,
            write_timeout: TLS_TIMEOUTS.write,
        }
    }

    /// Time the next socket call may block, at most `limit`.
    fn budget(&self, limit: Duration) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left.min(limit))
    }
}

/// Report a socket timeout that the deadline had `shortened` as `TimedOut`.
fn deadline_error(error: io::Error, shortened: bool) -> io::Error {
    if shortened && error.kind() == io::ErrorKind::WouldBlock {
        io::ErrorKind::TimedOut.into()
    } else {
        error
    }
}

impl Read for DeadlineSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let timeout = self.budget(TLS_TIMEOUTS.read)?;
        if timeout != self.read_timeout {
            self.sock.set_read_timeout(Some(timeout))?;
            self.read_timeout = timeout;
        }
        let shortened = timeout < TLS_TIMEOUTS.read;
        self.sock
            .read(buf)
            .map_err(|e| deadline_error(e, shortened))
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let timeout = self.budget(TLS_TIMEOUTS.write)?;
        if timeout != self.write_timeout {
            self.sock.set_write_timeout(Some(timeout))?;
            self.write_timeout = timeout;
        }
        let shortened = timeout < TLS_TIMEOUTS.write;
        self.sock
            .write(buf)
            .map_err(|e| deadline_error(e, shortened))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// The exporter's production connection.
pub type ImmudbStream = TlsStream<DeadlineSocket>;

/// Post-handshake TLS read/write contract.
///
/// The production implementor is [`ImmudbStream`]; see the `impl` below.
///
/// Implementors guarantee:
/// - TLS 1.3 minimum on the wire (TLS 1.2 and below MUST be
///   rejected at handshake).
/// - End-of-stream on the underlying TCP connection surfaces
///   as `Ok(0)` on `read`.
/// - A `close` call sends the close-notify alert.
///
/// The post-handshake stream is `Read + Write`; any state
/// machine (handshake, key rotation, close-notify) lives below
/// the trait implementation.
pub trait TlsStreamLike: Read + Write {
    /// Close the stream — sends close-notify and shuts the
    /// underlying transport. After `close`, no further reads
    /// or writes are valid.
    fn close(&mut self) -> io::Result<()>;

    /// Fail every read and write from `deadline` on with `TimedOut`, even if
    /// the peer keeps sending. The default ignores it: a stream without this
    /// method has no bound on a whole RPC.
    fn set_deadline(&mut self, _deadline: Instant) {}
}

impl TlsStreamLike for ImmudbStream {
    fn close(&mut self) -> io::Result<()> {
        ImmudbStream::close(self)
    }

    fn set_deadline(&mut self, deadline: Instant) {
        self.get_mut().deadline = deadline;
    }
}

/// Bridge the `tls-client` data-phase stream onto the transport's
/// stream contract. `TcpTlsStream` already satisfies `Read + Write`
/// and emits `close_notify` from its inherent `close`; this impl
/// only re-exposes it through the trait.
impl TlsStreamLike for TcpTlsStream {
    fn close(&mut self) -> io::Result<()> {
        TcpTlsStream::close(self)
    }
}

/// How the audit pipeline should react to a TLS failure
/// (`tls-tcp-client-v1` task 7.4).
///
/// A transient fault is worth another attempt after backoff; a
/// policy failure — untrusted chain, expired cert, name mismatch,
/// PQC downgrade — will fail identically on every retry and must
/// not be retried. [`map_tls_error`] carries the class into the
/// [`TransportError`] that the worker acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsRetryClass {
    /// Transient — back off and retry.
    Retry,
    /// Deterministic policy failure — do not retry.
    HardFail,
}

/// Classify a TLS error per `tls-tcp-client-v1` design.md D9 and task
/// 7.4: `TcpConnect` / `Io` / `BadHandshake` are transient; every other
/// variant is a deterministic policy failure.
pub fn tls_retry_class(e: &TlsClientError) -> TlsRetryClass {
    match e {
        TlsClientError::TcpConnect | TlsClientError::Io | TlsClientError::BadHandshake => {
            TlsRetryClass::Retry
        }
        _ => TlsRetryClass::HardFail,
    }
}

/// Map a [`TlsClientError`] onto the pipeline's [`TransportError`].
///
/// The retry class survives: every [`TlsRetryClass::Retry`] error becomes
/// `ConnectFailed` or `Io`, which the worker retries, and every
/// [`TlsRetryClass::HardFail`] error becomes `TlsHandshake`, which halts
/// export. In particular a peer that closes TCP during the handshake
/// (`BadHandshake`) is retried.
pub fn map_tls_error(e: TlsClientError) -> TransportError {
    match (tls_retry_class(&e), e) {
        (TlsRetryClass::Retry, TlsClientError::TcpConnect) => TransportError::ConnectFailed,
        (TlsRetryClass::Retry, _) => TransportError::Io,
        (TlsRetryClass::HardFail, _) => TransportError::TlsHandshake,
    }
}

/// Split an operator `endpoint` into a `(host, port)` pair.
///
/// Accepts `https://host[:port]`; the scheme is mandatory and
/// already enforced by `Config::validate`, so a missing one is a
/// caller bug rather than operator error. A bracketed IPv6 literal
/// (`https://[::1]:3322`) keeps its brackets stripped so the host
/// can be fed to `TcpStream::connect` and the SNI check.
pub(super) fn parse_endpoint(endpoint: &str) -> Result<(&str, u16), TransportError> {
    let rest = endpoint
        .strip_prefix("https://")
        .ok_or(TransportError::ConnectFailed)?;
    // Trim any path/query the operator appended.
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    if authority.is_empty() {
        return Err(TransportError::ConnectFailed);
    }

    // Bracketed IPv6 literal.
    if let Some(after) = authority.strip_prefix('[') {
        let (host, tail) = after.split_once(']').ok_or(TransportError::ConnectFailed)?;
        if host.is_empty() {
            return Err(TransportError::ConnectFailed);
        }
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().map_err(|_| TransportError::ConnectFailed)?,
            None if tail.is_empty() => DEFAULT_IMMUDB_PORT,
            None => return Err(TransportError::ConnectFailed),
        };
        return Ok((host, port));
    }

    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Ok((
            host,
            port.parse().map_err(|_| TransportError::ConnectFailed)?,
        )),
        Some(_) => Err(TransportError::ConnectFailed),
        None => Ok((authority, DEFAULT_IMMUDB_PORT)),
    }
}

/// Decode the operator's 64-hex-char pinned SPKI fingerprint.
/// `Config::validate` already enforces the length and alphabet, so
/// a failure here means the caller skipped validation.
pub(super) fn parse_fingerprint(hex: &str) -> Result<[u8; 32], TransportError> {
    if hex.len() != 64 {
        return Err(TransportError::TlsHandshake);
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = (bytes[i * 2] as char)
            .to_digit(16)
            .ok_or(TransportError::TlsHandshake)?;
        let lo = (bytes[i * 2 + 1] as char)
            .to_digit(16)
            .ok_or(TransportError::TlsHandshake)?;
        *slot = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

/// SNI is omitted for IP literals (RFC 6066 §3).
fn sni_for(host: &str) -> Option<&str> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        None
    } else {
        Some(host)
    }
}

/// Seconds since the Unix epoch, or `0` when the host clock is
/// before it. `TrustStoreVerifier` treats a low value as an
/// unsynchronized clock and applies the design.md D8 policy.
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Trust-store file permissions must be `0640` or stricter —
/// owner read/write, group read, nothing for world, never
/// executable (`tls-tcp-client-v1` task 10.4, defense-in-depth).
///
/// The anchors are public certificates, so this is not about
/// secrecy: a bundle the whole host can write to (or that arrived
/// world-writable from a sloppy provisioning step) is a bundle an
/// unprivileged process could swap an attacker CA into. Matching
/// the mgmt loader's mode-stricter-than-declared rule, stricter
/// modes (e.g. `0600`) pass; any extra bit refuses the store.
///
/// Non-Unix hosts have no mode bits to check; the guard is a
/// no-op there.
#[cfg(unix)]
fn trust_store_permissions_ok(mode: u32) -> bool {
    // Bits outside 0640: world rwx, group wx, owner x.
    mode & 0o137 == 0
}

/// Read and validate only local trust material; never performs DNS or socket
/// work. Startup preflight and each actual TLS connection share this loader.
/// File checks apply to the same no-follow descriptor whose bytes are read.
pub(super) fn load_trust_store(config: &Config) -> Result<TrustStore, TransportError> {
    const MAX_TRUST_STORE_BYTES: u64 = 1024 * 1024;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(&config.trust_store_path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            TransportError::ConnectFailed
        } else {
            TransportError::TlsHandshake
        }
    })?;
    let metadata = file.metadata().map_err(|_| TransportError::TlsHandshake)?;
    if !metadata.is_file() || metadata.len() > MAX_TRUST_STORE_BYTES {
        return Err(TransportError::TlsHandshake);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Public CA bundles may be provisioned by root or this process's UID,
        // but must not be writable through another untrusted owner's account.
        // SAFETY: geteuid has no arguments, cannot fail and retains no memory.
        let uid = unsafe { libc::geteuid() };
        if !trust_store_permissions_ok(metadata.mode())
            || metadata.mode() & 0o7000 != 0
            || metadata.nlink() != 1
            || ![0, uid].contains(&metadata.uid())
        {
            return Err(TransportError::TlsHandshake);
        }
    }
    let mut pem = String::new();
    file.take(MAX_TRUST_STORE_BYTES + 1)
        .read_to_string(&mut pem)
        .map_err(|_| TransportError::TlsHandshake)?;
    if pem.len() as u64 > MAX_TRUST_STORE_BYTES {
        return Err(TransportError::TlsHandshake);
    }
    let mut trust = TrustStore::from_pem(&pem).map_err(|_| TransportError::TlsHandshake)?;
    let pin = parse_fingerprint(&config.server_pubkey_fingerprint)?;
    // The verifier pins the CA anchor's complete DER hash, not SPKI or an
    // arbitrary leaf. A pin absent from the loaded CA set cannot validate any
    // connection and is a locally decidable configuration error.
    if !trust
        .anchors()
        .iter()
        .any(|anchor| anchor.fingerprint == pin)
    {
        return Err(TransportError::TlsHandshake);
    }
    trust.set_pin(pin);
    Ok(trust)
}

/// Open a TLS 1.3 connection to the configured immudb endpoint
/// (`tls-tcp-client-v1` task 8.2).
///
/// Bridges three operator settings into the TLS client:
/// - `endpoint` → TCP target and SNI name,
/// - `trust_store_path` → PEM anchor bundle,
/// - `server_pubkey_fingerprint` → pinned TLS trust-anchor certificate DER hash,
/// - `require_pqc` → hybrid X25519+ML-KEM-768 enforcement.
///
/// `Config::validate` must have been called first; this function
/// treats a malformed endpoint or fingerprint as a hard error
/// rather than re-reporting operator-config problems.
///
/// On failure [`map_tls_error`] turns the [`TlsClientError`] into a
/// [`TransportError`] of the same retry class.
///
/// Every blocking stage is bounded by [`TLS_TIMEOUTS`]: an immudb
/// endpoint that accepts the TCP connection and then goes silent
/// fails on the read deadline and is retried under the operator's
/// `backoff_*_ms` policy, rather than wedging the export pipeline.
/// [`RPC_DEADLINE`] bounds the handshake as a whole.
pub fn connect_immudb(config: &Config) -> Result<ImmudbStream, TransportError> {
    let (host, port) = parse_endpoint(&config.endpoint)?;

    let trust = load_trust_store(config)?;

    let verifier = TrustStoreVerifier::new(&trust, now_unix(), false);
    let client_config = ClientConfig {
        require_alpn_h2: true,
        server_name: sni_for(host),
        require_pqc: config.require_pqc,
    };

    ImmudbStream::connect_wrapped(host, port, client_config, &verifier, TLS_TIMEOUTS, |sock| {
        DeadlineSocket::new(sock, Instant::now() + RPC_DEADLINE)
    })
    .map_err(map_tls_error)
}

/// One client-side gRPC connection backed by a single
/// `TlsStreamLike` stream.
pub struct TlsGrpcTransport<S: TlsStreamLike> {
    stream: S,
    authority: String,
    next_stream_id: u32,
    preface_sent: bool,
    inbound_max_message_len: u32,
    send_window: i64,
    peer_initial_window: i64,
    rpc_deadline: Duration,
}

impl<S: TlsStreamLike> TlsGrpcTransport<S> {
    /// Construct over an already-handshaken TLS stream.
    /// `authority` is the `:authority` pseudo-header value
    /// (`host:port` from the operator's `endpoint`).
    pub fn new(stream: S, authority: impl Into<String>) -> Self {
        Self {
            stream,
            authority: authority.into(),
            next_stream_id: 1,
            preface_sent: false,
            inbound_max_message_len: DEFAULT_MAX_MESSAGE_LEN,
            send_window: i64::from(DEFAULT_INITIAL_WINDOW_SIZE),
            peer_initial_window: i64::from(DEFAULT_INITIAL_WINDOW_SIZE),
            rpc_deadline: RPC_DEADLINE,
        }
    }

    /// Configure the maximum size we'll accept on an inbound
    /// gRPC message. Default matches immudb's `MaxRecvMsgSize`.
    pub fn with_max_message_len(mut self, max: u32) -> Self {
        self.inbound_max_message_len = max;
        self
    }

    fn allocate_stream_id(&mut self) -> u32 {
        let id = self.next_stream_id;
        // RFC 7540 § 5.1.1: client-initiated streams use odd ids.
        self.next_stream_id = self.next_stream_id.saturating_add(2);
        id
    }

    fn send_preface(&mut self) -> io::Result<()> {
        if self.preface_sent {
            return Ok(());
        }
        self.stream.write_all(CONNECTION_PREFACE)?;
        // The decoder keeps no dynamic table. Advertise that constraint
        // so peers encode every block independently.
        let settings = build_settings(false, &[(0x1, 0), (0x2, 0)]);
        self.stream.write_all(&settings)?;
        self.preface_sent = true;
        Ok(())
    }

    /// Read exactly one full frame (header + payload) from the
    /// stream into `out`. Returns the parsed header.
    ///
    /// A refused frame type — `PUSH_PROMISE` (0x5) or anything
    /// unknown — is an RFC 9113 §8.4 connection error: answer
    /// `GOAWAY` with `PROTOCOL_ERROR` and drop the connection
    /// (spec scenario "HTTP/2 server push refused"). Both writes
    /// are best-effort; the connection is dead either way.
    fn read_frame(&mut self, out: &mut Vec<u8>) -> Result<FrameHeader, TransportError> {
        let mut header_buf = [0u8; 9];
        read_exact(&mut self.stream, &mut header_buf).map_err(map_io)?;
        let header = match FrameHeader::parse(&header_buf) {
            Ok(h) => h,
            Err(Http2Error::RefusedFrameType) => {
                // last_stream_id = 0: we never process a
                // server-initiated stream.
                let _ = self.stream.write_all(&build_goaway(0, PROTOCOL_ERROR));
                let _ = self.stream.close();
                return Err(TransportError::Http2);
            }
            Err(_) => return Err(TransportError::Http2),
        };
        if header.length as usize > MAX_FRAME_PAYLOAD {
            return Err(TransportError::Http2);
        }
        out.resize(header.length as usize, 0);
        if !out.is_empty() {
            read_exact(&mut self.stream, out).map_err(map_io)?;
        }
        Ok(header)
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.stream.write_all(bytes).map_err(map_io)
    }
}

/// Outcome of dispatching a single inbound response frame.
enum FrameOutcome {
    /// Keep reading frames.
    Continue,
    /// Response is complete; carries the resolved trailers.
    Done(Vec<GrpcHeader>),
}

/// Mutable response-accumulation state shared across the
/// frame-dispatch loop in `unary_call`.
struct ResponseState {
    stream_id: u32,
    stream_state: Stream,
    initial_headers: Option<Vec<GrpcHeader>>,
    response_body: Vec<u8>,
}

impl<S: TlsStreamLike> TlsGrpcTransport<S> {
    /// Build the HEADERS block: pseudo-headers in fixed order
    /// (per RFC 7540 § 8.1.2.3) followed by user headers.
    fn build_request_headers(&self, full_method: &str, headers: &[GrpcHeader]) -> Vec<HpackHeader> {
        let mut all_headers: Vec<HpackHeader> = Vec::with_capacity(4 + headers.len());
        all_headers.push(HpackHeader {
            name: ":method".into(),
            value: "POST".into(),
        });
        all_headers.push(HpackHeader {
            name: ":scheme".into(),
            value: "https".into(),
        });
        all_headers.push(HpackHeader {
            name: ":authority".into(),
            value: self.authority.clone(),
        });
        all_headers.push(HpackHeader {
            name: ":path".into(),
            value: full_method.into(),
        });
        for h in headers {
            all_headers.push(HpackHeader {
                name: h.name.clone(),
                value: h.value.clone(),
            });
        }
        all_headers
    }

    /// Apply the peer's initial stream window and acknowledge SETTINGS.
    fn handle_settings_frame(
        &mut self,
        header: &FrameHeader,
        payload: &[u8],
    ) -> Result<(), TransportError> {
        if header.stream_id != 0 || !payload.len().is_multiple_of(6) {
            return Err(TransportError::Http2);
        }
        if header.flags & flags::ACK != 0 && !payload.is_empty() {
            return Err(TransportError::Http2);
        }
        if header.flags & flags::ACK == 0 {
            for pair in payload.chunks_exact(6) {
                let id = u16::from_be_bytes([pair[0], pair[1]]);
                let value = u32::from_be_bytes([pair[2], pair[3], pair[4], pair[5]]);
                if id == 0x4 {
                    if value > 0x7fff_ffff {
                        return Err(TransportError::Http2);
                    }
                    self.peer_initial_window = i64::from(value);
                }
                if id == 0x5 && !(16_384..=16_777_215).contains(&value) {
                    return Err(TransportError::Http2);
                }
            }
            let ack = build_settings(true, &[]);
            self.write_all(&ack)?;
        }
        Ok(())
    }

    /// Echo PING with ACK if it isn't already an ACK.
    fn handle_ping_frame(
        &mut self,
        header: &FrameHeader,
        payload: &[u8],
    ) -> Result<(), TransportError> {
        if header.flags & flags::ACK == 0 && header.length == 8 {
            let mut data = [0u8; 8];
            data.copy_from_slice(payload);
            self.write_all(&smallaios_net::http2::frame::build_ping(true, data))?;
        }
        Ok(())
    }

    fn handle_headers_frame(
        &mut self,
        header: &FrameHeader,
        payload: &[u8],
        state: &mut ResponseState,
    ) -> Result<FrameOutcome, TransportError> {
        if header.stream_id != state.stream_id {
            return Err(TransportError::Http2);
        }
        let end_stream = header.flags & flags::END_STREAM != 0;
        if header.flags & flags::END_HEADERS == 0 {
            return Err(TransportError::Http2);
        }
        let decoded = decode_block(payload).map_err(|_| TransportError::Http2)?;
        let mapped: Vec<GrpcHeader> = decoded
            .into_iter()
            .map(|h| GrpcHeader::new(h.name, h.value))
            .collect();
        if state.initial_headers.is_none() {
            state
                .stream_state
                .recv_headers(end_stream)
                .map_err(|_| TransportError::Http2)?;
            state.initial_headers = Some(mapped.clone());
            if end_stream {
                // Trailers-only response: this block carries grpc-status.
                // Without an error status the empty body fails to decode.
                return Ok(FrameOutcome::Done(mapped));
            }
            Ok(FrameOutcome::Continue)
        } else {
            // Trailing HEADERS MUST carry END_STREAM.
            if !end_stream {
                return Err(TransportError::Http2);
            }
            state
                .stream_state
                .recv_headers(true)
                .map_err(|_| TransportError::Http2)?;
            Ok(FrameOutcome::Done(mapped))
        }
    }

    fn handle_data_frame(
        &mut self,
        header: &FrameHeader,
        payload: &[u8],
        state: &mut ResponseState,
    ) -> Result<FrameOutcome, TransportError> {
        if header.stream_id != state.stream_id {
            return Err(TransportError::Http2);
        }
        let end_stream = header.flags & flags::END_STREAM != 0;
        state
            .stream_state
            .recv_data(end_stream)
            .map_err(|_| TransportError::Http2)?;
        state.response_body.extend_from_slice(payload);
        if state.response_body.len() > (self.inbound_max_message_len as usize) + PREFIX_LEN {
            return Err(TransportError::Http2);
        }
        if end_stream {
            return Ok(FrameOutcome::Done(Vec::new()));
        }
        // Replenish connection-level window if we just consumed
        // a non-trivial DATA frame.
        if header.length > 0 {
            self.write_all(&build_window_update(0, header.length))?;
            self.write_all(&build_window_update(state.stream_id, header.length))?;
        }
        Ok(FrameOutcome::Continue)
    }

    /// Dispatch a single inbound frame, mutating `state` and
    /// emitting any required protocol responses.
    fn dispatch_response_frame(
        &mut self,
        header: &FrameHeader,
        payload: &[u8],
        state: &mut ResponseState,
    ) -> Result<FrameOutcome, TransportError> {
        match header.frame_type {
            FrameType::Settings => {
                self.handle_settings_frame(header, payload)?;
                Ok(FrameOutcome::Continue)
            }
            FrameType::Ping => {
                self.handle_ping_frame(header, payload)?;
                Ok(FrameOutcome::Continue)
            }
            FrameType::WindowUpdate => {
                let increment = window_increment(payload)?;
                if header.stream_id == 0 {
                    add_window(&mut self.send_window, increment)?;
                } else if header.stream_id > state.stream_id || header.stream_id.is_multiple_of(2) {
                    return Err(TransportError::Http2);
                }
                Ok(FrameOutcome::Continue)
            }
            // The peer ends the connection or this stream: a remote
            // transport failure, which follows backoff whatever the error
            // code says (verifiable-audit-log-v1 design.md D22). It may
            // answer this request or have been waiting since the last one.
            // The caller drops the connection. Whether the request was
            // processed does not matter: the retry repeats its keys.
            FrameType::GoAway if header.stream_id == 0 && payload.len() >= 8 => {
                Err(TransportError::Io)
            }
            FrameType::RstStream if header.stream_id != 0 && payload.len() == 4 => {
                if header.stream_id == state.stream_id {
                    state.stream_state.remote_reset();
                    return Err(TransportError::Io);
                }
                Ok(FrameOutcome::Continue)
            }
            FrameType::GoAway | FrameType::RstStream => Err(TransportError::Http2),
            FrameType::Headers => self.handle_headers_frame(header, payload, state),
            FrameType::Data => self.handle_data_frame(header, payload, state),
            FrameType::Continuation => {
                // We require END_HEADERS on the initial HEADERS
                // frame, so CONTINUATION is unexpected.
                Err(TransportError::Http2)
            }
        }
    }

    /// Read response frames until the stream completes,
    /// accumulating body DATA frames between the initial HEADERS
    /// and the trailing HEADERS. Returns the trailers.
    fn read_unary_response(
        &mut self,
        state: &mut ResponseState,
    ) -> Result<Vec<GrpcHeader>, TransportError> {
        let mut payload = Vec::new();
        loop {
            let header = self.read_frame(&mut payload)?;
            match self.dispatch_response_frame(&header, &payload, state)? {
                FrameOutcome::Continue => {}
                FrameOutcome::Done(trailers) => return Ok(trailers),
            }
        }
    }

    /// Split a request into legal DATA frames and honor both flow-control
    /// windows, including updates received while a large request is sent.
    /// Returns the trailers if the server completes its response while the
    /// rest of the request still waits for a window.
    fn send_body(
        &mut self,
        body: &[u8],
        state: &mut ResponseState,
    ) -> Result<Option<Vec<GrpcHeader>>, TransportError> {
        let stream_id = state.stream_id;
        let mut stream_window = self.peer_initial_window;
        let mut sent = 0;
        let mut payload = Vec::new();
        while sent < body.len() {
            if self.send_window <= 0 || stream_window <= 0 {
                let header = self.read_frame(&mut payload)?;
                match header.frame_type {
                    FrameType::Settings => {
                        let old = self.peer_initial_window;
                        self.handle_settings_frame(&header, &payload)?;
                        let adjusted = stream_window + self.peer_initial_window - old;
                        if adjusted > 0x7fff_ffff {
                            return Err(TransportError::Http2);
                        }
                        stream_window = adjusted;
                    }
                    FrameType::WindowUpdate if header.stream_id == stream_id => {
                        add_window(&mut stream_window, window_increment(&payload)?)?;
                    }
                    _ => {
                        if let FrameOutcome::Done(trailers) =
                            self.dispatch_response_frame(&header, &payload, state)?
                        {
                            // RFC 9113 §8.1: a server may answer before the
                            // request ends. Release the unfinished stream.
                            // Best effort: a dead connection must not hide the
                            // status, and the next RPC notices it anyway.
                            let _ = self.write_all(&build_rst_stream(stream_id, CANCEL));
                            return Ok(Some(trailers));
                        }
                    }
                }
                continue;
            }
            let count = (body.len() - sent)
                .min(16_384)
                .min(self.send_window as usize)
                .min(stream_window as usize);
            let end = sent + count;
            self.write_all(&build_data(stream_id, &body[sent..end], end == body.len()))?;
            self.send_window -= count as i64;
            stream_window -= count as i64;
            sent = end;
        }
        if body.is_empty() {
            self.write_all(&build_data(stream_id, &[], true))?;
        }
        Ok(None)
    }
}

fn window_increment(payload: &[u8]) -> Result<u32, TransportError> {
    let raw: [u8; 4] = payload.try_into().map_err(|_| TransportError::Http2)?;
    let increment = u32::from_be_bytes(raw) & 0x7fff_ffff;
    if increment == 0 {
        return Err(TransportError::Http2);
    }
    Ok(increment)
}

fn add_window(window: &mut i64, increment: u32) -> Result<(), TransportError> {
    let updated = *window + i64::from(increment);
    if updated > 0x7fff_ffff {
        return Err(TransportError::Http2);
    }
    *window = updated;
    Ok(())
}

impl<S: TlsStreamLike> GrpcTransport for TlsGrpcTransport<S> {
    fn unary_call(
        &mut self,
        full_method: &str,
        headers: &[GrpcHeader],
        body: &[u8],
    ) -> Result<UnaryResponse, TransportError> {
        // Refuse before sending even a partial request on the connection.
        if body.len() > DEFAULT_MAX_MESSAGE_LEN as usize + PREFIX_LEN {
            return Err(TransportError::Http2);
        }
        self.stream.set_deadline(Instant::now() + self.rpc_deadline);
        self.send_preface().map_err(map_io)?;

        let stream_id = self.allocate_stream_id();
        let mut stream_state = Stream::new(stream_id).map_err(|_| TransportError::Http2)?;

        let all_headers = self.build_request_headers(full_method, headers);
        let block = encode_block(&all_headers);

        stream_state
            .send_headers(false)
            .map_err(|_| TransportError::Http2)?;
        self.write_all(&build_headers(stream_id, &block, false, true))?;

        stream_state
            .send_data(true)
            .map_err(|_| TransportError::Http2)?;
        let mut state = ResponseState {
            stream_id,
            stream_state,
            initial_headers: None,
            response_body: Vec::new(),
        };
        let trailers = match self.send_body(body, &mut state)? {
            Some(trailers) => trailers,
            None => self.read_unary_response(&mut state)?,
        };
        Ok(UnaryResponse {
            initial_headers: state.initial_headers.unwrap_or_default(),
            body: state.response_body,
            trailers,
        })
    }
}

/// Classify a failed read or write on an established connection. A TLS error
/// keeps its own class, so a forged record (`Aead`) halts export while a lost
/// connection is retried.
fn map_io(e: io::Error) -> TransportError {
    if let Some(tls) = e.get_ref().and_then(|e| e.downcast_ref::<TlsClientError>()) {
        return map_tls_error(tls.clone());
    }
    match e.kind() {
        io::ErrorKind::TimedOut => TransportError::Timeout,
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::NotConnected
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::NetworkUnreachable => TransportError::ConnectFailed,
        _ => TransportError::Io,
    }
}

fn read_exact<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = r.read(&mut buf[filled..])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof"));
        }
        filled += n;
    }
    Ok(())
}

// Silence the unused-import lint when DEFAULT_INITIAL_WINDOW_SIZE
// is only indirectly referenced for documentation purposes.
#[allow(dead_code)]
const _USE_INITIAL_WINDOW: u32 = DEFAULT_INITIAL_WINDOW_SIZE;

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use smallaios_net::http2::frame::FrameType as FT;
    use std::io::Cursor;

    /// Mock stream: a reader from a Vec<u8> + a writer into another
    /// Vec<u8>. Lets us assert wire bytes the transport emits and
    /// feed it canned response frames.
    struct MockStream {
        read_buf: Cursor<Vec<u8>>,
        write_buf: Vec<u8>,
        closed: bool,
    }

    impl MockStream {
        fn new(inbound: Vec<u8>) -> Self {
            Self {
                read_buf: Cursor::new(inbound),
                write_buf: Vec::new(),
                closed: false,
            }
        }
    }

    impl Read for MockStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.read_buf.read(buf)
        }
    }

    impl Write for MockStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.write_buf.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl TlsStreamLike for MockStream {
        fn close(&mut self) -> io::Result<()> {
            self.closed = true;
            Ok(())
        }
    }

    /// Build a response frame sequence: SETTINGS ACK + initial
    /// HEADERS + DATA + trailing HEADERS.
    pub(crate) fn canned_unary_response(stream_id: u32, body: &[u8], grpc_status: &str) -> Vec<u8> {
        let mut out = Vec::new();
        // Server SETTINGS (empty).
        out.extend_from_slice(&build_settings(false, &[]));
        // Initial HEADERS.
        let initial = encode_block(&[
            HpackHeader {
                name: ":status".into(),
                value: "200".into(),
            },
            HpackHeader {
                name: "content-type".into(),
                value: "application/grpc+proto".into(),
            },
        ]);
        out.extend_from_slice(&build_headers(stream_id, &initial, false, true));
        // DATA.
        out.extend_from_slice(&build_data(stream_id, body, false));
        // Trailing HEADERS (grpc-status).
        let trailers = encode_block(&[HpackHeader {
            name: "grpc-status".into(),
            value: grpc_status.into(),
        }]);
        out.extend_from_slice(&build_headers(stream_id, &trailers, true, true));
        out
    }

    #[test]
    fn transport_sends_preface_then_request() {
        let response = canned_unary_response(1, b"hello", "0");
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "immudb.example.com:3322");
        let resp = t
            .unary_call("/svc/method", &[], b"\x00\x00\x00\x00\x05hello")
            .unwrap();
        // Connection preface MUST be the first 24 bytes sent.
        assert!(t.stream.write_buf.starts_with(CONNECTION_PREFACE));
        assert_eq!(resp.grpc_status(), 0);
        assert_eq!(resp.body, b"hello");
        assert!(t.stream.write_buf[CONNECTION_PREFACE.len()..]
            .starts_with(&build_settings(false, &[(1, 0), (2, 0)])));
    }

    /// Frames a client wrote on one connection, after its preface.
    pub(crate) fn written_frames(written: &[u8]) -> Vec<(FrameHeader, Vec<u8>)> {
        let mut cursor = CONNECTION_PREFACE.len();
        let mut frames = Vec::new();
        while cursor < written.len() {
            let header = FrameHeader::parse(&written[cursor..cursor + 9]).unwrap();
            cursor += 9;
            let end = cursor + header.length as usize;
            frames.push((header, written[cursor..end].to_vec()));
            cursor = end;
        }
        frames
    }

    #[test]
    fn large_request_fragments_and_waits_for_both_send_windows() {
        let mut inbound = build_window_update(0, 65_535);
        inbound.extend(build_window_update(1, 65_535));
        inbound.extend(canned_unary_response(1, b"ok", "0"));
        let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "localhost");
        let body = vec![0xa5; 96 * 1024];
        transport.unary_call("/service/method", &[], &body).unwrap();
        let frames = written_frames(&transport.stream.write_buf);
        let data: Vec<_> = frames
            .iter()
            .filter(|(header, _)| header.frame_type == FT::Data)
            .collect();
        assert!(data.len() > 1);
        assert!(data.iter().all(|(header, _)| header.length <= 16_384));
        assert!(data[..data.len() - 1]
            .iter()
            .all(|(header, _)| header.flags & flags::END_STREAM == 0));
        assert_ne!(data.last().unwrap().0.flags & flags::END_STREAM, 0);
        assert_eq!(
            data.iter()
                .flat_map(|(_, payload)| payload.iter().copied())
                .collect::<Vec<_>>(),
            body
        );
        assert_eq!(transport.send_window, 2 * 65_535 - body.len() as i64);
    }

    #[test]
    fn response_replenishes_stream_and_connection_windows() {
        let mut inbound = build_headers(
            1,
            &encode_block(&[HpackHeader {
                name: ":status".into(),
                value: "200".into(),
            }]),
            false,
            true,
        );
        for _ in 0..5 {
            inbound.extend(build_data(1, &[7; 16_384], false));
        }
        inbound.extend(build_headers(
            1,
            &encode_block(&[HpackHeader {
                name: "grpc-status".into(),
                value: "0".into(),
            }]),
            true,
            true,
        ));
        let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "localhost");
        assert_eq!(
            transport
                .unary_call("/service/method", &[], &[])
                .unwrap()
                .body
                .len(),
            5 * 16_384
        );
        let frames = written_frames(&transport.stream.write_buf);
        for stream in [0, 1] {
            let updates: Vec<_> = frames
                .iter()
                .filter(|(header, _)| {
                    header.frame_type == FT::WindowUpdate && header.stream_id == stream
                })
                .collect();
            assert_eq!(updates.len(), 5);
            assert!(updates
                .iter()
                .all(|(_, payload)| window_increment(payload).unwrap() == 16_384));
        }
    }

    #[test]
    fn window_updates_reject_zero_overflow_and_future_streams() {
        for frame in [
            build_window_update(0, 0),
            build_window_update(0, 0x7fff_ffff),
            build_window_update(3, 1),
            build_window_update(2, 1),
        ] {
            let mut transport = TlsGrpcTransport::new(MockStream::new(frame), "localhost");
            assert_eq!(
                transport
                    .unary_call("/service/method", &[], &[])
                    .unwrap_err(),
                TransportError::Http2
            );
        }
        let mut window = 0x7fff_ffff;
        assert_eq!(add_window(&mut window, 1), Err(TransportError::Http2));
        assert_eq!(window, 0x7fff_ffff);
    }

    #[test]
    fn settings_validate_window_frame_size_and_ack_payload() {
        for frame in [
            build_settings(false, &[(4, 0x8000_0000)]),
            build_settings(false, &[(5, 16_383)]),
            build_settings(false, &[(5, 16_777_216)]),
            build_settings(true, &[(4, 1)]),
        ] {
            let header = FrameHeader::parse(&frame[..9]).unwrap();
            let mut transport = TlsGrpcTransport::new(MockStream::new(Vec::new()), "localhost");
            assert_eq!(
                transport.handle_settings_frame(&header, &frame[9..]),
                Err(TransportError::Http2)
            );
        }
        let frame = build_settings(false, &[(4, 1234), (5, 32_768)]);
        let header = FrameHeader::parse(&frame[..9]).unwrap();
        let mut transport = TlsGrpcTransport::new(MockStream::new(Vec::new()), "localhost");
        transport
            .handle_settings_frame(&header, &frame[9..])
            .unwrap();
        assert_eq!(transport.peer_initial_window, 1234);
    }

    #[test]
    fn oversized_request_writes_nothing() {
        let mut transport = TlsGrpcTransport::new(MockStream::new(Vec::new()), "localhost");
        let body = vec![0; DEFAULT_MAX_MESSAGE_LEN as usize + PREFIX_LEN + 1];
        assert_eq!(
            transport
                .unary_call("/service/method", &[], &body)
                .unwrap_err(),
            TransportError::Http2
        );
        assert!(transport.stream.write_buf.is_empty());
    }

    #[test]
    fn settings_delta_cannot_overflow_stalled_stream_window() {
        // Connection stays stalled while the stream first obtains maximum
        // credit, then receives a legal SETTINGS value with an illegal sum.
        let mut inbound = build_window_update(1, 0x7fff_ffff - 65_535);
        inbound.extend(build_settings(false, &[(4, 65_536)]));
        let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "localhost");
        transport.send_window = 0;
        assert_eq!(
            transport.send_body(&[1], &mut response_state(1)),
            Err(TransportError::Http2)
        );
        assert!(!transport
            .stream
            .write_buf
            .windows(10)
            .any(|window| window == build_data(1, &[1], true)));
    }

    #[test]
    fn transport_attaches_pseudo_and_user_headers() {
        let response = canned_unary_response(1, b"", "0");
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "immudb.example.com:3322");
        t.unary_call(
            "/immudb.schema.ImmuService/CurrentState",
            &[GrpcHeader::new("content-type", "application/grpc+proto")],
            b"",
        )
        .unwrap();
        // Find the first HEADERS frame in the write buffer and
        // decode its block to confirm the pseudo-headers are
        // present in the right order.
        let written = t.stream.write_buf.clone();
        let preface_len = CONNECTION_PREFACE.len();
        let mut cur = preface_len;
        // Skip our SETTINGS frame.
        let hdr = FrameHeader::parse(&written[cur..cur + 9]).unwrap();
        assert_eq!(hdr.frame_type, FT::Settings);
        cur += 9 + hdr.length as usize;
        // Now the HEADERS frame.
        let hdr = FrameHeader::parse(&written[cur..cur + 9]).unwrap();
        assert_eq!(hdr.frame_type, FT::Headers);
        let block_start = cur + 9;
        let block_end = block_start + hdr.length as usize;
        let block = &written[block_start..block_end];
        let decoded = decode_block(block).unwrap();
        let names: Vec<&str> = decoded.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names[0], ":method");
        assert_eq!(names[1], ":scheme");
        assert_eq!(names[2], ":authority");
        assert_eq!(names[3], ":path");
        let path = &decoded[3].value;
        assert_eq!(path, "/immudb.schema.ImmuService/CurrentState");
        let authority = &decoded[2].value;
        assert_eq!(authority, "immudb.example.com:3322");
    }

    #[test]
    fn transport_only_sends_preface_once() {
        let response1 = canned_unary_response(1, b"", "0");
        let response2 = canned_unary_response(3, b"", "0");
        let mut combined = response1;
        combined.extend(response2);
        let stream = MockStream::new(combined);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        t.unary_call("/a/b", &[], b"").unwrap();
        let after_first = t.stream.write_buf.len();
        t.unary_call("/a/c", &[], b"").unwrap();
        let _ = after_first;
        // Count occurrences of the preface bytes in the buffer.
        let count = t
            .stream
            .write_buf
            .windows(CONNECTION_PREFACE.len())
            .filter(|w| *w == CONNECTION_PREFACE)
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn transport_propagates_grpc_status() {
        let response = canned_unary_response(1, b"x", "14");
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        let resp = t.unary_call("/a/b", &[], b"").unwrap();
        assert_eq!(resp.grpc_status(), 14);
    }

    #[test]
    fn transport_handles_inline_settings_ack() {
        // Server sends two SETTINGS frames before the HEADERS — one
        // with fields (we ACK), one which is itself an ACK (we
        // ignore).
        let mut response = Vec::new();
        response.extend(build_settings(false, &[(0x3, 100)]));
        response.extend(build_settings(true, &[]));
        response.extend(canned_unary_response(1, b"", "0"));
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        t.unary_call("/a/b", &[], b"").unwrap();
        // We should have written: preface + our SETTINGS + HEADERS
        // + DATA + SETTINGS ACK (for the inbound non-ACK SETTINGS).
        let ack = build_settings(true, &[]);
        let count = t
            .stream
            .write_buf
            .windows(ack.len())
            .filter(|w| *w == ack)
            .count();
        // First write is our SETTINGS (non-ACK). Then later we
        // ACK the inbound. So at least one ACK in the buffer.
        assert!(count >= 1);
    }

    #[test]
    fn transport_responds_to_ping_with_ack() {
        let mut response = Vec::new();
        response.extend(build_settings(false, &[]));
        // PING with non-ACK.
        response.extend(smallaios_net::http2::frame::build_ping(false, [1u8; 8]));
        response.extend(canned_unary_response(1, b"", "0"));
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        t.unary_call("/a/b", &[], b"").unwrap();
        // PING ACK must have been written.
        let ack = smallaios_net::http2::frame::build_ping(true, [1u8; 8]);
        assert!(t.stream.write_buf.windows(ack.len()).any(|w| w == ack));
    }

    /// Request state as `unary_call` has it when it starts to send DATA.
    fn response_state(stream_id: u32) -> ResponseState {
        let mut stream_state = Stream::new(stream_id).unwrap();
        stream_state.send_headers(false).unwrap();
        stream_state.send_data(true).unwrap();
        ResponseState {
            stream_id,
            stream_state,
            initial_headers: None,
            response_body: Vec::new(),
        }
    }

    /// One HEADERS frame; `status` is its `grpc-status`, if any.
    pub(crate) fn headers_frame(stream_id: u32, status: Option<&str>, end_stream: bool) -> Vec<u8> {
        let mut headers = vec![HpackHeader {
            name: ":status".into(),
            value: "200".into(),
        }];
        if let Some(status) = status {
            for (name, value) in [("grpc-status", status), ("grpc-message", "drained")] {
                headers.push(HpackHeader {
                    name: name.into(),
                    value: value.into(),
                });
            }
        }
        build_headers(stream_id, &encode_block(&headers), end_stream, true)
    }

    fn call_with(inbound: Vec<u8>, body: &[u8]) -> Result<UnaryResponse, TransportError> {
        TlsGrpcTransport::new(MockStream::new(inbound), "x:1").unary_call("/a/b", &[], body)
    }

    /// Larger than the initial 65,535-byte windows, so it waits for credit.
    const LARGE_BODY: usize = 96 * 1024;

    /// D22: the peer ending the connection or the request stream is a remote
    /// transport failure, whatever the error code and whenever it arrives.
    #[test]
    fn goaway_and_reset_of_the_request_stream_are_retryable_io() {
        let mut endings = Vec::new();
        // NO_ERROR with a high or low last stream (graceful), PROTOCOL_ERROR,
        // INTERNAL_ERROR, ENHANCE_YOUR_CALM.
        for (last_stream, code) in [(0x7fff_ffff, 0), (1, 0), (0, 0), (0, 1), (1, 2), (0, 11)] {
            endings.push(build_goaway(last_stream, code));
        }
        // NO_ERROR, INTERNAL_ERROR, REFUSED_STREAM, CANCEL.
        for code in [0, 2, 7, 8] {
            endings.push(build_rst_stream(1, code));
        }
        for ending in endings {
            // Before any response, and in the middle of one.
            let mut started = headers_frame(1, None, false);
            started.extend(build_data(1, b"part", false));
            for before in [build_settings(false, &[]), started] {
                // Small requests, and a large one still waiting for credit.
                for body in [0, 5, LARGE_BODY] {
                    let mut inbound = before.clone();
                    inbound.extend(&ending);
                    assert_eq!(
                        call_with(inbound, &vec![0; body]).unwrap_err(),
                        TransportError::Io,
                        "{ending:?} body={body}"
                    );
                }
            }
        }
    }

    #[test]
    fn eof_in_the_middle_of_a_response_is_retryable_io() {
        let whole = canned_unary_response(1, b"hello", "0");
        for end in 0..whole.len() {
            assert_eq!(
                call_with(whole[..end].to_vec(), b"request").unwrap_err(),
                TransportError::Io,
                "cut at {end}"
            );
        }
        assert!(call_with(whole, b"request").is_ok());
    }

    /// The connection idles between batches, so a GOAWAY sent then is only
    /// read by the next RPC.
    #[test]
    fn goaway_received_while_idle_fails_only_the_next_rpc() {
        for body in [&b"small"[..], &[0; LARGE_BODY]] {
            let mut inbound = canned_unary_response(1, b"ok", "0");
            inbound.extend(build_goaway(1, 0));
            let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "x:1");
            assert_eq!(transport.unary_call("/a/b", &[], b"").unwrap().body, b"ok");
            assert_eq!(
                transport.unary_call("/a/b", &[], body).unwrap_err(),
                TransportError::Io
            );
        }
    }

    /// Violations of the framing rules stay decode failures.
    #[test]
    fn malformed_goaway_and_rst_stream_are_protocol_errors() {
        let raw = |frame_type, stream_id, payload: &[u8]| {
            let mut frame = vec![0; 9];
            FrameHeader {
                length: payload.len() as u32,
                frame_type,
                flags: 0,
                stream_id,
            }
            .encode(&mut frame)
            .unwrap();
            frame.extend_from_slice(payload);
            frame
        };
        for frame in [
            raw(FT::GoAway, 1, &[0; 8]),
            raw(FT::GoAway, 0, &[0; 7]),
            raw(FT::RstStream, 1, &[0; 3]),
            raw(FT::RstStream, 0, &[0; 4]),
        ] {
            for body in [0, LARGE_BODY] {
                assert_eq!(
                    call_with(frame.clone(), &vec![0; body]).unwrap_err(),
                    TransportError::Http2,
                    "{frame:?}"
                );
            }
        }
    }

    /// The previous stream's late reset must not end the current request.
    #[test]
    fn reset_of_an_earlier_stream_is_ignored() {
        for body in [5, LARGE_BODY] {
            let mut inbound = canned_unary_response(1, b"", "0");
            inbound.extend(build_rst_stream(1, 0));
            inbound.extend(build_window_update(0, LARGE_BODY as u32));
            inbound.extend(build_window_update(3, LARGE_BODY as u32));
            inbound.extend(canned_unary_response(3, b"ok", "0"));
            let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "x:1");
            transport.unary_call("/a/b", &[], b"").unwrap();
            let reply = transport.unary_call("/a/b", &[], &vec![0; body]).unwrap();
            assert_eq!(reply.body, b"ok");
        }
    }

    #[test]
    fn trailers_only_response_surfaces_its_grpc_status() {
        for (status, expected) in [("14", 14), ("16", 16), ("7", 7), ("0", 0), ("x", 2)] {
            let reply = call_with(headers_frame(1, Some(status), true), b"request").unwrap();
            assert_eq!(reply.grpc_status(), expected);
            assert_eq!(reply.grpc_message(), Some("drained"));
            assert!(reply.body.is_empty());
        }
    }

    /// A server may refuse a request it has not received completely. The
    /// status counts, the rest of the request is not sent, and the connection
    /// stays usable.
    #[test]
    fn early_trailers_only_response_ends_a_large_request() {
        let mut inbound = headers_frame(1, Some("14"), true);
        inbound.extend(build_rst_stream(1, 0));
        inbound.extend(build_window_update(0, 65_535));
        inbound.extend(canned_unary_response(3, b"ok", "0"));
        let mut transport = TlsGrpcTransport::new(MockStream::new(inbound), "x:1");
        let reply = transport.unary_call("/a/b", &[], &[0; LARGE_BODY]).unwrap();
        assert_eq!(reply.grpc_status(), 14);
        let frames = written_frames(&transport.stream.write_buf);
        let sent: u32 = frames
            .iter()
            .filter(|(header, _)| header.frame_type == FT::Data)
            .map(|(header, _)| header.length)
            .sum();
        assert_eq!(sent, 65_535);
        let last = frames.last().unwrap();
        assert_eq!(last.0.frame_type, FT::RstStream);
        assert_eq!(last.1, CANCEL.to_be_bytes());
        assert_eq!(transport.unary_call("/a/b", &[], b"").unwrap().body, b"ok");
    }

    #[test]
    fn transport_concatenates_split_data_frames() {
        let mut response = Vec::new();
        response.extend(build_settings(false, &[]));
        let initial = encode_block(&[HpackHeader {
            name: ":status".into(),
            value: "200".into(),
        }]);
        response.extend(build_headers(1, &initial, false, true));
        response.extend(build_data(1, b"hello ", false));
        response.extend(build_data(1, b"world", false));
        let trailers = encode_block(&[HpackHeader {
            name: "grpc-status".into(),
            value: "0".into(),
        }]);
        response.extend(build_headers(1, &trailers, true, true));
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        let resp = t.unary_call("/a/b", &[], b"").unwrap();
        assert_eq!(resp.body, b"hello world");
    }

    #[test]
    fn transport_oversized_message_rejected() {
        let mut response = Vec::new();
        response.extend(build_settings(false, &[]));
        let initial = encode_block(&[HpackHeader {
            name: ":status".into(),
            value: "200".into(),
        }]);
        response.extend(build_headers(1, &initial, false, true));
        // 32 KiB DATA frame (fits in one HTTP/2 frame) on a 4 KiB
        // inbound gRPC-message cap.
        let big = vec![0xab; 32 * 1024];
        response.extend(build_data(1, &big, true));
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1").with_max_message_len(4 * 1024);
        let err = t.unary_call("/a/b", &[], b"").unwrap_err();
        assert_eq!(err, TransportError::Http2);
    }

    #[test]
    fn transport_truncated_response_propagates_io() {
        // Server SETTINGS only — no HEADERS, no DATA, EOF.
        let response = build_settings(false, &[]);
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        let err = t.unary_call("/a/b", &[], b"").unwrap_err();
        // EOF maps through io::Error to TransportError::Io.
        assert_eq!(err, TransportError::Io);
    }

    // ── Phase 8 bridging (tasks 7.4 / 8.2) ────────────────────

    #[test]
    fn endpoint_splits_host_and_port() {
        assert_eq!(
            parse_endpoint("https://immudb.example.com:3322").unwrap(),
            ("immudb.example.com", 3322)
        );
    }

    #[test]
    fn endpoint_defaults_to_immudb_port() {
        assert_eq!(
            parse_endpoint("https://immudb.example.com").unwrap(),
            ("immudb.example.com", DEFAULT_IMMUDB_PORT)
        );
    }

    #[test]
    fn endpoint_accepts_bracketed_ipv6() {
        assert_eq!(parse_endpoint("https://[::1]:3322").unwrap(), ("::1", 3322));
        assert_eq!(
            parse_endpoint("https://[2001:db8::5]").unwrap(),
            ("2001:db8::5", DEFAULT_IMMUDB_PORT)
        );
    }

    #[test]
    fn endpoint_trims_trailing_path() {
        assert_eq!(
            parse_endpoint("https://host:1234/ignored").unwrap(),
            ("host", 1234)
        );
    }

    #[test]
    fn endpoint_rejects_non_https_and_malformed() {
        for bad in [
            "http://host:1",   // wrong scheme
            "host:1",          // no scheme
            "https://",        // empty authority
            "https://host:xx", // non-numeric port
            "https://:1234",   // empty host
            "https://[::1",    // unterminated bracket
            "https://[]:1",    // empty v6 host
        ] {
            assert!(parse_endpoint(bad).is_err(), "expected reject: {bad}");
        }
    }

    #[test]
    fn ipv6_port_overflow_is_rejected() {
        // 70000 does not fit in u16 — must not wrap.
        assert!(parse_endpoint("https://[::1]:70000").is_err());
        assert!(parse_endpoint("https://host:70000").is_err());
    }

    #[test]
    fn sni_omitted_for_ip_literals() {
        assert_eq!(sni_for("immudb.example.com"), Some("immudb.example.com"));
        assert_eq!(sni_for("192.0.2.10"), None);
        assert_eq!(sni_for("::1"), None);
    }

    #[test]
    fn fingerprint_decodes_64_hex_chars() {
        let hex = "00ff".to_string() + &"a".repeat(60);
        let fp = parse_fingerprint(&hex).unwrap();
        assert_eq!(fp[0], 0x00);
        assert_eq!(fp[1], 0xff);
        assert_eq!(fp[31], 0xaa);
    }

    #[test]
    fn fingerprint_rejects_bad_length_and_alphabet() {
        assert!(parse_fingerprint(&"a".repeat(63)).is_err());
        assert!(parse_fingerprint(&"a".repeat(65)).is_err());
        assert!(parse_fingerprint(&"z".repeat(64)).is_err());
    }

    #[test]
    fn tls_errors_classify_per_task_7_4() {
        // Transient — worth a retry after backoff.
        for e in [
            TlsClientError::TcpConnect,
            TlsClientError::Io,
            TlsClientError::BadHandshake,
        ] {
            assert_eq!(tls_retry_class(&e), TlsRetryClass::Retry, "{e:?}");
        }
        // Deterministic policy failures — retrying cannot help.
        for e in [
            TlsClientError::Version,
            TlsClientError::BadRecord,
            TlsClientError::KeyExchange,
            TlsClientError::BadCertificate,
            TlsClientError::ChainUntrusted,
            TlsClientError::Expired,
            TlsClientError::NameMismatch,
            TlsClientError::PqcDowngrade,
            TlsClientError::Aead,
        ] {
            assert_eq!(tls_retry_class(&e), TlsRetryClass::HardFail, "{e:?}");
        }
    }

    #[test]
    fn tls_errors_map_onto_transport_errors() {
        assert_eq!(
            map_tls_error(TlsClientError::TcpConnect),
            TransportError::ConnectFailed
        );
        assert_eq!(map_tls_error(TlsClientError::Io), TransportError::Io);
        assert_eq!(
            map_tls_error(TlsClientError::ChainUntrusted),
            TransportError::TlsHandshake
        );
        assert_eq!(
            map_tls_error(TlsClientError::PqcDowngrade),
            TransportError::TlsHandshake
        );
    }

    /// D9: what the worker does with a mapped TLS error is its retry class,
    /// during the handshake and, inside an `io::Error`, after it.
    #[test]
    fn mapped_tls_errors_keep_their_retry_class_in_the_worker() {
        use super::super::worker::classify;
        use audit_export::immudb::client::ClientError;
        use audit_export::pipeline::{HaltReason, SendOutcome};
        for e in [
            TlsClientError::TcpConnect,
            TlsClientError::Io,
            TlsClientError::BadHandshake,
            TlsClientError::Version,
            TlsClientError::BadRecord,
            TlsClientError::KeyExchange,
            TlsClientError::BadCertificate,
            TlsClientError::ChainUntrusted,
            TlsClientError::Expired,
            TlsClientError::NameMismatch,
            TlsClientError::PqcDowngrade,
            TlsClientError::Aead,
        ] {
            let expected = match tls_retry_class(&e) {
                TlsRetryClass::Retry => SendOutcome::Retry { code: -5 },
                TlsRetryClass::HardFail => SendOutcome::Halt(HaltReason::ProofFailure),
            };
            for mapped in [map_tls_error(e.clone()), map_io(io::Error::other(e))] {
                assert_eq!(classify(&ClientError::Transport(mapped)), expected);
            }
        }
    }

    /// `connect_immudb` must never hand the TLS client an unbounded
    /// deadline: the exporter runs on a single pipeline thread, so a
    /// silent immudb endpoint would otherwise stop export permanently
    /// instead of failing into the backoff loop.
    ///
    /// Only boundedness is asserted, not any relation to
    /// `backoff_*_ms` — the backoff paces retries *after* a failure,
    /// while these bound one attempt, so the two are independent. The
    /// upper bound just keeps a future edit from setting something
    /// effectively-infinite.
    #[test]
    fn tls_timeouts_are_bounded() {
        for (name, d) in [
            ("connect", TLS_TIMEOUTS.connect),
            ("read", TLS_TIMEOUTS.read),
            ("write", TLS_TIMEOUTS.write),
        ] {
            assert!(!d.is_zero(), "{name} timeout must be bounded, got zero");
            assert!(
                d <= Duration::from_secs(120),
                "{name} timeout {d:?} is long enough to look like a hang"
            );
        }
    }

    #[test]
    fn connect_immudb_reports_missing_trust_store() {
        let config = Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            server_pubkey_fingerprint: "a".repeat(64),
            trust_store_path: "/nonexistent/anchors.pem".into(),
            ..Config::default()
        };
        // Fails on the unreadable anchor bundle, before any socket.
        assert_eq!(
            connect_immudb(&config).err().unwrap(),
            TransportError::ConnectFailed
        );
    }

    #[test]
    fn audit_protocol_budgets_stay_aligned_with_transport_body_cap() {
        use smallaios_audit_export::immudb::{MAX_GRPC_MESSAGE_BYTES, MAX_PROTOBUF_MESSAGE_BYTES};

        assert_eq!(MAX_PROTOBUF_MESSAGE_BYTES, DEFAULT_MAX_MESSAGE_LEN as usize);
        // Outgoing accounting deliberately includes the five-byte prefix in
        // the same budget; incoming transport permits body cap + prefix.
        assert_eq!(MAX_GRPC_MESSAGE_BYTES, MAX_PROTOBUF_MESSAGE_BYTES);
        assert_eq!(PREFIX_LEN, 5);
        assert!(MAX_GRPC_MESSAGE_BYTES - PREFIX_LEN <= DEFAULT_MAX_MESSAGE_LEN as usize);
    }

    #[test]
    fn connect_immudb_rejects_empty_trust_store() {
        use std::io::Write as _;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        // Valid PEM framing, zero anchors.
        writeln!(f, "not a certificate block").unwrap();
        let config = Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            server_pubkey_fingerprint: "a".repeat(64),
            trust_store_path: f.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        // An empty store refuses every chain (D5), so we fail here
        // rather than dialing out and failing at verify time.
        assert_eq!(
            connect_immudb(&config).err().unwrap(),
            TransportError::TlsHandshake
        );
    }

    #[test]
    fn transport_stream_ids_are_odd_and_increasing() {
        let mut response = Vec::new();
        response.extend(canned_unary_response(1, b"", "0"));
        response.extend(canned_unary_response(3, b"", "0"));
        response.extend(canned_unary_response(5, b"", "0"));
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        t.unary_call("/a/b", &[], b"").unwrap();
        t.unary_call("/a/c", &[], b"").unwrap();
        t.unary_call("/a/d", &[], b"").unwrap();
        // The next stream id we'd allocate would be 7.
        assert_eq!(t.next_stream_id, 7);
    }

    /// Spec scenario "HTTP/2 server push refused": a PUSH_PROMISE
    /// frame is answered with `GOAWAY (PROTOCOL_ERROR)` and the
    /// connection is dropped.
    #[test]
    fn push_promise_answered_with_goaway_protocol_error() {
        let mut response = Vec::new();
        response.extend(build_settings(false, &[]));
        // Raw PUSH_PROMISE (type 0x5) header + 4-byte promised
        // stream id, built by hand — `FrameType` refuses to even
        // represent the type.
        response.extend_from_slice(&[0, 0, 4, 0x5, 0x4, 0, 0, 0, 1]);
        response.extend_from_slice(&2u32.to_be_bytes());
        let stream = MockStream::new(response);
        let mut t = TlsGrpcTransport::new(stream, "x:1");
        let err = t.unary_call("/a/b", &[], b"").unwrap_err();
        assert_eq!(err, TransportError::Http2);
        let goaway = build_goaway(0, PROTOCOL_ERROR);
        assert!(
            t.stream
                .write_buf
                .windows(goaway.len())
                .any(|w| w == goaway),
            "GOAWAY(PROTOCOL_ERROR) not written before dropping"
        );
        assert!(t.stream.closed, "connection not dropped");
    }

    // ── Trust-store permission guard (task 10.4) ──────────────

    #[cfg(unix)]
    #[test]
    fn trust_store_mode_0640_or_stricter_accepted() {
        // File-type bits (S_IFREG) never trip the mask.
        for mode in [0o100640, 0o100600, 0o100400, 0o100000] {
            assert!(trust_store_permissions_ok(mode), "{mode:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn trust_store_loose_or_executable_modes_refused() {
        for mode in [0o100644, 0o100664, 0o100666, 0o100660, 0o100750, 0o100700] {
            assert!(!trust_store_permissions_ok(mode), "{mode:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn connect_immudb_refuses_world_readable_trust_store() {
        use std::os::unix::fs::PermissionsExt;
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::set_permissions(f.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        let config = Config {
            enabled: true,
            endpoint: "https://127.0.0.1:1".into(),
            server_pubkey_fingerprint: "a".repeat(64),
            trust_store_path: f.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        // Refused on the mode bits before the bundle is even read.
        assert_eq!(
            connect_immudb(&config).err().unwrap(),
            TransportError::TlsHandshake
        );
    }

    // ── Full handshake against the mock TLS 1.3 server ────────
    //
    // tls-tcp-client-v1 tasks 8.3/8.4: the production
    // `TcpTlsStream` bridge drives a complete handshake and gRPC
    // round-trip against `tls_client::harness`'s mock server over
    // a real loopback socket.

    use tls_client::harness;
    use tls_client::record::ContentType as TlsContentType;

    /// Bounded deadlines so a broken test fails instead of hanging.
    const TEST_TIMEOUTS: TlsTimeouts = TlsTimeouts {
        connect: Duration::from_secs(5),
        read: Duration::from_secs(5),
        write: Duration::from_secs(5),
    };

    /// Read one TLS record (5-byte header + payload) off a socket.
    fn read_tls_record(sock: &mut std::net::TcpStream) -> Vec<u8> {
        let mut hdr = [0u8; 5];
        sock.read_exact(&mut hdr).unwrap();
        let len = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
        let mut rec = hdr.to_vec();
        rec.resize(5 + len, 0);
        sock.read_exact(&mut rec[5..]).unwrap();
        rec
    }

    /// Accept one connection, finish the handshake, read the four request
    /// records and hand the connection to `reply`.
    fn serve_rpc(
        reply: impl FnOnce(&mut std::net::TcpStream, &mut harness::ServerFlight) + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.set_nodelay(true).unwrap();
            let hello = read_tls_record(&mut sock);
            let mut flight = harness::server_respond(
                &hello,
                tls_client::record::CipherSuite::ChaCha20Poly1305Sha256,
                &harness::server_cert_ed25519(),
                harness::ServerFlightOptions::default(),
            );
            sock.write_all(&flight.records).unwrap();
            let finished = read_tls_record(&mut sock);
            flight.complete(&finished).unwrap();
            for _ in 0..4 {
                let record = read_tls_record(&mut sock);
                flight.open_app_record(&record).unwrap();
            }
            reply(&mut sock, &mut flight);
        });
        (port, server)
    }

    /// The production stream type, with a short whole-RPC deadline.
    fn deadline_client(port: u16, rpc_deadline: Duration) -> TlsGrpcTransport<ImmudbStream> {
        let stream = connect_harness(port).unwrap();
        let mut transport = TlsGrpcTransport::new(stream, "127.0.0.1:3322");
        transport.rpc_deadline = rpc_deadline;
        transport
    }

    const PING: [u8; 8] = *b"stallrpc";

    /// Regression: neither peer ever lets a socket read time out, so only the
    /// whole-RPC deadline ends the call.
    #[test]
    fn peer_that_keeps_the_connection_busy_cannot_outlast_the_rpc_deadline() {
        let deadline = Duration::from_millis(300);
        for pings in [true, false] {
            let (port, server) = serve_rpc(move |sock, flight| {
                // Runs until the client hangs up, or fails the test after 10 s.
                let started = Instant::now();
                let ping = smallaios_net::http2::frame::build_ping(false, PING);
                // One TLS record sent byte by byte never completes in time.
                let slow = if pings {
                    Vec::new()
                } else {
                    flight.seal_app_record(&[0; 16_000]).unwrap()
                };
                for step in 0.. {
                    let sent = if pings {
                        let record = flight.seal_app_record(&ping).unwrap();
                        sock.write_all(&record)
                    } else {
                        sock.write_all(&slow[step..=step])
                    };
                    if sent.is_err() {
                        return;
                    }
                    assert!(started.elapsed() < Duration::from_secs(10), "still open");
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let mut client = deadline_client(port, deadline);
            let started = Instant::now();
            assert_eq!(
                client.unary_call("/slow", &[], b"ping").unwrap_err(),
                TransportError::Timeout
            );
            let elapsed = started.elapsed();
            assert!(elapsed >= deadline / 2, "{elapsed:?}");
            assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
            drop(client);
            server.join().unwrap();
        }
    }

    #[test]
    fn slow_reply_within_the_rpc_deadline_succeeds_and_each_rpc_gets_a_new_one() {
        let (port, server) = serve_rpc(|sock, flight| {
            for stream_id in [1, 3] {
                for _ in 0..3 {
                    std::thread::sleep(Duration::from_millis(100));
                    let ping = smallaios_net::http2::frame::build_ping(true, PING);
                    let record = flight.seal_app_record(&ping).unwrap();
                    sock.write_all(&record).unwrap();
                }
                let reply = canned_unary_response(stream_id, b"pong", "0");
                let record = flight.seal_app_record(&reply).unwrap();
                sock.write_all(&record).unwrap();
            }
            // Hold the connection open until the client is done.
            let _ = std::io::copy(sock, &mut std::io::sink());
        });
        let mut client = deadline_client(port, RPC_DEADLINE);
        for _ in 0..2 {
            let reply = client.unary_call("/slow", &[], b"ping").unwrap();
            assert_eq!(reply.body, b"pong");
            let left = client.stream.get_mut().deadline - Instant::now();
            assert!(left > RPC_DEADLINE - Duration::from_secs(60), "{left:?}");
        }
        drop(client);
        server.join().unwrap();
    }

    pub(crate) fn connect_harness(port: u16) -> Result<ImmudbStream, TransportError> {
        ImmudbStream::connect_wrapped(
            "127.0.0.1",
            port,
            ClientConfig {
                require_alpn_h2: true,
                server_name: None,
                require_pqc: false,
            },
            &harness::harness_verifier(&harness::server_cert_ed25519()),
            TLS_TIMEOUTS,
            |sock| DeadlineSocket::new(sock, Instant::now() + RPC_DEADLINE),
        )
        .map_err(map_tls_error)
    }

    /// A forwarder whose server is down accepts and closes: before the first
    /// handshake byte is answered, or part-way through the server's flight.
    #[test]
    fn peer_that_closes_during_the_tls_handshake_is_retryable() {
        for answered in [None, Some(0), Some(200)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut sock, _) = listener.accept().unwrap();
                let Some(answered) = answered else { return };
                let hello = read_tls_record(&mut sock);
                let flight = harness::server_respond(
                    &hello,
                    tls_client::record::CipherSuite::ChaCha20Poly1305Sha256,
                    &harness::server_cert_ed25519(),
                    harness::ServerFlightOptions::default(),
                );
                sock.write_all(&flight.records[..answered]).unwrap();
            });
            let error = connect_harness(port).err().unwrap();
            // An abortive close can also surface while the client writes.
            assert!(
                matches!(error, TransportError::Io | TransportError::ConnectFailed),
                "{answered:?}: {error:?}"
            );
            server.join().unwrap();
        }
    }

    /// A server that cannot authenticate its own handshake is not a lost
    /// connection: a wrong Finished MAC halts, like a forged record.
    #[test]
    fn wrong_server_finished_mac_halts() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let hello = read_tls_record(&mut sock);
            let flight = harness::server_respond(
                &hello,
                tls_client::record::CipherSuite::ChaCha20Poly1305Sha256,
                &harness::server_cert_ed25519(),
                harness::ServerFlightOptions {
                    tamper_finished: true,
                    ..Default::default()
                },
            );
            sock.write_all(&flight.records).unwrap();
            let _ = std::io::copy(&mut sock, &mut std::io::sink());
        });
        assert_eq!(
            connect_harness(port).err().unwrap(),
            TransportError::TlsHandshake
        );
        server.join().unwrap();
    }

    /// On a real connection: a forged record is tampering and halts, a close
    /// in the middle of a response is retried.
    #[test]
    fn forged_record_halts_but_a_close_mid_response_is_retried() {
        for (forge, expected) in [
            (true, TransportError::TlsHandshake),
            (false, TransportError::Io),
        ] {
            let (port, server) = serve_rpc(move |sock, flight| {
                let reply = canned_unary_response(1, b"pong", "0");
                let mut record = flight.seal_app_record(&reply[..reply.len() - 1]).unwrap();
                if forge {
                    *record.last_mut().unwrap() ^= 1;
                }
                sock.write_all(&record).unwrap();
            });
            let mut client = deadline_client(port, RPC_DEADLINE);
            assert_eq!(
                client.unary_call("/cut", &[], b"ping").unwrap_err(),
                expected
            );
            server.join().unwrap();
        }
    }

    /// Task 8.3: full TLS 1.3 handshake + gRPC unary round-trip
    /// through `TcpTlsStream` and `TlsGrpcTransport`, against the
    /// mock server. Also pins the spec scenario "Handshake
    /// completes before HTTP/2 preface": the server decrypts the
    /// preface from *application* records, which cannot exist
    /// until the handshake finished.
    #[test]
    fn full_handshake_and_unary_call_over_tcp() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let ch = read_tls_record(&mut sock);
            let kp = harness::server_cert_ed25519();
            let mut flight = harness::server_respond(
                &ch,
                tls_client::record::CipherSuite::ChaCha20Poly1305Sha256,
                &kp,
                harness::ServerFlightOptions {
                    certificate_request: true,
                    ..Default::default()
                },
            );
            sock.write_all(&flight.records).unwrap();
            let fin = read_tls_record(&mut sock);
            flight.complete(&fin).unwrap();

            // The client's request arrives as one application
            // record per transport write: preface, SETTINGS,
            // HEADERS, DATA.
            let mut inbound = Vec::new();
            for _ in 0..4 {
                let rec = read_tls_record(&mut sock);
                let (ct, plain) = flight.open_app_record(&rec).unwrap();
                assert_eq!(ct, TlsContentType::ApplicationData);
                inbound.extend_from_slice(&plain);
            }
            assert!(
                inbound.starts_with(CONNECTION_PREFACE),
                "handshake must complete before the HTTP/2 preface"
            );

            // One canned response in a single application record.
            let resp = canned_unary_response(1, b"pong", "0");
            let rec = flight.seal_app_record(&resp).unwrap();
            sock.write_all(&rec).unwrap();

            // The client ACKs our (non-ACK) SETTINGS and
            // replenishes the DATA flow-control window; its
            // `close` then sends close_notify.
            let mut post = Vec::new();
            loop {
                let rec = read_tls_record(&mut sock);
                let (ct, plain) = flight.open_app_record(&rec).unwrap();
                match ct {
                    TlsContentType::ApplicationData => post.extend_from_slice(&plain),
                    TlsContentType::Alert => {
                        assert_eq!(plain, [1, 0], "expected close_notify");
                        break;
                    }
                    other => panic!("unexpected content type {other:?}"),
                }
            }
            assert!(
                post.starts_with(&build_settings(true, &[])),
                "client did not ACK the server SETTINGS"
            );
        });

        let kp = harness::server_cert_ed25519();
        let verifier = harness::harness_verifier(&kp);
        let stream = TcpTlsStream::connect_with_timeouts(
            "127.0.0.1",
            addr.port(),
            ClientConfig {
                require_alpn_h2: true,
                server_name: None,
                require_pqc: false,
            },
            &verifier,
            TEST_TIMEOUTS,
        )
        .unwrap();
        let mut t = TlsGrpcTransport::new(stream, "127.0.0.1:3322");
        let resp = t
            .unary_call("/immudb.schema.ImmuService/CurrentState", &[], b"ping")
            .unwrap();
        assert_eq!(resp.grpc_status(), 0);
        assert_eq!(resp.body, b"pong");
        t.stream.close().unwrap();
        server.join().unwrap();
    }

    /// Spec scenario "TLS 1.2 handshake rejected": a server
    /// selecting TLS 1.2 aborts the handshake before any
    /// application data moves, and the failure classifies
    /// `HardFail`, which halts the worker with an
    /// `audit_export_proof_failure` record.
    #[test]
    fn tls12_selection_aborts_before_any_application_data() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ch = read_tls_record(&mut sock);
            sock.write_all(&harness::build_tls12_server_hello_record())
                .unwrap();
            // The client must hang up without sending a byte —
            // EOF (or a reset, which equally carries no data).
            let mut buf = [0u8; 1];
            let n = sock.read(&mut buf).unwrap_or(0);
            assert_eq!(n, 0, "client sent data after a TLS 1.2 ServerHello");
        });

        let kp = harness::server_cert_ed25519();
        let verifier = harness::harness_verifier(&kp);
        let err = match TcpTlsStream::connect_with_timeouts(
            "127.0.0.1",
            addr.port(),
            ClientConfig {
                require_alpn_h2: true,
                server_name: None,
                require_pqc: false,
            },
            &verifier,
            TEST_TIMEOUTS,
        ) {
            Err(e) => e,
            Ok(_) => panic!("TLS 1.2 selection must abort the handshake"),
        };
        assert_eq!(err, TlsClientError::Version);
        assert_eq!(tls_retry_class(&err), TlsRetryClass::HardFail);
        assert_eq!(map_tls_error(err), TransportError::TlsHandshake);
        server.join().unwrap();
    }

    /// Spec scenario "PQC hybrid offered first": with
    /// `require_pqc`, the ClientHello's first key share is
    /// X25519+ML-KEM-768, and a server that answers with a
    /// pure-classical share is refused.
    #[test]
    fn pqc_hybrid_offered_first_and_classical_fallback_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let ch = read_tls_record(&mut sock);
            assert!(
                harness::client_hello_offers_hybrid_first(&ch),
                "require_pqc ClientHello must offer X25519+ML-KEM-768 first"
            );
            sock.write_all(&harness::build_classical_server_hello_record())
                .unwrap();
            let mut buf = [0u8; 1];
            let n = sock.read(&mut buf).unwrap_or(0);
            assert_eq!(n, 0, "client sent data after a classical downgrade");
        });

        let kp = harness::server_cert_ed25519();
        let verifier = harness::harness_verifier(&kp);
        let err = match TcpTlsStream::connect_with_timeouts(
            "127.0.0.1",
            addr.port(),
            ClientConfig {
                require_alpn_h2: true,
                server_name: None,
                require_pqc: true,
            },
            &verifier,
            TEST_TIMEOUTS,
        ) {
            Err(e) => e,
            Ok(_) => panic!("classical downgrade must be refused under require_pqc"),
        };
        assert_eq!(err, TlsClientError::PqcDowngrade);
        assert_eq!(tls_retry_class(&err), TlsRetryClass::HardFail);
        assert_eq!(map_tls_error(err), TransportError::TlsHandshake);
        server.join().unwrap();
    }
}
