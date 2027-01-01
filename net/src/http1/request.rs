// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reading a request piece by piece, within fixed limits.
//!
//! The parser is strict where leniency has led to trouble elsewhere: lines end
//! in CR LF, no space before a colon, no folded headers, one well-formed
//! `Host`, at most one length.

use alloc::vec::Vec;

use super::response::Refusal;

/// How much of a request is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of the request line without its line end.
    pub request_line: usize,
    /// Bytes of all header lines together, line ends included.
    pub headers: usize,
    /// Number of header lines.
    pub header_count: usize,
    /// Bytes of the body.
    pub body: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            request_line: 1024,
            headers: 4096,
            header_count: 32,
            body: 16 * 1024,
        }
    }
}

/// Request methods the server tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `HEAD`, whose answer has no body.
    Head,
    /// `POST`
    Post,
    /// Any other well-formed method.
    Other,
}

/// A request whose line and headers are complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    /// The method.
    pub method: Method,
    /// The path, beginning with `/`, without the query and not decoded.
    pub path: &'a str,
    /// What of the body has arrived; all of it once the status is
    /// [`Status::Complete`].
    pub body: &'a [u8],
}

/// How far a request has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Line or headers are not complete.
    Head,
    /// Line and headers are complete, the body is not. The server may answer
    /// already if it does not want the body.
    Body,
    /// All there.
    Complete,
    /// Not acceptable. Nothing further is read.
    Refused(Refusal),
}

/// Reads one request.
pub struct RequestParser {
    limits: Limits,
    status: Status,
    // None of the three grows beyond the capacity it was created with.
    request_line: Vec<u8>,
    /// The header line being read.
    line: Vec<u8>,
    body: Vec<u8>,
    method: Method,
    /// Where the path lies in `request_line`. Empty stands for `/`.
    path: (usize, usize),
    /// HTTP/1.1 (or a later 1.x) rather than 1.0.
    is_1_1: bool,
    has_host: bool,
    content_length: Option<usize>,
    transfer_encoding: bool,
    expect: bool,
    header_bytes: usize,
    header_count: usize,
    /// One empty line before the request is allowed (RFC 9112 section 2.2).
    skipped_empty: bool,
}

