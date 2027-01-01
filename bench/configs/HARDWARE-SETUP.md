# Hardware Setup for Reproducible Benchmarks

All benchmark results must be collected under controlled, reproducible conditions.
This document specifies the required hardware configuration for each target platform.

## General Requirements

- Disable dynamic frequency scaling (set CPU governor to `performance`)
- Disable turbo/boost modes for stable measurements
- Ensure adequate thermal management (active cooling recommended)
- Monitor CPU temperature during benchmarks; abort if exceeding thresholds
- Minimize background processes (disable unused services, networking if possible)
- Use the same OS kernel version and driver versions across measurement runs

## NVIDIA DGX Spark

- **Power mode**: Max performance (`sudo nvpmodel -m 0`)
- **GPU clocks**: Lock to sustained frequency (`sudo nvidia-smi -lgc 1500,1500`)
- **CPU governor**: `echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor`
- **ECC memory**: Enabled (default)
- **Thermal limit**: 100W GPU power cap, monitor via `nvidia-smi dmon`

## Intel Xeon Server

- **BIOS settings**:
  - Disable Hyper-Threading (or ensure benchmark pins to physical cores only)
  - Disable Intel Turbo Boost Technology
  - Set CPU frequency to fixed max base frequency
  - Disable C-states deeper than C1 (`idle=poll` kernel parameter or BIOS)
  - Enable Intel AMX if available
- **OS-level**:
  - `echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor`
  - `echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo`
  - Pin benchmark to specific NUMA node: `numactl --cpunodebind=0 --membind=0`
- **Thermal**: Monitor with `sensors` (lm-sensors), threshold 80C

## Jetson power modes: look before you set one

The number of a power mode says nothing by itself. It depends on the module
and on how the board was flashed:

- NVIDIA's announcement of JetPack 6.2 gives `sudo nvpmodel -m 0` as the
  command for MAXN SUPER on Orin NX modules, and `sudo nvpmodel -m 2` on Orin
  Nano modules. It says that MAXN SUPER has no power cap, and that the
  module slows itself down when it passes its heat budget. Source: "NVIDIA
  JetPack 6.2 Brings Super Mode to NVIDIA Jetson Orin Nano and Jetson Orin
  NX Modules", NVIDIA, January 2025, read on 2026-12-31 in the copy at
  <https://www.edge-ai-vision.com/2025/01/nvidia-jetpack-6-2-brings-super-mode-to-nvidia-jetson-orin-nano-and-jetson-orin-nx-modules/>.
- On a flash without the "Super" modes, mode 0 of an Orin NX is reported to
  be the standard MAXN mode. We read that only on third-party pages, not at
  NVIDIA. That is one more reason to look instead of assuming.

So before any `nvpmodel -m <number>` or `jetson_clocks`, on every Jetson:

```bash
sudo nvpmodel -q                         # the mode that is set now, by name
grep 'POWER_MODEL ID' /etc/nvpmodel.conf # every mode of this board, number and name
```

Choose a mode by its **name** in that list, then use the number that this
board gives it. Note the mode that was set before, so that you can go back.

## NVIDIA Jetson Orin Nano

This entry is for the Orin Nano only. For an Orin NX see the next entry.

- **Power mode**: `sudo nvpmodel -m 0`, but only after the two commands above
  show what mode 0 is on this board. This entry called it "MAXN" when it was
  written; that was not checked again, and on a "Super" flash of an Orin Nano
  NVIDIA gives mode 2 for MAXN SUPER (source above).
- **Clock lock**: `sudo jetson_clocks` (locks CPU, GPU, EMC to the highest
  rates of the mode that is set, so check the mode first)
- **Fan**: Ensure active fan at full speed (`sudo jetson_clocks --fan`)
- **Thermal**: Monitor via `/sys/devices/virtual/thermal/thermal_zone*/temp`
- **Power**: Read from INA3221 sensor at `/sys/bus/i2c/drivers/ina3221x/*/iio:device*/`

## Seeed reComputer J4012 (Jetson Orin NX 16 GB on the J401 carrier)

This is the board that the bare-metal results come from
(`docs/benchmarks/granite-orin-bare-metal.md`): Orin NX 16 GB, L4T 36.4.7,
supply 19 V 2.34 A.

> **Never `sudo nvpmodel -m 0` on this board, and never MAXN SUPER.**
> After a "Super" flash, mode 0 of an Orin NX is MAXN SUPER (NVIDIA's
> announcement, above). Seeed's flashing guide for this product says "do not
> enable MAXN SUPER mode" for Orin NX 16GB/8GB modules: the cooling of the
> J401 carrier is not enough for it, and forcing the mode "may result in
> permanent damage to the module". Source: "Flash JetPack OS to reComputer
> J4012", <https://wiki.seeedstudio.com/reComputer_J4012_Flash_Jetpack/>,
> read on 2026-12-31. The warning stands in its JetPack 6.2 section.

- **Power mode**: at most the 25 W mode. Use the 10 W, 15 W or 25 W mode,
  chosen by name with the two commands of the section above. Do not use the
  40 W, MAXN or MAXN SUPER mode, and no mode whose name you cannot read.
  Seeed's warning names only MAXN SUPER. Leaving out 40 W and standard MAXN
  as well is this project's own caution
  (`openspec/changes/llm-host-comparison-v1/design.md`, decisions 6 and 7):
  standard MAXN has no power budget, and NVIDIA gives 5 A as the most that
  the module's input takes, which is about 25 W on a carrier that feeds 5 V.
- **Clock lock**: do not run `jetson_clocks`. Linux's own control of the
  rates stays on (same design, decision 6), and the mode stays easy to take
  back.
- **CPU governor**: leave as delivered. The general rule above ("performance")
  does not apply to this board.
- **Limits during a run**: someone is beside the board. Stop at 85 °C, at
  more than 25 W for 5 seconds, or at more than 4.8 A on `VDD_IN` (spec
  `llm-engine-comparison` of the same change).
- **Thermal**: Monitor via `/sys/devices/virtual/thermal/thermal_zone*/temp`
- **Power**: the module's input rail `VDD_IN`, from the INA3221 sensor
- **25 W mode is not this chip's fastest**: it limits the GPU to 408 MHz of
  918 MHz. Say so beside every figure taken in it.
- **No `apt upgrade`** on a board that also boots SmallAIOS: it can replace
  the L4T release and the boot firmware.

Not checked on the board yet: which numbers the modes have there, and
whether it was flashed with the "Super" modes. The first check of
`llm-host-comparison-v1` (task 2.4) reads both.

## Raspberry Pi 5

- **/boot/firmware/config.txt**:
  ```
  arm_freq=2400
  force_turbo=1
  over_voltage=0
  ```
- **CPU governor**: `echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor`
- **Thermal**: Active cooler or heatsink case required
  - Monitor: `vcgencmd measure_temp`
  - Throttle check: `vcgencmd get_throttled` (should return `0x0`)
- **Disable unused interfaces** (reduce thermal load and jitter):
  ```
  dtoverlay=disable-bt
  dtoverlay=disable-wifi
  ```
- **Storage**: Use NVMe via HAT+ for model loading; microSD is too slow for large models
