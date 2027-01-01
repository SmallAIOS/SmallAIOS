// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What is let in. Everything else is dropped.
//!
//! The rules are those of [`Firewall`], with "drop" as the default. ARP is not
//! IP and has no rule; it is let in by its EtherType. Of ICMP and ICMPv6 the
//! protocol code takes only echo requests and neighbour discovery.

use crate::dhcp::{CLIENT_PORT, SERVER_PORT};
use crate::firewall::{Firewall, FirewallAction, FirewallDirection, FirewallRule, Protocol};
use crate::ipv4::Ipv4Addr;
use crate::NetError;

use super::DropReason;

/// Most TCP ports that can be let in.
pub const MAX_LISTEN_PORTS: usize = 4;

pub(super) struct Filter {
    firewall: Firewall,
    ports: [Option<u16>; MAX_LISTEN_PORTS],
    dhcp_open: bool,
}

impl Filter {
    pub(super) fn new() -> Self {
        let mut filter = Filter {
            firewall: Firewall::new(FirewallAction::Drop),
            ports: [None; MAX_LISTEN_PORTS],
            dhcp_open: false,
        };
        filter.rebuild();
        filter
    }

    pub(super) fn listen(&mut self, port: u16) -> Result<(), NetError> {
        if self.ports.contains(&Some(port)) {
            return Ok(());
        }
        let free = self.ports.iter_mut().find(|slot| slot.is_none());
        *free.ok_or(NetError::TableFull)? = Some(port);
        self.rebuild();
        Ok(())
    }

    /// Let DHCP replies in while a request is open, and only then.
    pub(super) fn set_dhcp_open(&mut self, open: bool) {
        if open != self.dhcp_open {
            self.dhcp_open = open;
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        let mut firewall = Firewall::new(FirewallAction::Drop);
        let mut allow = |protocol, src_port, dst_port| {
            // The handful of rules below is far under the firewall's limit,
            // and a rule that did not fit would only let less in.
            let _ = firewall.add_rule(FirewallRule {
                direction: FirewallDirection::Inbound,
                protocol,
                src_port,
                dst_port,
                src_addr: None,
                dst_addr: None,
                action: FirewallAction::Allow,
                priority: 1,
            });
        };
        allow(Protocol::Icmp, None, None);
        allow(Protocol::Icmpv6, None, None);
        for port in self.ports.iter().flatten() {
            allow(Protocol::Tcp, None, Some(*port));
        }
        if self.dhcp_open {
            allow(Protocol::Udp, Some(SERVER_PORT), Some(CLIENT_PORT));
        }
        self.firewall = firewall;
    }

    pub(super) fn check_v4(
        &self,
        protocol: Protocol,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        ports: Option<(u16, u16)>,
    ) -> Result<(), DropReason> {
        verdict(self.firewall.evaluate(
            FirewallDirection::Inbound,
            protocol,
            *src.as_bytes(),
            *dst.as_bytes(),
            ports.map(|p| p.0),
            ports.map(|p| p.1),
        ))
    }

    pub(super) fn check_v6(
        &self,
        protocol: Protocol,
        ports: Option<(u16, u16)>,
    ) -> Result<(), DropReason> {
        verdict(self.firewall.evaluate_ipv6(
            FirewallDirection::Inbound,
            protocol,
            ports.map(|p| p.0),
            ports.map(|p| p.1),
        ))
    }
}

fn verdict(action: FirewallAction) -> Result<(), DropReason> {
    match action {
        FirewallAction::Allow => Ok(()),
        FirewallAction::Drop | FirewallAction::Reject => Err(DropReason::Filtered),
    }
}
