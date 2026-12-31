# Tasks

Tasks marked **[board]** need the Orin NX with someone present from power-on to power-off; the visit number is from `design.md` D14. Every board run ends at once on a missing heartbeat, a temperature warning or a `FATAL` line. Nothing in any task writes to storage on the board. Raw output of a visit stays outside the repository; only facts go into `design.md`.

Groups 3, 4, 6 and 7 need no board and can start at once. Groups 5 and later board tasks wait for the gate in group 2.

## 1. Facts under Linux

- [ ] 1.1 **[board, visit 1]** The owner runs the commands in `design.md` "Linux visit" under the board's own Linux; verify that every command produced output or a recorded reason why not, and that the raw output is stored outside the repository
- [ ] 1.2 Write the results into the tables of `design.md`: chip name and version as both drivers give it, firmware file loaded or not, link capability and state of port and chip, interrupt kind, the six address registers, capability list, status of the SoC's own Ethernet nodes, clock rate, IOMMU group type; verify that every row marked "assumed … settled by the Linux visit" now says "board", and that `git diff` shows no MAC address, IP address, host name, user name or serial number
- [ ] 1.3 If the chip is not version XID `541`, read the sources again for the version found and update D5 and the version table plan; verify the design names the right start-up settings and firmware file for the chip that is on the board
- [ ] 1.4 Read design guide DG-10931 (Ethernet chapter and pin list) and the carrier schematic directly; verify the two rows marked "search result only" are confirmed or corrected, with page numbers

## 2. Probe and gate

- [ ] 2.1 Add the read-only questions "is clock 172 on" and "state of power domain 13" to the BPMP client's permitted list for builds with `pcie-probe` or `orin-net`, with the source of each number beside it; verify with tests that they are permitted, that the same questions for any other clock or domain are refused outside GPU builds, and that every change request for these numbers is refused with nothing written to shared memory
- [ ] 2.2 Write the configuration-space reader over a small "read 32 bits at offset" interface: port and one device only, offsets below 4 KiB, capability walk with a step limit; verify with host tests on a normal space, an absent device (all ones), a looping capability list, a list that runs past 4 KiB, and requests for other functions
- [ ] 2.3 Write the identification check (IDs, class, link active, memory regions inside the window and not overlapping); verify with host tests for each way it can fail, using the window from the device tree
- [ ] 2.4 Add the `pcie-probe` feature and image to `arch/aarch64`, in the manner of `thermal-probe`: the steps of `design.md` D1 in order, a `>>` line before each first access, mapping checks before each block, the MAC shown only as "set" or "all zero"; verify in QEMU that a machine that is not a Tegra234 makes none of these accesses, and that the normal image contains no probe function
- [ ] 2.5 Run the reader in QEMU against the `virt` machine's own host bridge with one PCI device attached; verify it lists that device's IDs, regions and capabilities as QEMU's monitor reports them
- [ ] 2.6 **[board, visit 2]** Boot the probe image; verify the serial log holds every line of D1 or a named reason for a missing one, and that fan, tick and temperature lines are as in a normal boot
- [ ] 2.7 Record the probe's answers in `design.md` and decide the way (A, B or C of D2); verify each "assumed … the probe prints it" row has an answer, and that the decision and its reason are written down
- [ ] 2.8 Only if the port is off after the handover and the owner agreed to try way B: add, behind its own feature, the step that installs a valid, empty ACPI root table entry in memory before leaving UEFI; verify in QEMU that the entry is present at the handover, that the image without the feature is byte-identical to before in that code, and that nothing is written to a firmware variable
- [ ] 2.9 **[board, visit 3]** Only with 2.8: boot the probe with and without the entry; verify whether the port, the link and the chip's memory regions survive the handover, and that fan start, tick, BPMP ping, temperature, boot screen and model files read from the stick behave the same in both boots
- [ ] 2.10 If neither A nor B gives a live port, or the owner wants C now: write the proposal for `tegra234-pcie-root-port-v1` with the facts gathered so far; verify `openspec validate tegra234-pcie-root-port-v1 --strict` passes and that this change's later board tasks name it as their prerequisite
- [ ] 2.11 If the probe shows the SMMU blocking unknown streams: stop the board stages, and add a note to `tegra-smmu-isolation-v1` that stream `0x09` must be attached first; verify the note is there. In every case correct that change's list of PCIe stream IDs (`0x09` for this port, `0x13` for the NVMe port, source named); verify with `openspec validate tegra-smmu-isolation-v1`

