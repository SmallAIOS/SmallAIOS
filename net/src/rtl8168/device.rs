// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The driver as a [`NetworkDevice`].

use super::regs::Registers;
use super::status::Link;
use super::{ReceiveError, Rtl8168, SendError, MAX_FRAME};
use crate::{LinkSpeed, NetError, NetworkDevice};

/// For a driver whose start-up is done: an interface asks for the address when
/// it is created, and only the board can switch bus mastering on. Before that
/// the address is all zeros, which no interface accepts.
///
/// If the chip fails later, the link is down for good and
/// [`Rtl8168::status`] says why.
impl<R: Registers> NetworkDevice for Rtl8168<R> {
    fn upkeep(&mut self) {
        // The driver keeps the error and shows it in its status.
        let _ = self.poll();
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        Rtl8168::send(self, frame).map_err(|error| match error {
            SendError::Busy => NetError::RingFull,
            SendError::NotRunning | SendError::ReceiveOnly | SendError::LinkDown => {
                NetError::DeviceNotReady
            }
            SendError::BadLength => NetError::InvalidHeader,
        })
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        match Rtl8168::receive(self, buf) {
            Ok(Some(length)) => Ok(length),
            // Bad frames use up the share too: others may still be waiting.
            Ok(None) if self.rx_share == 0 => Err(NetError::DeviceNotReady),
            Ok(None) => Err(NetError::NoData),
            Err(ReceiveError::NotRunning) => Err(NetError::DeviceNotReady),
            Err(ReceiveError::BufferTooSmall) => Err(NetError::BufferTooSmall),
        }
    }

    fn mac_address(&self) -> [u8; 6] {
        Rtl8168::mac_address(self).map_or([0; 6], |mac| mac.octets())
    }

    fn link_status(&self) -> Option<LinkSpeed> {
        match self.link() {
            Link::Up { speed, .. } => Some(speed),
            Link::Down => None,
        }
    }
}

const _: () = assert!(MAX_FRAME == crate::MAX_DEVICE_FRAME);
