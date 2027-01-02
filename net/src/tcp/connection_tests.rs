// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Data in both directions: order, loss, windows and timers.

use alloc::vec;
use alloc::vec::Vec;

use super::testutil::*;
use super::*;

const ACK: u8 = TcpFlags::ACK;
const FIN_ACK: u8 = TcpFlags::FIN | TcpFlags::ACK;

/// Start just below the wrap, so that every test crosses it.
const START: u32 = u32::MAX - 3;

fn open(config: TcpConfig) -> (TcpListener, Peer, ConnectionId) {
    let mut listener = listener(2, config);
    let (peer, id) = Peer::open(&mut listener, 0, 4000, START);
    (listener, peer, id)
}

fn read(listener: &mut TcpListener, id: ConnectionId) -> Vec<u8> {
    let connection = listener.connection(id).unwrap();
    let mut out = vec![0u8; connection.receive_len().max(1)];
    match connection.receive(&mut out) {
        Ok(count) => out.truncate(count),
        Err(e) => {
            assert_eq!(e, NetError::NoData);
            out.clear();
        }
    }
    out
}

fn bytes(count: usize) -> Vec<u8> {
    (0..count).map(|i| (i * 31 + i / 251) as u8).collect()
}

// -- Receiving --------------------------------------------------------------

#[test]
fn data_is_delivered_and_acknowledged() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    peer.segment(ACK, b"hello")
        .give_to(1, &mut listener)
        .unwrap();
    assert_eq!(read(&mut listener, id), b"hello");
    let sent = sent_by(&mut listener, 1);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].ack, peer.seq.wrapping_add(5));
    assert!(sent_by(&mut listener, 1).is_empty());
}

#[test]
fn reordered_segments_wait_for_the_gap() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    peer.at(6, ACK, b"gh").give_to(1, &mut listener).unwrap();
    peer.at(3, ACK, b"def").give_to(1, &mut listener).unwrap();
    assert!(read(&mut listener, id).is_empty());
    // Only what is in order is acknowledged.
    assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq);
    peer.segment(ACK, b"abc").give_to(1, &mut listener).unwrap();
    assert_eq!(read(&mut listener, id), b"abcdefgh");
    assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq.wrapping_add(8));
}

#[test]
fn duplicated_segments_count_once() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    let segment = peer.segment(ACK, b"abc");
    segment.give_to(1, &mut listener).unwrap();
    sent_by(&mut listener, 1);
    assert!(segment.give_to(1, &mut listener).is_err());
    // The repeat is answered: our acknowledgement may have been lost.
    assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq.wrapping_add(3));
    assert_eq!(read(&mut listener, id), b"abc");
    assert!(segment.give_to(1, &mut listener).is_err());
    assert!(read(&mut listener, id).is_empty());
}

#[test]
fn overlapping_segments_give_each_byte_once() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    peer.segment(ACK, b"abcd")
        .give_to(1, &mut listener)
        .unwrap();
    // Old front, new end.
    peer.at(2, ACK, b"cdef").give_to(1, &mut listener).unwrap();
    // A piece beyond a gap, then one that covers the gap and the piece.
    peer.at(8, ACK, b"ij").give_to(1, &mut listener).unwrap();
    peer.at(5, ACK, b"fghijkl")
        .give_to(1, &mut listener)
        .unwrap();
    assert_eq!(read(&mut listener, id), b"abcdefghijkl");
    assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq.wrapping_add(12));
}

#[test]
fn a_fin_beyond_a_gap_waits() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    peer.at(3, FIN_ACK, b"def")
        .give_to(1, &mut listener)
        .unwrap();
    assert_eq!(
        listener.connection(id).unwrap().state(),
        TcpState::Established
    );
    // Data behind the peer's own end is not taken.
    peer.at(6, ACK, b"zzz").give_to(1, &mut listener).unwrap();
    peer.segment(ACK, b"abc").give_to(1, &mut listener).unwrap();
    let connection = listener.connection(id).unwrap();
    assert_eq!(connection.state(), TcpState::CloseWait);
    let mut out = [0u8; 20];
    assert_eq!(connection.receive(&mut out), Ok(6));
    assert_eq!(&out[..6], b"abcdef");
    assert_eq!(connection.receive(&mut out), Ok(0));
    assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq.wrapping_add(7));
}

