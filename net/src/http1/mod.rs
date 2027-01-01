// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A small HTTP/1.1 server (RFC 9110 and RFC 9112) on this crate's TCP.
//!
//! - [`RequestParser`]: turns bytes, in pieces of any size, into a request,
//!   with fixed limits on the request line, the headers and the body.
//! - [`HttpServer`]: a TCP port that answers `GET /health`.
//!
//! Every connection carries one request and is closed after the answer, as in
//! the container build. Buffers are allocated when the server is created; no
//! request makes the memory grow.
//!
//! Left out on purpose: keep-alive, chunked request bodies (answered with
//! 411), `Expect` (answered with 417 in HTTP/1.1) and HTTP/2.

mod request;
mod response;
mod server;

pub use request::{Limits, Method, Request, RequestParser, Status};
pub use response::Refusal;
pub use server::{HttpConfig, HttpServer};
