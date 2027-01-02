// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The transmit queue: a fixed set of frame buffers used in a ring.

use alloc::vec::Vec;

use crate::ethernet::{EthernetFrame, MacAddress};

/// Frame buffers, and so the most frames waiting to be sent.
pub const TX_QUEUE_LEN: usize = 32;

/// What a frame is for. The queue keeps room for the more important kinds, so
/// that a flood of one cannot push the others out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Echo replies: at most half of the queue.
    Echo,
    /// TCP segments: all but a few buffers.
    Tcp,
    /// Address resolution, neighbour discovery, DHCP: every buffer.
    Control,
}

impl Kind {
    /// Buffers that must stay free for the other kinds.
    const fn leaves_free(self) -> usize {
        match self {
            Kind::Echo => TX_QUEUE_LEN / 2,
            Kind::Tcp => 4,
            Kind::Control => 0,
        }
    }
}

struct Buffer {
    /// Zero for a frame that was withdrawn.
    len: usize,
    bytes: [u8; EthernetFrame::MAX_FRAME_LEN],
}

pub(super) struct TxQueue {
    buffers: Vec<Buffer>,
    /// Frames ever taken out; its remainder is the index of the first frame.
    popped: u64,
    /// Frames ever put in.
    pushed: u64,
}

impl TxQueue {
    pub(super) fn new() -> Self {
        let mut buffers = Vec::with_capacity(TX_QUEUE_LEN);
        buffers.resize_with(TX_QUEUE_LEN, || Buffer {
            len: 0,
            bytes: [0; EthernetFrame::MAX_FRAME_LEN],
        });
        TxQueue {
            buffers,
            popped: 0,
            pushed: 0,
        }
    }

    fn waiting(&self) -> usize {
        (self.pushed - self.popped) as usize
    }

    /// Whether a frame of this kind would be taken now.
    pub(super) fn has_room(&self, kind: Kind) -> bool {
        self.waiting() + kind.leaves_free() < TX_QUEUE_LEN
    }

    /// Queue a frame and return its payload to fill in: `payload_len` bytes,
    /// all zero. Frames below the Ethernet minimum are padded with zeros.
    /// `None` when the queue has no room or the payload does not fit a frame.
    pub(super) fn push(
        &mut self,
        kind: Kind,
        src: MacAddress,
        dst: MacAddress,
        ether_type: u16,
        payload_len: usize,
    ) -> Option<&mut [u8]> {
        if !self.has_room(kind) || payload_len > EthernetFrame::MAX_PAYLOAD_LEN {
            return None;
        }
        let index = (self.pushed % TX_QUEUE_LEN as u64) as usize;
        let buffer = self.buffers.get_mut(index)?;
        let end = EthernetFrame::HEADER_LEN + payload_len;
        buffer.len = end.max(EthernetFrame::MIN_FRAME_LEN);
        buffer.bytes[..buffer.len].fill(0);
        buffer.bytes[0..6].copy_from_slice(dst.as_bytes());
        buffer.bytes[6..12].copy_from_slice(src.as_bytes());
        buffer.bytes[12..14].copy_from_slice(&ether_type.to_be_bytes());
        self.pushed += 1;
        Some(&mut buffer.bytes[EthernetFrame::HEADER_LEN..end])
    }

    /// The frame to send next. Steps over withdrawn ones.
    pub(super) fn front(&mut self) -> Option<&[u8]> {
        while self.waiting() > 0 && self.first().is_some_and(|b| b.len == 0) {
            self.popped += 1;
        }
        if self.waiting() == 0 {
            return None;
        }
        self.first().map(|b| &b.bytes[..b.len])
    }

    fn first(&self) -> Option<&Buffer> {
        let index = (self.popped % TX_QUEUE_LEN as u64) as usize;
        self.buffers.get(index)
    }

    /// Withdraw the waiting frames of this EtherType whose payload has `bytes`
    /// at `offset`.
    pub(super) fn withdraw(&mut self, ether_type: u16, offset: usize, bytes: &[u8]) {
        let start = EthernetFrame::HEADER_LEN + offset;
        for waiting in self.popped..self.pushed {
            let index = (waiting % TX_QUEUE_LEN as u64) as usize;
            let Some(buffer) = self.buffers.get_mut(index) else {
                continue;
            };
            let same_type = buffer.bytes[12..14] == ether_type.to_be_bytes();
            let field = buffer.bytes.get(start..start + bytes.len());
            if same_type && field == Some(bytes) {
                buffer.len = 0;
            }
        }
    }

    pub(super) fn pop(&mut self) {
        if self.waiting() > 0 {
            self.popped += 1;
        }
    }

    /// A mark for the frame queued last; see [`TxQueue::has_left`].
    pub(super) fn mark(&self) -> u64 {
        self.pushed
    }

    /// Whether the frame marked by [`TxQueue::mark`] has gone to the device.
    pub(super) fn has_left(&self, mark: u64) -> bool {
        self.popped >= mark
    }
}
