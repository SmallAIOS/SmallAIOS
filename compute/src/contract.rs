// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The LLM operator contract: the closed, versioned list of numerical
//! kernels one decoder step needs.
//!
//! A [`KernelCall`] names a kernel with its shapes and parameters. The
//! data travels separately, as [`Operand`]s and one [`Output`], so a
//! call can be planned and bound to a back end before any data exists.
//! [`validate`] checks data against a call; every back end runs it
//! before touching an output.
//!
//! Activations are `f32` in row-major order. `docs/llm-operator-contract.md`
//! has the full definition of each kernel; the scalar code in
//! [`crate::cpu`] is the reference that decides disagreements.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::fmt;

use crate::backend::{CacheHandle, WeightHandle};

/// Version of the kernel list, signatures and tolerances in this module.
pub const CONTRACT_VERSION: u32 = 1;

/// One past the highest sequence position a rotary call may name.
pub const MAX_POSITIONS: usize = 1 << 20;

/// The kernels of contract version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kernel {
    /// Rows of a table selected by token id, times a scalar.
    Embed,
    /// `Y = s · X · Wᵀ`.
    Linear,
    /// Root-mean-square normalization of each row.
    RmsNorm,
    /// Rotary position embedding, half-split layout.
    Rope,
    /// Causal grouped-query attention over a key/value cache.
    Attention,
    /// `silu(gate) ⊙ up`.
    GatedSilu,
    /// `x + α · y`.
    AddScaled,
    /// Indices of the `k` largest logits.
    Select,
}

impl Kernel {
    /// Every kernel, in contract order.
    pub const ALL: [Kernel; 8] = [
        Kernel::Embed,
        Kernel::Linear,
        Kernel::RmsNorm,
        Kernel::Rope,
        Kernel::Attention,
        Kernel::GatedSilu,
        Kernel::AddScaled,
        Kernel::Select,
    ];

    /// The name used in documentation, errors and vector files.
    pub fn name(self) -> &'static str {
        match self {
            Kernel::Embed => "embed",
            Kernel::Linear => "linear",
            Kernel::RmsNorm => "rms_norm",
            Kernel::Rope => "rope",
            Kernel::Attention => "attention",
            Kernel::GatedSilu => "gated_silu",
            Kernel::AddScaled => "add_scaled",
            Kernel::Select => "select",
        }
    }

    /// Whether the kernel reads a prepared weight.
    pub fn takes_weight(self) -> bool {
        matches!(self, Kernel::Embed | Kernel::Linear | Kernel::RmsNorm)
    }

    /// How far a result may be from the reference.
    pub fn tolerance(self) -> Tolerance {
        match self {
            Kernel::Select => Tolerance::Exact,
            Kernel::Attention => Tolerance::Within {
                absolute: 2e-4,
                relative: 2e-4,
            },
            _ => Tolerance::Within {
                absolute: 1e-4,
                relative: 1e-4,
            },
        }
    }
}

impl fmt::Display for Kernel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Permitted deviation of a kernel result from the reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tolerance {
    /// The result must be identical.
    Exact,
    /// Per element, `|got - reference| <= absolute + relative · |reference|`.
    Within {
        /// Absolute part of the bound.
        absolute: f32,
        /// Part of the bound proportional to the reference value.
        relative: f32,
    },
}

/// How the elements of a weight are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WeightEncoding {
    /// Little-endian IEEE 754 single precision.
    F32,
    /// Little-endian bfloat16, the top half of an `f32`.
    Bf16,
    /// Signed 8-bit codes with one `f32` scale per row.
    Q8,
    /// Signed 4-bit codes with one `f16` scale per block of 32 columns.
    Q4,
}

impl WeightEncoding {
    /// Every encoding the contract names.
    pub const ALL: [WeightEncoding; 4] = [
        WeightEncoding::F32,
        WeightEncoding::Bf16,
        WeightEncoding::Q8,
        WeightEncoding::Q4,
    ];

