// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The one boundary between the runtime and whatever does the
//! arithmetic: a CPU, a GPU, an add-in card or a memory-mapped FPGA.
//!
//! A back end reports what it can do ([`Capabilities`]), takes weights
//! and attention caches into its own keeping and hands back handles, and
//! runs [`KernelCall`]s. Activations stay in host memory between calls.
//!
//! [`crate::ComputeProvider`] is not a second boundary: it is the device
//! memory and launch interface a GPU back end may use underneath.

use alloc::string::String;

use crate::contract::{
    ContractError, Kernel, KernelCall, Operand, Output, Weight, WeightEncoding, CONTRACT_VERSION,
};
use crate::BackendType;

/// Names a weight inside the back end that prepared it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WeightHandle(pub u32);

/// Names an attention cache inside the back end that created it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheHandle(pub u32);

/// Shape of an attention cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheSpec {
    /// Number of layers, each cached separately.
    pub layers: usize,
    /// Key/value heads per layer.
    pub kv_heads: usize,
    /// Width of one head.
    pub head_dim: usize,
    /// Most positions a layer may hold.
    pub capacity: usize,
}

/// What a back end supports. Available without running a kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// Contract version implemented.
    pub contract_version: u32,
    /// Human-readable device name.
    pub device: String,
    /// Kind of device.
    pub device_class: BackendType,
    /// Which kernel implementation was built, such as `scalar`.
    pub implementation: &'static str,
    /// Device memory for weights and caches; `None` when the back end
    /// uses host memory.
    pub memory_bytes: Option<u64>,
    /// Supported kernels, each with the weight encodings it accepts.
    /// The list is empty for a kernel that reads no weight.
    pub kernels: &'static [(Kernel, &'static [WeightEncoding])],
}

impl Capabilities {
    /// Whether `kernel` runs with weights stored as `encoding` (`None`
    /// for a kernel that reads no weight).
    pub fn supports(&self, kernel: Kernel, encoding: Option<WeightEncoding>) -> bool {
        self.kernels.iter().any(|&(k, encodings)| {
            k == kernel
                && match encoding {
                    Some(e) => encodings.contains(&e),
                    None => !kernel.takes_weight(),
                }
        })
    }

    /// Fail unless the back end implements `expected`, naming both
    /// versions.
    pub fn require_version(&self, expected: u32) -> Result<(), ContractError> {
        if self.contract_version == expected {
            return Ok(());
        }
        Err(ContractError::VersionMismatch {
            expected,
            reported: self.contract_version,
        })
    }
}

/// Something that can run contract kernels.
///
/// The trait is object safe: a runtime holds an ordered list of back
/// ends and binds each call to the first that supports it.
pub trait ExecutionBackend: Send {
    /// Short name for logs and errors.
    fn name(&self) -> &str;

    /// Whether the device is present and usable. Must not panic or
    /// block when it is absent.
    fn probe(&self) -> bool;

    /// What the back end supports. Must not run a kernel.
    fn capabilities(&self) -> Capabilities;

    /// Whether this call can be bound to this back end.
    fn can_run(&self, call: &KernelCall) -> bool {
        let caps = self.capabilities();
        caps.contract_version == CONTRACT_VERSION && caps.supports(call.kernel(), call.encoding())
    }

    /// Take a weight into the back end's keeping. Called once per
    /// weight, when a session is created.
    fn prepare_weight(&mut self, weight: Weight) -> Result<WeightHandle, ContractError>;

    /// Create an empty attention cache.
    fn create_cache(&mut self, spec: CacheSpec) -> Result<CacheHandle, ContractError>;

    /// Forget every position from `len` on, in all layers. Zero resets
    /// the cache; a shorter layer is left alone. A runtime uses this to
    /// undo the layers a failed step had already extended.
    fn truncate_cache(&mut self, cache: CacheHandle, len: usize) -> Result<(), ContractError>;

    /// Run one kernel. On failure neither the output nor a cache may
    /// have been modified.
    fn dispatch(
        &mut self,
        call: &KernelCall,
        operands: &[Operand<'_>],
        output: Output<'_>,
    ) -> Result<(), ContractError>;

    /// Expected duration of a call, if the back end can estimate it.
    fn estimated_ns(&self, _call: &KernelCall) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;

    struct Absent(u32);

    impl ExecutionBackend for Absent {
        fn name(&self) -> &str {
            "absent"
        }
        fn probe(&self) -> bool {
            false
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                contract_version: self.0,
                device: String::from("none"),
                device_class: BackendType::Fpga,
                implementation: "rtl",
                memory_bytes: Some(0),
                kernels: &[
                    (Kernel::Linear, &[WeightEncoding::Q8]),
                    (Kernel::AddScaled, &[]),
                ],
            }
        }
        fn prepare_weight(&mut self, _: Weight) -> Result<WeightHandle, ContractError> {
            Err(ContractError::OutOfMemory)
        }
        fn create_cache(&mut self, _: CacheSpec) -> Result<CacheHandle, ContractError> {
            Err(ContractError::OutOfMemory)
        }
        fn truncate_cache(&mut self, _: CacheHandle, _: usize) -> Result<(), ContractError> {
            Err(ContractError::UnknownHandle)
        }
        fn dispatch(
            &mut self,
            call: &KernelCall,
            _: &[Operand<'_>],
            _: Output<'_>,
        ) -> Result<(), ContractError> {
            Err(ContractError::Unsupported {
                kernel: call.kernel(),
                encoding: call.encoding(),
            })
        }
    }

    #[test]
    fn a_boxed_back_end_answers_before_running_anything() {
        let backend: Box<dyn ExecutionBackend> = Box::new(Absent(CONTRACT_VERSION));
        assert!(!backend.probe());
        let class = backend.capabilities().device_class;
        assert!(![
            BackendType::Cpu,
            BackendType::Cuda,
            BackendType::Rocm,
            BackendType::LevelZero,
            BackendType::Metal
        ]
        .contains(&class));
        let linear = |encoding| KernelCall::Linear {
            rows: 1,
            input: 1,
            output: 1,
            encoding,
            scale: 1.0,
        };
        assert!(backend.can_run(&linear(WeightEncoding::Q8)));
        assert!(!backend.can_run(&linear(WeightEncoding::F32)));
        assert!(backend.can_run(&KernelCall::AddScaled { len: 1, alpha: 1.0 }));
        assert!(!backend.can_run(&KernelCall::GatedSilu { len: 1 }));
        assert_eq!(backend.estimated_ns(&linear(WeightEncoding::Q8)), None);
    }

    #[test]
    fn another_contract_version_is_refused_naming_both() {
        let backend = Absent(CONTRACT_VERSION + 1);
        assert!(!backend.can_run(&KernelCall::AddScaled { len: 1, alpha: 1.0 }));
        assert_eq!(
            backend.capabilities().require_version(CONTRACT_VERSION),
            Err(ContractError::VersionMismatch {
                expected: CONTRACT_VERSION,
                reported: CONTRACT_VERSION + 1
            })
        );
    }
}
