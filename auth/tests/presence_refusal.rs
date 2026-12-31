// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Physical presence in the product build: no provider reads its hardware
//! signal yet, so none may report that an operator is present. This file
//! uses the crate as the kernel does, without the stand-in of the unit tests.

use smallaios_auth::presence::{
    PhysicalPresenceProvider, PhysicalPresenceRegistry, PresenceJetsonGpio, PresenceQemuFwCfg,
    PresenceRiscvGpio, PresenceTrustedBootArg, PresenceX86Gpio,
};

#[test]
fn unread_hardware_signals_never_report_presence() {
    let providers: [Box<dyn PhysicalPresenceProvider>; 4] = [
        Box::new(PresenceX86Gpio::new(7, true)),
        Box::new(PresenceQemuFwCfg::new(true)),
        Box::new(PresenceRiscvGpio::new(9, true)),
        Box::new(PresenceJetsonGpio::new(401, true)),
    ];
    let mut registry = PhysicalPresenceRegistry::new();
    for provider in providers {
        assert!(!provider.asserted(), "{}", provider.name());
        registry.register(provider);
    }
    assert!(!registry.asserted());
    assert_eq!(registry.asserting_provider_name(), None);
}

#[test]
fn boot_argument_needs_a_verified_kernel() {
    assert!(!PresenceTrustedBootArg::new(false, true).asserted());
}