    /// The name used in documentation, errors and reports.
    pub fn name(self) -> &'static str {
        match self {
            WeightEncoding::F32 => "f32",
            WeightEncoding::Bf16 => "bf16",
            WeightEncoding::Q8 => "q8",
            WeightEncoding::Q4 => "q4",
        }
    }
}

impl fmt::Display for WeightEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Weight bytes a back end may keep without copying them.
///
/// A back end that reads weights in place holds this; one with its own
/// memory uploads the bytes and drops it. Sharing ownership of the
/// mapping (rather than borrowing it) lets one owned session hold both.
#[derive(Clone)]
pub enum WeightBytes {
    /// Bytes that live as long as the program, such as a flash image.
    Static(&'static [u8]),
    /// Part of a buffer or file mapping kept alive by this handle.
    Shared {
        /// The whole buffer.
        owner: Arc<dyn AsRef<[u8]> + Send + Sync>,
        /// Offset of the first byte.
        start: usize,
        /// Number of bytes.
        len: usize,
    },
}

impl WeightBytes {
    /// Take ownership of `bytes`.
    pub fn owned<B: AsRef<[u8]> + Send + Sync + 'static>(bytes: B) -> Self {
        let len = bytes.as_ref().len();
        WeightBytes::Shared {
            owner: Arc::new(bytes),
            start: 0,
            len,
        }
    }

    /// The bytes. Empty if a shared range lies outside its owner, which
    /// weight validation then reports as a length mismatch.
    pub fn as_slice(&self) -> &[u8] {
        match self {
            WeightBytes::Static(bytes) => bytes,
            WeightBytes::Shared { owner, start, len } => start
                .checked_add(*len)
                .and_then(|end| (**owner).as_ref().get(*start..end))
                .unwrap_or(&[]),
        }
    }
}

impl fmt::Debug for WeightBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WeightBytes({} bytes)", self.as_slice().len())
    }
}

/// A two-dimensional weight, `rows` × `cols`. A normalization weight is
/// one row.
#[derive(Debug, Clone)]
pub struct Weight {
    /// Output width of a projection, or vocabulary size of a table.
    pub rows: usize,
    /// Input width of a projection, or embedding width of a table.
    pub cols: usize,
    /// How `data` is stored.
    pub encoding: WeightEncoding,
    /// Element values or codes.
    pub data: WeightBytes,
    /// Scales of a quantized encoding; empty for a float one.
    pub scales: WeightBytes,
}

impl Weight {
    /// A weight in a float encoding.
    pub fn float(rows: usize, cols: usize, encoding: WeightEncoding, data: WeightBytes) -> Self {
        Weight {
            rows,
            cols,
            encoding,
            data,
            scales: WeightBytes::Static(&[]),
        }
    }

    /// Bytes `data` and `scales` must hold for this shape and encoding,
    /// or `None` if the shape overflows.
    pub fn expected_bytes(&self) -> Option<(usize, usize)> {
        let elements = self.rows.checked_mul(self.cols)?;
        match self.encoding {
            WeightEncoding::F32 => Some((elements.checked_mul(4)?, 0)),
            WeightEncoding::Bf16 => Some((elements.checked_mul(2)?, 0)),
            WeightEncoding::Q8 => Some((elements, self.rows.checked_mul(4)?)),
            WeightEncoding::Q4 => Some((
                self.rows.checked_mul(self.cols.div_ceil(2))?,
                self.rows
                    .checked_mul(self.cols.div_ceil(32))?
                    .checked_mul(2)?,
            )),
        }
    }

    /// Check that the bytes are exactly as long as the shape implies.
    pub fn check(&self) -> Result<(), ContractError> {
        let got = (self.data.as_slice().len(), self.scales.as_slice().len());
        if self.rows == 0 || self.cols == 0 || self.expected_bytes() != Some(got) {
            return Err(ContractError::InvalidWeight(format!(
                "{} weight of {} x {} has {} data and {} scale bytes",
                self.encoding, self.rows, self.cols, got.0, got.1
            )));
        }
        Ok(())
    }
}

