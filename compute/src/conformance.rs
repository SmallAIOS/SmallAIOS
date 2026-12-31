// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Conformance harness: runs every contract vector against a back end.
//!
//! [`run`] needs only `alloc`, so a unit test, an emulated binary and a
//! board bring-up image can all call it. The vectors come from
//! `tools/llm-fixtures/contract_vectors.py`, which computes them without
//! this crate's kernels; that file documents the binary format.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::backend::{CacheSpec, ExecutionBackend};
use crate::contract::{
    Kernel, KernelCall, Operand, Output, Tolerance, Weight, WeightBytes, WeightEncoding,
    CONTRACT_VERSION,
};

const VECTORS: [(Kernel, &[u8]); 8] = [
    (
        Kernel::Embed,
        include_bytes!("../tests/vectors/v1/embed.bin"),
    ),
    (
        Kernel::Linear,
        include_bytes!("../tests/vectors/v1/linear.bin"),
    ),
    (
        Kernel::RmsNorm,
        include_bytes!("../tests/vectors/v1/rms_norm.bin"),
    ),
    (Kernel::Rope, include_bytes!("../tests/vectors/v1/rope.bin")),
    (
        Kernel::Attention,
        include_bytes!("../tests/vectors/v1/attention.bin"),
    ),
    (
        Kernel::GatedSilu,
        include_bytes!("../tests/vectors/v1/gated_silu.bin"),
    ),
    (
        Kernel::AddScaled,
        include_bytes!("../tests/vectors/v1/add_scaled.bin"),
    ),
    (
        Kernel::Select,
        include_bytes!("../tests/vectors/v1/select.bin"),
    ),
];

/// Result for one kernel with one weight encoding.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Every vector was within tolerance.
    Passed {
        /// Number of vectors run.
        vectors: usize,
        /// Largest deviation as a fraction of the permitted one.
        worst: f32,
    },
    /// At least one vector was not.
    Failed {
        /// Vector with the worst result.
        vector: String,
        /// Its deviation as a multiple of the permitted one; infinite
        /// for an error, a wrong index or a finiteness mismatch.
        worst: f32,
        /// The element or error behind it.
        detail: String,
    },
    /// The back end does not claim this combination; nothing was run.
    Unsupported,
}

/// One line of a [`Report`].
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The kernel.
    pub kernel: Kernel,
    /// Weight encoding, for a kernel that reads a weight.
    pub encoding: Option<WeightEncoding>,
    /// What happened.
    pub outcome: Outcome,
}

/// What a back end did with the whole vector set.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// Name of the back end.
    pub backend: String,
    /// Kernel implementation it reported, such as `scalar`.
    pub implementation: &'static str,
    /// One entry per kernel and encoding present in the vectors.
    pub entries: Vec<Entry>,
}

impl Report {
    /// No vector failed and at least one ran. Unsupported entries do
    /// not count against a back end that covers part of the contract.
    pub fn is_conformant(&self) -> bool {
        self.vectors_passed() > 0
            && !self
                .entries
                .iter()
                .any(|e| matches!(e.outcome, Outcome::Failed { .. }))
    }

    /// Whether every kernel and encoding in the vectors is supported.
    pub fn is_complete(&self) -> bool {
        !self
            .entries
            .iter()
            .any(|e| e.outcome == Outcome::Unsupported)
    }

    /// Vectors in the entries that passed.
    pub fn vectors_passed(&self) -> usize {
        self.entries
            .iter()
            .map(|e| match e.outcome {
                Outcome::Passed { vectors, .. } => vectors,
                _ => 0,
            })
            .sum()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "contract v{CONTRACT_VERSION} on {} ({})",
            self.backend, self.implementation
        )?;
        for e in &self.entries {
            let encoding = e.encoding.map_or("-", WeightEncoding::name);
            write!(f, "  {:<10} {encoding:<4} ", e.kernel.name())?;
            match &e.outcome {
                Outcome::Passed { vectors, worst } => {
                    writeln!(f, "pass, {vectors} vectors, worst {worst:.3} of tolerance")?
                }
                Outcome::Failed {
                    vector,
                    worst,
                    detail,
                } => writeln!(f, "FAIL, vector {vector}, {worst:.3} x tolerance: {detail}")?,
                Outcome::Unsupported => writeln!(f, "unsupported")?,
            }
        }
        Ok(())
    }
}