impl RequestParser {
    /// Create a parser and allocate its buffers.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            status: Status::Head,
            // One more for the CR.
            request_line: Vec::with_capacity(limits.request_line.saturating_add(1)),
            line: Vec::with_capacity(limits.headers),
            body: Vec::with_capacity(limits.body),
            method: Method::Other,
            path: (0, 0),
            is_1_1: false,
            has_host: false,
            content_length: None,
            transfer_encoding: false,
            expect: false,
            header_bytes: 0,
            header_count: 0,
            skipped_empty: false,
        }
    }

    /// Forget everything and get ready for another request. The buffers stay.
    pub fn reset(&mut self) {
        self.request_line.clear();
        self.line.clear();
        self.body.clear();
        *self = Self {
            request_line: core::mem::take(&mut self.request_line),
            line: core::mem::take(&mut self.line),
            body: core::mem::take(&mut self.body),
            limits: self.limits,
            status: Status::Head,
            method: Method::Other,
            path: (0, 0),
            is_1_1: false,
            has_host: false,
            content_length: None,
            transfer_encoding: false,
            expect: false,
            header_bytes: 0,
            header_count: 0,
            skipped_empty: false,
        };
    }

    /// How far the request has come.
    pub fn status(&self) -> Status {
        self.status
    }

    /// Whether any byte of a request has been read.
    pub fn has_started(&self) -> bool {
        self.method_known() || !self.request_line.is_empty()
    }

    fn method_known(&self) -> bool {
        self.path.1 > 0
    }

    /// The method, [`Method::Other`] while it is not known.
    pub(super) fn method(&self) -> Method {
        self.method
    }

    /// The request, once its line and headers are complete and acceptable.
    pub fn request(&self) -> Option<Request<'_>> {
        if !matches!(self.status, Status::Body | Status::Complete) {
            return None;
        }
        let path = self.request_line.get(self.path.0..self.path.1)?;
        let path = core::str::from_utf8(path).ok()?;
        Some(Request {
            method: self.method,
            path: if path.is_empty() { "/" } else { path },
            body: &self.body,
        })
    }

    /// Read more of the request. Bytes after its end are ignored: there is one
    /// request per connection.
    pub fn feed(&mut self, mut data: &[u8]) -> Status {
        while self.status == Status::Head {
            let Some((&byte, rest)) = data.split_first() else {
                return self.status;
            };
            data = rest;
            if let Err(refusal) = self.head_byte(byte) {
                self.status = Status::Refused(refusal);
            }
        }
        if self.status == Status::Body {
            let missing = self.content_length.unwrap_or(0) - self.body.len();
            let taken = data.len().min(missing);
            self.body.extend_from_slice(&data[..taken]);
            if taken == missing {
                self.status = Status::Complete;
            }
        }
        self.status
    }

    fn head_byte(&mut self, byte: u8) -> Result<(), Refusal> {
        let in_request_line = !self.method_known();
        let line = if in_request_line {
            &mut self.request_line
        } else {
            self.header_bytes += 1;
            if self.header_bytes > self.limits.headers {
                return Err(Refusal::HeadersTooLarge);
            }
            &mut self.line
        };
        if byte != b'\n' {
            // A CR is fine only right before the line end.
            if line.last() == Some(&b'\r') {
                return Err(Refusal::BadRequest);
            }
            if in_request_line && byte != b'\r' && line.len() >= self.limits.request_line {
                return Err(Refusal::LineTooLong);
            }
            line.push(byte);
            return Ok(());
        }
        if line.pop() != Some(b'\r') {
            return Err(Refusal::BadRequest);
        }
        if in_request_line {
            self.end_request_line()
        } else {
            self.end_header_line()
        }
    }

    fn end_request_line(&mut self) -> Result<(), Refusal> {
        if self.request_line.is_empty() && !self.skipped_empty {
            self.skipped_empty = true;
            return Ok(());
        }
        let mut parts = self.request_line.split(|&b| b == b' ');
        let (Some(method), Some(target), Some(version), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Refusal::BadRequest);
        };
        if method.is_empty() || !method.iter().all(|&b| is_token(b)) {
            return Err(Refusal::BadRequest);
        }
        let method_len = method.len();
        self.method = match method {
            b"GET" => Method::Get,
            b"HEAD" => Method::Head,
            b"POST" => Method::Post,
            _ => Method::Other,
        };
        self.is_1_1 = minor_version(version)? >= 1;
        let (start, end) = find_path(target).ok_or(Refusal::BadRequest)?;
        let target_start = method_len + 1;
        self.path = (target_start + start, target_start + end);
        Ok(())
    }

    fn end_header_line(&mut self) -> Result<(), Refusal> {
        if self.line.is_empty() {
            return self.end_head();
        }
        self.header_count += 1;
        if self.header_count > self.limits.header_count {
            return Err(Refusal::HeadersTooLarge);
        }
        let colon = self.line.iter().position(|&b| b == b':');
        let (name, rest) = self.line.split_at(colon.ok_or(Refusal::BadRequest)?);
        let value = rest[1..].trim_ascii();
        // Folded lines begin with a space and fail here too.
        if name.is_empty() || !name.iter().all(|&b| is_token(b)) || !value.iter().all(is_text) {
            return Err(Refusal::BadRequest);
        }
        if name.eq_ignore_ascii_case(b"host") {
            // Empty is what a client without a host name has to send.
            let well_formed = value.is_empty() || is_authority(value);
            if core::mem::replace(&mut self.has_host, true) || !well_formed {
                return Err(Refusal::BadRequest);
            }
        } else if name.eq_ignore_ascii_case(b"content-length") {
            let length = parse_length(value)?;
            if self.content_length.replace(length).is_some() {
                return Err(Refusal::BadRequest);
            }
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            self.transfer_encoding = true;
        } else if name.eq_ignore_ascii_case(b"expect") {
            self.expect = true;
        }
        self.line.clear();
        Ok(())
    }

    fn end_head(&mut self) -> Result<(), Refusal> {
        if self.is_1_1 && !self.has_host {
            return Err(Refusal::BadRequest);
        }
        if self.transfer_encoding {
            // Both at once is how requests are smuggled past a proxy.
            return Err(match self.content_length {
                Some(_) => Refusal::BadRequest,
                None => Refusal::LengthRequired,
            });
        }
        let length = self.content_length.unwrap_or(0);
        if length > self.limits.body {
            return Err(Refusal::BodyTooLarge);
        }
        // RFC 9110 section 10.1.1: to be ignored in HTTP/1.0.
        if self.expect && self.is_1_1 {
            return Err(Refusal::ExpectationFailed);
        }
        self.status = Status::Body;
        Ok(())
    }
}

