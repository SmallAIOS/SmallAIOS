# Spec Delta

## ADDED Requirements

### Requirement: Granite architecture detection and configuration
The loader SHALL recognize the Granite causal-language-model family from `config.json` and parse the configuration fields its graph builder needs.

#### Scenario: Granite detection
- **WHEN** `config.json` has `"architectures": ["GraniteForCausalLM"]`
- **THEN** the loader SHALL recognize this as the Granite family
- **AND** route loading to the Granite graph builder

#### Scenario: Granite fields parsed
- **WHEN** a Granite `config.json` is parsed
- **THEN** the layer count, hidden size, head counts, vocabulary size, maximum positions, rotary base, normalization epsilon and the four scaling values SHALL be available to the graph builder

#### Scenario: Inconsistent Granite configuration
- **WHEN** required fields are missing, have the wrong type, or are inconsistent (for example hidden size not divisible by head count)
- **THEN** parsing SHALL fail with an error naming the field
