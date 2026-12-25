# Spec Delta

## ADDED Requirements

### Requirement: Granite architecture detection and configuration
The loader SHALL recognize the Granite causal-language-model family from `config.json` and parse the configuration fields its graph builder needs.

#### Scenario: Granite detection
- **WHEN** `config.json` has `"architectures": ["GraniteForCausalLM"]`
- **THEN** the loader SHALL recognize this as the Granite family
- **AND** route loading to the Granite graph builder

#### Scenario: Dense Granite 4 detection
- **WHEN** `config.json` has `"architectures": ["GraniteMoeHybridForCausalLM"]`, every entry of `layer_types` is `"attention"` and `num_local_experts` is 0
- **THEN** the loader SHALL recognize this as the Granite family
- **AND** take the MLP width from `shared_intermediate_size` and the MLP weights from the `shared_mlp` tensors

#### Scenario: Granite 4 variants that are not dense attention models
- **WHEN** a `GraniteMoeHybridForCausalLM` configuration has `num_local_experts` greater than 0, a layer type other than `"attention"`, a position scheme other than rotary, or a normalization other than RMSNorm
- **THEN** parsing SHALL fail with an error naming the unsupported property

#### Scenario: Granite fields parsed
- **WHEN** a Granite `config.json` is parsed
- **THEN** the layer count, hidden size, head counts, vocabulary size, maximum positions, rotary base, normalization epsilon and the four scaling values SHALL be available to the graph builder

#### Scenario: Inconsistent Granite configuration
- **WHEN** required fields are missing, have the wrong type, or are inconsistent (for example hidden size not divisible by head count)
- **THEN** parsing SHALL fail with an error naming the field
