// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! IPC TLS as a product build sees it: refused, whatever the peer sends.
//! Integration tests link the crate without `cfg(test)`.

use smallaios_ipc::tls::{TlsConfig, TlsSession, TlsState};
use smallaios_ipc::IpcError;

#[test]
fn starting_tls_is_refused() {
    let mut session = TlsSession::new(TlsConfig::default_pq(), 1);
    assert_eq!(session.start_handshake(), Err(IpcError::TlsUnavailable));
    assert_eq!(*session.state(), TlsState::Idle);
}

#[test]
fn unchecked_handshake_messages_never_establish_a_session() {
    let mut session = TlsSession::new(TlsConfig::default_pq(), 1);
    let _ = session.start_handshake();
    for message in [&[0x02, 0x03, 0x04][..], &[0x08], &[0x14], &[]] {
        assert_eq!(
            session.process_handshake(message),
            Err(IpcError::TlsUnavailable)
        );
        assert!(!session.is_established());
        assert!(!session.peer_verified());
    }
}
