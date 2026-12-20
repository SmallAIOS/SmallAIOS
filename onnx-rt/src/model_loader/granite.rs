// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! IBM Granite decoder graph (`GraniteForCausalLM`, and dense
//! attention-only `GraniteMoeHybridForCausalLM`).
//!
//! [`build_granite_graph`] turns a [`GraniteConfig`] and a
//! [`WeightSource`] into a [`BuiltGraph`] in *step form*: every layer
//! takes an optional key/value cache and returns the extended one, so
//! the same graph serves a multi-token prefill (no cache) and a
//! one-token step.
//!
//! ```text
//! input_ids                                  [1, S] int64
//!   -> Gather(model.embed_tokens.weight)     [1, S, H]
//!   -> Cast(float) -> Mul(embedding_multiplier)
//!   -> per layer i:
//!        n1 = RMSNormalization(x, input_layernorm)
//!        q, k, v = Gemm(n1, {q,k,v}_proj, transB)
//!        a, present_k.i, present_v.i =
//!            GroupQueryAttention(q, k, v, past_k.i, past_v.i,
//!                                rope.cos, rope.sin;
//!                                scale = attention_multiplier, do_rotary)
//!        r1 = x + residual_multiplier * Gemm(a, o_proj, transB)
//!        n2 = RMSNormalization(r1, post_attention_layernorm)
//!        m  = Swish(Gemm(n2, gate_proj)) * Gemm(n2, up_proj)
//!        x  = r1 + residual_multiplier * Gemm(m, down_proj, transB)
//!   -> RMSNormalization(model.norm)
//!   -> Gemm(lm_head, transB) -> Div(logits_scaling)
//!   -> logits                                [1, S, vocab]
//! ```
//!
//! The Granite 4 class stores the MLP differently
//! ([`GraniteMlp::Shared`]): one `shared_mlp.input_linear` matrix whose
//! output is `Split` into the gate half and the up half, and
//! `shared_mlp.output_linear` as the down projection. The arithmetic is
//! the same.
//!
//! Differences from the Gemma template: no `1 + weight` norm transform,
//! no sliding window, rotary embedding fused into the attention node,
//! and Granite's four scaling values.
//!
//! The projection and embedding matrices are declared as *external*
//! initializers ([`GraphBuilder::add_external_initializer`]): the graph
//! records their names and shapes, and the executor reads the bytes
//! from the memory-mapped weight file. Only small tensors (norm weights,
//! rotary tables, scalars) are materialised, as `f32`.
//!
//! See `openspec/changes/granite-cpu-inference-v1/design.md`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{BuiltGraph, GraniteConfig, GraniteMlp, GraphBuilder, LoaderError, WeightSource};
use crate::onnx_types::{AttributeProto, AttributeType, TensorProto};
use crate::tensor::{bf16_to_f32, DataType};

/// Name of the token-id graph input.
pub const INPUT_IDS: &str = "input_ids";
/// Name of the logits graph output.
pub const LOGITS: &str = "logits";
const EMBED: &str = "model.embed_tokens.weight";
const LM_HEAD: &str = "lm_head.weight";

/// Name of layer `i`'s cached-keys graph input.
pub fn past_key_name(layer: usize) -> String {
    format!("past_k.{layer}")
}

/// Name of layer `i`'s cached-values graph input.
pub fn past_value_name(layer: usize) -> String {
    format!("past_v.{layer}")
}

/// Name of layer `i`'s updated-keys graph output.
pub fn present_key_name(layer: usize) -> String {
    format!("present_k.{layer}")
}

/// Name of layer `i`'s updated-values graph output.
pub fn present_value_name(layer: usize) -> String {
    format!("present_v.{layer}")
}

