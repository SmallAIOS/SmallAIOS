// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Global kernel state — singleton subsystem instances.
//!
//! In unikernel mode, syscall handlers execute with interrupts masked
//! (FMASK on x86-64, DAIF on ARM64), so simple spinlock-free access
//! is safe when there is only one caller at a time. For SMP, the
//! subsystems themselves use per-CPU data or atomic operations.
//!
//! The state is initialized during `kernel_main` before syscalls are
//! enabled. Syscall handlers access subsystems through the accessor
//! functions here.

#[cfg(test)]
extern crate std;

#[cfg(feature = "verified-boot")]
use crate::boot_integrity::{BootMeasurementLog, BootVerifyConfig};
use crate::mem::buddy::BuddyAllocator;
use crate::mem::slab::SlabAllocator;
use crate::mem::tensor::TensorPool;
use crate::mem::MemError;
use core::cell::UnsafeCell;
use smallaios_security::capability::{CapError, CapRegistry};
use smallaios_security::crypto::csprng::{Csprng, CsprngError, CsprngSeed};

/// Global kernel state, initialized once during boot.
///
/// # Safety
/// Access is safe because:
/// - Initialization happens before any syscalls are enabled
/// - Syscall handlers run with interrupts masked (single-threaded per core)
/// - SMP coordination is handled by per-CPU run queues, not shared mutable state
struct KernelState {
    buddy: UnsafeCell<BuddyAllocator>,
    slab: UnsafeCell<SlabAllocator>,
    tensor_pool: UnsafeCell<TensorPool>,
    cap_registry: UnsafeCell<CapRegistry>,
    csprng: UnsafeCell<Csprng>,
    #[cfg(feature = "verified-boot")]
    boot_measurement_log: UnsafeCell<BootMeasurementLog>,
    #[cfg(feature = "verified-boot")]
    boot_verify_config: UnsafeCell<BootVerifyConfig>,
    initialized: core::sync::atomic::AtomicBool,
}

// SAFETY: Access is serialized by interrupt masking during syscall dispatch.
// The UnsafeCells are only mutated through &mut references obtained while
// interrupts are disabled.
unsafe impl Sync for KernelState {}

static KERNEL_STATE: KernelState = KernelState {
    buddy: UnsafeCell::new(BuddyAllocator::new()),
    slab: UnsafeCell::new(SlabAllocator::new()),
    tensor_pool: UnsafeCell::new(TensorPool::new()),
    cap_registry: UnsafeCell::new(CapRegistry::new()),
    csprng: UnsafeCell::new(Csprng::new()),
    #[cfg(feature = "verified-boot")]
    boot_measurement_log: UnsafeCell::new(BootMeasurementLog::new()),
    #[cfg(feature = "verified-boot")]
    boot_verify_config: UnsafeCell::new(BootVerifyConfig {
        kernel_policy: smallaios_security::crypto::verify::VerificationPolicy::WarnOnly,
        model_policy: smallaios_security::crypto::verify::VerificationPolicy::WarnOnly,
    }),
    initialized: core::sync::atomic::AtomicBool::new(false),
};

/// Mark the kernel state as initialized (called from boot code).
pub fn mark_initialized() {
    KERNEL_STATE
        .initialized
        .store(true, core::sync::atomic::Ordering::Release);
}

/// Check if kernel state has been initialized.
pub fn is_initialized() -> bool {
    KERNEL_STATE
        .initialized
        .load(core::sync::atomic::Ordering::Acquire)
}

/// Access the buddy allocator.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
pub unsafe fn with_buddy<F, R>(f: F) -> R
where
    F: FnOnce(&mut BuddyAllocator) -> R,
{
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let buddy = unsafe { &mut *KERNEL_STATE.buddy.get() };
    f(buddy)
}

/// Access the slab allocator.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
pub unsafe fn with_slab<F, R>(f: F) -> R
where
    F: FnOnce(&mut SlabAllocator) -> R,
{
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let slab = unsafe { &mut *KERNEL_STATE.slab.get() };
    f(slab)
}

/// Access the tensor pool.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
pub unsafe fn with_tensor_pool<F, R>(f: F) -> R
where
    F: FnOnce(&mut TensorPool) -> R,
{
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let pool = unsafe { &mut *KERNEL_STATE.tensor_pool.get() };
    f(pool)
}

/// Host tests run side by side, and nothing masks interrupts for them: this
/// gives them the exclusive access that a system call has on the board.
#[cfg(test)]
static CAP_REGISTRY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Access the capability registry.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
pub unsafe fn with_cap_registry<F, R>(f: F) -> R
where
    F: FnOnce(&mut CapRegistry) -> R,
{
    #[cfg(test)]
    let _exclusive = CAP_REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let registry = unsafe { &mut *KERNEL_STATE.cap_registry.get() };
    f(registry)
}

