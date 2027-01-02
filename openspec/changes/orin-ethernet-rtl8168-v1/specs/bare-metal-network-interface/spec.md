## Purpose

Defines the layer that joins one network device to the kernel's protocol code on a board with no operating system below it: how the interface gets its addresses, which traffic it answers, how TCP carries data to a small HTTP server, and how little time and memory hostile traffic can take from the kernel's other work.

## ADDED Requirements

### Requirement: Works with any device behind the device interface
The interface layer SHALL use a network device only through the kernel's device interface (send a frame, receive a frame, MAC address, link state), so that the same layer runs over a real chip, a test device and a loop-back device.

#### Scenario: Loop-back device on a PC
- **WHEN** the layer runs in a host test over a loop-back device
- **THEN** it answers the same requests as on the board

#### Scenario: Link down
- **WHEN** the device reports its link down
- **THEN** the layer sends nothing, keeps its state, and resumes when the link is back

### Requirement: IPv6 link-local address without configuration
The interface SHALL have an IPv6 link-local address derived from its MAC address as soon as the link is up, SHALL check that no neighbour already uses it, and SHALL answer neighbour solicitations for it.

#### Scenario: First contact with no set-up
- **WHEN** the board is started with no network file and another machine on the same link sends an ICMPv6 echo request to the board's link-local address
- **THEN** the board answers

#### Scenario: Address already in use
- **WHEN** a neighbour answers the duplicate check
- **THEN** the board does not use the address and says so

### Requirement: IPv4 address by DHCP or from a file, never built in
The interface SHALL take its IPv4 address from DHCP, or from a network file supplied at boot when that file gives a static address. No address SHALL be compiled into an image.

#### Scenario: DHCP
- **WHEN** no file is present and a DHCP server answers
- **THEN** the interface uses the offered address, renews it in time, and stops using it when the lease ends without renewal

#### Scenario: No DHCP server
- **WHEN** no server answers
- **THEN** the interface retries with growing pauses, has no IPv4 address meanwhile, and IPv6 keeps working

#### Scenario: Static address from the file
- **WHEN** the file gives an address, prefix length and gateway
- **THEN** the interface uses them and sends no DHCP request

#### Scenario: Malformed file
- **WHEN** the file cannot be understood
- **THEN** the kernel says which line, and falls back to DHCP

### Requirement: Answers address resolution and ping
The interface SHALL answer ARP requests for its IPv4 address, and ICMP and ICMPv6 echo requests addressed to it, with the request's payload returned unchanged.

#### Scenario: Ping over IPv4
- **WHEN** another machine sends an echo request to the board's IPv4 address
- **THEN** it gets an echo reply with the same identifier, sequence number and payload

#### Scenario: Request for another address
- **WHEN** an ARP request or echo request is for an address the board does not hold
- **THEN** the board does not answer

#### Scenario: Echo flood
- **WHEN** echo requests arrive faster than the reply limit
- **THEN** the excess is dropped and counted, and other traffic is still served

#### Scenario: One station floods with address questions
- **WHEN** one station sends ARP requests or neighbour solicitations for the board's address faster than its share
- **THEN** the excess is dropped and counted, and another station's question is still answered over IPv4 and IPv6

### Requirement: Inbound traffic dropped unless allowed
The interface SHALL drop every received frame that is not address resolution, neighbour discovery, an echo request, an expected DHCP reply, or TCP to a port the kernel listens on. It SHALL open no connection of its own.

#### Scenario: Unexpected protocol
- **WHEN** a frame of any other kind arrives
- **THEN** it is dropped and counted, and no reply is sent

#### Scenario: TCP to a closed port
- **WHEN** a connection request arrives for a port nothing listens on
- **THEN** it is refused or dropped without creating any state

### Requirement: TCP delivers data reliably in both directions
For connections it accepts, the kernel SHALL deliver received bytes to the application in order and without duplication, SHALL resend data that is not acknowledged within a timeout, SHALL respect the peer's receive window and segment size, and SHALL close in an orderly way.

#### Scenario: Lost segment
- **WHEN** a segment in either direction is lost
- **THEN** the data still arrives complete and in order

#### Scenario: Reordered and duplicated segments
- **WHEN** segments arrive out of order or twice
- **THEN** the application sees each byte once, in order

