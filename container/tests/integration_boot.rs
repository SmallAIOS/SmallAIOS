// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Integration test: container boot sequence.

use smallaios_container::boot::BootSequence;
use smallaios_container::config::ContainerConfig;

#[test]
fn test_boot_sequence_creation() {
    let config = ContainerConfig::default();
    let seq = BootSequence::new(config);
    assert!(!seq.is_ready());
}

#[test]
fn test_boot_sequence_advance() {
    let config = ContainerConfig::default();
    let mut seq = BootSequence::new(config);
    let status = seq.advance().unwrap();
    assert!(!status.message.is_empty());
}

#[test]
fn test_boot_sequence_run_all() {
    let config = ContainerConfig::default();
    let mut seq = BootSequence::new(config);
    let results = seq.run_all().unwrap();
    assert!(!results.is_empty());
    assert!(seq.is_ready());
}

#[test]
fn test_config_validate() {
    let config = ContainerConfig::default();
    assert!(config.validate().is_ok());
}

#[test]
fn test_config_with_gpu() {
    let mut config = ContainerConfig::default();
    config.with_gpu();
    assert!(config.validate().is_ok());
}

/// The sequence must stop at a setting that this build cannot honour.
fn assert_refused(config: ContainerConfig, setting: &str) {
    let mut seq = BootSequence::new(config);
    let error = format!("{:?}", seq.run_all().unwrap_err());
    assert!(error.contains(setting), "{error}");
    assert!(!seq.is_ready());
    assert!(seq.completed_phases().is_empty());
}

#[test]
fn test_boot_refuses_tls() {
    let mut config = ContainerConfig::default();
    config.with_tls();
    assert_refused(config, "enable_tls");
}

#[cfg(feature = "formal-gate")]
#[test]
fn test_boot_refuses_a_policy_blob() {
    let config = ContainerConfig {
        policy_blob_address: 0x1000,
        ..ContainerConfig::default()
    };
    assert_refused(config, "policy_blob_address");
}