/// Run every vector the back end claims to support.
///
/// Weights and caches created along the way stay in the back end, so
/// give this one that is not in use.
pub fn run(backend: &mut dyn ExecutionBackend) -> Report {
    let mut entries: Vec<Entry> = Vec::new();
    for (kernel, bytes) in VECTORS {
        let Some(cases) = parse(kernel, bytes) else {
            entries.push(Entry {
                kernel,
                encoding: None,
                outcome: failure("(file)", String::from("vector file is malformed")),
            });
            continue;
        };
        for case in cases {
            let encoding = case.call.encoding();
            let supported = backend.can_run(&case.call);
            let at = entries
                .iter()
                .position(|e| (e.kernel, e.encoding) == (kernel, encoding))
                .unwrap_or_else(|| {
                    let outcome = if supported {
                        Outcome::Passed {
                            vectors: 0,
                            worst: 0.0,
                        }
                    } else {
                        Outcome::Unsupported
                    };
                    entries.push(Entry {
                        kernel,
                        encoding,
                        outcome,
                    });
                    entries.len() - 1
                });
            if supported {
                let result = run_case(backend, &case);
                merge(&mut entries[at].outcome, &case.name, result);
            }
        }
    }
    Report {
        backend: backend.name().to_string(),
        implementation: backend.capabilities().implementation,
        entries,
    }
}

fn failure(vector: &str, detail: String) -> Outcome {
    Outcome::Failed {
        vector: vector.to_string(),
        worst: f32::INFINITY,
        detail,
    }
}

/// Fold one vector's result into its entry, keeping the worst.
fn merge(outcome: &mut Outcome, name: &str, (deviation, detail): (f32, String)) {
    let failed = deviation > 1.0;
    match outcome {
        Outcome::Passed { vectors, worst } if !failed => {
            *vectors += 1;
            *worst = worst.max(deviation);
        }
        Outcome::Failed { worst, .. } if !failed || deviation <= *worst => {}
        _ => {
            *outcome = Outcome::Failed {
                vector: name.to_string(),
                worst: deviation,
                detail,
            }
        }
    }
}

/// Worst deviation over a vector's steps, relative to the tolerance.
fn run_case(backend: &mut dyn ExecutionBackend, case: &Case) -> (f32, String) {
    let error = |e| (f32::INFINITY, format!("{e}"));
    let mut handles = Vec::new();
    if let Some(weight) = &case.weight {
        match backend.prepare_weight(weight.clone()) {
            Ok(handle) => handles.push(Operand::Weight(handle)),
            Err(e) => return error(e),
        }
    }
    if let Some(spec) = case.cache {
        match backend.create_cache(spec) {
            Ok(handle) => handles.push(Operand::Cache(handle)),
            Err(e) => return error(e),
        }
    }
    let tolerance = case.call.kernel().tolerance();
    let mut worst = (0.0, String::new());
    for (n, step) in case.steps.iter().enumerate() {
        let mut call = case.call;
        if let KernelCall::Attention {
            rows,
            heads,
            head_dim,
            ..
        } = &mut call
        {
            *rows = step.expected.len() / (*heads * *head_dim);
        }
        let mut operands: Vec<Operand<'_>> = step.operands.iter().map(Data::operand).collect();
        operands.extend_from_slice(&handles);
        let result = match &step.expected {
            Data::F32(want) => {
                let mut got = vec![0.0; want.len()];
                backend
                    .dispatch(&call, &operands, Output::F32(&mut got))
                    .map(|()| compare(&got, want, tolerance))
            }
            Data::U32(want) => {
                let mut got = vec![0; want.len()];
                backend
                    .dispatch(&call, &operands, Output::Indices(&mut got))
                    .map(|()| match got.iter().zip(want).position(|(g, w)| g != w) {
                        None => (0.0, String::new()),
                        Some(i) => (
                            f32::INFINITY,
                            format!("index {i} is {}, expected {}", got[i], want[i]),
                        ),
                    })
            }
        };
        let (deviation, detail) = match result {
            Ok(result) => result,
            Err(e) => return error(e),
        };
        if deviation > worst.0 {
            worst = (deviation, format!("step {n}, {detail}"));
        }
    }
    worst
}

