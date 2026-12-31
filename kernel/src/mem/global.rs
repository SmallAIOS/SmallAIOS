// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Global allocator — implements Rust's `GlobalAlloc` trait.
//!
//! Routes allocations through the slab allocator (for objects <= 2048 bytes)
//! or the buddy allocator (for page-sized and larger allocations).
//!
//! This enables `alloc::vec::Vec`, `alloc::boxed::Box`, and other
//! standard library heap types throughout the kernel.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering::Relaxed};

use super::buddy::{BuddyAllocator, MAX_TRACKED_BYTES};
use super::slab::{self, SlabAllocator};
use super::PhysAddr;
use super::PAGE_SIZE_4K;

/// Asked before the heap is used, if set: whether the caller is one that must
/// not use it.
static FORBIDDEN: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// The heap has no lock: it belongs to the core that runs the system. From
/// now on `check` is asked before every use of it, and a caller for which it
/// says yes panics before anything of the heap is read or changed. `None`:
/// nobody is asked any more.
///
/// A machine with cores that only compute gives a check here that knows them,
/// before it starts the first one. `check` must be safe to call from any
/// core, and must not use the heap.
pub fn forbid_where(check: Option<fn() -> bool>) {
    let check = check.map_or(ptr::null_mut(), |check| check as *mut ());
    FORBIDDEN.store(check, Relaxed);
}

/// Panics if the caller must not use the heap. One load if nobody is asked.
#[inline]
fn refuse_the_forbidden() {
    let check = FORBIDDEN.load(Relaxed);
    if check.is_null() {
        return;
    }
    // SAFETY: not null, so it is a `fn() -> bool` that `forbid_where` stored
    // as a pointer; a function pointer and a data pointer have one size on
    // every target of this kernel.
    let check = unsafe { core::mem::transmute::<*mut (), fn() -> bool>(check) };
    if check() {
        panic!("the heap was used where it is forbidden");
    }
}

/// The global kernel allocator.
///
/// Thread safety: In the unikernel model, we use cooperative scheduling
/// with no preemption during allocation. Interrupts should be disabled
/// or allocations should not occur in interrupt context.
pub struct KernelAllocator {
    inner: UnsafeCell<KernelAllocatorInner>,
}

struct KernelAllocatorInner {
    buddy: BuddyAllocator,
    slab: SlabAllocator,
    initialized: bool,
}

// SAFETY: SmallAIOS is a unikernel with cooperative scheduling.
// Allocations are not preempted. The caller must ensure no concurrent
// access from interrupt handlers.
unsafe impl Sync for KernelAllocator {}

impl Default for KernelAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelAllocator {
    /// Create a new uninitialized global allocator.
    pub const fn new() -> Self {
        Self {
            inner: UnsafeCell::new(KernelAllocatorInner {
                buddy: BuddyAllocator::new(),
                slab: SlabAllocator::new(),
                initialized: false,
            }),
        }
    }

    /// Initialize the allocator with a physical memory region. Uses its first
    /// [`MAX_TRACKED_BYTES`] if it is larger, and returns how many it uses.
    ///
    /// # Safety
    /// Must be called exactly once during early boot, before any allocations.
    /// `base` and `size` must describe a valid, usable memory region.
    pub unsafe fn init(&self, base: PhysAddr, size: usize) -> usize {
        let size = size.min(MAX_TRACKED_BYTES as usize);
        let inner = &mut *self.inner.get();
        inner.buddy.init(base, size);
        inner.buddy.add_free_region(base, size);

        // Pre-allocate slab pages for commonly used size classes
        for class_idx in 0..slab::SIZE_CLASSES.len() {
            if let Ok(page) = inner.buddy.allocate_page() {
                inner.slab.add_slab_page(class_idx, page);
            }
        }

        inner.initialized = true;
        size
    }

    /// Get the buddy allocator for direct page allocations.
    ///
    /// # Safety
    /// Caller must ensure exclusive access (no concurrent allocations).
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn buddy(&self) -> &mut BuddyAllocator {
        &mut (*self.inner.get()).buddy
    }

    /// Get the slab allocator for sub-page allocations.
    ///
    /// # Safety
    /// Caller must ensure exclusive access.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn slab(&self) -> &mut SlabAllocator {
        &mut (*self.inner.get()).slab
    }

    /// Check if the allocator has been initialized.
    pub fn is_initialized(&self) -> bool {
        unsafe { (*self.inner.get()).initialized }
    }
}