#[test]
fn a_fin_before_data_already_received_is_ignored() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    peer.at(4, ACK, b"ef").give_to(1, &mut listener).unwrap();
    peer.at(2, FIN_ACK, b"c").give_to(1, &mut listener).unwrap();
    peer.segment(ACK, b"abcd")
        .give_to(1, &mut listener)
        .unwrap();
    assert_eq!(read(&mut listener, id), b"abcdef");
    assert_eq!(
        listener.connection(id).unwrap().state(),
        TcpState::Established
    );
}

#[test]
fn our_window_closes_and_opens_again() {
    let config = TcpConfig {
        receive_buffer: 1000,
        ..TcpConfig::default()
    };
    let (mut listener, peer, id) = open(config);
    let data = bytes(1200);
    peer.segment(ACK, &data).give_to(1, &mut listener).unwrap();
    let sent = sent_by(&mut listener, 1);
    assert_eq!(
        (sent[0].ack, sent[0].window),
        (peer.seq.wrapping_add(1000), 0)
    );
    // A probe against the closed window is answered, its byte not taken.
    peer.at(1000, ACK, &data[1000..1001])
        .give_to(2, &mut listener)
        .unwrap();
    assert_eq!(sent_by(&mut listener, 2)[0].window, 0);
    // A little room is not worth a message, half the buffer is.
    let mut out = [0u8; 100];
    let connection = listener.connection(id).unwrap();
    assert_eq!(connection.receive(&mut out), Ok(100));
    assert!(sent_by(&mut listener, 3).is_empty());
    assert_eq!(read(&mut listener, id), data[100..1000]);
    assert_eq!(sent_by(&mut listener, 3)[0].window, 1000);
}

#[test]
fn a_damaged_segment_changes_nothing() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    let mut segment = peer.segment(ACK, b"abc").bytes();
    *segment.last_mut().unwrap() ^= 1;
    assert_eq!(
        listener.on_segment(1, peer.end.address, server_end().address, &segment),
        Err(NetError::ChecksumMismatch)
    );
    assert!(read(&mut listener, id).is_empty());
    assert!(sent_by(&mut listener, 1).is_empty());
}

// -- Sending ----------------------------------------------------------------

#[test]
fn data_is_cut_to_the_peers_segment_size() {
    let mut listener = listener(1, TcpConfig::default());
    let end = client_end(4000);
    let syn = Crafted {
        from: end,
        seq: 1,
        ack: 0,
        flags: TcpFlags::SYN,
        window: 60_000,
        mss: Some(100),
        data: b"",
    };
    syn.give_to(0, &mut listener).unwrap();
    let start = sent_by(&mut listener, 0)[0].seq;
    let ack = Crafted {
        seq: 2,
        ack: start.wrapping_add(1),
        flags: ACK,
        mss: None,
        ..syn
    };
    ack.give_to(0, &mut listener).unwrap();
    let id = listener.accept().unwrap();
    let data = bytes(250);
    assert_eq!(listener.connection(id).unwrap().send(&data), Ok(250));
    let sent = sent_by(&mut listener, 0);
    let sizes: Vec<usize> = sent.iter().map(|s| s.data.len()).collect();
    assert_eq!(sizes, [100, 100, 50]);
    assert_eq!(sent[2].flags, ACK | TcpFlags::PSH);
}