/// One kernel with its shapes and parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KernelCall {
    /// Operands: `tokens [tokens]`, `table [vocab, width]`.
    /// Output: `[tokens, width]`.
    Embed {
        /// Number of token ids.
        tokens: usize,
        /// Rows of the table.
        vocab: usize,
        /// Columns of the table.
        width: usize,
        /// Storage of the table.
        encoding: WeightEncoding,
        /// Factor applied to every element.
        scale: f32,
    },
    /// Operands: `x [rows, input]`, `weight [output, input]`.
    /// Output: `[rows, output]`.
    Linear {
        /// Rows of `x`.
        rows: usize,
        /// Columns of `x` and of the weight.
        input: usize,
        /// Rows of the weight.
        output: usize,
        /// Storage of the weight.
        encoding: WeightEncoding,
        /// Factor applied to every element.
        scale: f32,
    },
    /// Operands: `x [rows, width]`, `weight [1, width]`.
    /// Output: `[rows, width]`.
    RmsNorm {
        /// Rows of `x`.
        rows: usize,
        /// Columns of `x`.
        width: usize,
        /// Storage of the weight.
        encoding: WeightEncoding,
        /// Added to the mean square.
        epsilon: f32,
    },
    /// Operand: `x [rows, heads, head_dim]`. Output: the same shape.
    Rope {
        /// Number of consecutive positions.
        rows: usize,
        /// Heads per position.
        heads: usize,
        /// Width of one head; even.
        head_dim: usize,
        /// Base of the frequency progression.
        theta: f32,
        /// Sequence position of the first row.
        position: usize,
    },
    /// Operands: `query [rows, heads, head_dim]`, `key` and `value
    /// [rows, kv_heads, head_dim]`, `cache`.
    /// Output: `[rows, heads, head_dim]`.
    Attention {
        /// Number of new positions.
        rows: usize,
        /// Query heads; a multiple of `kv_heads`.
        heads: usize,
        /// Key/value heads.
        kv_heads: usize,
        /// Width of one head.
        head_dim: usize,
        /// Factor applied to the scores before the softmax.
        scale: f32,
        /// Which layer of the cache to extend and read.
        layer: usize,
    },
    /// Operands: `gate [len]`, `up [len]`. Output: `[len]`.
    GatedSilu {
        /// Number of elements.
        len: usize,
    },
    /// Operands: `x [len]`, `y [len]`. Output: `[len]`.
    AddScaled {
        /// Number of elements.
        len: usize,
        /// Factor applied to `y`.
        alpha: f32,
    },
    /// Operand: `logits [len]`. Output: `k` indices, largest value
    /// first, ties to the lowest index. NaN ranks below every number.
    Select {
        /// Number of logits.
        len: usize,
        /// Number of indices, `1..=len`; 1 is arg-max.
        k: usize,
    },
}

impl KernelCall {
    /// Which kernel this is.
    pub fn kernel(&self) -> Kernel {
        match self {
            KernelCall::Embed { .. } => Kernel::Embed,
            KernelCall::Linear { .. } => Kernel::Linear,
            KernelCall::RmsNorm { .. } => Kernel::RmsNorm,
            KernelCall::Rope { .. } => Kernel::Rope,
            KernelCall::Attention { .. } => Kernel::Attention,
            KernelCall::GatedSilu { .. } => Kernel::GatedSilu,
            KernelCall::AddScaled { .. } => Kernel::AddScaled,
            KernelCall::Select { .. } => Kernel::Select,
        }
    }

    /// Storage of the weight the call reads, if it reads one.
    pub fn encoding(&self) -> Option<WeightEncoding> {
        match self {
            KernelCall::Embed { encoding, .. }
            | KernelCall::Linear { encoding, .. }
            | KernelCall::RmsNorm { encoding, .. } => Some(*encoding),
            _ => None,
        }
    }

