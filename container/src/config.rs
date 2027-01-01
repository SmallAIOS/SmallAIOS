// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Configuration loading and management.

#![allow(dead_code)]

use alloc::string::String;

use crate::ContainerError;

// ---------------------------------------------------------------------------
// LogLevel
// ---------------------------------------------------------------------------

/// Logging severity level.
#[derive(Clone, Debug, PartialEq)]
pub enum LogLevel {
    /// Only fatal / unrecoverable errors.
    Error,
    /// Warnings that may need attention.
    Warn,
    /// Informational messages (default).
    Info,
    /// Verbose developer diagnostics.
    Debug,
    /// Maximum verbosity — every internal event.
    Trace,
}

impl LogLevel {
    /// Parse a log level from a string (case-insensitive).
    ///
    /// Returns `None` if the string does not match any known level.
    pub fn parse(s: &str) -> Option<LogLevel> {
        // Manual ASCII-lowercase comparison to avoid pulling in Unicode tables.
        let mut buf = [0u8; 8];
        let len = s.len().min(buf.len());
        for (i, &b) in s.as_bytes()[..len].iter().enumerate() {
            buf[i] = if b.is_ascii_uppercase() { b | 0x20 } else { b };
        }
        let lower = core::str::from_utf8(&buf[..len]).ok()?;
        match lower {
            "error" => Some(LogLevel::Error),
            "warn" => Some(LogLevel::Warn),
            "info" => Some(LogLevel::Info),
            "debug" => Some(LogLevel::Debug),
            "trace" => Some(LogLevel::Trace),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// NetworkConfig
// ---------------------------------------------------------------------------

/// Network listener configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct NetworkConfig {
    /// Address to bind the listener to.
    pub listen_addr: String,
    /// TCP port number.
    pub listen_port: u16,
    /// Whether TLS is requested. [`ContainerConfig::validate`] refuses
    /// `true`, because the listener has no TLS implementation.
    pub enable_tls: bool,
}

// ---------------------------------------------------------------------------
// InferenceConfig
// ---------------------------------------------------------------------------

/// ONNX inference engine configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct InferenceConfig {
    /// Maximum number of loaded ONNX models.
    pub max_models: u32,
    /// Maximum batch size per inference request.
    pub max_batch_size: u32,
    /// Per-request timeout in milliseconds.
    pub timeout_ms: u64,
    /// Whether GPU acceleration is enabled.
    pub enable_gpu: bool,
}

// ---------------------------------------------------------------------------
// MetricsConfig
// ---------------------------------------------------------------------------

/// Prometheus-compatible metrics exporter configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsConfig {
    /// Whether metrics collection is enabled.
    pub enabled: bool,
    /// TCP port for the metrics endpoint.
    pub port: u16,
    /// HTTP path for scraping (e.g. "/metrics").
    pub path: String,
}

// ---------------------------------------------------------------------------
// MemoryBudget
// ---------------------------------------------------------------------------

/// How much memory models may use.
///
/// Checked before a model is loaded, so a model that cannot fit is
/// refused with a clear error instead of the process being killed for
/// running out of memory part-way through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryBudget {
    /// Largest model accepted, in bytes. `0` derives the limit from the
    /// available memory and `headroom_fraction`.
    pub max_model_bytes: usize,
    /// Largest key/value cache expected, in bytes. Advisory: exceeding
    /// it is a warning. `0` means no separate limit.
    pub max_kv_cache_bytes: usize,
    /// Share of available memory kept free for the key/value cache, the
    /// runtime and the operating system.
    pub headroom_fraction: f32,
}

impl Default for MemoryBudget {
    /// No explicit limits; models may use 80% of available memory.
    fn default() -> Self {
        MemoryBudget {
            max_model_bytes: 0,
            max_kv_cache_bytes: 0,
            headroom_fraction: 0.2,
        }
    }
}

/// A key/value cache that may not fit, reported as a warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KvCacheWarning {
    /// Size of the model's weights, in bytes.
    pub model_size: u64,
    /// Estimated size of a full key/value cache, in bytes.
    pub kv_cache_bytes: u64,
    /// The limit the estimate exceeds, in bytes.
    pub limit: u64,
}

