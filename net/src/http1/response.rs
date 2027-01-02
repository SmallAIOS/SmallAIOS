// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Answers: a status, a fixed body, and their bytes.

use core::fmt::{self, Write};

use super::request::Method;

/// Room for the longest answer there is. The tests check that all fit.
pub(super) const MAX_RESPONSE: usize = 256;

/// Reasons for not serving a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 400: the request is not well-formed.
    BadRequest,
    /// 404: no such path.
    NotFound,
    /// 405: the path exists, but only for `GET`.
    MethodNotAllowed,
    /// 408: the request did not arrive in time.
    Timeout,
    /// 411: a body without a length given in advance.
    LengthRequired,
    /// 413: the body is longer than we take.
    BodyTooLarge,
    /// 414: the request line is longer than we take.
    LineTooLong,
    /// 417: the client asks for an interim answer.
    ExpectationFailed,
    /// 431: the headers are longer than we take.
    HeadersTooLarge,
    /// 505: another major version of HTTP.
    VersionNotSupported,
}

impl Refusal {
    /// All of them.
    pub const ALL: [Self; 10] = [
        Self::BadRequest,
        Self::NotFound,
        Self::MethodNotAllowed,
        Self::Timeout,
        Self::LengthRequired,
        Self::BodyTooLarge,
        Self::LineTooLong,
        Self::ExpectationFailed,
        Self::HeadersTooLarge,
        Self::VersionNotSupported,
    ];

    /// Status line text, and the body. The bodies have the container's form.
    fn texts(self) -> (&'static str, &'static str) {
        match self {
            Self::BadRequest => ("400 Bad Request", r#"{"error":"bad request"}"#),
            Self::NotFound => ("404 Not Found", r#"{"error":"not found"}"#),
            Self::MethodNotAllowed => (
                "405 Method Not Allowed",
                r#"{"error":"method not allowed"}"#,
            ),
            Self::Timeout => ("408 Request Timeout", r#"{"error":"request timeout"}"#),
            Self::LengthRequired => ("411 Length Required", r#"{"error":"length required"}"#),
            Self::BodyTooLarge => ("413 Content Too Large", r#"{"error":"body too large"}"#),
            Self::LineTooLong => ("414 URI Too Long", r#"{"error":"request line too long"}"#),
            Self::ExpectationFailed => (
                "417 Expectation Failed",
                r#"{"error":"expectation not supported"}"#,
            ),
            Self::HeadersTooLarge => (
                "431 Request Header Fields Too Large",
                r#"{"error":"headers too large"}"#,
            ),
            Self::VersionNotSupported => (
                "505 HTTP Version Not Supported",
                r#"{"error":"HTTP version not supported"}"#,
            ),
        }
    }
}

/// What the server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    /// 200 with the same body as the container's health endpoint.
    Healthy,
    Refused(Refusal),
}

/// The bytes of an answer.
pub(super) struct ResponseBuffer {
    bytes: [u8; MAX_RESPONSE],
    len: usize,
}

impl ResponseBuffer {
    pub(super) const fn new() -> Self {
        Self {
            bytes: [0; MAX_RESPONSE],
            len: 0,
        }
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Replace the content by `answer`, as the answer to `method`.
    pub(super) fn set(&mut self, answer: Answer, method: Method) {
        self.len = 0;
        // Cannot fail: the longest answer fits, which a test checks.
        let _ = self.format(answer, method);
    }

    fn format(&mut self, answer: Answer, method: Method) -> fmt::Result {
        let (status, body) = match answer {
            Answer::Healthy => ("200 OK", r#"{"status":"healthy"}"#),
            Answer::Refused(refusal) => refusal.texts(),
        };
        // RFC 9110 section 15.5.6: a 405 names what is allowed.
        let allow = match answer {
            Answer::Refused(Refusal::MethodNotAllowed) => "Allow: GET\r\n",
            _ => "",
        };
        write!(
            self,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n{allow}Connection: close\r\n\r\n",
            body.len()
        )?;
        if method == Method::Head {
            return Ok(()); // The length is stated, the body left out.
        }
        self.write_str(body)
    }
}

impl Write for ResponseBuffer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len + text.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?;
        room.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_health_answer() {
        let mut buffer = ResponseBuffer::new();
        buffer.set(Answer::Healthy, Method::Get);
        assert_eq!(
            core::str::from_utf8(buffer.as_bytes()).unwrap(),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: 20\r\nConnection: close\r\n\r\n{\"status\":\"healthy\"}"
        );
    }

    #[test]
    fn every_answer_fits() {
        let mut buffer = ResponseBuffer::new();
        for refusal in Refusal::ALL {
            buffer.len = 0;
            let answer = Answer::Refused(refusal);
            assert_eq!(buffer.format(answer, Method::Get), Ok(()));
            let text = core::str::from_utf8(buffer.as_bytes()).unwrap();
            assert!(text.ends_with("\"}"), "{text}");
            assert_eq!(
                text.contains("Allow: GET"),
                refusal == Refusal::MethodNotAllowed
            );
        }
    }
}