## 3. The chip model and the driver (PC only)

- [ ] 3.1 Define the driver's register interface as named operations, with the never-written list of `design.md` D8 impossible to express; verify with a test that walks every write operation and checks offsets and value sets against the list
- [ ] 3.2 Write the chip model for host tests: reset bit, lock register, ring registers, descriptor ownership, transmit poll, PHY access with its ready bit, PHY status, receive filter, counters, and switchable faults (reset never completes, PHY never ready, all-ones reads, bad lengths, ownership never returned, link flapping); verify the model's own tests, and that it panics on any write from the never-written list
- [ ] 3.3 Write identification and the version table (first entry XID `541`, or what visit 1 showed), with the source line beside each number; verify known, unknown and all-ones versions against the model
- [ ] 3.4 Write stop, reset and MAC address read as steps of a start-up state machine driven by poll, each with a time limit; verify against the model: normal start, reset that never completes, unusable addresses, and that no call takes more than one step
- [ ] 3.5 Write ring and buffer layout over DMA memory handed in as (pointer, bus address, length), with build-time checks of entry size, ring alignment and buffer size; verify a test that the layout is 16 bytes per entry and 256-byte aligned, and that a deliberately wrong layout fails to build (kept as a compile-fail test or a documented check)
- [ ] 3.6 Write register programming (unlock, sizes, ring addresses high half first, C+ command, receive filter, transmit configuration, lock); verify against the model that the order is as D5 says, that the lock register only ever takes the two allowed values, and that the receive filter never accepts all frames
- [ ] 3.7 Add the version settings table for the chip version on the board, each row with source line and purpose, power-saving rows left out; verify a test that applies the table to the model and compares the resulting register values with the expected list
- [ ] 3.8 Write PHY access and link handling (ID, advertise 10/100/1000, energy saving off, status byte to link state, re-read once a second); verify against the model: PHY never ready, link up at each speed, link flapping, no cable at start
- [ ] 3.9 Write receive: bounded number of frames per poll, checks of length, error bits and single-buffer frames, copy out, hand back, counters; verify against the model with good frames, each kind of bad descriptor, a full ring, and a ring refilled while being drained
- [ ] 3.10 Write transmit: copy in, descriptor order (address, length and flags, ownership last), barrier, poll register, reclaim, "busy" when full, "link down" when down; verify against the model, including ownership never returned
- [ ] 3.11 Add counters and the status line with the MAC shortened; verify the line's format with a test and that no test output contains a full address
- [ ] 3.12 Implement `NetworkDevice` for the new driver, remove `net/src/rtl8169.rs` and the `rtl8169` feature, point `tegra-net` at the new driver, rewrite `net/tests/integration_tegra_net.rs` against the model, and update the count floor in `ci/test-matrix.toml`; verify `just test-all` and `just clippy` pass and the group's executed-test count has not fallen
- [ ] 3.13 Add a fuzz target that feeds the driver's receive and reclaim paths descriptor contents and frame bytes through the model; verify it runs in the `Fuzz Testing` job and finds nothing in a 10-minute local run
- [ ] 3.14 Document the driver in `docs/` (what it supports, what it never writes, where each fact comes from, how to add a chip version); verify the page is in the docs index and the build has no warnings

## 4. Interface layer: addresses and ping (PC only)

