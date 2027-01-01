// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Limits how often something is done.

/// Allows `per_sec` actions a second on average, and a burst after a pause.
pub(super) struct RateLimit {
    per_sec: u32,
    /// Saved-up actions in thousandths.
    credit: u64,
    full: u64,
    last_ms: u64,
}

impl RateLimit {
    pub(super) fn new(per_sec: u32, burst: u32) -> Self {
        let full = u64::from(burst) * 1000;
        RateLimit {
            per_sec,
            credit: full,
            full,
            last_ms: 0,
        }
    }

    /// Take one action if there is one left.
    pub(super) fn allow(&mut self, now_ms: u64) -> bool {
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = now_ms;
        let earned = elapsed.saturating_mul(u64::from(self.per_sec));
        self.credit = self.credit.saturating_add(earned).min(self.full);
        if self.credit < 1000 {
            return false;
        }
        self.credit -= 1000;
        true
    }
}
