// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Hybrid (size OR age) audit-log rotation with hard `audit.max_total_disk_bytes`
//! failsafe.
//!
//! This is the policy engine and the storage trait. The container implements
//! the trait over `/data/audit/log.jsonl` and its plain `log.<n>.jsonl`
//! archives, where `log.1.jsonl` is the newest.

extern crate alloc;
use alloc::string::String;
use alloc::vec::Vec;

/// Rotation policy parameters from `mgmt/policy.toml audit.*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationPolicy {
    /// Rotate the active log at this size (bytes). Default 16 MiB.
    pub rotate_size_bytes: u64,
    /// Rotate the active log at this age (hours). Default 24.
    pub rotate_age_hours: u32,
    /// Number of archives to retain after rotation. Default 8.
    pub keep_archives: u32,
    /// Hard failsafe — total disk usage cap. Default 256 MiB. Eviction
    /// of oldest archive when exceeded, regardless of `keep_archives`.
    pub max_total_disk_bytes: u64,
}

impl RotationPolicy {
    /// The same limits as [`crate::config::AuditConfig::v1_defaults`].
    pub const fn v1_defaults() -> Self {
        Self {
            rotate_size_bytes: 16 * 1024 * 1024,
            rotate_age_hours: 24,
            keep_archives: 8,
            max_total_disk_bytes: 256 * 1024 * 1024,
        }
    }
}

impl Default for RotationPolicy {
    fn default() -> Self {
        Self::v1_defaults()
    }
}

/// One rotated archive's bookkeeping entry.
#[derive(Debug, Clone)]
pub struct ArchiveEntry {
    pub name: String,
    pub size_bytes: u64,
    /// Archive number: 1 is the newest, the highest is the oldest. File times
    /// are not used, because copying or a clock change can reorder them.
    pub number: u32,
}

/// Result of a rotation evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RotationOutcome {
    /// No rotation needed.
    NoOp,
    /// Rotate the active log to a fresh archive index.
    Rotate { reason: RotationReason },
    /// Failsafe: evict oldest archive to keep total under cap.
    Evict { archive: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationReason {
    SizeThreshold,
    AgeThreshold,
}

/// What [`evaluate`] needs to know about the files. Carrying out its decision
/// is up to the owner of the log, which must keep the hash chain intact.
pub trait Storage {
    fn active_size_bytes(&self) -> u64;
    fn active_age_hours(&self, now_unix: u64) -> u32;
    fn archives(&self) -> Vec<ArchiveEntry>;
}

/// Decide what to do given the current storage state and policy.
pub fn evaluate<S: Storage>(
    storage: &S,
    policy: &RotationPolicy,
    now_unix: u64,
) -> RotationOutcome {
    // Failsafe first: if total exceeds cap, evict oldest.
    let total: u64 =
        storage.active_size_bytes() + storage.archives().iter().map(|a| a.size_bytes).sum::<u64>();
    if total > policy.max_total_disk_bytes {
        if let Some(oldest) = storage.archives().iter().max_by_key(|a| a.number).cloned() {
            return RotationOutcome::Evict {
                archive: oldest.name,
            };
        }
    }

    // Hybrid: size OR age.
    if storage.active_size_bytes() > policy.rotate_size_bytes {
        return RotationOutcome::Rotate {
            reason: RotationReason::SizeThreshold,
        };
    }
    if storage.active_age_hours(now_unix) >= policy.rotate_age_hours {
        return RotationOutcome::Rotate {
            reason: RotationReason::AgeThreshold,
        };
    }

    RotationOutcome::NoOp
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    struct MockStorage {
        active_size: u64,
        active_age_h: u32,
        archives: Vec<ArchiveEntry>,
    }

    impl Storage for MockStorage {
        fn active_size_bytes(&self) -> u64 {
            self.active_size
        }
        fn active_age_hours(&self, _now_unix: u64) -> u32 {
            self.active_age_h
        }
        fn archives(&self) -> Vec<ArchiveEntry> {
            self.archives.clone()
        }
    }

    #[test]
    fn noop_below_thresholds() {
        let s = MockStorage {
            active_size: 1,
            active_age_h: 1,
            archives: Vec::new(),
        };
        assert_eq!(
            evaluate(&s, &RotationPolicy::v1_defaults(), 0),
            RotationOutcome::NoOp
        );
    }

    #[test]
    fn size_threshold_rotates() {
        let s = MockStorage {
            active_size: 100 * 1024 * 1024,
            active_age_h: 1,
            archives: Vec::new(),
        };
        assert_eq!(
            evaluate(&s, &RotationPolicy::v1_defaults(), 0),
            RotationOutcome::Rotate {
                reason: RotationReason::SizeThreshold
            }
        );
    }

    #[test]
    fn age_threshold_is_reached_after_exactly_that_many_hours() {
        let at = |active_age_h| MockStorage {
            active_size: 1,
            active_age_h,
            archives: Vec::new(),
        };
        let policy = RotationPolicy::v1_defaults();
        assert_eq!(evaluate(&at(23), &policy, 0), RotationOutcome::NoOp);
        assert_eq!(
            evaluate(&at(24), &policy, 0),
            RotationOutcome::Rotate {
                reason: RotationReason::AgeThreshold
            }
        );
    }

    #[test]
    fn age_threshold_rotates() {
        let s = MockStorage {
            active_size: 1,
            active_age_h: 30,
            archives: Vec::new(),
        };
        assert_eq!(
            evaluate(&s, &RotationPolicy::v1_defaults(), 0),
            RotationOutcome::Rotate {
                reason: RotationReason::AgeThreshold
            }
        );
    }

    #[test]
    fn failsafe_evicts_oldest_when_over_cap() {
        let s = MockStorage {
            active_size: 0,
            active_age_h: 0,
            archives: alloc::vec![
                ArchiveEntry {
                    name: "log.2.jsonl".to_string(),
                    size_bytes: 300 * 1024 * 1024,
                    number: 2,
                },
                ArchiveEntry {
                    name: "log.1.jsonl".to_string(),
                    size_bytes: 1,
                    number: 1,
                },
            ],
        };
        // 300 MiB + 1 byte > 256 MiB cap → evict the highest number,
        // whatever order the storage lists them in.
        assert_eq!(
            evaluate(&s, &RotationPolicy::v1_defaults(), 0),
            RotationOutcome::Evict {
                archive: "log.2.jsonl".to_string()
            }
        );
    }

    #[test]
    fn defaults_match_the_audit_configuration_and_pass_its_rules() {
        let policy = RotationPolicy::v1_defaults();
        let config = crate::config::AuditConfig::v1_defaults();
        assert_eq!(
            policy,
            RotationPolicy {
                rotate_size_bytes: config.rotate_size_bytes,
                rotate_age_hours: config.rotate_age_hours,
                keep_archives: config.keep_archives,
                max_total_disk_bytes: config.max_total_disk_bytes,
            }
        );
        // The rule `validate` enforces: every kept file fits the failsafe.
        assert!(
            policy.rotate_size_bytes * u64::from(policy.keep_archives + 1)
                <= policy.max_total_disk_bytes
        );
    }
}
