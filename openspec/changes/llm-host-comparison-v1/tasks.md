# Tasks

Tasks marked **board** are attended, with the owner. No task needs a password in a
script or a file.

## 1. Script for the Linux side

- [x] 1.1 Write `bench/configs/llm-hosts.json` with images, model files, options and setups of design decisions 1, 2, 4, 5 and 6; verify each checksum against registry and model page
- [x] 1.2 Write `check` of `bench/scripts/llm_hosts.py`; verify with recorded system files that it refuses the 40 W, MAXN, MAXN_SUPER and an unknown mode, an input current that cannot be read, too little disk, a wrong image or model checksum, and that it writes nothing outside its result directory
- [x] 1.3 Write `run`: start, warm-up, repeats, the client with its times, looks at rates, power and heat every second, stop at the limits; verify with a made-up host: empty first event, wrong token, close second choice, end token counted, engine times missing, rate from counts and times, each limit passed, logger's file missing or old, host that dies, and that only its own container is stopped
- [x] 1.4 Write `serial` and `tables`, and describe the result format in the script's help; verify with a recorded serial log, that a failed run is in no speed table, that engine and client times stay apart, and that a result with a host name, user name or home path is refused
- [ ] 1.5 Run the script's test in CI; verify the job fails when a test fails

Notes on group 1, 2026-12-31:

- The system files and the serial log in the script's test are built from the
  formats that L4T documents and from the kernel's own format strings. None is a
  recording from the board. `check --record` in task 2.4 keeps the files as the
  board has them; the test then runs on those as well, and a format that was
  guessed wrong shows there. Until then a file the script cannot read makes it
  refuse, never start.
- 1.1: the F16 file (task 4.2) and our own conversion (task 2.1) have no checksum
  yet. Their setups are refused until they have one. Setups with several
  requests at once (task 4.5) are not in the file yet.
- 1.5: the step is in the "Format Check" job. It stays open until that job has
  run on GitHub: on the PC the step's command ends with an error when a test
  fails.

## 2. First milestone: llama.cpp, recorded question, one evening

Start when the bare board's GPU answer is recorded (`orin-ga10b-compute-v1` 9.3).

- [ ] 2.1 Convert the pinned safetensors revision to GGUF on the PC and compare all tensors with IBM's file; verify the result is on the page of 2.3, and that our own file is used if one tensor differs
- [ ] 2.2 Let `granite_reference.py` record the two strongest logits at each step of the recorded question, and calculate the margin of design decision 3; verify the 8 tokens stay the same and the margin is in the fixture
- [ ] 2.3 Write `docs/benchmarks/llm-hosts-orin-nx.md` with method, margin, expectations of design decision 11, what is not comparable, and the list of changes to the board with the way back; verify it is committed before 2.6 and that the documentation builds
- [ ] 2.4 **board** Start L4T, note carrier label, start the owner's logger, and run `check`; verify the report has L4T version, power mode, list of modes, voltage and current of `VDD_IN`, memory rate or "not measured", free disk and container runtime, and settle with the owner what may be downloaded
- [ ] 2.5 **board** Fetch the pinned llama.cpp image and the file chosen in 2.1; verify both checksums, and that no L4T package changed
- [ ] 2.6 **board** Run the recorded question on the GPU at setting 0; verify the 8 tokens by the spec's rule, 5 counted runs, and no limit or throttle sign
- [ ] 2.7 Turn the bare board's log of 9.3 into result files, and publish the first table; verify `tables` makes it again, that single runs, clocks and units in use are marked, and that it says "not at equal clocks" and "provisional"

## 3. Fair ground for the full comparison

- [ ] 3.1 Add the longer question of design decision 3 to `granite_reference.py` and the fixtures, with the two strongest logits at each step; verify 300 to 512 prompt tokens, a question of at most 2000 bytes, at least 128 answer tokens without the end token, and that SmallAIOS on the PC gives the same prompt ids and reports the first differing answer token
- [ ] 3.2 Print the CPU's core rate, measured with the cycle counter against the timer, and the memory rate from the power controller, at start and end of each answer on the bare board, the CPU's answer included; verify in QEMU that the lines are there and that a rate that cannot be read gives "not measured". If only the image with GPU support can ask for the memory rate, use that image for all runs and say so on the page
- [x] 3.3 Give the J4012 an entry of its own in `bench/configs/HARDWARE-SETUP.md`, keep the one of the Orin Nano, point to it from `bench/configs/jetson.env`, and correct the advice of `nvpmodel -m 0` in `docs/jetson-quickstart.md`; verify all three keep an Orin NX on a J401 away from MAXN_SUPER
- [ ] 3.4 Agree with `orin-ga10b-compute-v1` on a task that accepts the longer question as a second recorded question on the GPU, with its reference tokens built in; verify the task exists there
- [ ] 3.5 **board** SmallAIOS: 3 boots with the longer question on the CPU, and as many with the recorded one on the GPU as are missing to 3, or with the longer one once 3.4's task is done; verify tokens, and that each log has GPU, memory and CPU rates

## 4. Full comparison

- [ ] 4.1 **board** llama.cpp on the GPU at setting A, both questions; verify as in 2.6 and that 4 TPC were in use
- [ ] 4.2 **board** llama.cpp on the CPU at setting A: one thread and all cores, BF16 and F16; verify the GPU's load stayed 0
- [ ] 4.3 **board** llama.cpp at setting B, GPU and one thread, only with the rates of 3.5 known and the memory rate readable under Linux; verify the rates seen during the runs, and choose each table's name by the 5 % rule
- [ ] 4.4 **board** vLLM at setting A, and at B if 4.3 was possible, both questions; verify as in 2.6 and that engine and client times fit each other, or record why it does not run
- [ ] 4.5 **board** vLLM and llama.cpp with 1 and 8 requests at once at setting A, with slots and context raised to fit; verify they are in a table of their own. Only if the owner asks: llama.cpp with Q4_K_M, in another table
- [ ] 4.6 **board** Measure start time, memory and size for each system as in design decision 10; verify each figure names its method, and that vLLM's reserve stands apart
- [ ] 4.7 **board** Take back all changes of the list; verify with `check` that mode and limits are those of 2.4

## 5. Finish

- [ ] 5.1 Complete the page: the factor in the summary first, tables from the files, expectations beside results, and which open work in SmallAIOS would change which figure; verify somebody else can repeat a run from the page alone
- [ ] 5.2 Update the change table and the LLM roadmap in `CLAUDE.md`; verify the state given there matches this file
- [ ] 5.3 Run formatting, lints, the default test group, the script's test and `openspec validate llm-host-comparison-v1 --strict`; verify all pass
