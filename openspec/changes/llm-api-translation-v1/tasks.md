> **Milestone M0 order (see design D10–D12).** This change is the text and
> serving half of M0; `granite-cpu-inference-v1` is the model half. The
> shortest path to "Granite answers a prompt" is groups 2 → 3 → 4 → 5, then
> 1.1/1.2/1.4 and 7.1/7.3/7.4 (OpenAI, non-streaming). Groups 6 and 8, the
> Anthropic tasks (1.3, 1.5, 7.2, 7.5) and streaming (7.6) follow and do not
> block the M0 demonstration.

## 1. Shared Internal Representation

- [x] 1.1 Create `container/src/chat_api.rs` with `ChatRequest`, `ChatResponse`, `ChatMessage`, `ChatRole`, `FinishReason`, `TokenUsage` structs
- [x] 1.2 Implement `ChatRequest::from_openai_json(body: &str)` — parse OpenAI Chat Completions request
- [x] 1.3 Implement `ChatRequest::from_anthropic_json(body: &str)` — parse Anthropic Messages request
- [x] 1.4 Implement `ChatResponse::to_openai_json(&self)` — serialize to OpenAI response format
- [x] 1.5 Implement `ChatResponse::to_anthropic_json(&self)` — serialize to Anthropic response format
- [x] 1.6 Unit tests for both request parsers and response serializers with reference JSON fixtures

## 2. BPE Tokenizer

- [x] 2.0 Add the `llm` module to `onnx-rt` (`#![no_std]` + `alloc`, no new dependencies, no `std` feature); verify with `cargo check -p smallaios-onnx-rt --no-default-features --features cpu --target aarch64-unknown-none`
- [x] 2.1 Create `onnx-rt/src/llm/tokenizer.rs` with `Tokenizer` struct
- [x] 2.2 Implement `Tokenizer::from_json(data: &str)` — parse HuggingFace `tokenizer.json` format (vocab, merges, added_tokens)
- [x] 2.3 Implement `Tokenizer::encode(text: &str) -> Vec<u32>` — BPE encoding with byte-fallback
- [x] 2.4 Implement `Tokenizer::decode(ids: &[u32]) -> String` — token ID to UTF-8 text
- [x] 2.5 Handle special tokens (BOS, EOS, PAD, model-specific) per `added_tokens` config
- [x] 2.6 Unit tests: encode/decode round-trip, special tokens, empty input, unicode, byte-fallback
- [ ] 2.7 Reference comparison test: encode a known string with the Llama tokenizer and compare token IDs against a hand-verified expected output
- [ ] 2.8 Reference comparison test for the Granite tokenizer: encode and decode the fixture strings from `granite-cpu-inference-v1` task 1.3 and compare token IDs against the committed expected IDs

## 3. Prompt Templates

- [x] 3.1 Create `onnx-rt/src/llm/prompt_templates.rs` with `PromptTemplate` trait and built-in registry
- [x] 3.2 Implement Llama 3 template (`<|begin_of_text|>` format)
- [x] 3.3 Implement Gemma template (`<start_of_turn>` format)
- [x] 3.4 Implement DeepSeek/Qwen ChatML template (`<|im_start|>` format)
- [x] 3.5 Implement generic ChatML fallback template
- [x] 3.6 Implement GPT-2 plain concatenation template
- [ ] 3.6a Implement the Granite template (`<|start_of_role|>…<|end_of_role|>…<|end_of_text|>` format); unit test compares the rendered prompt for a system+user conversation against the string committed in `granite-cpu-inference-v1` task 1.3
- [x] 3.7 Implement `PromptTemplate::from_json(path: &str)` for custom templates alongside model files
- [x] 3.8 Auto-detect template from model name or architecture metadata
- [x] 3.9 Unit tests for each template with sample conversations

## 4. Sampling

