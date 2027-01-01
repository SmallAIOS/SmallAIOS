# Spec Delta

## Purpose
Defines how SmallAIOS turns an IBM Granite attention-only causal language model directory into an executable decoder graph, and which Granite variants are accepted.

## ADDED Requirements

### Requirement: Granite decoder graph construction
The loader SHALL build an executable decoder graph for a Granite attention-only causal language model from its configuration and safetensors weights, taking token IDs as input and producing next-token logits.

#### Scenario: Build from a model directory
- **WHEN** a directory contains a Granite `config.json` and its safetensors weights (single file or sharded)
- **THEN** the loader SHALL produce a graph with one decoder block per configured hidden layer
- **AND** the graph SHALL accept token IDs and produce logits over the configured vocabulary size

#### Scenario: Missing weight tensor
- **WHEN** a tensor the architecture requires is absent from the weights
- **THEN** the loader SHALL fail with an error naming the missing tensor

#### Scenario: Tied output embedding
- **WHEN** the checkpoint has no separate output-projection weight
- **THEN** the loader SHALL use the token-embedding weight for the output projection

### Requirement: Granite scaling scalars
The graph SHALL apply Granite's configured embedding, attention, residual and logits scaling values where the reference architecture applies them.

#### Scenario: Scalars taken from configuration
- **WHEN** `config.json` specifies the four scaling values
- **THEN** the built graph SHALL apply those values
- **AND** SHALL NOT substitute defaults for values that are present

#### Scenario: Numerical agreement with the reference
- **WHEN** the reduced-size Granite fixture is run on a fixed token sequence
- **THEN** the logits SHALL match the committed reference logits within the tolerance recorded with the fixture

### Requirement: Unsupported Granite variants are rejected
The loader SHALL refuse Granite checkpoints whose configuration declares layer types other than attention decoder blocks.

#### Scenario: Hybrid state-space checkpoint
- **WHEN** a Granite `config.json` declares state-space (Mamba-style) or other non-attention layers
- **THEN** the loader SHALL fail with an error stating that the variant is unsupported
- **AND** SHALL NOT build a partial graph