    /// `(operand name, rows, cols)` of the weight the call reads.
    pub fn weight_shape(&self) -> Option<(&'static str, usize, usize)> {
        match *self {
            KernelCall::Embed { vocab, width, .. } => Some(("table", vocab, width)),
            KernelCall::Linear { input, output, .. } => Some(("weight", output, input)),
            KernelCall::RmsNorm { width, .. } => Some(("weight", 1, width)),
            _ => None,
        }
    }
}

/// One input of a kernel invocation.
#[derive(Debug, Clone, Copy)]
pub enum Operand<'a> {
    /// Activations in host memory.
    F32(&'a [f32]),
    /// Token ids.
    Tokens(&'a [u32]),
    /// A weight prepared by the back end that runs the call.
    Weight(WeightHandle),
    /// A cache created by the back end that runs the call.
    Cache(CacheHandle),
}

/// Where a kernel invocation writes its result.
#[derive(Debug)]
pub enum Output<'a> {
    /// Activations.
    F32(&'a mut [f32]),
    /// Token indices, for [`Kernel::Select`].
    Indices(&'a mut [u32]),
}

/// Why a kernel call or a back-end request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContractError {
    /// An operand, parameter or output does not satisfy the signature.
    Signature {
        /// The kernel invoked.
        kernel: Kernel,
        /// Name of the offending operand or parameter.
        operand: &'static str,
        /// What was wrong with it.
        detail: String,
    },
    /// The back end does not run this kernel with this encoding.
    Unsupported {
        /// The kernel requested.
        kernel: Kernel,
        /// The weight encoding requested, for a kernel that has one.
        encoding: Option<WeightEncoding>,
    },
    /// The back end implements another version of the contract.
    VersionMismatch {
        /// Version the caller was built for.
        expected: u32,
        /// Version the back end reported.
        reported: u32,
    },
    /// Weight bytes do not match their declared shape and encoding.
    InvalidWeight(String),
    /// The back end has no weight or cache with this handle.
    UnknownHandle,
    /// The call would grow the cache past its capacity.
    CacheFull {
        /// Positions the cache can hold.
        capacity: usize,
        /// Positions the call needed.
        needed: usize,
    },
    /// The back end cannot allocate what was asked for.
    OutOfMemory,
    /// The device reported a failure.
    Device {
        /// Whether running the call elsewhere may succeed.
        recoverable: bool,
        /// Description from the back end.
        detail: String,
    },
}

impl ContractError {
    /// Whether the same call may succeed on another back end. A caller's
    /// mistake fails everywhere, so only device conditions qualify.
    pub fn is_recoverable(&self) -> bool {
        matches!(
            self,
            ContractError::OutOfMemory
                | ContractError::Device {
                    recoverable: true,
                    ..
                }
        )
    }
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContractError::Signature {
                kernel,
                operand,
                detail,
            } => write!(f, "{kernel}: {operand}: {detail}"),
            ContractError::Unsupported { kernel, encoding } => match encoding {
                Some(encoding) => write!(f, "{kernel} with {encoding} weights is not supported"),
                None => write!(f, "{kernel} is not supported"),
            },
            ContractError::VersionMismatch { expected, reported } => write!(
                f,
                "back end implements contract version {reported}, version {expected} is needed"
            ),
            ContractError::InvalidWeight(detail) => write!(f, "invalid weight: {detail}"),
            ContractError::UnknownHandle => write!(f, "unknown weight or cache handle"),
            ContractError::CacheFull { capacity, needed } => write!(
                f,
                "attention cache holds {capacity} positions, {needed} are needed"
            ),
            ContractError::OutOfMemory => write!(f, "back end is out of memory"),
            ContractError::Device { detail, .. } => write!(f, "device failure: {detail}"),
        }
    }
}

