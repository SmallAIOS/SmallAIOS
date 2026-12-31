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

- 1.2, done on 2026-12-31 with the files that `check --record` kept on the
  board that day (`docs/benchmarks/data/llm-hosts-orin-nx/check-20261231T154000Z`).
  `RecordedBoardTests` in the script's test runs `check` on them, changes one
  thing at a time, and sees each refusal of the verify clause. No format was
  guessed wrong: the script's report from the files is the report made on the
  board. Three things are not from the board, and cannot be: MAXN is in the
  board's list, but the 40 W and MAXN_SUPER modes are not (its flash is no
  "Super" one), so a heading of the list's own form is added for each; the free
  disk is asked of the file system, which a file cannot record, so the test
  gives the figure; and the program `nvpmodel` is not recorded, so the mode comes
  from the status file alone. The board's `/etc/nvpmodel.conf` forbids copies:
  the record keeps its headings only, and `check --record` now does that itself.
- 1.4, done on 2026-12-31 with the bare board's log of that day (step 10 of
  `orin-ga10b-compute-v1`). **The format had been guessed wrong, and it showed:**
  the kernel prints neither list of answer tokens with the end token, and the
  answer with the GPU has lines of its own ("GPU answer tokens", one line with
  both times). The first `serial` on the real log failed with "the log's counts
  do not fit its tokens". `serial` now reads both answers of a boot, the setup
  says which, and the end token is counted when the line with the end's reason
  says that the model ended the answer. For the GPU's answer it keeps the
  clocks of the kernel's last look before and first look after. The test reads
  the recording cut to the kernel's report lines (87 of 2,100 lines, unchanged,
  `docs/benchmarks/data/llm-hosts-orin-nx/bare-board/`); the whole log gives the
  same result and is not in the repository. Tables got a column for CPU cores
  and GPU units in use, and a row without a rate no longer hides the rates of
  the other rows.
- 1.4, second review of 2026-12-31. Two kinds of log reached the speed table
  and no longer do. A damaged one: a time that lost a digit on the serial line
  ("824 ms" as "24 ms") gave 292 tokens/s. And a failed one: the boot of
  2026-12-30, whose timed answer was right and whose GPU step then failed and
  switched the board off, got a row with the GPU. `serial` now reads the rate
  that the kernel prints beside each time and fails the run if the two do not
  fit to the millisecond; and an answer with the GPU counts only if the kernel
  then says that its GPU step is done. Tried with 20 logs changed on purpose
  and with that boot's log; the cases are in the script's test. Not caught: a
  damaged line of clocks, which has nothing to be checked against. A result
  with a network address other than 127.0.0.1 is refused as well.
- Review of 2026-12-31 added refusals and stops that the verify clauses do not
  name: a voltage or current of zero or less is no reading; the second between
  two looks cannot be stretched by the config; a power mode that changes during a
  run stops the host; so does a failure of the looks themselves; a host that is
  not gone is stopped again at each look; a second Ctrl-C does not leave the host
  running; no file is written through a link; a model's directory holds no file
  that is not pinned, and no link out of it; the test's made-up board is refused
  with a real container runtime; a table marks a board that was not as its
  setting says. A user name that is a word of the public config, such as
  `nvidia`, no longer refuses every run.
- 1.1: the F16 file (task 4.2) and our own conversion (task 2.1) have no checksum
  yet. Their setups are refused until they have one. Setups with several
  requests at once (task 4.5) are not in the file yet.
- 1.5, **open: the job has never run.** The step is in the "Format Check"
  job, which branch protection requires on `develop`. Neither the step nor the
  job has `continue-on-error`. Shown on the PC on 2026-12-31, in a clean copy
  of the committed tree with an empty environment: the step's command,
  `python3 bench/scripts/test_llm_hosts.py`, ends with 0 when all tests pass,
  and with 1 when one test is broken on purpose (the test that MAXN starts no
  host was turned round; 1 failure). A second review did the same with another
  test, and ran the tests under the user name `runner`, since the script looks
  for the user's name in what it reads. But the verify clause speaks of the
  job, and the workflow has not run on this branch: it runs for pull requests
  and for `develop` and `main`, and the branch has no pull request. The task
  was ticked for some hours on the PC's evidence and is unticked again, as the
  first note on it had asked. To close: open the pull request, see the step
  pass in "Format Check", and see the job fail for a commit with a broken test
  on a branch that is thrown away afterwards. The PC has Python 3.12; the
  script asks for 3.10.

## 2. First milestone: llama.cpp, recorded question, one evening

Start when the bare board's GPU answer is recorded (`orin-ga10b-compute-v1` 9.3).

