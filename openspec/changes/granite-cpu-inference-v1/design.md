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

### D2: New `granite.rs` template on the existing `GraphBuilder`

One builder function, mirroring `build_gemma_graph`, differing in: no `1 + weight` RMSNorm transform, no sliding window, standard rotary embedding, and the four scalars applied as `Mul`/`Div` nodes (or folded into adjacent weights at load when that is exact). Rotary cos/sin tables are computed at build time as in Gemma.

*Alternative:* generalize `gemma.rs` into a parameterized decoder template. Deferred — it would touch a path validated on hardware for no M0 benefit. Revisit when a third family is added.

### D3: CPU safetensors sessions under `safetensors` alone

Add a constructor compiled under `safetensors` without `cuda` that builds the graph and runs it on the existing CPU executor. Architecture dispatch: Granite → `granite.rs`; Gemma on CPU is not wired in this change and returns the "unsupported on CPU" error listing Granite.

The CUDA constructor keeps its name and signature. The container chooses: CUDA runtime present → existing path; otherwise → CPU constructor.

### D4: Weights stay memory-mapped in stored precision

Granite checkpoints ship in BF16. Converting to f32 at load would double resident memory (roughly 4 bytes per parameter instead of 2). Initializers reference the mapped bytes; operators convert per element as they already do for Gemma. Task 3.1 audits every operator in the Granite graph for BF16 acceptance before the builder is finished, and adds BF16 support where a needed operator is f32-only.

*Trade-off:* per-element conversion costs time on a scalar executor. Accepted for M0.

### D5: Key/value cache as explicit graph inputs and outputs

The graph is built in "step" form: per layer, optional `past_k`/`past_v` inputs and `present_k`/`present_v` outputs. The session owns one cache buffer per layer sized for the configured maximum positions and exposes `prefill`, `step` and `reset`, implementing `DecoderStep` from `llm-api-translation-v1` D11. Prefill runs the same graph with a multi-token input and an empty cache.

*Alternative:* two graphs (prefill, step) as some exporters produce. Rejected: one graph with optional inputs is what `GraphBuilder::grouped_query_attention` already emits.

### D6: Verification without the model hub

- **Reduced fixture (runs in CI):** a two-layer Granite-shaped model with small dimensions and seeded random weights, generated by a script under `tools/`, with reference logits produced offline by the reference implementation and committed with a stated tolerance. Small enough to commit.
- **Tokenizer and template fixtures:** expected token IDs and the rendered chat prompt for a handful of strings, produced offline from the pinned checkpoint's tokenizer files and committed. Consumed by `llm-api-translation-v1` tasks 2.8 and 3.6a.
- **Real checkpoint (manual / opt-in):** an ignored test that reads a model directory from an environment variable, runs greedy decoding on a fixed prompt and compares the first tokens to committed expected IDs.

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