/// Attempt a slab allocation for the given size, growing the slab from the buddy
/// allocator if the initial allocation fails.
///
/// # Safety
/// `inner` must be a valid, exclusively-accessed `KernelAllocatorInner`.
unsafe fn try_slab_alloc(inner: &mut KernelAllocatorInner, size: usize) -> Option<*mut u8> {
    if let Ok(ptr) = inner.slab.allocate(size) {
        return Some(ptr);
    }

    // Try to grow the slab by allocating a new page from buddy
    let class_idx = slab::size_class_index(size)?;
    let page = inner.buddy.allocate_page().ok()?;
    if !inner.slab.add_slab_page(class_idx, page) {
        return None;
    }
    inner.slab.allocate(size).ok()
}

/// Attempt a buddy allocation for the given size and alignment.
///
/// # Safety
/// `inner` must be a valid, exclusively-accessed `KernelAllocatorInner`.
unsafe fn try_buddy_alloc(inner: &mut KernelAllocatorInner, size: usize, align: usize) -> *mut u8 {
    let alloc_size = if align > PAGE_SIZE_4K {
        // Need extra pages for alignment
        size + align
    } else {
        size
    };

    let pages_needed = alloc_size.div_ceil(PAGE_SIZE_4K);
    let order = pages_needed.next_power_of_two().trailing_zeros() as usize;

    match inner.buddy.allocate(order) {
        Ok(addr) => {
            let ptr = addr.as_usize() as *mut u8;
            if align > PAGE_SIZE_4K {
                // Align within the allocation
                let aligned = ((ptr as usize) + align - 1) & !(align - 1);
                aligned as *mut u8
            } else {
                ptr
            }
        }
        Err(_) => ptr::null_mut(),
    }
}

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        refuse_the_forbidden();
        let inner = &mut *self.inner.get();
        if !inner.initialized {
            return ptr::null_mut();
        }

        let size = layout.size();
        let align = layout.align();

        // For small allocations that fit in slab classes, use slab allocator.
        // Slab guarantees at least 16-byte alignment which covers most cases.
        if size <= 2048 && align <= size.max(16) {
            // No memory from elsewhere if that fails: `dealloc` tells the two
            // apart by size alone.
            return try_slab_alloc(inner, size).unwrap_or_default(); // null
        }

        // For large allocations or high-alignment requests, use buddy allocator.
        try_buddy_alloc(inner, size, align)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        refuse_the_forbidden();
        let inner = &mut *self.inner.get();
        if !inner.initialized || ptr.is_null() {
            return;
        }

        let size = layout.size();
        let align = layout.align();

        // Slab-sized allocations
        if size <= 2048 && align <= size.max(16) {
            let _ = inner.slab.free(ptr, size);
            return;
        }

        // Buddy allocations — determine the order from the size
        let alloc_size = if align > PAGE_SIZE_4K {
            size + align
        } else {
            size
        };
        let pages_needed = alloc_size.div_ceil(PAGE_SIZE_4K);
        let order = pages_needed.next_power_of_two().trailing_zeros() as usize;

        // An over-aligned object starts somewhere inside its block. Blocks
        // are aligned to their own size, counted from the start of the heap.
        let base = inner.buddy.base().as_usize();
        let block = PAGE_SIZE_4K << order;
        let buddy_addr = PhysAddr::new(base + (ptr as usize - base) / block * block);

        let _ = inner.buddy.free(buddy_addr, order);
    }
}

/// The global allocator instance.
/// Only active in non-test builds and when the crate is the root binary
/// (i.e. not used as a library dependency). Dependent crates should enable
/// the `no-global-alloc` feature so their test binaries use the host
/// system allocator instead of the (uninitialized) kernel allocator.
///
/// Also disabled under Miri: integration-test binaries (and dependent
/// crates tested without `no-global-alloc`) compile this crate without
/// `cfg(test)`, so the uninitialized kernel allocator would otherwise
/// become the test harness's global allocator and fail its very first
/// allocation. Under Miri the host interpreter's allocator is used.
#[cfg(not(any(test, miri, feature = "no-global-alloc")))]
#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator::new();