impl MemoryBudget {
    /// Memory ceiling of a bare-metal build: what the kernel's physical
    /// memory manager can track (1 GiB, or 64 GiB with the kernel's
    /// `large-memory` feature).
    pub const BARE_METAL_RAM_BYTES: u64 = smallaios_kernel::mem::buddy::MAX_TRACKED_BYTES;

    /// A budget with an explicit model limit in mebibytes, as given in
    /// `SMALLAIOS_MAX_MODEL_MB`. `0` keeps the default (a share of
    /// available memory).
    pub fn with_max_model_mb(mut self, mb: u64) -> Self {
        self.max_model_bytes = usize::try_from(mb.saturating_mul(1 << 20)).unwrap_or(usize::MAX);
        self
    }

    /// Most a model may occupy, given `available_ram` bytes of memory.
    ///
    /// An explicit `max_model_bytes` wins. Otherwise the budget is
    /// `available_ram × (1 − headroom_fraction)`. When the available
    /// memory is unknown (`0`) and no explicit limit is set there is
    /// nothing to check against and the result is `u64::MAX`.
    pub fn model_budget(&self, available_ram: u64) -> u64 {
        if self.max_model_bytes != 0 {
            return self.max_model_bytes as u64;
        }
        if available_ram == 0 {
            return u64::MAX;
        }
        // Work in parts per million so that 0.2 reserves exactly a fifth
        // (an `f32` 0.2 is slightly more than 0.2).
        let reserved_ppm = (self.headroom_fraction.clamp(0.0, 1.0) * 1_000_000.0 + 0.5) as u128;
        let reserved = u128::from(available_ram) * reserved_ppm / 1_000_000;
        available_ram - reserved as u64
    }

    /// Refuses a model of `model_size` bytes that exceeds the budget.
    pub fn check_model(&self, model_size: u64, available_ram: u64) -> Result<(), ContainerError> {
        self.check_model_with_loaded(model_size, 0, available_ram)
    }

    /// Refuses a model of `model_size` bytes that, together with the
    /// `loaded_bytes` of models already accepted, exceeds the budget.
    ///
    /// The budget is one figure for the whole process: every accepted
    /// model stays in memory, so each further model has only what the
    /// earlier ones left.
    pub fn check_model_with_loaded(
        &self,
        model_size: u64,
        loaded_bytes: u64,
        available_ram: u64,
    ) -> Result<(), ContainerError> {
        let budget = self.model_budget(available_ram);
        if loaded_bytes.saturating_add(model_size) > budget {
            return Err(ContainerError::ModelTooLarge {
                model_size,
                budget,
                available_ram,
                loaded_bytes,
            });
        }
        Ok(())
    }

    /// Size in bytes of a full `f32` key/value cache for a decoder:
    /// one key and one value tensor per layer, each
    /// `kv_heads × head_dim` values per position.
    pub fn kv_cache_estimate(
        num_layers: u64,
        num_kv_heads: u64,
        head_dim: u64,
        max_seq_len: u64,
    ) -> u64 {
        num_layers
            .saturating_mul(2)
            .saturating_mul(num_kv_heads)
            .saturating_mul(head_dim)
            .saturating_mul(max_seq_len)
            .saturating_mul(4)
    }

    /// Checks an estimated key/value cache against the budget.
    ///
    /// Returns a warning when the cache alone exceeds
    /// `max_kv_cache_bytes`, or when the model plus the cache exceed
    /// the model budget. Never an error: a cache only grows to its full
    /// size when a conversation fills the context window.
    pub fn check_kv_cache(
        &self,
        model_size: u64,
        kv_cache_bytes: u64,
        available_ram: u64,
    ) -> Option<KvCacheWarning> {
        let warning = |limit| KvCacheWarning {
            model_size,
            kv_cache_bytes,
            limit,
        };
        if self.max_kv_cache_bytes != 0 && kv_cache_bytes > self.max_kv_cache_bytes as u64 {
            return Some(warning(self.max_kv_cache_bytes as u64));
        }
        let budget = self.model_budget(available_ram);
        if model_size.saturating_add(kv_cache_bytes) > budget {
            return Some(warning(budget));
        }
        None
    }
}

// ---------------------------------------------------------------------------
// ContainerConfig
// ---------------------------------------------------------------------------

