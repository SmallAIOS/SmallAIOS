// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Limits how often something is done.

use crate::ethernet::MacAddress;

/// Stations a [`StationLimit`] tells apart at the same time.
const MAX_STATIONS: usize = 16;

/// Allows `per_sec` actions a second on average, and a burst after a pause.
#[derive(Clone, Copy)]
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

/// A limit for all stations together, and a lower one for each, so that one
/// station cannot use up the answers of the others.
///
/// A station is known by the source address of its frames. One that invents
/// many addresses can still use up the common limit.
pub(super) struct StationLimit {
    all: RateLimit,
    /// State of a station not seen before.
    fresh: RateLimit,
    stations: [Option<(MacAddress, RateLimit)>; MAX_STATIONS],
}

impl StationLimit {
    pub(super) fn new(all: RateLimit, each: RateLimit) -> Self {
        StationLimit {
            all,
            fresh: each,
            stations: [None; MAX_STATIONS],
        }
    }

    /// Take one action for `station`, if it and all together have one left.
    /// When the table is full, the station silent for longest is forgotten.
    pub(super) fn allow(&mut self, now_ms: u64, station: MacAddress) -> bool {
        let known = |slot: &Option<(MacAddress, _)>| slot.is_some_and(|(mac, _)| mac == station);
        let index = self.stations.iter().position(known).unwrap_or_else(|| {
            // A free entry comes before every used one.
            let last_seen = |i: &usize| self.stations[*i].map(|(_, limit)| limit.last_ms);
            (0..MAX_STATIONS).min_by_key(last_seen).unwrap_or(0)
        });
        let (_, mut limit) = self.stations[index]
            .filter(|(mac, _)| *mac == station)
            .unwrap_or((station, self.fresh));
        let allowed = limit.allow(now_ms);
        self.stations[index] = Some((station, limit));
        allowed && self.all.allow(now_ms)
    }
}
