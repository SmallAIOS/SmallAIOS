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
    reference.json        greedy continuation of a chat prompt, the
                          strongest logits after the prompt, the two
                          strongest logits at each token of the answer,
                          and the margin below which another engine's
                          second choice counts as rounding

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
STEP_LOGITS = 2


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


def answer_logits(model, prompt_ids, generated):
    """Logits for each token of the answer, with the reference answer fed in.

    One pass over prompt and answer: row i holds the logits from which token
    i of the answer is chosen. Row 0 comes from the prompt alone.
    """
    import torch

    ids = torch.tensor([prompt_ids + generated[:-1]])
    with torch.no_grad():
        return model(ids).logits[0, len(prompt_ids) - 1:].float().tolist()


def rounding_margin(exact, rounded, generated):
    """The two strongest logits at each token, and the margin of llm-host-comparison-v1.

    `exact` are the logits with float32 activations, `rounded` those with
    bfloat16 activations, both for the same input tokens: one row of plain
    numbers for each token of the answer. The margin is twice the largest
    change of a logit between the two. A choice can turn only if the first
    logit falls and the second rises, each by no more than the largest change,
    so a gap of the margin or more cannot be closed by rounding of this size.

    Two readings of "a logit" are recorded. The margin uses the wider one, all
    logits of the vocabulary at all tokens of the answer, which is what the
    design's sentence says. The narrower one, the two strongest at each token,
    is beside it.

    Returns (step_top_logits, margin, basis).
    """
    if len(exact) != len(generated) or len(rounded) != len(generated):
        raise SystemExit("the logit tables do not have one row for each answer token")
    steps, table = [], []
    for row, (a, b, token) in enumerate(zip(exact, rounded, generated)):
        if len(a) != len(b) or len(a) < STEP_LOGITS:
            raise SystemExit("the logit tables do not have the same width")
        ids = sorted(range(len(a)), key=lambda i: (-a[i], i))[:STEP_LOGITS]
        if ids[0] != token:
            raise SystemExit("with the answer fed in, float32 does not choose the recorded tokens")
        table.append([{"id": i, "logit": a[i]} for i in ids])
        steps.append({
            "token": row,
            "gap_float32": a[ids[0]] - a[ids[1]],
            "bfloat16_logits": [b[i] for i in ids],
            "bfloat16_first_choice": max(range(len(b)), key=lambda i: (b[i], -i)),
            "largest_change_two_strongest": max(abs(b[i] - a[i]) for i in ids),
            "largest_change_all_logits": max(abs(y - x) for x, y in zip(a, b)),
        })
    largest_all = max(step["largest_change_all_logits"] for step in steps)
    largest_two = max(step["largest_change_two_strongest"] for step in steps)
    return table, 2.0 * largest_all, {
        "rule": "twice the largest change of a logit between float32 and bfloat16 activations, "
                "over all logits of the vocabulary at all tokens of the answer, the answer fed in",
        "largest_change_all_logits": largest_all,
        "largest_change_two_strongest": largest_two,
        "margin_if_only_the_two_strongest_counted": 2.0 * largest_two,
        "smallest_gap_float32": min(step["gap_float32"] for step in steps),
        "steps": steps,
    }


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
    exact = answer_logits(model, prompt_ids, generated)
    del model

    # The same model with bfloat16 activations, for the margin.
    model = AutoModelForCausalLM.from_pretrained(model_dir, dtype=torch.bfloat16)
    model.eval()
    rounded = answer_logits(model, prompt_ids, generated)
    with torch.no_grad():
        generated_rounded = model.generate(
            torch.tensor([prompt_ids]),
            max_new_tokens=MAX_NEW_TOKENS,
            do_sample=False,
        )[0, len(prompt_ids):].tolist()
    del model
    step_top_logits, margin, basis = rounding_margin(exact, rounded, generated)
    basis["bfloat16_generated_ids"] = generated_rounded
    basis["bfloat16_same_answer"] = generated_rounded == generated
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
            "step_top_logits": step_top_logits,
            "rounding_margin": margin,
            "rounding_margin_basis": basis,
        },
    )


if __name__ == "__main__":
    main()
