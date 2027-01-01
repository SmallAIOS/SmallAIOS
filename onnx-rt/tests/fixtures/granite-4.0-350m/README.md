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
| `reference.json` | Strongest next-token logits after a chat prompt and the greedy continuation |

The weights (705 MB) and `tokenizer.json` (7 MB) are not stored here.
Regenerate with `tools/llm-fixtures/granite_reference.py`; the tests
that need the real files are in `onnx-rt/tests/granite_checkpoint.rs`.