#[cfg(not(any(test, miri, feature = "no-global-alloc")))]
/// Get a reference to the global allocator.
pub fn global_allocator() -> &'static KernelAllocator {
    &ALLOCATOR
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    extern crate std;
    use super::*;
    use alloc::alloc::{alloc_zeroed, dealloc};
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    /// A heap of `size` bytes that starts on a page but on nothing larger.
    fn with_heap(size: usize, test: impl FnOnce(&KernelAllocator, PhysAddr)) {
        let memory = Layout::from_size_align(size + 65536, 65536).unwrap();
        // SAFETY: freed below, after the last use.
        unsafe {
            let start = alloc_zeroed(memory);
            let base = PhysAddr::new(start as usize + PAGE_SIZE_4K);
            let heap = Box::new(KernelAllocator::new());
            assert_eq!(heap.init(base, size), size.min(MAX_TRACKED_BYTES as usize));
            test(&heap, base);
            dealloc(start, memory);
        }
    }

    std::thread_local! {
        /// Whether this thread stands in for a core that must not use the heap.
        static COMPUTES_ONLY: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }

    #[test]
    fn a_forbidden_caller_panics_before_the_heap_is_touched() {
        with_heap(64 * PAGE_SIZE_4K, |heap, _| unsafe {
            // For all tests of this program at once, so it says no to every
            // thread but the one that asks for a yes.
            forbid_where(Some(|| COMPUTES_ONLY.with(|only| only.get())));
            let (small, large) = (
                Layout::from_size_align(64, 8).unwrap(),
                Layout::from_size_align(3 * PAGE_SIZE_4K, PAGE_SIZE_4K).unwrap(),
            );
            let (a, b) = (heap.alloc(small), heap.alloc(large));
            assert!(!a.is_null() && !b.is_null());
            let free = heap.buddy().free_pages();
            COMPUTES_ONLY.with(|only| only.set(true));
            let refused = |use_it: &dyn Fn()| {
                let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(use_it));
                let message = caught.expect_err("the heap was used");
                assert_eq!(
                    message.downcast_ref::<&str>(),
                    Some(&"the heap was used where it is forbidden")
                );
            };
            refused(&|| {
                let _ = heap.alloc(small);
            });
            refused(&|| {
                let _ = heap.alloc(large);
            });
            refused(&|| heap.dealloc(a, small));
            refused(&|| heap.dealloc(b, large));
            COMPUTES_ONLY.with(|only| only.set(false));
            // Nothing was taken or given back meanwhile.
            assert_eq!(heap.buddy().free_pages(), free);
            heap.dealloc(a, small);
            heap.dealloc(b, large);
            assert!(heap.buddy().free_pages() > free);
        });
    }

    #[test]
    #[cfg_attr(miri, ignore = "hands out every page of the heap")]
    fn uses_no_more_than_it_can_describe() {
        with_heap(
            MAX_TRACKED_BYTES as usize + 8 * PAGE_SIZE_4K,
            |heap, base| unsafe {
                let end = base.as_usize() + MAX_TRACKED_BYTES as usize;
                let page = Layout::from_size_align(PAGE_SIZE_4K, PAGE_SIZE_4K).unwrap();
                let mut pages = 0;
                loop {
                    let p = heap.alloc(page) as usize;
                    if p == 0 {
                        break;
                    }
                    assert!(p >= base.as_usize() && p + PAGE_SIZE_4K <= end);
                    pages += 1;
                }
                assert_eq!(
                    pages,
                    MAX_TRACKED_BYTES as usize / PAGE_SIZE_4K - slab::SIZE_CLASSES.len()
                );
            },
        );
    }

    /// Everything comes back: small objects to their slabs, the rest to the
    /// page allocator, aligned to more than a page or not.
    #[test]
    fn frees_what_it_gave() {
        // Miri tracks every byte of the heap, and takes hours for a large one.
        let (heap, objects) = if cfg!(miri) {
            (256 * 1024, 6)
        } else {
            (MAX_TRACKED_BYTES as usize, 60)
        };
        with_heap(heap, |heap, _| unsafe {
            let sizes = [
                (1, 1),
                (24, 8),
                (2048, 16),
                (5000, 4),
                (4096, 8192),
                (9000, 16384),
            ];
            let round = || {
                let mut given = Vec::new();
                for i in 0..objects {
                    let (size, align) = sizes[i % sizes.len()];
                    let layout = Layout::from_size_align(size, align).unwrap();
                    let p = ptr::NonNull::new(heap.alloc(layout)).expect("no memory left");
                    assert!(p.addr().get().is_multiple_of(align));
                    p.write_bytes(i as u8, size);
                    given.push((p, layout, i as u8));
                }
                for (p, layout, value) in given {
                    assert!(core::slice::from_raw_parts(p.as_ptr(), layout.size())
                        .iter()
                        .all(|&b| b == value));
                    heap.dealloc(p.as_ptr(), layout);
                }
                heap.buddy().free_pages()
            };
            // The first round may leave empty slabs behind, later ones not.
            let after = round();
            for _ in 0..if cfg!(miri) { 1 } else { 20 } {
                assert_eq!(round(), after);
            }
        });
    }
}