- [x] 2.1 Convert the pinned safetensors revision to GGUF on the PC and compare all tensors with IBM's file; verify the result is on the page of 2.3, and that our own file is used if one tensor differs
- [x] 2.2 Let `granite_reference.py` record the two strongest logits at each step of the recorded question, and calculate the margin of design decision 3; verify the 8 tokens stay the same and the margin is in the fixture
- [x] 2.3 Write `docs/benchmarks/llm-hosts-orin-nx.md` with method, margin, expectations of design decision 11, what is not comparable, and the list of changes to the board with the way back; verify it is committed before 2.6 and that the documentation builds
- [ ] 2.4 **board** Start L4T, note carrier label, start the owner's logger, and run `check`; verify the report has L4T version, power mode, list of modes, voltage and current of `VDD_IN`, memory rate or "not measured", free disk and container runtime, and settle with the owner what may be downloaded
- [x] 2.5 **board** Fetch the pinned llama.cpp image and the file chosen in 2.1; verify both checksums, and that no L4T package changed
- [x] 2.6 **board** Run the recorded question on the GPU at setting 0; verify the 8 tokens by the spec's rule, 5 counted runs, and no limit or throttle sign
- [x] 2.7 Turn the bare board's log of 9.3 into result files, and publish the first table; verify `tables` makes it again, that single runs, clocks and units in use are marked, and that it says "not at equal clocks" and "provisional"

Notes on group 2, 2026-12-31:

- 2.1: done on the PC with `convert_hf_to_gguf.py` of llama.cpp b8708. With the
  model card in the directory our conversion is IBM's file byte for byte; all
  254 tensors are equal, and `gguf_compare.py` traces them to all 226
  safetensors tensors. No tensor differs, so IBM's file is used and our own
  stays without a pin. The result is on the page of 2.3 and in
  `docs/benchmarks/data/llm-hosts-orin-nx/weights/gguf-compare.json`.
- 2.1, review of 2026-12-31: the conversion was made a second time and gave
  the same file. Copies of the file changed on purpose showed two faults that
  the trace to the safetensors file let pass when both GGUF files had them: a
  query matrix left in its original row order, and two layers' matrices under
  each other's name. The comparison by name, which is what design decision 2
  asks for, was not affected. The trace is now also checked against itself:
  same layer number on both sides, and the same pairing of names in every
  layer. A fault made alike in all layers of both files would still pass; the
  page says so and shows the pairing of names for a reader to check.
- 2.2: the margin is 2.155 (`rounding_margin` in `reference.json`). The design's
  sentence, "twice the largest change of a logit", was read as widely as it
  stands: every logit of the vocabulary at each of the 8 answer tokens, with the
  reference answer fed in. The largest change is 1.077. Counting only the two
  strongest logits at each token gives 0.438; that figure is in the fixture
  beside it, and the owner may prefer it. For the recorded question the choice
  changes nothing: the closest second choice is 6.977 behind, so no difference
  there can count as rounding. With bfloat16 activations the reference gives the
  same 8 tokens. The run used torch 2.16.0 and transformers 5.27.1, as the
  fixture did before; the logits of the first token moved in their fifth decimal
  place, which this PC does and the tolerance of 0.05 covers.

- 2.3: the page is committed and no counted run exists, so it is before 2.6.
  One trial of `llama-gpu-0-recorded` ran on the board on 2026-12-31, before
  the page and the margin were committed. It counts for nothing: the page says
  so, shows its figures apart, and its file lies in `trial-not-counted/`, where
  `tables` does not look. The expectations are the design's words of
  2026-12-30, unchanged; the page says that it was written after the trial.
  Open for the owner: the list of changes has no commands yet for the limits of
  setting B (task 4.3), and it does not know whether the right to start
  containers without a password was on the board before.
- 2.2 and 2.3, review of 2026-12-31: the reference was run again on the PC and
  gave the committed `reference.json` to the last digit. The page's trial
  figures were checked against the trial file and against what `tables` makes
  of it, the bare board's against its page, and the expectations against the
  design of 2026-12-30: no figure was wrong. Changed on the page: the words
  "not at equal clocks" and "provisional" stand beside the trial's factors,
  the memory rate of the bare board is given as recorded (204 and 665.6 MHz),
  and the page says that the board's mode table it quotes is not in the
  repository yet. A note in `trial-not-counted/` says what the file is.
