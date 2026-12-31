# granite-4.0-350m reference fixtures

Recorded from `ibm-granite/granite-4.0-350m` at revision
`bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2`. The model is published by IBM
under the Apache License 2.0; `config.json` is copied from it unchanged
and the other files are derived from it.

| File | Contents |
|------|----------|
| `config.json` | The checkpoint's configuration, verbatim |
| `tensors.json` | Name, type and shape of every weight tensor; size and SHA-256 of `model.safetensors` |
| `tokenizer_cases.json` | Strings with the reference tokenizer's ids and decodes; rendered chat prompts with ids |
| `reference.json` | Strongest next-token logits after a chat prompt and the greedy continuation; the two strongest logits at each token of the answer, and the margin for "differs by rounding" (see below) |

The weights (705 MB) and `tokenizer.json` (7 MB) are not stored here.
Regenerate with `tools/llm-fixtures/granite_reference.py`; the tests
that need the real files are in `onnx-rt/tests/granite_checkpoint.rs`.

## The margin in `reference.json`

`llm-host-comparison-v1` compares other engines with this answer. They
calculate with 16-bit numbers in places, so the script
`bench/scripts/llm_hosts.py` lets one difference pass as "differs by
rounding": the engine's token is the reference's second choice
(`step_top_logits`), and the two logits are closer than `rounding_margin`.

The margin is twice the largest change of a logit when the same model runs
with bfloat16 instead of float32 activations, over all logits of the
vocabulary at all 8 tokens of the answer, with the answer fed in.
`rounding_margin_basis` holds the figures behind it, and the smaller value
that follows if only the two strongest logits at each token are counted.
`tools/llm-fixtures/test_granite_reference.py` checks that the margin follows
from them and that the 8 tokens are unchanged.

Logits differ in their last digits from one PC to another, with the same
versions of torch and transformers. The tokens do not.
