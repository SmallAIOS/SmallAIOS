# Design

## Context

See `proposal.md` for motivation. State of the code this design builds on:

- `onnx-rt/src/model_loader/` parses safetensors (single and sharded, memory-mapped), parses `config.json`, and has a programmatic `GraphBuilder` with helpers for RMSNorm, rotary embedding, grouped-query attention (emitting `present_k`/`present_v`) and SwiGLU. `gemma.rs` is the only architecture template. `ModelArchitecture` already has `Llama` and `Qwen` variants that nothing builds.
- `Session::from_safetensors` is compiled only under `safetensors` + `cuda`, takes an `Arc<CudaRuntime>`, and holds a `GpuKvCache`. There is no CPU equivalent.
- The CPU executor accepts BF16 tensors for the operators Gemma needs (main spec `onnx-cpu-execution`, "BF16 in CPU operators used by Gemma").
- The container skips safetensors directories unless built with `cuda,safetensors` and a CUDA runtime is present.
- No `ci/test-matrix.toml` group enables `safetensors`.
- `onnx-rt` has no SIMD kernels; CPU execution is scalar.

Constraints: `#![no_std]` + `alloc` for everything except file access; no new dependencies; clean-room (the reference implementation is used only offline to produce test fixtures).

## Goals / Non-Goals

**Goals:**
- A Granite attention-only checkpoint loads and generates correct tokens on CPU in the container.
- The CPU session is the numerical reference for later back ends.
- The existing Gemma/CUDA path is untouched.

**Non-Goals:**
- Speed. No tokens-per-second target; M0 records the number and `llm-operator-contract-v1` improves it.
- A generic "any Llama-like model" loader. Only Granite is wired end to end, though the builder is written so Llama is a small follow-up.
- Refactoring `gemma.rs`.

## Decisions

### D1: Target the `GraniteForCausalLM` family; pin one checkpoint in task group 1

Granite's dense models are, to the best of our knowledge at planning time, Llama-shaped decoders (pre-norm RMSNorm, rotary embeddings, grouped-query attention, SwiGLU MLP) plus four configuration scalars: an embedding multiplier, an attention multiplier, a residual multiplier and a logits scaling divisor. Granite 4.0 "H" variants add state-space layers and are rejected.

The checkpoint is chosen by rule, not by name: **the smallest Granite instruct checkpoint whose `config.json` declares `GraniteForCausalLM` and only attention layers.** Task 1.1 records the name, revision hash and licence in the change. If the smallest suitable checkpoint turns out to use a different class name with no non-attention layers, detection is extended to that name; the graph requirements do not change.

*Alternative:* name a checkpoint now. Rejected: the model hub was not reachable when this was written, and guessing a name risks planning around a hybrid variant.

**Pinned checkpoint (task 1.1, 2026-12-20).**

