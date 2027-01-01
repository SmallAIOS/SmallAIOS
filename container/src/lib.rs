// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS Container Interface
//!
//! Top-level entry point that wires all subsystems together:
//! - Configuration loading (TOML + environment variables)
//! - Boot sequence orchestration
//! - Health check and readiness endpoints
//! - Prometheus metrics exporter
//! - Minimal HTTP handler for Kubernetes probes
//! - Graceful shutdown (SIGTERM handling)

#![no_std]
#![allow(dead_code)]

extern crate alloc;

pub mod boot;
pub mod config;
pub mod deploy;
pub mod health;
pub mod image;
pub mod integration;
pub mod metrics;
pub mod shutdown;

use alloc::string::String;
use core::fmt;

/// Errors returned by the container subsystem.
#[derive(Clone, Debug, PartialEq)]
pub enum ContainerError {
    /// Configuration is invalid.
    InvalidConfig(String),
    /// Boot sequence failed.
    BootFailed(String),
    /// Boot sequence already completed.
    AlreadyReady,
    /// Named resource not found.
    NotFound(String),
    /// Registration table is full.
    TableFull,
    /// Shutdown already initiated.
    AlreadyInitiated,
    /// Shutdown sequence failed.
    ShutdownFailed(String),
    /// OCI image manifest is invalid.
    InvalidManifest(String),
    /// A model is larger than the memory budget allows. Sizes in bytes.
    ModelTooLarge {
        /// Size of the model's weights on disk.
        model_size: u64,
        /// Most a model may occupy.
        budget: u64,
        /// Memory the budget was derived from (`0` when unknown).
        available_ram: u64,
        /// Weights of the models already accepted against the same
        /// budget (`0` when this model is too large on its own terms).
        loaded_bytes: u64,
    },
}

impl fmt::Display for ContainerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContainerError::InvalidConfig(msg) => write!(f, "invalid config: {}", msg),
            ContainerError::BootFailed(msg) => write!(f, "boot failed: {}", msg),
            ContainerError::AlreadyReady => write!(f, "boot sequence already completed"),
            ContainerError::NotFound(name) => write!(f, "not found: {}", name),
            ContainerError::TableFull => write!(f, "registration table full"),
            ContainerError::AlreadyInitiated => write!(f, "shutdown already initiated"),
            ContainerError::ShutdownFailed(msg) => write!(f, "shutdown failed: {}", msg),
            ContainerError::InvalidManifest(msg) => write!(f, "invalid manifest: {}", msg),
            ContainerError::ModelTooLarge {
                model_size,
                budget,
                available_ram,
                loaded_bytes,
            } => {
                write!(f, "model too large: {} MiB ", model_size.div_ceil(1 << 20))?;
                if *loaded_bytes == 0 {
                    write!(f, "exceeds the {} MiB memory budget", budget >> 20)?;
                } else {
                    // The model may fit on its own: say what took the room.
                    write!(
                        f,
                        "does not fit in the {} MiB memory budget with {} MiB of models \
                         already accepted",
                        budget >> 20,
                        loaded_bytes.div_ceil(1 << 20)
                    )?;
                }
                // `0` is "unknown", not "no memory".
                if *available_ram == 0 {
                    write!(f, " (available memory unknown)")?;
                } else {
                    write!(f, " ({} MiB available)", available_ram >> 20)?;
                }
                write!(f, "; raise SMALLAIOS_MAX_MODEL_MB to override")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::ToString;

    #[test]
    fn container_error_display_all() {
        assert_eq!(
            format!("{}", ContainerError::InvalidConfig("bad".into())),
            "invalid config: bad"
        );
        assert_eq!(
            format!("{}", ContainerError::BootFailed("oops".into())),
            "boot failed: oops"
        );
        assert_eq!(
            format!("{}", ContainerError::AlreadyReady),
            "boot sequence already completed"
        );
        assert_eq!(
            format!("{}", ContainerError::NotFound("x".into())),
            "not found: x"
        );
        assert_eq!(
            format!("{}", ContainerError::TableFull),
            "registration table full"
        );
        assert_eq!(
            format!("{}", ContainerError::AlreadyInitiated),
            "shutdown already initiated"
        );
        assert_eq!(
            format!("{}", ContainerError::ShutdownFailed("err".into())),
            "shutdown failed: err"
        );
        assert_eq!(
            format!("{}", ContainerError::InvalidManifest("bad".into())),
            "invalid manifest: bad"
        );
    }

    #[test]
    fn model_too_large_display() {
        const MIB: u64 = 1 << 20;
        let too_large = |available_ram, loaded_bytes| {
            ContainerError::ModelTooLarge {
                model_size: 96 * MIB,
                budget: 64 * MIB,
                available_ram,
                loaded_bytes,
            }
            .to_string()
        };
        assert_eq!(
            too_large(80 * MIB, 0),
            "model too large: 96 MiB exceeds the 64 MiB memory budget (80 MiB available); \
             raise SMALLAIOS_MAX_MODEL_MB to override"
        );
        // Unknown available memory is not reported as "0 MiB available".
        assert_eq!(
            too_large(0, 0),
            "model too large: 96 MiB exceeds the 64 MiB memory budget \
             (available memory unknown); raise SMALLAIOS_MAX_MODEL_MB to override"
        );
        // Refused because of what was accepted before it.
        assert_eq!(
            too_large(80 * MIB, 40 * MIB),
            "model too large: 96 MiB does not fit in the 64 MiB memory budget with 40 MiB \
             of models already accepted (80 MiB available); raise SMALLAIOS_MAX_MODEL_MB \
             to override"
        );
    }

    #[test]
    fn container_error_equality() {
        assert_eq!(ContainerError::AlreadyReady, ContainerError::AlreadyReady);
        assert_eq!(ContainerError::TableFull, ContainerError::TableFull);
        assert_ne!(ContainerError::AlreadyReady, ContainerError::TableFull);
    }

    #[test]
    fn container_error_debug() {
        let err = ContainerError::InvalidConfig("test".to_string());
        let dbg = format!("{:?}", err);
        assert!(dbg.contains("InvalidConfig"));
    }
}