impl core::error::Error for ContractError {}

/// Reports signature violations of one call.
struct Checker<'a, 'd> {
    kernel: Kernel,
    operands: &'a [Operand<'d>],
}

impl Checker<'_, '_> {
    fn fail<T>(&self, operand: &'static str, detail: String) -> Result<T, ContractError> {
        Err(ContractError::Signature {
            kernel: self.kernel,
            operand,
            detail,
        })
    }

    /// Product of non-zero dimensions.
    fn size(&self, name: &'static str, dims: &[usize]) -> Result<usize, ContractError> {
        match dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d)) {
            Some(n) if n > 0 => Ok(n),
            _ => self.fail(name, format!("shape {dims:?} is empty or too large")),
        }
    }

    fn count(&self, expected: usize) -> Result<(), ContractError> {
        if self.operands.len() == expected {
            return Ok(());
        }
        let got = self.operands.len();
        self.fail("operands", format!("expected {expected}, got {got}"))
    }

    fn f32(&self, i: usize, name: &'static str, dims: &[usize]) -> Result<(), ContractError> {
        let want = self.size(name, dims)?;
        match self.operands[i] {
            Operand::F32(data) if data.len() == want => Ok(()),
            Operand::F32(data) => self.fail(
                name,
                format!("shape {dims:?} needs {want} values, got {}", data.len()),
            ),
            _ => self.fail(name, String::from("expected f32 activations")),
        }
    }

    fn weight(&self, i: usize, name: &'static str) -> Result<(), ContractError> {
        match self.operands[i] {
            Operand::Weight(_) => Ok(()),
            _ => self.fail(name, String::from("expected a weight handle")),
        }
    }
}

