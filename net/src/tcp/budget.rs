// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A limit on answers that anyone can provoke.

/// Answers allowed per [`PERIOD_MS`]. A peer on a poor link needs a few a
/// second; eight connections together stay below 200 small packets a second.
/// RFC 5961 section 7 asks for a limit and leaves the number open.
pub(super) const ANSWERS_PER_PERIOD: u32 = 20;

/// Length of a counting period.
pub(super) const PERIOD_MS: u64 = 1_000;

/// Counts answers to segments that do not fit: each connection has its own
/// count, so that nobody can use up another connection's share or learn about
/// it.
#[derive(Default)]
pub(super) struct AnswerBudget {
    period_start: u64,
    used: u32,
}

impl AnswerBudget {
    /// Use one answer, if one is left in this period.
    pub(super) fn take(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.period_start) >= PERIOD_MS {
            self.period_start = now_ms;
            self.used = 0;
        }
        let allowed = self.used < ANSWERS_PER_PERIOD;
        self.used += u32::from(allowed);
        allowed
    }
}