- 2.4, **open for one thing: the carrier's label was not read.** Everything
  else of the task was done on 2026-12-31. L4T was started, the owner started
  the logger with root rights, and `check --record` kept its report and 74
  system files (`docs/benchmarks/data/llm-hosts-orin-nx/check-20261231T154000Z`).
  The report has L4T 36.4.7, the 15W mode, the list MAXN, 10W, 15W, 25W, 5.064 V
  and 1.016 A at `VDD_IN`, the memory rate as "not measured" (the logger ran
  with root rights only later; the counted run has 2133 MHz), 17.5 GB of free
  disk and the container runtime 29.4.2 with NVIDIA support; the account could
  start containers already, which the note on 2.3 had left open. Settled with the
  owner: removing the build cache, the llama.cpp image and IBM's GGUF file. So
  the verify clause is met. But the task itself says "note carrier label",
  nobody did, and it is not made up here. The second review of that day left
  it so. The voltage that the design wanted
  the label for was measured. To close: read the label, put it on the page,
  tick. The record was looked through before it was committed. Nothing in it
  names the machine or its owner. One file was not committed as read:
  NVIDIA's `/etc/nvpmodel.conf` forbids copies, so only its headings are kept,
  and its figures are on the page.
- 2.5, done on 2026-12-31. The digest that `docker pull` printed is the
  pinned one, `sha256sum` of the GGUF file on the board gave the pinned
  `431e956c...0219645`, and `/var/log/dpkg.log` has no entry of that day. These
  three were read at the board and are in no committed file. What a file
  shows: the script checks image and model again before every start and
  starts nothing otherwise, and the counted result is there, with the image's
  pinned name and 13,111,909,751 bytes. One change was agreed at the board
  that the page's list did not have, and it cannot be taken back:
  `docker builder prune -f`, 20.65 GB, to make room. It is on the list now.
- 2.6, done on 2026-12-31 after `ad12081` was pushed, so after 2.3:
  `docs/benchmarks/data/llm-hosts-orin-nx/llama-gpu-0-recorded.json`. One
  warm-up and 5 counted requests, all 6 with the 8 reference tokens, none left
  out. Answer 17.77 tokens/s (17.60 to 17.78), prompt 710.21 (708.01 to 728.93),
  engine times. At most 1.59 A and 8.04 W against limits of 4.8 A and 25 W,
  49.7 °C against 85 °C, no event counter and no cooling state rose, the host
  was not stopped. GPU 612 MHz, memory 2133 MHz, CPU 1420.8 MHz, 2 of 4 GPU
  units, 4 cores. The host's log of that run is not committed: it is no result.
- 2.7, done on 2026-12-31. `serial` made `smallaios-cpu-recorded.json` and
  `smallaios-gpu-recorded.json` from the log of the passing run of step 10
  (2026-12-31, SmallAIOS at `c5e1849`). The first table is on the page, as
  `tables` printed it, and the script's test makes results and table again and
  compares them with the committed files and the page. The table marks both
  rows of SmallAIOS as single runs, has a column for the clocks seen and one
  for CPU cores and GPU units in use, begins with "Not at equal clocks" and
  what differs, and calls every factor provisional. The page's summary gives
  the factor first: llama.cpp 2.1 times our answer rate with the GPU and 67
  times our prompt rate. Narrower than one might read the task: there is one
  log, so one boot. The log of the run of 2026-12-30 was not found on the PC,
  and that run is in no file. `orin-ga10b-compute-v1` 9.3 is recorded on its own
  branch, which is not merged; the page names it. The table's rates are
  rounded once from counts and milliseconds, so three of them are 0.01 above
  what the kernel prints, which cuts off.
- 2.7, second review of 2026-12-31. Three things in the note above were wrong
  and are put right. (1) The kernel does not cut its rates off. It cuts its
  milliseconds off and rounds its rates from a finer counter, so its 12.39,
  6.08 and 8.49 were the exact figures, and the table's 12.40, 6.09 and 8.50
  were 0.01 in our own favour. The table now shows the kernel's rates, which
  `serial` checks against counts and times; they are the figures of
  `granite-orin-ga10b.md`. For this one sentence of the page's method was
  changed after the counted run; the page says so at its head and at the
  sentence. No figure of llama.cpp and no factor changed. (2) The log of
  2026-12-30 is on the PC, outside the repository. It is no second boot: an
  earlier commit (`c9d775a`), and its GPU step failed after the timed answer.
  So there is still one boot, and the rows stay single runs. (3) Checked
  again: every figure of the table was calculated from the three result files
  apart from `tables`, the result of llama.cpp is the board's file byte for
  byte, and the cut of the serial log was made again from the whole log with
  the expression in its note. The page's factors (2.1, 67, 2.9, 57) are now
  compared with the table by the script's test, and the page says that the
  second digit of the answer's factor is not to be relied on.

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
