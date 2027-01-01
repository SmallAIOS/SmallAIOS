// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Slots, limits, opening and closing.

use alloc::vec::Vec;

use super::testutil::*;
use super::*;

const SYN: u8 = TcpFlags::SYN;
const ACK: u8 = TcpFlags::ACK;
const RST: u8 = TcpFlags::RST;
const FIN_ACK: u8 = TcpFlags::FIN | TcpFlags::ACK;

fn syn_from(port: u16, start: u32) -> Crafted<'static> {
    Crafted {
        from: client_end(port),
        seq: start,
        ack: 0,
        flags: SYN,
        window: 60_000,
        mss: Some(1460),
        data: b"",
    }
}

// -- Opening ----------------------------------------------------------------

#[test]
fn sequence_numbers_differ_between_peers() {
    let mut listener = listener(8, TcpConfig::default());
    let mut starts: Vec<u32> = (0..8)
        .map(|i| Peer::half_open(&mut listener, 0, 4000 + i, 1).ack)
        .collect();
    starts.sort_unstable();
    starts.dedup();
    assert_eq!(starts.len(), 8);
}

#[test]
fn a_lost_syn_ack_is_sent_again() {
    let mut listener = listener(1, TcpConfig::default());
    syn_from(4000, 9).give_to(0, &mut listener).unwrap();
    let first = sent_by(&mut listener, 0);
    // By itself after the timeout, and when the peer repeats its SYN.
    assert_eq!(sent_by(&mut listener, 500), first);
    assert!(syn_from(4000, 9).give_to(600, &mut listener).is_err());
    assert_eq!(sent_by(&mut listener, 600), first);
}

#[test]
fn a_wrong_acknowledgement_does_not_open() {
    let mut listener = listener(1, TcpConfig::default());
    let mut peer = Peer::half_open(&mut listener, 0, 4000, 9);
    let right = peer.ack;
    peer.ack = right.wrapping_add(1);
    assert!(peer.segment(ACK, b"").give_to(1, &mut listener).is_err());
    let answer = sent_by(&mut listener, 1);
    assert_eq!((answer[0].flags, answer[0].seq), (RST, peer.ack));
    assert!(listener.accept().is_none());
    // The real peer still gets in, with data in the same segment.
    peer.ack = right;
    peer.segment(ACK, b"hi").give_to(2, &mut listener).unwrap();
    let id = listener.accept().unwrap();
    assert_eq!(listener.connection(id).unwrap().receive_len(), 2);
}

#[test]
fn an_acknowledgement_before_our_syn_is_out_does_not_open() {
    let mut listener = listener(1, TcpConfig::default());
    syn_from(4000, 9).give_to(0, &mut listener).unwrap();
    for ack in [0, 1, u32::MAX] {
        let guess = Crafted {
            seq: 10,
            ack,
            flags: ACK,
            ..syn_from(4000, 0)
        };
        assert!(guess.give_to(0, &mut listener).is_err());
    }
    assert!(listener.accept().is_none());
}

#[test]
fn a_flood_of_opens_takes_no_more_than_the_slots() {
    let mut listener = listener(4, TcpConfig::default());
    let (peer, id) = Peer::open(&mut listener, 0, 4000, 77);
    for i in 0..10_000u32 {
        let syn = syn_from(5000 + (i % 50_000) as u16, i);
        let result = syn.give_to(1, &mut listener);
        assert_eq!(result.is_ok(), i < 3);
    }
    assert_eq!(listener.slots(), 4);
    assert_eq!(listener.counters().no_slot, 9_997);
    assert_eq!(sent_by(&mut listener, 1).len(), 3);
    // The open connection is served all the same.
    peer.segment(ACK, b"ask").give_to(2, &mut listener).unwrap();
    let connection = listener.connection(id).unwrap();
    let mut out = [0u8; 8];
    assert_eq!(connection.receive(&mut out), Ok(3));
    connection.send(b"reply").unwrap();
    let sent = sent_by(&mut listener, 2);
    assert!(sent.iter().any(|s| s.data == b"reply"));
    // Requests nobody completes leave after their time; then there is room.
    sent_by(&mut listener, 5_001);
    assert_eq!(listener.counters().timed_out, 3);
    Peer::open(&mut listener, 5_001, 4001, 1);
}