- [x] 4.1 Create `onnx-rt/src/llm/sampling.rs` with `Sampler` struct
- [x] 4.2 Implement temperature scaling (logits / temperature)
- [x] 4.3 Implement top-k filtering (keep only top-k logits)
- [x] 4.4 Implement top-p (nucleus) filtering (keep smallest set exceeding cumulative probability p)
- [x] 4.5 Implement greedy decoding (temperature = 0 → argmax)
- [x] 4.6 Implement deterministic sampling with seed for reproducibility
- [x] 4.7 Unit tests: greedy selects max, top-k filters correctly, top-p threshold, temperature scaling

## 5. Generation Loop

- [x] 5.1 Create `onnx-rt/src/llm/generation.rs` with `GenerationLoop` struct
- [x] 5.2 Implement the token-by-token generation loop: encode → run model → sample → check stop → append
- [x] 5.3 Implement EOS token detection (stop on model's EOS token ID)
- [x] 5.4 Implement stop-sequence detection (string-level comparison on decoded output)
- [x] 5.5 Implement max_tokens enforcement
- [x] 5.6 Define the `DecoderStep` trait the loop drives (`prefill(&[u32]) -> logits`, `step(u32) -> logits`, `reset()`), and implement it for ONNX sessions via `Session::run()`
- [x] 5.7 For ONNX sessions, thread KV cache between iterations (pass present_k/present_v from output to next input); safetensors CPU sessions implement `DecoderStep` in `granite-cpu-inference-v1` group 4 and own their cache
- [x] 5.8 Unit test: generation with a mock model that returns predictable logits
- [ ] 5.9 Integration test: generation with a real DistilGPT-2 model (uses test fixtures)

## 6. SSE Streaming

- [x] 6.1 Create `container/src/sse.rs` with SSE writer supporting chunked transfer encoding
- [x] 6.2 Implement OpenAI-format SSE emission (`data: {...}\n\n` + `data: [DONE]\n\n`)
- [x] 6.3 Implement Anthropic-format SSE emission (`event: content_block_delta\ndata: {...}\n\n`)
- [x] 6.4 Extend the HTTP server to support `Content-Type: text/event-stream` responses
- [x] 6.5 Unit tests for SSE formatting

## 7. HTTP Endpoint Handlers

- [x] 7.1 Add `handle_chat_completions(req, manager, tokenizer_registry)` in `handlers.rs`
- [x] 7.2 Add `handle_messages(req, manager, tokenizer_registry)` in `handlers.rs`
- [x] 7.3 Route `/v1/chat/completions` and `/v1/messages` in the HTTP server's dispatch
- [x] 7.4 Integration test: POST to `/v1/chat/completions` with a mock model, verify OpenAI response schema
- [x] 7.5 Integration test: POST to `/v1/messages` with a mock model, verify Anthropic response schema
- [x] 7.6 Integration test: streaming response with SSE verification

## 8. Model Memory Budget

- [x] 8.1 Add `MemoryBudget` struct to `container/src/config.rs`
- [x] 8.2 Implement platform-specific available RAM detection (macOS `hw.memsize`, Linux `/proc/meminfo`, bare-metal page count)
- [x] 8.3 Add pre-load size check in `ModelManager::load_directory()` (the manager has no `load_model()`) — reject with `ModelTooLarge` if model exceeds budget
- [x] 8.4 Add KV cache size estimate warning (advisory, not hard-reject)
- [x] 8.5 Configure budget via environment variable `SMALLAIOS_MAX_MODEL_MB` (default: 80% of RAM)
- [x] 8.6 Unit tests: budget check rejects oversized model, allows within-budget model, warns on KV estimate

## 9. Validation

- [x] 9.1 `just fmt` clean
- [x] 9.2 `just clippy --all-targets` clean
- [x] 9.3 `just test` all passing
- [x] 9.4 At least 40 new unit tests across tokenizer, sampling, generation, SSE, and API handlers
- [x] 9.5 Verify `/v1/inference` endpoint unchanged (regression test)
