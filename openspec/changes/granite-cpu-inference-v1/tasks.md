# Tasks

## 1. Pin the checkpoint and fixtures

- [ ] 1.1 Select the checkpoint by the D1 rule and record its name, revision hash, licence, parameter count and on-disk size in `design.md` under D1; verified by the entry being present and the licence permitting redistribution of derived test fixtures
- [ ] 1.2 Commit the checkpoint's `config.json` as a test fixture and list every weight tensor name and dtype in a fixture file; verified by a unit test that parses the config fixture
- [ ] 1.3 Commit tokenizer fixtures: expected token IDs for at least five strings (ASCII, non-ASCII, special tokens) and the rendered chat prompt for a system+user conversation, with the script that produced them under `tools/`; verified by the files existing and the script documenting the reference version used
- [ ] 1.4 Add the reduced Granite-shaped fixture generator under `tools/` and commit the two-layer fixture weights plus reference logits and tolerance (D6); verified by the generator reproducing the committed files byte-for-byte from its seed
- [ ] 1.5 If 1.1–1.2 contradict D1/D2 (class name, extra layer types, tensor naming), update `design.md` and the affected specs before starting group 2; verified by `openspec validate granite-cpu-inference-v1`

## 2. Configuration and detection

- [ ] 2.1 Add `ModelArchitecture::Granite` and detection for the pinned class name; unit tests cover detection and the unsupported-architecture error text listing Granite
- [ ] 2.2 Add `GraniteConfig` with `from_json` and `validate`, including the four scaling scalars; unit tests cover the fixture config, each missing required field, and an inconsistent head count
- [ ] 2.3 Reject configurations declaring non-attention layers with a specific error; unit test with a synthetic hybrid config

## 3. Granite graph builder

- [ ] 3.1 Audit every operator the Granite graph will use for BF16 input support on CPU and add support where missing; verified by a unit test per operator added and a table of operators and status in `design.md`
- [ ] 3.2 Implement `build_granite_graph` in `onnx-rt/src/model_loader/granite.rs` (embedding, per-layer block, final norm, output projection with tied-weight fallback); unit tests assert node counts and tensor wiring on the reduced fixture
- [ ] 3.3 Apply the four scaling scalars per D2; unit test builds two graphs differing in one scalar and asserts the corresponding node or folded weight differs
- [ ] 3.4 Emit per-layer `past_k`/`past_v` inputs and `present_k`/`present_v` outputs (D5); unit test asserts the graph's declared inputs and outputs
- [ ] 3.5 Missing-tensor error names the tensor; unit test removes one weight from the fixture

## 4. CPU decoder session

- [ ] 4.1 Add the CPU safetensors session constructor under `safetensors` without `cuda` (D3); verified by `cargo test -p smallaios-onnx-rt --features safetensors` loading the reduced fixture
- [ ] 4.2 Full forward pass on the reduced fixture matches the committed reference logits within tolerance; this is the numerical-agreement test
- [ ] 4.3 Implement the per-layer cache and `prefill`/`step`/`reset`, implementing `DecoderStep`; test that prefill(N) then step equals a full pass over N+1 tokens within tolerance, for several N
- [ ] 4.4 Context-limit error at the configured maximum positions; unit test steps past the limit
- [ ] 4.5 Weights are referenced from the mapping, not copied (D4); verified by a test asserting initializer data pointers lie inside the mapped region for the large tensors
- [ ] 4.6 Document the CPU session and its limits in `docs/safetensors-integration.md`

## 5. Container wiring and CI

- [ ] 5.1 In `load_sessions`, fall back to the CPU constructor for safetensors directories when no CUDA runtime is available; update the existing `load_sessions_skips_safetensors_without_cuda` test to the new behaviour and add a test that an unloadable directory is skipped with a logged reason
- [ ] 5.2 Load `tokenizer.json` (and the chat template source) from the model directory alongside the weights and register them for the chat handlers; test with the fixtures from 1.3
- [ ] 5.3 Add a `safetensors` group to `ci/test-matrix.toml` with a test floor (D7) and the matching CI job; verified by `just test-group safetensors` passing locally and `just test-matrix` listing it
- [ ] 5.4 Update `CLAUDE.md` feature-flag notes for `onnx-rt`/`container` `safetensors` to say CPU sessions are supported for Granite

## 6. End-to-end acceptance (needs `llm-api-translation-v1` groups 2–5 and tasks 7.1, 7.3)

- [ ] 6.1 Integration test: container built with `safetensors`, reduced fixture as the model, POST to `/v1/chat/completions` with `temperature: 0`; response has the OpenAI schema and the generated token IDs equal the committed expected IDs
- [ ] 6.2 Opt-in real-checkpoint test (ignored by default, model directory from an environment variable): greedy decode of a fixed prompt, first tokens equal committed expected IDs; record prefill and decode tokens-per-second and peak resident memory in `docs/benchmarks/`
- [ ] 6.3 Run 6.2 once on an x86-64 host with the pinned checkpoint and commit the recorded numbers; this is the M0 demonstration
- [ ] 6.4 `just fmt-check`, `just clippy`, `just test` and `just test-group safetensors` pass