- [ ] 4.1 Write `net::netif`: one device, a clock passed in, a small pool of frame buffers, receive demultiplexing with "is this for us" checks, a bounded transmit queue; verify with host tests over a loop-back device, including link down
- [ ] 4.2 Answer ARP and ICMP echo over IPv4, with reply rate limits; verify with host tests: request for us, request for another address, truncated packets, a flood
- [ ] 4.3 Add IPv6 link-local: derive the address, duplicate check, answer neighbour solicitations, ICMPv6 echo to our address and to the all-nodes group; verify with host tests, including an address already in use
- [ ] 4.4 Drive the existing DHCP client: send its messages as UDP frames, apply and renew the lease, growing pauses when nobody answers; verify with a simulated server that answers, stays silent, refuses, and lets the lease end
- [ ] 4.5 Read the network file from the USB stick before the handover (`key=value`; static address, DHCP, `show-addresses`); verify the parser with tests on good, empty, oversized and malformed files, and that no address appears in the repository
- [ ] 4.6 Add the default-drop filter and its counters; verify with tests that every other kind of frame is dropped without a reply
- [ ] 4.7 Add a fuzz target for the layer's whole input function (frame in, frames out); verify it runs in CI and finds nothing in a 10-minute local run
- [ ] 4.8 Document addresses, the network file and how to find the board from another machine in `docs/jetson-orin-uefi-boot.md`; verify the text states before the run instructions that the board belongs on a bench network only

## 5. The chip on the board

- [ ] 5.1 Add the board side in `arch/aarch64` behind the feature `orin-net`: BPMP questions, mapping checks, identification, the command-register write, real register access, the DMA block from the heap with a canary pattern around it, bus addresses equal to physical addresses; verify in QEMU that on a machine without the port the boot goes on with one line saying why, and that the image without the feature is unchanged
- [ ] 5.2 Call the driver's poll from the idle loop and at operator boundaries beside the cooling loop, and show link state and counters on the heartbeat line and the live panel; verify in QEMU that the boot-log checker accepts the new line and that tick counts are unchanged
- [ ] 5.3 **[board, visit 4]** Boot with the driver and the cable in; verify the log shows the chip version, MAC "set", link up with its speed, and counters rising when another machine sends broadcast traffic
- [ ] 5.4 **[board, visit 4]** Pattern test: a build that sends 10,000 frames of known content to another machine and receives 10,000 back; verify none arrives changed in either direction (this is the check of the "no cache flushing" assumption) and that the canary around the DMA block is intact
- [ ] 5.5 **[board, visit 4]** Record the speed negotiated without a patch and the error counters over the pattern test; pull the cable for ten seconds and put it back; verify the link goes down and up without a restart, and write the speed into `design.md` D7. If it is below 1000 Mb/s, put the question to the owner
- [ ] 5.6 Compare what the chip did with what the model assumed and correct the model, the facts table and the version settings; verify every difference found has a test

## 6. TCP with data and the HTTP server (PC only)

- [ ] 6.1 Extend the TCP connection with in-order delivery to the application, a receive buffer, and acknowledgements that match what was delivered; verify with host tests using reordered, duplicated and overlapping segments
- [ ] 6.2 Add the send buffer, the maximum-segment-size option, the peer's window, and retransmission with a timer; verify with host tests under loss in each direction, a closed window, and a peer that never acknowledges
- [ ] 6.3 Add a listener with a fixed number of connection slots, time limits for half-open and idle connections, and orderly and abrupt close; verify with tests: a flood of opens, a silent peer, reset in every state
- [ ] 6.4 Add a fuzz target for segment sequences against one connection and against the listener; verify it runs in CI and finds nothing in a 10-minute local run
- [ ] 6.5 Write the `no_std` HTTP/1.1 server with fixed limits on request line, headers and body, and `GET /health` with the container's body format; verify with tests for a good request, each limit, other methods and paths, and a request arriving one byte per segment
- [ ] 6.6 Add a fuzz target for the request parser; verify it runs in CI and finds nothing in a 10-minute local run
- [ ] 6.7 Run interface layer, TCP and HTTP together in a host test with a loss-and-reorder device between two instances; verify 1,000 health requests complete under 5 % loss
- [ ] 6.8 Document the TCP subset (what is in, what is deliberately left out and why) where the `networking` spec's readers will find it; verify the page says plainly that there is no congestion control beyond a fixed window