#[test]
fn a_peer_without_the_option_gets_536_bytes_at_most() {
    let mut listener = listener(1, TcpConfig::default());
    let mut segment = Crafted {
        from: client_end(4000),
        seq: 1,
        ack: 0,
        flags: TcpFlags::SYN,
        window: 60_000,
        mss: None,
        data: b"",
    };
    segment.give_to(0, &mut listener).unwrap();
    segment.ack = sent_by(&mut listener, 0)[0].seq.wrapping_add(1);
    segment.seq = 2;
    segment.flags = ACK;
    segment.give_to(0, &mut listener).unwrap();
    let id = listener.accept().unwrap();
    let connection = listener.connection(id).unwrap();
    connection.send(&bytes(600)).unwrap();
    assert_eq!(sent_by(&mut listener, 0)[0].data.len(), 536);
}

/// Open a connection from `from` to `to` with this option in the SYN. Returns
/// what our SYN-ACK announced and the connection.
fn open_with_mss(
    listener: &mut TcpListener,
    from: TcpEndpoint,
    to: IpAddress,
    mss: Option<u16>,
) -> (Option<u16>, ConnectionId) {
    let syn = Crafted {
        from,
        seq: 1,
        ack: 0,
        flags: TcpFlags::SYN,
        window: 60_000,
        mss,
        data: b"",
    };
    syn.give_at(0, listener, to).unwrap();
    let answer = sent_by(listener, 0).remove(0);
    let ack = Crafted {
        seq: 2,
        ack: answer.seq.wrapping_add(1),
        flags: ACK,
        mss: None,
        ..syn
    };
    ack.give_at(0, listener, to).unwrap();
    (answer.mss, listener.accept().unwrap())
}

fn ipv6_end(last: u16, port: u16) -> TcpEndpoint {
    let address = crate::ipv6::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, last);
    TcpEndpoint {
        address: IpAddress::V6(address),
        port,
    }
}

#[test]
fn a_larger_segment_size_than_our_link_carries_is_not_used() {
    let mut listener = listener(1, TcpConfig::default());
    let to = server_end().address;
    let (announced, id) = open_with_mss(&mut listener, client_end(4000), to, Some(9000));
    assert_eq!(announced, Some(1460));
    let connection = listener.connection(id).unwrap();
    connection.send(&bytes(3000)).unwrap();
    assert_eq!(sent_by(&mut listener, 0)[0].data.len(), 1460);
}

#[test]
fn segment_sizes_over_ipv6() {
    for (theirs, used) in [(Some(9000), 1440), (None, 1220)] {
        let mut listener = listener(1, TcpConfig::default());
        let to = ipv6_end(1, PORT).address;
        let (announced, id) = open_with_mss(&mut listener, ipv6_end(2, 4000), to, theirs);
        assert_eq!(announced, Some(1440));
        let connection = listener.connection(id).unwrap();
        connection.send(&bytes(3000)).unwrap();
        assert_eq!(sent_by(&mut listener, 0)[0].data.len(), used);
    }
}

#[test]
fn a_small_output_buffer_cuts_the_payload() {
    let (mut listener, _, id) = open(TcpConfig::default());
    let data = bytes(250);
    listener.connection(id).unwrap().send(&data).unwrap();
    let mut out = [0u8; 120];
    for part in [&data[..100], &data[100..200], &data[200..]] {
        let sent = listener.poll_transmit(0, &mut out).unwrap().unwrap();
        assert_eq!(&out[20..sent.len], part);
    }
    assert_eq!(listener.poll_transmit(0, &mut out), Ok(None));
}

#[test]
fn a_tiny_segment_size_is_refused() {
    let mut listener = listener(1, TcpConfig::default());
    for mss in [0, 1, 63] {
        let syn = Crafted {
            from: client_end(4000),
            seq: 1,
            ack: 0,
            flags: TcpFlags::SYN,
            window: 100,
            mss: Some(mss),
            data: b"",
        };
        assert_eq!(syn.give_to(0, &mut listener), Err(NetError::InvalidHeader));
    }
    assert!(sent_by(&mut listener, 0).is_empty());
}

