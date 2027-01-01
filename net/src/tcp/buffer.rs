// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The two fixed buffers of a connection. Neither grows after creation.

use alloc::boxed::Box;
use alloc::vec;

/// Separate pieces of data beyond a gap that are remembered at once. Data that
/// would need one more is dropped; the peer sends it again.
const MAX_PIECES: usize = 4;

/// Bytes in a ring: readable ones from `head` on.
struct Ring {
    bytes: Box<[u8]>,
    head: usize,
    len: usize,
}

impl Ring {
    fn new(size: usize) -> Self {
        Self {
            bytes: vec![0u8; size].into_boxed_slice(),
            head: 0,
            len: 0,
        }
    }

    fn free(&self) -> usize {
        self.bytes.len() - self.len
    }

    /// Where byte `offset` after the head lies, and how many bytes follow it
    /// before the ring's end. `offset` is at most the ring's size.
    fn locate(&self, offset: usize) -> (usize, usize) {
        let size = self.bytes.len();
        let mut at = self.head + offset;
        if at >= size {
            at -= size;
        }
        (at, size - at)
    }

    /// Write `data` at `offset` after the head. The caller has checked that it
    /// fits.
    fn write(&mut self, offset: usize, data: &[u8]) {
        let (at, until_end) = self.locate(offset);
        let (first, second) = data.split_at(data.len().min(until_end));
        self.bytes[at..at + first.len()].copy_from_slice(first);
        self.bytes[..second.len()].copy_from_slice(second);
    }

    /// Copy the bytes at `offset` after the head. The caller has checked that
    /// they exist.
    fn read(&self, offset: usize, out: &mut [u8]) {
        let (at, until_end) = self.locate(offset);
        let split = out.len().min(until_end);
        let (first, second) = out.split_at_mut(split);
        first.copy_from_slice(&self.bytes[at..at + first.len()]);
        second.copy_from_slice(&self.bytes[..second.len()]);
    }

    /// Forget up to `count` bytes at the head.
    fn drop_front(&mut self, count: usize) {
        let count = count.min(self.len);
        self.head = self.locate(count).0;
        self.len -= count;
    }
}

/// Bytes the application handed over and the peer has not acknowledged.
pub(super) struct SendBuffer {
    ring: Ring,
}

impl SendBuffer {
    pub(super) fn new(size: usize) -> Self {
        Self {
            ring: Ring::new(size),
        }
    }

    pub(super) fn clear(&mut self) {
        self.ring.len = 0;
    }

    pub(super) fn len(&self) -> usize {
        self.ring.len
    }

    pub(super) fn free(&self) -> usize {
        self.ring.free()
    }

    /// Take as much of `data` as fits; returns how much that was.
    pub(super) fn push(&mut self, data: &[u8]) -> usize {
        let count = data.len().min(self.ring.free());
        self.ring.write(self.ring.len, &data[..count]);
        self.ring.len += count;
        count
    }

    /// Copy `out.len()` bytes starting `offset` after the oldest one.
    pub(super) fn copy_out(&self, offset: usize, out: &mut [u8]) {
        debug_assert!(offset + out.len() <= self.ring.len);
        self.ring.read(offset, out);
    }

    /// The peer has acknowledged the oldest `count` bytes.
    pub(super) fn acknowledge(&mut self, count: usize) {
        self.ring.drop_front(count);
    }
}

/// A piece of data beyond a gap, as distances from the end of the data that is
/// in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    start: usize,
    end: usize,
}

/// Received bytes: those in order, which the application may read, and behind
/// them pieces that arrived too early.
pub(super) struct ReceiveBuffer {
    ring: Ring,
    /// The first `count` entries are valid, sorted, and do not touch.
    pieces: [Piece; MAX_PIECES],
    count: usize,
}