/// A character of a method or header name (RFC 9110 section 5.6.2).
fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

/// A character of a header value: no control characters except tab.
fn is_text(byte: &u8) -> bool {
    *byte == b'\t' || (*byte >= b' ' && *byte != 0x7F)
}

/// The digit after `HTTP/1.`.
fn minor_version(version: &[u8]) -> Result<u8, Refusal> {
    match version {
        [b'H', b'T', b'T', b'P', b'/', major @ b'0'..=b'9', b'.', minor @ b'0'..=b'9'] => {
            if *major == b'1' {
                Ok(minor - b'0')
            } else {
                Err(Refusal::VersionNotSupported)
            }
        }
        _ => Err(Refusal::BadRequest),
    }
}

/// Whether `value` is a host with an optional port, judged by its characters
/// (RFC 3986 section 3.2). The host may not be empty. User names are refused
/// as RFC 9110 section 4.2.4 advises. The value itself is not used.
fn is_authority(value: &[u8]) -> bool {
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || b"-._~%!$&'()*+,;=".contains(b);
    let (host_fits, port) = if let Some(rest) = value.strip_prefix(b"[") {
        // An IPv6 address. `%` lets a zone pass, which some clients leave in.
        let Some(end) = rest.iter().position(|&b| b == b']') else {
            return false;
        };
        let host = &rest[..end];
        let fits = !host.is_empty() && host.iter().all(|b| *b == b':' || is_name(b));
        (fits, &rest[end + 1..])
    } else {
        let end = value.iter().position(|&b| b == b':');
        let (host, port) = value.split_at(end.unwrap_or(value.len()));
        (!host.is_empty() && host.iter().all(is_name), port)
    };
    let port_fits = match port {
        [] => true,
        [b':', digits @ ..] => digits.iter().all(u8::is_ascii_digit),
        _ => false,
    };
    host_fits && port_fits
}

/// Where the path lies in a request target. Takes `/path?query` and, as RFC
/// 9112 section 3.2.2 demands, `http://host/path?query`, where the path may
/// be empty.
fn find_path(target: &[u8]) -> Option<(usize, usize)> {
    const SCHEME: &[u8] = b"http://";
    // A fragment (`#`) is never part of a request.
    if !target.iter().all(|b| b.is_ascii_graphic() && *b != b'#') {
        return None;
    }
    let absolute = target
        .get(..SCHEME.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(SCHEME));
    let start = if absolute {
        let rest = &target[SCHEME.len()..];
        let end = rest.iter().position(|b| b"/?".contains(b));
        let end = end.unwrap_or(rest.len());
        if !is_authority(&rest[..end]) {
            return None;
        }
        SCHEME.len() + end
    } else if target.first() == Some(&b'/') {
        0
    } else {
        return None;
    };
    let path = target[start..].iter().take_while(|&&b| b != b'?').count();
    Some((start, start + path))
}

