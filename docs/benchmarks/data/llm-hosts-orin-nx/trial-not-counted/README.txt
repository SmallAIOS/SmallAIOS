A trial, not a result.

llama-gpu-0-recorded.json was written by bench/scripts/llm_hosts.py on
2026-12-31, before the page docs/benchmarks/llm-hosts-orin-nx.md, its margin
and its expectations were committed. The spec of llm-host-comparison-v1 wants
those committed before the first counted run, so this run counts for nothing.

Inside the file the script marks 5 requests as "counted": that word only
tells them from the warm-up request. Do not make a table from this directory
and do not move the file into the result directory. The counted run is task
2.6 of the change and is made again from the start.
