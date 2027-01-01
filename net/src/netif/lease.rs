// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Drives the DHCP client: when to send, where to, and what follows from the
//! answers. The messages and the rules of a lease are in [`crate::dhcp`].
//!
//! Not done: asking by ARP whether another station already has the address
//! before using it, and confirming a lease at once after the link was lost.
//! RFC 2131 recommends both; a clash shows in the counter for
//! [`DropReason::AddressConflict`].

use crate::dhcp::{
    DhcpClient, DhcpLease, DhcpMessage, DhcpState, FIXED_HEADER_LEN, MAGIC_COOKIE_LEN,
    MSG_TYPE_ACK, MSG_TYPE_NAK, MSG_TYPE_OFFER,
};
use crate::ethernet::MacAddress;
use crate::ipv4::Ipv4Addr;

use super::{DropReason, IpAddr, Ipv4Config, NetEvent, Stack};

/// Pause after the first unanswered message; doubles up to the longest one
/// (RFC 2131 section 4.1). A random part of up to a second is added.
const FIRST_PAUSE_MS: u64 = 4_000;
const LONGEST_PAUSE_MS: u64 = 64_000;
const JITTER_MS: u64 = 1_000;
/// Requests sent for one offer before looking for a server again.
const MAX_REQUESTS: u8 = 4;
/// Shortest pause between two renewal requests (RFC 2131 section 4.4.5).
const RENEWAL_PAUSE_MS: u64 = 60_000;
/// Pause while the server's link-layer address is asked for, and how often to
/// try that in a row.
const RESOLVE_WAIT_MS: u64 = 1_000;
const MAX_RESOLVE_WAITS: u8 = 3;
/// Pause after a lease has ended, so that a server handing out leases of no
/// length cannot keep us busy.
const EXPIRED_PAUSE_MS: u64 = 1_000;
/// Pause after a message that found no room in the queue.
const QUEUE_WAIT_MS: u64 = 100;
/// Some servers ignore messages shorter than a BOOTP one (RFC 1542
/// section 2.1).
const MIN_MESSAGE_LEN: usize = 300;

pub(super) struct LeaseDriver {
    client: DhcpClient,
    mac: [u8; 6],
    /// When to send next.
    next_ms: u64,
    /// Pause after the next message of this exchange.
    pause_ms: u64,
    /// Pause before the next exchange, after one that failed.
    restart_pause_ms: u64,
    /// Requests sent for the current offer, or waits for the server's
    /// link-layer address in a row.
    tries: u8,
    /// When the last request went into the queue. A lease counts from there.
    asked_ms: u64,
    /// The lease clock has been advanced up to here.
    clock_ms: u64,
    /// The event for "no answer" has been raised for this search.
    said_silent: bool,
}

/// What became of an attempt to send.
enum Sent {
    Yes,
    QueueFull,
    Resolving,
    NoWay,
}

impl LeaseDriver {
    pub(super) fn new(mac: [u8; 6]) -> Self {
        LeaseDriver {
            client: DhcpClient::new(mac),
            mac,
            next_ms: 0,
            pause_ms: FIRST_PAUSE_MS,
            restart_pause_ms: FIRST_PAUSE_MS,
            tries: 0,
            asked_ms: 0,
            clock_ms: 0,
            said_silent: false,
        }
    }

    /// Start asking at once if there is no lease; the pauses so far were about
    /// a link that was not there.
    pub(super) fn link_is_up(&mut self, now_ms: u64) {
        if self.client.current_lease().is_none() {
            self.next_ms = now_ms;
            self.pause_ms = FIRST_PAUSE_MS;
            self.restart_pause_ms = FIRST_PAUSE_MS;
        }
    }

    fn is_waiting_for_answer(&self) -> bool {
        matches!(
            self.client.current_state(),
            DhcpState::Selecting
                | DhcpState::Requesting
                | DhcpState::Renewing
                | DhcpState::Rebinding
        )
    }