/// Top-level container configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerConfig {
    /// Human-readable container name.
    pub name: String,
    /// Crate version string.
    pub version: &'static str,
    /// Active log level.
    pub log_level: LogLevel,
    /// Network settings.
    pub network: NetworkConfig,
    /// Inference engine settings.
    pub inference: InferenceConfig,
    /// Metrics exporter settings.
    pub metrics: MetricsConfig,
    /// Maximum heap memory in megabytes.
    pub max_memory_mb: u64,
    /// Limits on model and key/value cache memory.
    pub memory_budget: MemoryBudget,
    /// Number of worker tasks.
    pub num_workers: u32,
    /// Address of an external policy blob (0 = no external blob). Loading one
    /// is not supported, so [`Self::validate`] refuses any other value.
    #[cfg(feature = "formal-gate")]
    pub policy_blob_address: u64,
    /// ML-DSA-65 public key for policy signature verification (32 bytes).
    #[cfg(feature = "formal-gate")]
    pub policy_verification_key: [u8; 32],
    /// Whether the formal gate security layer is enabled.
    #[cfg(feature = "formal-gate")]
    pub formal_gate_enabled: bool,
}

impl Default for ContainerConfig {
    fn default() -> Self {
        ContainerConfig {
            name: String::from("smallaios"),
            version: "0.1.0",
            log_level: LogLevel::Info,
            network: NetworkConfig {
                listen_addr: String::from("0.0.0.0"),
                listen_port: 8080,
                enable_tls: false,
            },
            inference: InferenceConfig {
                max_models: 16,
                max_batch_size: 32,
                timeout_ms: 30_000,
                enable_gpu: false,
            },
            metrics: MetricsConfig {
                enabled: true,
                port: 9090,
                path: String::from("/metrics"),
            },
            max_memory_mb: 512,
            memory_budget: MemoryBudget::default(),
            num_workers: 4,
            #[cfg(feature = "formal-gate")]
            policy_blob_address: 0,
            #[cfg(feature = "formal-gate")]
            policy_verification_key: [0u8; 32],
            #[cfg(feature = "formal-gate")]
            formal_gate_enabled: true,
        }
    }
}

impl ContainerConfig {
    /// Enable GPU acceleration.
    pub fn with_gpu(&mut self) -> &mut Self {
        self.inference.enable_gpu = true;
        self
    }

    /// Request TLS on the network listener. [`ContainerConfig::validate`]
    /// refuses the result until TLS exists.
    pub fn with_tls(&mut self) -> &mut Self {
        self.network.enable_tls = true;
        self
    }

    /// Validate the configuration, returning an error describing the first
    /// invalid field found.
    pub fn validate(&self) -> Result<(), ContainerError> {
        if self.network.listen_port == 0 {
            return Err(ContainerError::InvalidConfig(String::from(
                "listen_port must be > 0",
            )));
        }
        if self.network.enable_tls {
            return Err(ContainerError::InvalidConfig(String::from(
                "enable_tls: TLS is not available in this build",
            )));
        }
        #[cfg(feature = "formal-gate")]
        if self.policy_blob_address != 0 {
            return Err(ContainerError::InvalidConfig(String::from(
                "policy_blob_address: loading a policy file is not supported in this build",
            )));
        }
        if self.inference.max_models == 0 {
            return Err(ContainerError::InvalidConfig(String::from(
                "max_models must be > 0",
            )));
        }
        if self.num_workers == 0 {
            return Err(ContainerError::InvalidConfig(String::from(
                "num_workers must be > 0",
            )));
        }
        if self.max_memory_mb == 0 {
            return Err(ContainerError::InvalidConfig(String::from(
                "max_memory_mb must be > 0",
            )));
        }
        Ok(())
    }
}

