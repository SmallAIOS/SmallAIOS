// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Made-up key material for `net/tests/quic_refusal.rs`. The calls that take it
//! must refuse, so nothing is ever protected with it.

pub const KEY: [u8; 32] = [1; 32];
pub const IV: [u8; 12] = [2; 12];
pub const HEADER_KEY: [u8; 16] = [3; 16];