#[test]
fn impossible_senders_get_no_slot() {
    let mut listener = listener(1, TcpConfig::default());
    for address in [
        crate::ipv4::Ipv4Addr::ANY,
        crate::ipv4::Ipv4Addr::BROADCAST,
        crate::ipv4::Ipv4Addr::new(224, 0, 0, 1),
    ] {
        let mut syn = syn_from(4000, 1);
        syn.from.address = IpAddress::V4(address);
        assert_eq!(syn.give_to(0, &mut listener), Err(NetError::InvalidAddress));
    }
    assert!(syn_from(0, 1).give_to(0, &mut listener).is_err());
    for extra in [TcpFlags::FIN, RST] {
        let mut syn = syn_from(4000, 1);
        syn.flags |= extra;
        assert!(syn.give_to(0, &mut listener).is_err());
    }
    assert!(sent_by(&mut listener, 0).is_empty());
}

#[test]
fn strays_are_refused_without_state() {
    let mut listener = listener(1, TcpConfig::default());
    let stray = Crafted {
        ack: 1234,
        flags: ACK,
        ..syn_from(4000, 50)
    };
    for _ in 0..100 {
        assert_eq!(stray.give_to(0, &mut listener), Err(NetError::NotFound));
    }
    let answers = sent_by(&mut listener, 0);
    assert_eq!(answers.len(), 4, "the rest is dropped");
    assert_eq!((answers[0].flags, answers[0].seq), (RST, 1234));
    // A reset is never answered.
    let reset = Crafted {
        flags: RST | ACK,
        ..stray
    };
    assert!(reset.give_to(0, &mut listener).is_err());
    assert!(sent_by(&mut listener, 0).is_empty());
}

#[test]
fn another_port_is_not_ours() {
    let mut listener = TcpListener::new(81, 1, TcpConfig::default(), sequence_source(1)).unwrap();
    assert_eq!(
        syn_from(4000, 1).give_to(0, &mut listener),
        Err(NetError::NotFound)
    );
    assert!(sent_by(&mut listener, 0).is_empty());
}

#[test]
fn sizes_that_cannot_work_are_refused() {
    let good = TcpConfig::default();
    for bad in [
        TcpConfig {
            receive_buffer: 0,
            ..good
        },
        TcpConfig {
            send_buffer: usize::MAX,
            ..good
        },
        TcpConfig { mtu: 575, ..good },
        TcpConfig {
            resend_ms: 0,
            ..good
        },
    ] {
        assert!(TcpListener::new(1, 1, bad, sequence_source(1)).is_err());
    }
    assert!(TcpListener::new(1, 0, good, sequence_source(1)).is_err());
}

// -- Silence ----------------------------------------------------------------

#[test]
fn a_silent_peer_loses_its_slot() {
    let mut listener = listener(1, TcpConfig::default());
    let (_, id) = Peer::open(&mut listener, 0, 4000, 1);
    assert!(sent_by(&mut listener, 59_999).is_empty());
    assert!(listener.connection(id).is_some());
    let last = sent_by(&mut listener, 60_000);
    assert_eq!(last[0].flags, RST | ACK);
    assert!(listener.connection(id).is_none());
    // The slot works for the next peer, and the old name stays dead.
    Peer::open(&mut listener, 60_001, 4001, 1);
    assert!(listener.connection(id).is_none());
}

#[test]
fn repeated_acknowledgements_are_not_activity() {
    let mut listener = listener(1, TcpConfig::default());
    let (peer, id) = Peer::open(&mut listener, 0, 4000, 1);
    for now in (0..60_000).step_by(1000) {
        peer.segment(ACK, b"").give_to(now, &mut listener).unwrap();
        sent_by(&mut listener, now);
    }
    sent_by(&mut listener, 60_000);
    assert!(listener.connection(id).is_none());
}

#[test]
fn an_application_at_work_keeps_the_connection() {
    let mut listener = listener(1, TcpConfig::default());
    let (_, id) = Peer::open(&mut listener, 0, 4000, 1);
    for now in (0..300_000).step_by(30_000) {
        listener.connection(id).unwrap().mark_active(now);
        assert!(sent_by(&mut listener, now).is_empty());
    }
    assert!(listener.connection(id).is_some());
}

// -- Closing ----------------------------------------------------------------

