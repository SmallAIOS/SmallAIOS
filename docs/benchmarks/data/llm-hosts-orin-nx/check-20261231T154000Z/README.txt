The board as `llm_hosts.py check --record` read it on 2026-12-31, 15:40 UTC,
at the start of the visit of task 2.4 of llm-host-comparison-v1: before the
build cache was pruned, before image and model were fetched, and before the
owner's logger ran with root rights (so the memory rate is "not measured").

report.json   what `check` printed
files/        the system files as read, at their paths

One file is not as read. files/etc/nvpmodel.conf is an extract made on the PC:
NVIDIA's notice in that file forbids copies, so only the section headings that
the script reads are kept (numbers and names of the modes, and the default).
What the modes set, as figures, is on docs/benchmarks/llm-hosts-orin-nx.md.
Since then `check --record` makes that extract itself.

/usr/sbin/nvpmodel is a program and is not recorded; `nvpmodel -q` said 15W,
as report.json has it. No file was left out for naming the machine: the script
found none, and a second look on the PC found no host name, user name, home
path, address or serial number in the 75 files.

The script's test (bench/scripts/test_llm_hosts.py, RecordedBoardTests) runs
`check` on these files.
