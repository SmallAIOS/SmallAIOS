// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! AArch64 / Jetson Tegra234 GPIO presence provider.
//!
//! Tegra234 routes GPIO through the Pinmux + GPIO controller; line ids
//! follow the Jetson Orin pinout numbering. The line is not read yet, so
//! the provider reports "not present" in every product build.

use super::PhysicalPresenceProvider;

/// Jetson / AArch64 GPIO presence provider.
pub struct PresenceJetsonGpio {
    assert: bool,
    line_id: u32,
}

impl PresenceJetsonGpio {
    /// Construct a provider for `line_id`. Only the tests of this crate use
    /// `assert`.
    pub const fn new(line_id: u32, assert: bool) -> Self {
        Self { assert, line_id }
    }

    /// Borrow the GPIO line id.
    pub fn line_id(&self) -> u32 {
        self.line_id
    }
}

impl PhysicalPresenceProvider for PresenceJetsonGpio {
    fn name(&self) -> &'static str {
        "jetson-gpio"
    }

    fn asserted(&self) -> bool {
        super::stand_in(self.assert)
    }
}