impl ReceiveBuffer {
    pub(super) fn new(size: usize) -> Self {
        Self {
            ring: Ring::new(size),
            pieces: [Piece { start: 0, end: 0 }; MAX_PIECES],
            count: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        self.ring.len = 0;
        self.count = 0;
    }

    /// Bytes ready to read.
    pub(super) fn len(&self) -> usize {
        self.ring.len
    }

    /// Room behind the data that is in order. Pieces already stored there do
    /// not reduce it: the room was promised to the peer.
    pub(super) fn free(&self) -> usize {
        self.ring.free()
    }

    /// End of the farthest piece stored, 0 if none.
    pub(super) fn farthest(&self) -> usize {
        self.pieces[..self.count].last().map_or(0, |p| p.end)
    }

    /// Store `data`, which begins `offset` bytes after the data in order.
    /// What lies beyond the free room is cut off. Returns how many bytes
    /// became readable.
    pub(super) fn insert(&mut self, offset: usize, data: &[u8]) -> usize {
        let room = self.ring.free().saturating_sub(offset);
        let data = &data[..data.len().min(room)];
        if data.is_empty() || !self.remember(offset, offset + data.len()) {
            return 0;
        }
        self.ring.write(self.ring.len + offset, data);
        self.join()
    }

    /// Record `start..end` as present, joining it with every piece it touches.
    /// False if there is no room in the table.
    fn remember(&mut self, mut start: usize, mut end: usize) -> bool {
        let pieces = &self.pieces[..self.count];
        let before = pieces.iter().take_while(|p| p.end < start).count();
        let touching = pieces[before..]
            .iter()
            .take_while(|p| p.start <= end)
            .count();
        if touching == 0 {
            if self.count == MAX_PIECES {
                if start != 0 {
                    return false;
                }
                // Data that is next in order must always get in. Giving up
                // the farthest piece costs the peer one resend.
                self.count -= 1;
            }
            self.pieces.copy_within(before..self.count, before + 1);
            self.count += 1;
        } else {
            start = start.min(self.pieces[before].start);
            end = end.max(self.pieces[before + touching - 1].end);
            self.pieces
                .copy_within(before + touching..self.count, before + 1);
            self.count -= touching - 1;
        }
        self.pieces[before] = Piece { start, end };
        true
    }

    /// If the first piece closes the gap, make it readable.
    fn join(&mut self) -> usize {
        if self.count == 0 || self.pieces[0].start != 0 {
            return 0;
        }
        let gained = self.pieces[0].end;
        self.ring.len += gained;
        self.pieces.copy_within(1..self.count, 0);
        self.count -= 1;
        for piece in &mut self.pieces[..self.count] {
            piece.start -= gained;
            piece.end -= gained;
        }
        gained
    }

    /// Move readable bytes to `out`; returns how many.
    pub(super) fn read(&mut self, out: &mut [u8]) -> usize {
        let count = out.len().min(self.ring.len);
        self.ring.read(0, &mut out[..count]);
        self.ring.drop_front(count);
        count
    }

    /// Throw readable bytes away.
    pub(super) fn discard(&mut self) {
        self.ring.drop_front(self.ring.len);
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::Lottery;
    use super::*;
    use alloc::vec::Vec;

    fn read_all(buffer: &mut ReceiveBuffer) -> Vec<u8> {
        let mut out = vec![0u8; buffer.len()];
        buffer.read(&mut out);
        out
    }

    #[test]
    fn send_buffer_wraps_and_keeps_order() {
        let mut buffer = SendBuffer::new(5);
        assert_eq!(buffer.push(b"abcdefg"), 5);
        assert_eq!(buffer.push(b"x"), 0);
        buffer.acknowledge(3);
        assert_eq!(buffer.push(b"fgh"), 3);
        let mut out = [0u8; 4];
        buffer.copy_out(1, &mut out);
        assert_eq!(&out, b"efgh");
        buffer.acknowledge(99);
        assert_eq!((buffer.len(), buffer.free()), (0, 5));
    }

    #[test]
    fn a_gap_holds_data_back() {
        let mut buffer = ReceiveBuffer::new(10);
        assert_eq!(buffer.insert(3, b"def"), 0);
        assert_eq!((buffer.len(), buffer.farthest()), (0, 6));
        assert_eq!(buffer.insert(0, b"abc"), 6);
        assert_eq!(read_all(&mut buffer), b"abcdef");
        assert_eq!(buffer.farthest(), 0);
    }

    #[test]
    fn data_beyond_the_room_is_cut() {
        let mut buffer = ReceiveBuffer::new(4);
        assert_eq!(buffer.insert(0, b"abcdef"), 4);
        assert_eq!(buffer.insert(0, b"x"), 0);
        assert_eq!(buffer.insert(usize::MAX, b"x"), 0);
        assert_eq!(read_all(&mut buffer), b"abcd");
    }

    #[test]
    fn a_full_table_still_takes_the_next_bytes() {
        let mut buffer = ReceiveBuffer::new(32);
        for i in 1..=MAX_PIECES {
            assert_eq!(buffer.insert(i * 3, b"z"), 0);
        }
        // One piece too many is dropped.
        assert_eq!(buffer.insert(25, b"z"), 0);
        assert_eq!(buffer.farthest(), MAX_PIECES * 3 + 1);
        // The bytes that are next get in, at the cost of the last piece.
        assert_eq!(buffer.insert(0, b"a"), 1);
        assert_eq!(buffer.count, MAX_PIECES - 1);
        assert_eq!(read_all(&mut buffer), b"a");
    }

    /// Against a plain model: a map of which bytes have arrived.
    #[test]
    fn random_pieces_come_out_in_order() {
        for seed in 0..200 {
            let mut lottery = Lottery::new(seed);
            let source: Vec<u8> = (0..400u32).map(|i| (i * 7 + i / 256) as u8).collect();
            let mut buffer = ReceiveBuffer::new(37);
            let mut received = Vec::new();
            for _ in 0..20_000 {
                if received.len() + buffer.len() == source.len() {
                    break;
                }
                let next = received.len() + buffer.len();
                let start = next + lottery.below(40);
                let end = (start + lottery.below(20)).min(source.len());
                if start < end {
                    buffer.insert(start - next, &source[start..end]);
                }
                let pieces = &buffer.pieces[..buffer.count];
                assert!(pieces.windows(2).all(|w| w[0].end < w[1].start));
                assert!(pieces.iter().all(|p| 0 < p.start && p.start < p.end));
                assert!(buffer.farthest() <= buffer.free());
                if lottery.below(3) == 0 {
                    received.extend(read_all(&mut buffer));
                }
            }
            received.extend(read_all(&mut buffer));
            assert_eq!(received, source, "seed {seed}");
        }
    }
}
