// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! QUIC v1 transport protocol (RFC 9000/9001/9002).
//!
//! # QUIC refuses to connect
//!
//! **There is no working cryptography here yet.** Everything that would
//! need it returns [`NetError::CryptoUnavailable`](crate::NetError): opening
//! or accepting a connection, key derivation ([`tls`]), packet protection
//! ([`protection`]), key update ([`key_update`]), and the unpredictable
//! values of [`connid`], [`migration`] and [`retry`]. What works is the
//! framing, and state that involves no secret.
//!
//! XOR stand-ins remain behind that refusal for the unit tests of this crate.
//! No Cargo feature turns them on. No program in this repository uses QUIC.
//!
//! Implements:
//! - Packet header encoding/decoding (Initial, Handshake, 0-RTT, 1-RTT)
//! - Frame encoding/decoding (all QUIC frame types)
//! - Connection ID management (generation, retirement, rotation)
//! - Packet number encoding/decoding (RFC 9000 Appendix A)
//! - Packet protection (interface only)
//! - Packet number spaces (Initial, Handshake, Application)
//! - Connection state machine (Idle -> Handshaking -> Connected -> Draining -> Closed)
//! - Stream management (bidirectional/unidirectional, flow control)
//! - Connection-level flow control
//! - Congestion control (NewReno) and RTT estimation
//! - Connection migration and path validation
//! - Retry tokens, version negotiation, 0-RTT session tickets
//! - Key update state machine (RFC 9001 Section 6, key derivation refused)
//! - Standalone endpoint API (server + client)
//! - Zenoh session transport adapter (quic:// locator)
//! - Minimal HTTP/3 framing (RFC 9114)

/// Refuses whatever needs real cryptography or real randomness.
///
/// Passes only in the unit tests of this crate, where stand-ins drive the
/// state machines. Integration tests and other crates see the refusal.
pub(crate) fn require_crypto() -> Result<(), crate::NetError> {
    if cfg!(test) {
        Ok(())
    } else {
        Err(crate::NetError::CryptoUnavailable)
    }
}

pub mod congestion;
pub mod connection;
pub mod connid;
pub mod endpoint;
pub mod flow;
pub mod frame;
pub mod h3;
pub mod key_update;
pub mod migration;
pub mod packet;
pub mod pktnum;
pub mod protection;
pub mod retry;
pub mod spaces;
pub mod stream;
pub mod tls;
pub mod zenoh;

pub use congestion::{CongestionController, CongestionState, RttEstimator};
pub use connection::{Connection, ConnectionRole, ConnectionState, TransportParameters};
pub use connid::ConnectionIdManager;
pub use endpoint::{ConnectionHandle, EndpointConfig, EndpointEvent, QuicEndpoint};
pub use flow::ConnectionFlowControl;
pub use frame::{FrameType, QuicFrame};
pub use h3::{H3Frame, H3FrameType, H3Settings, HttpMethod, HttpStatus, ManagementPath};
pub use key_update::{KeyUpdateManager, KeyUpdateState};
pub use migration::MigrationManager;
pub use packet::{LongHeader, PacketType, QuicVersion, ShortHeader};
pub use pktnum::{decode_packet_number, encode_packet_number};
pub use retry::{ReplayFilter, RetryToken, SessionTicketStore};
pub use spaces::{PacketNumberSpace, PacketNumberSpaceState};
pub use stream::{StreamInitiator, StreamManager, StreamType};
pub use tls::{
    HybridKeyShare, HybridServerShare, TlsHandshake, TlsHandshakeState, TlsKeySchedule, TlsRole,
    NAMED_GROUP_X25519_MLKEM768,
};
pub use zenoh::{QuicLocator, SessionState, ZenohMsgType, ZenohQuicTransport};
