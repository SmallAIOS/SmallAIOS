// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! For the first frames a board ever sends: a device that lets out one answer
//! to a ping, and the few ARP replies without which nobody could ask for it.
//! Everything else is held back and counted.

use crate::{LinkSpeed, NetError, NetworkDevice};

/// ARP replies let out. A machine that asks asks more than once.
pub const ARP_REPLIES: u32 = 4;
/// Answers to a ping let out.
pub const ECHO_REPLIES: u32 = 1;

/// What was let out, and what was not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LetOut {
    pub arp_replies: u32,
    pub echo_replies: u32,
    pub held_back: u64,
}

pub struct OneReply<D> {
    device: D,
    let_out: LetOut,
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    ArpReply,
    EchoReply,
    Other,
}

/// By the bytes of the frame alone, so that no mistake above this matters.
fn kind(frame: &[u8]) -> Kind {
    let at = |from: usize, bytes: &[u8]| frame.get(from..from + bytes.len()) == Some(bytes);
    // To one machine, never to all.
    if frame.first().is_none_or(|first| first & 1 != 0) {
        Kind::Other
    } else if at(12, &[0x08, 0x06]) && at(20, &[0, 2]) {
        Kind::ArpReply
    } else if at(12, &[0x08, 0x00, 0x45]) && at(23, &[1]) && at(34, &[0, 0]) {
        // IPv4 without options, ICMP, echo reply.
        Kind::EchoReply
    } else {
        Kind::Other
    }
}

impl<D> OneReply<D> {
    pub fn new(device: D) -> Self {
        Self {
            device,
            let_out: LetOut::default(),
        }
    }

    pub fn let_out(&self) -> LetOut {
        self.let_out
    }

    pub fn device(&self) -> &D {
        &self.device
    }
}

impl<D: NetworkDevice> NetworkDevice for OneReply<D> {
    fn upkeep(&mut self) {
        self.device.upkeep();
    }

    /// What is held back counts as sent, or it would be offered again.
    fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        let (count, most) = match kind(frame) {
            Kind::ArpReply => (&mut self.let_out.arp_replies, ARP_REPLIES),
            Kind::EchoReply => (&mut self.let_out.echo_replies, ECHO_REPLIES),
            Kind::Other => (&mut 0, 0),
        };
        if *count >= most {
            self.let_out.held_back += 1;
            return Ok(());
        }
        self.device.send(frame)?;
        *count += 1;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        self.device.receive(buf)
    }

    fn mac_address(&self) -> [u8; 6] {
        self.device.mac_address()
    }

    fn link_status(&self) -> Option<LinkSpeed> {
        self.device.link_status()
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    /// Takes frames while there is room.
    #[derive(Default)]
    struct Wire {
        sent: Vec<Vec<u8>>,
        full: bool,
    }

    impl NetworkDevice for Wire {
        fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
            if self.full {
                return Err(NetError::RingFull);
            }
            self.sent.push(frame.to_vec());
            Ok(())
        }
        fn receive(&mut self, _: &mut [u8]) -> Result<usize, NetError> {
            Err(NetError::NoData)
        }
        fn mac_address(&self) -> [u8; 6] {
            [2, 0, 0, 0, 0, 1]
        }
        fn link_status(&self) -> Option<LinkSpeed> {
            Some(LinkSpeed::Mbps1000)
        }
    }

    fn arp(operation: u8) -> Vec<u8> {
        let mut frame = Vec::from([0x02; 60]);
        frame[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, operation]);
        frame
    }

    fn ip(protocol: u8, kind: u8) -> Vec<u8> {
        let mut frame = Vec::from([0x02; 74]);
        frame[12..15].copy_from_slice(&[8, 0, 0x45]);
        frame[23] = protocol;
        frame[34..36].copy_from_slice(&[kind, 0]);
        frame
    }

    #[test]
    fn one_echo_reply_and_a_few_arp_replies_get_out() {
        let mut device = OneReply::new(Wire::default());
        for _ in 0..10 {
            device.send(&arp(2)).unwrap();
            device.send(&ip(1, 0)).unwrap();
        }
        let sent = &device.device().sent;
        assert_eq!(sent.len(), 5);
        assert_eq!(sent.iter().filter(|f| **f == ip(1, 0)).count(), 1);
        let expected = LetOut {
            arp_replies: 4,
            echo_replies: 1,
            held_back: 15,
        };
        assert_eq!(device.let_out(), expected);
    }

    #[test]
    fn nothing_else_gets_out() {
        let mut device = OneReply::new(Wire::default());
        let mut to_all = ip(1, 0);
        to_all[..6].fill(0xff);
        let mut options = ip(1, 0);
        options[14] = 0x46;
        let mut ipv6 = ip(1, 0);
        ipv6[12..14].copy_from_slice(&[0x86, 0xdd]);
        for frame in [
            arp(1), // a question
            ip(1, 8),
            ip(17, 0), // DHCP is UDP
            ip(6, 0),
            to_all,
            options,
            ipv6,
            Vec::new(),
            Vec::from([0; 13]),
        ] {
            assert_eq!(kind(&frame), Kind::Other);
            device.send(&frame).unwrap();
        }
        assert!(device.device().sent.is_empty());
        assert_eq!(device.let_out().held_back, 9);
    }

    #[test]
    fn a_reply_that_finds_no_room_is_offered_again() {
        let mut device = OneReply::new(Wire::default());
        device.device.full = true;
        assert_eq!(device.send(&ip(1, 0)), Err(NetError::RingFull));
        assert_eq!(device.let_out(), LetOut::default());
        device.device.full = false;
        device.send(&ip(1, 0)).unwrap();
        assert_eq!(device.let_out().echo_replies, 1);
    }
}
