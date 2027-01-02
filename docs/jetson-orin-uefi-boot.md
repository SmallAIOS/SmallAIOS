# Jetson Orin UEFI USB-boot quickstart (Phase 2)

> **Status:** Phase 2 of `unikernel-orin-bringup-v1`. On a real Orin NX the
> kernel leaves UEFI (`ExitBootServices`), prints through its own serial
> driver, drops from EL2 to EL1, installs its own exception vectors and runs
> a 1000 Hz timer tick. It still uses UEFI's page tables. The longest run so
> far is 64 minutes, with someone beside it (2026-12-28).

This document covers booting the SmallAIOS unikernel directly from a USB
stick on a Jetson Orin family devkit. The Orin's UEFI firmware loads the
PE32+ `.efi` artifact and hands control to `efi_main`, which moves the
console to the kernel's own driver, exits UEFI's boot services, moves to EL1
and calls `kernel_main`. If the device tree does not describe a Tegra234, or the
serial mailbox does not work, it says why and calls `kernel_main` with boot
services still running, printing through UEFI.

**If you come from the release page** with the archive
`smallaios-orin-nx-v0.3.0.zip`: read the warning below, then go to
[From download to first answer](#from-download-to-first-answer). The other
sections are for people who build the kernel themselves, and the sheets of
the single GPU steps.

**Distinct from `docs/jetson-kvm-quickstart.md`** — that doc covers the
KVM-on-L4T smoke path (Phase 1), which keeps L4T running and exercises
SmallAIOS as a QEMU guest. Phase 2 boots SmallAIOS directly on the
hardware, no L4T involvement.

---

## ⚠️ Stay with the board, and keep it away from other equipment

**Never leave the board running this kernel unattended, and do not run it
next to equipment that matters.** Leaving UEFI stops the fan. The kernel
starts it again at full speed, but nothing recovers a kernel that hangs:

- **A hang before the fan starts** leaves the board without cooling and
  without a way to switch itself off.
- **A hang at any later time** leaves the fan at full speed, and the board on.
- **The temperature limits below need a running kernel.** If it hangs with
  interrupts off, the firmware's own cut-off at 105 °C is the only protection
  against heat, and it has not been tried under this kernel.

This stays so until a hardware watchdog covers both start-up and run time.
Stay within reach of the power plug and check that the fan turns.

**With someone beside it, runs of about an hour are fine.** On 2026-12-28 an
Orin NX ran for 64 minutes: 30 idle, 30 with one core busy, then idle again. No
tick was lost, no temperature reading failed, and the chip never got above
36.7 °C with the fan at full speed. That run used one CPU core and no GPU, so it
says nothing about heavier loads. It does not change the rule above.

What the kernel does by itself after leaving UEFI. The first two rows were
tried on an Orin NX on 2026-12-27, the second with a build that pretends the
power controller is silent. The others were tested only in QEMU, with a
stand-in for the fan:

| Situation | What happens |
|---|---|
| Normal boot | Fan at full speed right after the exception handlers work. It stays there: there is no quieter mode |
| The fan does not start | No work is accepted. It tries again for 60 seconds, then switches the board off |
| The kernel stays at EL2, or its timer does not start | No work is accepted. The board switches off after 60 seconds |
| Fatal error, fan running | The error on serial, then full speed. Switch off by hand |
| Fatal error, fan not running | The error on serial, then the board switches off after 10 seconds |
| Fatal error after GPU step 3 changed the GPU | The error on serial, then the board switches off at once. Tried only in QEMU |
| The kernel stays inside UEFI because its own serial console is not usable | UEFI keeps running the fan. No work is accepted |
| UEFI refuses to let go (`FATAL: could not leave UEFI`) | The fan may have stopped. The board switches off after 10 seconds. *Not tested, not even in QEMU* |

### Temperature

Once a second, and between the operators of a model, the kernel asks for the
temperature of the chip's hottest point. Every heartbeat shows it:

```text
[tick] heartbeat 12 ticks=12000 … temp_c=40.2 fan=full rotation=turning rpm=5000 work=accepted
```

If there is no current reading it says `temp_c=unknown:` and why. An old value
is never shown.

| Temperature | What happens |
|---|---|
| 85 °C or more | New inference is refused; what is running may finish |
| 95 °C or more | Running inference ends at the next operator and is reported as failed |
| 100 °C or more, three readings without a lower one between them | The board switches off |
| Unknown for 3 s | New inference is refused |
| Unknown for 30 s | Inference ends. The board also switches off if it was last at 95 °C or more, if there never was a reading, or if this boot asked for the GPU's power (only in the [GPU kernel](#first-look-at-the-gpu-the-visit-sheet)) |
| The fan does not turn for 5 s (`rotation=stopped`), noticed at the next operator | Inference ends and none is accepted until it has turned for 5 s. If the temperature is unknown as well, the board switches off after 30 s |
| Inference does not end within 10 s, or nobody looked at the temperature for 30 s | The timer interrupt switches the board off |

New inference is accepted again only below 80 °C. This table was tested in
QEMU with made-up readings. On an Orin NX (2026-12-27) warning, stop and
switching off were tried with limits lowered to idle temperature, and the rows
about an unknown temperature with a sensor that was made silent.

`rpm` only tells whether the fan turns. The signal is known to show up to
twice the real speed. If the signal cannot be read, the heartbeat says
`rotation=not-checked`, one `[fan]  Rotation not checked:` line says why, and
the fan runs at full speed all the same.

### Under something more trusted

`--features tegra234,contained` builds a kernel for a board whose cooling and
power switch belong to somebody else, such as a hypervisor beside other
equipment. All code for the fan, the power controller and switching off is
left out. The temperature reads `unknown:not-supplied` and no inference is
accepted, because no way to supply one exists yet. Started directly on a
board, this kernel returns to UEFI: leaving it would stop the fan.

## From download to first answer

For someone who has the release page of SmallAIOS v0.3.0 and a Jetson Orin NX
16 GB, and nothing else from us. It goes in three stages, and each stage ends
with a boot that you can stop at:

| Stage | On the stick | The board then |
|---|---|---|
| A, steps 1 to 5 | the kernel from the archive | starts, runs the fan, shows its screen and a heartbeat. **No GPU settings** |
| B, step 6 | and the folder `model` | answers one question on one CPU core. **No GPU settings** |
| C, steps 7 to 10 | and the folder `gpu` | answers with its matrix products on the GPU. **Needs the GPU settings**: NVIDIA's firmware from your own L4T, GPU kernels built on your PC, and `gpu\step.txt` |

Stages A and B never touch the GPU: without the file `gpu\step.txt` on the stick
the kernel leaves it alone, and says so.

**The safety rules at the top of this page, "Stay with the board, and keep it
away from other equipment", apply to every boot here.** In short:

- **Cold start.** Before each boot the board is without power for ten seconds.
  Never restart a running board in another way.
- **Attended.** Somebody stays at the board, with the power plug in reach, for
  as long as it runs. Nothing recovers a kernel that hangs.
- **Nothing permanent.** The kernel runs from the stick and from memory. It
  writes nothing to the board's own storage or settings, and nothing to the
  stick. Pull the stick out and the board starts L4T as before.
- **Not beside equipment that matters.**

Tried on one board: a Seeed reComputer J4012 (Jetson Orin NX 16 GB on a J401
carrier) with NVIDIA's firmware 36.4.7. Other Orins and other firmware versions
are not tried. What of this section was tried, and how, is at
[its end](#what-of-this-section-was-tried).

### What you need

- **The board**, with NVIDIA's firmware 36.4.7 (JetPack 6.2.1, L4T R36.4.7).
  Check: at power-on the serial console shows
  `Jetson System firmware version 36.4.7-…`.
- **A USB stick** of 2 to 32 GB. Everything on it is erased in step 3.
- **A serial console** at 115200 baud, 8 data bits, no parity, 1 stop bit, and a
  terminal program that writes a log file. It is the board's own debug
  console, the one on which NVIDIA's firmware reports from the first moment of
  power. Which socket of your carrier carries it, and which cable it takes, is
  in the carrier's own documents; the older part of this page
  ([Hardware](#hardware)) names a USB-to-TTL cable on the J401's UART header.
  If yours is such a cable, it must be one for 3.3 V, and only TX, RX and GND
  are connected. Step 4 tells how to know that you have the right port.
- **A screen** on the board, if you have one. It shows a picture and a few
  facts; everything else is on the serial console.
- **A PC.** Windows or Linux for steps 1 to 5. Step 6 and stage C run scripts
  that need Linux; on Windows that is WSL (`wsl --install`). They need `git` and
  `python3`. Stage C also needs what its steps name.

The files of the release are not signed. `SHA256SUMS` finds a damaged download;
it does not prove who made the files.

### Step 1: download and check

From the release page
`https://github.com/SmallAIOS/SmallAIOS/releases/tag/v0.3.0` download
`smallaios-orin-nx-v0.3.0.zip` and `SHA256SUMS` into one folder.

Windows, in PowerShell, in that folder:

```powershell
$sum = (Get-FileHash -Algorithm SHA256 smallaios-orin-nx-v0.3.0.zip).Hash.ToLower()
(Get-Content SHA256SUMS) -contains "$sum  smallaios-orin-nx-v0.3.0.zip"
```

Check: the second line prints `True`. (There are two spaces before the file
name.)

Linux, in that folder:

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

Check: it prints `smallaios-orin-nx-v0.3.0.zip: OK`.

If the check fails, download both files again. Do not go on with a file that
fails.

### Step 2: unpack, and check the kernel

Windows:

```powershell
Expand-Archive smallaios-orin-nx-v0.3.0.zip -DestinationPath smallaios-orin-nx-v0.3.0
$kernel = (Get-FileHash -Algorithm SHA256 smallaios-orin-nx-v0.3.0\EFI\BOOT\BOOTAA64.EFI).Hash.ToLower()
Select-String -Path smallaios-orin-nx-v0.3.0\README.txt -Pattern $kernel
```

Linux:

```bash
unzip smallaios-orin-nx-v0.3.0.zip -d smallaios-orin-nx-v0.3.0
grep "$(sha256sum < smallaios-orin-nx-v0.3.0/EFI/BOOT/BOOTAA64.EFI | cut -d' ' -f1)" \
    smallaios-orin-nx-v0.3.0/README.txt
```

Check: the last command prints one line of `README.txt`, the SHA-256 of the
kernel. No line means that the kernel is not the one this README describes.

The folder now holds exactly five files: `EFI\BOOT\BOOTAA64.EFI` (the kernel,
about 3 MB), `README.txt`, `LICENSE.txt`, `LICENSES\Inter-OFL-1.1.txt` and
`LICENSES\MIT-nvgpu.txt`. Read `README.txt`. Write down the kernel's SHA-256:
it goes into your notes of every boot.

### Step 3: make the stick

The stick needs one partition, formatted as FAT32. The label `SMALLAIOS` is not
needed by the kernel; it is there so that you recognise the stick.

**Formatting erases a drive. Be sure which one.** The safe way is the same on
both systems: list the drives **without** the stick, put the stick in, list
them again. The stick is the line that is new. Its size must be the size
printed on the stick. If you are not sure, stop.

#### Windows

1. Without the stick, in PowerShell:

   ```powershell
   Get-Volume | Where-Object DriveType -eq 'Removable'
   ```

2. Put the stick in and run the same line again. The new line is the stick.
   Note its drive letter (below: `E`), its label and its size. If no new line
   appears, the stick reports itself as a fixed drive: take another stick.
3. Open File Explorer, "This PC". Right-click the drive with **that letter**,
   choose "Format…". The window names the capacity: it must be the stick's.
   Choose file system "FAT32", volume label `SMALLAIOS`, leave "Quick Format"
   ticked, press "Start", and confirm the warning.
4. Check, and copy the kernel:

   ```powershell
   Get-Volume -DriveLetter E      # FriendlyName SMALLAIOS, FileSystemType FAT32, DriveType Removable, the stick's size
   Copy-Item -Recurse smallaios-orin-nx-v0.3.0\EFI E:\
   (Get-FileHash -Algorithm SHA256 E:\EFI\BOOT\BOOTAA64.EFI).Hash.ToLower()
   ```

   Check: the last line is the kernel's SHA-256 from step 2.
5. Eject the stick: right-click the drive, "Eject". Wait for "Safe to remove".

If the "Format…" window does not offer FAT32, the stick is larger than 32 GB:
take a smaller one. If the stick shows as no drive or as several, it has no
partition or more than one. Then, and only then, make one with `diskpart` in a
PowerShell window started as administrator. **`clean` erases the selected disk
at once and asks nothing**:

```text
diskpart
list disk
select disk N
detail disk
```

`N` is the stick's number from `list disk`, found by its size. **Read what
`detail disk` prints before you go on:** the first line is the stick's name,
`Type` must be `USB`, and the volumes listed must be the stick's. If one of
these is not so, type `exit`. Otherwise:

```text
clean
convert mbr
create partition primary
format fs=fat32 quick label=SMALLAIOS
assign
exit
```

Then go on at point 4 above.

#### Linux

1. Without the stick, then with it:

   ```bash
   lsblk -o NAME,SIZE,TRAN,MODEL,LABEL,MOUNTPOINT
   ```

   The new disk is the stick (below: `/dev/sdX`, with its partition
   `/dev/sdX1`). `TRAN` must be `usb`, and `SIZE` the stick's.
2. Unmount whatever of it was mounted (`sudo umount /dev/sdX1`). If `lsblk`
   shows exactly one partition on the stick, go on at point 3. If it shows none
   or several, make one. **This erases the whole stick. Look at the name once
   more before you press Enter:**

   ```bash
   echo 'type=c' | sudo sfdisk /dev/sdX
   ```

   Check: it prints one line `/dev/sdX1 … W95 FAT32 (LBA)`.
3. Format the partition. **Look at the name once more before you press Enter:**

   ```bash
   sudo mkfs.vfat -F 32 -n SMALLAIOS /dev/sdX1
   ```

4. Mount it (most desktops do so when you pull the stick and put it in again;
   it then appears as `/media/$USER/SMALLAIOS`), and copy the kernel:

   ```bash
   STICK=/media/$USER/SMALLAIOS
   cp -r smallaios-orin-nx-v0.3.0/EFI "$STICK/"
   sha256sum "$STICK/EFI/BOOT/BOOTAA64.EFI"
   sync && umount "$STICK"
   ```

   Check: the checksum is the kernel's from step 2.

The stick now holds one file, `\EFI\BOOT\BOOTAA64.EFI`. This is the stick for
stage A.

### Step 4: connect the serial console

Connect the PC to the board's serial console and start a terminal program with
115200 baud, 8N1, no flow control, **and a log file**.

- Linux: `picocom -b 115200 --logfile boot-1.log /dev/ttyUSB0`. The device may
  be `/dev/ttyACM0`; `ls /dev/ttyUSB* /dev/ttyACM*` before and after plugging
  the cable in shows which. `Ctrl-A` then `Ctrl-X` ends picocom.
- Windows: the port is under "Ports (COM & LPT)" in Device Manager, for example
  `COM5`. In PuTTY choose connection type "Serial", that port, speed `115200`;
  under "Session", "Logging" choose "All session output" and a file name.

Check: you have the right port when the board's own firmware appears on it at
power-on, with the stick out: many lines that start like `[0000.063] I> MB1`,
then `Jetson System firmware version 36.4.7-…`. If nothing appears, or only
unreadable characters, the port or the speed is wrong. Do not boot SmallAIOS
before this works: without the serial console you cannot see what the kernel
does.

### Step 5: the first boot, without GPU settings

1. Board off, **power plug out for ten seconds**.
2. Stick into a USB port of the board. Screen connected, if you have one. Log
   file running.
3. Plug the power in, and stay.

If the board starts L4T instead, see
[Forcing the UEFI boot menu](#forcing-the-uefi-boot-menu): press `F11` for
this one boot. Do not change the boot order in Setup; that is a permanent
setting of the board. **L4T is the one thing you do not end by pulling the
plug:** it writes to the board's own storage. Log in, run
`sudo shutdown -h now`, wait until the board is off, and only then pull the
plug for ten seconds. Secure Boot must be
off, as it is on a board that was set up in the usual way: see
[Orin UEFI configuration](#orin-uefi-configuration).

On the serial console, in this order. NVIDIA's firmware prints about a
thousand lines first.

| Line | Meaning |
|---|---|
| `Jetson System firmware version 36.4.7-…` | NVIDIA's firmware. Another version is not tried: cut the power |
| `>> [scrn] Clearing the screen`, then `Hello, world from SmallAIOS on Tegra234` | UEFI has started our kernel |
| `[uart] TCU mailbox @ 0xC168000: console no longer uses UEFI` | The kernel prints through its own driver |
| `[scrn] SmallAIOS picture shown: …` or `[scrn] No picture: …` | The picture is on the screen, or why not. Both are good |
| `[model] No directory 'model' on this volume; boot goes on without a model` | Right for stage A |
| `[gpu]  No \gpu\step.txt: step limit 0, the GPU stays untouched` | **Must be there in stages A and B.** If the stick has a `gpu\step.txt` that holds `0`, the line is `[gpu]  Step limit 0, the GPU stays untouched`, which is as good. With any other `[gpu]` line here, cut the power: this is not the stick of this step |
| `[boot] Calling ExitBootServices` | The kernel leaves UEFI. From here the fan is the kernel's |
| `[fan]  Full speed: …` | **Look at the fan: it must turn.** If it does not within a few seconds, cut the power |
| `[temp] 41.5. Work is accepted` | The first temperature reading |
| `SmallAIOS 0.3.0 ready` | Start-up is complete |
| `[llm]  No model, no answer` | Right for stage A |
| `[tick] heartbeat 5 … temp_c=40.2 fan=full rotation=turning rpm=5000 work=accepted` | One line a second, for as long as the kernel runs. The first heartbeat may say `rotation=not-checked`; from the second on it must be `turning` |

On the screen: NVIDIA's logo, a black screen with a few lines, then the
SmallAIOS picture with `starting`, and after `ready` the live panel with status
`running`, the uptime counting, temperature and fan. See
[What the screen shows](#what-the-screen-shows).

Stage A has passed when the heartbeats come once a second with
`rotation=turning` (from the second heartbeat on) and `work=accepted`, the temperature is steady (35 to 50 °C
with the fan at full speed in a room), and the uptime on the screen counts. Two
minutes are enough.

**To end a run of SmallAIOS, pull the power plug.** In stages A and B that is safe at any
line and at any time: nothing is being written anywhere. (This is for
SmallAIOS only. L4T is shut down first, as said above.) There is no other way
to end: the kernel has no shutdown command and idles until the power goes.
Then wait ten seconds before the next start.

Pull the plug **at once** if nothing new appears for 10 seconds, the fan stops
or a heartbeat says `rotation=stopped`, a heartbeat says `temp_c=unknown` for
more than about 5 seconds, the temperature reaches 60 °C while the board is
idle, the firmware reports an exception, or you see, hear or smell anything
unusual.

### Step 6: the model, and the first answer on the CPU

No GPU settings. The model is IBM Granite 4.0 350M, about 0.7 GB, under the
Apache License 2.0. It is not in the release; a script of SmallAIOS fetches it
from its publisher and checks it.

1. Get the source of SmallAIOS at the tag, on Linux or in WSL. All scripts of
   this section are in it, and all commands from here on are run in its folder:

   ```bash
   git clone --depth 1 --branch v0.3.0 https://github.com/SmallAIOS/SmallAIOS.git smallaios-v0.3.0
   cd smallaios-v0.3.0
   git describe --tags      # v0.3.0
   ```

2. Fetch the model into a folder that mirrors the stick:

   ```bash
   python3 scripts/make-model-dir.py 350m build/stick/model
   (cd build/stick/model && sha256sum -c SHA256SUMS)
   ```

   The script downloads from
   `https://huggingface.co/ibm-granite/granite-4.0-350m`, revision
   `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2`, compares every file with the
   checksum its publisher states, and ends with `Ready: build/stick/model`. If
   a file differs it stops with `FAIL:` and writes no folder.

   Check: the second command prints `OK` for three files, and the folder holds
   six: `config.json`, `tokenizer.json`, `model.safetensors`, `SHA256SUMS`,
   `LICENSE` and `README.md`. The three that the kernel reads:

   | File | Bytes | SHA-256 |
   |---|---|---|
   | `config.json` | 1,764 | `089690e22b9eafadcdd385afa5b6f3ea2446674ff5398c71df23be059d7c795d` |
   | `tokenizer.json` | 7,153,421 | `e2bad66439538cb4d5a7580680932432ed9ece9d3b8577e675512bdf11599253` |
   | `model.safetensors` | 704,786,224 | `21bc1ccaf0eb6a8a503addd93cb7422df71129de0a641a5525e4a665813b6dfc` |

3. Put the stick into the PC again. Copy the folder `model` to the top of the
   stick, beside `EFI`. On Linux (`STICK` is where the stick is mounted, as in
   step 3; set it again in a new terminal):

   ```bash
   STICK=/media/$USER/SMALLAIOS
   cp -r build/stick/model "$STICK/"
   (cd "$STICK/model" && sha256sum -c SHA256SUMS)
   sync && umount "$STICK"
   ```

   On Windows, from WSL: `(cd build/stick && explorer.exe .)` opens the folder
   in File Explorer (with the brackets, so that the terminal stays in the
   folder of the source); drag `model` onto the stick. Then check the large file in
   PowerShell, and eject the stick:

   ```powershell
   (Get-FileHash -Algorithm SHA256 E:\model\model.safetensors).Hash.ToLower()
   ```

   Check: the three `OK`, or on Windows the SHA-256 of the table. The kernel
   checks all three again at every boot, and runs without a model if one
   differs.

   **No file `model\prompt.txt`** for this boot: the kernel then asks its usual
   question, whose answer is known.

4. Boot as in step 5: ten seconds without power, stick in, log running, power
   in. The lines that are new:

   | Line | Meaning |
   |---|---|
   | `[model] model.safetensors: 704786224 bytes`, then `read in … ms, checksum right, …` | Reading and checking take about 8 seconds |
   | `[model] prompt.txt: none, so the usual question is asked` | |
   | `[model] Model in memory: 3 files, 711941409 bytes, … ms` | **Must be there.** `[model] No model: …` instead names the file and what is wrong with it |
   | `[gpu]  No \gpu\step.txt: step limit 0, the GPU stays untouched` | As in step 5 |
   | `[llm]  Prompt: What is the capital of France?` | After `ready` |
   | `[llm] \| The capital of France is Paris.` | **The first answer** |
   | `[llm]  Answer tokens: [791, 6864, 315, 9822, 374, 12366, 13]` | The same numbers at every boot |
   | `[llm]  Prompt: 37 tokens in … ms, … tokens/s`, `[llm]  Answer: 8 tokens, 7 steps in … ms, … tokens/s, on 1 core` | About 12 and 6 tokens/s on the board tried (`docs/benchmarks/granite-orin-ga10b.md`, "CPU alone") |

   The screen shows the question and the answer below the live panel. After
   the answer the kernel idles with its heartbeat. **Pull the plug to end**, at
   any time.

For a question of your own, see [Ask Granite a question](#ask-granite-a-question).
Remove `prompt.txt` again before stage C.

### Step 7: the GPU settings, and their terms

**From here on everything needs the GPU settings.** Read this before you
decide to go on. You can stop after step 6: the release works without the GPU.

- **The GPU firmware is NVIDIA's**, not ours and not in the release. You copy
  it from your own L4T 36.4.7, under NVIDIA's licence to you: the "NVIDIA
  Driver License Agreement" in `/usr/share/doc/nvidia-l4t-firmware/copyright`
  on the board. Keep the files on your stick. Do not pass them on, and do not
  commit them.
- **The GPU kernels** are our programs, in the source. They become loadable
  only through NVIDIA's assembler `ptxas`, under the CUDA Toolkit End User
  License Agreement (`EULA.txt` in the CUDA folder). That text does not clearly
  allow passing on what `ptxas` writes, so the release does not contain it and
  you build it yourself. Do not pass the result on.
- **Both licences disclaim use in critical systems.** Do not run the GPU steps
  beside any more critical system.
- **A kernel that hangs cannot be stopped,** and from GPU step 5 on NVIDIA's
  closed programs run on the GPU until the power is cut. The board is never
  left alone, not for a minute.
- **How to end a run changes:** see [step 10](#step-10-the-boots-with-the-gpu).

The folder `gpu` on the stick will hold:

| On the stick | From | Step |
|---|---|---|
| `gpu\firmware\`, 11 files | your own L4T 36.4.7 | 8 |
| `gpu\kernels-sm_87.cubin`, `gpu\kernels-sm_87.manifest` | built on your PC | 9 |
| `gpu\step.txt` | you | 10 |

### Step 8: NVIDIA's firmware, from your own L4T

The files are the eleven that `scripts/orin-gpu-firmware.list` names, with size
and SHA-256, from the package `nvidia-l4t-firmware` version
`36.4.7-20250918154033`. The script `scripts/orin-gpu-firmware.sh` copies them
and compares each with that list. If one is missing or differs it copies
nothing. It needs no network and downloads nothing. Two ways:

**On the board, in L4T.** Put the scripts on the stick first, on the PC:

```bash
mkdir -p build/stick/gpu
cp scripts/orin-gpu-firmware.sh scripts/orin-gpu-firmware.list \
   scripts/orin-gpu-baseline.sh build/stick/gpu/
```

and copy the folder `gpu` to the top of the stick, and eject it. Then start
the board **without the stick**, so that L4T starts, log in, put the stick in,
and with the folder where L4T mounted it (here `/media/you/SMALLAIOS`):

```bash
dpkg-query -W nvidia-l4t-firmware      # 36.4.7-20250918154033
bash /media/you/SMALLAIOS/gpu/orin-gpu-firmware.sh /lib/firmware/nvidia/ga10b /media/you/SMALLAIOS
sudo umount /media/you/SMALLAIOS
```

If L4T did not mount the stick (no desktop, or a login over the network):
`lsblk` shows its partition, for example `/dev/sda1`; then
`sudo mount /dev/sda1 /mnt`, use `/mnt` in place of `/media/you/SMALLAIOS`, and
put `sudo` before `bash`. Check with `lsblk` that it is the stick, by its size
and label, before you mount.

**Then end L4T properly: `sudo shutdown -h now`, wait until the board is off,
and only then pull the plug for ten seconds.** Pulling the plug on a running
L4T can damage the system on the board's own storage.

`orin-gpu-baseline.sh` is not needed for the files. It also writes a report of
how NVIDIA's own driver finds the GPU, which helps when a GPU step fails later:
see [Step 0, in L4T](#step-0-in-l4t).

**On the PC, from your own package file.** If you have the file
`nvidia-l4t-firmware_36.4.7-20250918154033_arm64.deb` of your L4T (needs
`dpkg-deb`):

```bash
scripts/orin-gpu-firmware.sh /path/to/nvidia-l4t-firmware_36.4.7-20250918154033_arm64.deb build/stick
```

and copy `build/stick/gpu` to the top of the stick.

Check, either way: the script prints eleven lines that start with `ok`, each
with the file's size and SHA-256, and ends with `Copied 11 files to …`. A line
`MISSING` or `DIFFERS` and `ERROR: nothing was copied` mean that this is not
L4T 36.4.7: stop here, the kernel knows no other files. The kernel compares
every file with the same checksums again before it uses one.

### Step 9: build the GPU kernels

On the PC, on Linux or in WSL, in the folder of the source. It needs:

- **Rust** through `rustup`. The version is fixed by `rust-toolchain.toml` in
  the source (`nightly-2026-02-01`), and `rustup` fetches it by itself.
- **A C linker**, for the check with `cargo test` below. A new Ubuntu or WSL
  has none: `sudo apt install build-essential`.
- **NVIDIA's CUDA Toolkit 12.6**, whose assembler says exactly this:

  ```bash
  /usr/local/cuda-12.6/bin/ptxas --version      # … Cuda compilation tools, release 12.6, V12.6.85
  ```

  That is the `ptxas` of CUDA 12.6.3. The build refuses any other version of
  either tool. No GPU is needed in the PC. If the line above finds no such
  file: install CUDA Toolkit 12.6.3 from NVIDIA's download page, choosing
  Linux, x86_64, and "WSL-Ubuntu" or your Ubuntu, and accepting NVIDIA's
  licence there. On the PC of the trial `ptxas` belongs to the package
  `cuda-nvcc-12-6`. Installing it on a new PC was not tried for this section.

```bash
python3 scripts/build_gpu_kernels.py
mkdir -p build/stick/gpu
cp build/gpu-kernels/kernels-sm_87.cubin build/gpu-kernels/kernels-sm_87.manifest build/stick/gpu/
```

If `ptxas` is somewhere else, add `--ptxas /path/to/ptxas`.

Check: the build ends with
`PASS: 6 kernels for sm_87: block_dot, endless, mv_panel, pass_on, vector_add, write_last`.
The manifest names the size and the SHA-256 of the image; compare:

```bash
grep '^image ' build/stick/gpu/kernels-sm_87.manifest
sha256sum build/stick/gpu/kernels-sm_87.cubin
```

The same source and the same tools give the same bytes. When this section was
tried, the image had 17,312 bytes and the SHA-256
`e819a28377ec13d45793b649d8d71484fa2d3b604a4e7dd5712935e355496a72`, and 17,312
bytes is also what the board's log of 2026-12-31 names. Another checksum with
both lines above equal means that the source of the GPU kernels has changed
since; it is no fault.

Then let the kernel's own reader look at the image on the PC. It takes about
two minutes; a refusal there would cost a boot at the board:

```bash
ORIN_GPU_KERNELS="$PWD/build/stick/gpu" cargo test -p smallaios-arch-nvidia \
  --features tegra234 -- --ignored the_image_of_this_pc
```

Check: `test result: ok. 1 passed`.

Copy the two files into the folder `gpu` on the stick. `sm_87` is the Orin's
GPU; never put a file for another GPU there.

### Step 10: the boots with the GPU

`gpu\step.txt` is the switch. It holds one number and nothing else: the highest
GPU step that this boot may do. Without the file, with `0`, or with anything
that is not a number from 0 to 10, the GPU stays untouched.

Put the stick into the PC again. On Linux, with `STICK` set as in step 6:

```bash
echo 2 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

On Windows, in PowerShell: `Set-Content -Encoding Ascii E:\gpu\step.txt 2`,
then eject the stick.

**Go up one number at a time, each boot from a cold start,** and read the sheet
of each step before its boot. That is how the board was brought up, step by
step with the kernels of those days, and each sheet says what its step changes, what to note and when to cut the power:

| `step.txt` | What the boot does | Its sheet |
|---|---|---|
| `2` | Switches the GPU's power on and reads who it is. No firmware is used | [First look at the GPU](#first-look-at-the-gpu-the-visit-sheet) |
| `3` | Resets the GPU's units and prepares them | [step 3](#preparing-the-gpu-the-visit-sheet-for-step-3) |
| `4` | Starts NVIDIA's signed loader | [step 4](#nvidias-signed-loader-the-visit-sheet-for-step-4) |
| `5` | Starts NVIDIA's programs for the PMU, FECS and GPCCS | [step 5](#nvidias-programs-for-the-pmu-fecs-and-gpccs-the-visit-sheet-for-step-5) |
| `6` | The first copy by the GPU | [step 6](#the-first-copy-the-visit-sheet-for-step-6) |
| `7` | The compute context | [step 7](#the-compute-context-the-visit-sheet-for-step-7) |
| `8` | Our first kernels on the GPU | [step 8](#our-first-kernels-the-visit-sheet-for-step-8) |
| `9` | Matrix products | [step 9](#matrix-products-the-visit-sheet-for-step-9) |
| `10` | Granite answers with its matrix products on the GPU | [step 10](#granite-with-the-gpu-the-visit-sheet-for-step-10) |

The sheets were written while the kernel was built, so each names a kernel to
build and files to copy. With the release you skip those parts: **the kernel of
the archive is the one for every step**, and the stick already holds what the
steps need. Only `step.txt` changes from boot to boot. A boot with a higher
number does all lower steps first and stops at the first one that fails.

For every boot of this stage the stick holds this, and it is all the same
from boot to boot but the number in `step.txt`:

```text
EFI\BOOT\BOOTAA64.EFI
model\config.json  tokenizer.json  model.safetensors  SHA256SUMS  LICENSE  README.md
gpu\step.txt
gpu\kernels-sm_87.cubin  kernels-sm_87.manifest
gpu\firmware\           eleven files
```

The three scripts of step 8 may lie in `gpu` as well, and a folder
`gpu\baseline` with a report: the kernel reads neither. The stick must **not**
hold `model\prompt.txt`, `gpu\matrix.txt`, `gpu\copy.txt`, `gpu\launch.txt` or
`gpu\probe.txt`; a stick made by this section has none.

What every boot of this stage shows before `[boot] Calling ExitBootServices`:

| Line | Meaning |
|---|---|
| `[model] Model in memory: 3 files, …` | As in step 6 |
| `[gpu]  Step limit 2, from \gpu\step.txt` | **The number you wrote.** Another number: cut the power and look at the file. `the GPU stays untouched` is right only if you wrote `0` |
| `[gpu]  <name>: … bytes`, then `read in … ms, checksum right, …` | With `3`: once, for the one file `NETC_img_prod_encrypted.bin`. From `4` on: eleven times, once for each firmware file. The files are the known ones. A file that differs is named, and the step limit falls back |
| `[gpu]  Our kernels: 17312 bytes at 0x…, 6 in it, checksum and shape right` | From `8` on: the image of step 9 above was read |

After `ready` the kernel first answers on the CPU as in step 6. Then comes
`[gpu]  GPU step 1: look. Changes nothing`, with a few lines of what it found,
and then the countdown, from
`>> [gpu]  GPU power-up in 20 s. Cut the power now to stop.` down to 1 s.
**The countdown is the last moment to stop before the GPU is touched.**

**When the power may be cut:**

- **Before the countdown ends:** at any time, without a consequence.
- **With `2` to `4`:** at any time. After `done` or `FAILED` let it run two
  minutes and watch the heartbeat, then pull the plug.
- **With `5` or more:** wait for the line
  `[gpu]  DONE. … CUT THE POWER NOW. Do not restart without that. The board stays cooled`,
  which repeats, and pull the plug then. After step 10 it comes about 3
  minutes after the kernel left UEFI (at heartbeat 179 in both boots of
  2026-12-31), 7 at the most. NVIDIA's programs are
  still running on the GPU at that moment, so the board must lose its power
  before anything else is started.
- **At once, at any step,** in the cases listed at the end of step 5, and when
  the serial console says `STILL ON`: the kernel tried to switch the board off
  and could not.
- **A step that says `FAILED`:** the kernel ends by itself, with a report, and
  switches the board off where that is needed. Do not repeat the step. Set
  `step.txt` to `0` and keep the whole serial log.

Cutting the power is never harmful to the board: nothing is being written, and
nothing permanent was changed. After it, wait ten seconds.

What the last boot, with `10`, must show is on
[its sheet](#granite-with-the-gpu-the-visit-sheet-for-step-10). In short:
`[llm]  GPU answer tokens: [791, 6864, 315, 9822, 374, 12366, 13]`, the same
seven numbers as on the CPU;
`[llm]  GPU for all matrix products, CPU for the rest: prompt … tokens/s; answer … tokens/s`,
about 10.7 and 8.4 on the board tried; and
`BITS EQUAL TO THE CPU'S IN 7400 OF 7400`. The record of the board's own run is
`docs/benchmarks/granite-orin-ga10b.md`.

### Going back

Each of these is done on the PC, with the board off:

| To get | Do |
|---|---|
| A boot that leaves the GPU alone | Delete `gpu\step.txt`, or write `0` into it |
| A boot without a model | Delete the folder `model`, or rename it |
| The board as it was | Pull the stick out. The board starts L4T from its own storage. SmallAIOS has written nothing to it |

There is nothing to uninstall on the board. On the PC, the folder
`smallaios-v0.3.0` holds everything this section made; the firmware and the
compiled GPU kernels in `build/stick/gpu` and `build/gpu-kernels` are the parts
that must not be passed on.

### When something differs

Cut the power first, then read. Keep the serial log of every boot.

| Seen | Most likely | Do |
|---|---|---|
| The checksum of step 1 is not `True` or `OK` | A damaged or changed download | Download again. Never use the file |
| The board starts L4T | UEFI did not take the stick | [Forcing the UEFI boot menu](#forcing-the-uefi-boot-menu). Check on the PC that the stick has `\EFI\BOOT\BOOTAA64.EFI` and is FAT32 |
| Nothing on serial at all, also not NVIDIA's firmware | Port, cable or speed | Step 4. Do not boot until it works |
| NVIDIA's firmware, then `Synchronous Exception` or `Unhandled Exception in EL3` | The kernel file is damaged, or the firmware is another version | Check the kernel's SHA-256 on the stick (step 3). See [Troubleshooting](#troubleshooting) |
| `Jetson System firmware version` is not 36.4.7 | Another L4T | Not tried. Do not go on |
| `[uart] Not a Tegra234: staying on the UEFI console`, or `[fan]  Left to UEFI` | The kernel does not see an Orin. It stays inside UEFI and accepts no work | Keep the log and report it |
| `[fan]  Not started: …`, then `[power] …` | The fan could not be started. The board switches itself off after 60 seconds | Let it, or cut the power. Keep the log |
| No picture on the screen | No screen at power-on, or the firmware offers no graphics | Nothing: the boot goes on. The `[scrn]` line says why |
| `[model] No model: … damaged, the checksum differs` | The copy on the stick is damaged | Copy `model` again and check it (step 6) |
| `[model] No directory 'model' on this volume` in stage B or C | The folder is not at the top of the stick, or has another name | Look at the stick on the PC |
| `[llm]  No answer: refused, …` | Too hot, or temperature or fan unknown | Look at the heartbeat. Cut the power if it does not say `work=accepted` again |
| The answer is another one | A `model\prompt.txt` is there, or the model is not the pinned one | Remove `prompt.txt`; check `SHA256SUMS` |
| `[gpu]  \gpu\step.txt: … step limit 0, the GPU stays untouched` | The file holds something that is not a number from 0 to 10 | Write it again as in step 10 |
| A `[gpu]` line other than `No \gpu\step.txt` or `Step limit 0, the GPU stays untouched` in stage A or B | A `gpu\step.txt` with a number above 0 is on the stick | Cut the power before the countdown ends. Delete the file |
| `… step limit 2 instead of …`, or a firmware file named as different | A firmware file is missing or is not the one of L4T 36.4.7 | Step 8 again. The GPU was left as the lower limit allows |
| `… step limit 5 instead of …`, or the same with 6, 7, 8 or 9 | Something a higher step needs is missing or was refused: the line names it (the GPU kernels of step 9, for example) | This boot does the steps up to the lower number, and **the power rules of that lower number apply**. Then repair what the line names |
| `GPU step … FAILED: …` | The line says why | Do not repeat it. `step.txt` to `0`, keep the log, read "What a failure points to" on the step's sheet |
| `[power] FAILED …` or `STILL ON` | The firmware did not switch the board off | Cut the power at once |

### What of this section was tried

- **On the board:** every stage of the boot was seen on the board named above,
  with kernels built from the same source on a PC: the plain boot with screen
  and heartbeat (2026-12-28), the answer on the CPU (2026-12-28), and step 10
  with the stick of stage C (2026-12-31). The lines in the tables are taken
  from the serial log of 2026-12-31, but for three of stage A that a stick
  with a model and GPU settings never prints; these are taken from the source:
  `No directory 'model' …`, `No \gpu\step.txt: …` and `No model, no answer`.
  The steps `2` to `9` were each booted while the GPU work was built, with the
  kernels of those days; their sheets hold what was seen. With a kernel of
  today's source, only `10` was booted, which does the steps 2 to 9 on its
  way. So a boot that **stops** at `2` to `9` with today's kernel, a model on
  the stick, is not tried. The kernel of this archive, started
  **without** `gpu\step.txt`, has not been on the board when this was written:
  that boot is tasks 5.6 and 7.4 of the OpenSpec change
  `release-v0-3-0-readiness-v1`.
- **On a PC, word for word, on 2026-12-31,** with an archive built on that PC
  and an image file in place of the stick: steps 1 and 2 on Linux and in
  Windows PowerShell; step 3 on Linux, with `sfdisk` and `mkfs.vfat` on the
  image file; step 6 with the download of the model; step 8 from a package
  file; step 9 with the build and both checks; `step.txt` written both ways.
  The files on that image were the ones the board's stick of 2026-12-31 holds,
  but for the report in `gpu\baseline`.
- **In an emulator (QEMU), from that image:** UEFI starts the kernel of the
  archive from it, with and without a screen, at each of the three stages. QEMU
  is no Orin, so that kernel stays inside UEFI there and reads neither the
  model nor `gpu\step.txt`: the emulator shows that the stick starts and
  nothing of what follows. With the kernel on the image replaced by the test
  build for QEMU, the model was read from it and its checksums were right, and
  Granite gave the recorded answer. Nothing in QEMU can use NVIDIA's firmware
  or the compiled GPU kernels.
- **Not tried by anyone:** the Windows steps on a real stick (File Explorer,
  `diskpart`, the copy from WSL, PuTTY; only the column heads of `Get-Volume`
  were read on a Windows PC); `orin-gpu-firmware.sh` run in L4T by
  itself (the board's files came through `orin-gpu-baseline.sh`, which calls
  it), and mounting the stick by hand there; installing CUDA and a C linker on
  a new PC; which socket and cable the serial console takes on a carrier other
  than the one at hand; and any other board, carrier or firmware version.

## What the screen shows

With a screen connected at power-on:

1. The firmware shows its own logo for a few seconds. We leave it alone.
2. The screen goes black, with a few lines of text.
3. The SmallAIOS picture: logo, version, the machine's name from the device
   tree, `starting`, and `Console continues on serial, 115200 8N1`.

4. Once the kernel has left UEFI, the fan runs and the timer ticks, it writes
   the live panel into the picture: status, uptime, temperature and fan, once a
   second, the same as in the serial heartbeat. Tried on
   an Orin NX for ten minutes on 2026-12-28; `STOPPED` and the refusals below
   only in QEMU.

| Panel | Meaning |
|---|---|
| Status `running` | The kernel runs and accepts work |
| Status `no work accepted` | It runs, but refuses work. The serial port says why |
| Status `STOPPED` | A fatal error. The report is on the serial port |
| Temperature `unknown` | The last reading failed or is too old |
| Fan `NOT TURNING` | Its speed signal shows no rotation |
| Fan `full, unchecked` | Told to run at full speed; nobody can read its speed signal, or nobody looks any more |
| `not monitored` | This kernel does not look after the board's cooling |

**Trust the uptime, not the word.** If it stands still, so does the kernel, or
it has been busy with one piece of work for a long time. If the status is still
`starting`, there is no live panel, and the picture says nothing about what came
after it. Either way, look at the serial heartbeat.

The serial port shows `>> [scrn] Clearing the screen` before the banner and
`>> [scrn] Drawing the picture` before step 3. If the boot stops at one of
them, the firmware did not come back from a graphics call. Step 3 ends with
one of these:

| Line | Meaning |
|---|---|
| `[scrn] SmallAIOS picture shown: 1280x1024 in 251 ms` | Drawn |
| `[scrn] No picture: the firmware offers no graphics (no screen?)` | Usually no screen was connected at power-on |
| `[scrn] No picture: cannot use a screen of …` | Smaller than 640x480, or a size that makes no sense |
| `[scrn] No picture: a graphics call failed, status=…` | The firmware refused; the note about the serial console and part of the rest may be there |
| `[scrn] No picture: drawing took too long` | Given up after 2 seconds |

The live panel needs display memory that the device tree and UEFI's graphics
service describe alike, that nothing else uses, and that is mapped uncached.
The serial port shows both descriptions, then `>> [scrn] First write to display
memory` and `[scrn] Live panel on, …`, or `[scrn] No live panel: …` with the
reason; then nothing was written. If the serial port ends at the `>>` line, the
first write hung the chip: build without `boot-screen` and report it.

The boot goes on in every case. Only a graphics call that never returns would
hold it up; the firmware offers no way to limit one, and it still runs the fan
at that point. If the kernel stays inside UEFI (see above), there is no
picture and the text goes on.

Tested on an Orin NX on 2026-12-28, with and without a screen. A wide monitor
may stretch the picture: the firmware chose 1280x1024 there. To build without it, leave out
`boot-screen` from the features in `just build-kernel-uefi`; that kernel does
not touch the display, and its text appears over the firmware's logo.

---

## Ask Granite a question

This needs a kernel built with `llm` and a model beside it on the stick. The
kernel reads the model through UEFI, checks it, leaves UEFI, and answers one
question on one CPU core. No Linux is involved. The first answer on a board
was on 2026-12-28: see `docs/benchmarks/granite-orin-bare-metal.md`.

1. **Build the kernel:** `just build-kernel-uefi-llm`. The result is
   `target/aarch64-unknown-uefi/release/smallaios-uefi.efi`.
2. **Get the model**, 0.7 GB, once:
   `scripts/make-model-dir.py 350m build/model`. It checks every file.
3. **Copy both to a FAT32 stick** of 1 GB or more. The kernel becomes
   `EFI/BOOT/BOOTAA64.EFI`, and the directory becomes `model` at the top.
4. **Write your question**, if you like, into `model/prompt.txt` with any text
   editor, as UTF-8. Without that file the kernel asks for the capital of
   France. The first 2,000 bytes are used, less if they make more than 512
   tokens. The screen shows letters outside ASCII as `?`; the model gets them
   as they are.
5. **Eject the stick, put it into the board, connect screen and serial, and
   plug in the power.** Stay with the board: the rules above apply.

What to expect: the logo, about 10 seconds for reading and checking the model,
the fan at full speed, then the live panel and below it the question, the
answer word by word, and its speed. Then the kernel idles until you pull the
plug. For another question, switch off, change `prompt.txt` and start again.

An answer ends after 128 tokens, so a long one stops in the middle. The 350M
model is small: it is often wrong, and this shows that it runs, not that it
is right. The same question always gets the same answer.

| On screen or serial | Meaning |
|---|---|
| `No model: …` or `No directory 'model' …` | What is wrong with the files. The kernel runs without a model |
| `prompt.txt: …; the usual question is asked` | The file is empty or not UTF-8 |
| `No answer: refused, …` | Too hot, or the temperature or the fan is not known |
| `Answer ended early: stopped, …` | The same, while it was working |
| `No answer: needs … MiB of heap, …` | The model is too large for this kernel |

---

## Prerequisites

### Hardware

- Jetson Orin family devkit. Tested on Orin NX 16 GB (P3767-0000 + P3768-0000 carrier, JetPack 6.2.1 / L4T R36.4.7).
- USB stick, ≥ 256 MB. The image we produce is fixed at 256 MB by default; the actual `.efi` is ~1.9 MB.
- USB-to-TTL serial cable connected to the J-class carrier's UART header. **The screen shows only a picture with a few facts** ([What the screen shows](#what-the-screen-shows)); everything the kernel has to say is on the serial port.
- A way to read the TTL on your build host: `picocom` or `screen` at **115200 8N1**.

### Build host

- Rust nightly (pinned in `rust-toolchain.toml`) — `rustup target add aarch64-unknown-uefi` is automatic on first build.
- `mtools` (provides `mformat`, `mcopy`):
  - macOS: `brew install mtools`
  - Debian/Ubuntu: `sudo apt install mtools`

### Orin UEFI configuration

Phase 2 boots from USB via the standard UEFI fallback path
(`EFI/BOOT/BOOTAA64.EFI`). Your Orin needs:

- **Secure Boot disabled**, OR our `.efi` enrolled as a trusted image.
  Easiest path is to disable Secure Boot in UEFI Setup before the first
  boot. NVIDIA's UEFI on JetPack 6.x ships with a test auth key by
  default (`I/TC: WARNING: Test UEFI variable auth key is being used !`
  appears in the boot log) — Secure Boot enforcement is off by default
  on dev images.
- **USB in the boot order**, OR pop the UEFI Boot Manager menu manually
  (see below).

You don't need to flash anything to the Orin's eMMC/NVMe — the L4T
install on internal storage is untouched. The USB stick is the boot
media; pull it out and reboot to return to L4T.

---

## One-shot quickstart (assuming all prerequisites)

On the build host (Mac shown; Linux is identical):

```bash
just build-jetson-usb-image
# → produces build/smallaios-jetson-usb.img (256 MB FAT32, contains
#   EFI/BOOT/BOOTAA64.EFI = the SmallAIOS UEFI .efi)

# Find your USB device. CONFIRM TWICE — dd to the wrong device will
# overwrite that device.
diskutil list   # macOS
lsblk           # Linux

# Replace /dev/diskN (macOS) or /dev/sdX (Linux) with your USB stick.
# macOS: unmount the stick first.
diskutil unmountDisk /dev/diskN
sudo dd if=build/smallaios-jetson-usb.img of=/dev/rdiskN bs=4m
# Linux:
sudo dd if=build/smallaios-jetson-usb.img of=/dev/sdX bs=4M status=progress conv=fdatasync
```

> ⚠️ **WARNING — `dd` is destructive.** It overwrites whatever's at the
> target. Confirm the device path *twice* before pressing return. On
> macOS, `/dev/rdiskN` (raw) is faster than `/dev/diskN`. On Linux,
> `bs=4M` and `conv=fdatasync` give a reasonable speed/safety balance.

Then:

1. Plug the stick into a USB-A port on the Orin's carrier.
2. Connect TTL serial to the carrier's UART header. Open a terminal:
   - macOS: `picocom -b 115200 /dev/cu.usbserial-XXX`
   - Linux: `picocom -b 115200 /dev/ttyUSB0`
   - To exit picocom: `Ctrl-A` then `Ctrl-X`.
3. Power-cycle the Orin. The UEFI firmware will walk the USB stick,
   find `EFI/BOOT/BOOTAA64.EFI`, and run it.
4. Watch the TTL terminal for the SmallAIOS banner.

If UEFI auto-boots into L4T before reaching the USB, see "Forcing the
UEFI boot menu" below.

---

## Expected serial output

Captured on an Orin NX 16 GB (firmware 36.4.7) on 2026-12-27:

```
========================================
  Hello, world from SmallAIOS on Tegra234
========================================
[boot] DTB at 0x000000046799D000
[boot] EFI memory map: 12 conventional region(s)
[uart] TCU mailbox @ 0xC168000: console no longer uses UEFI
[boot] Console continues on serial only (115200 8N1)
[boot] Calling ExitBootServices
[boot] UEFI boot services exited: 12 conventional region(s)
[el1] DAIF on entry=0x3C0
[el1] 1 state: HCR=0x88000000 SCTLR=0x30C5183D TCR=0x80853510 TTBR0=0x4723DC000 MAIR=0xFFBB4400 VBAR=0x46B8C0800
[el1]   CNTHCTL=0x3 CNTVOFF=0x0 CPTR=0x32FF MDCR=0x6 CNTFRQ=0x1DCD650 SCTLR_EL1=0x30D00800
[el1]   MIDR=0x410FD421 MPIDR=0x81000000 PFR0=0x1100000011111112 PFR1=0x10 MMFR0=0x101125 MMFR1=0x10212122
[el1] 2 interrupt controller, from EL2
[el1]    GICD va=0xF400000 par=0xF400B00 ok
[el1]    GICR va=0xF440000 par=0xF440B00 ok
[el1]    GICR+64K va=0xF450000 par=0xF450B00 ok
>> [el1] 2a reading the distributor
[el1]    GICD_CTLR=0x10 TYPER=0x79041E IIDR=0x300443B
>> [el1] 2b reading the redistributor
[el1]    GICR_TYPER=0x20
>> [el1] 2c trying the timer interrupts
[el1]    wanted=0x48000000 ours=0x48000000
>> [el1] 3a walking the page tables, read only
[el1]    63 tables, 17706 leaves, 12909 to change
>> [el1] 3b patching them
[el1]    code va=0x45E428360 leaf=0x45E42878F
[el1]    vectors va=0x45E429800 leaf=0x45E42978F
[el1]    EL2 vectors va=0x45E428800 leaf=0x45E42878F
>> [el1] 4 programming EL2 controls and the EL1 regime
[el1]    HCR=0x30080000000 SCTLR_EL1=0x30D0180D TCR_EL1=0x580903510 VBAR_EL1=0x45E429800 VBAR_EL2=0x45E428800
>> [el1] 5 checking EL1's view
[el1]    code va=0x45E428360 par=0xFF0000045E428B80 ok
[el1]    vectors va=0x45E429800 par=0xFF0000045E429B80 ok
[el1]    device tree va=0x46799D000 par=0xFF0000046799DB80 ok
[el1]    stack va=0x4723FE5A0 par=0xFF000004723FEB80 ok
[el1]    data va=0x45E5FD8B2 par=0xFF0000045E5FDB80 ok
[el1]    heap va=0x81000000 par=0xFF00000081000B80 ok
[el1]    console va=0xC168000 par=0xC168B00 ok
[el1]    GICD va=0xF400000 par=0xF400B00 ok
[el1]    GICR va=0xF440000 par=0xF440B00 ok
[el1]    GICR+64K va=0xF450000 par=0xF450B00 ok
>> [el1] 6 eret
1
[el1] 7 running at EL1

========================================
  SmallAIOS 0.2.1
  Platform: Tegra234 (Jetson Orin)
========================================

[boot] Stage 1: Early initialization
[boot] BSS cleared, stack initialized
[boot] Running at EL1
[boot] Entered at EL2
[boot] Exception vectors at 0x45E429800
[boot] Exception vectors: system call and back ... ok
[boot] DTB address: 0x46799D000
[spec-exec-aarch64] CSV2=1 CSV3=1 profile=hardware-mitigated

[boot] Stage 2: Memory detection
[mem]  DTB parsed: 12 region(s), 15906 MiB usable RAM

[boot] Stage 2.5: Heap allocator
[heap] Initialized: 976 MiB

[boot] Stage 3: Interrupt controller
[irq]  1/5 distributor ... on
[irq]  2/5 redistributor ... awake, INTID 27 enabled
[irq]  3/5 CPU interface ... on
[irq]  4/5 virtual timer ... armed: counter 31250000 Hz, tick 1000 Hz, interval 31250
[irq]  5/5 first tick ... taken

========================================
  SmallAIOS 0.2.1 ready
========================================

[tick] heartbeat 1 ticks=1000 irqs=989 uptime_ms=1001 early=0 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=1989 uptime_ms=2001 early=0 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=2989 uptime_ms=3001 early=0 spurious=0 unexpected=0
```

Addresses vary from boot to boot. The lone `1` is the first thing printed
from EL1, written with a single store so that it appears even if nothing
after it works.

A line starting `>>` or ending in `...` is printed before the step it names.
If the boot stops, the last such line is the step that hung.

| Line | Meaning |
|------|---------|
| `[el1] Staying at EL2: reason=…` | A check before the move to EL1 failed. The kernel carries on at EL2 without a tick |
| `[el2] FATAL …` | Something trapped to EL2: a mistake in the move, or an `hvc` |
| `[exc] FATAL …` | A fault at EL1, with the syndrome and addresses |
| `[fan]  Full speed: …` | The fan's clock runs and its register took the setting. **It does not prove that the fan turns**: look at it |
| `[fan]  Not started: …` | What failed. The countdown follows |
| `[power] …` | The countdown, and why the board switches off |
| `[power] FAILED …`, `STILL ON` | The firmware did not switch the board off. Do it by hand |
| `[lost]` | The serial mailbox was full for a while and output is missing here |

After `ready` the kernel sleeps between timer interrupts and prints one
heartbeat a second. `docs/jetson-kvm-quickstart.md` explains the fields.
`irqs` trails `ticks` by a constant here (11), the periods that passed during
start-up before interrupts were let in.

The log above was taken before the kernel started the fan or used the screen.
The `[fan]` lines now follow `DTB address`. `>> [scrn] Clearing the screen` is
now the very first line, before the banner, and `>> [scrn] Drawing the picture`
with its result comes just before `Calling ExitBootServices`. To return to L4T,
power-cycle the Orin with the USB stick removed (UEFI falls through to
the eMMC/NVMe boot entry).

The exact memory size depends on your SKU — Orin Nano 8 GB will report
~7.5 GiB usable, Orin NX 16 GB ~15.5 GiB, AGX Orin 32 GB ~31 GiB.

---

## Forcing the UEFI boot menu

If the Orin auto-boots into L4T before the USB is selected, you need to
either change the UEFI boot order (UEFI Setup) or pop the boot menu
manually each time:

1. With TTL serial connected and `picocom` running, power-cycle.
2. Watch for the firmware banner: `Jetson System firmware version
   36.4.7…` followed by `ESC to enter Setup` / `F11 to enter Boot
   Manager Menu`.
3. Hammer **`F11`** repeatedly during the first few seconds. The Boot
   Manager menu appears.
4. Pick the USB entry (typically named after your stick label, e.g.
   `UEFI USB SanDisk Ultra`).
5. Press Enter. UEFI walks the stick's `EFI/BOOT/BOOTAA64.EFI`.

`Esc` (instead of `F11`) gets you into the Setup menu where you can
re-order boot devices permanently.

NVIDIA's UEFI on JetPack 6.x accepts both keypresses on the serial
console — no USB keyboard required.

---

## Recovery / unbricking

The USB-boot path is non-destructive: it only loads from the USB stick
into memory. **It does not modify NVRAM, eMMC, NVMe, or any
persistent state.** Pull the USB stick, power-cycle, you're back in
L4T.

The only persistent state Phase 2 *could* affect (in a future sub-PR)
would be UEFI boot variables, e.g. if we ran `efibootmgr` to add a
permanent boot entry. We don't currently do that, but if a future
session does, the unbricking path is:

1. Power-cycle without USB.
2. Boot the L4T install on internal storage as usual.
3. From L4T: `sudo efibootmgr -v` to inspect, `sudo efibootmgr -B
   -b XXXX` to delete the bad entry.

If even that fails (e.g. corrupted UEFI variables), the absolute
fallback is NVIDIA's SDK Manager + USB-recovery procedure: put the
Orin into recovery mode (hold REC, press POWER) and re-flash. See
[NVIDIA's Jetson Orin recovery
docs](https://docs.nvidia.com/jetson/archives/r36.4.7/DeveloperGuide/IN/QuickStart.html)
for the full procedure.

Phase 2 itself can't brick the box. But this section exists so the
recovery procedure is documented in one place if a future sub-PR lands
something more invasive.

---

## Troubleshooting

### UEFI never finds the USB / the stick boots into something else

- Verify the stick's filesystem: mount it on the build host and confirm
  `EFI/BOOT/BOOTAA64.EFI` exists. The path is case-sensitive on FAT32.
- Some sticks ship with vendor recovery partitions that confuse UEFI's
  fallback logic. `wipefs -a` the stick before `dd`-ing if you don't
  trust its prior state.
- On the Orin, enter UEFI Setup (Esc), confirm USB is in the boot
  order, and that the stick appears as a Boot Option.

### "Synchronous Exception at 0x000000045E…" or "Unhandled Exception in EL3"

You're seeing this from UEFI's exception handler. Most commonly means:

1. The kernel touched an address that is firewalled or not mapped. Many
   Tegra234 devices belong to another processor: UARTC at `0x0C28_0000`
   is the SPE's, for example, and the CPU must use the mailbox instead.
2. The DTB pointer is garbage (UEFI reported it at an unmapped address).
3. ABI mismatch on `efi_main`.

Capture the full register dump from the exception and open an issue —
the `elr_el3` (PC at exception) and `x8` (often the address being
accessed) tell us where the fault is.

### Kernel banner appears but stops after `Stage 2: Memory detection`

If `[mem]  DTB parsed: 0 region(s), 0 MiB usable RAM` shows up on a
firmware variant we haven't tested, the EFI memory-map harvest hasn't
populated regions. Check the `[boot] EFI memory map: N conventional
region(s)` breadcrumb for the count — if it's 0, the firmware's memory
map doesn't expose conventional memory the way ours does and we need a
different harvest strategy.

### Picocom shows control characters / garbled text

Set `picocom -b 115200 /dev/cu.usbserial-XXX` (don't pass `--echo` or
other flow-control flags). NVIDIA's UEFI emits 8N1 + standard ANSI;
picocom defaults handle that.

### macOS: `dd: No such file or directory: /dev/diskN`

Use `diskutil unmountDisk /dev/diskN` first, then `dd`. The `/dev/disk*`
nodes only exist while the disk is recognized; if the stick was just
plugged in and macOS is still mounting it, wait a moment.

---

## First look at the GPU: the visit sheet

For steps 0 to 2 of OpenSpec `orin-ga10b-compute-v1`: one attended visit of
about half an hour. The kernel switches the GPU's power on, reads who it is and
how it is set up, and leaves it idle. Nothing runs on the GPU, no firmware is
loaded, and the GPU does not touch memory. **It passed on an
Orin NX 16 GB with firmware 36.4.7 on 2026-12-28**: chip 17b, one GPC with four
TPCs, 41 °C for two minutes afterwards.

### Terms, before you start

- **The GPU firmware is NVIDIA's.** The files that the script below copies come
  under the licence of your own L4T release
  (`/usr/share/doc/nvidia-l4t-firmware` on the board). Keep them on your
  stick: do not pass them on, and do not commit them. Later steps also need
  NVIDIA's CUDA compiler, under the CUDA EULA.
- **Both licences disclaim use in critical systems.** Do not use this GPU
  kernel beside any more critical system. Flight control is one example, not
  the limit.
- The warning at the top of this page applies: stay with the board, with the
  power plug in reach.

### Bring

- The stick, the serial adapter, and a terminal that **writes a log file**:
  `picocom -b 115200 --logfile gpu-visit.log /dev/ttyUSB0`.
- For step 0: a screen and keyboard on the board, or a login over SSH.

### Prepare the stick on the PC

`$STICK` is where the stick is mounted. Copy the old kernel somewhere first if
you want it back.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
mkdir -p "$STICK/gpu"
cp scripts/orin-gpu-baseline.sh scripts/orin-gpu-firmware.sh \
   scripts/orin-gpu-firmware.list "$STICK/gpu/"
echo 2 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

`step.txt` is the switch. Without it, or with anything but a permitted number in
it, the GPU stays untouched. `0`: untouched. `1`: ask the power controller, read
no GPU register. `2`: all of this sheet. `3` to `8`: also the next ones, each with a sheet of its own below.

### Step 0, in L4T

Start L4T, plug the stick in, and mount it if that did not happen by itself.
Then, with the directory where it is mounted:

```bash
sudo bash /media/you/SMALLAIOS/gpu/orin-gpu-baseline.sh /media/you/SMALLAIOS
sudo umount /media/you/SMALLAIOS
```

It needs no network and changes nothing on the board. It writes a report to
`gpu/baseline` and eleven firmware files to `gpu/firmware`, on the stick only.
Good: it ends with `Done.`

- `NOT FOUND: …`: one fact is missing from the report. Go on.
- `ERROR: no firmware was copied`: a file differs from the ones we know, or is
  missing. Go on: steps 1 and 2 do not need them. Bring the report back.
- L4T does not start: leave step 0 out and note it.

### Steps 1 and 2, in SmallAIOS

Shut L4T down, start the log, and boot from the stick. **The first line about the
GPU comes early,** before `[boot] Calling ExitBootServices`:
`[gpu]  Step limit 2, from \gpu\step.txt`. The file was read. Any other text there
means that the GPU stays untouched, and says why. If there is no `[gpu]` line at
all before `Calling ExitBootServices`, the wrong kernel is on the stick.

The rest comes after the usual start-up, a few seconds later. If no `[gpu]` line
follows the step limit:

- Look for `[temp] …. Work is accepted` and heartbeats with `work=accepted`.
  The GPU work waits for them, 30 seconds at most, and then says
  `Not started, the GPU stays untouched:` and why.
- No heartbeats either: the start-up stopped. The last line says where. The GPU
  was not touched. Cut the power.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 1: look. Changes nothing` | Questions to the power controller only |
| `[gpu]  gpu node ok: 0x17000000, 16 MiB` | The device tree describes the GPU we expect |
| `[gpu]  window: …` | Whether UEFI had mapped the GPU's registers. Both answers are good |
| `[gpu]  power: …`, `[gpu]  clock …` | What was found. Any value is good; a refusal is only noted |
| `>> [gpu]  GPU power-up in 20 s. Cut the power now to stop.` | **The last chance to stop before the GPU is touched.** Check that the heartbeats go on, with `rotation=turning` and `work=accepted` |
| `[gpu]  GPU step 2: power and identify` | It begins, and takes at most about 3 seconds |
| `>> [gpu]  ask …`, `>> [gpu]  read 0x…`, `>> [gpu]  write 0x…` | What happens **next**. If the board stops, the last of these lines names the culprit. If that is `read 0x000000, identity`, suspect the GPU's reset first: the kernel neither asks for its state nor touches it |
| `[gpu]  chip 17b, …` | The GPU answered, and it is the right one |
| `[gpu]  secure …`, `gpcs off: …` | Its fuses |
| `[gpu]  clock GPC 0: set to … before switching it on`, then `on, …` | The clock was slowed down first. Whether it was off until then says step 1, in `clock GPC 0: enabled=…`: note both. `OLD ORDER` instead: the power controller takes a rate only for a clock that is on, so it ran at its preset 918 MHz for a moment. Note it down; the step goes on |
| `[gpu]  register ring up, …` | The way to its inner units works |
| `[gpu]  wpr1 …` | Memory that is protected for the GPU, and that it is apart from ours |
| `[gpu]  gpcs …, tpcs …` | How many units it has. `tpcs unknown: no answer` is a finding, not a failure |
| `[gpu]  GPU step 2 of 2 done` | **Passed** |
| `[gpu]  GPU step … FAILED: …` | It says why. The GPU is not touched again in this boot, and the kernel runs on. `no new work is accepted` means that the chip got too warm or its temperature unknown during the countdown: the GPU was not touched |

After `done` or `FAILED`, let it run for two more minutes. The heartbeats must go
on once a second with a normal temperature, about 35 to 45 °C. The GPU stays
powered until you switch the board off. Then switch off.

### When to cut the power

Pull the plug at once if

- nothing new appears for 10 seconds, neither a `[gpu]` line nor a heartbeat;
- the firmware reports an exception, for example `Unhandled Exception in EL3`;
- the fan stops, or the heartbeat says `rotation=stopped`;
- the heartbeat says `temp_c=unknown` for more than about 5 seconds;
- the temperature reaches 60 °C, or climbs steadily while the board is idle;
- you see, hear or smell anything unusual.

Cutting the power is safe at any line: nothing permanent is written to the
board. Do not wait for the board to switch itself off. This kernel does so when
the temperature stays unknown for 30 seconds, but only after it has asked for the
GPU's power, and that was tried only in QEMU. Before that request it only stops
work and stays on.

**Do not repeat a failed step 2.** Set `step.txt` to `0`, and bring back the
whole serial log and `gpu/baseline` from the stick. Then put the normal kernel
back, from `just build-kernel-uefi`: it contains none of the GPU code.

---

## Preparing the GPU: the visit sheet for step 3

For step 3 of OpenSpec `orin-ga10b-compute-v1`: one attended visit of about ten
minutes. Steps 1 and 2 run as before. Then the kernel resets the GPU's graphics
engine, gives the GPU three pages of memory, and writes 582 registers from a list
of NVIDIA's. No program runs on the GPU. **It passed on an
Orin NX 16 GB with firmware 36.4.7 on 2026-12-28.**

The terms of the first sheet apply, with one difference: this step **uses** one
of NVIDIA's firmware files. Its licence comes with your L4T release; it is for
your board, not to be passed on. It and this kernel must not be used beside any
more critical system.

**If the step fails after its first change, the board switches itself off. That is
intended.** Only a power cycle gives the GPU a known state. Everything it found is
on serial before that.

### Prepare the stick on the PC

It needs `gpu/firmware` from step 0 of the first visit. Without it, get the files
from NVIDIA's package `nvidia-l4t-firmware`, version 36.4.7, that you downloaded
yourself: `bash scripts/orin-gpu-firmware.sh FILE.deb "$STICK"`.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
ls "$STICK/gpu/firmware"     # NETC_img_prod_encrypted.bin must be there
echo 3 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

### Start

**Start from power off:** plug out for ten seconds, stick in, log running, plug
in. Do not come from a restart out of L4T: that leaves the GPU set up in a way
nobody has checked.

Before `Calling ExitBootServices` these must appear:

| Line | Meaning |
|---|---|
| `[gpu]  Step limit 3, from \gpu\step.txt` | The file was read |
| `>> [gpu]  Reading the firmware for steps up to 3 …`, `checksum right` | The one file is the one we know |
| `[gpu]  Memory for the GPU: 64 MiB at 0x…` | Set aside, with a guard band on each side |
| `…: step limit 2 instead of 3` | Something is missing; the line says what. Only steps 1 and 2 will run. Nothing is lost: put it right and start again |

Then steps 1 and 2 as on the first sheet, countdown included. New there: a line
`guard bands unchanged` after each step.

### Step 3

It should take about two seconds.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 3: prepare. …` | It begins. Up to `FIRST CHANGE` it only reads |
| `[gpu]  netlist ok: 49 regions, lists 133 + 370 + 75 + 4 = 582 writes` | The file has the right form and names only permitted registers |
| `[gpu]  device table: … rows, graphics engine 0 has reset number 12` | The chip agrees with what we know about its reset |
| `[gpu]  before: ring …, bus …, engines …, units …` | Error flags and switches as UEFI left them. Any value is good |
| `[gpu]  before: pages …, cache slices …` | The three pages before, and a count from three places. `NOTE: they should agree` is a finding, not a failure |
| `[gpu]  engine clocks: …` | Six numbers. Note them down: nobody has seen them on this board |
| `>> [gpu]  write 0x001140: record bus errors. FIRST CHANGE: …` | **From here on a failure switches the board off** |
| `[gpu]  flush page …: read back right` | The GPU took our three addresses |
| `>> [gpu]  reset the graphics engine and GPC 0, with …` | The riskiest moment. If it is the last line, the board stopped in the reset |
| `[gpu]  reset done in … us, engines …` | The graphics engine runs again |
| `>> [gpu]  read 0x40910c until FECS answers`, the same for `GPCCS` | The engine's two small processors, one line each |
| `[gpu]  after the reset: no error flag` | `NOTE: flags were set, and are cleared now` is a finding, too. See `NOT A CLEAN PASS` below |
| `>> [gpu]  list 48, from 0 of 133` and so on | One line for 16 writes, 39 in all. If the board stops, the last one says where |
| `[gpu]  list 48: 133 written, refused: no` | For lists 48, 49, 50 and 51 |
| `[gpu]  ERROR FLAGS: …`, `[gpu]  … refused 0x…: list …, entry …` | The GPU refused a write. The other lists still follow, then the step fails. There may have been more than the one it names |
| `[gpu]  memory cleared after … us and … us, idle after … us` | Times nobody knows yet |
| `[gpu]  in all 582 writes from the lists, refused: no` | |
| `[gpu]  guard bands unchanged` | Nothing was written beside the GPU's memory |
| `[gpu]  NOTE: NOT A CLEAN PASS. The ring had a fault …` | The register ring reported a fault of its own up to the reset. It was cleared and did not come back, so the step goes on to `done`. Somebody has to look at it before step 4: with a limit of 4 the kernel refuses that step in this boot and switches the board off |
| `[gpu]  GPU step 3 of 3 done` | **Passed**, unless the line above is there |
| `[gpu]  GPU step 3 of 3 FAILED: …`, then `The board runs on` | It failed before the first change. The GPU is as after step 2 |
| `[gpu]  GPU step 3 of 3 FAILED: …`, then `The board switches itself off. This is intended` | It failed after it. The power goes off within a few seconds |
| `… FAILED: a guard band has changed …`, then `[power] Switching off: …` | Something wrote beside the GPU's memory. The board switches off here as well, without the two sentences above |
| `PANIC` or `[exc] FATAL`, then `[power] Switching off: a fatal error after the GPU was changed` | The kernel itself crashed. The power goes off at once |
| `PANIC` or `[exc] FATAL`, then `Switch off by hand` | It crashed before the first change. The board stays on: pull the plug |

After `done`, let it run for two more minutes. The graphics engine is now on and
idle, which it was not on the first visit, so watch `temp_c`: it should settle
at about 35 to 50 °C. Then switch off.

### When to cut the power

The list of the first sheet applies, and:

- If the line `This is intended` appeared and the board is still on after ten
  seconds, or `[power] STILL ON` appears, pull the plug.
- If the last line begins with `>>` and nothing follows for ten seconds, the chip
  has stopped. Note that line, then pull the plug.

Cutting the power is safe at any line. Nothing permanent is written to the board.

**Do not repeat a failed step 3.** Set `step.txt` to `0` and bring back the whole
serial log. The log may name single registers; it holds nothing else from
NVIDIA's file.

---

## NVIDIA's signed loader: the visit sheet for step 4

For step 4 of OpenSpec `orin-ga10b-compute-v1`: one attended visit of about ten
minutes. Steps 1 to 3 run as before. Then the kernel starts the first closed
program on this board: NVIDIA's signed loader, called ACR. It copies three more
signed programs into the protected memory and checks them. We start none of
those; whether the loader starts the one for the PMU is not known, and the line
`PMU after ACR` is there to show it. **It passed
on an Orin NX 16 GB with firmware 36.4.7 on 2026-12-29.**

The terms of the first sheet apply in full: **this step runs NVIDIA's firmware.**
It is your own copy, unmodified, under the licence of your L4T release, and not
to be passed on. It and this kernel must not be used beside any more critical
system. The kernel repeats this right before the start.

**Every failure in this step switches the board off. That is intended.** The
loader is started once in a boot and never again: a second try would only blur
what the first one found.

> **If the board does not go off after a failure in step 4, or `[power] STILL ON`
> appears, cut the power at once.** Do not wait and do not read on: the closed
> program may still be running and knows addresses in memory. The log is on the
> PC already.

### Prepare the stick on the PC

It needs all eleven files in `gpu/firmware`, from step 0 of the first visit or
from the package, as on the sheet for step 3.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
ls "$STICK/gpu/firmware" | wc -l     # 11
echo 4 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

### Start

**A real cold start: ten seconds without power,** then stick in, log running,
plug in. Not a restart, not out of L4T, and also not right after a step 4 that
passed: the loader does not run twice without that.

Before `Calling ExitBootServices` these must appear:

| Line | Meaning |
|---|---|
| `[gpu]  Step limit 4, from \gpu\step.txt` | The file was read |
| `>> [gpu]  Reading the firmware for steps up to 4 …`, then eleven times `checksum right` | The files are the ones we know |
| `…: step limit 2 instead of 4` | A file is missing or another one; the line names it. Only steps 1 and 2 will run. Put it right and start again |

Then steps 1 to 3 as on their sheets.

### Step 4

It should take about two seconds.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 4: NVIDIA's signed loader (ACR), started once. …` | It begins. Up to `write 0x070000` it only reads |
| `[gpu]  GSP: RISC-V core 0x…` | The processor for the loader is there |
| `[gpu]  PMU: reset 0x0, state …`, `[gpu]  PMU: core …` | The loader needs the PMU. We only look at it. Note the three lines about PMU and GSP: nobody has seen them on this board |
| `… FAILED: the PMU is in reset or does not answer …` | The loader was **not** started. An important finding, not a mistake of yours |
| `… FAILED: … step 3 was not a clean pass …` | The loader was **not** started. See `NOT A CLEAN PASS` on the sheet for step 3; bring back the log |
| `… FAILED: … the PMU's core was started already …` | Not a cold start, most likely. Ten seconds without power, then once more |
| `[gpu]  10 files ok. Image 266496 bytes at 0x…, checksum begins …` | What the loader will read was built and checked. If `wpr1` began at `0x47d000000` in step 2, the checksum begins with `7eaf98d54b34910e` |
| `>> [gpu]  write 0x070000 twice: memory flush` | The first change of this step |
| `>> [gpu]  reset the GSP with 0x1103c0 …`, `[gpu]  GSP state: … after … us` | A few error answers are normal here |
| `[gpu]  GSP: … bytes for code, … for data …` | Note them down |
| `>> [gpu]  write ACR's code …`, `data`, `manifest` | The loader goes into the GSP's own memory |
| `[gpu]  ACR is in the GSP, no write was refused` | |
| `[gpu]  NVIDIA's signed GPU firmware runs next, …` | The terms, once per boot |
| `>> [gpu]  start ACR: write 0x111388. From here closed code runs on the GPU` | **The riskiest moment.** The next line must come within about 5 seconds |
| `[gpu]  GSP boot ROM result: 0x3 after … us` | The chip accepts NVIDIA's signature. `… error answers …` in this line is no failure |
| `[gpu]  GSP core: 0x… after … us` | The loader has ended |
| `[gpu]  flags left by ACR: ring 0x0 0x0, bus 0x0` | Another number is a finding: a register the loader could not reach. The line after it names the register |
| `[gpu]  ACR has stopped: mailboxes 0x0 0x2 …` | The first number is the result: 0 is good. Note both |
| `[gpu]  PMU after ACR: core …, boot ROM …, state …` | Note all three. Good, and seen on our board: core `0x10`, boot ROM `0x0`. The state goes from `0x1b733` to `0x1a733`, and that means nothing |
| `[gpu]  NOTE: THE PMU IS NOT AS BEFORE. …` | A finding, not a failure: NVIDIA's program for the PMU may be running. **Cut the power as soon as `done` is there** |
| `[gpu]  0x110600 GSP memory access: …`, five lines | How the loader reached memory. Any value is good; note them down |
| `[gpu]  our copy of the image is unchanged` | `NOTE: the states in our copy …` and `NOTE: our copy has changed …` are findings, not failures |
| `[gpu]  the 4 MiB behind the image are unchanged`, `[gpu]  guard bands unchanged` | It wrote nothing where we looked and it should not have |
| `[gpu]  GPU step 4 of 4 done` | **Passed** |
| `[gpu]  Step 4 has failed: …` | The reason. Then follow about 40 lines `0x… name: value`, a report for the next attempt |
| `[gpu]  guards and image NOT KNOWN: …` | The GPU did not write its cache to memory. No pass, whatever stood before |
| `[gpu]  GPU step 4 of 4 FAILED: …`, then `The board switches itself off. This is intended` | The power goes off within a few seconds |
| `[gpu]  If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE` | The last line of a failure. Do what it says |

After `done`, and only without `THE PMU IS NOT AS BEFORE`, let it run for two
more minutes. `temp_c` should behave as after step 3. Then switch off, and leave
the power off for ten seconds.

### When to cut the power

The list of the first sheet applies, and:

- **At once** if the board stays on after a failure, or `[power] STILL ON` appears.
- As soon as `done` appears, if `THE PMU IS NOT AS BEFORE` stood before it.
- If nothing new appears for ten seconds, neither a `[gpu]` line nor a heartbeat,
  also after `start ACR`. Note the last line.

Cutting the power is safe at any line. Nothing permanent is written to the board.

**Do not repeat a failed step 4.** Set `step.txt` to `0` and bring back the whole
serial log. It holds registers, sizes and a checksum, and nothing out of
NVIDIA's files.

---

## NVIDIA's programs for the PMU, FECS and GPCCS: the visit sheet for step 5

For step 5 of OpenSpec `orin-ga10b-compute-v1`: one attended visit of about ten
minutes. Steps 1 to 4 run as before. Then the kernel starts the three programs
that the loader has put into the protected memory: first the one for the PMU,
which loads the other two, then those for GPCCS and FECS, the two processors that
manage the graphics engine. FECS must then answer a question. **It passed on our
board on 2026-12-29.**

The terms of the first sheet apply in full: **this step runs NVIDIA's firmware,**
your own copy, unmodified, under the licence of your L4T release, and not to be
passed on. It and this kernel must not be used beside any more critical system.

**What is new: after a pass the programs go on running.** Nothing can stop them
but the power. So the kernel watches them for two minutes and then asks you to
cut the power. Do not restart the board without that.

**Every failure switches the board off. That is intended.** The PMU is started
once in a boot and never again.

> **If the board does not go off after a failure, or `[power] STILL ON` appears,
> cut the power at once.** Do not wait and do not read on: closed programs are
> running and know addresses in memory. The log is on the PC already.

### Prepare the stick on the PC

The same eleven files as for step 4, and a new kernel.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
ls "$STICK/gpu/firmware" | wc -l     # 11
echo 5 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

### Start

**A real cold start: ten seconds without power,** then stick in, log running,
plug in. Stay at the board, with the plug in reach, until the power is off.

Before `Calling ExitBootServices`: `Step limit 5`, then eleven times
`checksum right`. With `step limit 2 instead of 5` a file is missing or another
one; put it right and start again. Then steps 1 to 4 as on their sheets.

### Step 5

It should take a few seconds, ten at most.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 5: NVIDIA's signed programs …` | It begins. At first it only reads |
| `[gpu]  clocks: GPC 0 … Hz, GPUSYS … Hz, memory … Hz` | As before: 306000000 for GPC 0. Comes again at the end and in the watch |
| `[gpu]  PMU: reset 0x0, state …, core 0x10, boot ROM 0x0, …` | The PMU as the loader left it. `NOTE: the PMU is open before its start …` is a finding, not a failure |
| `[gpu]  GPC 0: PES 0x3 with TPCs … and …, units …` | How the four TPCs are wired. **Note both numbers:** nobody has seen them on this board. Another layout than two and two ends the step |
| `>> [gpu]  read and write 0x17e2b4 …` and the like | The first changes of this step: settings of cache and memory unit. `NOTE: not as wanted. Going on` is a finding |
| `[gpu]  memory for the PMU: … All checked in memory` | What the program will get |
| `>> [gpu]  write the PMU's mailboxes …` | It is told where |
| `>> [gpu]  start the PMU: write 0x10b388. From here its closed program runs until the power goes off` | **The riskiest moment** |
| `[gpu]  PMU boot ROM result: 0x3 after … us` | The chip accepts NVIDIA's signature |
| `[gpu]  PMU state: … after … us` | The program has opened the PMU. `… error answers …` in these two lines is no failure |
| `>> [gpu]  look after the PMU: its interrupts …, its log …, its messages …` | From here on the kernel serves the PMU in every wait. **If the board stops and the last line is this one or `PMU says`, one of the registers in this line is the suspect** |
| `[gpu]  PMU says: …` | What the program writes into its log, about five lines on other boards. Any text is good; it may come late and between other lines |
| `[gpu]  the PMU's program is there: …` | Its first message. **The PMU runs** |
| `[gpu]  TPCs 0 to 3 are at the places …: read back right` | Note the four numbers |
| `>> [gpu]  … give the PMU the command "set region"`, then `"load"` | The only two that it ever gets |
| `[gpu]  "set region" came back: …`, the same for `"load"` | The commands with their results |
| `[gpu]  FECS: core …, signed mark 0xaf88 …` | Other boards show `0xaf88`. Another number is a finding |
| `>> [gpu]  start GPCCS with 0x41a130, …, start FECS with 0x409130: two more closed programs` | |
| `[gpu]  FECS, ready: there after … us` | Both run |
| `[gpu]  FECS says: the image of a context has 0x… bytes` | FECS answers. Other boards say about `0x7d500`; note yours. This is the proof we want |
| `[gpu]  NOTE: the PMU was closed when we asked it …` | Harmless, and may come up to three times |
| `[gpu]  guard bands unchanged`, `[gpu]  GPU step 5 of 5 done` | **Passed.** Leave the power on |
| `[gpu]  Now the GPU is watched for 120 s. Do not cut the power yet` | Three lines every ten seconds, and heartbeats as always |
| `>> [gpu]  read FECS and GPCCS, 0x409100, …`, then twice `[gpu]  at the start of the watch: …` | **Note the core values of FECS and GPCCS.** Both were `0x60` right after the start on 2026-12-29; `0x10` would mean halted. `NOTE: … does not answer … Not asked again` is a finding, not a failure |
| `[gpu]  watched for … of 120 s: guard bands and the 4 MiB behind unchanged` | Good. Before each look the GPU's cache is written to memory |
| `[gpu]  NOTE: CHANGED IN THE WATCH: … reads …, and … before` | **Note the time.** FECS or GPCCS is not as it was. Nobody knows yet what is normal, so this is a finding and no failure, also with `IT HAS HALTED`. The board goes on |
| `[gpu]  at the end of the watch: …` | The same values once more |
| `[gpu]  DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW …` | **Do it.** The line comes again every ten seconds; the board stays cooled until then |
| `[gpu]  NVIDIA's programs must stop, and only the power stops them: …` | After `DONE`: the chip got too hot, or its temperature is unknown. The board switches itself off at once, and `[power] Switching off: … while NVIDIA's programs still run on the GPU` says why. The step itself has passed |
| `[gpu]  Step 5 has failed …: …` | How far it came, and the reason. Then a long report, up to about 100 lines |
| `[gpu]  GPU step 5 of 5 FAILED: …`, or `The watch after GPU step 5 FAILED: …` | The board switches itself off within a few seconds. After a failure of the watch the step itself has passed: `GPU step 5 of 5 done` stands above |
| `… for 3000 ms the PMU was closed or gave only error answers …` | Only in the watch: the PMU let nobody look at it for three seconds. It may have crashed, or it may rest that way when it has nothing to do: nobody knows yet. Bring back the log |
| `[gpu]  If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE` | The last line of a failure. Do what it says |

`temp_c` should behave as after step 4, some degrees above it at most.

### When to cut the power

The list of the first sheet applies, and:

- **When `CUT THE POWER NOW` appears.** Leave it off for ten seconds.
- **At once** if the board stays on after a failure, or `[power] STILL ON` appears.
- If nothing new appears for ten seconds, neither a `[gpu]` line nor a heartbeat,
  also after `start the PMU`. Note the last line.
- If `temp_c` climbs steadily during the watch.

Cutting the power is safe at any line. Nothing permanent is written to the board.

**Do not repeat a failed step 5.** Set `step.txt` to `0` and bring back the whole
serial log. It holds registers, addresses, what the program wrote into its log,
and a few bytes of its messages; nothing out of NVIDIA's files.

---

## The first copy: the visit sheet for step 6

For step 6 of OpenSpec `orin-ga10b-compute-v1`. Steps 1 to 5 run as before. Then
one of the GPU's own copy engines copies 64 KiB from one place in our memory to
another. It is the first time that the GPU itself follows our commands. **All
three cases passed on an Orin NX on 2026-12-29.**

There are three questions, and **each needs a boot of its own from a cold start,**
about eight minutes each:

| Boot | `copy.txt` | Question | Go on if |
|---|---|---|---|
| 1 | no file, or `1` | Does it copy at all? | it **passed** |
| 2 | `2` | Does the GPU see what is only in the CPU's caches? | it passed, with any of the answers |
| 3 | `3` | Can it read memory above `0x280000000`? | |

**If boot 1 fails, there is no boot 2 or 3.** The owner looks at the log first.

The terms of the sheets for steps 4 and 5 apply in full: NVIDIA's firmware runs,
your own copy, unmodified, under the licence of your L4T release. It and this
kernel must not be used beside any more critical system.

**After a pass NVIDIA's programs go on running, as after step 5:** the kernel
watches for two minutes and then asks for the power to be cut. **Every failure
switches the board off,** after a report of about 100 lines. There is one copy in
a boot and never a second.

> **If the board does not go off after a failure, or `[power] STILL ON` appears,
> cut the power at once.** The log is on the PC already.

### Prepare the stick on the PC

The same eleven files as for step 5, and a new kernel.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
ls "$STICK/gpu/firmware" | wc -l     # 11
echo 6 > "$STICK/gpu/step.txt"
rm -f "$STICK/gpu/copy.txt" "$STICK/gpu/launch.txt" "$STICK/gpu/probe.txt"
sync && umount "$STICK"
```

For boot 2: `echo 2 > "$STICK/gpu/copy.txt"`; for boot 3: `echo 3 > …`.
`launch.txt` stays away, unless the owner asks for the second form of the command
after a failure in stage B: then `echo 2 > "$STICK/gpu/launch.txt"`.

**The probe, for the last boot of the visit:** `echo 1 > "$STICK/gpu/probe.txt"`.
After a pass and the watch the kernel then reads 140 registers once each, to learn
which of those that step 7 needs answer on this board. It only reads, and step 6
has passed whatever it finds. The first boot of case 1 does without it. Any other
content than `0` or `1` means no probe, with a `NOTE`, and step 6 runs all the
same.

### Start

**A real cold start: ten seconds without power,** then stick in, log running,
plug in. Stay at the board, with the plug in reach, until the power is off.

Before `Calling ExitBootServices` there must be: `Step limit 6`, eleven times
`checksum right`, `Memory for the GPU: 64 MiB …`, and

- `Step 6 will be: case …; launch form …`. **Compare it with what you want.** If it
  is not that, cut the power before `GPU power-up in 1 s`.
- in boot 3 also `High memory for the GPU: 0x… to 0x…`.
- with the probe, at the end of the first of these lines, `After a pass and the
  watch: the probe`.

With `step limit 5 instead of 6` step 6 does not start: one of the two files says
something else than it may, or there is no high memory. The line says which. The
board then does steps 1 to 5 as on their sheets; put it right and start again.

### Step 6

It should take about one second, ten at most.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 6: the first copy, 64 KiB, once: case …` | It begins. At first it only reads |
| `[gpu]  device table: … rows`, then `[gpu]  device type …` | The GPU's engines. Type 19 is a copy engine. **Seen for the first time on this board** |
| `[gpu]  taken: copy engine …, reset number …, runlist at 0x…` | The one it will use |
| `>> [gpu]  read the runlist of this engine, from 0x…` | **None of these registers has been read on our board before.** If the board stops here, this line names the place |
| `[gpu]  copy engine …, doorbell number …, PBDMA …, channel 1 at 0x…` | Note it |
| about 15 lines `[gpu]  0x… name: value` | How everything was before. Any value is good to know |
| `[gpu]  NOTE: … does not answer, it reads 0xbad… Not asked again` | A finding, not a failure |
| `[gpu]  NOTE: … gave … error answers before a good one`, `NOTE: … written to 0x… all the same`, `ERROR FLAGS: …` | The same |
| `[gpu]  NOTE: this runlist's channel table is at a place that we did not expect …` | A finding: note the number of `channel 1 at 0x…` |
| `[gpu]  NOTE: events of the second PBDMA, which gets nothing of ours: …` | A finding |
| `… FAILED: … is not empty`, `… in use already`, `no copy engine that this step can use …` | It ended before its first change; the board switches off all the same |
| `>> [gpu]  write 0x000600: all copy engines into reset and out of it …` | **The first change of this step** |
| `[gpu]  0x104028 parts of the copy engines: …` | Note it |
| `[gpu]  cleared: …` | Events that were there before. `the engine is in reset, or was` is expected here |
| `[gpu]  NOTE: an old memory fault, cleared: …` | A finding |
| `[gpu]  memory for the channel: …`, 12 lines; `… All checked in memory` | What the GPU will read, checked by a second reader |
| `>> [gpu]  write 0x070000: memory flush. Then twice …` | It forgets old page tables |
| `>> [gpu]  submit the runlist: write 0x… From here the GPU knows the channel` | **From here on the GPU acts on our memory** |
| `[gpu]  the GPU has taken the list after … us` | |
| `>> [gpu]  ring the doorbell 0xbb0090. Stage A: only leave a mark` | |
| `[gpu]  mark A is there after … us …` | **The channel works.** Note the time |
| `>> [gpu]  ring the doorbell 0xbb0090. Stage B: copy, then leave a mark` | **The riskiest moment:** the first copy |
| `[gpu]  mark B is there after … us. The target then: all 65536 bytes are right` | The copy is there. Note the time |
| `>> [gpu]  disable the channel …, and take it off …`, `the channel is off after … us` | |
| `[gpu]  NOTE: the chip has written to the method buffer …` | A finding |
| `[gpu]  the 4 MiB behind the channel's memory are unchanged` | It wrote nothing where it should not have |
| `[gpu]  NOTE: AN ERROR WITHOUT AN EVENT, look at it before the next boot: …` | It may pass all the same. **No boot 2 or 3 before the owner has seen it** |
| `[gpu]  times: …` | Note them |
| `[gpu]  THE COPY WORKS. Case 1: 65536 bytes are right` | **Passed** |
| `[gpu]  THE COPY WORKS. Case 2: …` | Passed, with one of three answers: `Cleaning is needed, and stays`, the same with a number of lines, or `NOT DECIDED`. **Note which** |
| `[gpu]  THE COPY WORKS. Case 3: high memory works …` | Passed |
| `[gpu]  guard bands unchanged`, `[gpu]  GPU step 6 of 6 done` | **Leave the power on** |
| `[gpu]  Now the GPU is watched for 120 s. Do not cut the power yet` | As after step 5, with the same lines |
| `[gpu]  Now the probe: which registers of step 7 answer? …` | Only with `probe.txt`, and it takes a few seconds. **Leave the power on.** Step 6 has passed already |
| `>> [gpu]  probe, group 1, the chip: read 0x022430 …` up to group 9 | The registers that it reads next, eight at most. If the board stops here, this line names them: cut the power, and keep the log |
| `[gpu]  probe 0x… name: value`, or `… NO ANSWER` | **What we want to know.** Both are good results |
| `[gpu]  ERROR FLAGS: …` and the lines after it | Left by a register that did not answer, and cleared |
| `[gpu]  The probe is done: 140 registers read, … gave an error answer` | 132 if the chip does not say where the graphics PBDMA is |
| `[gpu]  NOTE: the probe ended early, …` | A finding, not a failure. The lines before it still count |
| `[gpu]  DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW …` | **Do it.** It comes again every ten seconds |
| `[gpu]  Step 6 has failed …: …` | How far it came, and the reason. Then the report |
| `[gpu]  the target: …` | After a failure: whether anything was copied |
| `>> [gpu]  one try to stop the channel …`, `[gpu]  stopped after … us: …` | The end of the report |
| `[gpu]  GPU step 6 of 6 FAILED: …`, `The board switches itself off. This is intended` | The power goes off within a few seconds |
| `[gpu]  If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE` | The last line of a failure. Do what it says |

`temp_c` should behave as after step 5: 33 to 38 °C there.

### Where it may stop

Registers that nobody has read on this board may stop the board itself: then
nothing new comes, not even a heartbeat, and the last `>>` line names the place.
**Wait ten seconds, note that line, cut the power.** The most likely ones first:

| Last line | What it touches |
|---|---|
| `>> [gpu]  write 0x001714: where BAR2's instance block is` | BAR2. No step before has touched it |
| `>> [gpu]  read the runlist of this engine, from 0x…` | The runlist, its PBDMA and the channel's table |
| `>> [gpu]  write 0x000600: …`, then `>> [gpu]  read the copy engine, 0x104028 and from 0x…` | The copy engine right after its reset |
| `>> [gpu]  write 0xc00700, 0xc00428, and clear old events …` | The first writes to the runlist |
| `>> [gpu]  submit the runlist …`, `>> [gpu]  enable the channel …` | The GPU reads our structures |
| `>> [gpu]  ring the doorbell …. Stage A` or `Stage B` | The GPU fetches commands, or copies |
| `>> [gpu]  disable the channel …`, `>> [gpu]  submit an empty runlist …` | The channel is taken off |
| After a failure: `>> [gpu]  read …` | A register of the report. The reason stands above it, in `Step 6 has failed` |

`>> [gpu]  read the fences 0x1221fc and 0x1241fc, then the error flags` comes in
between, after a register that did not answer. The `NOTE` before it has the name.

### What a failure points to

For the owner, after the visit. The first line that fits counts, and only one
thing changes between two runs.

| Seen | Most likely | Next |
|---|---|---|
| Ends while it only looked | This module differs from what other boards showed | Compare the printed value, then widen the rule |
| `0x000600` not as written | Something else holds the engine | No write; find out what |
| No mark A, `the engine is in reset, or was` | Reset number | Compare it with the device table above |
| No mark A, `read 0 entries`, no event | Doorbell, or the runlist was not accepted | The permits at + 0x300 and the runlist's state; then row 2 of the table in design decision 20 |
| No mark A, `a wrong group` or `no valid signature` | Runlist or instance block | Bytes against `sources.md` |
| No mark A, a memory fault | Page tables | Its kind and address say which |
| Mark A, then `without a valid context` | Subchannel, or the method buffer | Bit 10 of the runlist's configuration, in the report |
| Mark A, then a launch error, or no mark B and no event | The command | **`launch.txt` = 2** |
| The same, and `0x104100 copy engine of this part: …` never shows the number of the engine that was taken | No part of the copy engines works for ours | The map, before any second form. Without an answer there it says nothing |
| Mark A, then `a method that is privileged` | The channel's rights | A new decision, not a quick change |
| Mark B, and the copy is complete only later | The command's end | `launch.txt` = 2 |
| Mark B, wrong data | Addresses or line lengths | The first bytes of the target |
| Something beside our memory changed | Ours, or the chip's | **No further run** before the cause is known |
| Only the stop fails | Its order | **Step 7 needs it** |
| The stop fails with `channel 1 … had a fault` | The channel had a fault that nothing else reported | The report's PBDMA and copy engine |

### When to cut the power

The list of the first sheet applies, and:

- **When `CUT THE POWER NOW` appears.** Leave it off for ten seconds, also between
  two boots.
- **At once** if the board stays on after a failure, or `[power] STILL ON` appears.
- If nothing new appears for ten seconds, neither a `[gpu]` line nor a heartbeat.
  Note the last line.
- If `temp_c` climbs steadily during the watch.

Cutting the power is safe at any line. Nothing permanent is written to the board.

**Do not repeat a failed step 6.** Set `step.txt` to `0` and bring back the whole
serial log. It holds registers, addresses and a few words of our own pattern, and
nothing out of NVIDIA's files.

---

## The compute context: the visit sheet for step 7

For step 7 of OpenSpec `orin-ga10b-compute-v1`. Steps 1 to 6 run as before, with
the usual copy. Then the kernel sets up the graphics engine, lets NVIDIA's FECS
make the first context, and gives a copy of it to a channel. The channel selects
the compute class and leaves two marks. **No kernel runs on the GPU in this
step.**

**It passed on an Orin NX on 2026-12-30.** Use an image from after 2026-12-29: older
ones stop at the device table, because they expect only one graphics engine.

**One boot, from a cold start,** about nine minutes. No second one before the owner
has read the log.

The terms of the sheets for steps 4 and 5 apply in full: NVIDIA's firmware runs,
your own copy, unmodified, under the licence of your L4T release. It and this
kernel must not be used beside any more critical system.

**After a pass NVIDIA's programs go on running, as after step 5:** the kernel
watches for two minutes and then asks for the power to be cut. **Every failure
switches the board off,** after a report of about 200 lines, which takes up to
half a minute.

> **If the board does not go off after a failure, or `[power] STILL ON` appears,
> cut the power at once.** The log is on the PC already.

### Prepare the stick on the PC

The same eleven files as for steps 5 and 6, and a new kernel.

```bash
just build-kernel-uefi-gpu
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
ls "$STICK/gpu/firmware" | wc -l     # 11
echo 7 > "$STICK/gpu/step.txt"
rm -f "$STICK/gpu/copy.txt" "$STICK/gpu/launch.txt" "$STICK/gpu/probe.txt"
sync && umount "$STICK"
```

**The three small files must be gone.** With `copy.txt` = 2 or 3 step 7 does not
run, and `probe.txt` does nothing.

### Start

**A real cold start: ten seconds without power,** then stick in, log running,
plug in. Stay at the board, with the plug in reach, until the power is off.

Before `Calling ExitBootServices` there must be: `Step limit 7`, eleven times
`checksum right`, `Memory for the GPU: 64 MiB …`, and `Step 6 will be: case 1, low
memory; launch form 1 …`. Another line there says that step 7 will not run. Nothing
is lost then, only the earlier steps would run.

| Line | What is wrong on the stick |
|---|---|
| `… step limit 6 instead of 7` | `copy.txt` asks for case 2 or 3. Remove it |
| `… step limit 5 instead of 7` | `copy.txt` or `launch.txt` cannot be read, or says something that it may not. Remove both |
| `… step limit 2 instead of 7` | A firmware file is missing or is not the right one, or there was no room in memory. The line begins with its name. Copy the eleven files again, as on the sheet for step 5 |

Cut the power, put the files right and start again. That is safe at any line.

Up to `GPU step 6 of 7 done` everything is as on the sheets before. There is no
watch between steps 6 and 7.

### Step 7

It should take one to five seconds, ten at most: it prints about 160 lines.

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 7: a compute context, and a channel with it on the graphics engine …` | It begins. At first it only reads |
| about 60 lines `[gpu]  0x… name: value` | How everything was before. Any value is good to know |
| `[gpu]  the debug pages of step 3 for the GPCs: 0x… 0x…` | The same two numbers as in step 3 |
| `[gpu]  taken: graphics engine 0, runlist at 0xc00000` | The engine that it will use. The board has a second one, number 1 with runlist `0xc00c00`, which stays in reset. **The first run ended right before this line** |
| `[gpu]  0x001714 BAR2's instance block: 0xb0…` | Nobody has seen this value at this point yet: **note it** |
| `[gpu]  NOTE: … does not answer …`, `NOTE: … gave … error answers before a good one`, `NOTE: not as in step 5. It runs` | A finding, not a failure |
| `[gpu]  NOTE: … reads 0x…, wanted 0x… in the bits 0x…. Going on` | A setting does not read back as it was written. A finding: **note the line** |
| `… FAILED: … does not answer`, `… it is not 0 any more`, `… is not empty`, `an engine on the graphics engine's runlist is in reset …`, `debug page … after a write, wanted …` | It ended before its first change of this step; the board switches off all the same |
| `>> [gpu]  write 0x400614, … The first change of this step` | **The first change** |
| `[gpu]  memory for the context: …All checked in memory` | What FECS and the engine will use, checked by a second reader |
| `>> [gpu]  write 0x404170, 0x409614 and 0x41a614: reset the engine's context state …` | |
| `>> [gpu]  write 0x409800, … ask FECS to bind the first context` | **From here on FECS has an address of ours** |
| `[gpu]  FECS was asked to bind the first context: done after … us` | Note the time |
| `>> [gpu]  write list 5 of the netlist, 561 entries`, and later lists 4, 28, 34 and 7 | **The riskiest part.** The engine gets its first state |
| `[gpu]  list … is written after … us` | Note the times |
| `[gpu]  the first image before it is saved: … words of its head are other ones …` | Note the number |
| `>> [gpu]  … ask FECS to save the first context` | FECS writes half a megabyte to our memory |
| `[gpu]  FECS has saved the first image: all five marks are there` | **The context is made** |
| `[gpu]  NOTE: FECS has written behind the size that it gave …` | A finding |
| `[gpu]  the channel has its copy of the image. All checked in memory` | |
| `[gpu]  before: 0x… …: 0x80000000` | Error words that were there before. Not an error |
| `>> [gpu]  submit the runlist: write 0xc00088 …`, `enable the channel …` | The GPU knows the channel |
| `[gpu]  mark C1 is there after … us …` | **The channel runs:** the host has read its commands. Nothing is said about the compute class yet |
| `[gpu]  mark C2 is there after … us …` | **The compute class was selected,** and the engine was idle afterwards |
| `[gpu]  NOTE: still busy … us after mark C2 …` | A finding. The mark counts |
| `[gpu]  NOTE: in the instance block of … the bit for the kind of its saved state is set …` | A finding |
| `[gpu]  the channel is off after … us` | |
| `[gpu]  the memory of step 6 is as it was`, `the context's memory is as it must be …` | Note how many words of the channel's own image changed |
| `[gpu]  times: …`, two lines | Note them |
| `[gpu]  THE COMPUTE CONTEXT WORKS: both marks are there. Error words not seen: …` | **Passed.** Note the number |
| `[gpu]  guard bands unchanged`, `[gpu]  GPU step 7 of 7 done` | **Leave the power on** |
| `[gpu]  Now the GPU is watched for 120 s. Do not cut the power yet` | As after step 5. Only FECS's ready word may end in other digits than there, for example `0x7d511` instead of `0x7d500` |
| `[gpu]  DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW …` | **Do it.** It comes again every ten seconds |
| `[gpu]  Step 7 has failed …: …` | How far it came, and the reason. Then the report |
| `[gpu]  it was writing list …, entry …` | **Note both** |
| `[gpu]  GPU step 7 of 7 FAILED: …`, `The board switches itself off. This is intended` | The power goes off within a few seconds |
| `[gpu]  If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE` | The last line of a failure. Do what it says |

`temp_c` should behave as after step 6, where 38.3 °C was the highest.

### Where it may stop

If nothing new comes, not even a heartbeat, the last `>>` line names the place.
**Wait ten seconds, note that line, cut the power.** The most likely ones:

| Last line | What it touches |
|---|---|
| `>> [gpu]  write 0x400614, …`, `write which units there are …` | First writes to the graphics engine since step 3 |
| `>> [gpu]  write 0x404170, 0x409614 and 0x41a614: …` | The reset of the engine's context state |
| `>> [gpu]  … ask FECS to bind` or `to save` | FECS works on our memory |
| `>> [gpu]  write list …` | The engine takes its first state |
| `>> [gpu]  ring the doorbell …. Commands C1` or `C2` | FECS loads the channel's copy of the context |

### What a failure points to

For the owner, after the visit. The first line that fits counts, and only one
thing changes between two runs.

| Seen | Most likely | Next |
|---|---|---|
| Ends while it only looked | A register that answered to the probe does not now, or a value is not as expected | Which one; whether the step needs it |
| `the device table: …` | The table is not the one of 2026-12-29 | The devices that step 6 printed |
| `an engine on the graphics engine's runlist is in reset` | Step 6 has not left all copy engines out of reset | `0x000600` at the look, and what step 6 wrote there |
| `debug page for … after a write` | Something has changed step 3's pages in the memory unit | Which value; NVIDIA's two programs that ran since. **No further run** before the cause is known |
| Refused write in or after list 5 | A register that the CPU may not write | Which address the report shows; nothing else. **There may be none:** the ring keeps an address, but the bus only sets its flag (`bus 0x4`, both ring words 0). Then the list and the entry count, and the refused write is that one or one before it in the same list |
| FECS refuses the bind | Instance block, header or tables | FECS's error word; the memory fault in the report |
| Hangs early in list 4 | A buffer of the engine | The 34 settings; then one kind of page less |
| Hangs late in list 4, or in 28 or 34 | Something of the set-up is missing | The settings that NVIDIA's driver makes and we left out |
| FECS does not save, or marks are missing | Size or header of the image | The size that FECS told; its error word |
| No mark C1, `the engine is in reset, or was` | The runlist's other engines | `0x000600` in the log |
| No mark C1, no event | The runlist, the doorbell, or the channel's tables: the class is not asked for yet | The runlist's state; the current context in the report |
| Mark C1, no C2, no event | The context was not loaded, or the engine hangs | The current context (`0x409b00`), FECS's words and the engine's status in the report |
| Mark C1, no C2, class error | The compute class | The method and its value in the report |
| Mark C1, no C2, a memory fault | The channel's tables | Its kind and address say which |
| Something beside our memory changed | Ours, or the chip's | **No further run** before the cause is known |
| Both marks, only the stop fails | Its order | Not needed for the first kernel |

### When to cut the power

The list of the sheet for step 6 applies. Cutting the power is safe at any line.
Nothing permanent is written to the board.

**Do not repeat a failed step 7.** Set `step.txt` to `0` and bring back the whole
serial log. It holds registers, addresses, and list and entry numbers, and nothing
out of NVIDIA's files.

---

## Our first kernels: the visit sheet for step 8

For step 8 of OpenSpec `orin-ga10b-compute-v1`. On the channel of step 7 the
kernel starts programs of our own on the GPU: `vector_add` once, then 100 times,
then `write_last` 100 times. After each launch it compares all 1024 results with
its own. **It passed on an Orin NX on
2026-12-30.**

**One visit, two boots, each from a cold start.** The first has step limit 7 and
the sheet above. The second has step limit 8, and it needs a go.

The terms of the sheets for steps 4 and 5 apply in full. **A person stays at the
board all the time,** with the plug in reach.

> **A kernel that hangs cannot be stopped.** The kernel tries once to take the
> channel off and then switches the board off. If the board does not go off, or
> `[power] STILL ON` appears, **cut the power at once.**

### Prepare the stick on the PC

The same eleven files as before, the new kernel, and two small files of our own,
made on this PC. They are not in the repository and must not be passed on.

```bash
just build-kernel-uefi-gpu
just gpu-kernels
cp build/smallaios-gpu.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
cp build/gpu-kernels/kernels-sm_87.cubin \
   build/gpu-kernels/kernels-sm_87.manifest "$STICK/gpu/"
ls "$STICK/gpu/firmware" | wc -l     # 11
echo 7 > "$STICK/gpu/step.txt"
rm -f "$STICK/gpu/copy.txt" "$STICK/gpu/launch.txt" "$STICK/gpu/probe.txt"
sync && umount "$STICK"
```

`sm_87`, not `sm_86`: that one is for the PC's GPU.

Then let the kernel's own parser read the image on the PC. A refusal costs a minute
here and a visit at the board:

```bash
ORIN_GPU_KERNELS="$PWD/build/gpu-kernels" cargo test -p smallaios-arch-nvidia \
  --features tegra234 -- --ignored the_image_of_this_pc
```

### Boot 1: step limit 7

By the sheet above. When the board asks for it, cut the power.

**Then the log is read, before anything else.** Boot 2 needs all of these:

- `GPU step 7 of 7 done`, and the watch to its end.
- `THE COMPUTE CONTEXT WORKS … Error words not seen: 0`, and no line `NOTE: SM warp
  error …` or `NOTE: SM global error … does not answer`. Step 8 would pass without
  these words, but nobody would see an error that leaves the results alone.
- No `NOTE:` that nobody can explain.
- The person who reads the log says "go". **No answer means no boot 2.**

### Boot 2: step limit 8

On the PC, or on any machine that can write the stick:

```bash
echo 8 > "$STICK/gpu/step.txt"
sync && umount "$STICK"
```

**Ten seconds without power,** then stick in, log running, plug in.

Before `Calling ExitBootServices` there must be `Step limit 8` and `Our kernels: …
checksum and shape right`. Another line there says that step 8 will not run. Nothing
is lost then, only the earlier steps would run.

| Line | What is wrong on the stick |
|---|---|
| `… step limit 7 instead of 8` | One of the two files of our kernels is missing or is not the right one. The line before says what |
| `… step limit 6 instead of 8` | `copy.txt` asks for case 2 or 3. Remove it |
| `… step limit 5 instead of 8` | `copy.txt` or `launch.txt` cannot be read, or says something that it may not. Remove both |
| `… step limit 2 instead of 8` | A firmware file is missing or is not the right one, or there was no room in memory. The line begins with its name |

Cut the power, put the files right and start again. That is safe at any line.

Up to `mark C2 is there` everything is as in boot 1. C1 still means only that the
channel runs, and C2 that the compute class was selected. Then:

| Line | Meaning |
|---|---|
| `[gpu]  GPU step 7 of 8 done. Its channel stays for step 8 …` | |
| `[gpu]  GPU step 8: our first kernels, 201 launches, one at a time …` | It begins |
| `>> [gpu]  ring the doorbell 0xbb0090 for launch 1 of 201 …` | **The first program of ours on this GPU** |
| `[gpu]  vector_add, the first time: 1 of 1 right. From doorbell to mark … us …` | **It has computed.** Note the time |
| `>> [gpu]  ring the doorbell for vector_add, launches 1 to 25 of 100`, and so on | A line for every 25 launches |
| `[gpu]  vector_add, 100 times: 100 of 100 right …` | Note the times |
| `[gpu]  write_last did 1000 rounds in at most … us. The next ones do more …` | Note the time. It is mostly the time between two looks, about 100 us |
| `[gpu]  write_last, the 99 long ones: 99 of 99 right …` | Note the times. **The mean should be near 20000 us.** The least is much shorter, 1 to 2 ms, because the first ones only find the pace |
| `[gpu]  the last write_last did … rounds` | Note it. About 2 million are expected at 306 MHz, by calculation |
| `[gpu]  NOTE: in the mean they took less than 5000 us longer …` | A finding, not a failure, and nothing to do at the board. All results are right, but the check for a report that comes too early was weak |
| `[gpu]  the clock in their reports: …` | Note both |
| `[gpu]  NOTE: still busy … us after the last mark …` | A finding, not a failure. The marks and the results count |
| `[gpu]  NOTE: … SM warp error …`, `NOTE: … SM global error …` | Only bits that name no error, or an old error. A new one ends the step |
| `[gpu]  NOTE: … descriptors have changed after their launch, in these words: …`, `NOTE: first in launch …: word … was …, now …` | A finding, not a failure. **Note the words and both values** |
| `[gpu]  NOTE: … gave an error answer, and then a good one`, with 0x120058, 0x12005c or 0x001100. Can also come in steps 5 to 7 | A finding, not a failure |
| `[gpu]  the channel is off after … us`, and the lines of the last look | As in boot 1 |
| `[gpu]  OUR KERNELS RUN ON THE GPU: 201 of 201 launches right, all results compared …` | **Passed** |
| `[gpu]  guard bands unchanged`, `[gpu]  GPU step 8 of 8 done` | **Leave the power on** |
| `[gpu]  Now the GPU is watched for 120 s. Do not cut the power yet` | As before |
| `[gpu]  DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW …` | **Do it** |
| `[gpu]  these results are not right. Looking whether they still come` | The step has failed. The reason follows within a second |
| `[gpu]  Step 8 has failed …: …` | Which part, which launch, and the reason. Then the report |
| `[gpu]  the last launch is number … of 201. Its mark: …`, `its first results …` | **Note them** |
| `[gpu]  its doorbell was not rung …`, `it was still under way when the step ended for another reason` | Then mark and results of that launch say nothing |
| `[gpu]  GPU step 8 of 8 FAILED: …` | The power goes off within a few seconds |

Step 8 should take three to ten seconds, 30 at most: the 99 long launches alone take
about two and a half, and it prints about 45 lines. `temp_c` should rise by a few
degrees at most.

### What a failure points to

The first line that fits counts, and only one thing changes between two runs.
`Step 7 has failed …` can come here, too: then the table on its sheet counts.

| Seen | Most likely | Next |
|---|---|---|
| A refused write (`flags left by step 8` are not 0) | The doorbell or a flush | The address that the report shows. There may be none, as on the sheet for step 7. Then the last `>>` line and the number of the launch count |
| `its mark did not come`, and an SM warp error | Its text says what: an address, a register, an instruction | The parameters, the tables, or the number of registers |
| `its mark did not come`, no error, the engine busy | The settings for shared memory in the launch descriptor | One of them |
| `its mark is there, and no result` | The kernel's constant bank, or it was never started | The offsets of its parameters |
| `… of 1024 results are wrong` | Which numbers: a block of 256 is one group of threads | The first number and both values |
| `the kernel ended after its report` | The wait for the kernel's end | The order of the report |
| `its results were right at first and are not any more` | Another launch, or a cache written late | Which place |
| `the memory beside the results changed`, `the launch's …` | A wrong address, or the chip's own use | **No further run** before the cause is known |
| `no new work is accepted`, `told to stop` | The temperature or the fan | Its reason |
| Only the stop fails | As in step 7 | Not needed for the kernels |

**Do not repeat a failed step 8.** Set `step.txt` to `0` and bring back the whole
serial log.

---

## Matrix products: the visit sheet for step 9

For step 9 of OpenSpec `orin-ga10b-compute-v1`. After the 201 launches of step 8,
on the same channel, the kernel multiplies matrices of Granite's sizes with
vectors, 41 times, and compares every result with its own. The numbers are made
up; no model is needed. **All three cases passed on an Orin NX on 2026-12-30.** In QEMU it ran with at
most 512 rows. The full sizes, up to 6272 rows in 49 blocks, have run in the
simulator of the tests and on the PC's GPU, which is another chip.

**There are three cases,** one in a boot, each from a cold start. This sheet is
about case 1. Cases 2 and 3 are at its end, and may come only after it has passed.

**It needs a go.** The terms of the
sheets for steps 4, 5 and 8 apply in full: a person stays at the board all the
time with the plug in reach, and a kernel that hangs cannot be stopped.

**The supply** gives 19 V and 2.34 A. About 24 W are expected, by calculation, and
33 W if the power controller raises the memory's rate by itself. **Both figures come
from measurements of another board; ours was never measured.** If you have a
wattmeter for the wall, note idle and highest. If the board goes dark or starts
again under load, suspect the supply, cut the power and do not repeat it.

### Prepare the stick on the PC

As on the sheet for step 8, with the new kernel and **both new files of our
compiled kernels**, and:

```bash
echo 9 > "$STICK/gpu/step.txt"
rm -f "$STICK/gpu/copy.txt" "$STICK/gpu/launch.txt" \
   "$STICK/gpu/probe.txt" "$STICK/gpu/matrix.txt"
sync && umount "$STICK"
```

Run the parser of the kernel over the image first, as there.

### The boot

**Ten seconds without power,** then stick in, log running, plug in. Before
`Calling ExitBootServices` there must be all three:

- `Step limit 9`
- `Our kernels: … 6 in it, checksum and shape right`
- `Step 9 will be: case 1, matrix products of made-up numbers`

| Line | What is wrong on the stick |
|---|---|
| `… step limit 8 instead of 9` | The files of our kernels are those of step 8, or there is a `matrix.txt` that does not say 1, 2 or 3. The line before says what |
| `… step limit 7 instead of 9`, or 6, 5, 2 | As on the sheet for step 8 |

Cut the power, put it right and start again. That is safe at any line.

Up to the end of step 8 everything is as on its sheet. Then:

| Line | Meaning |
|---|---|
| `[gpu]  OUR KERNELS RUN ON THE GPU: 201 of 201 …`, `GPU step 8 of 9 done. Its channel stays for step 9 …` | |
| `[gpu]  GPU step 9: matrix products, 41 launches …` | It begins |
| `[gpu]  made-up weights and 4 vectors: written in … us, and the CPU's answers in … us …` | Up to a few seconds. Note them, and **the longest time between two looks after the PMU if it is above 100000 us**. It is no failure |
| `[gpu]  clocks: GPC 0 306000000 Hz, … memory 204000000 Hz` | Comes after every part. **Note a memory rate other than 204000000.** It is no failure |
| `>> [gpu]  ring the doorbell for product 1 of 41 …` | The first matrix product on this GPU |
| `[gpu]  the first product: 1 of 1 right …` | **It has computed** |
| `[gpu]  256x1024: … GB/s of weights …`, and the same for the four other shapes | **Note the GB/s of 6272x1024.** At most about 6.5 are possible at 204 MHz |
| `[gpu]  …: bits equal to the CPU's in … of …` | All of them are expected |
| `[gpu]  NOTE: launch …: BITS DIFFER from the CPU's in … rows …` | The answer is near enough, and somebody must find out why it differs. Nothing to do at the board |
| `[gpu]  THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41 …` | **Passed** |
| `[gpu]  GPU step 9 of 9 done`, `Now the GPU is watched for 120 s` | **Leave the power on** |
| `[gpu]  DONE. … CUT THE POWER NOW …` | **Do it** |
| `[gpu]  Step 9 has failed …: …` | Which part, which launch, and the reason. Then the report |
| `[gpu]  … rows are wrong, in … blocks`, `row …: …, wanted …`, `all of them are the right ones for vector …` | **Note them** |
| `[gpu]  these results are not right. Looking whether they still come` | The step has failed. It looks for about a third of a second |
| `[gpu]  THEY CAME LATE: after … ms more all of them are right`, or `after … ms more still not right: …` | **Note which of the two.** They are different faults |
| `[gpu]  GPU step 9 of 9 FAILED: …` | The power goes off within a few seconds. `STILL ON`: cut it at once |

Step 9 should take two to five seconds, 20 at most. `temp_c` should rise by a few
degrees at most.

**This is the end of case 1.** If the bits differ, or 6272x1024 has less than
1 GB/s, everything else waits until the log was read.

### Case 2: a minute of launches

Only after `THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41`, and only
if somebody has said that this visit goes on. Cut the power as told, then on the PC:

```bash
echo 2 > "$STICK/gpu/matrix.txt"
sync && umount "$STICK"
```

**Ten seconds without power,** then as before. New is that memory of launches is
used again and that the GPU works for a minute. **It is the longest load so
far:** watch `temp_c` and listen to the fan. If there is a wattmeter, note its highest
value. If the board goes dark, do not repeat the run.

On 2026-12-30 the memory's rate went from 204 to 2133 MHz by itself under this load,
and back afterwards. The minute ended after 48 s then, and after 46 s on 2027-01-01,
because 120000 launches were the most. Since then 240000 are, so it lasts 60 s by
the clock, with about 156000 launches at that speed.

| Line | Meaning |
|---|---|
| `[gpu]  Step 9 will be: case 2, the same and then a minute of Granite's launches` | Must be there before `Calling ExitBootServices` |
| Everything of case 1 | As there |
| `>> [gpu]  ring the doorbell for 60 s …` | The minute begins |
| `[gpu]  the minute: … of … right …`, `… launches of the minute, whole tokens: …`, `clocks: …` | Every 5 s. **Note a memory rate that changes** |
| `[gpu]  the minute: … launches in … ms …` | **Note the GB/s,** and what a launch takes beside its kernel |
| `[gpu]  the 184 matrix products of a token, … times: the kernels … us in the mean …` | **The number this boot is for.** On 2026-12-30: 28370 us for the kernels and 73122 us with everything between them, with the memory at 2133 MHz. At 204 MHz about 147000 and 210000 to 245000 us, by the times of case 1. Another number is no failure: **note it** |
| `[gpu]  THE MATRIX PRODUCT IS RIGHT: N of N, bits equal in N of N …` | **Passed,** if all the numbers are the same |
| `[gpu]  in the minute: token …, launch … of its 184, vector … at place … …` | Only after a failure. **Note it** |

`no new work is accepted: the chip is too hot` ends the step as a failure and
switches the board off. That is intended, and says that this load is too much.

### Case 3: weights in high memory

Only after case 2 has passed with all bits equal. On the PC as above, with
`echo 3`. New are 675 MiB of high memory and their page tables.

| Line | Meaning |
|---|---|
| `[gpu]  Step 9 will be: case 3, matrix products with weights in high memory` | Must be there before `Calling ExitBootServices` |
| `[gpu]  Weights in high memory: 0x… to 0x…, guards included` | The first number must be at least 0x280000000 |
| `high memory for the weights: …`, `step 9 is left out: step limit 8 instead of 9` | UEFI has no such memory. **Cut the power; there is nothing to gain.** Bring back the log |
| `[gpu]  707788800 bytes of made-up weights in high memory … written and read again in … ms` | Before step 1. One to a few seconds without another line |
| `[gpu]  the tables also show the window … Nobody could look after the PMU for … us …` | In step 7. **Note it if it is above 100000 us** |
| `>> [gpu]  ring the doorbell for 45 matrices of 7680x1024 in high memory …` | It goes on for some seconds without a line, but with heartbeats |
| `[gpu]  7680x1024: 45 times, … GB/s of weights …` | **Note it** next to that of 6272x1024 |
| `[gpu]  the weights in high memory are as they were written, looked at in … ms` | After the stop |
| `[gpu]  THE MATRIX PRODUCT IS RIGHT: 46 of 46, bits equal in 46 of 46 …` | **Passed** |
| `[gpu]  the CPU's answers for it are no longer kept: it was compared and right` | Only after a failure. The step ended while the CPU worked for the next matrix, so the results of the last launch are not the reason |

`No GPU step is done: …` before step 1 leaves the GPU alone, and the board runs on.
Cut the power and bring back the log.

### What a failure points to

| Seen | Most likely | Next |
|---|---|---|
| `THEY CAME LATE`, `the kernel ended after its report` | The computation is right. The mark came before the kernel's end, or the results left a cache after it | The order of the report and the flushes. How many ms, and how many rows |
| `its mark is there, and no result`, also after the later looks | The kernel's constant bank, or it was never started | The offsets of its parameters, as on the sheet for step 8 |
| Few rows wrong, in one block | One group of threads, or its place | The first row and both values |
| All rows wrong, and they fit another vector | Old memory seen by the GPU | The caches at the start of a launch |
| All rows wrong, and nothing fits | The layout, or the parameters | The same shape on the PC's GPU |
| `its mark did not come` | As on the sheet for step 8 | The shape and the number of blocks |
| `the memory beside the products changed` | A wrong address | **No further run** before the cause is known |
| Case 2 only, and `right ones for vector …` or `its mark is 0x5a0…, wanted …`, or `its mark did not come` | Old memory of a place or of an entry of the ring that was used before | The place, the entry, and how many launches were right before. Launch 249 is the first in a used place, 511 the first behind the wrap of the ring |
| Case 3 only, `a MiB of the weights in high memory changed` | Somebody has written there. The GPU may not | **No further run** before the cause is known |
| Case 3 only, wrong results or a fault | The page tables of the window | The first matrix that is wrong, and the fault's address |
| `it took longer than … ms` | The CPU's own work, or a very slow memory | The times in the log |

**Do not repeat a failed step 9.** Set `step.txt` to `0` and bring back the whole
serial log.

---

## Granite with the GPU: the visit sheet for step 10

For step 10 of OpenSpec `orin-ga10b-compute-v1`. IBM Granite 4.0 350M answers "What
is the capital of France?" in one boot first on the CPU, as on 2026-12-28, then with
every product with a weight matrix worked out by the GPU, whose time is taken, and
then once more in the same way, while the CPU compares every product.

**It has run on the board twice, and passed on 2026-12-31:** 7400 of 7400 products of
the second pass with the CPU's bits, 8.49 tokens/s for the answer, the CPU alone 6.08.
The prompt was slower with the GPU: 10.66 tokens/s, the CPU alone 12.39.
See `docs/benchmarks/granite-orin-ga10b.md`. On 2026-12-30 the first
token's 169 products had the CPU's bits, and the timed answer was right: 8.22 tokens/s,
the CPU alone 6.12. The second pass ended after 1312 of 7400 products, all with equal
bits, at launch 9265: `its mark is 0x5a082400, wanted 0x5a082431`. That was a mistake in
our kernel and no fault of the GPU: the CPU read the mark byte by byte while the GPU
wrote it. **Use an image that was built with tasks 9.2e and 9.2f of the change in it:** an older
one can fail in the same way at any launch. Compare its SHA-256 on the stick with the one
of the build. Step 10 has passed only when the second pass was complete.

**It is a hybrid.** The GPU does the 169 matrix products of each token. Embedding,
norms, attention and the choice of each word stay on the CPU, and serial says so. If
the GPU fails at one product, the CPU does not step in: the answer ends there, a
report comes, and the board goes off.

**It needs a go.** What had to pass before, cases 2 and 3 of step 9 with all bits
equal, did so on 2026-12-30. The terms of the sheets for steps 4, 5, 8 and 9
apply in full: a person stays at the board all the time with the plug in reach, and a
kernel that hangs cannot be stopped.

### Prepare the stick on the PC

A stick of 1 GB or more. Everything that must be on it, and nothing else:

| File | From |
|---|---|
| `EFI/BOOT/BOOTAA64.EFI` | `build/smallaios-gpu-llm.efi`, **a new kernel**, 3.0 MB |
| `gpu/step.txt` | `10` |
| `gpu/kernels-sm_87.cubin`, `gpu/kernels-sm_87.manifest` | as for step 9 |
| `gpu/firmware/`, 11 files | as before |
| `model/config.json`, `model/tokenizer.json`, `model/model.safetensors`, `model/SHA256SUMS` | `scripts/make-model-dir.py 350m build/model`, 712 MB |

**No** `gpu/matrix.txt`, `gpu/copy.txt`, `gpu/launch.txt`, `gpu/probe.txt`, and **no**
`model/prompt.txt`: with another question there is no step 10. **A copy of the model
from an earlier visit may have one.**

```bash
just build-kernel-uefi-gpu-llm
cp build/smallaios-gpu-llm.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"
sha256sum build/smallaios-gpu-llm.efi "$STICK/EFI/BOOT/BOOTAA64.EFI"   # the same twice
cp build/gpu-kernels/kernels-sm_87.cubin \
   build/gpu-kernels/kernels-sm_87.manifest "$STICK/gpu/"
ls "$STICK/gpu/firmware" | wc -l     # 11
cp -r build/model/. "$STICK/model/"
(cd "$STICK/model" && sha256sum -c SHA256SUMS)
echo 10 > "$STICK/gpu/step.txt"
rm -f "$STICK/gpu/copy.txt" "$STICK/gpu/launch.txt" "$STICK/gpu/probe.txt" \
   "$STICK/gpu/matrix.txt" "$STICK/model/prompt.txt"
sync && umount "$STICK"
```

### The boot

**Ten seconds without power,** then stick in, log running, plug in. From leaving UEFI
to `CUT THE POWER NOW` it takes about 3 minutes (heartbeat 179 in both boots of
2026-12-31), two of them for the watch. If the
CPU's comparison is slow, it may be up to 7. Reading the model
takes about 8 seconds. Before `Calling ExitBootServices` there must be all of these:

- `Model in memory: 3 files`
- `Step limit 10`
- `Our kernels: … 6 in it, checksum and shape right`
- `Step 9 will be: case 1, matrix products of made-up numbers`
- `Weights in high memory: 0x… to 0x…, guards included`. The first number must be at
  least 0x280000000

| Line | What is wrong |
|---|---|
| `… step 10 is left out: step limit 9 instead of 10` | The line before says what: no high memory, a `matrix.txt`, or the kernel without a language model |
| `… step limit 8 instead of 10`, 7 or less | As on the sheets for steps 8 and 9 |

Cut the power, put it right and start again. That is safe at any line.

Then, with the times to expect:

| Line | Meaning |
|---|---|
| `[llm] \| The capital of France is Paris.` | The CPU's own answer, about 6 s after leaving UEFI. **Without it, cut the power** |
| `[gpu]  The CPU's answer is the recorded one. For the GPU: 169 weight matrices, 704643072 bytes …` | Must be there |
| `NOTE: the CPU's answer is not the recorded one …`, `NOTE: the model has given no answer …` | The boot goes on, and step 9 is the last one. **Cut the power before the countdown ends; there is nothing to gain** |
| `[gpu]  704643072 bytes of the model's weights in high memory … each found at its place, in … ms` | One to several seconds without another line. **Note the time** |
| `No GPU step is done: …` | The copy is not right. The GPU was left alone and the board runs on. Cut the power and bring back the log |
| `GPU power-up in 20 s …` | The last moment to stop without a consequence |
| Steps 1 to 9 as on their sheets | About 28 s with the countdown |
| `[gpu]  the tables also show the window … Nobody could look after the PMU for … us …` | In step 7. 10752 us in case 3 of step 9 |
| `[gpu]  GPU step 9 of 10 done. Its channel stays for step 10 …`, `GPU step 10: the model answers …` | It begins |
| `>> [gpu]  ring the doorbell for all products of one token …` | About a second: the CPU works out each product again |
| `[gpu]  the first token's products: 169 of 169 compared, all within the bound. BITS EQUAL TO THE CPU'S IN … OF 169 … ms` | **Note both numbers.** 169 are expected. **And the time:** the second pass takes about 34 times as long, plus some seconds |
| `[gpu]  one token, compared: … ms in all, …` | Launches and their times, right after each part |
| `[gpu]  NOTE: … RESULTS HAVE OTHER BITS …` | No failure. **No further boot** until somebody has explained it |
| `[gpu]  clocks: … memory … Hz` | After each part. **Note the memory's rate:** 204000000, or 2133000000 as in the minute of case 2. On 2026-12-30 it was 665600000 |
| `>> [gpu]  ring the doorbell for the answer …`, then `[llm] \|` and the words | The answer. The first word comes after 2 to 8 seconds |
| `[llm]  GPU answer tokens: [791, 6864, 315, 9822, 374, 12366, 13]` | The same as the CPU's |
| `[llm]  GPU for all matrix products, CPU for the rest: prompt … tokens/s; answer … tokens/s` | **The number this boot is for.** 4 to 5 tokens/s with the memory at 204 MHz, 8 to 15 at 2133. The CPU alone has 6. Slower is no failure. On 2026-12-30: 10.46 for the prompt and 8.22 for the answer; on 2026-12-31: 10.66 and 8.49 |
| `[llm]  Largest distance of a logit from the CPU's, after the prompt and after each step: …` | 8 numbers. **Note them.** 0.00004 to 0.00008 each in QEMU and on the PC. From 0.001 on a product of the answer may be wrong, although its words are right |
| `[gpu]  the answer is there: 7400 products in 7520 launches, and its words are the CPU's. Nobody has compared these products yet`, `[gpu]  the answer: … ms in all, …` | **The timed answer is complete.** These lines stay, whatever comes after them. **Note the second one** |
| `>> [gpu]  ring the doorbell for a second pass over the prompt and the answer …` | **About 16 to 19 seconds, by the pace of 2026-12-30, with little on serial but the heartbeat and, every 5 seconds, the clocks.** With the memory at 204 MHz some 5 more. 4 minutes at most, then the board ends it |
| `[gpu]  the second pass's products: 7400 of 7400 compared, all within the bound. BITS EQUAL TO THE CPU'S IN … OF 7400. The largest error is … ms` | **Note all of it.** 7400 with equal bits, and 0.083 as the largest error, are expected |
| `[gpu]  the weights in high memory are as they were written, looked at in … ms` | After the stop of the channel |
| `[gpu]  at most … us between two looks after the PMU`, `at most … us of them while the CPU worked for itself: between looks … after launch …` | **Note both.** The second one should be at most 35000, which is a long line on serial with a heartbeat. Above 35000 it is one of the CPU's operators, and the launch says about where; 87000 is the most known from the board. The first one also counts launches and the looks at all memory. A NOTE behind it is no failure. **After a failure of step 10 both lines are in the report, too** |
| `[gpu]  THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: 7400 products in 7520 launches for the answer, 169 in 184 for the token compared before, and 7400 in 7520 for the second pass …` | **Passed** |
| `[gpu]  THE CPU HAS COMPARED EVERY PRODUCT OF THE SECOND PASS: 7400 of 7400, all within the bound, 7400 with the CPU's bits …` | **As good as it gets** |
| `[gpu]  The answer's own products were not compared. Its logits have the same bits as the second pass's at all 8 positions. That speaks against any fault that changes a logit. A very small one can be rounded away before, and 171 products reach no logit at all. No logit is further than 0.0000… from the CPU's` | What is known of the timed answer. It belongs to the result |
| `[gpu]  NOTE: PRODUCTS WITH OTHER BITS …`, `[gpu]  NOTE: A LOGIT FURTHER THAN 0.001000 …` | Passed, but **no further boot** until somebody has explained it |
| `[gpu]  ON THE CPU: embedding, norms, …` | What the GPU did not do |
| `[gpu]  GPU step 10 of 10 done`, `Now the GPU is watched for 120 s` | **Leave the power on** |
| `[gpu]  DONE. … CUT THE POWER NOW …` | **Do it** |
| `[gpu]  the model has ended early, at or after the matrix …: …` | A failure, with the matrix at work. For a wrong product also the row and both values. **Note them** |
| `[gpu]  Step 10 has failed …: …`, then `for the model: … launches … have ended well …` | The reason, and which launch. Then the report |
| `[gpu]  GPU step 10 of 10 FAILED: …` | The power goes off within a few seconds. `STILL ON`: cut it at once |

Step 10 should take 20 to 35 seconds: at most 60 for the compared token and the
answer, and at most 240 for the second pass. The watch after it takes 120. In the minute of case 2 `temp_c`
rose by less than 5 degrees.

### What a failure points to

| Seen | Most likely | Next |
|---|---|---|
| `a product is outside its bound`, with one row | One wrong result, as in step 9 | The matrix, the row, both values |
| The same, with a matrix of which case 1 has had the shape, and all rows | The place of its weights in the window | The byte in the copy, in `for the model: …` |
| `… of … rows have no result` | Blocks that did not run, or results still in a cache | The first row, and whether they came late |
| `is infinite or no number` | Weights or a vector read from a wrong place | The matrix and the launch |
| `the second pass has other logits than the answer` | One of the two passes got other numbers from the same launch. The pass ends there, so fewer than 7400 products were compared, unless it was the last position. If all of these were within the bound with equal bits, it was the timed answer: old memory, or a result that came late | The line `the model has ended early …`: position, both values, the distance. **No further run** before the cause is known |
| A product outside its bound or a launch that fails, and only in the second pass | As in the answer. **For a product outside its bound it is not known whether the answer had the same fault:** nobody compared it there, and the logits of this position were not compared either. A hint are only the distances from the CPU in the line `Largest distance of a logit …`: 0.001 or more speaks for a fault in the answer, too. A launch that fails did not fail in the answer | The product, those distances, how long the GPU had waited before it, the temperature |
| `its mark is 0x…, wanted 0x5a08…`, and the report's `Its mark:` is right | On 2026-12-30 it was the CPU, which read the word in four pieces. In an image after that it is something new | Both values, the launch, the time. **No further run** before the cause is known |
| `its answer is not the CPU's`, and all products before were within the bound | A wrong product that nobody compared | The tokens. **No further run** before the cause is known |
| `its mark did not come`, `THEY CAME LATE`, `the memory beside the products changed` | As on the sheet for step 9. `The channel's page says it has read … entries` may be one too few, since the CPU and the chip write to the same line of memory: what the PBDMA's registers in the report say is right | As there |
| `something has failed on the CPU` | Not the GPU | The line `the model has ended early …` says what |
| `the answer's logits were not kept at every position` | Our program | The same line |
| `it counts other products than so many tokens need` | Our program | The numbers in the line `the model has ended early …` |
| `it took longer than 60000 ms`, or `240000` in the second pass | The CPU's work between the products | The times and the heartbeats, and the time of the first token's comparison |

**Do not repeat a failed step 10.** Set `step.txt` to `0` and bring back the whole
serial log.

---

## CI parity

Phase 2 doesn't yet have a CI gate that boots the .efi under emulation —
that's sub-PR 2h's job (advisory build + OVMF QEMU smoke). The CI build
of `smallaios-uefi.efi` (also sub-PR 2h) catches `aarch64-unknown-uefi`
target regressions. End-to-end "kernel reaches idle loop on real
hardware" is a manual test against this doc — the captured TTL output
above is the acceptance evidence.

---

## Rates and power: the stage file

For OpenSpec `orin-llm-speed-v1`. **`t0` ran on the board on 2027-01-01 and
passed. `t1` ran there on the same day and has not passed:** see
`docs/benchmarks/granite-orin-speed.md`. Everything else here is built and tested
on the PC and in QEMU only (`scripts/test-orin-rates.sh`). The visit sheets come
with the board tasks of that change.

A kernel built with `just build-kernel-uefi-rates-llm`
(`build/smallaios-rates-llm.efi`) looks for one more file on the stick,
`\gpu\stage.txt`, beside `\gpu\step.txt`. Without that file it does and says
what `build/smallaios-gpu-llm.efi` does. The file holds one line that names
one stage; lines that are empty or begin with `#` do not count, and two
stages in one file mean that neither runs.

| Line | What the kernel does | Offered |
|---|---|---|
| `t0` | Asks the power controller for rates, tables, limits, alarms and the cut-off temperature, reads the working core's rate number and its two counters, and reads the two pin registers of the power sensor's bus. With step 2 or more in `step.txt` the GPU's step 2 also reads the two masks of units that are switched off. It changes nothing | always |
| `t1` | Reads the module's power sensor (INA3221 at address 0x40 behind the I2C controller at 0x0c240000) from then on, at least four times a second, and prints `VDD_IN` once a second and beside each answer. To reach it, it asks for clock 49 to be switched on and resets the bus controller as Linux's driver does. It writes no register of the sensor and no pin register, and it ends by itself if the pins are not set for the bus, if the clock would give a bus faster than 360 kHz, or if the sensor does not answer | since the repository records that `t0` passed on the board (`RECORDED` in `arch/aarch64/src/rates.rs`). A kernel built before that refuses it |

One more line is in this kernel, `t2`, which changes a rate (next section). It
passed on the board at visit V3 on 2027-01-01, attended. Each further boot with it
needs the same: somebody at the plug, and the owner's go. No other line is taken, and
no rate is on any of its lists. Every line that the kernel prints for a
stage begins with `[rate]`, and each access that could stop the chip is
announced first on a line that begins with `>> [rate]`.

What to know when reading serial in these two stages:

- `t0` begins by saying whether a bus error is pending at the CPU. If it ends
  with "The block is NOT complete", the visit has not passed.
- A failed look at the sensor is followed by a reset of the bus controller and
  a new set-up; the next look may be good again. After ten failed looks in a
  row serial says that the sensor is not read again in this boot, and how
  often the controller was reset. "no look came in time" means
  that the kernel was busy for half a second or more, and says nothing about
  the sensor. The longest gap stands beside each answer.
- "outside the limits table, …" names every limit that the look passed: above
  16 W or 3.2 A, below 4.75 V, 70 °C or more, two failed looks in a row, or no
  look for half a second (16 W and 3.2 A since 2027-01-01, before 12 W and
  2.4 A). Nothing was raised, so nothing is taken back, and the work goes on; the
  stage is not within its limits. "within the limits table again after … looks"
  is the return. The first 20 times are told. Then one line says that from there
  on they are counted, and only a limit that was not passed before in the boot is
  told: 55 lines at most.
- After the minute of the GPU's step 9 one line begins with "power in the
  minute:". It gives the looks, how many a second, the failed ones, the longest
  gap, the mean and the highest power, and how many looks were above each limit.
- "stage t1 ends" without a bus error is safe: the clock was refused or gives a
  bus that is too fast, a pin is not set, or the sensor does not answer. The
  boot goes on to the answer and the GPU, without a power figure. For a visit
  that is there to measure power it is a reason to cut the power.
- After a bus error in `t0` or `t1` no answer and no GPU step runs in that
  boot: serial says "no work is accepted for the rest of this boot" and "the
  GPU stays untouched". Cut the power. If it comes later in `t1`, the work that
  is running ends, and the board switches itself off if a GPU step has changed
  the GPU. Serial then names `t1`, but the GPU's step may have caused the error:
  the last line that begins with `>>` says what was being done.
- "NOTE: the sensor is not set up as after power on" means that a look may
  show an old value: note it, and do not use the readings for a later stage.
- At "STOP" the board switches itself off if a GPU step is running that has
  changed the GPU. If it has not done so, cut the power.

### The stages that change a rate: `t2` has passed, the others are in no kernel for the board

The lines below are written and tested against stand-ins in QEMU
(`scripts/test-orin-rates.sh`, 165 boots, and for `t2` with the GPU's own
launches `STAGES=1 scripts/test-orin-gpu.sh`, 16 of its 27). **Of these a kernel for
the board takes `t2` only**, since 2027-01-01. It answers the others with "this
image does not hold that stage", and asks for nothing; the code that writes the
CPU's rate, sends the strap or raises the GPU's clock is not in its image, and
the build fails if a stage gets in that is not named in the check
(`arch/aarch64/src/rates.rs`). What is missing before each may be used is
listed after the table.

| Line | What the test image does |
|---|---|
| `t2` | Holds the memory at 2133 MHz with one request (message 83, command 2: a floor), reads the memory's rate before and after, and takes the floor back with the same request and a floor of 0. With `10` in `step.txt` nothing is asked for before the GPU's step 9 has passed its case 1; then the GPU's launches are the load, 10 s before the floor and 10 s with it, step 10 runs with the floor held, and it is taken back before serial says DONE. While it is held the memory's rate is read once a second, and another one than 2133 MHz is a fall back. "GIVEN BACK" comes only from a later reading of a lower rate, one to ten seconds after the request; "NOT CONFIRMED" means that only a power cut ends the floor for certain, and the stage has not passed |
| `t3` | Computes the rate number for 1420.8 MHz from the power controller's answer (111 if the step is 12.8 MHz), writes it to the working core's rate register, measures the rate with the core's two counters, and writes the number read before back |
| `t4` | Asks the power controller for the state of the GPU's power domain. Only if the answer is "off": sends the one strap (message 68, command 1, id 3, value 0xC: units 2 and 3 of the GPU off), and reads in the GPU's step 2 which units it shows. No clock is raised. Needs step 2 in `step.txt`; without it the stage ends before anything is sent |
| `t4 408`, `t4 612` | The same, and then the GPU's core clock from 306 MHz to that rate, through 408 MHz, and back to 306 MHz |
| `t5` | All three in one boot: the memory, then the CPU, then the strap; the GPU's clock to 612 MHz after its step 2; and back in the opposite order |

Rules that hold for each of these lines:

- It is offered only if the repository records the line before as passed on
  the board: the stage before, and within `t4` each line in turn (`t4`, then
  `t4 408`, then `t4 612`, and only then `t5`). `t0`, `t1` and `t2` are recorded.
- The boot first asks everything that `t0` asks and reads the sensor as `t1`
  does. The line acts only on what this boot read: no 2133 MHz in the
  memory's table, a firmware that does not know the floor or the strap, no
  rate number that lies within the firmware's limits and on one of Linux's
  steps, a sensor that does not answer or reads outside the limits table,
  a first look without power or temperature, a sensor that is not set up as
  after power on, a working core outside cluster 0, and the stage ends with
  nothing asked for.
- Each rate rises only after a load at the rate before, with looks at
  `VDD_IN` and the temperature five times a second, and is looked at for as
  long as it is raised. A step is asked for only if every look of the load
  before it showed power and temperature. Outside the limits table (16 W, 3.2 A, 3 W above the
  step before, under 4.75 V, 70 °C, two looks lost, or no look for half a second): **FALL BACK**, every
  rate before is asked for and read, and no further answer or launch runs
  in the boot. At 25 W, 4.8 A or 85 °C, or if the request for the rate
  before is not answered: **STOP**, and serial asks for the power to be cut.
- A bus error, or a sensor that failed ten looks in a row, ends the stage
  whether or not it has raised a rate yet, and no further answer or launch runs.
- A refusal is not asked twice. A rate that the power controller reports, or
  that is read afterwards, and that is not the one asked for, is a fall back.
  A "round rate" answer that is not the step means the step is not asked for.
- The strap is sent once, with that one id and that one value, never after
  this kernel asked for the GPU's power, and only if the power controller's
  last answer for the GPU's power domain was "off". **On the board that
  answer has been "on" at every start, so as things stand the strap is not
  sent there:** `t4` and `t5` end with nothing changed and the GPU starts
  with four units. That it may go while the domain reads "on" was
  agreed on 2027-01-01 (owner decision 22 of `orin-llm-speed-v1`) and is not built. If the strap is refused, the GPU is
  not started in that boot. If the GPU then shows anything but units 0 and 1,
  it is not used and no clock is raised. The strap is not taken back: it
  stays until the power is cut, and the next start must be a cold one
  without the stage line that shows four units again.
- No rate above 306 MHz is asked for while the GPU shows four units, none
  above 612 MHz at all, and 1173 MHz never. The lines `f0` to `f5` (full
  performance: four units, the rates of Linux's 25W mode) are refused: they
  wait for a reading of Linux in that mode on this board.

What is missing before these lines may be used on the board:

- For `t2` nothing: it passed at V3 (`docs/benchmarks/granite-orin-speed.md`).
- The load of `t3` and `t5`. On the board it must be the CPU's answer between
  the looks; today it is a stand-in's.
- The GPU's start with two units. The driver starts four and no other
  number, so in a boot with the strap the GPU's steps end after step 2.
- A wrong token of the CPU's answer does not reach `t3` yet. A GPU step that
  fails does reach the stage.
- Lowering a CPU that the boot left above 1420.8 MHz (owner decision 12).
  `t0` showed that our board does: 1984 MHz.
- The strap while the GPU's power domain reads "on". The owner has agreed to it
  under conditions (owner decision 22, 2027-01-01), and the code still refuses it.
  Until that is built no strap is sent on the board, and so no GPU clock above
  306 MHz is asked for.

### The measuring kernel: where the time of an answer goes

Stage S0 of `orin-llm-speed-v1`. **Not yet run on the board**; tested on the PC
and in QEMU. `just build-kernel-uefi-times-llm` builds
`build/smallaios-times-llm.efi`: the kernel of the section above with the feature
`launch-times`. It reads the same files, sends the GPU the same launches in the
same order and judges the same results. It reads the counter at more places, asks
the power controller for the memory's rate once after each answer, and prints more
lines. The other kernels take and print none of these times. Use it for
measuring only.

| Line | What it says |
|---|---|
| `[llm]  Rates right after the CPU's answer: memory ... Hz, this CPU core ... kHz by a loop of additions` | The same comes after the GPU's answer. The core's rate assumes one dependent addition a cycle. In QEMU it means nothing |
| `[gpu]  the answer, us beside each launch: prepare ..., flushes ... ... ..., drop the CPU's copies ..., read the results ..., look beside them ..., look for errors .... Together ... of ...` | The mean of each part of a launch outside the kernel. The last number is the time beside a launch as it was measured before, by two readings of its own |
| `[gpu]  the answer: flushes not done at the first look: ..., ... and ... of ... each. ...` | A flush that is not done at its first look costs a pause before the next one |
| `[gpu]  the answer, from doorbell to mark in the mean: 256x1024 ... times ... us, ...` | One entry for each shape of matrix |
| `[llm]  the answer's work, ms for the prompt + for the steps: ...` | Each kind of CPU operator. `products on the GPU` are the launches with all that the CPU does beside them |
| `[llm]  All of that work together: ... ms of ... ms ...` | Checked against the time of the whole answer |

The three `[gpu]` lines also come for the compared token and for the second pass.
If a line begins with `NOTE: THE PARTS DO NOT ADD UP` or `NOTE: THE KINDS OF WORK
DO NOT ADD UP`, more than 5 % is missing, and that split must not be used.

## What this does NOT do

- No recovery from a hang. See the warning at the top.
- No page tables of its own: EL1 runs on UEFI's, with execute permission
  removed from data and device memory.
- One core. The other seven are never started.
- No model on the GPU (only the visits above, in a build of its own), no display driver (one still picture, drawn through UEFI), no camera / network — the Phase 2 milestone is "kernel
  runs and produces a banner." Hardware enablement past that is a
  separate change.
- No persistent boot-entry modification — the kernel runs entirely from
  the USB stick. To make Phase 2's kernel the default boot, you'd
  manually `efibootmgr` it from L4T (out of scope here).
