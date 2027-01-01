# SmallAIOS GPU kernels

The programs that run on the Orin's GPU, in Rust (OpenSpec change
`orin-ga10b-compute-v1`, design decision 13). The crate is for the GPU only, so it
stands outside the workspace: `just test`, `just clippy` and the kernel images do
not build it.

| Kernel | Does | For |
|---|---|---|
| `vector_add` | `c[i] = a[i] + b[i]` | The first launch |
| `block_dot` | Dot product for each block, summed in shared memory | The wrappers, in the shape of a matrix product |
| `pass_on` | Each thread hands a value to a faster one, across a barrier | Shows a barrier that does not hold |
| `write_last` | Computes for a given number of rounds, then writes | Is a launch reported as finished too early? |
| `mv_panel` | Matrix of BF16 in panels of 32 rows, times a vector | The matrix products of Granite |
| `endless` | Never ends if its limit is 0 | Can a hung kernel be stopped? |

## Build and test

```bash
just gpu-kernels                # the Orin (sm_87), to build/gpu-kernels/
just test-gpu-kernels           # lints and the tests of the build. No GPU needed
just run-gpu-kernels            # on a PC with an NVIDIA GPU of generation sm_86
```

The build needs the Rust version in `rust-toolchain.toml` and NVIDIA's `ptxas`
12.6.85 (CUDA toolkit 12.6; another place: `--ptxas FILE`). Any other version is
refused. `--ptx-only` does without `ptxas`. Each build is clean, takes about 10
seconds, and gives the same bytes for the same source. The manifest beside the
image names source, tools, options and checksums.

On WSL2 the driver may need `LD_LIBRARY_PATH=/usr/lib/wsl/lib`.

`run-gpu-kernels` compares with the CPU bit by bit. It tests the source and the
arithmetic, not the machine code for the Orin and not our own way to launch it.
It runs `endless` only with a limit: without one it could hang the display.

**Never commit or pass on an image.** NVIDIA's licence for `ptxas` does not
clearly allow it. git ignores `*.cubin`, and CI refuses one under any name. The
licence also disclaims use in critical systems.

## Rules for a new kernel

- Declare it with `declare_kernel!(name, barriers = N)`.
- Call `barrier()` directly in the kernel, never under a condition or in a loop.
  Each thread has to pass every barrier exactly once. The build checks this.
- No panics and no calls. Indexing a slice can panic: use pointers. Dividing by a
  variable can, too.
- No stack: the build refuses a kernel that needs memory for it.
- All assembly goes in `src/gpu.rs`.
- Add a comparison with the CPU to `scripts/run_gpu_kernels.py`, with several block
  sizes if there is a barrier. A test may pass without the barrier, as that of
  `block_dot` does, so try it.
