# TCP and the HTTP Server

`net/src/tcp/` is a small TCP for a server with few connections on a local
network. `net/src/http1/` is an HTTP/1.1 server on top of it that answers
`GET /health`. Both are `no_std`. They run in host tests, including 1,000 health
requests over a link that loses 5 % of all frames. They have not run on a board,
and the container build does not use them: it serves HTTP through the host's
sockets.

**There is no congestion control beyond a fixed window.** A connection sends as
much as its send buffer and the peer's window allow (16 KiB by default), however
busy the network is. Only after a timeout does it send one segment at a time,
until something is acknowledged. Do not use this TCP across the Internet or on a
shared slow link.

## What is in

| Part | What it does |
|---|---|
| Opening | Accepts connections on one port. Initial sequence numbers cannot be guessed (RFC 6528) |
| Receiving | Delivers every byte once and in order. Keeps up to four separate pieces that arrive early |
| Sending | Keeps bytes until they are acknowledged. Sends again after 500 ms, then at doubling pauses up to 4 s |
| Flow control | Respects the peer's window and probes a closed one. Its own window never shrinks |
| Segment size | Reads and sends the maximum-segment-size option |
| Closing | Orderly from either side, or at once with a reset |
| Forged segments | Checks resets, SYNs and acknowledgements as RFC 5961 asks. At most 20 answers per second and connection to segments that do not fit |
| Limits | A fixed number of connections (8 in the HTTP server) with fixed buffers. No segment makes the memory grow |
| IP versions | IPv4 and IPv6 |

Nothing in it waits or reads a clock. The caller passes received segments and
the time in, and asks for segments to send.

## What is left out, and why

The user is a health or chat endpoint on a bench link: requests of a few
kilobytes, round trips of a few milliseconds, little loss. Each item below is a
place for mistakes that this use does not pay for.

| Left out | Why | What it costs |
|---|---|---|
| Congestion control (slow start, CUBIC, ECN) | One link with nothing to share. The small fixed window is the limit | It does not give way to other traffic |
| Selective acknowledgement (SACK) and fast retransmit | Loss is rare | A lost segment waits for the timer, 500 ms or more |
| Round-trip measurement | 500 ms is generous on a local network | Needless repeats on a slower path |
| Window scaling | The buffers are smaller than 64 KiB | At most one window per round trip, so slow over long distances |
| Timestamps, urgent data, simultaneous open | No user | None known |
| Keepalive | A connection that is idle for 60 s is ended instead | An application that needs longer must say that it is active |
| SYN cookies | Unfinished openings are given up after 5 s | A flood of requests can fill all slots while it lasts. Open connections go on |
| Connections opened by the board | The board is a server | `connect` exists for tests |

Before TCP comes address resolution, and a flood can hit that too. The board
answers at most 100 ARP requests and 100 IPv6 neighbour solicitations per
second, and 10 of each from one station. One station alone cannot hide the board
from others. One that invents a new sender address for every frame can: while it
does so, a machine that does not know the board yet may wait many seconds.

Most time limits are shorter than the RFCs ask for, because a few slots have to
serve everyone. `TcpConfig` names each limit, the RFC's value and the reason. If
nobody polled the network for a while, the limits wait until the frames that
arrived meanwhile have been read, for at most eight polls.

## Difference from the `networking` specification

The requirement "TCP Transport" in `openspec/specs/networking/spec.md` asks for
CUBIC congestion control, ECN, SACK, fast retransmit, keepalive probes and SYN
cookies. **None of these is implemented.** The requirement stays as a goal; what
this TCP promises is in the capability `bare-metal-network-interface` of the
OpenSpec change `orin-ethernet-rtl8168-v1`.

## The HTTP server

One request per connection, then the connection is closed. Only `GET /health`
is served, with the same body as in the container build. Everything else gets
the matching error status.

| Limit | Default |
|---|---|
| Request line | 1,024 bytes |
| Headers | 32 lines, 4,096 bytes together |
| Body | 16 KiB |
| Time to send the request | 10 s |

There is no TLS and no login. Use it only on a bench network.

Left out: keep-alive, chunked request bodies (answered with 411), `Expect`
(answered with 417) and HTTP/2.

## How it is tested

Next to the unit tests, two fuzz targets run in CI:

- `fuzz_net_tcp_segments` plays several peers that send segments in any order,
  overlap and state, against a listener and against a single connection. It
  checks every byte in both directions, and that silence frees every slot.
- `fuzz_net_http1_request` compares the request parser with a second, simpler
  reading of the same text.

`net/tests/health_over_a_bad_cable.rs` holds the 1,000 requests over the bad
link.
