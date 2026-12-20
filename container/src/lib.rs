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
            } => write!(
                f,
                "model too large: {} MiB exceeds the {} MiB memory budget ({} MiB available); \
                 raise SMALLAIOS_MAX_MODEL_MB to override",
                model_size.div_ceil(1 << 20),
                budget >> 20,
                available_ram >> 20
            ),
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