/// Build the Granite decoder graph. See the module docs for its shape.
///
/// Fails with [`LoaderError::TensorNotFound`] naming the first weight
/// the architecture needs that the source lacks, and with
/// [`LoaderError::InvalidConfig`] when a weight's shape disagrees with
/// the configuration.
pub fn build_granite_graph(
    config: &GraniteConfig,
    weights: &dyn WeightSource,
) -> Result<BuiltGraph, LoaderError> {
    config.validate()?;
    let hidden = config.hidden_size as i64;
    let kv_width = (config.num_key_value_heads * config.head_dim) as i64;
    let inter = config.intermediate_size as i64;
    let vocab = config.vocab_size as i64;

    let mut inputs = vec![INPUT_IDS.to_string()];
    for layer in 0..config.num_hidden_layers {
        inputs.push(past_key_name(layer));
        inputs.push(past_value_name(layer));
    }
    let mut b = GraphBuilder::new(inputs, Vec::new());

    // Shared constants.
    add_scalar(
        &mut b,
        "granite.embedding_multiplier",
        config.embedding_multiplier,
    )?;
    add_scalar(
        &mut b,
        "granite.residual_multiplier",
        config.residual_multiplier,
    )?;
    add_scalar(&mut b, "granite.logits_scaling", config.logits_scaling)?;
    let half = config.head_dim / 2;
    let (cos, sin) = rope_tables(config.max_position_embeddings, half, config.rope_theta);
    let table_dims = vec![config.max_position_embeddings as i64, half as i64];
    b.add_initializer("rope.cos".to_string(), f32_tensor(table_dims.clone(), &cos))?;
    b.add_initializer("rope.sin".to_string(), f32_tensor(table_dims, &sin))?;

    // Embedding.
    external(&mut b, weights, EMBED, &[vocab, hidden])?;
    let embedded = b.embedding_lookup(INPUT_IDS, EMBED);
    let embedded = b.node(
        "Cast",
        "",
        vec![embedded],
        vec![int_attr("to", DataType::Float as i64)],
    );
    let mut x = b.mul(&embedded, "granite.embedding_multiplier");

    for layer in 0..config.num_hidden_layers {
        let p = format!("model.layers.{layer}");
        let name = |suffix: &str| format!("{p}.{suffix}");

        norm_weight(&mut b, weights, &name("input_layernorm.weight"), hidden)?;
        external(
            &mut b,
            weights,
            &name("self_attn.q_proj.weight"),
            &[hidden, hidden],
        )?;
        external(
            &mut b,
            weights,
            &name("self_attn.k_proj.weight"),
            &[kv_width, hidden],
        )?;
        external(
            &mut b,
            weights,
            &name("self_attn.v_proj.weight"),
            &[kv_width, hidden],
        )?;
        external(
            &mut b,
            weights,
            &name("self_attn.o_proj.weight"),
            &[hidden, hidden],
        )?;
        norm_weight(
            &mut b,
            weights,
            &name("post_attention_layernorm.weight"),
            hidden,
        )?;
        match config.mlp {
            GraniteMlp::Separate => {
                external(
                    &mut b,
                    weights,
                    &name("mlp.gate_proj.weight"),
                    &[inter, hidden],
                )?;
                external(
                    &mut b,
                    weights,
                    &name("mlp.up_proj.weight"),
                    &[inter, hidden],
                )?;
                external(
                    &mut b,
                    weights,
                    &name("mlp.down_proj.weight"),
                    &[hidden, inter],
                )?;
            }
            GraniteMlp::Shared => {
                external(
                    &mut b,
                    weights,
                    &name("shared_mlp.input_linear.weight"),
                    &[2 * inter, hidden],
                )?;
                external(
                    &mut b,
                    weights,
                    &name("shared_mlp.output_linear.weight"),
                    &[hidden, inter],
                )?;
            }
        }

        // Attention.
        let n1 = b.rms_norm(&x, &name("input_layernorm.weight"), config.rms_norm_eps);
        let q = linear(&mut b, &n1, &name("self_attn.q_proj.weight"));
        let k = linear(&mut b, &n1, &name("self_attn.k_proj.weight"));
        let v = linear(&mut b, &n1, &name("self_attn.v_proj.weight"));
        let attn = b.fresh_tensor_name();
        b.node_with_outputs(
            "GroupQueryAttention",
            "com.microsoft",
            vec![
                q,
                k,
                v,
                past_key_name(layer),
                past_value_name(layer),
                String::new(), // seqlens_k
                String::new(), // total_sequence_length
                "rope.cos".to_string(),
                "rope.sin".to_string(),
            ],
            vec![
                int_attr("num_heads", config.num_attention_heads as i64),
                int_attr("kv_num_heads", config.num_key_value_heads as i64),
                float_attr("scale", config.attention_multiplier),
                int_attr("do_rotary", 1),
                int_attr("rotary_interleaved", 0),
            ],
            vec![
                attn.clone(),
                present_key_name(layer),
                present_value_name(layer),
            ],
        );
        let attn = linear(&mut b, &attn, &name("self_attn.o_proj.weight"));
        let attn = b.mul(&attn, "granite.residual_multiplier");
        let r1 = b.add(&x, &attn);

        // MLP.
        let n2 = b.rms_norm(
            &r1,
            &name("post_attention_layernorm.weight"),
            config.rms_norm_eps,
        );
        let (gate, up, down) = match config.mlp {
            GraniteMlp::Separate => (
                linear(&mut b, &n2, &name("mlp.gate_proj.weight")),
                linear(&mut b, &n2, &name("mlp.up_proj.weight")),
                name("mlp.down_proj.weight"),
            ),
            GraniteMlp::Shared => {
                // One projection yields the gate half then the up half.
                let both = linear(&mut b, &n2, &name("shared_mlp.input_linear.weight"));
                let gate = b.fresh_tensor_name();
                let up = b.fresh_tensor_name();
                b.node_with_outputs(
                    "Split",
                    "",
                    vec![both],
                    vec![int_attr("axis", -1)],
                    vec![gate.clone(), up.clone()],
                );
                (gate, up, name("shared_mlp.output_linear.weight"))
            }
        };
        // SiLU is Swish with alpha 1.
        let act = b.node("Swish", "", vec![gate], Vec::new());
        let mlp = b.mul(&act, &up);
        let mlp = linear(&mut b, &mlp, &down);
        let mlp = b.mul(&mlp, "granite.residual_multiplier");
        x = b.add(&r1, &mlp);
    }

    norm_weight(&mut b, weights, "model.norm.weight", hidden)?;
    let normed = b.rms_norm(&x, "model.norm.weight", config.rms_norm_eps);
    // A checkpoint without `lm_head.weight` ties it to the embedding.
    let head = if weights.tensor_view(LM_HEAD).is_some() {
        external(&mut b, weights, LM_HEAD, &[vocab, hidden])?;
        LM_HEAD
    } else {
        EMBED
    };
    let projected = linear(&mut b, &normed, head);
    b.node_with_outputs(
        "Div",
        "",
        vec![projected, "granite.logits_scaling".to_string()],
        Vec::new(),
        vec![LOGITS.to_string()],
    );

    b.output(LOGITS)?;
    for layer in 0..config.num_hidden_layers {
        b.output(&present_key_name(layer))?;
        b.output(&present_value_name(layer))?;
    }
    b.build()
}

