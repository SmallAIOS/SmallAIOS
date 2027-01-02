# Safetensors Session Integration Contract

This document describes how the safetensors-backed `Session` produced by
`openspec/changes/safetensors-model-loader-v1` integrates with the
`llm-api-translation-v1` change (tokenizer, generation loop, and
OpenAI/Anthropic HTTP translators). It exists so that when
`llm-api-translation-v1` is implemented, the generation loop can be
wired against the real `Session` API without archaeology.

## Session API for LLM clients

`Session` exposes two execution paths, discriminated by
`Session::kind() -> SessionKind`:

| `SessionKind` | Constructor               | Execution path                                | KV cache ownership |
|---------------|---------------------------|-----------------------------------------------|---------------------|
| `Onnx`        | `Session::initialize(...)`| `executor::execute_graph` (CPU or GPU ops)    | **External** — caller threads `past_k`/`past_v` through inputs |
| `Safetensors` | `Session::from_safetensors(dir, cuda_rt)` | `cuda::execute_graph_gpu_with_weights` on device-resident weights | **Internal** — persistent `GpuKvCache` held by the `Session` |

Public accessors the `llm-generation` loop should rely on:

- `Session::kind() -> SessionKind`
- `Session::manages_kv_cache_internally() -> bool` — convenience flag
- `Session::run(&[InferenceInput]) -> Result<Vec<InferenceOutput>, SessionError>`
- `Session::reset_kv_cache() -> Result<(), SessionError>` (no-op for
  `Onnx` sessions, resets position counter for `Safetensors` sessions)
- `Session::input_names()` / `Session::output_names()`

### Input / output tensor contract

Both kinds accept token IDs as a host-side `Tensor` and return logits as
a host-side `Tensor`. The safetensors path transparently moves the
input to device, executes on GPU, and copies the output logits back to
host memory.

Per the synthetic Gemma graph built by `build_gemma_graph`:

- **Input**: `"input_ids"` — `Tensor { dtype: Int64, shape: [batch, seq_len] }`
- **Output**: `"logits"` (first entry of `output_names`) —
  `Tensor { dtype: BFloat16, shape: [batch, seq_len, vocab] }`

The ONNX path is model-dependent: its input and output names come from
the protobuf graph itself and `llm-generation` must inspect
`Session::input_names()` to determine which tensors to populate.

## Two KV cache management modes

### Mode A — ONNX Session (external KV threading)

The generation loop explicitly threads `past_key_values.{layer}.{k,v}`
through `InferenceInput`s and receives updated `present_key_values...`
through `InferenceOutput`s. This is the mainstream ONNX LLM pattern and
is what `llm-api-translation-v1` design §D5 currently describes.

```text
for token in prompt + sampled:
    inputs  = [input_ids_tensor, past_k_0, past_v_0, ..., past_k_L, past_v_L]
    outputs = session.run(&inputs)?
    logits  = outputs[0]
    past_k_{i}, past_v_{i} = outputs[i*2+1..]
```

### Mode B — Safetensors Session (internal KV management)

The `Session` allocates a `GpuKvCache` at construction time (sized for
`min(config.max_position_embeddings, 2048)`) and mutates it across
successive `run()` calls via interior mutability on
`Arc<Mutex<GpuKvCache>>`. The generation loop MUST NOT attempt to
construct or thread KV tensors — they are not part of the graph's
input/output signature.

Recommended calling pattern for `llm-generation` when
`session.manages_kv_cache_internally()` is `true`:

```text
session.reset_kv_cache()?;          // start of a new completion
for token in prompt:                // prefill
    outputs = session.run(&[token_id_tensor_of(token)])?;
for _ in 0..max_new_tokens:         // decode
    outputs = session.run(&[token_id_tensor_of(last_sampled)])?;
    logits  = &outputs[0].tensor;
    next    = sample(logits);
    if next == eos { break; }
```

Prefill may also batch the whole prompt in a single `run()` call with
`shape = [1, prompt_len]`; the safetensors executor handles that the
same way.

The generation loop should branch based on
`Session::manages_kv_cache_internally()`:

```rust
let outputs = if session.manages_kv_cache_internally() {
    // Mode B: single input, Session owns KV state.
    session.run(&[input_ids_input])?
} else {
    // Mode A: thread past_k/past_v through inputs.
    session.run(&build_inputs_with_kv(&input_ids, &past_kv))?
};
```

## CPU decoder session (Granite)

Built with `safetensors` alone — no `cuda`, no GPU runtime —
`smallaios_onnx_rt::model_loader::CpuDecoderSession` loads a model
directory and runs it on the CPU:

