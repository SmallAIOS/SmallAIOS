# Temperature monitoring and fan control on the Orin

## Why

On 2026-12-27 the fan stood still while SmallAIOS ran on the Orin NX, and the kernel could not say how hot the board was. NVIDIA's firmware runs the fan at half speed, then stops the fan controller when it hands over to the kernel. Linux starts it again; SmallAIOS does not. Until this is fixed the board may only run for short periods with someone watching, which blocks every longer test, all inference on the bare-metal Orin, and any use near other equipment. This change lifts the first two. Use near other equipment also needs a hardware watchdog, because nothing here recovers a hung kernel.

The firmware's own limits (slow down at 103 °C, cut off at 105 °C) protect the chip, not the work: a cut-off is sudden and gives no warning, and it has not been seen working under our kernel.

## What Changes

- Add a small client for the Orin's power controller (BPMP), which owns the clocks and the temperature sensors. Every wait has a time limit.
- Turn the fan on at full speed right after the kernel takes over, before any other work.
- Read the chip temperature once a second and show it, with the fan state, on the heartbeat line. A reading is either known or openly unknown, never a guess.
- Act on heat before the firmware does: refuse new work, stop current work, then power off in an orderly way.
- Check that the fan really turns, using its speed signal.
- Publish temperature and fan state as a telemetry metric on builds that have telemetry.
- Keep the fan at full speed. A quieter fan is left to a later change that needs a hardware watchdog, because a hung kernel leaves the fan at its last speed.
- Power off when the board cannot be cooled: the fan does not start, or the kernel fails before it could start it.

Not included: the container build (the host system cools the machine), other boards, GPU power control, clock scaling to save power, a quieter fan, a hardware watchdog, and changing any firmware limit.

## Capabilities

### New Capabilities
- `orin-bpmp-client`: safe, time-limited requests to the Orin's power controller, shared by all kernel code that needs it.
- `orin-fan-control`: starting the fan, its fail-safe speed, and checking that it turns.
- `thermal-monitoring`: temperature readings, limits, and what the kernel does when it is hot or cannot tell.

### Modified Capabilities
- `mgmt-zenoh-telemetry`: adds the metric key `smallaios/metrics/thermal`.

## Impact

- **Code:** new modules in `arch/aarch64` for register access; message, limit and arithmetic logic in `kernel`, where tests run on a PC; `kernel/src/fdt.rs` (find a node and read its values); `tick.rs` (heartbeat); the fault, panic and EL2 fatal paths; a PSCI power-off call beside the existing `psci_cpu_on`.
- **Depends on:** `unikernel-orin-bringup-v1` (EL1, exception handlers, timer; still in an open PR, which must merge first). Works without `system-power-control-v1`, and hands the power-off path over to it when that change lands.
- **Unblocks:** the 10-minute run in `unikernel-orin-bringup-v1`, `orin-baremetal-llm-cpu-v1`, and the live panel in `boot-splash-branding-v1`. `orin-ga10b-compute-v1` planned its own power-controller code and should use this client.
- **Containment:** under `smallaios-guest-containment-v1`, a contained SmallAIOS must not own the fan, clocks or power-off of a shared board. This code then belongs to the trusted side, and the kernel only receives readings.
- **Hardware:** several attended sessions. The first changes nothing on the board after the handover.
