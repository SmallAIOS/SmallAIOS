# gpu-resident-execution Specification

## Purpose
Defines the execution path that keeps every intermediate tensor of a
transformer forward pass, and the key/value cache of earlier tokens, in GPU
memory, and that fails early when no GPU is available. Only partly
implemented: `onnx-rt` does not compile at present with the `cuda` and
`safetensors` features together, and the attention path that the Gemma graph
uses does not read or fill the cache.

## Requirements
### Requirement: GPU-only operator dispatch
The GPU-resident executor SHALL dispatch every operator in a forward pass to a GPU implementation, with no silent host fallback, and SHALL support the full Gemma / Llama / Qwen transformer operator set.

#### Scenario: Supported operator dispatch
- **WHEN** an operator is encountered during a GPU-resident forward pass and the operator kind is one of `MatMul`, `Gemm`, `MatMulInteger`, `Conv`, `Gather`, `Add`, `Mul`, `Silu`, `RMSNormalization`, `RotaryEmbedding`, or `GroupQueryAttention`
- **THEN** `dispatch_gpu_node` SHALL route the node to the corresponding GPU implementation
- **AND** SHALL produce a `DeviceTensor` output that is fed to the next operator without host transfer

#### Scenario: Unsupported operator fail-fast
- **WHEN** an operator is encountered during a GPU-resident forward pass and no GPU implementation exists
- **THEN** the dispatcher SHALL return a `CudaError` naming the operator kind and the node name
- **AND** SHALL NOT call `cudaMemcpy(DeviceToHost)` on the operator's inputs
- **AND** SHALL NOT invoke a CPU implementation as a silent fallback

#### Scenario: Forward pass completes through the dispatcher
- **WHEN** a Gemma graph is executed via `execute_graph_gpu_with_weights` end-to-end
- **THEN** every node SHALL be dispatched via one of the supported GPU paths above
- **AND** the final output tensor SHALL contain logits of shape `[batch, seq_len, vocab_size]` as a `DeviceTensor`
- **AND** no intermediate tensor SHALL have been copied to host memory

### Requirement: KV cache threading through the GPU dispatcher
The GPU-resident executor SHALL thread an optional mutable reference to the session's `GpuKvCache` through to operators that require it.

#### Scenario: Attention dispatch with KV cache
- **WHEN** a `GroupQueryAttention` node is dispatched and the executor was called with `Some(&mut GpuKvCache)`
- **THEN** the dispatcher SHALL pass the mutable cache reference into the GQA wrapper
- **AND** the GQA wrapper SHALL append the current K/V and then read the full history via `KvView`
- **AND** the cache state SHALL be visible to the next `Session::run()` call

#### Scenario: Non-attention dispatch with KV cache present
- **WHEN** a non-attention node (e.g. `MatMul`, `Add`, `RMSNormalization`) is dispatched and the executor was called with `Some(&mut GpuKvCache)`
- **THEN** the dispatcher SHALL thread the mutable borrow through without touching the cache
- **AND** the cache SHALL remain unchanged after the node executes

#### Scenario: Executor called without a KV cache
- **WHEN** `execute_graph_gpu` or `execute_graph_gpu_with_weights` is called with `None` for the cache parameter and the graph contains no `GroupQueryAttention` nodes
- **THEN** the forward pass SHALL complete successfully
- **AND** the executor SHALL NOT require a cache to be present

#### Scenario: Attention without a cache on a test-only path
- **WHEN** `GroupQueryAttention` is dispatched and the executor was called with `None` for the cache parameter
- **THEN** the GQA wrapper SHALL compute attention using only the current step's K and V with `seq_len_kv = seq_len_q`
- **AND** this path SHALL be used only in unit tests, not in production `Session::run()` flows

### Requirement: Session-level KV cache integration
`Session::run_safetensors` SHALL lock its `Arc<Mutex<GpuKvCache>>` and thread the guard into the executor as a mutable reference for the duration of the forward pass.

#### Scenario: Session run acquires the cache mutex
- **WHEN** `Session::run_safetensors` is invoked
- **THEN** it SHALL lock the `Arc<Mutex<GpuKvCache>>` field before calling `execute_graph_gpu_with_weights`
- **AND** it SHALL pass `Some(&mut *guard)` as the cache parameter
- **AND** SHALL release the mutex when the forward pass returns

#### Scenario: Concurrent Session run is serialized
- **WHEN** two tasks attempt to call `Session::run_safetensors` on the same session concurrently
- **THEN** the second task SHALL block on the mutex until the first completes
- **AND** KV cache state SHALL remain consistent across both invocations

### Requirement: GPU-resident tensor execution
The runtime SHALL provide an execution path where intermediate tensors stay in GPU memory between operators for the entire forward pass, with no per-operator host↔device transfer.

#### Scenario: Forward pass with GPU residency
- **WHEN** `Session::run()` is invoked on a GPU-resident session with input tensors
- **THEN** the executor SHALL transfer inputs host→device once at the start
- **AND** all intermediate tensors SHALL be `DeviceBuffer`s that remain in GPU VRAM
- **AND** outputs SHALL be transferred device→host once at the end (or kept on device for the next call)
- **AND** SHALL NOT call `cudaMemcpy(DeviceToHost)` or `cudaMemcpy(HostToDevice)` between operators within a single forward pass

#### Scenario: GPU-only operator dispatch
- **WHEN** an operator is encountered during a GPU-resident forward pass
- **THEN** the executor SHALL dispatch to a GPU implementation of that operator
- **AND** SHALL fail with a clear error if no GPU implementation exists for a required operator (no silent CPU fallback during the forward pass)

### Requirement: GPU-resident KV cache
Sessions backed by GPU-resident execution SHALL maintain a per-layer KV cache in GPU memory that persists across `Session::run()` calls.

#### Scenario: KV cache initialization
- **WHEN** a GPU-resident session is created
- **THEN** the cache SHALL be allocated lazily on the first `Session::run()` call
- **AND** sized according to `max_position_embeddings`, `num_key_value_heads`, and `head_dim` from the model config

#### Scenario: KV cache append on each token
- **WHEN** `Session::run()` is called with a new query token
- **THEN** the new key and value tensors for that token SHALL be appended to the per-layer cache (in-place on GPU)
- **AND** the attention operator SHALL read from the full cached K and V history

#### Scenario: KV cache reset
- **WHEN** the caller invokes `Session::reset_kv_cache()` (or starts a new generation session)
- **THEN** the cache SHALL be cleared without freeing the underlying `DeviceBuffer` allocation
- **AND** subsequent calls SHALL begin appending from position 0

### Requirement: GPU-required session validation
Sessions that require GPU execution SHALL fail fast at creation if no GPU is available.

#### Scenario: GPU-required session without GPU
- **WHEN** a GPU-required session is created and no `CudaRuntime` is available
- **THEN** the creation SHALL return an error indicating the model requires a GPU
- **AND** SHALL NOT silently fall back to CPU execution
- **AND** the error message SHALL state which model required the GPU

#### Scenario: GPU-required session at boot
- **WHEN** the container loads a safetensors model directory at boot and no `CudaRuntime` is available
- **THEN** the container SHALL log an error identifying the model
- **AND** SHALL NOT add the model to the available sessions
- **AND** SHALL continue serving any other models that don't require GPU

