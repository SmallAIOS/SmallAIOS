// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! CPU decoder session for safetensors models.
//!
//! [`CpuDecoderSession`] loads a model directory, builds its decoder
//! graph and runs it on the CPU, implementing
//! [`DecoderStep`](crate::llm::DecoderStep) so the generation loop can
//! drive it. No GPU runtime is involved.
//!
//! ## Why not `executor::execute_graph`
//!
//! The general executor copies every initializer into a fresh tensor on
//! each run. That is fine for the small ONNX models it was written for
//! and unusable for a multi-gigabyte checkpoint. This session instead
//! walks the same graph with the same operator implementations, except
//! that the two operators that touch a large weight — the embedding
//! `Gather` and the `Gemm` projections — read it straight from the
//! memory-mapped file, in its stored precision. Nothing large is ever
//! copied; activations and the key/value cache are the only allocations
//! that grow.
//!
//! ## Key/value cache
//!
//! The graph is in step form (see [`super::granite`]). The session
//! keeps each layer's `present_k`/`present_v` and feeds them back as
//! `past_k`/`past_v`. A call that would pass the model's maximum
//! position count is refused before anything runs, and a call that
//! fails leaves the cache as it was.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use std::path::Path;

use super::granite::{
    build_granite_graph, past_key_name, past_value_name, present_key_name, present_value_name,
    INPUT_IDS, LOGITS,
};
use super::{
    BuiltGraph, GraniteConfig, LoaderError, ModelArchitecture, MultiShardSafetensors,
    SafetensorsFile, TensorView, WeightSource,
};
use crate::graph::ExecutionNode;
use crate::llm::generation::{DecoderError, DecoderStep};
use crate::tensor::{DataType, Tensor, TensorShape};

/// Architectures [`CpuDecoderSession::open`] can run.
pub const SUPPORTED_ARCHITECTURES: &str =
    "Granite (GraniteForCausalLM, dense GraniteMoeHybridForCausalLM)";

/// Products below this size run on the calling thread.
const PARALLEL_THRESHOLD: usize = 1 << 20;

type Weights = Box<dyn WeightSource + Send + Sync>;

/// A safetensors decoder model running on the CPU.
pub struct CpuDecoderSession {
    graph: BuiltGraph,
    weights: Weights,
    /// Small owned tensors: norm weights, rotary tables, scalars.
    constants: BTreeMap<String, Tensor>,
    /// Per layer: cached keys and values, `None` before the first call.
    cache: Vec<Option<(Tensor, Tensor)>>,
    position: usize,
    max_positions: usize,
    vocab_size: usize,
    eos_token_id: Option<u32>,
    threads: usize,
}

impl CpuDecoderSession {
    /// Load a model directory: `config.json` plus `model.safetensors`
    /// or a sharded set with `model.safetensors.index.json`.
    ///
    /// Fails for an architecture with no CPU decoder, naming it and
    /// listing the supported ones.
    pub fn open<P: AsRef<Path>>(dir: P) -> Result<Self, LoaderError> {
        let dir = dir.as_ref();
        let config_path = dir.join("config.json");
        let config_json = std::fs::read_to_string(&config_path)
            .map_err(|e| LoaderError::Io(format!("{}: {e}", config_path.display())))?;
        match ModelArchitecture::detect(&config_json)? {
            ModelArchitecture::Granite => {}
            other => {
                let name = match other {
                    ModelArchitecture::Unknown(name) => name,
                    known => format!("{known:?}"),
                };
                return Err(LoaderError::InvalidConfig(format!(
                    "architecture '{name}' has no CPU decoder; supported: {SUPPORTED_ARCHITECTURES}"
                )));
            }
        }
        let config = GraniteConfig::from_json(&config_json)?;
        let weights: Weights = if dir.join("model.safetensors.index.json").exists() {
            Box::new(MultiShardSafetensors::open_dir(dir)?)
        } else {
            Box::new(SafetensorsFile::open(dir.join("model.safetensors"))?)
        };
        Self::from_granite(&config, weights)
    }

