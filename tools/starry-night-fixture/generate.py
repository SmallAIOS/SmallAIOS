#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Generate the reduced Granite-shaped test fixture.

Writes a two-layer `GraniteForCausalLM` with small dimensions and seeded
random weights, plus the logits the reference implementation produces
for it. The Rust tests compare the SmallAIOS CPU decoder against these
numbers; nothing here is linked into SmallAIOS.

Usage:
    python tools/starry-night-fixture/generate.py onnx-rt/tests/fixtures/starry-night
    python tools/starry-night-fixture/generate.py --check onnx-rt/tests/fixtures/starry-night

`--check` regenerates into a temporary directory and fails unless every
file is byte-identical to the committed one.

Reference versions the committed files were produced with are recorded
in `reference.json`. Other versions may differ in the last bits of the
logits; the weights depend only on the seed and the random generator.
"""

import filecmp
import json
import sys
import tempfile
from pathlib import Path

import torch
import transformers
from safetensors.torch import save_file
from transformers import GraniteConfig, GraniteForCausalLM

SEED = 1
TOLERANCE = 1e-3
# Smallest gap allowed between the best and second-best logit wherever
# the tests compare token ids, so rounding differences cannot flip one.
MIN_MARGIN = 0.01

SPECIALS = ["<|end_of_text|>", "<|start_of_role|>", "<|end_of_role|>"]
# Byte-level vocabulary: "Ġ" is a space and "Ċ" a newline.
PLAIN = list("abcdefghijklmnopqrstuvwxyz") + ["Ġ", "Ċ"] + list("0123456789.,!?:;'-ABCDEFGHIJKLMNO")
VOCAB = SPECIALS + PLAIN
EOS_ID = 0

CONFIG = dict(
    architectures=["GraniteForCausalLM"],
    vocab_size=len(VOCAB),
    hidden_size=32,
    intermediate_size=64,
    num_hidden_layers=2,
    num_attention_heads=4,
    num_key_value_heads=2,
    max_position_embeddings=64,
    rms_norm_eps=1e-5,
    rope_theta=10000.0,
    hidden_act="silu",
    attention_bias=False,
    mlp_bias=False,
    tie_word_embeddings=True,
    # Granite's four scaling values, all away from their defaults.
    embedding_multiplier=12.0,
    attention_multiplier=0.25,
    residual_multiplier=0.22,
    logits_scaling=8.0,
    bos_token_id=EOS_ID,
    eos_token_id=EOS_ID,
    pad_token_id=EOS_ID,
)

FULL_PASS_IDS = [1, 23, 21, 8, 21, 3, 20, 2, 10, 11, 31, 4]
CHAT_MESSAGES = [
    {"role": "system", "content": "be brief."},
    {"role": "user", "content": "hi there"},
]
CHAT_MAX_TOKENS = 8


def render_chat(messages):
    text = ""
    for m in messages:
        text += f"<|start_of_role|>{m['role']}<|end_of_role|>{m['content']}<|end_of_text|>\n"
    return text + "<|start_of_role|>assistant<|end_of_role|>"


def encode(text):
    ids = []
    while text:
        for i, special in enumerate(SPECIALS):
            if text.startswith(special):
                ids.append(i)
                text = text[len(special):]
                break
        else:
            ch = {" ": "Ġ", "\n": "Ċ"}.get(text[0], text[0])
            ids.append(VOCAB.index(ch))
            text = text[1:]
    return ids


def tokenizer_json():
    return {
        "version": "1.0",
        "added_tokens": [
            {"id": i, "content": s, "special": True, "single_word": False,
             "lstrip": False, "rstrip": False, "normalized": False}
            for i, s in enumerate(SPECIALS)
        ],
        "normalizer": None,
        "pre_tokenizer": {"type": "ByteLevel", "add_prefix_space": False,
                          "trim_offsets": True, "use_regex": True},
        "decoder": {"type": "ByteLevel"},
        "model": {"type": "BPE", "vocab": {t: i for i, t in enumerate(VOCAB)}, "merges": []},
    }


def margin(logits):
    top = torch.topk(logits, 2).values
    return float(top[0] - top[1])


def generate(out: Path):
    out.mkdir(parents=True, exist_ok=True)
    torch.manual_seed(SEED)
    torch.set_num_threads(1)
    config = GraniteConfig(**CONFIG)
    model = GraniteForCausalLM(config).eval()

    with torch.no_grad():
        for name, param in model.named_parameters():
            if name.endswith("norm.weight") or "layernorm" in name:
                param.copy_(1.0 + 0.1 * torch.randn_like(param))
            elif name == "model.embed_tokens.weight":
                # Small, so the tied output projection does not simply
                # echo the last input token.
                param.copy_(0.1 * torch.randn_like(param))
            else:
                param.copy_(0.4 * torch.randn_like(param))
            # Checkpoints ship in BF16; make every value exactly representable.
            param.copy_(param.to(torch.bfloat16).to(torch.float32))
    model.tie_weights()

    weights = {
        name: tensor.to(torch.bfloat16).contiguous()
        for name, tensor in model.state_dict().items()
        if name != "lm_head.weight"  # tied to model.embed_tokens.weight
    }
    save_file(weights, str(out / "model.safetensors"), metadata={"format": "pt"})

    config_out = dict(CONFIG, model_type="granite", torch_dtype="bfloat16")
    (out / "config.json").write_text(json.dumps(config_out, indent=2, sort_keys=True) + "\n")
    (out / "tokenizer.json").write_text(
        json.dumps(tokenizer_json(), ensure_ascii=False, indent=1) + "\n", encoding="utf-8"
    )

    with torch.no_grad():
        logits = model(torch.tensor([FULL_PASS_IDS])).logits[0]

        prompt = render_chat(CHAT_MESSAGES)
        prompt_ids = encode(prompt)
        ids = list(prompt_ids)
        generated = []
        for _ in range(CHAT_MAX_TOKENS):
            step = model(torch.tensor([ids])).logits[0, -1]
            if margin(step) < MIN_MARGIN:
                raise SystemExit(f"greedy margin {margin(step):.4f} too small; change SEED")
            token = int(step.argmax())
            if token == EOS_ID:
                break
            generated.append(token)
            ids.append(token)

    reference = {
        "seed": SEED,
        "torch_version": torch.__version__.split("+")[0],
        "transformers_version": transformers.__version__,
        "tolerance": TOLERANCE,
        "tensors": {k: {"dtype": "BF16", "shape": list(v.shape)} for k, v in sorted(weights.items())},
        "full_pass": {
            "input_ids": FULL_PASS_IDS,
            "logits": [[float(f"{x:.8g}") for x in row] for row in logits.tolist()],
        },
        "chat": {
            "messages": CHAT_MESSAGES,
            "prompt": prompt,
            "prompt_ids": prompt_ids,
            "max_tokens": CHAT_MAX_TOKENS,
            "generated_ids": generated,
            "generated_text": "".join(VOCAB[t] for t in generated).replace("Ġ", " ").replace("Ċ", "\n"),
        },
    }
    (out / "reference.json").write_text(json.dumps(reference, indent=1) + "\n")


def main():
    args = sys.argv[1:]
    check = "--check" in args
    paths = [a for a in args if a != "--check"]
    if len(paths) != 1:
        raise SystemExit(__doc__)
    target = Path(paths[0])
    if not check:
        generate(target)
        return
    with tempfile.TemporaryDirectory() as tmp:
        generate(Path(tmp))
        names = ["config.json", "model.safetensors", "tokenizer.json", "reference.json"]
        _, mismatch, errors = filecmp.cmpfiles(tmp, target, names, shallow=False)
        if mismatch or errors:
            raise SystemExit(f"fixture differs from generator output: {mismatch + errors}")
    print("fixture matches generator output")


if __name__ == "__main__":
    main()
