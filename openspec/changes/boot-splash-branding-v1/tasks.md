# Tasks

Groups 1 and 2 need no board. Group 4 decides whether group 5 is done or dropped. `orin-thermal-fan-v1` should be on the board before long runs with a screen.

## 1. Brand assets

- [x] 1.1 Move the chosen mark from this change's `assets/forward-pass.svg` into one coordinate and colour definition with a generator under `tools/brand/`; verify that its SVG output matches the chosen drawing
- [x] 1.2 Generate the light, dark and single-colour SVGs, each with and without the wordmark, into `assets/brand/`; verify all six open in a browser and the 16-pixel version keeps six separate dots
- [x] 1.3 Pick the wordmark font, convert the letters to outlines, and add its name, version and licence text; verify the licence allows embedding and redistribution
- [x] 1.4 Write `assets/brand/README.md` with colours, clear space, smallest size and the rules on other companies' logos; verify it covers every point in the `brand-identity` spec
- [x] 1.5 Search for clearly similar logos in the same field and write down what was found; verify the owner has seen the result before the logo is published
- [x] 1.6 Add the logo to `README.md` with light and dark versions, and set the logo and `html_favicon` in `docs/conf.py` (through the theme's `light_logo` and `dark_logo`); verify the docs build has no new warnings and both README themes are readable
- [x] 1.7 Add a CI check that regenerates the assets and compares them; verify it fails when a generated file is edited by hand

## 2. Drawing code, tested on a PC

- [x] 2.1 Add a drawing module to `kernel` with a checked surface description (width, height, line length, format, size); verify tests cover overflow, too-small size, odd line lengths, and the board's real 1280x1024 with 8192 bytes per line
- [x] 2.2 Draw filled circles and thick lines with integer edge smoothing and clipping; verify tests that shapes across each edge write nothing outside the surface
- [x] 2.3 Generate the kernel's logo table and the wordmark mask from the source in 1.1; verify a test that renders the logo and compares it with the rendered SVG within a stated tolerance
- [x] 2.4 Move the 8x16 font out of `fb_console.rs` so both users share it, and add the missing printable characters; verify a test that every printable ASCII character except space has a non-empty glyph, and that the Tegra X1 build still passes
- [x] 2.5 Lay out the picture and the status panel for any resolution from 640x480 up; verify tests at 640x480, 1280x1024, 1920x1080 and 3840x2160 that nothing overlaps or leaves the screen

## 3. Picture before leaving UEFI

- [x] 3.1 Extend `BootServices` in `uefi.rs` through `LocateProtocol` and add the graphics output types; verify with offset tests against the UEFI specification
- [x] 3.2 Add the `boot-screen` feature and draw the picture through the firmware before the final memory map is read; verify in QEMU with OVMF and a display device, by comparing a screen dump with the expected picture
- [x] 3.3 Send all messages after the drawing to serial only, and read the screen's dimensions from the graphics outputs; verify in the QEMU screen dump that no text overlaps it. Also clear the screen before our first line of text, so that it is not written over the firmware's logo
- [x] 3.4 Handle no graphics service, failing calls and no direct framebuffer; verify in QEMU without a display device that boot reaches the heartbeat with one explanatory serial line
- [x] 3.5 Add these boots, with a display device, to the `aarch64-uefi-tick-smoke` job, which is advisory for now, and put the 64 KiB comparison in the enforcing `Image Size Check` job; verify each check fails when the picture is missing or the image is too large
- [x] 3.6 Update `docs/jetson-orin-uefi-boot.md` with what the screen shows and what a missing picture means; verify against a real boot in 4.1

## 4. Measure on the board (someone present, short run)

- [x] 4.1 Boot with a screen attached; record a photo before and after leaving UEFI, and verify NVIDIA's logo is fully gone and boot reaches the heartbeat
- [x] 4.2 Reuse the results of the probe in `orin-thermal-fan-v1` task 1.5 if it has run. Otherwise print, without writing to display memory, the graphics mode, the device tree node, and the mapping of the first, middle and last framebuffer page before exit and at EL1; verify each check in the `orin-boot-screen` spec has a recorded answer
- [x] 4.3 Boot with no screen attached; verify boot reaches the heartbeat and the serial log explains the missing display
- [x] 4.4 Write the results into `design.md` and decide on group 5; verify the decision names the evidence. If the framebuffer does not survive, mark group 5 as dropped and remove the live-panel requirements from the spec

## 5. Live panel after leaving UEFI (only if 4.4 says so, and after the fan step of `orin-thermal-fan-v1` has passed on the board)

- [x] 5.1 Read the `simple-framebuffer` node from the device tree; verify with tests on well-formed, disabled, truncated and malformed blobs
- [x] 5.2 Add the pre-write checks with their own memory type rule; verify a test for each refusal, and a QEMU boot with one deliberately wrong value that makes no write
- [x] 5.3 Draw the panel with aligned 32-bit stores and a barrier, announced on serial first and only after our exception handlers work; verify in a QEMU screen dump at two different uptimes
- [x] 5.4 Refresh changed characters from the idle loop; verify on the board for 10 minutes that heartbeats stay within the timing seen without the panel and that no early or missed ticks are added
- [x] 5.5 Show temperature and fan state from `orin-thermal-fan-v1`, with "unknown" and "not monitored"; verify by forcing a failed reading
- [x] 5.6 Change the panel to "stopped" on fatal errors, last of all, after serial and the fan; verify with the deliberate-fault test build, including a fault inside a display write that must still leave the fan at full speed

## 6. Finish

- [x] 6.1 Tell `tegra-smmu-isolation-v1` to keep the display mapping, by adding it to that change's artifacts; verify the text is there
- [x] 6.2 Run formatting, lints, the default test group and all UEFI and bare-metal QEMU boots; verify all pass and the build without `boot-screen` gives the same serial output as before
- [x] 6.3 Run `openspec validate boot-splash-branding-v1 --strict`; verify it reports valid