    /// Build a session from an already parsed Granite configuration
    /// and an open weight source.
    pub fn from_granite(config: &GraniteConfig, weights: Weights) -> Result<Self, LoaderError> {
        let graph = build_granite_graph(config, weights.as_ref())?;
        let mut constants = BTreeMap::new();
        for init in &graph.initializers {
            if init.raw_data.is_empty() {
                continue; // external: read from `weights` when used
            }
            let tensor = crate::executor::tensor_from_proto(init).ok_or_else(|| {
                LoaderError::UnsupportedDtype(format!("initializer '{}'", init.name))
            })?;
            constants.insert(init.name.clone(), tensor);
        }
        let eos_token_id = config.eos_token_id.and_then(|id| u32::try_from(id).ok());
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        Ok(Self {
            graph,
            weights,
            constants,
            cache: vec![None; config.num_hidden_layers],
            position: 0,
            max_positions: config.max_position_embeddings,
            vocab_size: config.vocab_size,
            eos_token_id,
            threads,
        })
    }

    /// Number of tokens the model has seen since the last reset.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The most tokens one sequence may hold.
    pub fn max_positions(&self) -> usize {
        self.max_positions
    }

    /// Size of the output vocabulary.
    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    /// End-of-sequence token id from `config.json`, if it declares one.
    pub fn eos_token_id(&self) -> Option<u32> {
        self.eos_token_id
    }

    /// The decoder graph this session runs.
    pub fn graph(&self) -> &BuiltGraph {
        &self.graph
    }

    /// Bytes of weight data the session holds outside the memory
    /// mapping: the small tensors it had to materialise.
    pub fn owned_weight_bytes(&self) -> usize {
        self.constants.values().map(|t| t.raw_data.len()).sum()
    }

    /// Feed `tokens` after everything already seen and return the
    /// logits for every one of them, `tokens.len() * vocab_size` values
    /// in row order. The cache advances only if the call succeeds.
    pub fn forward(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        if tokens.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        if self.position + tokens.len() > self.max_positions {
            return Err(DecoderError::ContextOverflow);
        }
        if let Some(&bad) = tokens.iter().find(|&&t| t as usize >= self.vocab_size) {
            return Err(DecoderError::Backend(format!(
                "token id {bad} is outside the vocabulary of {}",
                self.vocab_size
            )));
        }

        let mut values: BTreeMap<String, Tensor> = BTreeMap::new();
        let mut ids = Tensor::new(
            DataType::Int64,
            TensorShape::new(vec![1, tokens.len() as i64]),
            INPUT_IDS.to_string(),
        );
        ids.raw_data = tokens
            .iter()
            .flat_map(|&t| i64::from(t).to_le_bytes())
            .collect();
        values.insert(INPUT_IDS.to_string(), ids);

        for &index in &self.graph.graph.topological_order {
            let node = &self.graph.graph.nodes[index.index()];
            let outputs = self.run_node(node, &values).map_err(|e| {
                DecoderError::Backend(format!("{} ({}): {e}", node.name, node.op_type))
            })?;
            for (name, tensor) in node.outputs.iter().zip(outputs) {
                if !name.is_empty() {
                    values.insert(name.clone(), tensor);
                }
            }
        }

        let missing = |name: &str| DecoderError::Backend(format!("graph produced no '{name}'"));
        let logits = values.remove(LOGITS).ok_or_else(|| missing(LOGITS))?;
        let mut next_cache = Vec::with_capacity(self.cache.len());
        for layer in 0..self.cache.len() {
            let (k_name, v_name) = (present_key_name(layer), present_value_name(layer));
            let k = values.remove(&k_name).ok_or_else(|| missing(&k_name))?;
            let v = values.remove(&v_name).ok_or_else(|| missing(&v_name))?;
            next_cache.push(Some((k, v)));
        }

        let expected = tokens.len() * self.vocab_size * 4;
        if logits.data_type != DataType::Float || logits.raw_data.len() != expected {
            return Err(DecoderError::Backend(format!(
                "logits are {} with {} bytes, expected float with {expected}",
                logits.data_type.name(),
                logits.raw_data.len()
            )));
        }
        self.cache = next_cache;
        self.position += tokens.len();
        Ok(logits
            .raw_data
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect())
    }

    fn last_logits(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        let mut all = self.forward(tokens)?;
        Ok(all.split_off(all.len() - self.vocab_size))
    }