    /// Give up this exchange and plan the next.
    fn plan_restart(&mut self, now_ms: u64) {
        self.next_ms = now_ms + self.restart_pause_ms;
        self.restart_pause_ms = (self.restart_pause_ms * 2).min(LONGEST_PAUSE_MS);
    }
}

impl Stack {
    /// Advance the lease clock, and send what is due.
    pub(super) fn run_lease(&mut self) {
        let Some(mut driver) = self.lease.take() else {
            return;
        };
        self.advance_lease_clock(&mut driver);
        if self.link_up && self.now_ms >= driver.next_ms {
            self.send_next(&mut driver);
        }
        self.filter.set_dhcp_open(driver.is_waiting_for_answer());
        self.lease = Some(driver);
    }

    fn advance_lease_clock(&mut self, driver: &mut LeaseDriver) {
        if driver.client.current_lease().is_none() {
            return;
        }
        let secs = self.now_ms.saturating_sub(driver.clock_ms) / 1000;
        if secs == 0 {
            return;
        }
        driver.clock_ms += secs * 1000;
        let secs = u32::try_from(secs).unwrap_or(u32::MAX);
        if driver.client.check_renewal(secs).is_some() {
            // T1 or T2 has passed; send_next builds the message.
            driver.next_ms = self.now_ms;
            driver.tries = 0;
        }
        if driver.client.current_state() == DhcpState::Expired {
            self.v4.set_config(None);
            self.events.push(NetEvent::Ipv4Lost);
            driver.next_ms = self.now_ms + EXPIRED_PAUSE_MS;
        }
    }

    fn send_next(&mut self, driver: &mut LeaseDriver) {
        let state = driver.client.current_state();
        let start_over = match state {
            DhcpState::Init | DhcpState::Expired => true,
            DhcpState::Requesting => driver.tries >= MAX_REQUESTS,
            _ => false,
        };
        if start_over {
            if state == DhcpState::Requesting {
                // An offer that led nowhere; do not hurry into the next one.
                driver.plan_restart(self.now_ms);
                driver.client = DhcpClient::new(driver.mac);
                return;
            }
            driver.client.set_transaction_id(self.next_random() as u32);
            driver.client.start_discover();
            driver.pause_ms = FIRST_PAUSE_MS;
            driver.said_silent = false;
        } else if state == DhcpState::Selecting
            && driver.pause_ms > FIRST_PAUSE_MS
            && !driver.said_silent
        {
            driver.said_silent = true;
            self.events.push(NetEvent::DhcpSilent);
        }

        let Some(message) = driver.client.resend() else {
            // Bound: nothing to send before the lease clock says so.
            driver.next_ms = u64::MAX;
            return;
        };
        let now = self.now_ms;
        let renewal_pause = || {
            let left = driver.client.secs_to_next_deadline().unwrap_or(u32::MAX);
            (u64::from(left) * 1000 / 2).max(RENEWAL_PAUSE_MS)
        };
        match self.send_lease_message(&driver.client, &message) {
            Sent::QueueFull => driver.next_ms = now + QUEUE_WAIT_MS,
            Sent::Resolving if driver.tries < MAX_RESOLVE_WAITS => {
                driver.tries += 1;
                driver.next_ms = now + RESOLVE_WAIT_MS;
            }
            Sent::Resolving | Sent::NoWay => {
                driver.tries = 0;
                driver.next_ms = now + renewal_pause();
            }
            Sent::Yes => {
                driver.asked_ms = now;
                match driver.client.current_state() {
                    DhcpState::Renewing | DhcpState::Rebinding => {
                        driver.tries = 0;
                        driver.next_ms = now + renewal_pause();
                    }
                    _ => {
                        driver.tries = driver.tries.saturating_add(1);
                        driver.next_ms = now + driver.pause_ms + self.next_random() % JITTER_MS;
                        driver.pause_ms = (driver.pause_ms * 2).min(LONGEST_PAUSE_MS);
                    }
                }
            }
        }
    }

