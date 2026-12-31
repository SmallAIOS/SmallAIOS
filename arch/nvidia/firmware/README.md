# NVIDIA firmware: nothing is stored here

No firmware is stored here, and none comes with SmallAIOS. The folder
`gm20b/` is empty. It is the place where a developer may put the GPU
firmware of a Jetson Nano that was taken from the developer's own
NVIDIA L4T package (see `arch/nvidia/src/tegra/falcon.rs`).

**SmallAIOS grants no rights to NVIDIA's files.** The Apache-2.0 licence
of this repository covers only the project's own code. NVIDIA's firmware
is under NVIDIA's licence, and only that text says what you may do with
it.

Where the real licence is:

- It comes with the L4T package that the firmware is taken from. Read the
  text of your own package; it differs between L4T releases.
- For L4T r36.4 it is the "NVIDIA Driver License Agreement":
  <https://developer.download.nvidia.com/embedded/L4T/r36_Release_v4.0/release/Tegra_Software_License_Agreement-Tegra-Linux.txt>
  (read on 2026-12-31). It calls its licence revocable and says "You may
  only use firmware in NVIDIA Platforms."

Until 2026-12-31 this folder held a file `LICENSE-NVIDIA` with a permissive
text that named no source and differs from the licence text of L4T r36.4. It was
removed for that reason. Nobody should have relied on it.

Do not commit firmware files.
