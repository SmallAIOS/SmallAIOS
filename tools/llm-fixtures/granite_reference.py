#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Record reference behaviour of the pinned Granite checkpoint.

Reads a local copy of `ibm-granite/granite-4.0-350m` (see
`openspec/changes/granite-cpu-inference-v1/design.md`, D1, for the
pinned revision) and writes, next to the committed `config.json`:

    tensors.json          every weight tensor's name, dtype and shape
    tokenizer_cases.json  strings with the token ids the reference
                          tokenizer gives them, and rendered chat prompts
    reference.json        greedy continuation of a chat prompt and the
                          strongest logits after the prompt

The Rust tests compare SmallAIOS against these files. Those that need
the 705 MB weights or the 7 MB tokenizer are opt-in: they read the model
directory from SMALLAIOS_GRANITE_DIR.

Requires: torch, transformers, tokenizers, safetensors (versions are
recorded in the output).

    python3 tools/llm-fixtures/granite_reference.py --model-dir /path/to/granite-4.0-350m
"""

import argparse
import hashlib
import json
import pathlib
import struct

REPO = "ibm-granite/granite-4.0-350m"
REVISION = "bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2"
OUT = pathlib.Path(__file__).resolve().parents[2] / "onnx-rt/tests/fixtures/granite-4.0-350m"

TOKENIZER_STRINGS = [
    "Hello, world!",
    "The quick brown fox jumps over the lazy dog.",
    "I'm sure they'll say it's fine; we've tried, haven't we? 'Tis so.",
    "IT'S THE DOG'S, I'D SAY. THEY'RE HERE.",
    "Prices rose 12345.678% in 2024, from $1,000 to €9999999.",
    "naïve café déjà vu — Zürich, São Paulo, Kraków",
    "中文分词测试：今天天气很好。",
    "こんにちは世界。カタカナとひらがな。",
    "한국어 토크나이저 테스트입니다.",
    "Привет, мир! Как дела?",
    "مرحبا بالعالم ١٢٣٤٥",
    "हिन्दी में परीक्षण",
    "emoji 😀🎉 and flags 🇫🇷 plus ZWJ 👨‍👩‍👧",
    "tabs\tand\ttabs\t\tdouble",
    "line one\nline two\n\nline four\r\nwindows line\n",
    "   leading spaces and trailing spaces   ",
    "multiple    spaces  between   words",
    " \n \n  indented after blank lines",
    "punctuation!!! ... ??? (parens) [brackets] {braces} <angles>",
    "wait ...\n\nnext paragraph",
    "def f(x):\n    return x ** 2 + 3*x - 1  # comment\n",
    'fn main() { println!("{}", 0x1F + 0b1010); }',
    "https://example.com/path?query=1&other=two#frag",
    "user@example.com, +1 (555) 010-9999",
    "Ⅷ ² ½ ٣ digits of other kinds",
    "combining e\u0301 and precomposed é",
    "<|start_of_role|>user<|end_of_role|>Hi<|end_of_text|>\n",
    "text <|end_of_text|> text<tool_call>{}</tool_call><think>hm</think>",
    "<|start_of_role|>assistant<|end_of_role|>",
    "a",
    " ",
    "\n",
    "'",
    "x'",
    "don't DON'T don’t",
    "snake_case camelCase PascalCase kebab-case SCREAMING_CASE",
    "3.14159 2.71828 1e-10 0.001 1,000,000",
    "\u00a0non-breaking\u2003em space\u2028line separator",
]

CONVERSATIONS = {
    "system_and_user": [
        {"role": "system", "content": "You are a concise assistant."},
        {"role": "user", "content": "What is the capital of France?"},
    ],
    "user_only": [
        {"role": "user", "content": "What is the capital of France?"},
    ],
    "multi_turn": [
        {"role": "user", "content": "Name a prime number."},
        {"role": "assistant", "content": "7"},
        {"role": "user", "content": "And the next one?"},
    ],
}

GENERATE_FROM = "user_only"
MAX_NEW_TOKENS = 24
TOP_LOGITS = 8


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    print(f"wrote {path}")


def tensor_table(weights):
    with open(weights, "rb") as f:
        (size,) = struct.unpack("<Q", f.read(8))
        header = json.loads(f.read(size))
    header.pop("__metadata__", None)
    return {
        name: {"dtype": t["dtype"], "shape": t["shape"]}
        for name, t in sorted(header.items())
    }


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--model-dir", required=True, type=pathlib.Path)
    args = parser.parse_args()
    model_dir = args.model_dir

    import tokenizers
    import torch
    import transformers
    from transformers import AutoModelForCausalLM, AutoTokenizer

    committed = json.loads((OUT / "config.json").read_text())
    local = json.loads((model_dir / "config.json").read_text())
    if committed != local:
        raise SystemExit("config.json in --model-dir differs from the committed fixture")

    source = {
        "repository": REPO,
        "revision": REVISION,
        "licence": "Apache-2.0",
        "torch_version": torch.__version__.split("+")[0],
        "transformers_version": transformers.__version__,
        "tokenizers_version": tokenizers.__version__,
    }

    # --- tensors -----------------------------------------------------
    weights = model_dir / "model.safetensors"
    tensors = tensor_table(weights)
    write_json(
        OUT / "tensors.json",
        {
            "source": source,
            "file": "model.safetensors",
            "bytes": weights.stat().st_size,
            "sha256": sha256(weights),
            "parameters": sum(
                __import__("math").prod(t["shape"]) for t in tensors.values()
            ),
            "tensors": tensors,
        },
    )

    # --- tokenizer and chat template ---------------------------------
    tokenizer = AutoTokenizer.from_pretrained(model_dir)
    cases = []
    for text in TOKENIZER_STRINGS:
        ids = tokenizer.encode(text, add_special_tokens=False)
        cases.append(
            {
                "text": text,
                "ids": ids,
                "decoded": tokenizer.decode(ids, skip_special_tokens=False),
                "decoded_skip_special": tokenizer.decode(ids, skip_special_tokens=True),
            }
        )
    prompts = {}
    for name, messages in CONVERSATIONS.items():
        prompt = tokenizer.apply_chat_template(
            messages, tokenize=False, add_generation_prompt=True
        )
        prompts[name] = {
            "messages": messages,
            "prompt": prompt,
            "prompt_ids": tokenizer.encode(prompt, add_special_tokens=False),
        }
    write_json(
        OUT / "tokenizer_cases.json",
        {
            "source": source,
            "vocab_size": len(tokenizer),
            "eos_token": tokenizer.eos_token,
            "eos_token_id": tokenizer.eos_token_id,
            "cases": cases,
            "prompts": prompts,
        },
    )

    # --- model -------------------------------------------------------
    torch.manual_seed(0)
    model = AutoModelForCausalLM.from_pretrained(model_dir, dtype=torch.float32)
    model.eval()
    prompt_ids = prompts[GENERATE_FROM]["prompt_ids"]
    with torch.no_grad():
        logits = model(torch.tensor([prompt_ids])).logits[0, -1]
        top = torch.topk(logits, TOP_LOGITS)
        generated = model.generate(
            torch.tensor([prompt_ids]),
            max_new_tokens=MAX_NEW_TOKENS,
            do_sample=False,
        )[0, len(prompt_ids):].tolist()
    write_json(
        OUT / "reference.json",
        {
            "source": source,
            "activation_dtype": "float32",
            "conversation": GENERATE_FROM,
            "prompt_ids": prompt_ids,
            "next_token_top_logits": [
                {"id": int(i), "logit": float(v)}
                for v, i in zip(top.values.tolist(), top.indices.tolist())
            ],
            "logit_tolerance": 0.05,
            "max_new_tokens": MAX_NEW_TOKENS,
            "generated_ids": generated,
            "generated_text": tokenizer.decode(generated, skip_special_tokens=True),
        },
    )


if __name__ == "__main__":
    main()