/// Bring a connection into `state`. The peer's numbers are up to date.
fn bring_to(state: TcpState) -> (TcpListener, Peer, Option<ConnectionId>) {
    let mut listener = listener(1, TcpConfig::default());
    if state == TcpState::SynReceived {
        let peer = Peer::half_open(&mut listener, 0, 4000, 1);
        return (listener, peer, None);
    }
    let (mut peer, id) = Peer::open(&mut listener, 0, 4000, 1);
    let peer_closes = |listener: &mut TcpListener, peer: &mut Peer| {
        peer.segment(FIN_ACK, b"").give_to(0, listener).unwrap();
        peer.seq = peer.seq.wrapping_add(1);
        assert_eq!(sent_by(listener, 0).last().unwrap().ack, peer.seq);
    };
    let we_close = |listener: &mut TcpListener| {
        listener.connection(id).unwrap().close(0).unwrap();
        let sent = sent_by(listener, 0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].flags, FIN_ACK);
    };
    let peer_acknowledges = |listener: &mut TcpListener, peer: &mut Peer| {
        peer.ack = peer.ack.wrapping_add(1);
        peer.segment(ACK, b"").give_to(0, listener).unwrap();
    };
    match state {
        TcpState::CloseWait => peer_closes(&mut listener, &mut peer),
        TcpState::LastAck => {
            peer_closes(&mut listener, &mut peer);
            we_close(&mut listener);
        }
        TcpState::FinWait1 => we_close(&mut listener),
        TcpState::FinWait2 => {
            we_close(&mut listener);
            peer_acknowledges(&mut listener, &mut peer);
        }
        TcpState::Closing => {
            we_close(&mut listener);
            peer_closes(&mut listener, &mut peer);
        }
        TcpState::TimeWait => {
            we_close(&mut listener);
            peer_acknowledges(&mut listener, &mut peer);
            peer_closes(&mut listener, &mut peer);
        }
        _ => assert_eq!(state, TcpState::Established),
    }
    assert_eq!(listener.connection(id).unwrap().state(), state);
    (listener, peer, Some(id))
}

/// Every state a listener's connection can be in.
const STATES: [TcpState; 8] = [
    TcpState::SynReceived,
    TcpState::Established,
    TcpState::CloseWait,
    TcpState::LastAck,
    TcpState::FinWait1,
    TcpState::FinWait2,
    TcpState::Closing,
    TcpState::TimeWait,
];

fn slot_is_free(listener: &mut TcpListener) -> bool {
    syn_from(9999, 1).give_to(0, listener).is_ok()
}

#[test]
fn a_reset_ends_every_state() {
    for state in STATES {
        let (mut listener, peer, id) = bring_to(state);
        peer.segment(RST, b"").give_to(0, &mut listener).unwrap();
        assert!(
            id.is_none_or(|id| listener.connection(id).is_none()),
            "{state:?}"
        );
        assert!(sent_by(&mut listener, 0).is_empty(), "{state:?}");
        assert!(slot_is_free(&mut listener), "{state:?}");
    }
}

#[test]
fn a_reset_ends_an_open_that_was_asked_for() {
    let mut client = TcpConnection::new(TcpConfig::default()).unwrap();
    client
        .connect(0, &sequence_source(1), client_end(4000), server_end())
        .unwrap();
    let mut out = [0u8; 100];
    let syn = client.poll_transmit(0, &mut out).unwrap().unwrap();
    let start = TcpHeader::parse(&out[..syn.len]).unwrap().0.seq_num;
    let answer = |ack: u32, flags: u8| {
        let mut out = [0u8; 40];
        let fields = super::segment::Fields {
            ack,
            flags,
            ..Default::default()
        };
        let (from, to) = (server_end(), client_end(4000));
        super::segment::write_segment(&mut out, from, to, fields, 0, |_| {}).unwrap();
        out
    };
    // Only a reset that answers our SYN counts.
    let forged = answer(start, RST | ACK);
    assert!(client.on_segment(0, &forged[..20]).is_err());
    assert_eq!(client.state(), TcpState::SynSent);
    let real = answer(start.wrapping_add(1), RST | ACK);
    client.on_segment(0, &real[..20]).unwrap();
    assert_eq!(client.state(), TcpState::Closed);
}

#[test]
fn a_reset_or_syn_with_a_guessed_number_ends_nothing() {
    for state in STATES {
        for flags in [RST, SYN, SYN | ACK] {
            if state == TcpState::TimeWait && flags == SYN {
                continue; // May open again: see `the_same_ends_can_open_again`.
            }
            let (mut listener, peer, id) = bring_to(state);
            for offset in [1, 100, -1, 1 << 20] {
                let result = peer.at(offset, flags, b"").give_to(0, &mut listener);
                assert!(result.is_err(), "{state:?} {flags} {offset}");
            }
            if let Some(id) = id {
                assert_eq!(listener.connection(id).unwrap().state(), state);
                // In the window it is answered, so a real peer can confirm.
                let answer = sent_by(&mut listener, 0);
                assert_eq!(answer.last().unwrap().ack, peer.seq);
            } else {
                peer.segment(ACK, b"").give_to(0, &mut listener).unwrap();
                assert!(listener.accept().is_some());
            }
        }
    }
}

