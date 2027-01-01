// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! DDS security as a product build sees it: nobody is authenticated and
//! nothing is allowed, because no signature is checked.
#![cfg(feature = "dds")]

use smallaios_bus::dds::security::{
    AccessControlPlugin, AuthStatus, AuthenticationPlugin, BuiltinAccessPlugin, BuiltinAuthPlugin,
    HandshakeToken, IdentityCertificate, PermissionRule, PermissionsDocument,
};
use smallaios_bus::dds::types::GuidPrefix;
use smallaios_bus::BusError;

fn certificate() -> IdentityCertificate {
    IdentityCertificate {
        subject: "peer".into(),
        issuer: "TestCA".into(),
        serial: 1,
        public_key: vec![0xAA; 32],
        signature: vec![0xBB; 64],
        not_before: 1000,
        not_after: 2000,
    }
}

#[test]
fn authentication_is_refused() {
    let mut plugin = BuiltinAuthPlugin::new();
    let cert = certificate();
    assert_eq!(
        plugin.validate_local_identity(&cert, 1500),
        Err(BusError::NotSupported)
    );
    assert_eq!(
        plugin.begin_handshake(1, &cert),
        Err(BusError::NotSupported)
    );
    let token = HandshakeToken {
        class_id: "dds.sec.auth".into(),
        data: vec![0xAA; 32],
    };
    assert_eq!(
        plugin.process_handshake(1, &token),
        Err(BusError::NotSupported)
    );
    assert_eq!(
        plugin.get_status(&GuidPrefix::new([1; 12])),
        AuthStatus::Pending
    );
}

#[test]
fn unsigned_permissions_are_refused() {
    let document = PermissionsDocument {
        subject: "peer".into(),
        allowed_domains: vec![0],
        rules: vec![PermissionRule {
            topic_pattern: "*".into(),
            allow_publish: true,
            allow_subscribe: true,
        }],
    };
    assert_eq!(
        BuiltinAccessPlugin::new().check_domain_access(&document, 0),
        Err(BusError::NotSupported)
    );
}

#[test]
fn publishing_is_refused() {
    assert_eq!(
        BuiltinAccessPlugin::new().check_publish(1, "SensorData"),
        Err(BusError::NotSupported)
    );
}

#[test]
fn subscribing_is_refused() {
    assert_eq!(
        BuiltinAccessPlugin::new().check_subscribe(1, "SensorData"),
        Err(BusError::NotSupported)
    );
}