## 7. End-to-end test in QEMU

- [ ] 7.1 Only if the owner agreed (open question 6): add a test-only front end for QEMU's `rtl8139` in C+ mode that shares the ring and descriptor code; verify it is built only for the QEMU test image and that no board image contains it
- [ ] 7.2 Add a QEMU job that boots the test image with the emulated chip on a user-mode network and, from the runner, pings the guest and fetches `/health`; verify the job passes, and fails when the echo reply or the HTTP answer is deliberately broken
- [ ] 7.3 If 7.1 was declined or cost more than two days, do 7.2 over a `virtio-net` driver instead and correct the table in `design.md` D13; verify the table says what the job no longer proves

## 8. Ping, health and chat on the board

- [ ] 8.1 **[board, visit 5 — M1]** From another machine on the same link, ping the all-nodes group, then the board's link-local address 1,000 times, then its IPv4 address 1,000 times; verify replies, record loss and round-trip times idle, and repeat 100 pings while one core is busy
- [ ] 8.2 **[board, visit 5]** Send the board a short flood of echo requests and of frames it should drop; verify heartbeats have no gap, temperature readings stay on schedule, and the drop counters account for the excess
- [ ] 8.3 Enable the listener and the health endpoint in the `orin-net` image; verify in the QEMU job of group 7 before any board run
- [ ] 8.4 **[board, visit 6 — M2]** Fetch `/health` 1,000 times from another machine, then pull the cable during a transfer and put it back; verify all requests are answered or each failure is explained, and that the board needs no restart
- [ ] 8.5 Move the request and reply formats of the chat endpoint (JSON, chat messages, streaming events) that the board needs out of `container` into `no_std` code that both builds use; verify the container's existing endpoint tests still pass unchanged
- [ ] 8.6 Serve the chat completions endpoint on the board from the Granite session, polling the network at every token, stopping when the client goes away, and answering 503 when the kernel refuses work for heat or has no model; verify with host tests on a fixture model for each case
- [ ] 8.7 **[board, visit 7 — M3]** Post a chat request from another machine and watch the streamed answer; verify the text equals the answer the same prompt gives on serial, and that closing the client mid-answer stops generation
- [ ] 8.8 **[board, visit 7]** Run the comparison's client script against the board; verify `docs/benchmarks/llm-hosts-orin-nx.md` gets client-side times for SmallAIOS in place of "none: no network driver", with a note on the simpler TCP and the missing patch beside them
- [ ] 8.9 **[board]** Soak: 30 minutes of pings, health requests and chat requests beside each other; verify no heartbeat gap, no failed temperature reading, the canary intact, counters consistent, and temperature below the warning limit

## 9. Neighbours and finish

- [ ] 9.1 Add notes to `orin-baremetal-llm-cpu-v1` (the chat endpoint over the network now has a plan), `network-management-v1` (the interface layer it builds on, and what it must not assume about TCP), and `tegra-smmu-isolation-v1` (the DMA block and stream `0x09`); verify each mentions this change and still validates
- [ ] 9.2 Once `smallaios-guest-containment-v1` is on the same branch, add a note there that the network chip is a device that masters the bus and that its DMA block is the only memory to open to it; verify the note is there
- [ ] 9.3 Update `CLAUDE.md` (feature flags `orin-net` and `pcie-probe`, the state of networking on the bare board, the corrected description of `net`) and `docs/architecture.md` (`arch/aarch64` now depends on `net`); verify `just arch-check` passes and the DSM analysis shows no new layering violation
- [ ] 9.4 Run formatting, lints, `just test-all`, and all UEFI and bare-metal QEMU boots; verify all pass and that images built without `orin-net` are unchanged
- [ ] 9.5 Search the whole diff of the change for MAC addresses, IP addresses, host names, user names and home paths; verify none is found
- [ ] 9.6 Run `openspec validate orin-ethernet-rtl8168-v1 --strict`; verify it reports valid
