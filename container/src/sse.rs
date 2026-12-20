// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Server-sent events over HTTP/1.1 chunked transfer encoding.
//!
//! [`ChunkedWriter`] frames whatever is written to it as HTTP chunks and
//! [`SseWriter`] formats events on top of any writer. Each event is sent
//! and flushed on its own, so a client sees generated text as it is
//! produced. The event payloads for the two chat formats are built in
//! [`crate::chat_api`].

use std::io::{self, Write};

/// Frames each write as one HTTP/1.1 chunk.
///
/// The response head must already announce `Transfer-Encoding: chunked`.
/// Call [`ChunkedWriter::finish`] to send the terminating chunk.
pub struct ChunkedWriter<'a> {
    inner: &'a mut dyn Write,
}

impl<'a> ChunkedWriter<'a> {
    /// Frames writes to `inner`.
    pub fn new(inner: &'a mut dyn Write) -> Self {
        Self { inner }
    }

    /// Sends the zero-length chunk that ends the body.
    pub fn finish(self) -> io::Result<()> {
        self.inner.write_all(b"0\r\n\r\n")?;
        self.inner.flush()
    }
}

impl Write for ChunkedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A zero-length chunk would end the body, so skip empty writes.
        if !buf.is_empty() {
            write!(self.inner, "{:x}\r\n", buf.len())?;
            self.inner.write_all(buf)?;
            self.inner.write_all(b"\r\n")?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// One server-sent event: an optional event name and its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// Value of the `event:` field; `None` leaves the field out.
    pub name: Option<&'static str>,
    /// Value of the `data:` field.
    pub data: String,
}

impl SseEvent {
    /// An event with only a `data:` field.
    pub fn data(data: impl Into<String>) -> Self {
        Self {
            name: None,
            data: data.into(),
        }
    }

    /// An event with `event:` and `data:` fields.
    pub fn named(name: &'static str, data: impl Into<String>) -> Self {
        Self {
            name: Some(name),
            data: data.into(),
        }
    }

    /// The event as it appears on the wire, blank line included.
    ///
    /// Data that spans several lines becomes one `data:` field per line,
    /// which a client joins back together with newlines.
    pub fn to_wire(&self) -> String {
        let mut out = String::with_capacity(self.data.len() + 32);
        if let Some(name) = self.name {
            out.push_str("event: ");
            out.push_str(name);
            out.push('\n');
        }
        for line in self.data.split('\n') {
            out.push_str("data: ");
            out.push_str(line.strip_suffix('\r').unwrap_or(line));
            out.push('\n');
        }
        out.push('\n');
        out
    }
}

/// Writes server-sent events, one write and one flush per event.
pub struct SseWriter<'a> {
    out: &'a mut dyn Write,
}

impl<'a> SseWriter<'a> {
    /// Writes events to `out`.
    pub fn new(out: &'a mut dyn Write) -> Self {
        Self { out }
    }

    /// Sends one event and flushes it to the client.
    pub fn send(&mut self, event: &SseEvent) -> io::Result<()> {
        self.out.write_all(event.to_wire().as_bytes())?;
        self.out.flush()
    }

    /// Sends several events in order.
    pub fn send_all(&mut self, events: &[SseEvent]) -> io::Result<()> {
        events.iter().try_for_each(|e| self.send(e))
    }
}

/// Decodes a chunked body back into its payload (test helper).
#[cfg(test)]
pub fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("missing chunk size line")?;
        let size_text = core::str::from_utf8(&body[..line_end]).map_err(|e| e.to_string())?;
        let size = usize::from_str_radix(size_text, 16).map_err(|e| e.to_string())?;
        body = &body[line_end + 2..];
        if size == 0 {
            return if body == b"\r\n" {
                Ok(out)
            } else {
                Err("bytes after the last chunk".to_string())
            };
        }
        if body.len() < size + 2 || &body[size..size + 2] != b"\r\n" {
            return Err("chunk is not followed by CRLF".to_string());
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_only_event() {
        assert_eq!(
            SseEvent::data(r#"{"a":1}"#).to_wire(),
            "data: {\"a\":1}\n\n"
        );
        assert_eq!(SseEvent::data("[DONE]").to_wire(), "data: [DONE]\n\n");
    }

    #[test]
    fn named_event() {
        assert_eq!(
            SseEvent::named("message_stop", r#"{"type":"message_stop"}"#).to_wire(),
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        );
    }

    #[test]
    fn multi_line_data_is_split_into_fields() {
        assert_eq!(
            SseEvent::data("one\ntwo\r\nthree").to_wire(),
            "data: one\ndata: two\ndata: three\n\n"
        );
        assert_eq!(SseEvent::data("").to_wire(), "data: \n\n");
    }

    #[test]
    fn chunked_writer_frames_each_write() {
        let mut wire = Vec::new();
        let mut chunked = ChunkedWriter::new(&mut wire);
        chunked.write_all(b"hello").unwrap();
        chunked.write_all(b"").unwrap();
        chunked.write_all(&[b'x'; 26]).unwrap();
        chunked.flush().unwrap();
        chunked.finish().unwrap();

        let mut expected = b"5\r\nhello\r\n1a\r\n".to_vec();
        expected.extend_from_slice(&[b'x'; 26]);
        expected.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(wire, expected);
        let mut payload = b"hello".to_vec();
        payload.extend_from_slice(&[b'x'; 26]);
        assert_eq!(decode_chunked(&wire).unwrap(), payload);
    }

    #[test]
    fn sse_over_chunks_sends_one_chunk_per_event() {
        let mut wire = Vec::new();
        let mut chunked = ChunkedWriter::new(&mut wire);
        let mut sse = SseWriter::new(&mut chunked);
        sse.send_all(&[SseEvent::data("a"), SseEvent::named("stop", "b")])
            .unwrap();
        chunked.finish().unwrap();

        assert_eq!(
            String::from_utf8(wire.clone()).unwrap(),
            "9\r\ndata: a\n\n\r\n15\r\nevent: stop\ndata: b\n\n\r\n0\r\n\r\n"
        );
        assert_eq!(
            decode_chunked(&wire).unwrap(),
            b"data: a\n\nevent: stop\ndata: b\n\n"
        );
    }

    #[test]
    fn decode_chunked_rejects_malformed_bodies() {
        assert!(decode_chunked(b"5\r\nhello").is_err());
        assert!(decode_chunked(b"zz\r\n").is_err());
        assert!(decode_chunked(b"0\r\n\r\nextra").is_err());
        assert!(decode_chunked(b"").is_err());
    }

    /// A writer that fails after a set number of bytes.
    struct Failing(usize);

    impl Write for Failing {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 < buf.len() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
            }
            self.0 -= buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_errors_surface() {
        let mut gone = Failing(12);
        let mut sse = SseWriter::new(&mut gone);
        sse.send(&SseEvent::data("a")).unwrap();
        assert!(sse.send(&SseEvent::data("b")).is_err());

        let mut gone = Failing(0);
        assert!(ChunkedWriter::new(&mut gone).write_all(b"x").is_err());
        let mut gone = Failing(0);
        assert!(ChunkedWriter::new(&mut gone).finish().is_err());
    }
}
