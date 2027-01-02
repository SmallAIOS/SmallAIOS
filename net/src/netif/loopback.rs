// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A device without hardware.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::{LinkSpeed, NetError, NetworkDevice};

/// Most frames kept in each direction; more are lost.
const MAX_FRAMES: usize = 256;

/// A [`NetworkDevice`] whose cable ends in the same program: the caller puts
/// frames in with [`LoopbackDevice::inject`] and takes the interface's frames
/// out with [`LoopbackDevice::take_sent`]. For tests and fuzz targets.
pub struct LoopbackDevice {
    mac: [u8; 6],
    link: Option<LinkSpeed>,
    to_interface: VecDeque<Vec<u8>>,
    sent: VecDeque<Vec<u8>>,
    room: usize,
}

impl LoopbackDevice {
    /// A device with the given MAC address and its link up.
    pub fn new(mac: [u8; 6]) -> Self {
        LoopbackDevice {
            mac,
            link: Some(LinkSpeed::Mbps1000),
            to_interface: VecDeque::new(),
            sent: VecDeque::new(),
            room: MAX_FRAMES,
        }
    }

    /// Plug the cable in or pull it.
    pub fn set_link(&mut self, up: bool) {
        self.link = up.then_some(LinkSpeed::Mbps1000);
    }

    /// Accept this many more frames, then report a full ring.
    pub fn set_room(&mut self, frames: usize) {
        self.room = frames.min(MAX_FRAMES);
    }

    /// Put a frame on the wire towards the interface.
    pub fn inject(&mut self, frame: &[u8]) {
        if self.to_interface.len() < MAX_FRAMES {
            self.to_interface.push_back(frame.to_vec());
        }
    }

    /// Frames injected and not yet received.
    pub fn waiting(&self) -> usize {
        self.to_interface.len()
    }

    /// The oldest frame the interface has sent and nobody has taken.
    pub fn take_sent(&mut self) -> Option<Vec<u8>> {
        let frame = self.sent.pop_front();
        self.room += usize::from(frame.is_some());
        frame
    }
}

impl NetworkDevice for LoopbackDevice {
    fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        if self.link.is_none() {
            return Err(NetError::DeviceNotReady);
        }
        if self.room == 0 {
            return Err(NetError::RingFull);
        }
        self.room -= 1;
        self.sent.push_back(frame.to_vec());
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        let frame = self.to_interface.pop_front().ok_or(NetError::NoData)?;
        let room = buf.get_mut(..frame.len()).ok_or(NetError::BufferTooSmall)?;
        room.copy_from_slice(&frame);
        Ok(frame.len())
    }

    fn mac_address(&self) -> [u8; 6] {
        self.mac
    }

    fn link_status(&self) -> Option<LinkSpeed> {
        self.link
    }
}