#[test]
fn the_peers_window_limits_what_is_in_flight() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    peer.window = 300;
    peer.segment(ACK, b"").give_to(1, &mut listener).unwrap();
    let data = bytes(1000);
    listener.connection(id).unwrap().send(&data).unwrap();
    let sent = sent_by(&mut listener, 1);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].data, data[..300]);
    peer.ack = peer.ack.wrapping_add(300);
    peer.window = 2000;
    peer.segment(ACK, b"").give_to(2, &mut listener).unwrap();
    assert_eq!(sent_by(&mut listener, 2)[0].data, data[300..]);
}

#[test]
fn lost_data_is_sent_again_with_growing_pauses() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    listener.connection(id).unwrap().send(b"data").unwrap();
    assert_eq!(sent_by(&mut listener, 0)[0].data, b"data");
    let mut times = Vec::new();
    for now in 1..10_000 {
        for segment in sent_by(&mut listener, now) {
            assert_eq!((segment.seq, &segment.data[..]), (peer.ack, &b"data"[..]));
            times.push(now);
        }
    }
    assert_eq!(times, [500, 1500, 3500, 7500]);
    peer.ack = peer.ack.wrapping_add(4);
    peer.segment(ACK, b"")
        .give_to(10_000, &mut listener)
        .unwrap();
    for now in 10_000..30_000 {
        assert!(sent_by(&mut listener, now).is_empty());
    }
}

#[test]
fn after_a_timeout_one_segment_goes_first() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    let data = bytes(5 * 1460);
    listener.connection(id).unwrap().send(&data).unwrap();
    assert_eq!(sent_by(&mut listener, 0).len(), 5);
    let again = sent_by(&mut listener, 500);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].data, data[..1460]);
    // The peer had kept the second and third: go on at the fourth.
    peer.ack = peer.ack.wrapping_add(3 * 1460);
    peer.segment(ACK, b"").give_to(501, &mut listener).unwrap();
    let rest = sent_by(&mut listener, 501);
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].data, data[3 * 1460..4 * 1460]);
}

#[test]
fn a_peer_that_never_acknowledges_is_given_up() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    listener.connection(id).unwrap().send(b"data").unwrap();
    let mut segments = 0;
    for now in 0..60_000 {
        segments += sent_by(&mut listener, now).len();
        assert!(listener.connection(id).is_some(), "gone at {now}");
    }
    assert!(segments < 25, "{segments} segments");
    let last = sent_by(&mut listener, 60_000);
    assert_eq!(last.len(), 1);
    assert_ne!(last[0].flags & TcpFlags::RST, 0);
    assert_eq!(last[0].to_port, peer.end.port);
    assert!(listener.connection(id).is_none());
    assert_eq!(listener.counters().timed_out, 1);
    assert!(sent_by(&mut listener, 200_000).is_empty());
}

#[test]
fn a_closed_window_is_probed_and_then_given_up() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    peer.window = 0;
    peer.segment(ACK, b"").give_to(0, &mut listener).unwrap();
    let data = bytes(40_000);
    // A bounded amount is held.
    let connection = listener.connection(id).unwrap();
    assert_eq!(connection.send(&data), Ok(16 * 1024));
    assert_eq!(connection.send(&data), Ok(0));
    assert_eq!(connection.send_room(), 0);
    let mut probes = 0;
    for now in 0..60_000 {
        for segment in sent_by(&mut listener, now) {
            assert_eq!(segment.data, data[..1]);
            assert_eq!(segment.seq, peer.ack);
            probes += 1;
            // The peer answers every probe and keeps its window closed.
            peer.segment(ACK, b"").give_to(now, &mut listener).unwrap();
        }
    }
    assert!((10..25).contains(&probes), "{probes} probes");
    let last = sent_by(&mut listener, 60_000);
    assert_ne!(last[0].flags & TcpFlags::RST, 0);
    assert!(listener.connection(id).is_none());
}

#[test]
fn a_window_that_opens_and_closes_does_not_gain_time() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    listener.connection(id).unwrap().send(&bytes(500)).unwrap();
    for now in 0..60_000 {
        sent_by(&mut listener, now);
        assert!(listener.connection(id).is_some(), "gone at {now}");
        // Open and closed in turn, and never an acknowledgement.
        if now % 100 == 0 {
            peer.window = if peer.window == 0 { 100 } else { 0 };
            peer.segment(ACK, b"").give_to(now, &mut listener).unwrap();
        }
    }
    sent_by(&mut listener, 60_000);
    assert!(listener.connection(id).is_none());
}

