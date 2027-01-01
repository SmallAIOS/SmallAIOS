// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared stage-and-rename protocol for committing encoded audit state.
//!
//! [`commit_state`] is the production protocol, not a model-only copy.
//! The container supplies filesystem operations through [`AtomicStateBackend`].
//! Unit tests and the bounded Kani harness run this same function.
//!
//! # Required filesystem assumptions
//!
//! - The stage is a separate file in the destination's private directory,
//!   on the same filesystem. An exclusive writer controls both names; no
//!   symlink, hard-link alias, or concurrent writer can redirect the stage.
//! - A successful stage write replaces its contents with the complete
//!   provided bytes; a failed write may leave any partial stage contents.
//! - Successful stage fsync makes those contents durable before rename.
//! - Rename atomically replaces the destination: readers and crash recovery
//!   observe the old destination (or its initial absence) or the complete new
//!   file, never a mixture. Before parent fsync, the old/new namespace choice
//!   after a crash is unspecified.
//! - Successful parent-directory fsync makes the rename durable. Directory
//!   fsync alone does not substitute for syncing the stage's contents.
//!
//! The bounded model checks protocol properties under these assumptions; it
//! does not establish that an arbitrary host filesystem or storage device
//! implements them. It does not validate the encoded state or guarantee
//! recovery/cleanup of orphan stages.
//!
//! # Executable bounded proof
//!
//! `cargo kani -p smallaios-audit-export --harness atomic_state_commit_crash_safety`
//!
//! The harness bounds old/new payloads to four symbolic bytes and models
//! partial stage writes, I/O failures before/after operation effects, initially
//! absent/present destinations, and terminal crashes at every commit boundary
//! plus during the stage write. A distinguished `Crash` backend error models
//! immediate termination: `?` returns without another operation or cleanup,
//! and the harness inspects the recovered image without resuming the writer.

/// Backend operations required by the atomic commit protocol.
///
/// Implementors must meet the module's filesystem assumptions. Operations
/// may have taken effect even when returning an error; errors never authorize
/// acknowledging a commit or deleting/reverting the destination.
pub trait AtomicStateBackend {
    type Error;

    /// Create/truncate the separate stage and write all provided bytes.
    /// `Ok(())` means the entire payload was written, not merely a prefix.
    fn write_stage(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;

    /// Durably sync the complete stage contents.
    fn sync_stage(&mut self) -> Result<(), Self::Error>;

    /// Atomically rename the stage over the destination on one filesystem.
    fn rename_stage(&mut self) -> Result<(), Self::Error>;

    /// Durably sync the parent directory containing the rename.
    fn sync_parent(&mut self) -> Result<(), Self::Error>;
}

/// Commit an already encoded state; acknowledge only after all four steps.
///
/// Propagates the first backend error unchanged and performs no cleanup.
/// In particular, parent-sync failure is not success even when the complete
/// new state is already visible. Callers must leave their acknowledged
/// transaction state unchanged on any error.
pub fn commit_state<B: AtomicStateBackend>(backend: &mut B, bytes: &[u8]) -> Result<(), B::Error> {
    backend.write_stage(bytes)?;
    backend.sync_stage()?;
    backend.rename_stage()?;
    backend.sync_parent()?;
    Ok(())
}

/// Small executable filesystem model shared by ordinary tests and Kani.
/// It deliberately persists a partial stage before the write completes:
/// omitting stage fsync must not accidentally pass due to a benevolent model.
#[cfg(any(test, kani))]
mod model {
    use super::*;

    pub const MAX_BYTES: usize = 4;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Image {
        bytes: [u8; MAX_BYTES],
        len: usize,
    }

