# Design: a language model on the bare Orin, CPU only

## Context

See `proposal.md` for why. What is known on 2026-12-28:

| Fact | Evidence |
|---|---|
| The board has 15,915 MiB of memory free after UEFI, in 12 regions; the first and only one the heap uses has 976 MiB after its offset | Boot log |
| Granite 4.0 350M gives the reference answer on CPU with our own code, with 722 MiB in use, 672 of them weights | `docs/benchmarks/granite-cpu-m0.md` |
| That code needs an operating system in few places: memory-mapped files, reading `config.json`, and threads in one function. Tokenizer, templates, sampling and the generation loop are `no_std` | Source |
| A decode step is about 350 million multiply-adds | Same benchmark |
| Fan, temperature limits, the work gate and the live panel work on the board | `orin-thermal-fan-v1`, `boot-splash-branding-v1` |
| There is no Ethernet, NVMe or USB driver in the kernel | Source |

Not known: the clock speed of the CPU cores under UEFI, how fast UEFI reads from USB, and how warm the chip gets when several cores work. One busy core added about 0.8 °C.

**Models that load with today's code** (dense Granite 4.0, BF16, Apache-2.0, size of the weights):

| Model | Weights | Fits |
|---|---|---|
| 350M | 0.70 GB | yes; the target for the demonstration |
| 1B | 3.26 GB | yes, in one file on FAT32 |
| Micro (3B) | 6.81 GB | yes, in several files; FAT32 allows less than 4 GiB each |

gpt-oss-20b (Apache-2.0, 13.76 GB) would leave about 2 GB of the board's memory. It needs a mixture-of-experts graph, a 4-bit weight format and another tokenizer and chat format, none of which exist here. It is not part of this change; see "After this change".

## Goals / Non-Goals

**Goals**
- By 2026-12-31: the board, started from the stick, answers a prompt with Granite 350M on serial and on the screen.
- Then faster, then larger models, each step leaving a working demonstration.

**Non-Goals**
- GPU (`orin-ga10b-compute-v1`), network serving, typing a prompt on the board, storage drivers.
- The full operator contract. Only its most important kernel is written here, behind one function that `llm-operator-contract-v1` can take over.

## Decisions

### 1. UEFI reads the files; the kernel gets them in memory
Find the volume through the loaded-image protocol, read `\model\*` with the simple file system protocol into pages from `AllocatePages` as loader data, close, then leave UEFI. Loader data is not free memory in UEFI's last map, so the heap cannot take it. UEFI still runs the fan meanwhile. Reads go in pieces of 16 MiB with progress on serial, because one call has no time limit.

UEFI's five-minute boot watchdog is armed while an image runs, and a large model may take longer. It is set again with every piece (`SetWatchdogTimer`), not switched off, so a read that hangs still ends in a reset with UEFI in charge of the fan.

*Alternatives:* our own USB or NVMe driver (weeks); weights inside the kernel image (a 700 MB image, and one build per model).

### 2. SHA-256 manifest beside the files
Finds a damaged stick, not an attacker. Trust in the content belongs to `boot-root-of-trust-v1`. The check runs before leaving UEFI, so that a failure can still free the memory. Only files the manifest names are opened. An earlier draft refused the whole model if another file was there; ignoring such a file is as safe, and lets the licence, or a file some computer adds by itself, lie beside the model.

### 3. Loader: split at the point where a file becomes bytes
`safetensors` keeps its meaning (files, `std`). Its core moves to a new feature without `std`: the reader is generic over what holds the bytes, and `CpuDecoderSession` gets a constructor from parsed config and a weight source, which exists already. The two behave the same because they are the same code.

### 4. Heap: the largest region, not the first
976 MiB are enough for 350M but not for long prompts on larger models. The heap moves to the largest free region of the map. The page tables map all of it already.

The page allocator keeps its tables for 1 GiB, and the heap uses no more than that: weights are not in it, so this is plenty. (Before this change a larger region would have indexed past the tables.) Tables for 64 GiB would add 45 MB to the image.

The allocator for small objects had room for 1 MiB of each size. A tokenizer has about 100,000 strings, and after the first 1 MiB each would have taken a page of its own, never given back. Its slabs are now linked through their headers, with no limit on their number, and allocating and freeing take constant time.

### 5. The first demonstration takes its prompt from a file
`prompt.txt` on the stick, or the reference prompt. This needs no new hardware code. The file is not in the manifest, so that any editor can change it. Its first 2,000 bytes are used, and fewer if that would be more than 512 tokens or three quarters of what the model can hold. An empty file, or one that is not UTF-8, means the reference prompt, and serial says so.