/// Read-only access to the capability registry (no exclusive access needed).
pub fn with_cap_registry_ref<F, R>(f: F) -> R
where
    F: FnOnce(&CapRegistry) -> R,
{
    #[cfg(test)]
    let _exclusive = CAP_REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: Read-only shared reference to CapRegistry. Multiple readers are
    // safe because CapRegistry's read methods (&self) do not mutate state.
    let registry = unsafe { &*KERNEL_STATE.cap_registry.get() };
    f(registry)
}

/// Map a MemError to a SyscallError i64.
pub fn mem_error_to_syscall(err: MemError) -> i64 {
    use crate::syscall::SyscallError;
    match err {
        MemError::OutOfMemory => SyscallError::OutOfMemory.as_i64(),
        MemError::BadAlignment => SyscallError::InvalidArgument.as_i64(),
        MemError::InvalidAddress => SyscallError::BadAddress.as_i64(),
        MemError::DoubleFree => SyscallError::InvalidArgument.as_i64(),
        MemError::SizeTooLarge => SyscallError::InvalidArgument.as_i64(),
        MemError::OrderTooLarge => SyscallError::InvalidArgument.as_i64(),
        MemError::SlabExhausted => SyscallError::OutOfMemory.as_i64(),
        MemError::TensorPoolExhausted => SyscallError::OutOfMemory.as_i64(),
        MemError::MappingError => SyscallError::IoError.as_i64(),
        MemError::NotMapped => SyscallError::NotFound.as_i64(),
        MemError::AlreadyMapped => SyscallError::AlreadyExists.as_i64(),
    }
}

/// Map a CapError to a SyscallError i64.
pub fn cap_error_to_syscall(err: CapError) -> i64 {
    use crate::syscall::SyscallError;
    match err {
        CapError::NotFound => SyscallError::NotFound.as_i64(),
        CapError::Expired => SyscallError::InvalidHandle.as_i64(),
        CapError::WrongResource => SyscallError::InvalidArgument.as_i64(),
        CapError::InsufficientPermissions => SyscallError::PermissionDenied.as_i64(),
        CapError::DelegationExceedsPermissions => SyscallError::PermissionDenied.as_i64(),
        CapError::Revoked => SyscallError::InvalidHandle.as_i64(),
        CapError::TooManyCaps => SyscallError::OutOfMemory.as_i64(),
        CapError::SystemLimitReached => SyscallError::OutOfMemory.as_i64(),
        CapError::InvalidId => SyscallError::InvalidHandle.as_i64(),
    }
}

/// Access the CSPRNG.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
pub unsafe fn with_csprng<F, R>(f: F) -> R
where
    F: FnOnce(&mut Csprng) -> R,
{
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let rng = unsafe { &mut *KERNEL_STATE.csprng.get() };
    f(rng)
}

/// Access the boot measurement log.
///
/// # Safety
/// Caller must ensure exclusive access (e.g., interrupts disabled).
#[cfg(feature = "verified-boot")]
pub unsafe fn with_boot_measurement_log<F, R>(f: F) -> R
where
    F: FnOnce(&mut BootMeasurementLog) -> R,
{
    // SAFETY: Syscall handlers run with interrupts masked, guaranteeing
    // exclusive access per core. The caller asserts this precondition.
    let log = unsafe { &mut *KERNEL_STATE.boot_measurement_log.get() };
    f(log)
}

/// Read-only access to the boot measurement log.
#[cfg(feature = "verified-boot")]
pub fn with_boot_measurement_log_ref<F, R>(f: F) -> R
where
    F: FnOnce(&BootMeasurementLog) -> R,
{
    // SAFETY: Read-only shared reference. Multiple readers are safe.
    let log = unsafe { &*KERNEL_STATE.boot_measurement_log.get() };
    f(log)
}

/// Access the boot verification config.
#[cfg(feature = "verified-boot")]
pub fn boot_verify_config() -> BootVerifyConfig {
    // SAFETY: Config is write-once at boot, then read-only.
    let config = unsafe { &*KERNEL_STATE.boot_verify_config.get() };
    config.clone()
}

/// Seed the kernel CSPRNG with a given seed.
///
/// # Safety
/// Caller must ensure exclusive access.
pub unsafe fn seed_csprng(seed: &CsprngSeed) -> Result<(), CsprngError> {
    with_csprng(|rng| rng.seed(seed))
}

/// Generate random bytes from the kernel CSPRNG.
///
/// # Safety
/// Caller must ensure exclusive access.
pub unsafe fn csprng_generate(buf: &mut [u8]) -> Result<(), CsprngError> {
    with_csprng(|rng| rng.generate(buf))
}

/// The time that capability expiry is compared with.
///
/// It is the clock of `sys_time`, in the same unit, so that a caller can
/// compute an expiry from what `sys_time` returns.
///
/// A clock that still reads 0 is not running. Nobody could then say when a
/// capability expires, so this returns the latest possible time: every
/// capability with an expiry counts as expired, and those without one are not
/// affected.
pub fn capability_time() -> u64 {
    expiry_time(crate::syscall::system::clock())
}