/// `y = x · Wᵀ` for a weight stored `[out, in]`.
fn linear(b: &mut GraphBuilder, x: &str, weight: &str) -> String {
    b.gemm(x, weight, None, 1.0, 0.0, false, true)
}

/// Declare a large weight that stays in the weight source, checking it
/// exists with the expected shape and a supported float type.
fn external(
    b: &mut GraphBuilder,
    weights: &dyn WeightSource,
    name: &str,
    dims: &[i64],
) -> Result<(), LoaderError> {
    let view = weights
        .tensor_view(name)
        .ok_or_else(|| LoaderError::TensorNotFound(name.to_string()))?;
    if view.shape != dims {
        return Err(LoaderError::InvalidConfig(format!(
            "tensor '{name}' has shape {:?}, the configuration implies {:?}",
            view.shape, dims
        )));
    }
    if !matches!(view.dtype, DataType::BFloat16 | DataType::Float) {
        return Err(LoaderError::UnsupportedDtype(format!(
            "tensor '{name}' is {}, expected bfloat16 or float32",
            view.dtype.name()
        )));
    }
    b.add_external_initializer(name.to_string(), view.dtype, dims.to_vec())
}

/// Register a normalisation weight as an owned `f32` tensor. These are
/// one row each, so converting them costs nothing and lets the
/// normalisation run in `f32` on `f32` activations.
fn norm_weight(
    b: &mut GraphBuilder,
    weights: &dyn WeightSource,
    name: &str,
    len: i64,
) -> Result<(), LoaderError> {
    let view = weights
        .tensor_view(name)
        .ok_or_else(|| LoaderError::TensorNotFound(name.to_string()))?;
    if view.shape != [len] {
        return Err(LoaderError::InvalidConfig(format!(
            "tensor '{name}' has shape {:?}, the configuration implies [{len}]",
            view.shape
        )));
    }
    let values = match view.dtype {
        DataType::BFloat16 => bf16_to_f32(view.data),
        DataType::Float => view
            .data
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
        other => {
            return Err(LoaderError::UnsupportedDtype(format!(
                "tensor '{name}' is {}, expected bfloat16 or float32",
                other.name()
            )))
        }
    };
    b.add_initializer(name.to_string(), f32_tensor(vec![len], &values))
}