/// Override a single configuration field from an environment-variable-style
/// key/value pair.
///
/// Recognised keys:
/// - `SMALLAIOS_PORT` — sets `network.listen_port`
/// - `SMALLAIOS_LOG_LEVEL` — sets `log_level`
/// - `SMALLAIOS_WORKERS` — sets `num_workers`
/// - `SMALLAIOS_GPU` — sets `inference.enable_gpu` ("true" / "false")
/// - `SMALLAIOS_MAX_MEMORY` — sets `max_memory_mb`
/// - `SMALLAIOS_MAX_MODEL_MB` — sets `memory_budget.max_model_bytes`
///   (`0` restores the default of 80% of available memory)
///
/// Unknown keys are silently ignored.
pub fn parse_env_override(config: &mut ContainerConfig, key: &str, value: &str) {
    match key {
        "SMALLAIOS_PORT" => {
            if let Some(port) = parse_u16(value) {
                config.network.listen_port = port;
            }
        }
        "SMALLAIOS_LOG_LEVEL" => {
            if let Some(level) = LogLevel::parse(value) {
                config.log_level = level;
            }
        }
        "SMALLAIOS_WORKERS" => {
            if let Some(w) = parse_u32(value) {
                config.num_workers = w;
            }
        }
        "SMALLAIOS_GPU" => {
            config.inference.enable_gpu = value == "true";
        }
        #[cfg(feature = "formal-gate")]
        "SMALLAIOS_FORMAL_GATE" => {
            config.formal_gate_enabled = value == "true";
        }
        "SMALLAIOS_MAX_MEMORY" => {
            if let Some(m) = parse_u64(value) {
                config.max_memory_mb = m;
            }
        }
        "SMALLAIOS_MAX_MODEL_MB" => {
            if let Some(mb) = parse_u64(value) {
                config.memory_budget = config.memory_budget.with_max_model_mb(mb);
            }
        }
        _ => { /* unknown key — ignore */ }
    }
}

// ---------------------------------------------------------------------------
// Tiny integer parsers (no_std — no `str::parse`)
// ---------------------------------------------------------------------------

fn parse_u16(s: &str) -> Option<u16> {
    let mut n: u16 = 0;
    if s.is_empty() {
        return None;
    }
    for &b in s.as_bytes() {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(d as u16)?;
    }
    Some(n)
}

fn parse_u32(s: &str) -> Option<u32> {
    let mut n: u32 = 0;
    if s.is_empty() {
        return None;
    }
    for &b in s.as_bytes() {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(d as u32)?;
    }
    Some(n)
}