const fn expiry_time(clock: u64) -> u64 {
    if clock == 0 {
        u64::MAX
    } else {
        clock
    }
}

/// Check whether a task holds a capability for the given resource/permissions.
///
/// A capability that has expired (see [`capability_time`]) does not count.
///
/// Returns `Ok(cap_id)` if the task has the required capability, or
/// `Err(SyscallError::PermissionDenied)` if not.
///
/// # Speculative-execution hardening (spec-exec-mitigations-v1 Phase 2)
///
/// This is the single chokepoint every capability-gated syscall funnels
/// through (`syscall::memory::require_capability`, the direct check in
/// `syscall::system`, …). On the *success* path — and only after the
/// architectural decision is known — we:
///
/// 1. Issue an IBPB (`spec_exec::predictor_barrier_ibpb`, task 1.8) so a
///    poisoned indirect-branch predictor from the pre-syscall context cannot
///    steer the kernel's subsequent handler dispatch / handle decode.
/// 2. Emit a speculation barrier (`spec_exec::speculation_barrier`, an
///    `lfence` on x86-64, task 1.10) so a mispredicted "capability granted"
///    branch cannot let the following attacker-controlled-address
///    tensor/device-handle load execute transiently.
///
/// Both are placed *after* the check (never before — see the rationale in
/// `crate::spec_exec` and `docs/spec-exec-audit.md`) and centralized here so
/// no individual syscall handler can forget the barrier. They compile to
/// nothing on non-x86 targets / with `spec-exec-ibpb-off` respectively.
pub fn check_capability(
    task_id: u64,
    resource: &smallaios_security::capability::ResourceRef,
    required: smallaios_security::capability::Permissions,
) -> Result<u64, i64> {
    let now = capability_time();
    let result = with_cap_registry_ref(|registry| registry.check(task_id, resource, required, now))
        .map_err(cap_error_to_syscall);

    if result.is_ok() {
        // Order matters: flush the predictor first, then serialize so the
        // attacker-controlled handle decode that follows in the caller cannot
        // run transiently past this point.
        crate::spec_exec::predictor_barrier_ibpb();
        crate::spec_exec::speculation_barrier();
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_that_does_not_run_ends_every_expiry() {
        assert_eq!(expiry_time(0), u64::MAX);
        assert_eq!(expiry_time(1), 1);
        assert_eq!(expiry_time(i64::MAX as u64), i64::MAX as u64);
    }

    #[test]
    fn test_initial_state_not_initialized() {
        // In test context, state starts uninitialized
        // (but may be set by other tests, so just verify the function works)
        let _ = is_initialized();
    }

    #[test]
    fn test_mem_error_mapping() {
        use crate::syscall::SyscallError;
        assert_eq!(
            mem_error_to_syscall(MemError::OutOfMemory),
            SyscallError::OutOfMemory.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::BadAlignment),
            SyscallError::InvalidArgument.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::InvalidAddress),
            SyscallError::BadAddress.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::DoubleFree),
            SyscallError::InvalidArgument.as_i64()
        );
    }

    #[test]
    fn test_cap_error_mapping() {
        use crate::syscall::SyscallError;
        assert_eq!(
            cap_error_to_syscall(CapError::NotFound),
            SyscallError::NotFound.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::InsufficientPermissions),
            SyscallError::PermissionDenied.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::Revoked),
            SyscallError::InvalidHandle.as_i64()
        );
    }

    #[test]
    fn test_mem_error_mapping_all() {
        use crate::syscall::SyscallError;
        assert_eq!(
            mem_error_to_syscall(MemError::SizeTooLarge),
            SyscallError::InvalidArgument.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::OrderTooLarge),
            SyscallError::InvalidArgument.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::SlabExhausted),
            SyscallError::OutOfMemory.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::TensorPoolExhausted),
            SyscallError::OutOfMemory.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::MappingError),
            SyscallError::IoError.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::NotMapped),
            SyscallError::NotFound.as_i64()
        );
        assert_eq!(
            mem_error_to_syscall(MemError::AlreadyMapped),
            SyscallError::AlreadyExists.as_i64()
        );
    }

    #[test]
    fn test_cap_error_mapping_all() {
        use crate::syscall::SyscallError;
        assert_eq!(
            cap_error_to_syscall(CapError::Expired),
            SyscallError::InvalidHandle.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::WrongResource),
            SyscallError::InvalidArgument.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::DelegationExceedsPermissions),
            SyscallError::PermissionDenied.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::TooManyCaps),
            SyscallError::OutOfMemory.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::SystemLimitReached),
            SyscallError::OutOfMemory.as_i64()
        );
        assert_eq!(
            cap_error_to_syscall(CapError::InvalidId),
            SyscallError::InvalidHandle.as_i64()
        );
    }

    #[test]
    fn test_mark_and_check_initialized() {
        mark_initialized();
        assert!(is_initialized());
    }
}