fn add_scalar(b: &mut GraphBuilder, name: &str, value: f32) -> Result<(), LoaderError> {
    b.add_initializer(name.to_string(), f32_tensor(vec![1], &[value]))
}

fn f32_tensor(dims: Vec<i64>, values: &[f32]) -> TensorProto {
    TensorProto {
        dims,
        data_type: DataType::Float as i32,
        raw_data: values.iter().flat_map(|v| v.to_le_bytes()).collect(),
        ..TensorProto::default()
    }
}

fn int_attr(name: &str, value: i64) -> AttributeProto {
    AttributeProto {
        name: name.to_string(),
        attr_type: AttributeType::Int,
        i: value,
        ..AttributeProto::default()
    }
}

fn float_attr(name: &str, value: f32) -> AttributeProto {
    AttributeProto {
        name: name.to_string(),
        attr_type: AttributeType::Float,
        f: value,
        ..AttributeProto::default()
    }
}

/// Rotary cos/sin tables, `[max_positions, half]` each:
/// `angle(pos, i) = pos / theta^(i / half)`.
///
/// Computed in `f64` so the tables are correctly rounded `f32`; this
/// module only exists with `std`, so the real functions are available.
fn rope_tables(max_positions: usize, half: usize, theta: f32) -> (Vec<f32>, Vec<f32>) {
    let mut cos = Vec::with_capacity(max_positions * half);
    let mut sin = Vec::with_capacity(max_positions * half);
    let inv_freq: Vec<f64> = (0..half)
        .map(|i| 1.0 / f64::from(theta).powf(i as f64 / half as f64))
        .collect();
    for pos in 0..max_positions {
        for f in &inv_freq {
            let angle = pos as f64 * f;
            cos.push(angle.cos() as f32);
            sin.push(angle.sin() as f32);
        }
    }
    (cos, sin)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model_loader::SafetensorsFile;
    use std::path::PathBuf;

    pub(crate) fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/granite-tiny")
    }

    pub(crate) fn fixture() -> (GraniteConfig, SafetensorsFile) {
        let dir = fixture_dir();
        let config =
            GraniteConfig::from_json(&std::fs::read_to_string(dir.join("config.json")).unwrap())
                .unwrap();
        let weights = SafetensorsFile::open(dir.join("model.safetensors")).unwrap();
        (config, weights)
    }

    /// A weight source that hides one tensor or serves an extra one.
    struct Patched<'a> {
        inner: &'a SafetensorsFile,
        hidden: Option<&'a str>,
        alias: Option<(&'a str, &'a str)>,
    }

    impl WeightSource for Patched<'_> {
        fn tensor_view<'a>(&'a self, name: &str) -> Option<super::super::TensorView<'a>> {
            if self.hidden == Some(name) {
                return None;
            }
            match self.alias {
                Some((alias, target)) if alias == name => self.inner.tensor_view(target),
                _ => self.inner.tensor_view(name),
            }
        }
    }

    fn count(graph: &BuiltGraph, op: &str) -> usize {
        graph.graph.nodes.iter().filter(|n| n.op_type == op).count()
    }

    /// A weight source with the names, types and shapes of the pinned
    /// checkpoint (`tests/fixtures/granite-4.0-350m/tensors.json`) and
    /// no matrix data: one-dimensional tensors are zeros, the rest are
    /// empty, which is all the graph builder looks at.
    struct TensorTable {
        entries: Vec<(String, DataType, Vec<i64>, Vec<u8>)>,
    }

    impl TensorTable {
        fn pinned() -> Self {
            use crate::llm::json::Json;
            let text = include_str!("../../tests/fixtures/granite-4.0-350m/tensors.json");
            let root = Json::parse(text).unwrap();
            let tensors = root.get("tensors").unwrap().as_object().unwrap();
            let entries = tensors
                .iter()
                .map(|(name, t)| {
                    let dtype = match t.get("dtype").unwrap().as_str().unwrap() {
                        "BF16" => DataType::BFloat16,
                        other => panic!("unexpected dtype {other}"),
                    };
                    let shape: Vec<i64> = t
                        .get("shape")
                        .unwrap()
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|d| d.as_f64().unwrap() as i64)
                        .collect();
                    let data = if shape.len() == 1 {
                        vec![0u8; shape[0] as usize * 2]
                    } else {
                        Vec::new()
                    };
                    (name.clone(), dtype, shape, data)
                })
                .collect();
            TensorTable { entries }
        }
    }

    impl WeightSource for TensorTable {
        fn tensor_view<'a>(&'a self, name: &str) -> Option<super::super::TensorView<'a>> {
            self.entries
                .iter()
                .find(|e| e.0 == name)
                .map(|(_, dtype, shape, data)| super::super::TensorView {
                    dtype: *dtype,
                    shape,
                    data,
                })
        }
    }

    /// The real checkpoint's configuration and tensor table produce a
    /// graph that uses every tensor in the file, with the combined MLP
    /// input split into its two halves.
    #[test]
    fn pinned_checkpoint_layout_builds() {
        let config = GraniteConfig::from_json(include_str!(
            "../../tests/fixtures/granite-4.0-350m/config.json"
        ))
        .unwrap();
        assert_eq!(config.mlp, GraniteMlp::Shared);
        let table = TensorTable::pinned();
        assert_eq!(table.entries.len(), 226);

        let built = build_granite_graph(&config, &table).unwrap();
        let layers = config.num_hidden_layers;
        assert_eq!(count(&built, "Split"), layers);
        assert_eq!(count(&built, "Swish"), layers);
        assert_eq!(count(&built, "GroupQueryAttention"), layers);
        // q, k, v, o, MLP in, MLP out per layer, plus the output head.
        assert_eq!(count(&built, "Gemm"), layers * 6 + 1);

        for (name, ..) in &table.entries {
            assert!(
                built.initializers.iter().any(|t| &t.name == name),
                "tensor '{name}' is not used by the graph"
            );
        }
        // No separate output head in the file: tied to the embedding.
        assert!(table.tensor_view(LM_HEAD).is_none());
    }

    #[test]
    fn shared_mlp_tensors_are_required_and_shape_checked() {
        let config = GraniteConfig::from_json(include_str!(
            "../../tests/fixtures/granite-4.0-350m/config.json"
        ))
        .unwrap();
        let mut table = TensorTable::pinned();
        let index = table
            .entries
            .iter()
            .position(|e| e.0 == "model.layers.3.shared_mlp.input_linear.weight")
            .unwrap();
        table.entries[index].2 = vec![2048, 1024];
        let err = build_granite_graph(&config, &table).unwrap_err();
        assert!(
            matches!(&err, LoaderError::InvalidConfig(m) if m.contains("input_linear")),
            "{err:?}"
        );
        table.entries.remove(index);
        assert_eq!(
            build_granite_graph(&config, &table).unwrap_err(),
            LoaderError::TensorNotFound(
                "model.layers.3.shared_mlp.input_linear.weight".to_string()
            )
        );
    }

    #[test]
    fn graph_has_one_block_per_layer() {
        let (config, weights) = fixture();
        let built = build_granite_graph(&config, &weights).unwrap();
        let layers = config.num_hidden_layers;
        assert_eq!(count(&built, "GroupQueryAttention"), layers);
        assert_eq!(count(&built, "Swish"), layers);
        assert_eq!(count(&built, "RMSNormalization"), 2 * layers + 1);
        // q, k, v, o, gate, up, down per layer, plus the output projection.
        assert_eq!(count(&built, "Gemm"), 7 * layers + 1);
        assert_eq!(count(&built, "Add"), 2 * layers);
        assert_eq!(count(&built, "Gather"), 1);
        assert_eq!(count(&built, "Div"), 1);
    }

    #[test]
    fn graph_declares_token_and_cache_inputs_and_outputs() {
        let (config, weights) = fixture();
        let built = build_granite_graph(&config, &weights).unwrap();
        assert_eq!(
            built.graph.input_names,
            ["input_ids", "past_k.0", "past_v.0", "past_k.1", "past_v.1"]
        );
        assert_eq!(
            built.graph.output_names,
            [
                "logits",
                "present_k.0",
                "present_v.0",
                "present_k.1",
                "present_v.1"
            ]
        );
        // Each attention node reads its own layer's cache and the tables.
        for (layer, node) in built
            .graph
            .nodes
            .iter()
            .filter(|n| n.op_type == "GroupQueryAttention")
            .enumerate()
        {
            assert_eq!(node.inputs[3], past_key_name(layer));
            assert_eq!(node.inputs[4], past_value_name(layer));
            assert_eq!(&node.inputs[7..], ["rope.cos", "rope.sin"]);
            assert_eq!(node.outputs[1], present_key_name(layer));
            assert_eq!(node.outputs[2], present_value_name(layer));
        }
    }

    #[test]
    fn large_weights_are_external_and_small_ones_owned() {
        let (config, weights) = fixture();
        let built = build_granite_graph(&config, &weights).unwrap();
        let mut external = 0;
        for init in &built.initializers {
            let matrix = init.dims.len() == 2 && !init.name.starts_with("rope.");
            assert_eq!(init.raw_data.is_empty(), matrix, "{}", init.name);
            external += usize::from(matrix);
        }
        // Embedding plus seven projections per layer; no separate head.
        assert_eq!(external, 1 + 7 * config.num_hidden_layers);
    }

    fn initializer<'a>(graph: &'a BuiltGraph, name: &str) -> &'a TensorProto {
        graph.initializers.iter().find(|i| i.name == name).unwrap()
    }

    fn attention_scale(graph: &BuiltGraph) -> f32 {
        let node = graph
            .graph
            .nodes
            .iter()
            .find(|n| n.op_type == "GroupQueryAttention")
            .unwrap();
        node.attributes
            .iter()
            .find(|a| a.name == "scale")
            .unwrap()
            .f
    }

    #[test]
    fn each_scaling_value_reaches_the_graph() {
        let (config, weights) = fixture();
        let base = build_granite_graph(&config, &weights).unwrap();
        let scalar = |g: &BuiltGraph, name: &str| {
            let raw = &initializer(g, name).raw_data;
            f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
        };
        assert_eq!(scalar(&base, "granite.embedding_multiplier"), 12.0);
        assert_eq!(scalar(&base, "granite.residual_multiplier"), 0.22);
        assert_eq!(scalar(&base, "granite.logits_scaling"), 8.0);
        assert_eq!(attention_scale(&base), 0.25);

        let mut changed = config.clone();
        changed.embedding_multiplier = 3.0;
        let g = build_granite_graph(&changed, &weights).unwrap();
        assert_eq!(scalar(&g, "granite.embedding_multiplier"), 3.0);
        assert_eq!(scalar(&g, "granite.residual_multiplier"), 0.22);

        let mut changed = config.clone();
        changed.residual_multiplier = 0.5;
        let g = build_granite_graph(&changed, &weights).unwrap();
        assert_eq!(scalar(&g, "granite.residual_multiplier"), 0.5);

        let mut changed = config.clone();
        changed.logits_scaling = 2.0;
        let g = build_granite_graph(&changed, &weights).unwrap();
        assert_eq!(scalar(&g, "granite.logits_scaling"), 2.0);

        let mut changed = config.clone();
        changed.attention_multiplier = 0.5;
        let g = build_granite_graph(&changed, &weights).unwrap();
        assert_eq!(attention_scale(&g), 0.5);
        assert_eq!(scalar(&g, "granite.embedding_multiplier"), 12.0);
    }

    #[test]
    fn output_projection_is_tied_unless_a_head_is_present() {
        let (config, weights) = fixture();
        let last_gemm = |g: &BuiltGraph| {
            g.graph
                .nodes
                .iter()
                .rfind(|n| n.op_type == "Gemm")
                .unwrap()
                .inputs[1]
                .clone()
        };
        let tied = build_granite_graph(&config, &weights).unwrap();
        assert_eq!(last_gemm(&tied), EMBED);

        let with_head = Patched {
            inner: &weights,
            hidden: None,
            alias: Some((LM_HEAD, EMBED)),
        };
        let untied = build_granite_graph(&config, &with_head).unwrap();
        assert_eq!(last_gemm(&untied), LM_HEAD);
    }

    #[test]
    fn missing_tensor_is_named() {
        let (config, weights) = fixture();
        for name in [
            "model.embed_tokens.weight",
            "model.layers.1.mlp.down_proj.weight",
            "model.layers.0.input_layernorm.weight",
            "model.norm.weight",
        ] {
            let source = Patched {
                inner: &weights,
                hidden: Some(name),
                alias: None,
            };
            assert_eq!(
                build_granite_graph(&config, &source).unwrap_err(),
                LoaderError::TensorNotFound(name.to_string())
            );
        }
    }

    #[test]
    fn weight_shape_must_match_the_configuration() {
        let (mut config, weights) = fixture();
        config.intermediate_size = 48;
        let err = build_granite_graph(&config, &weights).unwrap_err();
        assert!(
            matches!(&err, LoaderError::InvalidConfig(m) if m.contains("gate_proj")),
            "{err:?}"
        );
    }

    #[test]
    fn rope_tables_match_the_closed_form() {
        let (cos, sin) = rope_tables(4, 2, 10000.0);
        // Position 0 is the identity rotation.
        assert_eq!(&cos[..2], [1.0, 1.0]);
        assert_eq!(&sin[..2], [0.0, 0.0]);
        // Position 3: frequencies 1 and 1/100.
        assert!((cos[6] - 3.0f32.cos()).abs() < 1e-7);
        assert!((sin[6] - 3.0f32.sin()).abs() < 1e-7);
        assert!((cos[7] - 0.03f32.cos()).abs() < 1e-7);
        assert!((sin[7] - 0.03f32.sin()).abs() < 1e-7);
    }
}
