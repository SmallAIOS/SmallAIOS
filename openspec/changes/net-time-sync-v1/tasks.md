# Tasks

Groups 1 to 3 need neither the Ethernet branch nor a board. Build and test with limited memory (`ulimit -v 8388608`).

## 1. The two clocks

- [ ] 1.1 Add `kernel::time` with the monotonic clock in nanoseconds over the existing counter; verify with tests at 31.25 MHz, 10 MHz, 1 GHz and 3 GHz, near the end of the 64-bit counter, and "not available" at frequency 0
- [ ] 1.2 Add UTC date conversion to and from UNIX seconds; verify against a fixed table with leap years, 2036-02-07, 2038-01-19 and 2100-02-28
- [ ] 1.3 Add `TimeSample` and `SteeredClock`: one scale per clock, first setting, rate-limited correction, the two parts of the error bound, holdover from the sample's own validity, dispute, leap second; verify each scenario of `system-time` with a test, that clocks on UTC, TAI and an arbitrary scale each follow their own scale and refuse the others, and that samples holding 1 s and 3,000 s reach holdover at the right moment
- [ ] 1.4 Add property tests with random samples and reading times; verify that time never runs backwards, never runs off by more than 500 ppm, that without an accepted sample the uncertainty never shrinks and the bound falls by no more than what was corrected, and that the true time stays in the bound, also when the source is lost during a correction and over a leap second
- [ ] 1.5 Take the image's date from the source revision at build time; verify that two builds of the same source give the same file, that a build without git history fails or uses the given date, and that dates below it and more than 20 years above it are refused
- [ ] 1.6 Add the two-copy hand-over of design D4 with a single writer; verify with a host test of threads reading during constant updates, and with Miri on a short version
- [ ] 1.7 Write the TLA+ model of that hand-over (writer, interrupt on its core, reader on another core) and add it to `formal/models.toml`; verify it passes, and that a variant which overwrites the copy in use fails
- [ ] 1.8 Add events and counters (set, lost, regained, dispute, leap second; accepted, refused by reason); verify each is reported once, with a test per event

## 2. Users of time

- [ ] 2.1 Replace `now_unix_time` and `BOOT_UNIX_TIME`: callers get monotonic seconds and a wall reading as separate values, and the session table keeps the last activity in the new type `MonoSecs`. Change all users listed in design D8 in the same pull request: session table, sweeper and login calls in `kernel`, `session.rs` and `admin.rs` in `mgmt`, the console in `container`; verify with one test per surface that moves the wall clock both ways during an idle session, with one that uses a session from two surfaces, that a plain number does not compile as last activity, and that the old function is gone
- [ ] 2.2 Accept one-time codes only with time marked authenticated or host; verify with tests for unknown, plain NTP, disputed and host time, and that the answer equals that for a wrong code
- [ ] 2.3 Apply the same rule to signed login tokens in `mgmt` (both kinds) and to the stored lockout date in `kernel` and `container`, and run the lockout table of `auth` on monotonic time; verify with tests that an expired token stays refused and a lockout goes on after the clock was moved, and that both work with host time
- [ ] 2.4 Say "seconds of a monotonic clock" in the file system's commit timer; verify its tests and that no caller passes a UNIX time
- [ ] 2.5 Let `posix::clock_gettime` answer for the monotonic and the real-time clock, with an error while either is not known; verify with tests before and after setting
- [ ] 2.6 Once the capability expiry fix is on the same branch: add a test that moves the wall clock by years and checks that a capability expires at the same counter value; verify the test fails if expiry is switched to the wall clock in a scratch copy
- [ ] 2.7 Give the container a reading of the host's clock in the same form; verify that the state is `Host`, never `Synchronised`, without a bound, and that a search of the container crate finds no call that sets or steers a clock
- [ ] 2.8 Write `docs/time.md`: the two clocks, states, bound, who uses which clock, what is assumed, which platforms have no clock yet; verify it is in the docs index and the docs build has no warnings

## 3. NTP client (PC only)

