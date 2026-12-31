#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""A made-up LLM host for test_llm_hosts.py.

Started by runtime.py with the command that a real container would get:
`llama-server ... --port N ...` or `vllm serve ... --port N ...`. It speaks
as much of that host's HTTP interface as llm_hosts.py uses, and behaves as
FAKE_RUNTIME_DIR/scenario.json says:

    tokens              ids to stream, the end token not among them
    tokens_at           {"3": [...]}: other ids for the third request
    end                 "eos" (default) or "limit"
    send_end_token      also stream the end token's id
    empty_first_event   send an event without a token before the prompt is worked on
    prompt_seconds, token_seconds
    timings             "ok", "missing", "other_prompt_count", "other_answer_count"
    no_token_ids        stream text only
    start               "ok", "die", "never_ready"
    die_at              number of the request during which the host dies
    at                  {"request": 2, "write": {"/path": "text"}, "token_seconds": 0.3}:
                        files to write when that request arrives
    metrics             vLLM only: "ok", "missing", "long"
"""

import http.server
import json
import os
import pathlib
import sys
import time

STATE = pathlib.Path(os.environ["FAKE_RUNTIME_DIR"])
END_TOKEN = 100257

words = sys.argv[1:]
API = "vllm" if words[0] == "vllm" else "llama.cpp"
PORT = int(words[words.index("--port") + 1])
try:
    SCENARIO = json.loads((STATE / "scenario.json").read_text(encoding="utf-8"))
except OSError:
    SCENARIO = {}
print("made-up {} with: {}".format(API, " ".join(words)), flush=True)
if SCENARIO.get("start") == "die":
    sys.exit("made-up host: cannot load the model")

requests = 0
totals = {"prefill": 0.0, "decode": 0.0, "count": 0, "prompt": 0, "answer": 0}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/health":
            self.send_response(503 if SCENARIO.get("start") == "never_ready" else 200)
            self.end_headers()
            self.wfile.write(b"{}")
        elif self.path == "/metrics" and API == "vllm" and SCENARIO.get("metrics") != "missing":
            text = "".join('{}{{model_name="granite"}} {}\n'.format(name, value) for name, value in (
                ("vllm:request_prefill_time_seconds_sum", totals["prefill"]),
                ("vllm:request_prefill_time_seconds_count", totals["count"]),
                ("vllm:request_decode_time_seconds_sum", totals["decode"]),
                ("vllm:prompt_tokens_total", totals["prompt"]),
                ("vllm:generation_tokens_total", totals["answer"]),
            ))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(("# HELP made up\n" + text).encode())
        else:
            self.send_response(404)
            self.end_headers()

    def event(self, body):
        self.wfile.write(b"data: " + json.dumps(body).encode() + b"\n\n")
        self.wfile.flush()

    def token_event(self, token):
        ids = [] if SCENARIO.get("no_token_ids") else [token]
        if API == "vllm":
            self.event({"choices": [{"index": 0, "text": "x", "token_ids": ids, "finish_reason": None}]})
        else:
            self.event({"content": "x", "tokens": ids, "stop": False})

    def do_POST(self):
        global requests
        requests += 1
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with open(STATE / "requests.jsonl", "a", encoding="utf-8") as log:
            log.write(json.dumps({"path": self.path, "body": body}) + "\n")
        tokens = SCENARIO.get("tokens_at", {}).get(str(requests), SCENARIO.get("tokens", []))
        token_seconds = SCENARIO.get("token_seconds", 0.01)
        at = SCENARIO.get("at", {})
        if at.get("request") == requests:
            for path, text in at.get("write", {}).items():
                pathlib.Path(path).write_text(text)
            token_seconds = at.get("token_seconds", token_seconds)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        begun = time.perf_counter()
        if SCENARIO.get("empty_first_event"):
            if API == "vllm":
                self.event({"choices": [{"index": 0, "text": "", "token_ids": [], "finish_reason": None}]})
            else:
                self.event({"content": "", "tokens": [], "stop": False})
        time.sleep(SCENARIO.get("prompt_seconds", 0.02))
        first = time.perf_counter()
        for index, token in enumerate(tokens):
            if index:
                time.sleep(token_seconds)
            if SCENARIO.get("die_at") == requests and index == 2:
                os._exit(1)
            self.token_event(token)
        ended = SCENARIO.get("end", "eos") == "eos"
        counted = len(tokens) + (1 if ended else 0)
        if ended:
            time.sleep(token_seconds)
            if SCENARIO.get("send_end_token"):
                self.token_event(END_TOKEN)
        last = time.perf_counter()
        prompt_ms, answer_ms = (first - begun) * 1000, (last - first) * 1000
        kind = SCENARIO.get("timings", "ok")
        if API == "vllm":
            self.event({"choices": [{"index": 0, "text": "", "token_ids": [],
                                     "finish_reason": "stop" if ended else "length"}]})
            self.wfile.write(b"data: [DONE]\n\n")
            long = 10.0 if SCENARIO.get("metrics") == "long" else 0.0
            totals["prefill"] += prompt_ms / 1000 + long
            totals["decode"] += answer_ms / 1000
            totals["count"] += 1
            totals["prompt"] += len(body["prompt"]) + (1 if kind == "other_prompt_count" else 0)
            totals["answer"] += counted
            return
        final = {"content": "", "tokens": [], "stop": True, "stop_type": "eos" if ended else "limit"}
        if kind != "missing":
            final["timings"] = {
                "prompt_n": len(body["prompt"]) - (5 if kind == "other_prompt_count" else 0),
                "prompt_ms": prompt_ms,
                "predicted_n": counted - (1 if kind == "other_answer_count" else 0),
                "predicted_ms": answer_ms,
                # As llama.cpp prints it: all tokens over the time of one step less.
                "predicted_per_second": counted / answer_ms * 1000 if answer_ms else 0,
                "prompt_per_second": 1.0,
            }
        self.event(final)


http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
