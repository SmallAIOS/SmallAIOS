# Design: boot screen and brand identity

## Context

What is known, and how:

| Fact | Evidence |
|---|---|
| On this board and firmware (36.4.7) Linux took over a working framebuffer after `ExitBootServices`: base `0x47de00000`, 8 MiB, 1280x1024, `x8r8g8b8`, 8192 bytes per line | Serial log of the L4T boot, lines 1027 and 1358-1361 |
| That address is outside every RAM range Linux listed, so our heap would not take it | Same log |
| The line length is **not** width x 4 (5120) | Same log |
| The firmware keeps the display on at exit only if the handoff mode allows it. In the default "Auto" mode that needs a screen connected at boot and a filled-in `simple-framebuffer` node in the device tree | NVIDIA's public UEFI source, r36.4.4 and r36.4.5; there is no public 36.4.7 branch |
| The firmware splash is built into the UEFI image | NVIDIA developer guide |
| Our kernel keeps UEFI's identity-mapped page tables at EL1 | `arch/aarch64/src/uefi_el1.rs` |

**Measured with our own kernel, 2026-12-27** (the read-only probe of `orin-thermal-fan-v1`): the picture stayed on the screen, unchanged, about 45 seconds after our kernel left UEFI. Our device tree has an enabled `simple-framebuffer` node with the same values as Linux saw. Both graphics outputs report 1280x1024 with 2048 pixels per line, format "block copy only" and **no framebuffer address**, so the address can come only from the device tree.

Not known: what memory type the framebuffer is mapped with, and whether our own writes to it show.

Existing code: `fb_console.rs` (Tegra X1 only) has an 8x16 font and a text console. Its glyph drawing uses aligned 32-bit writes and can be reused. Its clear and scroll use bulk memory operations that can fault on Device memory, and its font lacks 23 printable characters, including `j`, `k`, `q` and `%`. `tegra_dc.rs`, `tegra_sor.rs` and `tegra_edid.rs` are for the X1 and are not needed.

## Goals / Non-Goals

**Goals**
- A person at the screen can tell that SmallAIOS is running, and which version.
- One logo source, used everywhere.
- The screen can never make the board less safe or stop it booting.

**Non-Goals**
- Changing the firmware splash. NVIDIA's logo will still appear for a few seconds before ours, untouched.
- A display driver, hot-plug, mode setting, scrolling console, animation.
- Being an operator's safety display. Serial and telemetry carry the real state.

## Decisions