Prompt, answer and speed also go to the screen, into an area of their own below the live panel. The logo is smaller in such a build to make room. Typing over serial needs the receiving half of the serial driver, which does not exist.

### 6. Generation runs in the main flow, with the monitor at every operator
The work gate already calls the temperature check between operators. The same hook prints the heartbeat and refreshes the panel. Generation runs once after boot, then the idle loop.

Three things follow from how the board is watched:

- **A prompt goes through the model at most 16 tokens at a time.** One operator over a whole prompt takes as long as the prompt is long, and the monitor waits for it. In pieces, no operator grows with the prompt except the attention over the cache. The logits are bit for bit the same. How many tokens follows from the model's sizes: no layer may take longer than the output head, which always computes one row. That is 16 for 350M and 6 for Micro.
- **Loading is watched too.** The tokenizer calls the monitor every 4,096 entries, the model for every layer and every 256 positions of its rotary tables. Without that, 350M kept the monitor away for 2.2 s in QEMU; with it, for 0.2 s.
- **Generation has a stack of its own**, 1 MiB, filled with a pattern. UEFI's stack is small and has no guard page. The end of ours is checked before every operator; the first runs used 11 KiB.
- **Memory is checked before, not during.** The runtime cannot report a failed allocation; it panics. So the kernel works out from the model's sizes how much heap an answer may need, and refuses if there is less. For the tokenizer this is a measured factor, so a file made for it could still end in a panic.
- **Files are parsed within limits.** `config.json`, the shard index and the header of the weights may have 1 MiB each, `tokenizer.json` 16 MiB, and all parsers stop at 64 levels of nesting. Without the last, a short file of brackets would overflow the stack between two checks. A reason that quotes a file is cut to 300 printable characters.

The answer goes to serial as it is produced. Any other output gets a line of its own, and control characters show as "?", so a model cannot pretend to be the kernel. At the end the answer is repeated in one piece.

### 7. Speed in three steps, each measured
1. `opt-level = 3` for `onnx-rt` alone in this image; the workspace builds for size.
2. A NEON dot product over BF16 weights. The plain loop adds one product at a time and waits for each; NEON can do several times that. The order of additions changes, so results differ in the last bits: tolerance as in M0 (0.05 on logits), and the reference tokens must match. One row of weights now serves all tokens of a prompt piece, so the weights come from memory once and not 16 times.
3. More cores: PSCI `CPU_ON` for cores of the same description, each with its own stack, our page tables and vectors, and interrupts off. They only compute: no heap, no console, no hardware. The first core hands out rows, works too, and waits with a time limit. This is the "AMP" model of the project, not SMP.

Step 3 is the riskiest and comes last. The demonstration does not depend on it.

### 8. Tested in QEMU first
CI uses the tiny Granite from the test fixtures. The real 350M model runs in QEMU on the development PC before it runs on the board, with the same files.

## Risks / Trade-offs

- **UEFI cannot read large files from USB well** → measured first, on the board, with a build that only reads and checks.
- **The heap's allocator meets this load for the first time** → the tiny and the full model run in QEMU; allocation failure ends generation with a message, not in a panic, where the code allows it.
- **Slow cores under UEFI's clock settings** → measured on the board. Raising the clock is a separate change with its own safety review, because it raises power and heat.
- **Several cores heat the chip more** → cores are added one at a time in an attended run; the limits of `orin-thermal-fan-v1` apply.
- **A core that hangs** → the first core stops waiting after a limit and ends generation. It cannot stop the other core, so the run ends as a fatal error with the fan at full speed.
- **The date** → every step ends with something that can be shown. If time runs out after group 4, the demonstration exists, only slower.
- **A demonstration invites leaving it running** → the rule stays: attended only, until a hardware watchdog covers boot and run time.

## Migration Plan

New feature, off in the normal image until it has passed on the board. Without it, the kernel neither looks for a model nor contains the runtime. To undo: build without it.

## After this change

- **gpt-oss-20b on the CPU** as its own change: 4-bit weights, mixture of experts, its tokenizer. 13.76 GB must be split on FAT32.
- **GPU:** `orin-ga10b-compute-v1`, our own driver written in Rust. EwokOS (Apache-2.0) shows publicly that it can be done; it informs the order of steps and register behaviour, and no source is copied. That change first needs the owner's decision on NVIDIA's signed firmware.
