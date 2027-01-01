// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! `require_pqc = true` against a TLS 1.3 server of other origin.
//!
//! `scripts/tls_interop.sh` starts the server and runs this test; CI does the
//! same. The server must accept only the group X25519MLKEM768, so that a
//! complete handshake proves the group, and must send each line back reversed.
//! By hand with OpenSSL 3.5 or later:
//!
//! ```sh
//! openssl s_server -accept 4433 -tls1_3 -groups X25519MLKEM768 -rev \
//!     -cert leaf.pem -key leaf.key
//! TLS_PQC_SERVER=localhost:4433 TLS_PQC_TRUST_PEM=root.pem \
//!     cargo test -p smallaios-tls-client --features std --test pqc_interop -- --ignored
//! ```

use smallaios_tls_client::cert::verify::TrustStoreVerifier;
use smallaios_tls_client::handshake::driver::ClientConfig;
use smallaios_tls_client::std_io::TcpTlsStream;
use smallaios_tls_client::trust::TrustStore;
use std::io::{BufRead, BufReader, Write};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
#[ignore = "needs a server: scripts/tls_interop.sh"]
fn hybrid_handshake_and_data() {
    let server = std::env::var("TLS_PQC_SERVER").expect("TLS_PQC_SERVER=host:port");
    let root = std::env::var("TLS_PQC_TRUST_PEM").expect("TLS_PQC_TRUST_PEM=root.pem");
    let (host, port) = server.rsplit_once(':').expect("host:port");
    let root = std::fs::read_to_string(root).expect("root certificate");
    let store = TrustStore::from_pem(&root).expect("root certificate");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    let verifier = TrustStoreVerifier::new(&store, now.as_secs() as i64, true);
    let config = ClientConfig {
        require_alpn_h2: false,
        server_name: Some(host),
        require_pqc: true,
    };

    let port = port.parse().expect("port");
    let stream = TcpTlsStream::connect(host, port, config, &verifier).expect("handshake");
    let mut stream = BufReader::new(stream);
    for length in [1, 100, 5000] {
        let sent: String = ('a'..='z').cycle().take(length).collect();
        writeln!(stream.get_mut(), "{sent}").expect("send");
        stream.get_mut().flush().expect("send");
        let mut received = String::new();
        stream.read_line(&mut received).expect("receive");
        let reversed: String = sent.chars().rev().collect();
        assert_eq!(received.trim_end(), reversed);
    }
    stream.get_mut().close().expect("close");
}
