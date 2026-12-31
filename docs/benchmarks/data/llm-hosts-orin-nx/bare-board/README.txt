2026-12-31-gpu-step10-run2.cut.log

Lines of the serial log of SmallAIOS on the bare Orin NX, 2026-12-31, the run
that docs/benchmarks/granite-orin-ga10b.md describes (orin-ga10b-compute-v1,
task 9.3; SmallAIOS at c5e1849). The whole log is not in the repository: it has
2,100 lines, most of them the boot firmware's and the GPU steps' own.

Kept, unchanged and in their order, are 87 lines: every line that starts with
"[llm]", every "[gpu]" line that names a clock, a step or the GPU's units, and
the line "SmallAIOS 0.2.1 ready". Line ends are "\n" here; the log has "\r\n".
The regular expression that chose them:

    ^(\[llm\]|\[gpu\]  (clocks?[ :]|GPU step \d+|gpcs \d+, tpcs )|  SmallAIOS \S+ ready$)

SHA-256 of the whole log (132,404 bytes): 0727bf55dbc4a658d2eb46afb6d732f05e5a087e57c38881259544563230b0f7
SHA-256 of the cut (5,760 bytes):         16722fac1739263443bf7a60d19cc12a987363a113a4f96c246779cc41bdded2

`llm_hosts.py serial` gives the same result from the whole log and from the
cut, but for the log's checksum in it; that was compared on the PC on
2026-12-31. The kept lines hold token ids, times, clocks and temperatures, and
no host name, user name, path, address or serial number.

One boot, so every figure from it is a single run. The log of the run of
2026-12-30 exists outside the repository and is no second boot: it ran an
earlier commit (c9d775a), and after its timed answer the kernel's GPU step
failed and switched the board off. `serial` gives such a boot no speed with
the GPU.