### 1. Use the firmware's graphics service first, direct writes second
Before exit, find the graphics output protocol on the console-out handle (as NVIDIA's own logo driver does), then fall back to a system-wide lookup. Fill the whole screen, then copy the logo and text to it with the protocol's own block copy. This works without knowing the memory type or pixel order.

The graphics outputs on this board give no framebuffer address, so the address comes from the device tree. The outputs still give the width, height and pixels per line, which must agree with it.

After drawing, nothing more goes to UEFI's text console, because it would write over the picture. Those messages go to serial. Direct writes start only after exit, and only if every check in decision 3 passes.

*Alternatives:* a native driver (large, and the hardware is already set up for us); text only through the firmware console (keeps NVIDIA's logo behind our text).

### 2. Draw the logo from shapes; store the wordmark as a small mask
The mark is six dots and six thick lines, so the kernel draws it at any size from a table of integer coordinates, with integer-only edge smoothing. The wordmark is letters, so a script turns it into a small coverage mask that is checked in. There is no PNG, BMP, SVG or font decoder in the kernel: less code, and nothing that parses outside data.

The table and the SVG must match. A generator writes both the SVGs and the Rust table from one list of coordinates, and CI fails if the checked-in files differ from its output.

The wordmark font must have a licence that allows embedding and redistribution; Inter (SIL Open Font License) is the candidate. The licence is recorded next to the asset.

*Alternatives:* a full bitmap (256 KiB at 256x256, fixed size); loading a file from the USB stick (would sit outside the measured kernel image).

### 3. Treat the framebuffer description as untrusted input
Width, height, line length, format, base and size come from firmware. Before any direct write:
- the device tree has a `simple-framebuffer` node that is `okay`, and its width, height and line length agree with what the graphics service reported, and its address too where the service gives one;
- the format is a known 32-bit one;
- line length >= width x 4 and is a multiple of 4; height x line length does not overflow and fits the size;
- the range does not overlap RAM the kernel uses, its image, or its page tables;
- **every** page is mapped 1:1 and writable at EL1, and its memory type is Device or Normal non-cacheable.

The console's existing address check accepts Device or Normal write-back, so this needs its own rule. Write-back is refused here, because without cache cleaning the picture would be corrupt.

Direct writes are aligned 32-bit volatile stores followed by a barrier. No bulk copy, bulk fill or reading back.

### 4. The panel must not look alive when the kernel is not
A frozen screen that says "ready" is worse than a blank one. After exit the panel shows uptime that changes every second. Before exit the picture says "starting", never "ready". When the kernel stops on purpose it tries to say so on screen as the very last step, after the serial report and after the fan is set to full speed. It skips the screen if the fault happened while drawing. If direct writes are refused, the last picture says the console has moved to serial.

### 5. Redraw from the idle loop, in small pieces
Uncached writes may be slow and nobody has measured them here. The panel redraws only the characters that changed, from the idle loop, never from an interrupt handler. A full-screen fill happens only before exit, before the timer runs.

### 6. Drawing code lives in `kernel`, hardware access in `arch/aarch64`
As with `fdt.rs` and the timer arithmetic, the parts with real logic (geometry checks, shape drawing, text) are pure functions over a "put pixel" interface, and run in the default test group on a PC. The font moves with them so the X1 console and this screen share one copy.

### 7. On by default for Tegra234, with a compile-time off switch
A `boot-screen` feature, on in the Orin build. A safety build beside a critical system can leave it out, and then no graphics call or framebuffer access is linked. Under `smallaios-guest-containment-v1`, the display is not given to a contained guest unless that plan says so.

### 8. Colours: ink `#0D1220`, pale `#EEF1F7`, slate `#5B6B8C`, signal orange `#FF6A3D`
Muted `#8C9ABA` is added for secondary text on the boot screen. These are the colours of the chosen concept. They stay well away from NVIDIA's green. The docs theme's teal accents stay as they are; only the logo is added there. Signal orange is for the logo and the name only: signs use orange for "warning" and cockpit displays amber for "caution", so the panel must never show a state in it. The mark must also work in one colour, because the output dot is larger than the others.

### 9. Settled while building groups 1 to 3
- **The screen is cleared first.** UEFI's text console writes on the same screen, so our first lines used to land on NVIDIA's logo. The kernel now clears the screen before printing anything; the picture follows once the console is on serial. Both steps are announced on serial first (`>> [scrn] …`), the first through our own serial driver, because UEFI's console would write on the logo. If the kernel has to stay inside UEFI there is no picture, because its text needs the screen.
- **Drawing goes through a small buffer** (256x64 pixels) that is drawn in ordinary memory and then copied. So smooth edges never read display memory, and the live panel can use the same code.
- **The note about the serial console is drawn first**, so that a drawing that ends early still has it.
- **A time limit of 2 seconds** between graphics calls. A single call that never returns cannot be limited.
- **The machine's name is the device tree's `model`**, treated as untrusted text: cut to the width, anything but printable ASCII shown as "?".
- **The drawing test has a tolerance**: on average 1.7 of 255 per colour value, and at most 96 for one. The reference is Chromium's drawing of the SVG. An exact calculation already differs from that by 0.62 on average and 63 at most; ours by 0.59 and 60 for the mark, 1.47 and 84 for the wordmark. A shift by one pixel fails.
- **The docs use Furo's `light_logo` and `dark_logo`**, not `html_logo`, which has only one version and would show next to them.
- **Size:** 32 KiB, of which 17 are the wordmark's mask.

### 10. Board results, 2026-12-28 (Orin NX, firmware 36.4.7)

| Boot | Serial | Seen |
|---|---|---|
| Screen attached | `SmallAIOS picture shown: 1280x1024 in 251 ms`, left UEFI, 195 heartbeats without an error, fan at full speed 244 ms after leaving | Photo taken while the kernel ran: the whole picture, nothing left of NVIDIA's logo, no text over ours |
| No screen | `No picture: the firmware offers no graphics (no screen?)`, then the same boot, fan after 245 ms | - |

There is no photo from before leaving UEFI: that follows the drawing at once. The monitor is wider than 5:4 and stretches the picture, so circles look oval on it.

What the checks before direct writes will meet, from the probe of 2026-12-27: node `framebuffer@4,7DE00000` enabled, 1280x1024, 8192 bytes per line, `x8r8g8b8`, 8 MiB; the graphics service agrees on all it states and gives no address; first, middle and last page mapped 1:1 as Device memory before and after leaving UEFI; the range is outside all RAM that Linux listed.

**Decision (task 4.4): do group 5.** The picture and its memory survive leaving UEFI, the mapping is of an allowed type, and the fan step of `orin-thermal-fan-v1` has passed on the board. Still unknown: whether our own writes to that memory show. The first board run of the panel answers that.

### 11. Settled while building group 5
- **The picture keeps three empty rows** for uptime, temperature and fan, so that the panel can be added without moving anything.
- **The panel changes with the serial heartbeat**, in the same function, so both always say the same. During one long operator neither changes.
- **UEFI's last memory map decides what is in use.** The kernel's image, stack, page tables and heap all come from it. Display memory must be reserved, a device, or not listed; an empty map is a refusal.
- **After a fatal error** the panel says `STOPPED`, temperature `unknown` and fan `full, unchecked`: the fan has its order, but nobody looks any more. If it was known not to turn, `NOT TURNING` stays.
- **The same applies when switching off fails**, because that kernel does nothing else either.
- **QEMU's display memory is ordinary cached memory**, which the kernel must refuse. The test build asks the firmware to map it uncached, so the real rule is tested both ways.
- **Size:** 42 KiB in all.

### 12. Live panel on the board, 2026-12-28 (Orin NX, firmware 36.4.7)
Our own writes show. All checks passed, the first drawing took 2.5 ms, and the owner saw the uptime count and temperature and fan change.

| First 631 heartbeats | With the panel | Without (the soak run, same day) |
|---|---|---|
| Missing | 0 | 0 |
| Printed after the tick | 1 ms, all of them | 1 ms, all of them |
| Ticks taken together (all before the first heartbeat) | 11 | 11 |
| Early, spurious, unexpected | 0 | 0 |
| Temperature | 35.7 to 37.8 °C | 35.7 to 36.5 °C |

The run with the panel also had a screen connected; whether that or the room made it warmer was not looked into. A refusal or a fatal error was not tried on the board, only in QEMU.

**Similar logos** (task 1.5, three web searches on 2026-12-27; not a legal search): small-network marks are common in stock art. No company was found with this 3-2-1 arrangement and one larger orange dot. Nearest records: NEURALSTUDIO.AI (US registration 5597454, machine learning software, a dotted lattice beside the name) and Neuro Inversionista (US application 99138883, a network above a circle). From memory, not looked up: n8n, a workflow automation company, uses connected dots in a pink-red. Image databases and the design-code search of trademark offices were not used. The owner saw this result, searched as well and accepted the logo on 2026-12-28.

## Risks / Trade-offs

- **Our own writes may not show** → measure first (task group 4). The picture itself survives our exit. Phase 1 is useful alone.
- **No screen connected at power-on** → the firmware shuts the display down. Later writes are refused or invisible; boot goes on. Documented, not solved.
- **Graphics calls may allocate memory and invalidate the memory map** → all of them finish before the final memory map is read.
- **A bad write looks like a hang** → each new step is announced on serial first, and direct writes begin only once our exception handlers work.
- **The firmware may change** → r36.5 restructured NVIDIA's display code. Nothing is hard-coded, and every mismatch means "no panel".
- **A screen invites people to leave the board running** → `orin-thermal-fan-v1` comes first (the live panel waits until its fan step has passed on the board), and the panel shows "unknown" rather than a blank for temperature.
- **Similar logos exist** → small-network marks are common. Do a basic search before using it publicly; a legal opinion is the owner's call.
- **QEMU cannot prove the Orin path** → CI covers the protocol, the drawing and the refusals; handoff needs the board.

## Migration Plan

1. Brand assets, README and docs. No kernel change.
2. Picture before exit. Safe to ship alone.
3. Read-only measurement on the board.
4. Live panel, only if step 3 passes.

To undo: build without `boot-screen`, or revert; no stored state or firmware is changed.

## Open Questions

- With what memory type is the framebuffer mapped, and do our writes show? The picture survives our exit. Task group 4 answers it and decides whether group 5 is done or dropped.
- Should a later change replace the firmware splash? It needs a tested recovery path for the QSPI flash, so it is not decided here.