    fn send_lease_message(&mut self, client: &DhcpClient, message: &DhcpMessage) -> Sent {
        let src = self.v4.config.map_or(Ipv4Addr::ANY, |c| c.addr);
        let server = client.current_lease().map(|lease| lease.server_id);
        let (mac, dst) = match (client.current_state(), server, self.v4.config) {
            (DhcpState::Renewing, Some(server), Some(config)) => {
                let [a, b, c, d] = server;
                let server = Ipv4Addr::new(a, b, c, d);
                let Some(hop) = config.next_hop(server) else {
                    return Sent::NoWay;
                };
                match self.resolve(IpAddr::V4(hop)) {
                    Some(mac) => (mac, server),
                    None => return Sent::Resolving,
                }
            }
            _ => (MacAddress::BROADCAST, Ipv4Addr::BROADCAST),
        };
        let len = FIXED_HEADER_LEN + MAGIC_COOKIE_LEN + message.options_len;
        let sent = self.send_dhcp_datagram(mac, src, dst, len.max(MIN_MESSAGE_LEN), |data| {
            // `data` is at least as long as the message, so this cannot fail;
            // if it did, the server would get zeros and not answer.
            let _ = message.serialize(data);
        });
        match sent {
            Some(()) => Sent::Yes,
            None => Sent::QueueFull,
        }
    }

    /// A datagram from a DHCP server's port to ours.
    pub(super) fn input_lease(&mut self, payload: &[u8]) -> Result<(), DropReason> {
        let message = DhcpMessage::parse(payload).map_err(|_| DropReason::BadHeader)?;
        let Some(mut driver) = self.lease.take() else {
            return Err(DropReason::Unexpected);
        };
        let result = if message.chaddr[..6] == driver.mac {
            self.input_lease_message(&mut driver, &message)
        } else {
            Err(DropReason::NotForUs)
        };
        self.filter.set_dhcp_open(driver.is_waiting_for_answer());
        self.lease = Some(driver);
        result
    }

    fn input_lease_message(
        &mut self,
        driver: &mut LeaseDriver,
        message: &DhcpMessage,
    ) -> Result<(), DropReason> {
        match message.get_message_type() {
            Some(MSG_TYPE_OFFER) => {
                // The request it returns is built again when it is sent.
                let request = driver.client.handle_offer(message);
                request.ok_or(DropReason::Unexpected)?;
                driver.tries = 0;
                driver.pause_ms = FIRST_PAUSE_MS;
                driver.next_ms = self.now_ms;
                Ok(())
            }
            Some(MSG_TYPE_ACK) => {
                let lease = driver.client.handle_ack(message);
                let lease = lease.ok_or(DropReason::Unexpected)?;
                driver.clock_ms = driver.asked_ms;
                driver.next_ms = u64::MAX;
                driver.restart_pause_ms = FIRST_PAUSE_MS;
                let config = Some(config_of(&lease));
                if config != self.v4.config {
                    self.v4.set_config(config);
                    self.events.push(NetEvent::Ipv4Ready);
                }
                Ok(())
            }
            Some(MSG_TYPE_NAK) => {
                driver.client.handle_nak(message);
                if driver.client.current_state() != DhcpState::Init {
                    return Err(DropReason::Unexpected);
                }
                driver.plan_restart(self.now_ms);
                self.events.push(NetEvent::DhcpRefused);
                if self.v4.config.is_some() {
                    self.v4.set_config(None);
                    self.events.push(NetEvent::Ipv4Lost);
                }
                Ok(())
            }
            _ => Err(DropReason::BadHeader),
        }
    }
}

/// The address settings of a lease the client has accepted. A gateway we could
/// not reach is left out.
fn config_of(lease: &DhcpLease) -> Ipv4Config {
    let addr = |[a, b, c, d]: [u8; 4]| Ipv4Addr::new(a, b, c, d);
    let without_gateway = Ipv4Config {
        addr: addr(lease.ip_addr),
        prefix_len: u32::from_be_bytes(lease.subnet_mask).leading_ones() as u8,
        gateway: None,
    };
    let with_gateway = Ipv4Config {
        gateway: Some(addr(lease.gateway)),
        ..without_gateway
    };
    if with_gateway.is_usable() {
        with_gateway
    } else {
        without_gateway
    }
}