| | |
|---|---|
| Name | `ibm-granite/granite-4.0-350m` |
| Revision | `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2` |
| Licence | Apache-2.0 (permits redistributing the derived fixtures: `config.json` verbatim, the tensor table, token ids and logits) |
| Parameters | 352,379,904 |
| On disk | `model.safetensors`, 704,786,224 bytes, 226 tensors, all BF16 (SHA-256 `21bc1cca…3b6dfc`, full value in the fixture's `tensors.json`) |
| Tokenizer | byte-level BPE, 100,352 tokens, tiktoken `cl100k_base` split pattern |

**How the rule selected it.** The Granite instruct checkpoints on the hub fall into four groups:

- Granite 3.x 2b (`granite-3.3-2b-instruct` and earlier): `GraniteForCausalLM`, 2.5 billion parameters, 5.1 GB. The smallest checkpoint with exactly the class this change was planned around.
- Granite 3.x 1b/3b "a400m/a800m": `GraniteMoeForCausalLM` with 32–40 experts. Not dense.
- Granite 4.0 "h" (`-h-350m`, `-h-1b`, `-h-micro`, `-h-tiny`): `GraniteMoeHybridForCausalLM` with state-space layers. Rejected by D1.
- Granite 4.0 without "h" (`-350m`, `-1b`, `-micro`): the same class name, `GraniteMoeHybridForCausalLM`, but every entry of `layer_types` is `"attention"` and `num_local_experts` is 0.

The last group is the case this decision anticipated — a different class name with no non-attention layers — and `granite-4.0-350m` is the smallest instruct checkpoint in it, seven times smaller than the smallest `GraniteForCausalLM` one. Detection was extended to the class name; the configuration parser refuses the members of that class that are not dense attention-only models (`num_local_experts > 0`, any non-attention layer type, a position scheme other than rotary, a normalization other than RMSNorm).

**What differs from `GraniteForCausalLM` (task 1.5).** Read from the checkpoint and from the reference implementation (transformers 5.27.1):

- The MLP is stored as `shared_mlp.input_linear` (`[2·I, H]`) and `shared_mlp.output_linear` (`[H, I]`) instead of `mlp.gate_proj` / `mlp.up_proj` / `mlp.down_proj`. The reference splits the input projection's output in half, applies SiLU to the first half and multiplies by the second: the same arithmetic as gate/up with the two matrices stacked. `I` is `shared_intermediate_size`.
- Everything else is identical: pre-norm RMSNorm, the four scaling values at the same points, grouped-query attention with `attention_multiplier` as the scale, half-split rotary embedding, tied output projection (no `lm_head.weight` in the file).
- The chat template differs from Granite 3's: when the conversation does not open with a system message it inserts a fixed default one.

Both layouts are supported (`GraniteMlp::Separate` / `GraniteMlp::Shared`); the reduced fixture of D6 keeps exercising the Granite 3 layout in CI.

### D2: New `granite.rs` template on the existing `GraphBuilder`

One builder function, mirroring `build_gemma_graph`, differing in: no `1 + weight` RMSNorm transform, no sliding window, standard rotary embedding, and the four scalars applied as `Mul`/`Div` nodes (or folded into adjacent weights at load when that is exact). Rotary cos/sin tables are computed at build time as in Gemma.

*Alternative:* generalize `gemma.rs` into a parameterized decoder template. Deferred — it would touch a path validated on hardware for no M0 benefit. Revisit when a third family is added.

### D3: CPU safetensors sessions under `safetensors` alone

Revised 2026-12-20 during implementation.

A new type, `model_loader::CpuDecoderSession`, compiled under `safetensors` without `cuda`, builds the graph and runs it on the CPU. Architecture dispatch: Granite → `granite.rs`; anything else returns the "no CPU decoder" error listing Granite.

It is a separate type rather than a `Session` constructor because it does not run through `executor::execute_graph`. That executor copies every initializer into a fresh tensor on each run (`seed_value_map` → `tensor_from_proto`), which is fine for the small ONNX graphs it serves and would copy the whole checkpoint per generated token here. `CpuDecoderSession` walks the same `ExecutionGraph` in topological order and calls the same operator implementations (`dispatch_node_with_domain`) for every node except the two kinds that take a large weight, which it handles with kernels that read the memory mapping in place (D4).

The CUDA constructor keeps its name and signature. The container chooses: a tensor-level `Session` when CUDA is present, as before; otherwise the directory is loaded as a `CpuDecoderSession` and registered for the chat endpoints only (there is no `/v1/inference` access to it).

*Alternative considered:* teach `Tensor`/`TensorProto` to borrow their bytes so the general executor stops copying. Right in the long run and the natural home is `llm-operator-contract-v1`; too wide a change (every operator signature) for M0.

### D4: Weights stay memory-mapped in stored precision

Revised 2026-12-20 during implementation.

Granite checkpoints ship in BF16. Converting to f32 at load would double resident memory (roughly 4 bytes per parameter instead of 2). The builder therefore declares the embedding and projection matrices as *external* initializers (`GraphBuilder::add_external_initializer`): name, dtype and shape, no bytes. `CpuDecoderSession` resolves them by name from the `WeightSource` when a node uses them.

Activations are `f32` throughout, not BF16. The original plan — BF16 tensors flowing through every operator, converted per element — would have needed BF16 support added to `Gemm` and `GroupQueryAttention` and would have rounded every intermediate to 8 bits of mantissa for no memory benefit, since activations are small. Only weights are large, and only two operators read them.

Operator audit (task 3.1). Every operator in the Granite graph, what it receives, and how it runs:

| Operator | Large weight input | Runs as |
|---|---|---|
| `Gather` (embedding) | `[vocab, hidden]` BF16/F32, mapped | new kernel `gather_rows`: widens the selected rows to `f32` |
| `Cast` | — | existing operator; marks the embedding output as `f32` |
| `Gemm` (`transB`, 7 per layer + output head) | `[out, in]` BF16/F32, mapped | new kernel `linear`: one dot product per output against a contiguous weight row, read in place, no packing or transposition; threaded across cores above 2²⁰ multiply-adds |
| `RMSNormalization` | norm weight, one row, owned `f32` | existing operator |
| `GroupQueryAttention` (`do_rotary`, `scale`) | rotary tables, owned `f32` | existing operator; `scale` carries `attention_multiplier`, rotary positions follow the cache length |
| `Swish` | — | existing operator (SiLU) |
| `Mul`, `Add`, `Div` | scalars, owned `f32` | existing operators |

The existing CPU `Gemm` is rank-2 and `f32`-only and is not changed; it is never reached for a mapped weight. No existing operator needed BF16 support added.

*Trade-off:* per-element BF16 widening inside the dot product costs time on a scalar kernel. Accepted for M0.

### D5: Key/value cache as explicit graph inputs and outputs

The graph is built in "step" form: per layer, optional `past_k.<i>`/`past_v.<i>` inputs and `present_k.<i>`/`present_v.<i>` outputs. The session exposes `prefill`, `step` and `reset`, implementing `DecoderStep` from `llm-api-translation-v1` D11. Prefill runs the same graph with a multi-token input and no cache.

As implemented (2026-12-20) the session keeps each layer's `present` tensors and passes them back as `past`; it does not preallocate a buffer for the maximum positions. The attention operator returns a new, longer tensor each call, so a step copies each layer's cache once. The bound is enforced before the graph runs: a call that would exceed `max_position_embeddings` returns the context-limit error, so no cache tensor ever holds more positions than that. Preallocated in-place caches belong with the operator boundary in `llm-operator-contract-v1`.

*Alternative:* two graphs (prefill, step) as some exporters produce. Rejected: one graph with optional inputs is what the attention operator already supports.

### D6: Verification without the model hub

- **Reduced fixture (runs in CI):** `onnx-rt/tests/fixtures/starry-night/` — a two-layer Granite-shaped model (vocabulary 64, hidden 32, 4 heads over 2 key/value heads, all four scaling values away from their defaults, tied output head, BF16 weights) with seeded random weights, generated by `tools/starry-night-fixture/generate.py`. `reference.json` holds the reference implementation's logits for a 12-token pass, its greedy continuation of a rendered chat prompt, the versions used (torch 2.16.0, transformers 5.27.1) and the tolerance (1e-3; observed 2e-6). The fixture also carries a small byte-level `tokenizer.json` so the container test can run a chat request end to end. `generate.py --check` regenerates and compares byte for byte.
- **Tokenizer and template fixtures:** expected token IDs and the rendered chat prompt for a handful of strings, produced offline from the pinned checkpoint's tokenizer files and committed. Consumed by `llm-api-translation-v1` tasks 2.8 and 3.6a.
- **Real checkpoint (manual / opt-in):** an ignored test that reads a model directory from an environment variable, runs greedy decoding on a fixed prompt and compares the first tokens to committed expected IDs.

As built (2026-12-20): `onnx-rt/tests/fixtures/granite-4.0-350m/` holds the checkpoint's `config.json`, `tensors.json` (every tensor's name, type and shape, the file size and SHA-256), `tokenizer_cases.json` (38 strings with reference token ids and decodes, three rendered chat prompts with ids) and `reference.json` (the eight strongest next-token logits after a chat prompt and the greedy continuation), all written by `tools/llm-fixtures/granite_reference.py`. In CI the config, the tensor table (through the graph builder) and the rendered prompts are checked. The checks that need the 7 MB `tokenizer.json` or the weights are in `onnx-rt/tests/granite_checkpoint.rs`, ignored unless `SMALLAIOS_GRANITE_DIR` is set; the run of 2026-12-20 is recorded in `docs/benchmarks/granite-cpu-m0.md`.

### D7: CI group for `safetensors`

Add a `ci/test-matrix.toml` group enabling `smallaios-onnx-rt/safetensors` (and the container's `safetensors` feature) with a test floor, so the loader, the Granite builder and the CPU session are exercised on every PR. It is non-blocking like the other feature groups until branch protection is updated.

## Risks / Trade-offs

- [Granite details recalled, not read from the checkpoint] → Task group 1 pins config fields, tensor names, tokenizer type and chat template from the real files before builder code; D1's rule absorbs a class-name surprise.
- [Scalar CPU decode is slow; a multi-billion-parameter checkpoint may take seconds per token] → D1 picks the smallest checkpoint; acceptance is correctness; the measured rate is recorded for M1.
- [BF16 operator gaps] → Task 3.1 audit before builder completion.
- [Fixture logits depend on reference-implementation version] → Record the version and seed with the fixture; tolerance stated explicitly.
- [Schedule: 31 December 2026 is eleven days from planning] → Groups 1–4 here and groups 2–5 of `llm-api-translation-v1` are independent and can proceed in parallel; the demo needs only the OpenAI non-streaming path.

## Open Questions

- Whether Gemma should also get a CPU session through the same constructor. Deferrable: it changes no requirement here.
