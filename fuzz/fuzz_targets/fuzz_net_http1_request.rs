#![no_main]
//! The HTTP/1.1 request parser (task 6.6 of the OpenSpec change
//! `orin-ethernet-rtl8168-v1`).
//!
//! The parser reads its input in pieces and decides byte by byte. The target
//! compares it with a second reading of the whole text at once: both must
//! accept the same requests and find the same method, path and body in them.

mod common;

use common::Input;
use libfuzzer_sys::fuzz_target;
use smallaios_net::http1::{Limits, Method, RequestParser, Status};

fuzz_target!(|data: &[u8]| {
    let mut input = Input::new(data);
    // The small limits are within easy reach of the fuzzer.
    let limits = match input.byte() % 2 {
        0 => Limits::default(),
        _ => Limits {
            request_line: 40,
            headers: 60,
            header_count: 3,
            body: 10,
        },
    };
    let mut pieces = u32::from(input.byte()) | 1;
    let text = input.bytes(usize::MAX);
    let expected = read_at_once(text, &limits);

    let mut whole = RequestParser::new(limits);
    whole.feed(text);
    check(&whole, expected.as_ref());

    // The same in pieces, by a parser that has read another request before.
    let mut parser = RequestParser::new(limits);
    parser.feed(text);
    parser.feed(b"\r\n\r\n");
    parser.reset();
    assert!(!parser.has_started());
    let mut rest = text;
    while !rest.is_empty() {
        pieces = pieces.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let length = 1 + (pieces >> 16) as usize % 7;
        let (piece, later) = rest.split_at(length.min(rest.len()));
        let status = parser.feed(piece);
        assert_eq!(status, parser.status());
        if let Status::Refused(_) = status {
            assert!(parser.request().is_none());
            assert_eq!(parser.feed(later), status, "a refusal is final");
            break;
        }
        rest = later;
    }
    assert_eq!(parser.status(), whole.status());
    assert_eq!(parser.request(), whole.request());
});

/// An acceptable request as the second reading found it.
struct Reading<'a> {
    method: Method,
    path: &'a str,
    /// What of the body is there, and whether that is all of it.
    body: &'a [u8],
    complete: bool,
}

fn check(parser: &RequestParser, expected: Option<&Reading>) {
    match (parser.request(), expected) {
        (Some(request), Some(reading)) => {
            assert_eq!(request.method, reading.method);
            assert_eq!(request.path, reading.path);
            assert_eq!(request.body, reading.body);
            assert_eq!(parser.status() == Status::Complete, reading.complete);
        }
        (None, None) => assert!(!matches!(parser.status(), Status::Body | Status::Complete)),
        (Some(request), None) => panic!("accepted by the parser only: {request:?}"),
        (None, Some(_)) => panic!("refused by the parser only: {:?}", parser.status()),
    }
}

/// Read a request with a complete head; `None` if there is none, or not an
/// acceptable one.
fn read_at_once<'a>(text: &'a [u8], limits: &Limits) -> Option<Reading<'a>> {
    let text = text.strip_prefix(b"\r\n").unwrap_or(text);
    let (line, mut rest) = next_line(text)?;
    if line.len() > limits.request_line {
        return None;
    }
    let words: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
    let [method, target, version] = words[..] else {
        return None;
    };
    let old = match version {
        b"HTTP/1.0" => true,
        [b'H', b'T', b'T', b'P', b'/', b'1', b'.', b'1'..=b'9'] => false,
        _ => return None,
    };
    if !is_name(method) {
        return None;
    }
    let path = path_of(std::str::from_utf8(target).ok()?)?;

    let (mut hosts, mut lengths, mut lines, mut bytes) = (Vec::new(), Vec::new(), 0, 0);
    loop {
        let (line, later) = next_line(rest)?;
        rest = later;
        bytes += line.len() + 2;
        if bytes > limits.headers {
            return None;
        }
        if line.is_empty() {
            break;
        }
        lines += 1;
        let colon = line.iter().position(|b| *b == b':')?;
        let (name, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        let fits = |b: &u8| matches!(b, b'\t' | 0x20..=0x7e | 0x80..);
        if !is_name(name) || !value.iter().all(fits) {
            return None;
        }
        match name.to_ascii_lowercase().as_slice() {
            b"host" => hosts.push(value),
            b"content-length" => lengths.push(value),
            b"transfer-encoding" => return None,
            b"expect" if !old => return None,
            _ => {}
        }
    }
    if lines > limits.header_count || hosts.len() > 1 || lengths.len() > 1 {
        return None;
    }
    match hosts.first() {
        None if !old => return None,
        Some(host) if !host.is_empty() && !is_host(std::str::from_utf8(host).ok()?) => return None,
        _ => {}
    }
    let length = match lengths.first() {
        None => 0,
        Some(digits) if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) => return None,
        // More digits than any number of bytes here has, leading zeros aside.
        Some(digits) => {
            let digits = std::str::from_utf8(digits).ok()?.trim_start_matches('0');
            if digits.len() > 9 {
                return None;
            }
            digits.parse().unwrap_or(0)
        }
    };
    if length > limits.body {
        return None;
    }
    Some(Reading {
        method: match method {
            b"GET" => Method::Get,
            b"HEAD" => Method::Head,
            b"POST" => Method::Post,
            _ => Method::Other,
        },
        path,
        body: &rest[..length.min(rest.len())],
        complete: rest.len() >= length,
    })
}

/// Cut off a line that ends in CR LF and has neither anywhere else.
fn next_line(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = text.iter().position(|b| matches!(b, b'\r' | b'\n'))?;
    let rest = text[end..].strip_prefix(b"\r\n")?;
    Some((&text[..end], rest))
}

fn is_name(name: &[u8]) -> bool {
    let separator = |b: &u8| b"\"(),/:;<=>?@[\\]{}".contains(b);
    !name.is_empty() && !name.iter().any(|b| !b.is_ascii_graphic() || separator(b))
}

fn path_of(target: &str) -> Option<&str> {
    if !target.bytes().all(|b| b.is_ascii_graphic()) || target.contains('#') {
        return None;
    }
    let (before_query, _) = target.split_once('?').unwrap_or((target, ""));
    if before_query.starts_with('/') {
        return Some(before_query);
    }
    let scheme = before_query.get(..7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let after = &before_query[7..];
    let (host, path) = after.split_at(after.find('/').unwrap_or(after.len()));
    is_host(host).then_some(if path.is_empty() { "/" } else { path })
}

fn is_host(text: &str) -> bool {
    let in_name = |c: char| c.is_ascii_alphanumeric() || "-._~%!$&'()*+,;=".contains(c);
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let Some((inside, after)) = rest.split_once(']') else {
                return false;
            };
            if !(after.is_empty() || after.starts_with(':')) {
                return false;
            }
            if !inside.chars().all(|c| c == ':' || in_name(c)) {
                return false;
            }
            (inside, after.strip_prefix(':').unwrap_or(""))
        }
        None => {
            let (host, port) = text.split_once(':').unwrap_or((text, ""));
            if !host.chars().all(in_name) {
                return false;
            }
            (host, port)
        }
    };
    !host.is_empty() && port.chars().all(|c| c.is_ascii_digit())
}