    impl Image {
        pub fn new(bytes: &[u8]) -> Self {
            assert!(bytes.len() <= MAX_BYTES);
            let mut image = Self {
                bytes: [0; MAX_BYTES],
                len: bytes.len(),
            };
            image.bytes[..bytes.len()].copy_from_slice(bytes);
            image
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Fault {
        None,
        Io { operation: u8, after_effect: bool },
        // 0: before write; 1: partial write; 2: complete write;
        // 3: stage fsync; 4: rename; 5: parent fsync, before ack.
        Crash { boundary: u8 },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ModelError {
        Io(u8),
        Crash(u8),
    }

    pub struct Filesystem {
        pub old: Option<Image>,
        pub new: Image,
        stage: Option<Image>,
        durable_stage: Option<Image>,
        pub visible: Option<Image>,
        pub durable: Option<Image>,
        renamed: bool,
        partial_len: usize,
        rename_persists_early: bool,
        fault: Fault,
        pub calls: u8,
        pub terminated: bool,
    }

    impl Filesystem {
        pub fn new(
            old: Option<Image>,
            new: Image,
            partial_len: usize,
            rename_persists_early: bool,
            fault: Fault,
        ) -> Self {
            assert!(partial_len <= new.len);
            Self {
                old,
                new,
                stage: None,
                durable_stage: None,
                visible: old,
                durable: old,
                renamed: false,
                partial_len,
                rename_persists_early,
                fault,
                calls: 0,
                terminated: false,
            }
        }

        fn begin(&mut self, operation: u8) {
            // A crash/error terminates the shared protocol. Any additional
            // backend call (including attempted cleanup) fails this assertion.
            assert!(!self.terminated);
            assert_eq!(operation, self.calls + 1);
            self.calls = operation;
        }

        fn io_fault(&mut self, operation: u8, after_effect: bool) -> Result<(), ModelError> {
            if self.fault
                == (Fault::Io {
                    operation,
                    after_effect,
                })
            {
                self.terminated = true;
                return Err(ModelError::Io(operation));
            }
            Ok(())
        }

        fn crash(&mut self, boundary: u8) -> Result<(), ModelError> {
            self.assert_safe();
            if self.fault == (Fault::Crash { boundary }) {
                self.terminated = true;
                // Power loss discards volatile state; no cleanup or further
                // writer actions are performed after recovery.
                self.visible = self.durable;
                self.stage = self.durable_stage;
                self.assert_safe();
                return Err(ModelError::Crash(boundary));
            }
            Ok(())
        }

        pub fn assert_safe(&self) {
            assert!(self.visible == self.old || self.visible == Some(self.new));
            assert!(self.durable == self.old || self.durable == Some(self.new));
        }

        pub fn assert_result(&self, result: Result<(), ModelError>) {
            self.assert_safe();
            match (self.fault, result) {
                (Fault::None, Ok(())) => {
                    assert!(!self.terminated);
                    assert_eq!(self.calls, 4);
                    assert_eq!(self.visible, Some(self.new));
                    assert_eq!(self.durable, Some(self.new));
                }
                (Fault::Io { operation, .. }, Err(ModelError::Io(actual))) => {
                    assert!(self.terminated);
                    assert_eq!(actual, operation);
                    assert_eq!(self.calls, operation);
                }
                (Fault::Crash { boundary }, Err(ModelError::Crash(actual))) => {
                    assert!(self.terminated);
                    assert_eq!(actual, boundary);
                    let calls = if boundary < 3 { 1 } else { boundary - 1 };
                    assert_eq!(self.calls, calls);
                    assert_eq!(self.visible, self.durable);
                }
                _ => panic!("fault was swallowed or the wrong operation failed"),
            }
        }
    }

    impl AtomicStateBackend for Filesystem {
        type Error = ModelError;

        fn write_stage(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            self.begin(1);
            assert_eq!(Image::new(bytes), self.new);
            self.crash(0)?;
            self.stage = Some(Image::new(&bytes[..self.partial_len]));
            // Unsynced writes may persist partially; they must not affect
            // the committed destination through an alias or premature rename.
            self.durable_stage = self.stage;
            self.crash(1)?;
            self.io_fault(1, false)?;
            self.stage = Some(Image::new(bytes));
            self.crash(2)?;
            self.io_fault(1, true)
        }

        fn sync_stage(&mut self) -> Result<(), Self::Error> {
            self.begin(2);
            self.io_fault(2, false)?;
            self.durable_stage = self.stage;
            self.crash(3)?;
            self.io_fault(2, true)
        }

        fn rename_stage(&mut self) -> Result<(), Self::Error> {
            self.begin(3);
            self.io_fault(3, false)?;
            self.visible = self.stage.take();
            self.renamed = true;
            if self.rename_persists_early {
                self.durable = self.durable_stage;
            }
            self.crash(4)?;
            self.io_fault(3, true)
        }

        fn sync_parent(&mut self) -> Result<(), Self::Error> {
            self.begin(4);
            self.io_fault(4, false)?;
            if self.renamed {
                self.durable = self.durable_stage;
            }
            self.crash(5)?;
            self.io_fault(4, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::model::*;
    use super::*;

    #[test]
    fn successful_ack_requires_complete_durable_new_state() {
        for old in [None, Some(Image::new(b"old"))] {
            for early in [false, true] {
                let mut fs = Filesystem::new(old, Image::new(b"new!"), 1, early, Fault::None);
                let result = commit_state(&mut fs, b"new!");
                assert_eq!(result, Ok(()));
                fs.assert_result(result);
            }
        }
    }

    #[test]
    fn every_operation_error_propagates_without_later_calls_or_cleanup() {
        for old in [None, Some(Image::new(b"old"))] {
            for operation in 1..=4 {
                for after_effect in [false, true] {
                    for early in [false, true] {
                        for partial_len in 0..=4 {
                            let fault = Fault::Io {
                                operation,
                                after_effect,
                            };
                            let mut fs = Filesystem::new(
                                old,
                                Image::new(b"new!"),
                                partial_len,
                                early,
                                fault,
                            );
                            let result = commit_state(&mut fs, b"new!");
                            assert_eq!(result, Err(ModelError::Io(operation)));
                            fs.assert_result(result);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn crash_at_every_boundary_is_terminal_and_never_commits_partial_bytes() {
        for old in [None, Some(Image::new(b"old"))] {
            for boundary in 0..=5 {
                for early in [false, true] {
                    for partial_len in 0..=4 {
                        let mut fs = Filesystem::new(
                            old,
                            Image::new(b"new!"),
                            partial_len,
                            early,
                            Fault::Crash { boundary },
                        );
                        let result = commit_state(&mut fs, b"new!");
                        assert_eq!(result, Err(ModelError::Crash(boundary)));
                        fs.assert_result(result);
                        if boundary < 4 {
                            assert_eq!(fs.durable, old);
                        }
                        if boundary == 5 {
                            // Durable new bytes do not imply an ack: power
                            // failed after fsync but before the return.
                            assert_eq!(fs.durable, Some(Image::new(b"new!")));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn failed_parent_sync_does_not_ack_visible_new_state() {
        let old = Some(Image::new(b"old"));
        let new = Image::new(b"new!");
        let mut fs = Filesystem::new(
            old,
            new,
            1,
            false,
            Fault::Io {
                operation: 4,
                after_effect: false,
            },
        );
        let result = commit_state(&mut fs, b"new!");
        assert_eq!(result, Err(ModelError::Io(4)));
        assert_eq!(fs.visible, Some(new));
        assert_eq!(fs.durable, old);
        fs.assert_result(result);
    }

    #[test]
    fn empty_encoded_payload_obeys_the_same_commit_contract() {
        let mut fs = Filesystem::new(
            Some(Image::new(b"old")),
            Image::new(b""),
            0,
            false,
            Fault::None,
        );
        let result = commit_state(&mut fs, b"");
        fs.assert_result(result);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::model::*;
    use super::*;

    #[kani::proof]
    #[kani::unwind(6)]
    fn atomic_state_commit_crash_safety() {
        let old_bytes: [u8; MAX_BYTES] = kani::any();
        let new_bytes: [u8; MAX_BYTES] = kani::any();
        let old_len: usize = kani::any();
        let new_len: usize = kani::any();
        let partial_len: usize = kani::any();
        kani::assume(old_len <= MAX_BYTES);
        kani::assume(new_len <= MAX_BYTES);
        kani::assume(partial_len <= new_len);
        let old = if kani::any() {
            Some(Image::new(&old_bytes[..old_len]))
        } else {
            None
        };
        let fault_selector: u8 = kani::any();
        kani::assume(fault_selector <= 14);
        let fault = match fault_selector {
            0 => Fault::None,
            1..=4 => Fault::Io {
                operation: fault_selector,
                after_effect: false,
            },
            5..=8 => Fault::Io {
                operation: fault_selector - 4,
                after_effect: true,
            },
            _ => Fault::Crash {
                boundary: fault_selector - 9,
            },
        };
        let mut fs = Filesystem::new(
            old,
            Image::new(&new_bytes[..new_len]),
            partial_len,
            kani::any(),
            fault,
        );
        // This is the very same production function called by the real
        // adapter. Crash errors immediately end it; no cleanup follows.
        let result = commit_state(&mut fs, &new_bytes[..new_len]);
        fs.assert_result(result);
        kani::cover!(result.is_ok(), "successful durable commit is reachable");
        kani::cover!(old.is_none(), "initially absent destination is reachable");
        kani::cover!(old.is_some(), "initially present destination is reachable");
        kani::cover!(
            result == Err(ModelError::Crash(0)),
            "terminal crash before stage write is reachable"
        );
        kani::cover!(
            result == Err(ModelError::Crash(1)),
            "terminal crash during partial stage write is reachable"
        );
        kani::cover!(
            result == Err(ModelError::Crash(2)),
            "terminal crash after complete stage write is reachable"
        );
        kani::cover!(
            result == Err(ModelError::Crash(3)),
            "terminal crash after stage fsync is reachable"
        );
        kani::cover!(
            result == Err(ModelError::Crash(4)),
            "terminal crash after atomic rename is reachable"
        );
        kani::cover!(
            result == Err(ModelError::Crash(5)),
            "terminal crash after parent fsync before ack is reachable"
        );
    }
}