- [ ] 3.1 Write request and answer packets as pure functions; verify against byte tables written out from RFC 5905 and one answer captured from a local test server, with no address in the file
- [ ] 3.2 Write the conversion of NTP time with the era choice; verify the two scenarios on 2036 and differences across the change
- [ ] 3.3 Write the client per server: random field and port, one open request, all checks of the spec, pauses, refusal codes; verify one test per check that fails when that check is removed
- [ ] 3.4 Write the agreement over at most four ranges, and the validity of its result, as in design D5; verify the scenarios of the spec, and on 100,000 random cases with wrong and silent servers both that the true time is in the result while no more than the allowed number is wrong, and that the result equals a slow reference that counts ranges at every end point. Show that the first check fails for "largest overlap" and for "shared by a majority"
- [ ] 3.5 Write the made-up server and network with loss, delay, reordering and repeats from a seed; verify over 10,000 seeded runs that the true time is inside the stated range whenever more than half of the configured servers are honest, also when answers of honest servers are lost, and that no sample is accepted when a majority is silent
- [ ] 3.6 Add tests for attacks from the network: forged answers, old answers, forged `DENY`, clock pulled slowly within the allowed range, delay up to 5 s; verify the results match design D9 and write the largest possible pull per day into `docs/time.md`
- [ ] 3.7 Add the fuzz target `fuzz_ntp_client` (answer bytes, addresses, time steps) to `fuzz` and the CI list; verify it finds a check removed on purpose, and nothing in 10 minutes on the real code
- [ ] 3.8 Add the new tests to `ci/test-matrix.toml`; verify `just test` runs them and the count rises by their number

## 4. Connection to the network layer

- [ ] 4.1 After `orin-ethernet-rtl8168-v1` is merged: read its interface layer again and correct design D6 and D7; verify every function named there exists
- [ ] 4.2 Add the general UDP path with open questions and the matching filter hole, or use the one from `structured-logging-v1` if it came first; verify with tests: answer let in once, closed after use and after the time limit, wrong address, port or checksum dropped and counted, DHCP unchanged
- [ ] 4.3 Read `smallaios-time.txt` with `ntp=`, with the warning for exactly two servers; verify the parser with good, repeated, too many, unusable and oversized input, that addresses are shortened in messages, and that a refused time file leaves a fixed address from `smallaios-net.txt` in use
- [ ] 4.4 Add `ntp=dhcp` if the owner agreed: request option 42 only then, take at most four addresses; verify with the simulated DHCP server: none, one, five, malformed, changed on renewal
- [ ] 4.5 Extend the interface layer's fuzz target with an open time request; verify it runs in CI and finds the missing checksum check in a scratch copy
- [ ] 4.6 Run client and interface layer in the QEMU network job against a small time server on the runner; verify the log shows the setting event, a date within its bound of the runner's clock, and that start-up is not slower without a server

## 5. On the board

- [ ] 5.1 Call the client from the network poll in the `orin-net` image and show state, date and bound on the heartbeat line; verify the boot-log checker accepts the line, and that builds without `orin-net` are unchanged
- [ ] 5.2 Write the setup into `docs/jetson-orin-uefi-boot.md` and `docs/time.md`, with a time server on the bench PC; verify the text says before the steps that plain NTP can be forged and belongs on a bench network, and names the file `smallaios-time.txt`, what a mistake in it does, and that older images ignore it
- [ ] 5.3 **[board]** Boot with the bench PC as server; verify the clock is set, record round trip and bound idle and while Granite answers, and compare the board's date with the PC's
- [ ] 5.4 **[board]** Pull the cable within three minutes after the clock was set, while the pause is at most 128 s, and put it back after ten minutes; verify `synchronised` at first, holdover at the moment the last sample said (at most about 6.5 minutes after it, calculated), a growing uncertainty, return to `synchronised` without a jump at the next request (at most 1,024 s later), and no gap in heartbeat or temperature readings
- [ ] 5.5 **[board]** Measure the drift of the board's counter against the PC over at least 12 hours, cold and under load; verify the assumed 100 ppm covers it with a factor of two, or change the figure
- [ ] 5.6 Record in `docs/time.md` which random source the board had; verify against the boot log

## 6. Neighbours and finish

- [ ] 6.1 Connect `structured-logging-v1` if it is merged, or tell it that the clock exists (its task 5.8); verify the note or the test there
- [ ] 6.2 Check the corrections made to `tsn-integration-v1` against the interface as built, and change its text where names differ; verify `openspec validate tsn-integration-v1 --strict`
- [ ] 6.3 Update the "NTP" comment in `net/src/lib.rs`, `CLAUDE.md` and `docs/architecture.md`; verify no text promises more than exists
- [ ] 6.4 Write the proposal of `net-time-nts-v1` with the list in design D10 checked again against the code and the certificate rule of design D9 as a requirement with tests (time unknown, disputed, set back, set forward), or record the owner's decision against it; verify the file or the note exists
- [ ] 6.5 Search the whole diff for addresses, host names, user names and home paths; verify the search finds a planted example and nothing in the diff
- [ ] 6.6 Run `just fmt-check`, `just clippy`, `just test-all`, all kernel builds and QEMU boots, and `openspec validate net-time-sync-v1 --strict`; verify all pass