    /// Resolve one input name to an owned-tensor reference, if it is
    /// an activation, a constant or a cached key/value tensor.
    fn owned_input<'a>(
        &'a self,
        name: &str,
        values: &'a BTreeMap<String, Tensor>,
    ) -> Option<&'a Tensor> {
        if let Some(t) = values.get(name).or_else(|| self.constants.get(name)) {
            return Some(t);
        }
        self.cache.iter().enumerate().find_map(|(layer, slot)| {
            let (k, v) = slot.as_ref()?;
            if name == past_key_name(layer) {
                Some(k)
            } else if name == past_value_name(layer) {
                Some(v)
            } else {
                None
            }
        })
    }

    fn run_node(
        &self,
        node: &ExecutionNode,
        values: &BTreeMap<String, Tensor>,
    ) -> Result<Vec<Tensor>, String> {
        // Operators that read a mapped weight.
        match node.op_type.as_str() {
            "Gather" => {
                if let Some(table) = self.external(&node.inputs[0]) {
                    let ids = self
                        .owned_input(&node.inputs[1], values)
                        .ok_or("missing indices")?;
                    return gather_rows(&table, ids).map(|t| vec![t]);
                }
            }
            "Gemm" => {
                if let Some(weight) = self.external(&node.inputs[1]) {
                    let x = self
                        .owned_input(&node.inputs[0], values)
                        .ok_or("missing input")?;
                    return linear(x, &weight, self.threads).map(|t| vec![t]);
                }
            }
            _ => {}
        }

        // Everything else: the ordinary CPU operator. An input that
        // resolves to nothing is an absent optional input (an empty
        // name, or a cache input before the first call).
        let mut inputs: Vec<Option<&Tensor>> = Vec::with_capacity(node.inputs.len());
        for name in &node.inputs {
            if !name.is_empty() && self.external(name).is_some() {
                return Err(format!("operator cannot read mapped weight '{name}'"));
            }
            inputs.push(self.owned_input(name, values));
        }
        crate::executor::dispatch_node_with_domain(
            &node.op_type,
            &node.domain,
            &inputs,
            &node.attributes,
            node.outputs.len(),
            #[cfg(feature = "gpu")]
            None,
            #[cfg(feature = "cuda")]
            None,
        )
        .map_err(|e| format!("{e:?}"))
    }

    /// The mapped bytes of an external initializer, by name.
    fn external(&self, name: &str) -> Option<TensorView<'_>> {
        if name.is_empty() || self.constants.contains_key(name) {
            return None;
        }
        self.weights.tensor_view(name)
    }
}