/// A decimal length. One too large for the type is too large for any limit.
fn parse_length(value: &[u8]) -> Result<usize, Refusal> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(Refusal::BadRequest);
    }
    Ok(value.iter().fold(0usize, |length, digit| {
        length
            .saturating_mul(10)
            .saturating_add(usize::from(digit - b'0'))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tcp::testutil::Lottery;
    use alloc::format;
    use alloc::string::String;

    fn parse(text: &[u8]) -> RequestParser {
        let mut parser = RequestParser::new(Limits::default());
        parser.feed(text);
        parser
    }

    fn refusal(text: &str) -> Option<Refusal> {
        match parse(text.as_bytes()).status() {
            Status::Refused(refusal) => Some(refusal),
            _ => None,
        }
    }

    const GOOD: &str = "GET /health HTTP/1.1\r\nHost: board\r\n\r\n";

    #[test]
    fn a_plain_request() {
        let parser = parse(GOOD.as_bytes());
        assert_eq!(parser.status(), Status::Complete);
        let request = parser.request().unwrap();
        assert_eq!((request.method, request.path), (Method::Get, "/health"));
        assert!(request.body.is_empty());
    }

    #[test]
    fn targets() {
        for (target, path) in [
            ("/", "/"),
            ("/a?b=/c", "/a"),
            ("http://board:80/a/b?c", "/a/b"),
            ("HTTP://board/", "/"),
            ("http://board", "/"),
            ("http://board?/health", "/"),
            ("http://[2001:db8::1]:80/a", "/a"),
        ] {
            let parser = parse(format!("GET {target} HTTP/1.0\r\n\r\n").as_bytes());
            assert_eq!(parser.request().unwrap().path, path);
        }
        for target in [
            "",
            "a",
            "*",
            "http://",
            "http:///health",
            "http://?/health",
            "http://:80/health",
            "http://user@board/health",
            "http://board#/health",
            "/health#part",
            "ftp://x/y",
            "/\x07",
            "/\u{e9}",
        ] {
            assert_eq!(
                refusal(&format!("GET {target} HTTP/1.0\r\n\r\n")),
                Some(Refusal::BadRequest),
                "{target}"
            );
        }
    }

    #[test]
    fn host_values() {
        let with = |host: &str| refusal(&format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
        for good in [
            "",
            "board",
            "board:8080",
            "board:",
            "192.0.2.1:80",
            "[2001:db8::1]",
            "[2001:db8::1]:8080",
            "[fe80::1%25eth0]",
            "a-b.example",
        ] {
            assert_eq!(with(good), None, "{good}");
        }
        for bad in [
            "a b",
            "a/b",
            "a@b",
            "a b/@,",
            ":80",
            "a:b",
            "a:80:80",
            "2001:db8::1",
            "[2001:db8::1",
            "[]",
            "[::1]80",
            "a\\b",
            "\u{e9}",
        ] {
            assert_eq!(with(bad), Some(Refusal::BadRequest), "{bad}");
        }
    }

    #[test]
    fn an_expectation_in_http_1_0_is_ignored() {
        let text = "POST / HTTP/1.0\r\nExpect: 100-continue\r\n\r\n";
        assert_eq!(parse(text.as_bytes()).status(), Status::Complete);
    }

    #[test]
    fn a_body_in_pieces() {
        let mut parser = RequestParser::new(Limits::default());
        let head = b"POST /x HTTP/1.1\r\nhost:b\r\ncontent-length: 5 \r\n\r\nab";
        assert_eq!(parser.feed(head), Status::Body);
        assert_eq!(parser.request().unwrap().method, Method::Post);
        assert_eq!(parser.feed(b"cdeGET /next"), Status::Complete);
        assert_eq!(parser.request().unwrap().body, b"abcde");
        assert_eq!(parser.feed(b"more"), Status::Complete);
        parser.reset();
        assert!(!parser.has_started());
        assert_eq!(parser.feed(GOOD.as_bytes()), Status::Complete);
        assert!(parser.request().unwrap().body.is_empty());
    }

    #[test]
    fn malformed_requests() {
        for text in [
            "GET /\r\n",
            "GET / HTTP/1.1 x\r\n",
            "GET  / HTTP/1.1\r\n",
            " GET / HTTP/1.1\r\n",
            "G@T / HTTP/1.1\r\n",
            "GET / HTTP/1.1\n",
            "GET / HT\rTP/1.1\r\n",
            "GET / http/1.1\r\n",
            "GET / HTTP/1.10\r\n",
            "\r\n\r\n",
            "GET / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: a\r\nHost: a\r\n",
            "GET / HTTP/1.1\r\nHost : a\r\n",
            "GET / HTTP/1.1\r\nHost: a\r\n folded\r\n",
            "GET / HTTP/1.1\r\n: a\r\n",
            "GET / HTTP/1.1\r\nno colon\r\n",
            "GET / HTTP/1.1\r\nA: \x01\r\n",
            "GET / HTTP/1.1\r\nA: b\n",
            "GET / HTTP/1.1\r\nContent-Length: +1\r\n",
            "GET / HTTP/1.1\r\nContent-Length:\r\n",
            "GET / HTTP/1.1\r\nContent-Length: 1, 1\r\n",
            "GET / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n",
            "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            assert_eq!(refusal(text), Some(Refusal::BadRequest), "{text:?}");
        }
    }

    #[test]
    fn well_formed_but_not_served() {
        for (text, expected) in [
            ("GET / HTTP/2.0\r\n", Refusal::VersionNotSupported),
            (
                "POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n",
                Refusal::LengthRequired,
            ),
            (
                "POST / HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\n\r\n",
                Refusal::ExpectationFailed,
            ),
        ] {
            assert_eq!(refusal(text), Some(expected), "{text:?}");
        }
    }

    #[test]
    fn one_empty_line_in_front_is_skipped() {
        let parser = parse(format!("\r\n{GOOD}").as_bytes());
        assert_eq!(parser.status(), Status::Complete);
    }

    /// At each limit a request passes, one beyond it is refused.
    #[test]
    fn each_limit() {
        let limits = Limits::default();
        let line = |len: usize| {
            let path = "a".repeat(len - "GET / HTTP/1.0".len());
            format!("GET /{path} HTTP/1.0\r\n\r\n")
        };
        assert_eq!(refusal(&line(limits.request_line)), None);
        assert_eq!(
            refusal(&line(limits.request_line + 1)),
            Some(Refusal::LineTooLong)
        );

        let headers = |len: usize| {
            // "A: " + value + CR LF, and the empty line.
            let value = "v".repeat(len - 7);
            format!("GET / HTTP/1.0\r\nA: {value}\r\n\r\n")
        };
        assert_eq!(refusal(&headers(limits.headers)), None);
        assert_eq!(
            refusal(&headers(limits.headers + 1)),
            Some(Refusal::HeadersTooLarge)
        );

        let many = |count: usize| format!("GET / HTTP/1.0\r\n{}\r\n", "A: b\r\n".repeat(count));
        assert_eq!(refusal(&many(limits.header_count)), None);
        assert_eq!(
            refusal(&many(limits.header_count + 1)),
            Some(Refusal::HeadersTooLarge)
        );

        let body = |len: &str| format!("POST / HTTP/1.0\r\nContent-Length: {len}\r\n\r\n");
        assert_eq!(refusal(&body(&format!("{}", limits.body))), None);
        for len in [format!("{}", limits.body + 1), String::from("9").repeat(99)] {
            assert_eq!(refusal(&body(&len)), Some(Refusal::BodyTooLarge));
        }
    }

    /// Endless input of any kind is cut off and never makes a buffer grow.
    #[test]
    fn memory_stays_fixed() {
        let limits = Limits {
            request_line: 50,
            headers: 100,
            header_count: 9,
            body: 30,
        };
        let sizes = |p: &RequestParser| {
            (
                p.request_line.capacity(),
                p.line.capacity(),
                p.body.capacity(),
            )
        };
        let starts = [
            "",
            "GET / HTTP/1.0\r\n",
            "GET / HTTP/1.0\r\nA:",
            "POST / HTTP/1.0\r\nContent-Length: 30\r\n\r\n",
        ];
        for start in starts {
            for filler in [&b"x"[..], b"\r\n", b"a:b\r\n", b"\0"] {
                let mut parser = RequestParser::new(limits);
                let before = sizes(&parser);
                parser.feed(start.as_bytes());
                for _ in 0..1000 {
                    parser.feed(filler);
                }
                assert_ne!(parser.status(), Status::Head);
                assert_eq!(sizes(&parser), before, "{start:?} {filler:?}");
                parser.reset();
                assert_eq!(sizes(&parser), before);
            }
        }
    }

    /// Damaged requests: the outcome does not depend on how they are cut into
    /// pieces, and nothing panics.
    #[test]
    fn pieces_do_not_matter() {
        let text = b"POST /x?y HTTP/1.1\r\nHost: a\r\nContent-Length: 9\r\nB:\tc\r\n\r\n123456789";
        let mut lottery = Lottery::new(5);
        for _ in 0..20_000 {
            let mut damaged = text.to_vec();
            for _ in 0..lottery.below(4) {
                let at = lottery.below(damaged.len());
                match lottery.below(3) {
                    0 => damaged[at] = lottery.below(256) as u8,
                    1 => drop(damaged.remove(at)),
                    _ => damaged.insert(at, b"\r\n :/9"[lottery.below(6)]),
                }
            }
            let whole = parse(&damaged);
            let mut pieces = RequestParser::new(Limits::default());
            let mut rest = &damaged[..];
            while !rest.is_empty() {
                let (piece, later) = rest.split_at(1 + lottery.below(rest.len()));
                pieces.feed(piece);
                rest = later;
            }
            assert_eq!(pieces.status(), whole.status());
            assert_eq!(pieces.request(), whole.request());
        }
    }
}
