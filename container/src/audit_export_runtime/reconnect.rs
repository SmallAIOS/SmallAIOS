// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reconnect without replacing the verified writer's saved-state anchor.

use smallaios_audit_export::immudb::transport::{
    GrpcTransport, Header, TransportError, UnaryResponse,
};

pub(super) struct ReconnectingTransport<T, F> {
    connection: Option<T>,
    connect: F,
}

impl<T, F> ReconnectingTransport<T, F> {
    /// Construction is lazy: no socket, TLS handshake, or credential loading.
    pub(super) fn new(connect: F) -> Self {
        Self {
            connection: None,
            connect,
        }
    }
}

impl<T, F> GrpcTransport for ReconnectingTransport<T, F>
where
    T: GrpcTransport,
    F: FnMut() -> Result<T, TransportError>,
{
    fn unary_call(
        &mut self,
        method: &str,
        headers: &[Header],
        body: &[u8],
    ) -> Result<UnaryResponse, TransportError> {
        if self.connection.is_none() {
            self.connection = Some((self.connect)()?);
        }
        let result = self
            .connection
            .as_mut()
            .ok_or(TransportError::ConnectFailed)?
            .unary_call(method, headers, body);
        if result.is_err() {
            self.connection = None;
        }
        // Never transparently retry an RPC: its first invocation may already
        // have committed remotely. The worker owns backoff/retry and retains
        // the same VerifiedWriter (including its authenticated anchor/floor).
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct Connection {
        fail: bool,
        calls: Rc<Cell<u32>>,
    }
    impl GrpcTransport for Connection {
        fn unary_call(
            &mut self,
            _: &str,
            _: &[Header],
            body: &[u8],
        ) -> Result<UnaryResponse, TransportError> {
            self.calls.set(self.calls.get() + 1);
            if self.fail {
                return Err(TransportError::Io);
            }
            Ok(UnaryResponse {
                body: body.to_vec(),
                ..UnaryResponse::default()
            })
        }
    }

    #[test]
    fn lazy_connect_reuses_successful_connection_and_never_replays_failure() {
        let connects = Rc::new(Cell::new(0));
        let calls = Rc::new(Cell::new(0));
        let c = Rc::clone(&connects);
        let requests = Rc::clone(&calls);
        let mut transport = ReconnectingTransport::new(move || {
            c.set(c.get() + 1);
            Ok(Connection {
                fail: c.get() == 1,
                calls: Rc::clone(&requests),
            })
        });
        assert_eq!(connects.get(), 0);
        assert_eq!(
            transport.unary_call("write", &[], b"one").unwrap_err(),
            TransportError::Io
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(connects.get(), 1);
        assert_eq!(
            transport.unary_call("write", &[], b"two").unwrap().body,
            b"two"
        );
        assert_eq!(
            transport.unary_call("read", &[], b"three").unwrap().body,
            b"three"
        );
        assert_eq!(connects.get(), 2);
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn connect_failure_never_dispatches_or_retries_internally() {
        let attempts = Cell::new(0);
        let mut transport = ReconnectingTransport::<Connection, _>::new(|| {
            attempts.set(attempts.get() + 1);
            Err(TransportError::TlsHandshake)
        });
        for expected in 1..=2 {
            assert_eq!(
                transport.unary_call("write", &[], b"secret").unwrap_err(),
                TransportError::TlsHandshake
            );
            assert_eq!(attempts.get(), expected);
        }
    }
}
