# Tasks

Groups 1 to 3 need neither the Ethernet branch nor a board. Build and test with limited memory (`ulimit -v 8388608`).

## 1. The two clocks

- [ ] 1.1 Add `kernel::time` with the monotonic clock in nanoseconds over the existing counter; verify with tests at 31.25 MHz, 10 MHz, 1 GHz and 3 GHz, near the end of the 64-bit counter, and "not available" at frequency 0
- [ ] 1.2 Add UTC date conversion to and from UNIX seconds; verify against a fixed table with leap years, 2036-02-07, 2038-01-19 and 2100-02-28
- [ ] 1.3 Add `TimeSample` and `SteeredClock`: first setting, rate-limited correction, error bound, holdover, dispute, leap second; verify each scenario of `system-time` with a test, and refusal of TAI and arbitrary scales
- [ ] 1.4 Add property tests with random samples and reading times; verify that time never runs backwards, never runs off by more than 500 ppm, and that the bound never shrinks without an accepted sample
- [ ] 1.5 Take the image's date from the source revision at build time; verify that two builds of the same source give the same file, that a build without git history fails or uses the given date, and that dates below it and more than 20 years above it are refused
- [ ] 1.6 Add the two-copy hand-over of design D4 with a single writer; verify with a host test of threads reading during constant updates, and with Miri on a short version
- [ ] 1.7 Write the TLA+ model of that hand-over (writer, interrupt on its core, reader on another core) and add it to `formal/models.toml`; verify it passes, and that a variant which overwrites the copy in use fails
- [ ] 1.8 Add events and counters (set, lost, regained, dispute, leap second; accepted, refused by reason); verify each is reported once, with a test per event

## 2. Users of time

- [ ] 2.1 Replace `now_unix_time` and `BOOT_UNIX_TIME`: the context of the login calls gets monotonic seconds and a wall reading as separate fields, idle limits use the first; verify with a test that moves the wall clock during an idle session, and that the old function is gone
- [ ] 2.2 Accept one-time codes only with time marked authenticated or host; verify with tests for unknown, plain NTP, disputed and host time, and that the answer equals that for a wrong code
- [ ] 2.3 Let `posix::clock_gettime` answer for the monotonic and the real-time clock, with an error while either is not known; verify with tests before and after setting
- [ ] 2.4 Once the capability expiry fix is on the same branch: add a test that moves the wall clock by years and checks that a capability expires at the same counter value; verify the test fails if expiry is switched to the wall clock in a scratch copy
- [ ] 2.5 Give the container a reading of the host's clock in the same form; verify that the state is "host" without a bound, and that a search of the container crate finds no call that sets or steers a clock
- [ ] 2.6 Write `docs/time.md`: the two clocks, states, bound, who uses which clock, what is assumed, which platforms have no clock yet; verify it is in the docs index and the docs build has no warnings

## 3. NTP client (PC only)

- [ ] 3.1 Write request and answer packets as pure functions; verify against byte tables written out from RFC 5905 and one answer captured from a local test server, with no address in the file
- [ ] 3.2 Write the conversion of NTP time with the era choice; verify the two scenarios on 2036 and differences across the change
- [ ] 3.3 Write the client per server: random field and port, one open request, all checks of the spec, pauses, refusal codes; verify one test per check that fails when that check is removed
- [ ] 3.4 Write the agreement over at most four ranges; verify against a slow reference that tries every combination, on 100,000 random cases
- [ ] 3.5 Write the made-up server and network with loss, delay, reordering and repeats from a seed; verify over 10,000 seeded runs that the true time is inside the stated range whenever more than half of the configured servers are honest, and that no sample is accepted when they are silent
- [ ] 3.6 Add tests for attacks from the network: forged answers, old answers, forged `DENY`, clock pulled slowly within the allowed range, delay up to 5 s; verify the results match design D9 and write the largest possible pull per day into `docs/time.md`
- [ ] 3.7 Add the fuzz target `fuzz_ntp_client` (answer bytes, addresses, time steps) to `fuzz` and the CI list; verify it finds a check removed on purpose, and nothing in 10 minutes on the real code
- [ ] 3.8 Add the new tests to `ci/test-matrix.toml`; verify `just test` runs them and the count rises by their number

## 4. Connection to the network layer

- [ ] 4.1 After `orin-ethernet-rtl8168-v1` is merged: read its interface layer again and correct design D6 and D7; verify every function named there exists
- [ ] 4.2 Add the general UDP path with open questions and the matching filter hole, or use the one from `structured-logging-v1` if it came first; verify with tests: answer let in once, closed after use and after the time limit, wrong address, port or checksum dropped and counted, DHCP unchanged
- [ ] 4.3 Add `ntp=` to the network file, with the warning for exactly two servers; verify the parser with good, repeated, too many, unusable and oversized input, and that addresses are shortened in messages
- [ ] 4.4 Add `ntp=dhcp` if the owner agreed: request option 42 only then, take at most four addresses; verify with the simulated DHCP server: none, one, five, malformed, changed on renewal
- [ ] 4.5 Extend the interface layer's fuzz target with an open time request; verify it runs in CI and finds the missing checksum check in a scratch copy
- [ ] 4.6 Run client and interface layer in the QEMU network job against a small time server on the runner; verify the log shows the setting event, a date within its bound of the runner's clock, and that start-up is not slower without a server

## 5. On the board

- [ ] 5.1 Call the client from the network poll in the `orin-net` image and show state, date and bound on the heartbeat line; verify the boot-log checker accepts the line, and that builds without `orin-net` are unchanged
- [ ] 5.2 Write the setup into `docs/jetson-orin-uefi-boot.md` and `docs/time.md`, with a time server on the bench PC; verify the text says before the steps that plain NTP can be forged and belongs on a bench network
- [ ] 5.3 **[board]** Boot with the bench PC as server; verify the clock is set, record round trip and bound idle and while Granite answers, and compare the board's date with the PC's
- [ ] 5.4 **[board]** Pull the cable for ten minutes and put it back; verify holdover, a growing bound, return without a jump, and no gap in heartbeat or temperature readings
- [ ] 5.5 **[board]** Measure the drift of the board's counter against the PC over at least 12 hours, cold and under load; verify the assumed 100 ppm covers it with a factor of two, or change the figure
- [ ] 5.6 Record in `docs/time.md` which random source the board had; verify against the boot log

## 6. Neighbours and finish

- [ ] 6.1 Connect `structured-logging-v1` if it is merged, or tell it that the clock exists (its task 5.8); verify the note or the test there
- [ ] 6.2 Check the corrections made to `tsn-integration-v1` against the interface as built, and change its text where names differ; verify `openspec validate tsn-integration-v1 --strict`
- [ ] 6.3 Update the "NTP" comment in `net/src/lib.rs`, `CLAUDE.md` and `docs/architecture.md`; verify no text promises more than exists
- [ ] 6.4 Write the proposal of `net-time-nts-v1` with the list in design D10 checked again against the code, or record the owner's decision against it; verify the file or the note exists
- [ ] 6.5 Search the whole diff for addresses, host names, user names and home paths; verify the search finds a planted example and nothing in the diff
- [ ] 6.6 Run `just fmt-check`, `just clippy`, `just test-all`, all kernel builds and QEMU boots, and `openspec validate net-time-sync-v1 --strict`; verify all pass