```rust
use smallaios_onnx_rt::llm::DecoderStep;
use smallaios_onnx_rt::model_loader::CpuDecoderSession;

let mut session = CpuDecoderSession::open("models/granite")?;
let logits = session.prefill(&prompt_tokens)?;   // last position, vocab_size values
let logits = session.step(next_token)?;          // one token, cache reused
session.reset();
```

It implements `DecoderStep`, so `llm::GenerationLoop` drives it exactly
as it drives an ONNX session, and the container's chat endpoints serve
it (below). It is not a `Session`: there is no tensor-level
`/v1/inference` access to it.

**What it loads.** `config.json` must declare `GraniteForCausalLM`
(Granite 3) or a dense, attention-only `GraniteMoeHybridForCausalLM`
(Granite 4.0 without the "h": `granite-4.0-350m`, `-1b`, `-micro`).
Models with state-space layers (the "h" variants) or expert layers, the
`GraniteMoe*` class, biased projections and activations other than SiLU
are refused with an error that says which.
Weights are `model.safetensors` or a sharded set with
`model.safetensors.index.json`, in BF16 or F32. A checkpoint without
`lm_head.weight` uses the embedding matrix for the output projection.

**Memory.** Embedding and projection matrices are read in place from
the memory mapping in their stored precision; they are never copied or
widened. The session materialises only the norm weights, the rotary
tables and three scalars. Activations are `f32`. Resident memory is the
mapped pages the kernel keeps plus the key/value cache, which grows by
`2 × layers × kv_heads × head_dim × 4` bytes per token.

**Key/value cache.** Owned by the session, one pair of tensors per
layer. `prefill` always starts from an empty cache; `step` extends it.
A call that would pass `max_position_embeddings` returns
`DecoderError::ContextOverflow` before anything runs, and a call that
fails leaves the cache as it was.

**Limits.**

- Scalar kernels, parallel across CPU cores for large projections; no
  SIMD yet (`llm-operator-contract-v1`). Expect seconds per token on a
  multi-billion-parameter checkpoint.
- Each step copies every layer's cache once (the attention operator
  returns a new, longer tensor), so a step costs time proportional to
  the tokens already seen.
- One sequence at a time; the container serialises requests per model.
- Granite only. Gemma on CPU is not wired.

**Container layout.** A chat-capable safetensors directory holds:

```
models/granite/
├── config.json
├── model.safetensors            (or shards + model.safetensors.index.json)
├── tokenizer.json
└── prompt_template.json         (optional; overrides the built-in Granite template)
```

Build the container with `--features safetensors`. Directories that
cannot be loaded are logged with the reason and skipped.

**Streaming.** Both chat endpoints (`/v1/chat/completions`,
`/v1/messages`) answer a request with `"stream": true` as server-sent
events over chunked transfer encoding, in the OpenAI
(`chat.completion.chunk` … `data: [DONE]`) or Anthropic
(`message_start` … `content_block_delta` … `message_stop`) event format.
Text is sent as it is generated; if the client disconnects, generation
stops at the next token.

```bash
curl -N localhost:8080/v1/chat/completions -H 'content-type: application/json' -d '{
  "model": "granite", "stream": true, "max_tokens": 64,
  "messages": [{"role": "user", "content": "Hello"}]}'
```

**Memory budget.** At start-up the container compares model weight
sizes with the memory available to it (on Linux `MemAvailable`, capped
by the control-group limit) and refuses a model once the total accepted
so far plus that model would pass 80% of it, logging `model too large: …
exceeds the … memory budget`. Models are considered in file-name order,
so the budget is cumulative and the outcome is deterministic. Sizes
follow symbolic links. Set `SMALLAIOS_MAX_MODEL_MB` to choose the limit
yourself. A model that fits but whose key/value cache at a full context
window might not is loaded with a warning.

**Request limits.** A request body larger than 4 MiB is refused with
`413` before it is read. Writes to a client time out after 10 seconds,
which cancels a streamed generation whose client has stopped reading.
The timeout is per write, and the server handles one connection at a
time, so a slow reader can still hold it for the length of a generation.

**Message content is never control text.** Role markers and other added
tokens are recognised only in the template's own text. The same
characters typed inside a message are tokenized as ordinary text, so a
client cannot forge a system turn or end a turn early. As a side effect,
a tokenizer that registers ordinary words as added tokens will tokenize
those words in message content with its normal vocabulary.

**Context window for ONNX chat models.** The limit is read from a
`config.json` beside the model (`<name>.config.json` or
`<name>/config.json`; `max_position_embeddings`, `n_positions` or
`n_ctx`). Without one the prompt length is not checked and start-up says
so.

**Verification.** `onnx-rt/tests/fixtures/starry-night/` is a made-up two-layer
model with random weights, built like a Granite model and generated by `tools/starry-night-fixture/generate.py`
together with the reference implementation's logits. The CPU session
matches them to about 2e-6 (tolerance 1e-3), and matches its greedy
continuation of a chat prompt token for token.

