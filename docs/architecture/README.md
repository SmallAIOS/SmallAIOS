# SmallAIOS Architecture (4+1 View Model)

This directory contains architectural documentation following the Kruchten 4+1 View Model, drawn in PlantUML.

The diagrams show the `develop` branch. Colors give the state of each part:

- **green, works:** a program that runs today uses it
- **yellow, library only:** built and tested, but no program does its real work with it yet, or built, with no recorded boot
- **blue, in progress:** exists in open pull requests, not merged

What is only planned is named in the legends and not drawn as if it ran.

## Views

| View | File | Description |
|------|------|-------------|
| **Logical** | `logical-view.puml` | All crates in four layers, with their Cargo dependencies |
| **Process, container** | `process-view.puml` | From start to answer: models, HTTP server, inference and chat |
| **Process, bare metal** | `process-view-bare-metal.puml` | How far each kernel gets today |
| **Process, Orin** | `orin-path.puml` | Granite on the bare Jetson Orin: on the CPU, and with the matrix products on the GPU |
| **Physical** | `physical-view.puml` | Machines, images and connections |
| **Development** | `development-view.puml` | Branches, CI jobs by effect (required, runs, advisory), releases |
| **Scenarios** | `scenarios.puml` | Container start to first inference (works), QUIC handshake (unit tests only; the product build refuses it), kernel tensor pool (library only) |

## Framework

The 4+1 View Model (Kruchten, 1995) is ISO/IEC/IEEE 42010 compatible and maps naturally to safety-critical documentation requirements:

- **Logical View** supports AUTOSAR-style software component modeling
- **Process View** documents the order of steps and is a starting point for timing analysis
- **Physical View** maps to DO-178C deployment documentation
- **Development View** traces to CI/CD qualification evidence
- **Scenarios** provide validation test cases for each view

## Rendering

PlantUML diagrams can be rendered with:

```bash
# Local rendering (requires Java, graphviz and PlantUML)
java -jar plantuml.jar docs/architecture.puml docs/architecture/*.puml

# VS Code: Install PlantUML extension for live preview
```

The documentation site shows the diagrams that `docs/architecture.rst` includes. `scenarios.puml` holds three diagrams in one file and is not on the site.

## Keeping the Diagrams Correct

- `docs/architecture.puml` is the overview. README.md shows it through a link that contains its source, so a change there needs a new link.
- Dependencies come from the `Cargo.toml` files. `cargo metadata --no-deps --format-version 1` lists them. In `logical-view.puml` every production dependency is an arrow or one of the marks K (kernel) and S (security).
- The state of a part comes from the programs: `container/src/main.rs` and `kernel_main` in `arch/*/src/lib.rs`.
