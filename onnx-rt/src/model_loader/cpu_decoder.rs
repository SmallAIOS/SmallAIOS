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
//! position count, or that names a token outside the vocabulary, is
//! refused before anything runs and leaves the cache as it was; that
//! holds for a prefill too, which otherwise replaces the cache. A call
//! that fails while the graph runs leaves the cache it ran against: the
//! previous one for a step, an empty one for a prefill (which drops the
//! old cache before running, so that two are never held at once).
//!
//! ## Output head
//!
//! The generation loop only ever reads the logits of the last token it
//! fed, so `prefill` and `step` compute the final normalisation and the
//! vocabulary projection for that one position. A prompt costs one row
//! of logits, not one per token. [`CpuDecoderSession::forward`] still
//! returns every row, for comparison with reference logits.
//!
//! ## Another back end for the weights
//!
//! All products with a weight matrix go through one [`MatrixProduct`]. The
//! session's own works them out here, on the CPU;
//! [`CpuDecoderSession::through`] takes another one for as long as the caller
//! likes.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
#[cfg(feature = "safetensors")]
use std::path::Path;

use super::dot::dot;
use super::granite::{
    build_granite_graph_watched, past_key_name, past_value_name, present_key_name,
    present_value_name, FINAL_NORM, INPUT_IDS, LOGITS,
};
use super::panels::{PanelError, PanelLayout};
use super::products::{Helpers, Lane, MatrixProduct};
use super::{
    BuiltGraph, GraniteConfig, LoaderError, ModelArchitecture, Safetensors, ShardedSafetensors,
    TensorView, WeightSource,
};
#[cfg(feature = "safetensors")]
use super::{MultiShardSafetensors, SafetensorsFile};
use crate::graph::ExecutionNode;
use crate::llm::generation::{DecoderError, DecoderStep};
use crate::tensor::{DataType, Tensor, TensorShape};
use smallaios_sched_types::work_gate;

/// Architectures [`CpuDecoderSession::open`] can run.
pub const SUPPORTED_ARCHITECTURES: &str =
    "Granite (GraniteForCausalLM, dense GraniteMoeHybridForCausalLM)";

/// Products below this size run on the calling thread, unless the session is
/// told another size.
const PARALLEL_THRESHOLD: usize = 1 << 20;

/// Other cores for a session's products.
pub type SharedHelpers = Arc<dyn Helpers + Send + Sync>;

/// For which of its tokens a run computes the output head.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    All,
    Last,
    /// For none: only the cache is wanted.
    None,
}

type Weights = Box<dyn WeightSource + Send + Sync>;

/// Per layer: cached keys and values, `None` before the first call.
type KvCache = Vec<Option<(Tensor, Tensor)>>;

/// The session's own products: on the CPU, from the weights as stored.
struct CpuProducts {
    threads: usize,
    /// Products of fewer multiply-adds stay on the caller.
    threshold: usize,
    /// Other cores, if the session was given any.
    helpers: Option<SharedHelpers>,
}

impl CpuProducts {
    /// Without other cores, as a session is made.
    #[cfg(all(test, feature = "safetensors"))]
    fn alone(threads: usize) -> Self {
        Self {
            threads,
            threshold: PARALLEL_THRESHOLD,
            helpers: None,
        }
    }
}

/// A safetensors decoder model running on the CPU.
pub struct CpuDecoderSession {
    graph: BuiltGraph,
    weights: Weights,
    /// Small owned tensors: norm weights, rotary tables, scalars.
    constants: BTreeMap<String, Tensor>,
    /// Per layer: cached keys and values, `None` before the first call.
    cache: KvCache,
    position: usize,
    max_positions: usize,
    vocab_size: usize,
    eos_token_id: Option<u32>,
    threads: usize,
    prefill_chunk: usize,
    threshold: usize,
    helpers: Option<SharedHelpers>,
}

impl CpuDecoderSession {
    /// Load a model directory: `config.json` plus `model.safetensors`
    /// or a sharded set with `model.safetensors.index.json`.
    ///
    /// Fails for an architecture with no CPU decoder, naming it and
    /// listing the supported ones.
    #[cfg(feature = "safetensors")]
    pub fn open<P: AsRef<Path>>(dir: P) -> Result<Self, LoaderError> {
        let dir = dir.as_ref();
        let config_path = dir.join("config.json");
        let config_json = std::fs::read_to_string(&config_path)
            .map_err(|e| LoaderError::Io(format!("{}: {e}", config_path.display())))?;
        let config = granite_config(&config_json)?;
        let weights: Weights = if dir.join("model.safetensors.index.json").exists() {
            Box::new(MultiShardSafetensors::open_dir(dir)?)
        } else {
            Box::new(SafetensorsFile::open(dir.join("model.safetensors"))?)
        };
        Self::from_granite(&config, weights)
    }