#### Scenario: Peer stops reading
- **WHEN** the peer's window stays closed
- **THEN** the kernel stops sending, holds a bounded amount of data, and gives the connection up after its time limit

### Requirement: Connections and memory bounded
The kernel SHALL hold at most a fixed number of TCP connections and a fixed amount of buffer memory for networking, SHALL time out connections that are idle or never complete their opening, and SHALL keep serving existing connections when the limit is reached.

#### Scenario: Flood of connection requests
- **WHEN** more connection requests arrive than there are free slots
- **THEN** the extra requests are refused or dropped, memory use does not grow, and an existing connection completes its request

#### Scenario: Connection goes silent
- **WHEN** a peer opens a connection and then sends nothing
- **THEN** the slot is freed after the idle time limit

#### Scenario: Request waiting behind other frames
- **WHEN** no poll happens for longer than a time limit, and the request that meets it waits in the device behind more frames than one poll takes
- **THEN** the request is answered and the connection is not ended

#### Scenario: Connection request that cannot be answered
- **WHEN** a connection request comes from an address the board has no way to
- **THEN** it is dropped and counted, and takes no slot

### Requirement: Health endpoint over HTTP
The kernel SHALL serve `GET /health` over HTTP/1.1 on its TCP port and answer with status 200 and the same body format as the container build. Requests that are malformed, too long or use another method or path SHALL get the matching error status, and no request SHALL make the server allocate beyond fixed limits.

#### Scenario: Health request
- **WHEN** another machine requests `/health`
- **THEN** it receives status 200 and the health body

#### Scenario: Oversized request
- **WHEN** a request line, the headers or a declared body exceed their limits
- **THEN** the server answers with an error status and closes, without reading the rest

#### Scenario: Unknown path
- **WHEN** a request names a path the board does not serve
- **THEN** the server answers 404

### Requirement: Chat endpoint served by the board's model
With a model loaded, the kernel SHALL serve the chat completions endpoint in the same request and reply format as the container build, including streaming, and SHALL answer with a clear error when no model is loaded or the kernel is refusing work because of heat.

#### Scenario: Streamed answer
- **WHEN** another machine posts a chat request asking for a stream
- **THEN** it receives the answer piece by piece as it is generated, and an end marker

#### Scenario: Client goes away
- **WHEN** the client closes the connection during an answer
- **THEN** generation stops at the next token and the connection's memory is freed

#### Scenario: Too hot
- **WHEN** the kernel is refusing new work because of heat
- **THEN** the request is answered with status 503 and the reason

### Requirement: Networking never starves the tick or the cooling loop
All network work SHALL be done in poll calls with a fixed upper bound of work each, from the same places the cooling loop runs. No amount or kind of traffic SHALL stop the tick, delay a temperature reading past its schedule, or prevent a power-off for heat.

#### Scenario: Traffic flood during inference
- **WHEN** another machine floods the board while a model is answering
- **THEN** heartbeats continue without a gap, temperature readings stay on schedule, and the answer completes or is stopped for heat as it would without the flood

#### Scenario: Heat limit under load
- **WHEN** the stop limit for heat is reached while connections are open
- **THEN** the kernel stops work and powers off as specified for heat, without waiting for the network

### Requirement: Hostile frames cause no fault
No sequence of received frames SHALL cause a panic, an access outside a buffer, unbounded memory use or an unbounded loop.

#### Scenario: Truncated and inconsistent headers
- **WHEN** frames arrive whose length fields disagree with their real length, at any layer
- **THEN** they are dropped and counted

#### Scenario: Fuzzed input
- **WHEN** the fuzz targets for frames, TCP segment sequences and HTTP requests run for their CI budget
- **THEN** no crash, hang or out-of-bounds access is found

### Requirement: Addresses kept out of logs and files
The kernel SHALL print MAC and IP addresses in shortened form by default, and nothing in the repository or in a built image SHALL contain an address of a real network.

#### Scenario: Boot log
- **WHEN** the interface comes up
- **THEN** the log shows that it has an address of each kind, with the host part hidden

#### Scenario: Owner asks for the address
- **WHEN** the network file asks for full addresses to be shown
- **THEN** they are printed on the serial console and the screen for that boot