fn compare(got: &[f32], want: &[f32], tolerance: Tolerance) -> (f32, String) {
    let mut worst = (0.0, String::new());
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        let deviation = if g.is_finite() != w.is_finite() {
            f32::INFINITY
        } else if !w.is_finite() || g == w {
            0.0
        } else {
            match tolerance {
                Tolerance::Exact => f32::INFINITY,
                Tolerance::Within { absolute, relative } => {
                    (g - w).abs() / (absolute + relative * w.abs())
                }
            }
        };
        if deviation > worst.0 {
            worst = (deviation, format!("element {i} is {g:e}, expected {w:e}"));
        }
    }
    worst
}

// ---------------------------------------------------------------------------
// Vector files
// ---------------------------------------------------------------------------

enum Data {
    F32(Vec<f32>),
    U32(Vec<u32>),
}

impl Data {
    fn len(&self) -> usize {
        match self {
            Data::F32(v) => v.len(),
            Data::U32(v) => v.len(),
        }
    }

    fn operand(&self) -> Operand<'_> {
        match self {
            Data::F32(v) => Operand::F32(v),
            Data::U32(v) => Operand::Tokens(v),
        }
    }
}

struct Step {
    operands: Vec<Data>,
    expected: Data,
}

struct Case {
    name: String,
    /// For attention, `rows` is set per step.
    call: KernelCall,
    weight: Option<Weight>,
    cache: Option<CacheSpec>,
    steps: Vec<Step>,
}

/// Cursor over a vector file; every read is bounds checked.
struct Reader(&'static [u8]);

impl Reader {
    fn take(&mut self, n: usize) -> Option<&'static [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<usize> {
        self.array::<1>().map(|[b]| usize::from(b))
    }

    fn u32(&mut self) -> Option<usize> {
        self.array().map(|b| u32::from_le_bytes(b) as usize)
    }

    fn blob(&mut self) -> Option<&'static [u8]> {
        let n = self.u32()?;
        self.take(n)
    }

    fn data(&mut self) -> Option<Data> {
        let kind = self.u8()?;
        let words = self
            .blob()?
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        match kind {
            0 => Some(Data::F32(words.map(f32::from_bits).collect())),
            1 => Some(Data::U32(words.collect())),
            _ => None,
        }
    }
}

fn parse(kernel: Kernel, bytes: &'static [u8]) -> Option<Vec<Case>> {
    let mut r = Reader(bytes);
    if r.take(4)? != b"SLCV" || r.u32()? != CONTRACT_VERSION as usize {
        return None;
    }
    let count = r.u32()?;
    let cases = (0..count)
        .map(|_| parse_case(kernel, &mut r))
        .collect::<Option<Vec<_>>>()?;
    (r.0.is_empty() && !cases.is_empty()).then_some(cases)
}