    /// Load a model whose files are in memory already: the text of its
    /// `config.json`, and every other file by name. Uses the same names as
    /// a model directory and ignores files it does not need.
    pub fn from_files(
        config_json: &str,
        files: &[(&str, &'static [u8])],
    ) -> Result<Self, LoaderError> {
        Self::from_files_watched(config_json, files, &mut || true)
    }

    /// Most bytes of a `config.json`, a shard index or the header of a shard
    /// that [`Self::from_files_watched`] takes. Real ones have less than a
    /// tenth of this, and parsing takes many times their size in memory.
    pub const MAX_DESCRIPTION: usize = 1 << 20;

    /// As [`Self::from_files`], for a caller with little memory and something
    /// to look after meanwhile: refuses descriptions longer than
    /// [`Self::MAX_DESCRIPTION`], calls `go_on` again and again, and ends with
    /// [`LoaderError::Cancelled`] when it returns `false`.
    pub fn from_files_watched(
        config_json: &str,
        files: &[(&str, &'static [u8])],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self, LoaderError> {
        let short = |what: &str, bytes: u64| {
            if bytes > Self::MAX_DESCRIPTION as u64 {
                return Err(LoaderError::InvalidHeader(format!(
                    "{what} has {bytes} bytes, more than {}",
                    Self::MAX_DESCRIPTION
                )));
            }
            Ok(())
        };
        short("config.json", config_json.len() as u64)?;
        let config = granite_config(config_json)?;
        let find = |name: &str| {
            let (_, bytes) = files.iter().find(|(n, _)| *n == name)?;
            Some(*bytes)
        };
        let mut shard = |name: &str| {
            let bytes = find(name).ok_or_else(|| LoaderError::MissingShard(name.to_string()))?;
            if let Some(length) = bytes.first_chunk::<8>() {
                short(
                    &format!("the header of {name}"),
                    u64::from_le_bytes(*length),
                )?;
            }
            if !go_on() {
                return Err(LoaderError::Cancelled);
            }
            Safetensors::from_bytes(bytes)
        };
        let weights: Weights = match find("model.safetensors.index.json") {
            Some(index) => {
                short("the index", index.len() as u64)?;
                let index = core::str::from_utf8(index).map_err(|e| {
                    LoaderError::InvalidHeader(format!("index not valid UTF-8: {e}"))
                })?;
                Box::new(ShardedSafetensors::from_index(index, &mut shard)?)
            }
            None => Box::new(shard("model.safetensors")?),
        };
        Self::from_granite_watched(&config, weights, go_on)
    }

    /// Build a session from an already parsed Granite configuration
    /// and an open weight source.
    pub fn from_granite(config: &GraniteConfig, weights: Weights) -> Result<Self, LoaderError> {
        Self::from_granite_watched(config, weights, &mut || true)
    }

    fn from_granite_watched(
        config: &GraniteConfig,
        weights: Weights,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self, LoaderError> {
        let graph = build_granite_graph_watched(config, weights.as_ref(), go_on)?;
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
        #[cfg(feature = "std")]
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        #[cfg(not(feature = "std"))]
        let threads = 1;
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
            prefill_chunk: usize::MAX,
            threshold: PARALLEL_THRESHOLD,
            helpers: None,
        })
    }

    /// Feed a prompt at most `tokens` at a time. The answer is the same; each
    /// operator then takes no longer than that many tokens need, however long
    /// the prompt is, and so does the work gate wait no longer.
    pub fn with_prefill_chunk(mut self, tokens: usize) -> Self {
        self.prefill_chunk = tokens.max(1);
        self
    }

    /// Hand parts of the session's own large products to other cores, or to
    /// nobody again. Each result is still one dot product of the same two
    /// rows, so every logit keeps its bits, however many cores there are.
    /// Products that go [`Self::through`] another back end are not touched.
    pub fn set_helpers(&mut self, helpers: Option<SharedHelpers>) {
        self.helpers = helpers;
    }

    /// Share products from this many multiply-adds on, with other cores or
    /// threads. The usual value is 2^20.
    pub fn set_parallel_threshold(&mut self, multiply_adds: usize) {
        self.threshold = multiply_adds;
    }

    /// From how many multiply-adds on a product is shared.
    pub fn parallel_threshold(&self) -> usize {
        self.threshold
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
    ///
    /// This materialises a full row of logits per token, so it is meant
    /// for checking the model against a reference. Generation goes
    /// through [`DecoderStep::prefill`] and [`DecoderStep::step`], which
    /// compute the output head for the last token only.
    pub fn forward(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        let _work = work_gate::begin().map_err(DecoderError::Refused)?;
        self.run(&mut self.cpu(), tokens, Head::All)
    }

    /// The same model and sequence, with every product with a weight matrix
    /// worked out by `products` instead of the CPU's own code. If that fails,
    /// so does the call: the CPU does not step in.
    pub fn through<'a>(&'a mut self, products: &'a mut dyn MatrixProduct) -> Through<'a> {
        Through {
            session: self,
            products,
        }
    }

    /// The weights as they are stored.
    pub fn weights(&self) -> &dyn WeightSource {
        self.weights.as_ref()
    }

    /// The weight matrices that activations are multiplied with, in the order
    /// in which a token needs them.
    pub fn projections(&self) -> impl Iterator<Item = &str> {
        let graph = &self.graph.graph;
        let nodes = graph.topological_order.iter();
        nodes
            .map(|&index| &graph.nodes[index.index()])
            .filter(|node| node.op_type == "Gemm")
            .filter_map(|node| node.inputs.get(1).map(String::as_str))
            .filter(|name| self.external(name).is_some())
    }

    /// Products for a prompt of so many tokens whose results reach no logit, of the
    /// prompt or of any later token: two passes with equal logits say nothing about
    /// them.
    pub fn products_without_a_logit(&self, prompt: usize) -> usize {
        let of_token = |token| {
            let names = self.projections();
            names
                .filter(|name| !self.reaches_a_logit(name, token, prompt))
                .count()
        };
        (0..prompt).map(of_token).sum()
    }

    /// Whether this matrix's product for token `token` of so many can change a logit.
    /// In the last layer later tokens see only keys and values of the earlier ones.
    /// And the first token attends to itself alone, whatever its query is.
    fn reaches_a_logit(&self, name: &str, token: usize, prompt: usize) -> bool {
        let is_query = name.contains(".q_proj.");
        let last = format!("model.layers.{}.", self.cache.len().saturating_sub(1));
        let is_seen = name.contains(".k_proj.") || name.contains(".v_proj.");
        let is_unseen = name.starts_with(&last) && !is_seen && token + 1 < prompt;
        !(is_unseen || is_query && token == 0)
    }

    /// A place for each of [`Self::projections`] in one copy for the GPU.
    pub fn panel_layout(&self) -> Result<PanelLayout, PanelError> {
        PanelLayout::new(self.projections(), self.weights())
    }

    fn cpu(&self) -> CpuProducts {
        CpuProducts {
            threads: self.threads,
            threshold: self.threshold,
            helpers: self.helpers.clone(),
        }
    }

    /// Refuse input the graph cannot take when it starts at `start`
    /// tokens into the sequence.
    fn check_tokens(&self, start: usize, tokens: &[u32]) -> Result<(), DecoderError> {
        if tokens.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        if tokens.len() > self.max_positions.saturating_sub(start) {
            return Err(DecoderError::ContextOverflow);
        }
        if let Some(&bad) = tokens.iter().find(|&&t| t as usize >= self.vocab_size) {
            return Err(DecoderError::Backend(format!(
                "token id {bad} is outside the vocabulary of {}",
                self.vocab_size
            )));
        }
        Ok(())
    }

    /// Check `tokens`, run the graph and, only if all of it succeeded,
    /// advance the cache. Returns the rows of logits that `head` asks for.
    fn run(
        &mut self,
        products: &mut dyn MatrixProduct,
        tokens: &[u32],
        head: Head,
    ) -> Result<Vec<f32>, DecoderError> {
        self.check_tokens(self.position, tokens)?;
        let (logits, next_cache) = self.walk(products, tokens, head)?;
        let rows = match head {
            Head::All => tokens.len(),
            Head::Last => 1,
            Head::None => 0,
        };
        let expected = rows * self.vocab_size * 4;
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

    /// Run the graph on `tokens` against the current cache, returning
    /// the logits tensor and the extended cache without storing either.
    ///
    /// With [`Head::Last`], the hidden state is cut down to its last
    /// position where the output head starts (the node reading
    /// [`FINAL_NORM`]), so the head is computed, and its logits exist,
    /// for one position instead of all of them. Every operator from
    /// there on works row by row, so that row is the same either way.
    /// With [`Head::None`] the walk ends there, with empty logits.
    ///
    /// Each activation is dropped once its last consumer has run.
    fn walk(
        &self,
        products: &mut dyn MatrixProduct,
        tokens: &[u32],
        head: Head,
    ) -> Result<(Tensor, KvCache), DecoderError> {
        let work = work_gate::join().map_err(DecoderError::Stopped)?;
        let graph = &self.graph.graph;
        // Position in the walk of the last node to read each tensor.
        let mut last_use: BTreeMap<&str, usize> = BTreeMap::new();
        for (step, &index) in graph.topological_order.iter().enumerate() {
            for name in &graph.nodes[index.index()].inputs {
                last_use.insert(name.as_str(), step);
            }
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

        for (step, &index) in graph.topological_order.iter().enumerate() {
            work.boundary().map_err(DecoderError::Stopped)?;
            products.between()?;
            let node = &graph.nodes[index.index()];
            let failed =
                |e: String| DecoderError::Backend(format!("{} ({}): {e}", node.name, node.op_type));
            let head_starts = node.inputs.get(1).map(String::as_str) == Some(FINAL_NORM);
            if head_starts && head == Head::None {
                // If a layer's cache came later, it would be missed below.
                let empty = Tensor::new(
                    DataType::Float,
                    TensorShape::new(vec![0]),
                    LOGITS.to_string(),
                );
                values.insert(LOGITS.to_string(), empty);
                break;
            }
            if head_starts && head == Head::Last {
                let name = &node.inputs[0];
                if last_use.get(name.as_str()) != Some(&step) {
                    return Err(failed(
                        "final hidden state has a later consumer".to_string(),
                    ));
                }
                let hidden = values
                    .get(name)
                    .ok_or_else(|| failed("missing input".to_string()))?;
                let last = last_position(hidden).map_err(failed)?;
                values.insert(name.clone(), last);
            }
            let outputs = self
                .run_node(products, node, &values)
                .map_err(|error| match error {
                    DecoderError::Backend(e) => failed(e),
                    // From the work gate, which `products` may ask as well.
                    other => other,
                })?;
            for name in &node.inputs {
                let name = name.as_str();
                if last_use.get(name) == Some(&step)
                    && !graph.output_names.iter().any(|o| o == name)
                {
                    values.remove(name);
                }
            }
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
        Ok((logits, next_cache))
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
        products: &mut dyn MatrixProduct,
        node: &ExecutionNode,
        values: &BTreeMap<String, Tensor>,
    ) -> Result<Vec<Tensor>, DecoderError> {
        if node.op_type == "Gemm" {
            if let Some(weight) = self.external(&node.inputs[1]) {
                let x = self
                    .owned_input(&node.inputs[0], values)
                    .ok_or_else(|| DecoderError::Backend("missing input".to_string()))?;
                return linear(products, &node.inputs[1], x, &weight).map(|t| vec![t]);
            }
        }
        self.run_other_node(node, values)
            .map_err(DecoderError::Backend)
    }

    /// Any operator but the product with a mapped weight.
    fn run_other_node(
        &self,
        node: &ExecutionNode,
        values: &BTreeMap<String, Tensor>,
    ) -> Result<Vec<Tensor>, String> {
        // The other operator that reads a mapped weight.
        if node.op_type == "Gather" {
            if let Some(table) = self.external(&node.inputs[0]) {
                let ids = self
                    .owned_input(&node.inputs[1], values)
                    .ok_or("missing indices")?;
                return gather_rows(&table, ids).map(|t| vec![t]);
            }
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

    /// [`DecoderStep::prefill`] with these products.
    fn prefill_with(
        &mut self,
        products: &mut dyn MatrixProduct,
        tokens: &[u32],
    ) -> Result<Vec<f32>, DecoderError> {
        // Checked as the start of a sequence, before the old one is
        // dropped: input that is refused leaves the session as it was.
        self.check_tokens(0, tokens)?;
        let _work = work_gate::begin().map_err(DecoderError::Refused)?;
        self.reset();
        let (first, last) = pieces(tokens, self.prefill_chunk);
        for chunk in first {
            if let Err(e) = self.run(products, chunk, Head::None) {
                self.reset();
                return Err(e);
            }
        }
        let logits = self.run(products, last, Head::Last);
        if logits.is_err() {
            self.reset();
        }
        logits
    }

    /// [`DecoderStep::step`] with these products.
    fn step_with(
        &mut self,
        products: &mut dyn MatrixProduct,
        token: u32,
    ) -> Result<Vec<f32>, DecoderError> {
        if self.position == 0 {
            return Err(DecoderError::EmptyPrompt);
        }
        self.run(products, &[token], Head::Last)
    }
}

impl DecoderStep for CpuDecoderSession {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        self.prefill_with(&mut self.cpu(), tokens)
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        self.step_with(&mut self.cpu(), token)
    }

    fn reset(&mut self) {
        self.position = 0;
        for slot in &mut self.cache {
            *slot = None;
        }
    }
}

/// A session whose products another back end works out: see
/// [`CpuDecoderSession::through`].
pub struct Through<'a> {
    session: &'a mut CpuDecoderSession,
    products: &'a mut dyn MatrixProduct,
}

impl DecoderStep for Through<'_> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        self.session.prefill_with(self.products, tokens)
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        self.session.step_with(self.products, token)
    }

    fn reset(&mut self) {
        self.session.reset();
    }
}

/// Cut a prompt into pieces of at most `most` tokens; the last one is given
/// apart.
fn pieces(tokens: &[u32], most: usize) -> (core::slice::Chunks<'_, u32>, &[u32]) {
    let last = tokens.len().saturating_sub(1) / most * most;
    let (first, last) = tokens.split_at(last);
    (first.chunks(most), last)
}

/// Parse `config.json`, if it is of an architecture that runs here.
fn granite_config(json: &str) -> Result<GraniteConfig, LoaderError> {
    let name = match ModelArchitecture::detect(json)? {
        ModelArchitecture::Granite => return GraniteConfig::from_json(json),
        ModelArchitecture::Unknown(name) => name,
        known => format!("{known:?}"),
    };
    Err(LoaderError::InvalidConfig(format!(
        "architecture '{name}' has no CPU decoder; supported: {SUPPORTED_ARCHITECTURES}"
    )))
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

/// Whether a mapped `[rows, width]` tensor holds exactly the bytes its
/// shape implies, so that indexing it by shape cannot go out of bounds.
fn extent_matches(view: &TensorView<'_>, bf16: bool, rows: usize, width: usize) -> bool {
    let bytes = rows
        .checked_mul(width)
        .and_then(|n| n.checked_mul(if bf16 { 2 } else { 4 }));
    bytes == Some(view.data.len())
}

/// The last position of a `[1, S, H]` float activation, as `[1, 1, H]`.
fn last_position(hidden: &Tensor) -> Result<Tensor, String> {
    let (&[1, positions, width], DataType::Float) = (&hidden.shape.dims[..], hidden.data_type)
    else {
        return Err(format!(
            "hidden state is {} {:?}, expected float [1, S, H]",
            hidden.data_type.name(),
            hidden.shape.dims
        ));
    };
    let row = usize::try_from(width).map_err(|_| "negative width".to_string())? * 4;
    let total = hidden.raw_data.len();
    if positions < 1 || row == 0 || total != positions as usize * row {
        return Err(format!(
            "hidden state {:?} does not match its {total} bytes",
            hidden.shape.dims
        ));
    }
    let mut last = Tensor::new(
        DataType::Float,
        TensorShape::new(vec![1, 1, width]),
        String::new(),
    );
    last.raw_data = hidden.raw_data[total - row..].to_vec();
    Ok(last)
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
    if !extent_matches(table, bf16, rows, width) {
        return Err("embedding table data does not match its shape".to_string());
    }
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

/// Computes the outputs of `count` weight rows from the first one on, for every
/// input row, into a buffer laid out `[input row][weight row]`.
pub(super) type Fill<'a> = dyn Fn(usize, usize, &mut [f32]) + Sync + 'a;

/// Split the weight rows across threads; each fills a private buffer that is
/// then interleaved back into row order.
#[cfg(feature = "std")]
pub(super) fn fill_in_parallel(
    out: &mut [f32],
    rows: usize,
    out_width: usize,
    workers: usize,
    fill: &Fill<'_>,
) {
    let per = out_width.div_ceil(workers);
    let parts: Vec<(usize, usize, Vec<f32>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|w| (w * per, per.min(out_width.saturating_sub(w * per))))
            .filter(|&(_, count)| count > 0)
            .map(|(first, count)| {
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

/// One core only, until there are others to hand rows to.
#[cfg(not(feature = "std"))]
pub(super) fn fill_in_parallel(
    out: &mut [f32],
    _rows: usize,
    out_width: usize,
    _workers: usize,
    fill: &Fill<'_>,
) {
    fill(0, out_width, out);
}

/// Where the parts of one product write: the caller's output, laid out
/// `[input row][weight row]`.
struct Cells(*mut f32);
// SAFETY: a pointer to plain numbers. Who may write where is the business of
// `fill_in_place`, whose callers give each part other cells.
unsafe impl Sync for Cells {}

/// The outputs of weight rows `first..first + count` for every input row,
/// written where they belong: cell `[r * out_width + o]` for input row `r`
/// and weight row `o`. Leaves at a row boundary when the lane says stop.
///
/// # Safety
/// `out` must be valid for `input.len() / in_width * out_width` numbers.
/// While this runs, nobody else may read or write the cells of these weight
/// rows, and nobody may hold a reference to any part of the output.
#[allow(clippy::too_many_arguments)]
unsafe fn fill_in_place(
    weight: &[u8],
    bf16: bool,
    input: &[f32],
    in_width: usize,
    out: *mut f32,
    out_width: usize,
    (first, count): (usize, usize),
    lane: &Lane<'_>,
) {
    let length = in_width * if bf16 { 2 } else { 4 };
    for o in first..first + count {
        if lane.stopped() {
            return;
        }
        // One weight row for all input rows, as in the plain loop.
        let weights = &weight[o * length..][..length];
        for (r, x_row) in input.chunks_exact(in_width).enumerate() {
            // SAFETY: `r` is below the number of input rows and `o` below
            // `out_width`, so the cell is inside the output; it is this
            // part's own, as the caller promises.
            unsafe { out.add(r * out_width + o).write(dot(x_row, weights, bf16)) };
        }
        lane.row_done();
    }
}

impl CpuProducts {
    /// Hand weight rows to other cores, if there are any and the product is
    /// large enough. `Ok(false)`: nothing was done.
    fn share(
        &self,
        name: &str,
        (weight, bf16): (&[u8], bool),
        input: &[f32],
        output: &mut [f32],
        out_width: usize,
    ) -> Result<bool, DecoderError> {
        let Some(helpers) = &self.helpers else {
            return Ok(false);
        };
        if out_width == 0 || output.is_empty() {
            return Ok(false);
        }
        let in_width = input.len() / (output.len() / out_width);
        if output.len() * in_width < self.threshold {
            return Ok(false);
        }
        let (per, parts) = smallaios_sched_types::handover::split(out_width, helpers.cores());
        if parts < 2 {
            return Ok(false);
        }
        let cells = Cells(output.as_mut_ptr());
        let job = |part: usize, lane: &Lane<'_>| {
            let first = part * per;
            let count = per.min(out_width.saturating_sub(first));
            // Not `cells.0`: that would capture the bare pointer.
            let cells = &cells;
            // SAFETY: the output has a cell for every input row and weight
            // row. Parts are disjoint ranges of weight rows, a cell `(r, o)`
            // is written by the one part that holds `o`, and `output` is not
            // used again before `lend` has returned: it returns `Ok` only
            // when every part has ended.
            unsafe {
                fill_in_place(
                    weight,
                    bf16,
                    input,
                    in_width,
                    cells.0,
                    out_width,
                    (first, count),
                    lane,
                );
            }
        };
        helpers.lend(name, parts, &job)
    }
}

impl MatrixProduct for CpuProducts {
    /// Each output is the dot product of one input row with one contiguous
    /// weight row, so the weight is read in place with no packing or
    /// transposition.
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let bf16 = is_bf16(weight).map_err(DecoderError::Backend)?;
        let (out_width, in_width) = (weight.shape[0] as usize, weight.shape[1] as usize);
        let rows = input.len() / in_width;
        if self.share(name, (weight.data, bf16), input, output, out_width)? {
            return Ok(());
        }

        // Fills `chunk`, the outputs for weight rows `first..` of every
        // input row laid out `[row][weight row - first]`.
        let fill = |first: usize, count: usize, chunk: &mut [f32]| {
            // One weight row for all input rows, so that a prompt fetches the
            // weights from memory once and not once for each token.
            let length = in_width * if bf16 { 2 } else { 4 };
            for o in 0..count {
                let weights = &weight.data[(first + o) * length..][..length];
                for (r, x_row) in input.chunks_exact(in_width).enumerate() {
                    chunk[r * count + o] = dot(x_row, weights, bf16);
                }
            }
        };

        let workers = self.threads.min(out_width).max(1);
        if workers == 1 || rows * out_width * in_width < self.threshold {
            fill(0, out_width, output);
        } else {
            fill_in_parallel(output, rows, out_width, workers, &fill);
        }
        Ok(())
    }
}

/// `y = x · Wᵀ` with `W` stored `[out, in]`, as HuggingFace stores
/// linear layers, worked out by `products`. Checks the sizes that a
/// [`MatrixProduct`] may rely on. Leading dimensions of `x` are kept.
fn linear(
    products: &mut dyn MatrixProduct,
    name: &str,
    x: &Tensor,
    weight: &TensorView<'_>,
) -> Result<Tensor, DecoderError> {
    let wrong = |why: String| Err(DecoderError::Backend(why));
    let bf16 = is_bf16(weight).map_err(DecoderError::Backend)?;
    let [out_width, in_width] = weight.shape else {
        return wrong("projection weight must be rank 2".to_string());
    };
    let (out_width, in_width) = (*out_width as usize, *in_width as usize);
    if in_width == 0 || !extent_matches(weight, bf16, out_width, in_width) {
        return wrong("projection weight data does not match its shape".to_string());
    }
    if x.data_type != DataType::Float {
        return wrong(format!("input is {}, expected float", x.data_type.name()));
    }
    if x.shape.dims.last().copied() != Some(in_width as i64) {
        return wrong(format!(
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

    products.multiply(name, weight, &input, &mut out)?;

    let mut dims = x.shape.dims.clone();
    *dims.last_mut().expect("checked non-empty above") = out_width as i64;
    Ok(float_tensor(dims, &out))
}

#[cfg(all(test, feature = "safetensors"))]
mod tests {
    use super::super::granite::tests::{fixture, fixture_dir};
    use super::super::panels::{HostKernel, Launch, Launcher, PanelProducts};
    use super::super::products::Checked;
    use super::*;
    use crate::llm::json::Json;
    use crate::llm::{
        ChatMessage, ChatRole, FinishReason, GenerationConfig, GenerationLoop, PromptTemplate,
        SamplingParams, TemplateKind, Tokenizer,
    };
    use smallaios_sched_types::handover::{self, Host, Idle, Lent, Limits, Pool, State};

    fn session() -> CpuDecoderSession {
        CpuDecoderSession::open(fixture_dir()).unwrap()
    }

    fn on_cpu(x: &Tensor, w: &TensorView<'_>, threads: usize) -> Result<Tensor, DecoderError> {
        linear(&mut CpuProducts::alone(threads), "w", x, w)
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
    fn files_in_memory_give_the_same_logits_as_files_on_disk() {
        let read = |name: &str| -> &'static [u8] {
            Box::leak(
                std::fs::read(fixture_dir().join(name))
                    .unwrap()
                    .into_boxed_slice(),
            )
        };
        let config = std::fs::read_to_string(fixture_dir().join("config.json")).unwrap();
        let weights = read("model.safetensors");
        let tokens = [1, 5, 3, 2];
        let expected = CpuDecoderSession::open(fixture_dir())
            .unwrap()
            .forward(&tokens)
            .unwrap();

        let files = [
            ("tokenizer.json", &b"{}"[..]),
            ("model.safetensors", weights),
        ];
        let mut whole = CpuDecoderSession::from_files(&config, &files).unwrap();
        assert_eq!(whole.forward(&tokens).unwrap(), expected);

        // The same file, reached through an index.
        let names = Safetensors::from_bytes(weights).unwrap();
        let entries: Vec<String> = names
            .tensor_names()
            .map(|n| format!("\"{n}\": \"a.safetensors\""))
            .collect();
        let index = format!("{{\"weight_map\": {{{}}}}}", entries.join(","));
        let index: &'static str = Box::leak(index.into_boxed_str());
        let files = [
            ("model.safetensors.index.json", index.as_bytes()),
            ("a.safetensors", weights),
        ];
        let mut sharded = CpuDecoderSession::from_files(&config, &files).unwrap();
        assert_eq!(sharded.forward(&tokens).unwrap(), expected);

        assert!(matches!(
            CpuDecoderSession::from_files(&config, &files[..1]).err(),
            Some(LoaderError::MissingShard(name)) if name == "a.safetensors"
        ));
        assert!(CpuDecoderSession::from_files(&config, &[]).is_err());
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
    fn loading_from_memory_can_be_watched_and_limits_descriptions() {
        let dir = fixture_dir();
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
        let config = String::from_utf8(read("config.json")).unwrap();
        let weights: &'static [u8] = read("model.safetensors").leak();
        let load = |config: &str, files: &[(&str, &'static [u8])], end: usize| {
            let mut calls = 0;
            let result = CpuDecoderSession::from_files_watched(config, files, &mut || {
                calls += 1;
                calls != end
            });
            (calls, result.err())
        };
        let good = [("model.safetensors", weights)];
        // One for the file and one for each of two layers. The tables of 64
        // positions are too short for one; with 600 there are two.
        assert_eq!(load(&config, &good, 0), (3, None));
        let long = config.replace(
            "\"max_position_embeddings\": 64",
            "\"max_position_embeddings\": 600",
        );
        assert_eq!(load(&long, &good, 0), (5, None));
        for end in 1..=5 {
            assert_eq!(load(&long, &good, end), (end, Some(LoaderError::Cancelled)));
        }

        let refused = |config: &str, files: &[(&str, &'static [u8])], what: &str| {
            let error = load(config, files, 0).1.expect(what).to_string();
            assert!(
                error.contains(what) && error.contains("more than"),
                "{error}"
            );
        };
        let most = CpuDecoderSession::MAX_DESCRIPTION;
        let padded = |n: usize| format!("{config}{}", " ".repeat(n - config.len()));
        assert_eq!(load(&padded(most), &good, 0).1, None);
        refused(&padded(most + 1), &good, "config.json");
        let index: &'static [u8] = vec![b' '; most + 1].leak();
        refused(
            &config,
            &[("model.safetensors.index.json", index)],
            "the index",
        );
        let mut header = vec![b' '; most + 20];
        header[..8].copy_from_slice(&(most as u64 + 1).to_le_bytes());
        refused(
            &config,
            &[("model.safetensors", header.leak())],
            "the header of model.safetensors",
        );
        let empty: &'static [u8] = &[1, 2];
        assert!(load(&config, &[("model.safetensors", empty)], 0)
            .1
            .is_some());
    }

    #[test]
    fn no_piece_of_a_prompt_is_longer_than_asked() {
        let tokens: Vec<u32> = (0..50).collect();
        for n in 1..tokens.len() {
            for most in [1, 2, 7, 16, 49, 50, usize::MAX] {
                let (first, last) = pieces(&tokens[..n], most);
                assert!((1..=most).contains(&last.len()), "{n} {most}");
                let mut all = Vec::new();
                for piece in first {
                    assert_eq!(piece.len(), most, "{n}");
                    all.extend_from_slice(piece);
                }
                all.extend_from_slice(last);
                assert_eq!(all, tokens[..n], "{most}");
            }
        }
    }

    #[test]
    fn a_prompt_in_pieces_gives_the_same_logits() {
        let tokens: Vec<u32> = (0..13).map(|i| (i * 7 + 3) % 64).collect();
        let mut whole = session();
        let expected = whole.prefill(&tokens).unwrap();
        let next = whole.step(5).unwrap();
        for chunk in [0, 1, 4, 12, 13, 14] {
            let mut s = session().with_prefill_chunk(chunk);
            assert_eq!(s.prefill(&tokens).unwrap(), expected, "{chunk}");
            assert_eq!(s.position(), tokens.len());
            assert_eq!(s.step(5).unwrap(), next, "{chunk}");
            // A second prompt starts anew.
            assert_eq!(s.prefill(&tokens).unwrap(), expected, "{chunk}");
        }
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
    fn refused_prefill_keeps_the_previous_sequence() {
        let mut s = session();
        let max = s.max_positions();
        let vocab = s.vocab_size() as u32;
        s.prefill(&[3, 4]).unwrap();
        let mut twin = session();
        twin.prefill(&[3, 4]).unwrap();

        let long: Vec<u32> = (0..=max as u32).map(|i| i % 7 + 3).collect();
        assert_eq!(s.prefill(&long), Err(DecoderError::ContextOverflow));
        assert!(
            matches!(s.prefill(&[3, vocab]), Err(DecoderError::Backend(m)) if m.contains("vocabulary"))
        );
        assert_eq!(s.prefill(&[]), Err(DecoderError::EmptyPrompt));

        // Still two tokens in, and the next step sees the same cache.
        assert_eq!(s.position(), 2);
        assert_eq!(s.step(5).unwrap(), twin.step(5).unwrap());
        assert_eq!(s.position(), 3);
    }

    #[test]
    fn prefill_computes_the_head_for_the_last_position_only() {
        let tokens = ids(reference()
            .get("full_pass")
            .unwrap()
            .get("input_ids")
            .unwrap());
        assert!(tokens.len() > 2);
        let s = session();
        let vocab = s.vocab_size();

        // What the graph produces: one row of logits, not one per token.
        let (all, _) = s.walk(&mut s.cpu(), &tokens, Head::All).unwrap();
        assert_eq!(all.shape.dims, vec![1, tokens.len() as i64, vocab as i64]);
        let (last, cache) = s.walk(&mut s.cpu(), &tokens, Head::Last).unwrap();
        assert_eq!(last.shape.dims, vec![1, 1, vocab as i64]);
        assert_eq!(last.raw_data.len(), vocab * 4);
        // The cache still covers every position.
        for slot in &cache {
            assert_eq!(slot.as_ref().unwrap().0.shape.dims[2], tokens.len() as i64);
        }

        // That row is bit for bit the last row of the full pass, for a
        // prefill and for a step.
        let mut full = session();
        let expected = full.forward(&tokens).unwrap();
        let mut pre = session();
        let got = pre.prefill(&tokens).unwrap();
        assert_eq!(got.len(), vocab);
        assert_eq!(got[..], expected[expected.len() - vocab..]);
        assert_eq!(pre.position(), tokens.len());

        let n = tokens.len() - 1;
        let mut stepped = session();
        stepped.forward(&tokens[..n]).unwrap();
        assert_eq!(
            stepped.step(tokens[n]).unwrap(),
            full_step(&tokens[..n], tokens[n])
        );
    }

    /// Logits for `next` after `prefix`, through the all-positions path.
    fn full_step(prefix: &[u32], next: u32) -> Vec<f32> {
        let mut s = session();
        s.forward(prefix).unwrap();
        s.forward(&[next]).unwrap()
    }

    #[test]
    fn walk_does_not_touch_the_session() {
        // Only `run` commits what a walk produced.
        let s = session();
        s.walk(&mut s.cpu(), &[3, 4, 5], Head::Last).unwrap();
        assert_eq!(s.position(), 0);
        assert!(s.cache.iter().all(Option::is_none));
    }

    #[test]
    fn last_position_takes_the_final_row() {
        let hidden = float_tensor(vec![1, 3, 2], &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(
            last_position(&hidden).unwrap(),
            float_tensor(vec![1, 1, 2], &[5.0, 6.0])
        );
        assert!(last_position(&float_tensor(vec![3, 2], &[0.0; 6])).is_err());
        assert!(last_position(&float_tensor(vec![2, 3, 1], &[0.0; 6])).is_err());
    }

    #[test]
    fn kernels_refuse_weights_shorter_than_their_shape() {
        let shape = [7i64, 5];
        let full = [0u8; 7 * 5 * 2];
        let input = float_tensor(vec![1, 5], &[0.0; 5]);
        let mut ids = Tensor::new(DataType::Int64, TensorShape::new(vec![1, 1]), String::new());
        ids.raw_data = 6i64.to_le_bytes().to_vec();
        for len in [0, full.len() - 2] {
            let view = TensorView {
                dtype: DataType::BFloat16,
                shape: &shape,
                data: &full[..len],
            };
            let error = on_cpu(&input, &view, 1).unwrap_err();
            assert!(matches!(error, DecoderError::Backend(why) if why.contains("shape")));
            assert!(gather_rows(&view, &ids).unwrap_err().contains("shape"));
        }
    }

    #[test]
    fn open_rejects_a_weight_file_with_truncated_tensor_data() {
        // The fixture with one projection's `data_offsets` emptied: the
        // shape and type are still what the configuration implies.
        let dir = std::env::temp_dir().join(format!(
            "smallaios-cpu-decoder-short-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(fixture_dir().join("config.json"), dir.join("config.json")).unwrap();
        let bytes = std::fs::read(fixture_dir().join("model.safetensors")).unwrap();
        let header_len = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let header = core::str::from_utf8(&bytes[8..8 + header_len]).unwrap();
        let name = "\"model.layers.0.self_attn.q_proj.weight\"";
        let entry = header.find(name).expect("tensor in header");
        let key = "\"data_offsets\":[";
        let start = entry + header[entry..].find(key).expect("offsets") + key.len();
        let end = start + header[start..].find(']').unwrap();
        // Same length, so the header and payload stay where they were.
        let empty = format!("{:<width$}", "0,0", width = end - start);
        let patched = format!("{}{empty}{}", &header[..start], &header[end..]);
        assert_eq!(patched.len(), header.len());
        let mut out = bytes.clone();
        out[8..8 + header_len].copy_from_slice(patched.as_bytes());
        std::fs::write(dir.join("model.safetensors"), out).unwrap();

        let err = CpuDecoderSession::open(&dir).err().expect("must not open");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            matches!(&err, LoaderError::InvalidConfig(m)
                if m.contains("q_proj") && m.contains("bytes")),
            "{err:?}"
        );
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
                let out = on_cpu(&input, &view, threads).unwrap();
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
        assert!(on_cpu(&narrow, &view, 1).is_err());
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
        let serial = on_cpu(&input, &view, 1).unwrap();
        let parallel = on_cpu(&input, &view, 5).unwrap();
        assert_eq!(serial, parallel);
    }

    /// Threads that stand in for further cores, with the kernel's own
    /// hand-over between them.
    struct ThreadCores {
        pool: Arc<Pool>,
        threads: Vec<std::thread::JoinHandle<()>>,
        /// Lent products, and how many parts each had.
        lent: std::sync::Mutex<Vec<usize>>,
        limits: Limits,
    }

    struct ThreadHost(std::time::Instant);

    impl Host for ThreadHost {
        fn micros(&self) -> u64 {
            self.0.elapsed().as_micros() as u64
        }
        fn refused(&self) -> Option<work_gate::Reason> {
            None
        }
        fn boundary(&mut self) -> Result<(), work_gate::Reason> {
            Ok(())
        }
        fn wake(&self) {}
        fn relax(&self) {
            std::thread::yield_now();
        }
    }

    struct Yield;

    impl Idle for Yield {
        fn wait(&mut self, looks: u32) {
            if looks > 50 {
                std::thread::yield_now();
            }
        }
    }

    impl ThreadCores {
        /// `cores` in all, the caller's included.
        fn new(cores: usize) -> Arc<Self> {
            let pool = Arc::new(Pool::new());
            let threads = (1..cores)
                .map(|core| {
                    pool.starting(core);
                    let pool = Arc::clone(&pool);
                    std::thread::spawn(move || {
                        assert!(pool.arrive(core));
                        pool.serve(core, &mut Yield);
                    })
                })
                .collect();
            while (1..cores).any(|core| pool.state(core) != State::Online) {
                std::thread::yield_now();
            }
            Arc::new(Self {
                pool,
                threads,
                lent: std::sync::Mutex::new(Vec::new()),
                limits: Limits {
                    overrun_us: 60_000_000,
                    grace_us: 60_000_000,
                },
            })
        }
    }

    impl Drop for ThreadCores {
        fn drop(&mut self) {
            self.pool.retire(&ThreadHost(std::time::Instant::now()));
            for thread in self.threads.drain(..) {
                thread.join().unwrap();
            }
        }
    }

    impl Helpers for ThreadCores {
        fn cores(&self) -> usize {
            self.pool.cores()
        }

        fn lend(
            &self,
            _name: &str,
            parts: usize,
            job: &(dyn Fn(usize, &Lane<'_>) + Sync),
        ) -> Result<bool, DecoderError> {
            let mut host = ThreadHost(std::time::Instant::now());
            // SAFETY: tests call this from one thread at a time, which is the
            // first core; after anything but `Done` the test panics, and the
            // pool's threads end with the process.
            let lent = unsafe { self.pool.lend(parts, job, &mut host, self.limits) };
            match lent {
                Lent::Done => {
                    self.lent.lock().unwrap().push(parts);
                    Ok(true)
                }
                Lent::Alone(_) => Ok(false),
                other => panic!("{other:?}"),
            }
        }
    }

    /// Different bits, without a library.
    fn random(seed: u64) -> impl FnMut() -> f32 {
        let mut state = seed;
        move || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (state ^ state >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ z >> 31) >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        }
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|v| v.to_bits()).collect()
    }

    #[test]
    fn rows_written_in_place_by_other_cores_have_the_bits_of_the_plain_loop() {
        let mut next = random(7);
        // Widths that no number of cores divides, and fewer weight rows than cores.
        for (out_width, in_width) in [(1usize, 5usize), (3, 130), (7, 33), (61, 67), (128, 96)] {
            let w: Vec<f32> = (0..out_width * in_width).map(|_| next()).collect();
            let f32_bytes: Vec<u8> = w.iter().flat_map(|v| v.to_le_bytes()).collect();
            let bf16_bytes = crate::tensor::f32_to_bf16(&w);
            let shape = [out_width as i64, in_width as i64];
            for rows in [1usize, 16] {
                let x: Vec<f32> = (0..rows * in_width).map(|_| next()).collect();
                for (dtype, data) in [
                    (DataType::Float, &f32_bytes),
                    (DataType::BFloat16, &bf16_bytes),
                ] {
                    let view = TensorView {
                        dtype,
                        shape: &shape,
                        data,
                    };
                    let bf16 = dtype == DataType::BFloat16;
                    let length = in_width * if bf16 { 2 } else { 4 };
                    // The plain loop: each cell one `dot` of its two rows.
                    let mut plain = vec![0.0f32; rows * out_width];
                    for r in 0..rows {
                        for o in 0..out_width {
                            plain[r * out_width + o] = dot(
                                &x[r * in_width..][..in_width],
                                &data[o * length..][..length],
                                bf16,
                            );
                        }
                    }
                    let mut alone = vec![f32::NAN; rows * out_width];
                    CpuProducts::alone(1)
                        .multiply("w", &view, &x, &mut alone)
                        .unwrap();
                    assert_eq!(bits(&alone), bits(&plain));
                    for cores in [1usize, 2, 3, 4, 7, 8] {
                        let helpers = ThreadCores::new(cores);
                        let mut products = CpuProducts {
                            threads: 1,
                            threshold: 0,
                            helpers: Some(helpers.clone()),
                        };
                        let mut out = vec![f32::NAN; rows * out_width];
                        products.multiply("w", &view, &x, &mut out).unwrap();
                        assert_eq!(
                            bits(&out),
                            bits(&plain),
                            "{out_width}x{in_width}, {rows} rows, {dtype:?}, {cores} cores"
                        );
                        let expected = handover::split(out_width, cores).1;
                        let lent = helpers.lent.lock().unwrap().clone();
                        if expected > 1 {
                            assert_eq!(lent, [expected], "{out_width} rows, {cores} cores");
                        } else {
                            assert!(lent.is_empty());
                        }
                    }
                }
            }
        }
    }

    /// Sixteen parts: more than the kernel's pool has cores, so plain threads.
    struct Scoped(usize);

    impl Helpers for Scoped {
        fn cores(&self) -> usize {
            self.0
        }

        fn lend(
            &self,
            _name: &str,
            parts: usize,
            job: &(dyn Fn(usize, &Lane<'_>) + Sync),
        ) -> Result<bool, DecoderError> {
            let pool = Pool::new();
            std::thread::scope(|scope| {
                for part in 0..parts {
                    let pool = &pool;
                    scope.spawn(move || pool.with_lane(|lane| job(part, lane)));
                }
            });
            Ok(true)
        }
    }

    #[test]
    fn sixteen_parts_and_a_product_below_the_threshold() {
        let mut next = random(11);
        let (out_width, in_width, rows) = (50usize, 40usize, 16usize);
        let w: Vec<f32> = (0..out_width * in_width).map(|_| next()).collect();
        let x: Vec<f32> = (0..rows * in_width).map(|_| next()).collect();
        let data = crate::tensor::f32_to_bf16(&w);
        let shape = [out_width as i64, in_width as i64];
        let view = TensorView {
            dtype: DataType::BFloat16,
            shape: &shape,
            data: &data,
        };
        let mut plain = vec![0.0f32; rows * out_width];
        CpuProducts::alone(1)
            .multiply("w", &view, &x, &mut plain)
            .unwrap();
        let mut out = vec![f32::NAN; rows * out_width];
        let mut products = CpuProducts {
            threads: 1,
            threshold: 0,
            helpers: Some(Arc::new(Scoped(16))),
        };
        products.multiply("w", &view, &x, &mut out).unwrap();
        assert_eq!(bits(&out), bits(&plain));

        // One multiply-add less than the product has: shared. One more: not.
        let helpers = ThreadCores::new(4);
        for (threshold, shared) in [
            (rows * out_width * in_width, true),
            (rows * out_width * in_width + 1, false),
        ] {
            let mut products = CpuProducts {
                threads: 1,
                threshold,
                helpers: Some(helpers.clone()),
            };
            let before = helpers.lent.lock().unwrap().len();
            let mut out = vec![f32::NAN; rows * out_width];
            products.multiply("w", &view, &x, &mut out).unwrap();
            assert_eq!(bits(&out), bits(&plain));
            assert_eq!(
                helpers.lent.lock().unwrap().len() - before,
                usize::from(shared)
            );
        }
    }

    #[test]
    fn a_part_that_is_told_to_stop_leaves_within_a_row() {
        let (out_width, in_width, rows) = (40usize, 8usize, 3usize);
        let data = vec![0u8; out_width * in_width * 4];
        let x = vec![1.0f32; rows * in_width];
        let mut out = vec![f32::NAN; rows * out_width];
        let pool = Pool::new();
        pool.with_lane(|lane| {
            // SAFETY: the output has `rows * out_width` cells and nobody else
            // uses it.
            unsafe {
                fill_in_place(
                    &data,
                    false,
                    &x,
                    in_width,
                    out.as_mut_ptr(),
                    out_width,
                    (10, 5),
                    lane,
                )
            };
        });
        assert_eq!(pool.rows(0), 5);
        for (cell, value) in out.iter().enumerate() {
            let written = (10..15).contains(&(cell % out_width));
            assert_eq!(value.is_nan(), !written, "cell {cell}");
        }
        // Told to stop before it begins: nothing is written.
        pool.stop_all();
        let mut out = vec![f32::NAN; rows * out_width];
        pool.with_lane(|lane| {
            // SAFETY: as above.
            unsafe {
                fill_in_place(
                    &data,
                    false,
                    &x,
                    in_width,
                    out.as_mut_ptr(),
                    out_width,
                    (0, 40),
                    lane,
                )
            };
        });
        assert!(out.iter().all(|v| v.is_nan()));
        assert_eq!(pool.rows(0), 5);
    }

    /// The tiny Granite's logits for the recorded prompt and answer: after the
    /// prompt and after each token.
    fn chat_logits(session: &mut CpuDecoderSession) -> (Vec<Vec<u32>>, Vec<u32>) {
        let reference = reference();
        let chat = reference.get("chat").unwrap();
        let prompt = ids(chat.get("prompt_ids").unwrap());
        let expected = ids(chat.get("generated_ids").unwrap());
        let mut all = Vec::new();
        let mut tokens = Vec::new();
        let mut logits = session.prefill(&prompt).unwrap();
        for _ in 0..expected.len() {
            let best = (0..logits.len())
                .max_by(|&a, &b| logits[a].total_cmp(&logits[b]))
                .unwrap() as u32;
            tokens.push(best);
            all.push(bits(&logits));
            logits = session.step(best).unwrap();
        }
        all.push(bits(&logits));
        assert_eq!(tokens, expected, "not the recorded answer");
        (all, tokens)
    }

    #[test]
    fn tiny_granite_has_the_same_logit_bits_on_1_2_4_and_8_cores() {
        let reference = reference();
        let tolerance = reference.get("tolerance").unwrap().as_f64().unwrap() as f32;
        let full = reference.get("full_pass").unwrap();
        let tokens = ids(full.get("input_ids").unwrap());
        let recorded: Vec<f32> = full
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

        // One core, as a session is made: no helpers, and too small for threads.
        let mut alone = session();
        let full_alone = alone.forward(&tokens).unwrap();
        assert!(max_abs_diff(&full_alone, &recorded) <= tolerance);
        alone.reset();
        let (chat_alone, answer) = chat_logits(&mut alone);

        for cores in [1usize, 2, 4, 8] {
            let helpers = ThreadCores::new(cores);
            // Chunks of the prompt as the kernel feeds them, and all at once.
            for chunk in [usize::MAX, 5] {
                let mut shared = session().with_prefill_chunk(chunk);
                shared.set_parallel_threshold(0);
                shared.set_helpers(Some(helpers.clone()));
                let full_shared = shared.forward(&tokens).unwrap();
                assert_eq!(bits(&full_shared), bits(&full_alone), "{cores} cores");
                assert!(max_abs_diff(&full_shared, &recorded) <= tolerance);
                shared.reset();
                let (chat_shared, tokens_shared) = chat_logits(&mut shared);
                assert_eq!(tokens_shared, answer);
                assert_eq!(chat_shared, chat_alone, "{cores} cores, chunks of {chunk}");
            }
            let lent = helpers.lent.lock().unwrap();
            if cores == 1 {
                assert!(lent.is_empty());
            } else {
                // The comparison is not empty: products were shared, and the
                // widest among all the cores there are.
                assert!(lent.len() > 100, "only {} products were shared", lent.len());
                assert_eq!(lent.iter().max(), Some(&cores));
            }
        }
    }

    #[test]
    fn a_wrong_row_from_another_core_shows_in_the_logits() {
        /// Runs every part but the last one of one product.
        struct Spoils(Arc<ThreadCores>, std::sync::atomic::AtomicUsize);
        impl Helpers for Spoils {
            fn cores(&self) -> usize {
                self.0.cores()
            }
            fn lend(
                &self,
                name: &str,
                parts: usize,
                job: &(dyn Fn(usize, &Lane<'_>) + Sync),
            ) -> Result<bool, DecoderError> {
                use std::sync::atomic::Ordering::Relaxed;
                let count = self.1.fetch_add(1, Relaxed);
                // The fifteenth product of a prompt is the output head.
                if count != 14 {
                    return self.0.lend(name, parts, job);
                }
                assert_eq!(name, "model.embed_tokens.weight");
                // Leave the last part out: its rows keep what was there.
                let fewer = |part: usize, lane: &Lane<'_>| {
                    if part + 1 < parts {
                        job(part, lane);
                    }
                };
                self.0.lend(name, parts, &fewer)
            }
        }
        let mut alone = session();
        let (chat_alone, _) = chat_logits(&mut alone);
        let mut shared = session();
        shared.set_parallel_threshold(0);
        shared.set_helpers(Some(Arc::new(Spoils(
            ThreadCores::new(4),
            std::sync::atomic::AtomicUsize::new(0),
        ))));
        let reference = reference();
        let prompt = ids(reference.get("chat").unwrap().get("prompt_ids").unwrap());
        let logits = shared.prefill(&prompt).unwrap();
        assert_ne!(
            bits(&logits),
            chat_alone[0],
            "a missing part went unnoticed"
        );
    }

    /// The kernel counts the products that are large enough to share where
    /// it is asked for the number of cores, and sets its shared ones beside
    /// that count. So the question must come once for each such product.
    #[test]
    fn the_helpers_are_asked_once_for_each_large_product() {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        /// Counts, and lends to the cores it has.
        struct Counts(Arc<ThreadCores>, AtomicUsize);
        impl Helpers for Counts {
            fn cores(&self) -> usize {
                self.1.fetch_add(1, Relaxed);
                self.0.cores()
            }
            fn lend(
                &self,
                name: &str,
                parts: usize,
                job: &(dyn Fn(usize, &Lane<'_>) + Sync),
            ) -> Result<bool, DecoderError> {
                self.0.lend(name, parts, job)
            }
        }
        let reference = reference();
        let prompt = ids(reference.get("chat").unwrap().get("prompt_ids").unwrap());
        for (threshold, cores) in [(0, 4), (0, 1), (usize::MAX, 4)] {
            let helpers = Arc::new(Counts(ThreadCores::new(cores), AtomicUsize::new(0)));
            let mut shared = session();
            shared.set_parallel_threshold(threshold);
            shared.set_helpers(Some(helpers.clone()));
            shared.prefill(&prompt).unwrap();
            let (asked, lent) = (
                helpers.1.load(Relaxed),
                helpers.0.lent.lock().unwrap().len(),
            );
            match (threshold, cores) {
                // Every product of the prompt, the output head the last.
                (0, 4) => assert_eq!((asked, lent), (15, 15)),
                // Asked as often when nobody can help.
                (0, _) => assert_eq!((asked, lent), (15, 0)),
                // No product of the tiny model is that large.
                _ => assert_eq!((asked, lent), (0, 0)),
            }
        }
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
        // Tokenized the way the chat endpoints do it: message content
        // cannot spell a control token.
        let prompt_ids = template.encode(&tokenizer, &messages);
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

    /// The tiny model's weights in panels.
    fn panels(s: &CpuDecoderSession) -> (PanelLayout, Vec<u8>) {
        let layout = s.panel_layout().unwrap();
        let mut copy = vec![0xa5; layout.bytes()];
        layout.fill(s.weights(), &mut copy, &mut || true).unwrap();
        layout.check(s.weights(), &copy, &mut || true).unwrap();
        (layout, copy)
    }

    #[test]
    fn every_product_goes_through_the_other_back_end() {
        let reference = reference();
        let chat = reference.get("chat").unwrap();
        let prompt = ids(chat.get("prompt_ids").unwrap());
        let expected = ids(chat.get("generated_ids").unwrap());

        let mut cpu = session();
        let names: Vec<_> = cpu.projections().map(str::to_string).collect();
        // In this model the two ways into the MLP are apart.
        assert_eq!(names.len(), 2 * 7 + 1);
        assert_eq!(names[14], "model.embed_tokens.weight");
        let (layout, copy) = panels(&cpu);
        assert_eq!(layout.matrices(), names.len());

        let mut session = session().with_prefill_chunk(5);
        let mut products = Checked::new(
            PanelProducts::new(&layout, HostKernel::new(&copy, 2)),
            || Ok(()),
        );
        let mut through = session.through(&mut products);
        let mut logits = through.prefill(&prompt).unwrap();
        let mut on_cpu = cpu.prefill(&prompt).unwrap();
        for &token in &expected {
            assert!(max_abs_diff(&logits, &on_cpu) < 1e-4);
            let best = (0..logits.len()).max_by(|&a, &b| logits[a].total_cmp(&logits[b]));
            assert_eq!(best, Some(token as usize));
            logits = through.step(token).unwrap();
            on_cpu = cpu.step(token).unwrap();
        }
        // The head once for the prompt, and once for each step.
        let vectors = prompt.len() * 14 + 1 + expected.len() * 15;
        assert_eq!((products.count, products.equal), (vectors, vectors));
        // The session's own products are as before.
        assert_eq!(session.position(), cpu.position());
        assert_eq!(session.step(3).unwrap().len(), session.vocab_size());
    }

    /// One result of this matrix is wrong for this vector.
    struct Off<'a>(&'a str, usize);

    impl MatrixProduct for Off<'_> {
        fn multiply(
            &mut self,
            name: &str,
            weight: &TensorView<'_>,
            input: &[f32],
            output: &mut [f32],
        ) -> Result<(), DecoderError> {
            CpuProducts::alone(1).multiply(name, weight, input, output)?;
            if name == self.0 {
                output[self.1 * weight.shape[0] as usize] += 1.0;
            }
            Ok(())
        }
    }

    /// Two passes with the same logits do not vouch for every product, and exactly
    /// these are the ones.
    #[test]
    fn only_these_products_reach_no_logit() {
        let mut session = session();
        let names: Vec<_> = session.projections().map(str::to_string).collect();
        let prompt = [3, 9, 27, 17];
        let good = session.prefill(&prompt).unwrap();
        let mut unseen = 0;
        for name in &names[..14] {
            for token in 0..prompt.len() {
                let mut off = Off(name, token);
                let logits = session.through(&mut off).prefill(&prompt).unwrap();
                let reaches = session.reaches_a_logit(name, token, prompt.len());
                assert_eq!(logits != good, reaches, "{name}, token {token}");
                unseen += usize::from(!reaches);
            }
        }
        // Five matrices of the last layer for three tokens, and one more query.
        assert_eq!(unseen, 16);
        assert_eq!(session.products_without_a_logit(prompt.len()), unseen);
    }

    /// Fails at product `at`, with this error.
    struct Failing(usize, DecoderError);

    impl MatrixProduct for Failing {
        fn multiply(
            &mut self,
            name: &str,
            weight: &TensorView<'_>,
            input: &[f32],
            output: &mut [f32],
        ) -> Result<(), DecoderError> {
            if self.0 == 0 {
                return Err(self.1.clone());
            }
            self.0 -= 1;
            CpuProducts::alone(1).multiply(name, weight, input, output)
        }
    }

    /// Counts operators, and stops before the last of so many.
    struct Watching<'a> {
        operators: &'a mut usize,
        last: usize,
    }

    impl Launcher for Watching<'_> {
        fn launch(&mut self, _: Launch, _: &[f32], y: &mut [f32]) -> Result<(), DecoderError> {
            y.fill(1.0);
            Ok(())
        }

        fn between(&mut self) -> Result<(), DecoderError> {
            *self.operators += 1;
            if *self.operators == self.last {
                return Err(DecoderError::Stopped(work_gate::Reason::TooHot));
            }
            Ok(())
        }
    }

    /// Also while the CPU works, a back end has its turn: before every operator,
    /// through all layers of the boundary. It can end the answer there.
    #[test]
    fn a_back_end_is_asked_between_the_operators() {
        let mut s = session();
        let (layout, _) = panels(&s);
        let operators = s.graph.graph.nodes.len();
        assert!(operators > 2 * 15, "{operators}");
        let stopped = DecoderError::Stopped(work_gate::Reason::TooHot);
        for (last, wanted) in [(0, Ok(())), (1, Err(stopped.clone())), (20, Err(stopped))] {
            let mut asked = 0;
            s.prefill(&[4]).unwrap();
            let watching = Watching {
                operators: &mut asked,
                last,
            };
            let mut products = PanelProducts::new(&layout, watching);
            assert_eq!(s.through(&mut products).step(3).map(|_| ()), wanted);
            let done = products.products;
            match last {
                0 => assert_eq!((asked, done), (operators, 15)),
                1 => assert_eq!(done, 0),
                _ => assert!(asked == 20 && done < 15),
            }
        }
    }

    #[test]
    fn a_failed_product_ends_the_call_and_the_cpu_does_not_step_in() {
        let stopped = DecoderError::Stopped(work_gate::Reason::TooHot);
        for at in [0, 6, 14] {
            let mut s = session();
            s.prefill(&[3, 4]).unwrap();
            let mut failing = Failing(at, stopped.clone());
            assert_eq!(s.through(&mut failing).step(5), Err(stopped.clone()));
            // As every failed step: the cache is as it was.
            assert_eq!(s.position(), 2);
            let mut failing = Failing(at, DecoderError::Backend("no mark".to_string()));
            let error = s.through(&mut failing).prefill(&[3, 4]);
            assert!(
                matches!(&error, Err(DecoderError::Backend(why))
                    if why.contains("no mark") && why.contains("Gemm")),
                "{error:?}"
            );
            assert_eq!(s.position(), 0);
        }
    }
}