#[test]
fn a_fin_needs_room_in_the_window() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    peer.window = 5;
    peer.segment(ACK, b"").give_to(0, &mut listener).unwrap();
    let connection = listener.connection(id).unwrap();
    connection.send(b"hello").unwrap();
    connection.close(0).unwrap();
    let sent = sent_by(&mut listener, 0);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].data.len(), sent[0].flags & TcpFlags::FIN), (5, 0));
    peer.ack = peer.ack.wrapping_add(5);
    peer.segment(ACK, b"").give_to(1, &mut listener).unwrap();
    assert_eq!(sent_by(&mut listener, 1)[0].flags, FIN_ACK);
}

#[test]
fn a_window_that_opens_again_lets_data_through() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    peer.window = 0;
    peer.segment(ACK, b"").give_to(0, &mut listener).unwrap();
    let data = bytes(2000);
    listener.connection(id).unwrap().send(&data).unwrap();
    assert!(sent_by(&mut listener, 0).is_empty());
    assert_eq!(sent_by(&mut listener, 500)[0].data.len(), 1);
    // The peer threw the probe's byte away.
    peer.window = 8000;
    peer.segment(ACK, b"").give_to(600, &mut listener).unwrap();
    let sent: Vec<u8> = sent_by(&mut listener, 600)
        .into_iter()
        .flat_map(|s| s.data)
        .collect();
    assert!(sent == data);
}

#[test]
fn a_probe_that_is_taken_is_not_followed_at_once() {
    let (mut listener, mut peer, id) = open(TcpConfig::default());
    peer.window = 0;
    peer.segment(ACK, b"").give_to(0, &mut listener).unwrap();
    listener.connection(id).unwrap().send(b"abc").unwrap();
    sent_by(&mut listener, 0);
    assert_eq!(sent_by(&mut listener, 500)[0].data, b"a");
    peer.ack = peer.ack.wrapping_add(1);
    peer.segment(ACK, b"").give_to(501, &mut listener).unwrap();
    assert!(sent_by(&mut listener, 501).is_empty());
    assert_eq!(sent_by(&mut listener, 1_001)[0].data, b"b");
}

#[test]
fn an_old_segment_does_not_shrink_the_window() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    let mut old = peer.segment(ACK, b"ab");
    old.window = 0;
    peer.at(2, ACK, b"cd").give_to(1, &mut listener).unwrap();
    old.give_to(1, &mut listener).unwrap();
    listener.connection(id).unwrap().send(b"answer").unwrap();
    assert_eq!(sent_by(&mut listener, 1)[0].data, b"answer");
}

#[test]
fn impossible_acknowledgements_are_ignored() {
    let (mut listener, peer, id) = open(TcpConfig::default());
    listener.connection(id).unwrap().send(b"data").unwrap();
    sent_by(&mut listener, 0);
    for ahead in [5, 1_000_000, i32::MIN as u32, (-70_000i32) as u32] {
        let mut segment = peer.segment(ACK, b"evil");
        segment.ack = peer.ack.wrapping_add(ahead);
        assert!(segment.give_to(1, &mut listener).is_err(), "{ahead}");
        // Answered with what is true, and nothing of it is taken.
        assert_eq!(sent_by(&mut listener, 1)[0].ack, peer.seq);
    }
    assert!(read(&mut listener, id).is_empty());
    assert_eq!(sent_by(&mut listener, 500)[0].data, b"data");
}

// -- Both ends under faults -------------------------------------------------

