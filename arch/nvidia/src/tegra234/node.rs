// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The GPU's node in the device tree.

use core::fmt;

use smallaios_kernel::fdt::Fdt;

use super::regs::{WINDOW_BASE, WINDOW_SIZE};

const COMPATIBLE: &str = "nvidia,ga10b";

/// Why the node is not the one this driver was written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeError {
    NoDeviceTree,
    /// No GPU at all, or one of another kind.
    Missing,
    Disabled,
    NoAddress,
    /// Address and size in the device tree.
    Elsewhere(u64, u64),
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDeviceTree => f.write_str("there is no device tree"),
            Self::Missing => write!(f, "no {COMPATIBLE} in the device tree"),
            Self::Disabled => f.write_str("the device tree has it disabled"),
            Self::NoAddress => f.write_str("its node has no usable address"),
            Self::Elsewhere(base, size) => write!(
                f,
                "the device tree has it at {base:#x}, {size:#x} bytes; this driver knows \
                 {WINDOW_BASE:#x}, {WINDOW_SIZE:#x} bytes"
            ),
        }
    }
}

/// Whether the device tree describes the GPU this driver knows.
pub fn check(tree: Option<Fdt<'_>>) -> Result<(), NodeError> {
    let node = tree
        .ok_or(NodeError::NoDeviceTree)?
        .by_compatible(COMPATIBLE)
        .ok_or(NodeError::Missing)?;
    if !node.is_enabled() {
        return Err(NodeError::Disabled);
    }
    match node.address(0) {
        None => Err(NodeError::NoAddress),
        Some((WINDOW_BASE, WINDOW_SIZE)) => Ok(()),
        Some((base, size)) => Err(NodeError::Elsewhere(base, size)),
    }
}
