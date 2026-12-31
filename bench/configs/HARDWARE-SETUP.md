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

## NVIDIA Jetson Orin Nano

This entry is for the Orin Nano only. For an Orin NX on a Seeed J401 carrier see
the next entry: mode 0 is another mode there.

- **Power mode**: `sudo nvpmodel -m 0` (MAXN)
- **Clock lock**: `sudo jetson_clocks` (locks CPU, GPU, EMC to max)
- **Fan**: Ensure active fan at full speed (`sudo jetson_clocks --fan`)
- **Thermal**: Monitor via `/sys/devices/virtual/thermal/thermal_zone*/temp`
- **Power**: Read from INA3221 sensor at `/sys/bus/i2c/drivers/ina3221x/*/iio:device*/`

## Seeed reComputer J4012 (Jetson Orin NX 16 GB on a J401 carrier)

The general requirements above do not apply to this board: clocks and governor stay
as Linux sets them, and the power mode is limited.

- **Power mode**: `10W`, `15W` or `25W`, chosen by name. Never `sudo nvpmodel -m 0`,
  and never `40W`, `MAXN` or `MAXN_SUPER`. Mode numbers differ between flashes: on a
  "Super" flash of an Orin NX, mode 0 can be `MAXN_SUPER`, and Seeed warns that this mode
  can damage the module on the J401 carrier. `MAXN` has no power budget at all.
  - Which mode is set: `nvpmodel -q`
  - Which modes there are, with their numbers: `grep POWER_MODEL /etc/nvpmodel.conf`
  - Set the 25 W mode: `sudo nvpmodel -m <the number that the list gives for 25W>`.
    Note the mode that was set before, to go back to it. A change may ask for a
    restart.
- **Clock lock**: none. Do not run `jetson_clocks`: Linux's own control of the rates
  is part of what is measured, and leaving it alone keeps the mode reversible.
- **Limits during a run**: 4.8 A at the module's input (`VDD_IN`), 25 W for 5
  seconds, 85 °C. The supply gives 19 V and 2.34 A, 44.5 W, for the whole unit.
- **Tool**: `bench/scripts/llm_hosts.py check` reads mode, input voltage and current,
  temperatures and rates and changes nothing. `run` starts no host in a mode above
  25 W or in a mode it does not know, and stops the host at the limits above. Pins
  and setups are in `bench/configs/llm-hosts.json`.
- **Memory rate**: readable with root rights only. Start
  `sudo tegrastats --interval 1000 --logfile <file>` in a second terminal and give
  the file to the script with `--logger`.
- **No `apt upgrade`** for a benchmark: it can replace the L4T release and the boot
  firmware.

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