#[test]
fn closing_sends_the_rest_first() {
    let mut listener = listener(1, TcpConfig::default());
    let (mut peer, id) = Peer::open(&mut listener, 0, 4000, 1);
    let connection = listener.connection(id).unwrap();
    connection.send(b"last words").unwrap();
    connection.close(0).unwrap();
    assert_eq!(connection.send(b"more"), Err(NetError::InvalidProtocol));
    assert_eq!(connection.close(0), Err(NetError::InvalidProtocol));
    let sent = sent_by(&mut listener, 0);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].data, b"last words");
    assert_eq!(sent[0].flags, FIN_ACK | TcpFlags::PSH);
    // Both are sent again together.
    assert_eq!(sent_by(&mut listener, 500), sent);
    // Data acknowledged, FIN lost: only the FIN is repeated.
    peer.ack = peer.ack.wrapping_add(10);
    peer.segment(ACK, b"").give_to(600, &mut listener).unwrap();
    assert!(sent_by(&mut listener, 600).is_empty());
    let again = sent_by(&mut listener, 1_100);
    assert_eq!((again[0].flags, again[0].data.len()), (FIN_ACK, 0));
    // The peer may still send.
    peer.segment(ACK, b"late")
        .give_to(1_200, &mut listener)
        .unwrap();
    let mut out = [0u8; 8];
    assert_eq!(listener.connection(id).unwrap().receive(&mut out), Ok(4));
}

#[test]
fn after_finish_what_arrives_is_thrown_away() {
    let config = TcpConfig {
        receive_buffer: 100,
        ..TcpConfig::default()
    };
    let mut listener = listener(1, config);
    let (mut peer, id) = Peer::open(&mut listener, 0, 4000, 1);
    listener.connection(id).unwrap().finish(0).unwrap();
    for now in 0..50 {
        peer.segment(ACK, &[7; 100])
            .give_to(now, &mut listener)
            .unwrap();
        peer.seq = peer.seq.wrapping_add(100);
        let sent = sent_by(&mut listener, now);
        let last = sent.last().unwrap();
        assert_eq!((last.ack, last.window), (peer.seq, 100));
    }
}

#[test]
fn closing_has_a_time_limit_in_every_state() {
    for state in STATES {
        let (mut listener, _, _) = bring_to(state);
        let mut resets = 0;
        for now in (0..=60_000).step_by(100) {
            let sent = sent_by(&mut listener, now);
            resets += sent.iter().filter(|s| s.flags & RST != 0).count();
        }
        // A half-open or finished connection ends silently.
        let silent = matches!(state, TcpState::SynReceived | TcpState::TimeWait);
        assert_eq!(resets, usize::from(!silent), "{state:?}");
        assert!(slot_is_free(&mut listener), "{state:?}");
        assert_eq!(listener.counters().no_slot, 0);
    }
}

#[test]
fn abort_tells_the_peer_once() {
    for state in STATES {
        let (mut listener, peer, Some(id)) = bring_to(state) else {
            continue;
        };
        listener.connection(id).unwrap().abort();
        assert!(listener.connection(id).is_none());
        let sent = sent_by(&mut listener, 0);
        assert_eq!(sent.len(), 1, "{state:?}");
        assert_eq!(sent[0].flags, RST | ACK);
        // The number a peer accepts a reset with.
        assert_eq!(sent[0].seq.wrapping_sub(peer.ack), our_fin_in_flight(state));
        assert!(sent_by(&mut listener, 0).is_empty());
    }
}

fn our_fin_in_flight(state: TcpState) -> u32 {
    u32::from(matches!(
        state,
        TcpState::FinWait1 | TcpState::Closing | TcpState::LastAck
    ))
}

#[test]
fn a_finished_connection_answers_a_repeated_fin() {
    let (mut listener, peer, _) = bring_to(TcpState::TimeWait);
    assert!(peer.at(-1, FIN_ACK, b"").give_to(5, &mut listener).is_err());
    let sent = sent_by(&mut listener, 5);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].flags, sent[0].ack), (ACK, peer.seq));
}

