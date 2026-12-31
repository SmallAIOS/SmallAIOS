# Boot screen and brand identity

## Why

On the Orin NX, a person watching HDMI sees NVIDIA's firmware logo with SmallAIOS text printed over it, and then a screen that stops at "Console continues on serial only". That looks like a hang, shows someone else's brand as ours, and conflicts with NVIDIA's published logo rules (no text over the logo, clear space around it). SmallAIOS has no logo of its own anywhere: not on the board, in the README or on the docs site.

The logo direction was chosen on 2026-12-27: **Forward pass**, a small neural network whose output dot is lit.

## What Changes

- Add the Forward pass logo as an SVG master with light and dark versions, the "SmallAIOS" wordmark, fixed colours and short usage rules.
- Use it in the README and on the docs site (logo and favicon).
- On the Orin, clear the firmware's picture and show our logo, name, version, machine and status, using the graphics service the firmware already offers. No display driver and no firmware reflash.
- Measure on the board whether the picture and its memory survive leaving UEFI. If they do, keep a small live status panel (uptime, and temperature and fan when `orin-thermal-fan-v1` provides them). If they do not, the last picture says the console has moved to serial.
- A missing or failed screen never stops or delays boot beyond a fixed limit. Serial stays the main console.

Out of scope: replacing NVIDIA's own firmware splash (it is built into the UEFI image, so changing it means a rebuild and a QSPI flash that can leave the board unbootable), a native Orin display driver, monitor hot-plug, a graphical console, and trademark registration.

## Capabilities

### New Capabilities
- `brand-identity`: the logo, wordmark, colours, where the master lives and how copies stay in step with it.
- `orin-boot-screen`: what SmallAIOS draws on HDMI during and after UEFI on Tegra234, and how it behaves when it cannot.

### Modified Capabilities

None.

## Impact

- **Code:** `arch/aarch64/src/uefi.rs` (more of the boot services table, graphics types), `boot_uefi.rs` (draw before exit), `tick.rs` (panel refresh in the idle loop), new drawing code in `kernel` so it can be tested on a PC, and the font now in `fb_console.rs`.
- **Assets and docs:** new `assets/brand/`, `README.md`, `docs/conf.py`, `docs/_static/`, `docs/jetson-orin-uefi-boot.md`.
- **Depends on:** `unikernel-orin-bringup-v1` (owns `efi_main` and the exit sequence; still in an open PR, which must merge first). The temperature and fan lines depend on `orin-thermal-fan-v1`, which should be done first because the board is not safe to leave running without it.
- **Affects:** `tegra-smmu-isolation-v1` must keep the display's memory mapping when it starts denying unmapped devices, or the picture goes blank. `boot-root-of-trust-v1` will measure the logo, because it is compiled into the kernel.
- **Size:** at most 64 KiB added to a 1.9 MB image.