fn parse_case(kernel: Kernel, r: &mut Reader) -> Option<Case> {
    let n = r.u8()?;
    let name = core::str::from_utf8(r.take(n)?).ok()?.to_string();
    let encoding = match r.u8()? {
        0 => None,
        n => Some(*WeightEncoding::ALL.get(n - 1)?),
    };
    let count = r.u8()?;
    let params = (0..count)
        .map(|_| r.array().map(f64::from_le_bytes))
        .collect::<Option<Vec<_>>>()?;
    let (rows, cols, data, scales) = (r.u32()?, r.u32()?, r.blob()?, r.blob()?);
    let weight = encoding.map(|encoding| Weight {
        rows,
        cols,
        encoding,
        data: WeightBytes::Static(data),
        scales: WeightBytes::Static(scales),
    });
    let capacity = r.u32()?;
    let steps = r.u32()?;
    let steps = (0..steps)
        .map(|_| {
            let n = r.u8()?;
            Some(Step {
                operands: (0..n).map(|_| r.data()).collect::<Option<_>>()?,
                expected: r.data()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let call = parse_call(kernel, encoding, &params)?;
    let cache = match call {
        KernelCall::Attention {
            kv_heads, head_dim, ..
        } => Some(CacheSpec {
            layers: 1,
            kv_heads,
            head_dim,
            capacity,
        }),
        _ => None,
    };
    Some(Case {
        name,
        call,
        weight,
        cache,
        steps,
    })
}

fn parse_call(
    kernel: Kernel,
    encoding: Option<WeightEncoding>,
    params: &[f64],
) -> Option<KernelCall> {
    let n = |i: usize| params.get(i).map(|&v| v as usize);
    let f = |i: usize| params.get(i).map(|&v| v as f32);
    Some(match kernel {
        Kernel::Embed => KernelCall::Embed {
            tokens: n(0)?,
            vocab: n(1)?,
            width: n(2)?,
            scale: f(3)?,
            encoding: encoding?,
        },
        Kernel::Linear => KernelCall::Linear {
            rows: n(0)?,
            input: n(1)?,
            output: n(2)?,
            scale: f(3)?,
            encoding: encoding?,
        },
        Kernel::RmsNorm => KernelCall::RmsNorm {
            rows: n(0)?,
            width: n(1)?,
            epsilon: f(2)?,
            encoding: encoding?,
        },
        Kernel::Rope => KernelCall::Rope {
            rows: n(0)?,
            heads: n(1)?,
            head_dim: n(2)?,
            theta: f(3)?,
            position: n(4)?,
        },
        Kernel::Attention => KernelCall::Attention {
            rows: 0,
            heads: n(0)?,
            kv_heads: n(1)?,
            head_dim: n(2)?,
            scale: f(3)?,
            layer: 0,
        },
        Kernel::GatedSilu => KernelCall::GatedSilu { len: n(0)? },
        Kernel::AddScaled => KernelCall::AddScaled {
            len: n(0)?,
            alpha: f(1)?,
        },
        Kernel::Select => KernelCall::Select {
            len: n(0)?,
            k: n(1)?,
        },
    })
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::backend::{CacheHandle, Capabilities, WeightHandle};
    use crate::contract::ContractError;
    use crate::cpu::CpuBackend;

    #[test]
    fn the_scalar_reference_passes_every_vector() {
        let report = run(&mut CpuBackend::default());
        std::println!("{report}");
        assert!(report.is_conformant() && report.is_complete(), "{report}");
        // Eight kernels, three of them in two encodings.
        assert_eq!(report.entries.len(), 11);
        assert_eq!(report.vectors_passed(), 65);
    }

    type Tamper = fn(&KernelCall, &mut Output<'_>);

    /// The reference with one fault or one missing capability.
    struct Altered {
        inner: CpuBackend,
        tamper: Tamper,
        kernels: Option<&'static [(Kernel, &'static [WeightEncoding])]>,
    }

    impl ExecutionBackend for Altered {
        fn name(&self) -> &str {
            "altered"
        }
        fn probe(&self) -> bool {
            true
        }
        fn capabilities(&self) -> Capabilities {
            let mut caps = self.inner.capabilities();
            caps.kernels = self.kernels.unwrap_or(caps.kernels);
            caps
        }
        fn prepare_weight(&mut self, weight: Weight) -> Result<WeightHandle, ContractError> {
            self.inner.prepare_weight(weight)
        }
        fn create_cache(&mut self, spec: CacheSpec) -> Result<CacheHandle, ContractError> {
            self.inner.create_cache(spec)
        }
        fn truncate_cache(&mut self, c: CacheHandle, len: usize) -> Result<(), ContractError> {
            self.inner.truncate_cache(c, len)
        }
        fn dispatch(
            &mut self,
            call: &KernelCall,
            operands: &[Operand<'_>],
            mut output: Output<'_>,
        ) -> Result<(), ContractError> {
            let again = match &mut output {
                Output::F32(out) => Output::F32(out),
                Output::Indices(out) => Output::Indices(out),
            };
            self.inner.dispatch(call, operands, again)?;
            (self.tamper)(call, &mut output);
            Ok(())
        }
    }

    fn altered(tamper: Tamper) -> Report {
        run(&mut Altered {
            inner: CpuBackend::default(),
            tamper,
            kernels: None,
        })
    }

    /// The failures in a report, as `(kernel, vector, deviation)`.
    fn failures(report: &Report) -> Vec<(Kernel, &str, f32)> {
        report
            .entries
            .iter()
            .filter_map(|e| match &e.outcome {
                Outcome::Failed { vector, worst, .. } => Some((e.kernel, vector.as_str(), *worst)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_perturbed_kernel_fails_by_name_with_its_worst_vector() {
        let report = altered(|call, out| {
            if let (KernelCall::AddScaled { len: 33, .. }, Output::F32(out)) = (call, out) {
                out[5] += 1.0;
            }
        });
        assert!(!report.is_conformant());
        let failed = failures(&report);
        assert_eq!(failed.len(), 1, "{report}");
        let (kernel, vector, worst) = failed[0];
        assert_eq!((kernel, vector), (Kernel::AddScaled, "33"));
        assert!(worst > 100.0 && worst.is_finite());
        assert!(std::format!("{report}").contains("add_scaled -    FAIL, vector 33"));
    }

    #[test]
    fn small_errors_pass_and_wrong_finiteness_or_indices_fail() {
        let report = altered(|_, out| {
            if let Output::F32(out) = out {
                out.iter_mut().for_each(|y| *y += 5e-5);
            }
        });
        assert!(report.is_conformant(), "{report}");

        let report = altered(|call, out| {
            if let (KernelCall::Rope { .. }, Output::F32(out)) = (call, out) {
                out.iter_mut().filter(|y| y.is_nan()).for_each(|y| *y = 0.0);
            }
        });
        let failed = failures(&report);
        assert_eq!(failed.len(), 1, "{report}");
        assert_eq!(
            failed[0],
            (Kernel::Rope, "2x2x6-at-7-nonfinite", f32::INFINITY)
        );

        let report = altered(|call, out| {
            if let (KernelCall::Select { len: 5, .. }, Output::Indices(out)) = (call, out) {
                out[0] = 3; // the second of three tied maxima
            }
        });
        assert_eq!(
            failures(&report),
            [(Kernel::Select, "argmax-tie", f32::INFINITY)]
        );
    }

    #[test]
    fn missing_support_is_reported_as_unsupported() {
        let report = run(&mut Altered {
            inner: CpuBackend::default(),
            tamper: |_, _| {},
            kernels: Some(&[(Kernel::Linear, &[WeightEncoding::Bf16])]),
        });
        assert!(report.is_conformant() && !report.is_complete());
        for e in &report.entries {
            let claimed = (e.kernel, e.encoding) == (Kernel::Linear, Some(WeightEncoding::Bf16));
            assert_eq!(e.outcome != Outcome::Unsupported, claimed);
        }

        let report = run(&mut Altered {
            inner: CpuBackend::default(),
            tamper: |_, _| {},
            kernels: Some(&[]),
        });
        assert!(!report.is_conformant(), "running nothing is not a pass");
    }

    #[test]
    fn a_damaged_vector_file_does_not_parse() {
        let (kernel, bytes) = VECTORS[0];
        assert!(parse(kernel, bytes).is_some());
        for cut in [0, 3, 8, 12, 40, bytes.len() - 1] {
            assert!(parse(kernel, &bytes[..cut]).is_none(), "cut at {cut}");
        }
        // Another contract version.
        let mut other = bytes.to_vec();
        other[4] += 1;
        assert!(parse(kernel, Vec::leak(other)).is_none());
    }
}