impl DecoderStep for CpuDecoderSession {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        if tokens.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        self.reset();
        self.last_logits(tokens)
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        if self.position == 0 {
            return Err(DecoderError::EmptyPrompt);
        }
        self.last_logits(&[token])
    }

    fn reset(&mut self) {
        self.position = 0;
        for slot in &mut self.cache {
            *slot = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Kernels over mapped weights
// ---------------------------------------------------------------------------

/// Reads element `i` of a mapped float tensor as `f32`.
#[inline(always)]
fn element(data: &[u8], bf16: bool, i: usize) -> f32 {
    if bf16 {
        // BF16 is the top half of the f32 bit pattern.
        let bits = u16::from_le_bytes([data[2 * i], data[2 * i + 1]]);
        f32::from_bits(u32::from(bits) << 16)
    } else {
        f32::from_le_bytes([
            data[4 * i],
            data[4 * i + 1],
            data[4 * i + 2],
            data[4 * i + 3],
        ])
    }
}

fn is_bf16(view: &TensorView<'_>) -> Result<bool, String> {
    match view.dtype {
        DataType::BFloat16 => Ok(true),
        DataType::Float => Ok(false),
        other => Err(format!(
            "mapped weight is {}, expected a float type",
            other.name()
        )),
    }
}

fn float_tensor(dims: Vec<i64>, values: &[f32]) -> Tensor {
    let mut t = Tensor::new(DataType::Float, TensorShape::new(dims), String::new());
    t.raw_data = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    t
}

/// Embedding lookup: one `f32` row of `table` per index.
fn gather_rows(table: &TensorView<'_>, ids: &Tensor) -> Result<Tensor, String> {
    let bf16 = is_bf16(table)?;
    let [rows, width] = table.shape else {
        return Err("embedding table must be rank 2".to_string());
    };
    let (rows, width) = (*rows as usize, *width as usize);
    if ids.data_type != DataType::Int64 {
        return Err(format!(
            "indices are {}, expected int64",
            ids.data_type.name()
        ));
    }
    let count = ids.raw_data.len() / 8;
    let mut out = Vec::with_capacity(count * width);
    for chunk in ids.raw_data.chunks_exact(8) {
        let id = i64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        let row = usize::try_from(id)
            .ok()
            .filter(|&r| r < rows)
            .ok_or_else(|| format!("index {id} is outside the table of {rows} rows"))?;
        out.extend((0..width).map(|j| element(table.data, bf16, row * width + j)));
    }
    let mut dims = ids.shape.dims.clone();
    dims.push(width as i64);
    Ok(float_tensor(dims, &out))
}

/// `y = x · Wᵀ` with `W` stored `[out, in]`, as HuggingFace stores
/// linear layers. Each output is the dot product of one input row with
/// one contiguous weight row, so the weight is read in place with no
/// packing or transposition. Leading dimensions of `x` are kept.
fn linear(x: &Tensor, weight: &TensorView<'_>, threads: usize) -> Result<Tensor, String> {
    let bf16 = is_bf16(weight)?;
    let [out_width, in_width] = weight.shape else {
        return Err("projection weight must be rank 2".to_string());
    };
    let (out_width, in_width) = (*out_width as usize, *in_width as usize);
    if x.data_type != DataType::Float {
        return Err(format!("input is {}, expected float", x.data_type.name()));
    }
    if x.shape.dims.last().copied() != Some(in_width as i64) {
        return Err(format!(
            "input shape {:?} does not end in the weight's input width {in_width}",
            x.shape.dims
        ));
    }
    let input: Vec<f32> = x
        .raw_data
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    let rows = input.len() / in_width;
    let mut out = vec![0.0f32; rows * out_width];

    // Fills `chunk`, the outputs for weight rows `first..` of every
    // input row laid out `[row][weight row - first]`.
    let fill = |first: usize, count: usize, chunk: &mut [f32]| {
        for (r, x_row) in input.chunks_exact(in_width).enumerate() {
            for o in 0..count {
                let base = (first + o) * in_width;
                let mut sum = 0.0f32;
                for (j, &xv) in x_row.iter().enumerate() {
                    sum += xv * element(weight.data, bf16, base + j);
                }
                chunk[r * count + o] = sum;
            }
        }
    };

    let workers = threads.min(out_width).max(1);
    if workers == 1 || rows * out_width * in_width < PARALLEL_THRESHOLD {
        fill(0, out_width, &mut out);
    } else {
        // Split the weight rows across threads; each fills a private
        // buffer that is then interleaved back into row order.
        let per = out_width.div_ceil(workers);
        let parts: Vec<(usize, usize, Vec<f32>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|w| (w * per, per.min(out_width.saturating_sub(w * per))))
                .filter(|&(_, count)| count > 0)
                .map(|(first, count)| {
                    let fill = &fill;
                    scope.spawn(move || {
                        let mut chunk = vec![0.0f32; rows * count];
                        fill(first, count, &mut chunk);
                        (first, count, chunk)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("projection worker panicked"))
                .collect()
        });
        for (first, count, chunk) in parts {
            for r in 0..rows {
                out[r * out_width + first..r * out_width + first + count]
                    .copy_from_slice(&chunk[r * count..(r + 1) * count]);
            }
        }
    }

    let mut dims = x.shape.dims.clone();
    *dims.last_mut().expect("checked non-empty above") = out_width as i64;
    Ok(float_tensor(dims, &out))
}

#[cfg(test)]
mod tests {
    use super::super::granite::tests::{fixture, fixture_dir};
    use super::*;
    use crate::llm::json::Json;
    use crate::llm::{
        ChatMessage, ChatRole, FinishReason, GenerationConfig, GenerationLoop, PromptTemplate,
        SamplingParams, TemplateKind, Tokenizer,
    };

    fn session() -> CpuDecoderSession {
        CpuDecoderSession::open(fixture_dir()).unwrap()
    }

    fn reference() -> Json {
        let text = std::fs::read_to_string(fixture_dir().join("reference.json")).unwrap();
        Json::parse(&text).unwrap()
    }

    fn ids(json: &Json) -> Vec<u32> {
        json.as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u32().unwrap())
            .collect()
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn full_pass_matches_the_reference_logits() {
        let reference = reference();
        let tolerance = reference.get("tolerance").unwrap().as_f64().unwrap() as f32;
        let full = reference.get("full_pass").unwrap();
        let tokens = ids(full.get("input_ids").unwrap());
        let expected: Vec<f32> = full
            .get("logits")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap() as f32)
            })
            .collect();

        let mut s = session();
        let logits = s.forward(&tokens).unwrap();
        assert_eq!(logits.len(), tokens.len() * s.vocab_size());
        let diff = max_abs_diff(&logits, &expected);
        assert!(
            diff <= tolerance,
            "max |Δlogit| = {diff}, tolerance {tolerance}"
        );
        std::println!("granite-tiny full pass: max |Δlogit| = {diff:e}");
        // The reference values are not all alike, so agreement is not
        // vacuous.
        let spread = expected.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(spread > 100.0 * tolerance);
    }

    #[test]
    fn prefill_then_step_equals_a_full_pass() {
        let tokens = ids(reference()
            .get("full_pass")
            .unwrap()
            .get("input_ids")
            .unwrap());
        let vocab = session().vocab_size();
        for n in [1, 2, 5, tokens.len() - 1] {
            let mut full = session();
            let all = full.forward(&tokens[..=n]).unwrap();
            let expected = &all[n * vocab..];

            let mut stepped = session();
            stepped.prefill(&tokens[..n]).unwrap();
            let got = stepped.step(tokens[n]).unwrap();
            assert_eq!(stepped.position(), n + 1);
            let diff = max_abs_diff(&got, expected);
            assert!(diff <= 1e-4, "n = {n}: max |Δlogit| = {diff}");
        }
    }

    #[test]
    fn stepping_token_by_token_equals_one_prefill() {
        let tokens = ids(reference()
            .get("full_pass")
            .unwrap()
            .get("input_ids")
            .unwrap());
        let mut whole = session();
        let expected = whole.prefill(&tokens).unwrap();

        let mut stepped = session();
        let mut got = stepped.prefill(&tokens[..1]).unwrap();
        for &t in &tokens[1..] {
            got = stepped.step(t).unwrap();
        }
        assert!(max_abs_diff(&got, &expected) <= 1e-4);
    }

    #[test]
    fn reset_and_prefill_behave_like_a_fresh_session() {
        let tokens = ids(reference()
            .get("full_pass")
            .unwrap()
            .get("input_ids")
            .unwrap());
        let fresh = session().prefill(&tokens[..4]).unwrap();

        let mut s = session();
        s.prefill(&tokens).unwrap();
        s.reset();
        assert_eq!(s.position(), 0);
        assert_eq!(s.step(1), Err(DecoderError::EmptyPrompt));
        assert_eq!(s.prefill(&tokens[..4]).unwrap(), fresh);

        // prefill restarts by itself too.
        s.prefill(&tokens).unwrap();
        assert_eq!(s.prefill(&tokens[..4]).unwrap(), fresh);
        assert_eq!(s.position(), 4);
    }

    #[test]
    fn context_limit_is_an_error_and_leaves_the_cache_alone() {
        let mut s = session();
        let max = s.max_positions();
        let long: Vec<u32> = (0..=max as u32).map(|i| i % 7 + 3).collect();
        assert_eq!(s.prefill(&long), Err(DecoderError::ContextOverflow));

        s.prefill(&long[..max - 1]).unwrap();
        s.step(5).unwrap();
        assert_eq!(s.position(), max);
        assert_eq!(s.step(5), Err(DecoderError::ContextOverflow));
        assert_eq!(s.position(), max);
        // Every cache tensor holds exactly `max` positions.
        for slot in &s.cache {
            let (k, v) = slot.as_ref().unwrap();
            assert_eq!(k.shape.dims[2], max as i64);
            assert_eq!(v.shape.dims[2], max as i64);
        }
    }

    #[test]
    fn bad_input_is_rejected_without_advancing() {
        let mut s = session();
        assert_eq!(s.prefill(&[]), Err(DecoderError::EmptyPrompt));
        assert_eq!(s.forward(&[]), Err(DecoderError::EmptyPrompt));
        s.prefill(&[3, 4]).unwrap();
        let vocab = s.vocab_size() as u32;
        assert!(matches!(s.step(vocab), Err(DecoderError::Backend(m)) if m.contains("vocabulary")));
        assert_eq!(s.position(), 2);
    }

    #[test]
    fn weights_stay_in_the_mapping() {
        let s = session();
        let on_disk = std::fs::metadata(fixture_dir().join("model.safetensors"))
            .unwrap()
            .len();
        // No graph initializer carries projection or embedding bytes …
        for init in &s.graph().initializers {
            if init.dims.len() == 2 && !init.name.starts_with("rope.") {
                assert!(init.raw_data.is_empty(), "{} was copied", init.name);
                // … and what the kernels read is the stored tensor, in
                // its stored precision.
                let view = s.external(&init.name).unwrap();
                let (_, file) = fixture();
                assert_eq!(view.data, file.tensor_view(&init.name).unwrap().data);
                assert_eq!(view.dtype, DataType::BFloat16);
            }
        }
        // What the session owns is the norm weights, scalars and rotary
        // tables: far less than the checkpoint.
        assert!(s.owned_weight_bytes() > 0);
        assert!((s.owned_weight_bytes() as u64) < on_disk / 4);
    }

    #[test]
    fn mapped_views_point_into_the_file_mapping() {
        // Two views of the same tensor are the same bytes at the same
        // address: nothing is copied on access.
        let s = session();
        let a = s.external("model.embed_tokens.weight").unwrap();
        let b = s.external("model.embed_tokens.weight").unwrap();
        assert_eq!(a.data.as_ptr(), b.data.as_ptr());
        assert_eq!(a.dtype, DataType::BFloat16);
    }

    #[test]
    fn unsupported_architectures_are_named_with_the_supported_list() {
        let dir =
            std::env::temp_dir().join(format!("smallaios-cpu-decoder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (arch, shown) in [
            ("Gemma3ForCausalLM", "Gemma3"),
            ("MambaForCausalLM", "MambaForCausalLM"),
        ] {
            std::fs::write(
                dir.join("config.json"),
                format!(r#"{{"architectures":["{arch}"]}}"#),
            )
            .unwrap();
            let err = CpuDecoderSession::open(&dir).err().unwrap();
            assert!(
                matches!(&err, LoaderError::InvalidConfig(m)
                    if m.contains(shown) && m.contains("Granite (GraniteForCausalLM")),
                "{err:?}"
            );
        }
        // A Granite config without weights fails on the weights.
        std::fs::copy(fixture_dir().join("config.json"), dir.join("config.json")).unwrap();
        assert!(matches!(
            CpuDecoderSession::open(&dir),
            Err(LoaderError::Io(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(
            CpuDecoderSession::open(&dir),
            Err(LoaderError::Io(_))
        ));
    }

    #[test]
    fn linear_kernel_agrees_across_precisions_and_thread_counts() {
        // 3 inputs of width 5 through a [7, 5] weight.
        let w: Vec<f32> = (0..35).map(|i| (i as f32 - 17.0) * 0.125).collect();
        let x: Vec<f32> = (0..15).map(|i| (i as f32) * 0.5 - 3.0).collect();
        let mut expected = vec![0.0f32; 21];
        for r in 0..3 {
            for o in 0..7 {
                expected[r * 7 + o] = (0..5).map(|j| x[r * 5 + j] * w[o * 5 + j]).sum();
            }
        }
        let input = float_tensor(vec![1, 3, 5], &x);
        let f32_bytes: Vec<u8> = w.iter().flat_map(|v| v.to_le_bytes()).collect();
        let bf16_bytes = crate::tensor::f32_to_bf16(&w);
        let shape = [7i64, 5];
        for (dtype, data) in [
            (DataType::Float, &f32_bytes),
            (DataType::BFloat16, &bf16_bytes),
        ] {
            let view = TensorView {
                dtype,
                shape: &shape,
                data,
            };
            for threads in [1, 3, 16] {
                let out = linear(&input, &view, threads).unwrap();
                assert_eq!(out.shape.dims, vec![1, 3, 7]);
                let got: Vec<f32> = out
                    .raw_data
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                assert_eq!(got, expected, "{dtype:?} with {threads} threads");
            }
        }
        // Width mismatch is reported.
        let narrow = float_tensor(vec![1, 4], &[0.0; 4]);
        let view = TensorView {
            dtype: DataType::Float,
            shape: &shape,
            data: &f32_bytes,
        };
        assert!(linear(&narrow, &view, 1).is_err());
    }

    #[test]
    fn linear_kernel_parallel_path_matches_serial() {
        // Large enough to cross PARALLEL_THRESHOLD.
        let (out_w, in_w, rows) = (512usize, 1024usize, 3usize);
        let w: Vec<f32> = (0..out_w * in_w)
            .map(|i| ((i * 31 % 97) as f32 - 48.0) / 64.0)
            .collect();
        let x: Vec<f32> = (0..rows * in_w)
            .map(|i| ((i * 17 % 53) as f32 - 26.0) / 32.0)
            .collect();
        let bytes = crate::tensor::f32_to_bf16(&w);
        let shape = [out_w as i64, in_w as i64];
        let view = TensorView {
            dtype: DataType::BFloat16,
            shape: &shape,
            data: &bytes,
        };
        let input = float_tensor(vec![rows as i64, in_w as i64], &x);
        assert!(rows * out_w * in_w >= PARALLEL_THRESHOLD);
        let serial = linear(&input, &view, 1).unwrap();
        let parallel = linear(&input, &view, 5).unwrap();
        assert_eq!(serial, parallel);
    }

    #[test]
    fn gather_kernel_checks_indices() {
        let table = crate::tensor::f32_to_bf16(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let shape = [3i64, 2];
        let view = TensorView {
            dtype: DataType::BFloat16,
            shape: &shape,
            data: &table,
        };
        let mut ids = Tensor::new(DataType::Int64, TensorShape::new(vec![1, 2]), String::new());
        ids.raw_data = [2i64, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let out = gather_rows(&view, &ids).unwrap();
        assert_eq!(out.shape.dims, vec![1, 2, 2]);
        assert_eq!(out, float_tensor(vec![1, 2, 2], &[5.0, 6.0, 1.0, 2.0]));

        ids.raw_data = [3i64, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!(gather_rows(&view, &ids).unwrap_err().contains("outside"));
        ids.raw_data = [-1i64, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!(gather_rows(&view, &ids).is_err());
    }

    #[test]
    fn chat_prompt_and_greedy_output_match_the_reference() {
        let reference = reference();
        let chat = reference.get("chat").unwrap();
        let tokenizer = Tokenizer::from_json(
            &std::fs::read_to_string(fixture_dir().join("tokenizer.json")).unwrap(),
        )
        .unwrap();
        let template = PromptTemplate::builtin(TemplateKind::Granite);

        let messages: Vec<ChatMessage> = chat
            .get("messages")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                let role = match m.get("role").unwrap().as_str().unwrap() {
                    "system" => ChatRole::System,
                    "user" => ChatRole::User,
                    _ => ChatRole::Assistant,
                };
                ChatMessage::new(role, m.get("content").unwrap().as_str().unwrap())
            })
            .collect();
        let prompt = template.render(&messages);
        assert_eq!(prompt, chat.get("prompt").unwrap().as_str().unwrap());
        let prompt_ids = tokenizer.encode(&prompt);
        assert_eq!(prompt_ids, ids(chat.get("prompt_ids").unwrap()));

        let mut s = session();
        let config = GenerationConfig {
            max_tokens: chat.get("max_tokens").unwrap().as_u32().unwrap() as usize,
            eos_token_ids: s.eos_token_id().into_iter().collect(),
            stop_sequences: Vec::new(),
            sampling: SamplingParams::greedy(),
        };
        let output = GenerationLoop::new(&mut s, &tokenizer)
            .generate(&prompt_ids, &config, &mut |_| true)
            .unwrap();
        assert_eq!(output.tokens, ids(chat.get("generated_ids").unwrap()));
        assert_eq!(
            output.text,
            chat.get("generated_text").unwrap().as_str().unwrap()
        );
        assert_eq!(output.finish_reason, FinishReason::MaxTokens);
    }
}