#[test]
fn finished_connections_make_room() {
    // Far more connections than slots, one after the other, no time passing.
    let mut listener = listener(2, TcpConfig::default());
    for port in 4000..5000 {
        let (mut peer, id) = Peer::open(&mut listener, 0, port, 1);
        listener.connection(id).unwrap().close(0).unwrap();
        sent_by(&mut listener, 0);
        peer.ack = peer.ack.wrapping_add(1);
        peer.segment(FIN_ACK, b"")
            .give_to(0, &mut listener)
            .unwrap();
        sent_by(&mut listener, 0);
        let state = listener.connection(id).unwrap().state();
        assert_eq!(state, TcpState::TimeWait);
    }
    assert_eq!(listener.counters().no_slot, 0);
    assert_eq!(listener.counters().accepted, 1000);
}

#[test]
fn a_peer_that_never_closes_makes_room_once_it_has_everything() {
    let mut listener = listener(1, TcpConfig::default());
    let (mut peer, id) = Peer::open(&mut listener, 0, 4000, 1);
    let connection = listener.connection(id).unwrap();
    connection.send(b"answer").unwrap();
    connection.finish(0).unwrap();
    sent_by(&mut listener, 0);
    // Not while the answer may still be lost ...
    assert!(syn_from(4001, 1).give_to(1, &mut listener).is_err());
    peer.ack = peer.ack.wrapping_add(7);
    peer.segment(ACK, b"").give_to(2, &mut listener).unwrap();
    // ... but as soon as it has arrived.
    Peer::open(&mut listener, 3, 4001, 1);
    assert!(listener.connection(id).is_none());
}

#[test]
fn the_same_ends_can_open_again() {
    let (mut listener, peer, id) = bring_to(TcpState::TimeWait);
    let old_end = peer.ack;
    // Not with an old number ...
    assert!(syn_from(4000, peer.seq.wrapping_sub(1))
        .give_to(1, &mut listener)
        .is_err());
    assert_eq!(
        listener.connection(id.unwrap()).unwrap().state(),
        TcpState::TimeWait
    );
    sent_by(&mut listener, 1);
    // ... but with a later one, and our numbers go on as well.
    let (again, _) = Peer::open(&mut listener, 1, 4000, peer.seq.wrapping_add(10));
    let gap = again.ack.wrapping_sub(old_end) as i32;
    assert!(gap > 0);
}

// -- Nonsense ---------------------------------------------------------------

#[test]
fn random_segments_do_no_harm() {
    let (data, mut lottery) = ([0x5A; 300], Lottery::new(3));
    let config = TcpConfig {
        receive_buffer: 400,
        send_buffer: 400,
        ..TcpConfig::default()
    };
    let mut listener = listener(3, config);
    let mut out = [0u8; 100];
    let mut seqs = [(0u32, 0u32); 4];
    let mut ids = Vec::new();
    let mut opened = 0;
    for now in 0..200_000u64 {
        let who = lottery.below(4);
        let near =
            |lottery: &mut Lottery| [0, 0, 0, 1, 1, 300, 401, u32::MAX, 1 << 31][lottery.below(9)];
        let segment = Crafted {
            from: client_end(4000 + who as u16),
            seq: seqs[who].0.wrapping_add(near(&mut lottery)),
            ack: seqs[who].1.wrapping_add(near(&mut lottery)),
            flags: [ACK, ACK, SYN, FIN_ACK, RST, 0x3F, 0][lottery.below(7)],
            window: [0, 1, 100, 60_000][lottery.below(4)],
            mss: [None, Some(1460), Some(64), Some(0)][lottery.below(4)],
            data: &data[..lottery.below(301)],
        };
        let _ = segment.give_to(now, &mut listener);
        if let Some(id) = listener.accept() {
            opened += 1;
            let _ = listener.connection(id).unwrap().send(&data);
            ids.push(id);
        }
        ids.retain(|&id| listener.connection(id).is_some());
        assert!(ids.len() <= 3);
        for &id in &ids {
            let connection = listener.connection(id).unwrap();
            let _ = connection.receive(&mut out);
            if lottery.below(50) == 0 {
                let _ = connection.close(now);
            }
        }
        for sent in sent_by(&mut listener, now) {
            assert!(sent.data.len() <= 400);
            // Play along, so that the deeper states are reached.
            let known = &mut seqs[usize::from(sent.to_port - 4000)];
            known.1 = sent.seq.wrapping_add(sent.data.len() as u32);
            if sent.flags & ACK != 0 {
                known.0 = sent.ack;
            }
        }
    }
    assert!(opened > 1_000, "only {opened} connections opened");
}