The real checkpoint the work is pinned to is
`ibm-granite/granite-4.0-350m` (352 M parameters, 705 MB, Apache-2.0).
`onnx-rt/tests/fixtures/granite-4.0-350m/` records its configuration,
tensor table, reference token ids and reference output; the opt-in
tests in `onnx-rt/tests/granite_checkpoint.rs` run SmallAIOS against a
local copy:

```bash
mkdir granite-4.0-350m && cd granite-4.0-350m
for f in config.json tokenizer.json model.safetensors; do
  curl -LO https://huggingface.co/ibm-granite/granite-4.0-350m/resolve/bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2/$f
done
cd -
SMALLAIOS_GRANITE_DIR=$PWD/granite-4.0-350m \
  cargo test --release -p smallaios-onnx-rt --features safetensors \
  --test granite_checkpoint -- --ignored --nocapture
```

Two of these tests let the model answer from its weights in the order of our
GPU kernel `mv_panel`, once with a stand-in on the CPU and once with the kernel
on this PC's NVIDIA GPU. The second needs the kernels as well
(`python3 scripts/build_gpu_kernels.py --gpu sm_86 --out DIR`, then
`SMALLAIOS_KERNELS=DIR/kernels-sm_86.cubin`); skip it with
`--skip gpu_of_this_pc`.

Results of the first run — same answer and logits as the reference, a
few tokens per second on four CPU cores — are in
`docs/benchmarks/granite-cpu-m0.md`. To chat with it, put the same
directory under `SMALLAIOS_MODEL_DIR` and start a container built with
`--features safetensors`; the model name is the directory name.

## Gemma 4 prompt template

`llm-api-translation-v1` design §D4 lists the Gemma 3 template:

```text
<start_of_turn>user\n{user}<end_of_turn>\n<start_of_turn>model\n
```

This same template is used for Gemma 4 (the HuggingFace `chat_template`
field in `tokenizer_config.json` for `google/gemma-4-*-it` checkpoints
is identical to Gemma 2/3: turn-based with `<start_of_turn>` /
`<end_of_turn>` wrappers and a `model` turn marker). No per-family
override is needed for Gemma 4 on top of the Gemma 3 template.

A few caveats for `llm-generation` to keep in mind:

1. **System prompts.** Gemma does not have a dedicated `system` role in
   its chat template. When the OpenAI request contains a `system`
   message, `llm-api-translation-v1` should either prepend it to the
   first user turn or drop it with a warning. This is spec'd in
   `llm-api-translation-v1/specs/llm-tokenizer/spec.md` scenario
   "Gemma prompt format".
2. **BOS token.** Gemma tokenizers prepend `<bos>` automatically.
   Callers should pass `add_special_tokens = true` on the initial
   prefill and `false` on each per-token decode step so `<bos>` is not
   re-emitted.
3. **Multi-turn continuation.** For a multi-turn conversation, the full
   history must be re-tokenized each request unless the generation loop
   can reuse a persisted `Session` whose `GpuKvCache` still holds the
   previous turn. For the initial `llm-api-translation-v1` milestone we
   recommend the simple path: `reset_kv_cache()` at the start of each
   request, re-prefill the full history.

If `llm-api-translation-v1` ships with a different template, update
both that change and this document in lockstep. This file is the
single source of truth for the safetensors/LLM interface contract.

## Error contract

`Session::run()` and `Session::from_safetensors()` both return
`SessionError`. The `llm-generation` loop should surface these as
`InferenceError::ModelError(String)` to the HTTP layer.

For safetensors sessions specifically:

- `SessionError::InvalidModel(String)` — bad `config.json`, missing
  weight file, or unsupported architecture. Raised only from
  `from_safetensors`, never from `run`.
- `SessionError::ExecutionFailed(String)` — GPU dispatch error, missing
  GPU operator, or CUDA error during `run()`. The string message
  contains enough detail to pinpoint the failing operator (the Section
  5 executor includes `"no GPU implementation for {op}"` for
  unsupported ops).

## References

- `onnx-rt/src/session.rs` — `Session`, `SessionKind`,
  `Session::from_safetensors`, `Session::run`, `Session::reset_kv_cache`,
  `Session::kind`, `Session::manages_kv_cache_internally`
- `onnx-rt/src/cuda/gpu_executor.rs` — GPU-resident forward pass
- `onnx-rt/src/cuda/kv_cache.rs` — `GpuKvCache`
- `openspec/changes/safetensors-model-loader-v1/` — this change
- `openspec/changes/llm-api-translation-v1/` — sister change (unimplemented as of 2026-04-12)