/// Check operands and output against the signature of `call`.
///
/// Weight and cache handles are opaque here; the back end that issued
/// them checks what they refer to (see [`check_weight_operand`]).
pub fn validate(
    call: &KernelCall,
    operands: &[Operand<'_>],
    output: &Output<'_>,
) -> Result<(), ContractError> {
    let c = Checker {
        kernel: call.kernel(),
        operands,
    };
    let output_len = match *call {
        KernelCall::Embed {
            tokens,
            vocab,
            width,
            ..
        } => {
            c.count(2)?;
            c.size("table", &[vocab, width])?;
            let Operand::Tokens(ids) = operands[0] else {
                return c.fail("tokens", String::from("expected token ids"));
            };
            if ids.len() != tokens {
                return c.fail(
                    "tokens",
                    format!("expected {tokens} ids, got {}", ids.len()),
                );
            }
            if let Some(id) = ids.iter().find(|&&id| id as usize >= vocab) {
                return c.fail("tokens", format!("id {id} is outside the {vocab} rows"));
            }
            c.weight(1, "table")?;
            c.size("output", &[tokens, width])?
        }
        KernelCall::Linear {
            rows,
            input,
            output,
            ..
        } => {
            c.count(2)?;
            c.size("weight", &[output, input])?;
            c.f32(0, "x", &[rows, input])?;
            c.weight(1, "weight")?;
            c.size("output", &[rows, output])?
        }
        KernelCall::RmsNorm { rows, width, .. } => {
            c.count(2)?;
            c.f32(0, "x", &[rows, width])?;
            c.weight(1, "weight")?;
            c.size("output", &[rows, width])?
        }
        KernelCall::Rope {
            rows,
            heads,
            head_dim,
            theta,
            position,
        } => {
            c.count(1)?;
            if head_dim % 2 != 0 {
                return c.fail("head_dim", format!("{head_dim} is odd"));
            }
            if !(theta.is_finite() && theta >= 1.0) {
                return c.fail(
                    "theta",
                    format!("{theta} is not a finite value of 1 or more"),
                );
            }
            if position
                .checked_add(rows)
                .is_none_or(|end| end > MAX_POSITIONS)
            {
                return c.fail(
                    "position",
                    format!("{rows} rows from {position} pass the limit of {MAX_POSITIONS}"),
                );
            }
            c.f32(0, "x", &[rows, heads, head_dim])?;
            c.size("output", &[rows, heads, head_dim])?
        }
        KernelCall::Attention {
            rows,
            heads,
            kv_heads,
            head_dim,
            ..
        } => {
            c.count(4)?;
            if kv_heads == 0 || heads % kv_heads != 0 {
                return c.fail(
                    "kv_heads",
                    format!("{heads} heads cannot share {kv_heads} key/value heads"),
                );
            }
            c.f32(0, "query", &[rows, heads, head_dim])?;
            c.f32(1, "key", &[rows, kv_heads, head_dim])?;
            c.f32(2, "value", &[rows, kv_heads, head_dim])?;
            if !matches!(operands[3], Operand::Cache(_)) {
                return c.fail("cache", String::from("expected a cache handle"));
            }
            c.size("output", &[rows, heads, head_dim])?
        }
        KernelCall::GatedSilu { len } => {
            c.count(2)?;
            c.f32(0, "gate", &[len])?;
            c.f32(1, "up", &[len])?;
            len
        }
        KernelCall::AddScaled { len, .. } => {
            c.count(2)?;
            c.f32(0, "x", &[len])?;
            c.f32(1, "y", &[len])?;
            len
        }
        KernelCall::Select { len, k } => {
            c.count(1)?;
            c.f32(0, "logits", &[len])?;
            // Indices are 32-bit.
            if u32::try_from(len).is_err() {
                return c.fail("logits", format!("{len} values cannot be indexed"));
            }
            if k == 0 || k > len {
                return c.fail("k", format!("{k} is not between 1 and {len}"));
            }
            k
        }
    };
    let (got, right_type) = match output {
        Output::F32(out) => (out.len(), c.kernel != Kernel::Select),
        Output::Indices(out) => (out.len(), c.kernel == Kernel::Select),
    };
    if !right_type {
        return c.fail("output", String::from("wrong element type"));
    }
    if got != output_len {
        return c.fail("output", format!("expected {output_len} values, got {got}"));
    }
    Ok(())
}

/// Check that the weight behind a handle is the one `call` describes.
pub fn check_weight_operand(call: &KernelCall, weight: &Weight) -> Result<(), ContractError> {
    let Some((operand, rows, cols)) = call.weight_shape() else {
        return Ok(());
    };
    let encoding = call.encoding();
    if (weight.rows, weight.cols) == (rows, cols) && encoding == Some(weight.encoding) {
        return Ok(());
    }
    Err(ContractError::Signature {
        kernel: call.kernel(),
        operand,
        detail: format!(
            "call describes {rows} x {cols} {}, handle is {} x {} {}",
            encoding.map_or("", WeightEncoding::name),
            weight.rows,
            weight.cols,
            weight.encoding
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    const W: Operand<'static> = Operand::Weight(WeightHandle(0));
    const C: Operand<'static> = Operand::Cache(CacheHandle(0));

    /// The operand (or parameter) a rejected call names.
    fn blamed(call: KernelCall, operands: &[Operand<'_>], out: usize) -> (Kernel, &'static str) {
        let mut buffer = vec![0.0; out];
        match validate(&call, operands, &Output::F32(&mut buffer)) {
            Err(ContractError::Signature {
                kernel, operand, ..
            }) => (kernel, operand),
            other => panic!("{other:?}"),
        }
    }

    fn accepted(call: KernelCall, operands: &[Operand<'_>], out: usize) {
        let mut buffer = vec![0.0; out];
        validate(&call, operands, &Output::F32(&mut buffer)).unwrap();
    }

    #[test]
    fn mismatches_name_the_kernel_and_the_operand() {
        let x = [0.0f32; 24];
        let f = |n: usize| Operand::F32(&x[..n]);

        let embed = KernelCall::Embed {
            tokens: 2,
            vocab: 4,
            width: 3,
            encoding: WeightEncoding::F32,
            scale: 1.0,
        };
        accepted(embed, &[Operand::Tokens(&[0, 3]), W], 6);
        for (operands, out, want) in [
            (vec![Operand::Tokens(&[0]), W], 6, "tokens"),
            (vec![Operand::Tokens(&[0, 4]), W], 6, "tokens"),
            (vec![f(2), W], 6, "tokens"),
            (vec![Operand::Tokens(&[0, 1]), f(12)], 6, "table"),
            (vec![Operand::Tokens(&[0, 1]), W], 5, "output"),
            (vec![Operand::Tokens(&[0, 1])], 6, "operands"),
        ] {
            assert_eq!(blamed(embed, &operands, out), (Kernel::Embed, want));
        }

        let linear = KernelCall::Linear {
            rows: 2,
            input: 3,
            output: 4,
            encoding: WeightEncoding::Bf16,
            scale: 1.0,
        };
        accepted(linear, &[f(6), W], 8);
        assert_eq!(blamed(linear, &[f(5), W], 8), (Kernel::Linear, "x"));
        assert_eq!(blamed(linear, &[f(6), f(6)], 8), (Kernel::Linear, "weight"));
        assert_eq!(blamed(linear, &[f(6), W], 9), (Kernel::Linear, "output"));

        let norm = KernelCall::RmsNorm {
            rows: 2,
            width: 3,
            encoding: WeightEncoding::F32,
            epsilon: 1e-5,
        };
        accepted(norm, &[f(6), W], 6);
        assert_eq!(blamed(norm, &[f(3), W], 6), (Kernel::RmsNorm, "x"));

        let rope = |head_dim, theta, position| KernelCall::Rope {
            rows: 1,
            heads: 2,
            head_dim,
            theta,
            position,
        };
        accepted(rope(4, 1e4, MAX_POSITIONS - 1), &[f(8)], 8);
        for (call, want) in [
            (rope(3, 1e4, 0), "head_dim"),
            (rope(4, f32::NAN, 0), "theta"),
            (rope(4, 0.0, 0), "theta"),
            (rope(4, 1e4, MAX_POSITIONS), "position"),
            (rope(4, 1e4, usize::MAX), "position"),
            (rope(2, 1e4, 0), "x"),
        ] {
            assert_eq!(blamed(call, &[f(8)], 8), (Kernel::Rope, want));
        }

        let attention = |kv_heads| KernelCall::Attention {
            rows: 1,
            heads: 4,
            kv_heads,
            head_dim: 2,
            scale: 1.0,
            layer: 0,
        };
        accepted(attention(2), &[f(8), f(4), f(4), C], 8);
        for (call, operands, want) in [
            (attention(3), [f(8), f(4), f(4), C], "kv_heads"),
            (attention(0), [f(8), f(4), f(4), C], "kv_heads"),
            (attention(2), [f(4), f(4), f(4), C], "query"),
            (attention(2), [f(8), f(8), f(4), C], "key"),
            (attention(2), [f(8), f(4), f(8), C], "value"),
            (attention(2), [f(8), f(4), f(4), W], "cache"),
        ] {
            assert_eq!(blamed(call, &operands, 8), (Kernel::Attention, want));
        }

        let silu = KernelCall::GatedSilu { len: 4 };
        accepted(silu, &[f(4), f(4)], 4);
        assert_eq!(blamed(silu, &[f(4), f(3)], 4), (Kernel::GatedSilu, "up"));
        let add = KernelCall::AddScaled { len: 4, alpha: 1.0 };
        accepted(add, &[f(4), f(4)], 4);
        assert_eq!(blamed(add, &[f(3), f(4)], 4), (Kernel::AddScaled, "x"));
        assert_eq!(
            blamed(
                KernelCall::AddScaled { len: 0, alpha: 1.0 },
                &[f(0), f(0)],
                0
            ),
            (Kernel::AddScaled, "x")
        );
    }

    #[test]
    fn select_needs_an_index_output_and_a_sane_k() {
        let logits = [Operand::F32(&[1.0, 2.0, 3.0])];
        let select = |k| KernelCall::Select { len: 3, k };
        let check = |k, n| {
            let mut out = vec![0u32; n];
            validate(&select(k), &logits, &Output::Indices(&mut out))
        };
        assert!(check(1, 1).is_ok() && check(3, 3).is_ok());
        assert!(check(0, 0).is_err() && check(4, 4).is_err() && check(2, 1).is_err());
        assert_eq!(blamed(select(1), &logits, 1), (Kernel::Select, "output"));
    }

    #[test]
    fn overflowing_shapes_are_refused() {
        let call = KernelCall::Linear {
            rows: usize::MAX,
            input: 2,
            output: 1,
            encoding: WeightEncoding::F32,
            scale: 1.0,
        };
        assert_eq!(
            blamed(call, &[Operand::F32(&[0.0]), W], 1),
            (Kernel::Linear, "x")
        );
    }

    #[test]
    fn weights_must_match_their_shape_and_the_call() {
        let weight = |rows, cols, encoding, data: usize, scales: usize| Weight {
            rows,
            cols,
            encoding,
            data: WeightBytes::owned(vec![0u8; data]),
            scales: WeightBytes::owned(vec![0u8; scales]),
        };
        assert!(weight(2, 3, WeightEncoding::F32, 24, 0).check().is_ok());
        assert!(weight(2, 3, WeightEncoding::Bf16, 12, 0).check().is_ok());
        assert!(weight(2, 3, WeightEncoding::Q8, 6, 8).check().is_ok());
        assert!(weight(2, 33, WeightEncoding::Q4, 34, 8).check().is_ok());
        assert!(weight(2, 3, WeightEncoding::F32, 23, 0).check().is_err());
        assert!(weight(2, 3, WeightEncoding::Q8, 6, 4).check().is_err());
        assert!(weight(0, 3, WeightEncoding::F32, 0, 0).check().is_err());
        assert!(weight(usize::MAX, 3, WeightEncoding::F32, 0, 0)
            .check()
            .is_err());

        let call = KernelCall::Linear {
            rows: 1,
            input: 3,
            output: 2,
            encoding: WeightEncoding::F32,
            scale: 1.0,
        };
        let ok = weight(2, 3, WeightEncoding::F32, 24, 0);
        assert!(check_weight_operand(&call, &ok).is_ok());
        for bad in [
            weight(3, 2, WeightEncoding::F32, 24, 0),
            weight(2, 3, WeightEncoding::Bf16, 12, 0),
        ] {
            let message = check_weight_operand(&call, &bad).unwrap_err().to_string();
            assert!(message.starts_with("linear: weight: "), "{message}");
        }
    }

    #[test]
    fn shared_bytes_outside_their_owner_are_empty() {
        let part = |start, len| WeightBytes::Shared {
            owner: Arc::new(vec![1u8, 2, 3]),
            start,
            len,
        };
        assert_eq!(part(1, 2).as_slice(), [2, 3]);
        assert!(part(2, 2).as_slice().is_empty());
        assert!(part(usize::MAX, 2).as_slice().is_empty());
    }

    #[test]
    fn only_device_conditions_are_recoverable() {
        let device = |recoverable| ContractError::Device {
            recoverable,
            detail: String::from("bus"),
        };
        assert!(device(true).is_recoverable() && !device(false).is_recoverable());
        assert!(ContractError::OutOfMemory.is_recoverable());
        assert!(!ContractError::UnknownHandle.is_recoverable());
        assert_eq!(
            ContractError::VersionMismatch {
                expected: 1,
                reported: 2
            }
            .to_string(),
            "back end implements contract version 2, version 1 is needed"
        );
    }
}
