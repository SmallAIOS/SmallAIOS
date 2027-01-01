// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Synthetic console-login fixtures. None is a credential of a real system.
//! Kept apart from the tests by the `codeql-suppression-policy` convention.

/// Password of every synthetic account before a change.
pub(super) const OLD_PASSWORD: &[u8] = b"old-password";
/// Password set by the synthetic password change.
pub(super) const NEW_PASSWORD: &[u8] = b"new-password";
/// Password chosen in the synthetic first boot.
pub(super) const CHOSEN_PASSWORD: &[u8] = b"chosen-password";
/// Input of the hash that unknown users are checked against.
pub(super) const DUMMY_PASSWORD: &[u8] = b"dummy";
/// Salt of the synthetic accounts.
pub(super) const ACCOUNT_SALT: [u8; 16] = [7; 16];
/// Salt of the unknown-user hash.
pub(super) const DUMMY_SALT: [u8; 16] = [8; 16];
/// Salt of the synthetic first boot.
pub(super) const FIRST_BOOT_SALT: [u8; 16] = [19; 16];