/// Send `up` and `down` at once over a bad link, close, and check that both
/// arrive whole. Returns the time it took.
fn exchange(seed: u64, faults: Faults, up: &[u8], down: &[u8], buffer: usize) -> u64 {
    let config = TcpConfig {
        receive_buffer: buffer,
        send_buffer: buffer,
        opening_ms: 60_000,
        ..TcpConfig::default()
    };
    let mut server = listener(1, config);
    let mut client = TcpConnection::new(config).unwrap();
    let numbers = sequence_source(seed as u8);
    let mut link = Link::new(seed, faults);
    client
        .connect(link.now, &numbers, client_end(4000), server_end())
        .unwrap();
    let (mut to_send, mut to_answer) = (up, down);
    let (mut got_up, mut got_down) = (Vec::new(), Vec::new());
    let mut id = None;
    let started = link.now;
    while got_up.len() < up.len() || got_down.len() < down.len() {
        assert!(link.now < 3_000_000, "seed {seed}: no end");
        link.step(&mut client, &mut server);
        if let Ok(count) = client.send(to_send) {
            to_send = &to_send[count..];
        }
        pull(&mut client, &mut got_down);
        id = id.or_else(|| server.accept());
        let Some(id) = id else { continue };
        let connection = server.connection(id).expect("the connection ended early");
        if let Ok(count) = connection.send(to_answer) {
            to_answer = &to_answer[count..];
        }
        pull(connection, &mut got_up);
    }
    assert!(got_up == up && got_down == down, "seed {seed}: wrong data");
    let took = link.now - started;

    server
        .connection(id.unwrap())
        .unwrap()
        .close(link.now)
        .unwrap();
    for _ in 0..20_000 {
        link.step(&mut client, &mut server);
        if client.state() == TcpState::CloseWait {
            client.close(link.now).unwrap();
        }
    }
    assert_eq!(client.state(), TcpState::Closed, "seed {seed}");
    took
}

fn pull(connection: &mut TcpConnection, into: &mut Vec<u8>) {
    let mut out = [0u8; 700];
    while let Ok(count @ 1..) = connection.receive(&mut out) {
        into.extend_from_slice(&out[..count]);
    }
}

#[test]
fn a_clean_link_needs_no_resend() {
    let took = exchange(
        1,
        Faults::default(),
        &bytes(100_000),
        &bytes(50_000),
        16_384,
    );
    assert!(took < 100, "{took} ms");
}

#[test]
fn data_survives_loss_towards_the_server() {
    for seed in 1..40 {
        let faults = Faults {
            lose: [20, 0],
            ..Faults::default()
        };
        exchange(seed, faults, &bytes(30_000), &bytes(30_000), 8_000);
    }
}

#[test]
fn data_survives_loss_towards_the_client() {
    for seed in 1..40 {
        let faults = Faults {
            lose: [0, 20],
            ..Faults::default()
        };
        exchange(seed, faults, &bytes(30_000), &bytes(30_000), 8_000);
    }
}

#[test]
fn data_survives_everything_at_once() {
    for seed in 1..80 {
        let faults = Faults {
            lose: [15, 15],
            repeat: 20,
            jitter: 30,
        };
        // Odd sizes make the buffers' ends fall inside segments.
        let buffer = 500 + 137 * seed as usize;
        exchange(seed, faults, &bytes(20_011), &bytes(20_023), buffer);
    }
}

#[test]
fn ipv6_works_as_well() {
    let end = ipv6_end;
    let mut server = listener(1, TcpConfig::default());
    let mut client = TcpConnection::new(TcpConfig::default()).unwrap();
    client
        .connect(0, &sequence_source(1), end(2, 4000), end(1, PORT))
        .unwrap();
    let mut link = Link::new(1, Faults::default());
    while client.state() != TcpState::Established {
        link.step(&mut client, &mut server);
        assert!(link.now < 2_000);
    }
    client.send(&bytes(5_000)).unwrap();
    for _ in 0..10 {
        link.step(&mut client, &mut server);
    }
    let id = server.accept().unwrap();
    let connection = server.connection(id).unwrap();
    assert_eq!(connection.remote(), end(2, 4000));
    let mut got = Vec::new();
    pull(connection, &mut got);
    assert!(got == bytes(5_000));
}
