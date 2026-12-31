# SmallAIOS Formal Verification

This directory contains formal models for verifying safety and liveness properties of SmallAIOS protocols and algorithms.

## Tool Division of Responsibility

| Tool | Property Type | Models | Location |
|------|--------------|--------|----------|
| **TLA+** (TLC) | Safety invariants and properties in a bounded state space. Deadlocks are **not** checked | <!--count:tla-models-->24<!--/count--> models in CI | `formal/tla/` |
| **SPIN** (Promela) | Liveness (LTL), protocol conformance, fairness | <!--count:spin-models-->7<!--/count--> models | `formal/spin/`, `formal/promela/` |
| **Lean 4** | Theorem proving (mathematical proofs) | Experimental | `formal/lean4/` |

### When to Use TLA+

- **Safety properties**: "Nothing bad ever happens" — invariants that must hold in every reachable state
- **Deadlock freedom**: TLC can check that the system never reaches a state where no process can progress.
  This project does **not** use that check: every model is run with `-deadlock`, which switches it off.
  No model here proves freedom from deadlock
- **Bounded model checking**: State spaces that can be fully explored with small constants
- **Examples**: Memory allocator correctness, protocol state machine validity, arbitration fairness

### When to Use SPIN

- **Liveness properties**: "Something good eventually happens" — expressed as LTL formulas
- **Protocol conformance**: Verify message exchange sequences match specifications
- **Fairness**: Verify that no process is starved indefinitely
- **Examples**: QUIC handshake completion, IPC message delivery, scheduler fairness

### Overlap and Complementarity

Both tools can check some of the same properties, but excel in different areas:

- TLA+ is better for abstract protocol design and invariant checking
- SPIN is better for LTL liveness checking and counterexample generation
- Using both provides defense-in-depth: TLA+ catches safety violations, SPIN catches liveness violations

## Directory Structure

```
formal/
├── tla/              # TLA+ models and configs
│   ├── *.tla         # TLA+ specifications
│   └── *.cfg         # TLC model checker configs
├── spin/             # SPIN/Promela models (legacy location)
│   ├── ipc_pubsub.pml
│   ├── PubSubRouting.pml
│   ├── TcpStateMachine.pml
│   ├── InferencePipeline.pml
│   └── lockout.pml
├── promela/          # SPIN/Promela models (new)
│   ├── quic_handshake.pml
│   └── scheduler_fairness.pml
├── kani/             # Kani proof harnesses
├── coq/              # Coq proof (experimental)
└── lean4/            # Lean 4 proofs (experimental)
```

## Running Verification

### TLA+
```bash
TLA2TOOLS=/path/to/tla2tools.jar just tla-verify                 # all models, as in CI
TLA2TOOLS=/path/to/tla2tools.jar just tla-verify --only Scheduler
TLA2TOOLS=/path/to/tla2tools.jar just tla-verify --time-limit 0  # no time limit
```

CI and `just tla-verify` run the same script, `scripts/tla_verify.py`, with the same list of models: `tla.models` in
`formal/models.toml`. Each model has 5 minutes. A model counts as verified only if TLC ends without an error and
reports a completed check. A model that fails or reaches the time limit is not verified, and the run fails.

The configurations under `tla.must_fail` leave one rule out of a model; TLC must find a violated invariant for them.

Five `.tla` files are run by nobody. `tla.not_run` in the same file names them with the reason; two of them have no
`.cfg` file. A new `.tla` file must be put on one of the two lists, or the run fails.

### SPIN
```bash
# Single model
spin -a formal/promela/quic_handshake.pml
cc -o pan pan.c
./pan -a  # Check LTL properties

# All models, as in CI
just spin-verify
just spin-verify --only TcpStateMachine
```

CI and `just spin-verify` run the same script, `scripts/spin_verify.py`, on every `.pml` file in the two folders.
`./pan` ends with status 0 even when it finds an error, so the script reads the output: a model is verified only if
the search completed with `errors: 0`.

**Two of the <!--count:spin-models-->7<!--/count--> models are verified today: `TcpStateMachine` and `ipc_pubsub`.** The other five fail and are named in
`formal/known-failures.toml`, each with what goes wrong and the change that will repair it. Their properties are not
proven. The run fails when a model fails that is not on that list, when a listed model passes, when it fails in
another way than the list says, or when the list names a model that does not exist.

For a model with several LTL claims, `./pan -a` checks only the first one. The script says so in its output.

The two verified models have no LTL claim. For them `./pan` checks only their assertions and that no process stops
in a state that is not marked as an end state. "Verified" therefore means safety within the model's bounds, and no
liveness property. All LTL claims of this folder are in three of the five failing models (`lockout`,
`quic_handshake`, `scheduler_fairness`).

## CI Integration

- **TLA+**: Runs on every PR and push to main/develop (`.github/workflows/ci.yml`, job `tla-verify`)
- **SPIN**: Runs on every PR and push (`.github/workflows/ci.yml`, job `spin-verify`)
- A failed model fails its job. Neither job sets `continue-on-error`.
- Both have a 5-minute limit per model. A model that reaches it is "not verified", which fails the TLA+ job and,
  for a SPIN model that is not on the list of known failures, the SPIN job
- Both jobs first test their runner script against results it must accept and must reject