fn parse_u64(s: &str) -> Option<u64> {
    let mut n: u64 = 0;
    if s.is_empty() {
        return None;
    }
    for &b in s.as_bytes() {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(d as u64)?;
    }
    Some(n)
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // -- Default config values ---------------------------------------------

    #[test]
    fn test_default_config_name() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.name, "smallaios");
    }

    #[test]
    fn test_default_config_version() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.version, "0.1.0");
    }

    #[test]
    fn test_default_config_log_level() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.log_level, LogLevel::Info);
    }

    #[test]
    fn test_default_config_workers() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.num_workers, 4);
    }

    #[test]
    fn test_default_config_max_memory() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.max_memory_mb, 512);
    }

    // -- Validate ----------------------------------------------------------

    #[test]
    fn test_validate_valid_config() {
        let cfg = ContainerConfig::default();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_validate_zero_port() {
        let mut cfg = ContainerConfig::default();
        cfg.network.listen_port = 0;
        assert_eq!(
            cfg.validate(),
            Err(ContainerError::InvalidConfig(String::from(
                "listen_port must be > 0"
            )))
        );
    }

    // --- MemoryBudget ---

    const GIB: u64 = 1 << 30;

    #[test]
    fn budget_defaults_to_80_percent_of_available_memory() {
        let budget = MemoryBudget::default();
        assert_eq!(budget.max_model_bytes, 0);
        assert_eq!(budget.max_kv_cache_bytes, 0);
        assert_eq!(budget.model_budget(10 * GIB), 8 * GIB);
    }

    #[test]
    fn budget_allows_a_model_within_it() {
        let budget = MemoryBudget::default();
        assert_eq!(budget.check_model(5 * GIB, 16 * GIB), Ok(()));
        // Exactly at the limit still fits.
        let limit = budget.model_budget(16 * GIB);
        assert_eq!(budget.check_model(limit, 16 * GIB), Ok(()));
    }

    #[test]
    fn budget_rejects_an_oversized_model() {
        let budget = MemoryBudget::default();
        let limit = budget.model_budget(16 * GIB);
        let err = budget.check_model(140 * GIB, 16 * GIB).unwrap_err();
        assert_eq!(
            err,
            ContainerError::ModelTooLarge {
                model_size: 140 * GIB,
                budget: limit,
                available_ram: 16 * GIB,
                loaded_bytes: 0,
            }
        );
        let text = alloc::format!("{}", err);
        assert!(text.contains("143360 MiB"), "{}", text);
        assert!(text.contains("16384 MiB available"), "{}", text);
        assert!(text.contains("SMALLAIOS_MAX_MODEL_MB"), "{}", text);
        assert!(budget.check_model(limit + 1, 16 * GIB).is_err());
    }

    #[test]
    fn budget_counts_models_already_accepted() {
        let budget = MemoryBudget::default();
        let limit = budget.model_budget(10 * GIB); // 8 GiB
        assert_eq!(
            budget.check_model_with_loaded(3 * GIB, 5 * GIB, 10 * GIB),
            Ok(())
        );
        // 7 GiB fits on its own but not after 5 GiB of other models.
        assert_eq!(budget.check_model(7 * GIB, 10 * GIB), Ok(()));
        let err = budget
            .check_model_with_loaded(7 * GIB, 5 * GIB, 10 * GIB)
            .unwrap_err();
        assert_eq!(
            err,
            ContainerError::ModelTooLarge {
                model_size: 7 * GIB,
                budget: limit,
                available_ram: 10 * GIB,
                loaded_bytes: 5 * GIB,
            }
        );
        let text = alloc::format!("{}", err);
        assert!(
            text.contains("5120 MiB of models already accepted"),
            "{}",
            text
        );
        // The running total cannot wrap round to a small number.
        assert!(budget
            .check_model_with_loaded(u64::MAX, u64::MAX, 10 * GIB)
            .is_err());
        // No limit at all: nothing to refuse.
        assert_eq!(budget.check_model_with_loaded(GIB, u64::MAX, 0), Ok(()));
    }

    #[test]
    fn explicit_model_limit_overrides_the_default() {
        let budget = MemoryBudget::default().with_max_model_mb(1024);
        assert_eq!(budget.max_model_bytes as u64, GIB);
        assert_eq!(budget.model_budget(64 * GIB), GIB);
        assert!(budget.check_model(GIB + 1, 64 * GIB).is_err());
        // An explicit limit can also raise the ceiling above the default.
        let generous = MemoryBudget::default().with_max_model_mb(15 * 1024);
        assert_eq!(generous.check_model(14 * GIB, 16 * GIB), Ok(()));
        // Zero means "no explicit limit".
        let reset = budget.with_max_model_mb(0);
        assert_eq!(reset, MemoryBudget::default());
    }

    #[test]
    fn unknown_available_memory_means_no_limit_unless_explicit() {
        let budget = MemoryBudget::default();
        assert_eq!(budget.model_budget(0), u64::MAX);
        assert_eq!(budget.check_model(500 * GIB, 0), Ok(()));
        let explicit = budget.with_max_model_mb(1);
        assert!(explicit.check_model(2 << 20, 0).is_err());
    }

    #[test]
    fn headroom_fraction_is_clamped() {
        let all = MemoryBudget {
            headroom_fraction: -1.0,
            ..MemoryBudget::default()
        };
        assert_eq!(all.model_budget(GIB), GIB);
        let none = MemoryBudget {
            headroom_fraction: 2.0,
            ..MemoryBudget::default()
        };
        assert_eq!(none.model_budget(GIB), 0);
    }

    #[test]
    fn kv_cache_estimate_follows_the_formula() {
        // 40 layers × (key + value) × 8 heads × 64 dims × 4096 positions × 4 bytes.
        assert_eq!(
            MemoryBudget::kv_cache_estimate(40, 8, 64, 4096),
            40 * 2 * 8 * 64 * 4096 * 4
        );
        assert_eq!(MemoryBudget::kv_cache_estimate(0, 8, 64, 4096), 0);
        assert_eq!(
            MemoryBudget::kv_cache_estimate(u64::MAX, 8, 64, 4096),
            u64::MAX
        );
    }

    #[test]
    fn kv_cache_estimate_warns_but_does_not_reject() {
        let budget = MemoryBudget::default();
        let limit = budget.model_budget(16 * GIB);
        // The model fits on its own…
        assert_eq!(budget.check_model(10 * GIB, 16 * GIB), Ok(()));
        // …a small cache is fine…
        assert_eq!(budget.check_kv_cache(10 * GIB, GIB, 16 * GIB), None);
        // …and a cache that pushes the total over the budget is a warning.
        assert_eq!(
            budget.check_kv_cache(10 * GIB, 4 * GIB, 16 * GIB),
            Some(KvCacheWarning {
                model_size: 10 * GIB,
                kv_cache_bytes: 4 * GIB,
                limit,
            })
        );
        // A separate cache limit is checked first.
        let capped = MemoryBudget {
            max_kv_cache_bytes: (GIB / 2) as usize,
            ..MemoryBudget::default()
        };
        assert_eq!(
            capped.check_kv_cache(GIB, GIB, 64 * GIB),
            Some(KvCacheWarning {
                model_size: GIB,
                kv_cache_bytes: GIB,
                limit: GIB / 2,
            })
        );
        assert_eq!(capped.check_kv_cache(GIB, GIB / 4, 64 * GIB), None);
    }

    #[test]
    fn bare_metal_ceiling_matches_the_kernel_page_tracker() {
        const {
            assert!(
                MemoryBudget::BARE_METAL_RAM_BYTES == GIB
                    || MemoryBudget::BARE_METAL_RAM_BYTES == 64 * GIB
            )
        };
    }

    #[test]
    fn env_override_sets_the_model_limit() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_MAX_MODEL_MB", "2048");
        assert_eq!(cfg.memory_budget.max_model_bytes as u64, 2 * GIB);
        parse_env_override(&mut cfg, "SMALLAIOS_MAX_MODEL_MB", "lots");
        assert_eq!(cfg.memory_budget.max_model_bytes as u64, 2 * GIB);
        parse_env_override(&mut cfg, "SMALLAIOS_MAX_MODEL_MB", "0");
        assert_eq!(cfg.memory_budget, MemoryBudget::default());
    }

    #[test]
    fn test_validate_zero_workers() {
        let cfg = ContainerConfig {
            num_workers: 0,
            ..ContainerConfig::default()
        };
        assert_eq!(
            cfg.validate(),
            Err(ContainerError::InvalidConfig(String::from(
                "num_workers must be > 0"
            )))
        );
    }

    #[test]
    fn test_validate_zero_max_models() {
        let mut cfg = ContainerConfig::default();
        cfg.inference.max_models = 0;
        assert_eq!(
            cfg.validate(),
            Err(ContainerError::InvalidConfig(String::from(
                "max_models must be > 0"
            )))
        );
    }

    #[test]
    fn test_validate_zero_max_memory() {
        let cfg = ContainerConfig {
            max_memory_mb: 0,
            ..ContainerConfig::default()
        };
        assert_eq!(
            cfg.validate(),
            Err(ContainerError::InvalidConfig(String::from(
                "max_memory_mb must be > 0"
            )))
        );
    }

    // -- Builder helpers ---------------------------------------------------

    #[test]
    fn test_with_gpu_enables_gpu() {
        let mut cfg = ContainerConfig::default();
        assert!(!cfg.inference.enable_gpu);
        cfg.with_gpu();
        assert!(cfg.inference.enable_gpu);
    }

    #[test]
    fn test_with_tls_enables_tls() {
        let mut cfg = ContainerConfig::default();
        assert!(!cfg.network.enable_tls);
        cfg.with_tls();
        assert!(cfg.network.enable_tls);
    }

    #[test]
    fn test_validate_refuses_tls() {
        let mut cfg = ContainerConfig::default();
        assert!(cfg.validate().is_ok());
        cfg.with_tls();
        match cfg.validate() {
            Err(ContainerError::InvalidConfig(msg)) => {
                assert!(msg.contains("TLS is not available"), "{msg}")
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    // -- Environment overrides ---------------------------------------------

    #[test]
    fn test_env_override_port() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_PORT", "3000");
        assert_eq!(cfg.network.listen_port, 3000);
    }

    #[test]
    fn test_env_override_log_level() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_LOG_LEVEL", "debug");
        assert_eq!(cfg.log_level, LogLevel::Debug);
    }

    #[test]
    fn test_env_override_workers() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_WORKERS", "8");
        assert_eq!(cfg.num_workers, 8);
    }

    #[test]
    fn test_env_override_gpu() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_GPU", "true");
        assert!(cfg.inference.enable_gpu);
    }

    #[test]
    fn test_env_override_max_memory() {
        let mut cfg = ContainerConfig::default();
        parse_env_override(&mut cfg, "SMALLAIOS_MAX_MEMORY", "2048");
        assert_eq!(cfg.max_memory_mb, 2048);
    }

    #[test]
    fn test_env_override_unknown_key_ignored() {
        let mut cfg = ContainerConfig::default();
        let before = cfg.clone();
        parse_env_override(&mut cfg, "UNKNOWN_KEY", "whatever");
        assert_eq!(cfg, before);
    }

    // -- LogLevel::from_str ------------------------------------------------

    #[test]
    fn test_log_level_from_str_all_variants() {
        assert_eq!(LogLevel::parse("error"), Some(LogLevel::Error));
        assert_eq!(LogLevel::parse("warn"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::parse("info"), Some(LogLevel::Info));
        assert_eq!(LogLevel::parse("debug"), Some(LogLevel::Debug));
        assert_eq!(LogLevel::parse("trace"), Some(LogLevel::Trace));
    }

    #[test]
    fn test_log_level_from_str_case_insensitive() {
        assert_eq!(LogLevel::parse("ERROR"), Some(LogLevel::Error));
        assert_eq!(LogLevel::parse("Warn"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::parse("INFO"), Some(LogLevel::Info));
        assert_eq!(LogLevel::parse("Debug"), Some(LogLevel::Debug));
        assert_eq!(LogLevel::parse("TRACE"), Some(LogLevel::Trace));
    }

    #[test]
    fn test_log_level_from_str_invalid() {
        assert_eq!(LogLevel::parse("verbose"), None);
        assert_eq!(LogLevel::parse(""), None);
        assert_eq!(LogLevel::parse("123"), None);
    }

    // -- Sub-config defaults -----------------------------------------------

    #[test]
    fn test_network_config_defaults() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.network.listen_addr, "0.0.0.0");
        assert_eq!(cfg.network.listen_port, 8080);
        assert!(!cfg.network.enable_tls);
    }

    #[test]
    fn test_inference_config_defaults() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.inference.max_models, 16);
        assert_eq!(cfg.inference.max_batch_size, 32);
        assert_eq!(cfg.inference.timeout_ms, 30_000);
        assert!(!cfg.inference.enable_gpu);
    }

    #[test]
    fn test_metrics_config_defaults() {
        let cfg = ContainerConfig::default();
        assert!(cfg.metrics.enabled);
        assert_eq!(cfg.metrics.port, 9090);
        assert_eq!(cfg.metrics.path, "/metrics");
    }

    // -- Builder chaining --------------------------------------------------

    #[test]
    fn test_builder_chaining() {
        let mut cfg = ContainerConfig::default();
        cfg.with_gpu().with_tls();
        assert!(cfg.inference.enable_gpu);
        assert!(cfg.network.enable_tls);
    }

    // -- Env override GPU false -------------------------------------------

    #[test]
    fn test_env_override_gpu_false() {
        let mut cfg = ContainerConfig::default();
        cfg.inference.enable_gpu = true;
        parse_env_override(&mut cfg, "SMALLAIOS_GPU", "false");
        assert!(!cfg.inference.enable_gpu);
    }

    // -- Formal gate config fields -----------------------------------------

    #[cfg(feature = "formal-gate")]
    #[test]
    fn test_default_formal_gate_enabled() {
        let cfg = ContainerConfig::default();
        assert!(cfg.formal_gate_enabled);
    }

    #[cfg(feature = "formal-gate")]
    #[test]
    fn test_default_policy_blob_address_zero() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.policy_blob_address, 0);
    }

    #[cfg(feature = "formal-gate")]
    #[test]
    fn test_default_policy_verification_key_zero() {
        let cfg = ContainerConfig::default();
        assert_eq!(cfg.policy_verification_key, [0u8; 32]);
    }

    #[cfg(feature = "formal-gate")]
    #[test]
    fn test_env_override_formal_gate_disabled() {
        let mut cfg = ContainerConfig::default();
        assert!(cfg.formal_gate_enabled);
        parse_env_override(&mut cfg, "SMALLAIOS_FORMAL_GATE", "false");
        assert!(!cfg.formal_gate_enabled);
    }
}
