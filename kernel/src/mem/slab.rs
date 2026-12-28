// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Slab allocator — sub-page kernel object allocation.
//!
//! Size classes: 16, 32, 64, 128, 256, 512, 1024, 2048 bytes.
//! Each slab is one 4 KiB page. Objects are allocated from a free-list
//! within the slab. When a slab is exhausted, a new page is requested
//! from the buddy allocator.
//!
//! The slab header is stored at the beginning of the page, with objects
//! occupying the remainder. Free objects form a linked list via their
//! first 8 bytes (pointer to next free object). The slabs of a class that
//! have a free object form a list as well, through their headers, so both
//! allocating and freeing take the same short time however many there are.

use super::{MemError, PhysAddr, PAGE_SIZE_4K};

/// Size classes supported by the slab allocator.
pub const SIZE_CLASSES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];

/// Number of size classes.
const NUM_CLASSES: usize = SIZE_CLASSES.len();

/// Marks a page as a slab, so that a pointer from elsewhere is not taken for
/// one of ours. Mixed with the page's address.
const SLAB_MAGIC: usize = 0x51AB_0000_0000_0051;

/// Find the size class index for a given allocation size.
/// Returns None if the size exceeds the largest class.
pub fn size_class_index(size: usize) -> Option<usize> {
    for (i, &class_size) in SIZE_CLASSES.iter().enumerate() {
        if size <= class_size {
            return Some(i);
        }
    }
    None
}

/// Header stored at the beginning of each slab page.
#[repr(C)]
struct SlabHeader {
    /// First free object in this slab, or 0.
    free_list: usize,
    /// Next slab of this class with a free object, or 0.
    next: usize,
    /// [`SLAB_MAGIC`] and the address of this page.
    magic: usize,
    /// Number of allocated objects.
    allocated: u16,
    /// Object size for this slab.
    obj_size: u16,
}

/// The slabs of one object size.
struct SlabClass {
    /// First slab with a free object, or 0.
    partial: usize,
    /// Object size for this class.
    obj_size: usize,
}

impl SlabClass {
    const fn new(obj_size: usize) -> Self {
        Self {
            partial: 0,
            obj_size,
        }
    }

    /// Where the first object of a page is: after the header, aligned to the
    /// object size.
    const fn data_start(&self) -> usize {
        core::mem::size_of::<SlabHeader>().next_multiple_of(self.obj_size)
    }

    /// Initialize a new slab page.
    ///
    /// # Safety
    /// `page_addr` must point to a valid, writable 4 KiB page.
    unsafe fn init_slab(&mut self, page_addr: PhysAddr) {
        let page = page_addr.as_usize();
        let data_start = self.data_start();
        let capacity = (PAGE_SIZE_4K - data_start) / self.obj_size;

        // Each free object's first 8 bytes hold the address of the next.
        let mut free_list = 0;
        for i in (0..capacity).rev() {
            let object = page + data_start + i * self.obj_size;
            (object as *mut usize).write(free_list);
            free_list = object;
        }
        (page as *mut SlabHeader).write(SlabHeader {
            free_list,
            next: self.partial,
            magic: SLAB_MAGIC ^ page,
            allocated: 0,
            obj_size: self.obj_size as u16,
        });
        self.partial = page;
    }

    /// Allocate an object from this size class.
    ///
    /// # Safety
    /// Slab pages must be valid and writable.
    unsafe fn allocate(&mut self) -> Option<*mut u8> {
        if self.partial == 0 {
            return None;
        }
        let header = &mut *(self.partial as *mut SlabHeader);
        let object = header.free_list;
        header.free_list = (object as *const usize).read();
        header.allocated += 1;
        if header.free_list == 0 {
            // Full: `free` puts it back.
            self.partial = header.next;
        }
        Some(object as *mut u8)
    }

    /// Free an object back to its slab.
    ///
    /// # Safety
    /// `ptr` must point to a previously allocated object within a slab page.
    unsafe fn free(&mut self, ptr: *mut u8) -> Result<(), MemError> {
        let object = ptr as usize;
        let page = object & !(PAGE_SIZE_4K - 1);
        let in_page = object - page;
        if page == 0 || in_page < self.data_start() || !in_page.is_multiple_of(self.obj_size) {
            return Err(MemError::InvalidAddress);
        }
        let header = &mut *(page as *mut SlabHeader);
        if header.magic != SLAB_MAGIC ^ page || usize::from(header.obj_size) != self.obj_size {
            return Err(MemError::InvalidAddress);
        }
        if header.allocated == 0 {
            return Err(MemError::DoubleFree);
        }
        if header.free_list == 0 {
            header.next = self.partial;
            self.partial = page;
        }
        (object as *mut usize).write(header.free_list);
        header.free_list = object;
        header.allocated -= 1;
        Ok(())
    }
}

/// Slab allocator with multiple size classes.
pub struct SlabAllocator {
    classes: [SlabClass; NUM_CLASSES],
}

impl Default for SlabAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl SlabAllocator {
    /// Create a new slab allocator (all classes empty).
    pub const fn new() -> Self {
        Self {
            classes: [
                SlabClass::new(16),
                SlabClass::new(32),
                SlabClass::new(64),
                SlabClass::new(128),
                SlabClass::new(256),
                SlabClass::new(512),
                SlabClass::new(1024),
                SlabClass::new(2048),
            ],
        }
    }

    /// Add a new slab page for a given size class.
    ///
    /// # Safety
    /// `page_addr` must point to a valid 4 KiB page from the buddy allocator.
    pub unsafe fn add_slab_page(&mut self, class_idx: usize, page_addr: PhysAddr) -> bool {
        if class_idx >= NUM_CLASSES {
            return false;
        }
        self.classes[class_idx].init_slab(page_addr);
        true
    }

    /// Allocate an object of at least `size` bytes.
    ///
    /// # Safety
    /// The caller must ensure that slab pages are valid memory.
    pub unsafe fn allocate(&mut self, size: usize) -> Result<*mut u8, MemError> {
        let class_idx = size_class_index(size).ok_or(MemError::SizeTooLarge)?;
        self.classes[class_idx]
            .allocate()
            .ok_or(MemError::SlabExhausted)
    }

    /// Free a previously allocated object.
    ///
    /// # Safety
    /// `ptr` must be a valid pointer from a previous `allocate` call.
    /// `size` must be the original requested size (to determine size class).
    pub unsafe fn free(&mut self, ptr: *mut u8, size: usize) -> Result<(), MemError> {
        let class_idx = size_class_index(size).ok_or(MemError::SizeTooLarge)?;
        self.classes[class_idx].free(ptr)
    }

    /// Get the actual allocation size for a requested size.
    pub fn actual_size(size: usize) -> Option<usize> {
        size_class_index(size).map(|i| SIZE_CLASSES[i])
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::vec;

    /// Allocate a page-aligned buffer for slab tests.
    fn page_aligned_buffer() -> alloc::vec::Vec<u8> {
        // Allocate 2 pages so we can find a page-aligned region within
        let buf = vec![0u8; PAGE_SIZE_4K * 2];
        buf
    }

    /// Get a page-aligned address within a buffer.
    fn page_aligned_addr(buf: &mut [u8]) -> PhysAddr {
        let ptr = buf.as_mut_ptr() as usize;
        let aligned = (ptr + PAGE_SIZE_4K - 1) & !(PAGE_SIZE_4K - 1);
        PhysAddr::new(aligned)
    }

    #[test]
    fn test_size_class_index() {
        assert_eq!(size_class_index(1), Some(0)); // 16
        assert_eq!(size_class_index(16), Some(0)); // 16
        assert_eq!(size_class_index(17), Some(1)); // 32
        assert_eq!(size_class_index(256), Some(4)); // 256
        assert_eq!(size_class_index(2048), Some(7)); // 2048
        assert_eq!(size_class_index(2049), None); // too large
    }

    #[test]
    fn test_actual_size() {
        assert_eq!(SlabAllocator::actual_size(1), Some(16));
        assert_eq!(SlabAllocator::actual_size(100), Some(128));
        assert_eq!(SlabAllocator::actual_size(3000), None);
    }

    #[test]
    fn test_slab_alloc_free() {
        // Create a page-aligned buffer (slab free uses page_base masking)
        let mut buf = page_aligned_buffer();
        let page_addr = page_aligned_addr(&mut buf);

        let mut slab = SlabAllocator::new();
        unsafe {
            assert!(slab.add_slab_page(0, page_addr)); // 16-byte class

            // Allocate several objects
            let a = slab.allocate(16).unwrap();
            let b = slab.allocate(16).unwrap();
            assert_ne!(a, b);

            // Free and re-allocate
            slab.free(a, 16).unwrap();
            let c = slab.allocate(16).unwrap();
            assert_eq!(c, a); // Should reuse freed slot
        }
    }

    #[test]
    fn test_slab_exhaustion() {
        let mut buf = page_aligned_buffer();
        let page_addr = page_aligned_addr(&mut buf);

        let mut slab = SlabAllocator::new();
        unsafe {
            slab.add_slab_page(7, page_addr); // 2048-byte class: only 1 object per page

            // Should get at least 1 allocation
            let _a = slab.allocate(2048).unwrap();
            // Eventually should exhaust
            let result = slab.allocate(2048);
            assert_eq!(result, Err(MemError::SlabExhausted));
        }
    }

    /// More slabs than the fixed table there once was: every object is found
    /// again, and a slab that was full is used again.
    #[test]
    fn many_slabs() {
        let pages = if cfg!(miri) { 4 } else { 1000 };
        let mut buf = vec![0u8; PAGE_SIZE_4K * (pages + 1)];
        let first = page_aligned_addr(&mut buf).as_usize();
        let mut slab = SlabAllocator::new();
        let mut objects = alloc::collections::BTreeSet::new();
        unsafe {
            for page in 0..pages {
                assert!(slab.add_slab_page(3, PhysAddr::new(first + page * PAGE_SIZE_4K)));
                while let Ok(object) = slab.allocate(100) {
                    assert!((object as usize).is_multiple_of(128));
                    core::ptr::write_bytes(object, 0xA5, 128);
                    assert!(objects.insert(object as usize), "handed out twice");
                }
            }
            assert_eq!(objects.len(), pages * 31);
            for &object in &objects {
                slab.free(object as *mut u8, 100).unwrap();
            }
            for _ in 0..objects.len() {
                assert!(objects.contains(&(slab.allocate(100).unwrap() as usize)));
            }
            assert_eq!(slab.allocate(100), Err(MemError::SlabExhausted));
        }
    }

    #[test]
    fn free_refuses_what_is_no_object() {
        let mut buf = page_aligned_buffer();
        let page = page_aligned_addr(&mut buf);
        let mut slab = SlabAllocator::new();
        unsafe {
            slab.add_slab_page(2, page);
            let object = slab.allocate(64).unwrap();
            for (address, size) in [
                (object as usize + 8, 64),
                (object as usize, 32),
                (page.as_usize(), 64),
            ] {
                assert_eq!(
                    slab.free(address as *mut u8, size),
                    Err(MemError::InvalidAddress)
                );
            }
            slab.free(object, 64).unwrap();
            assert_eq!(slab.free(object, 64), Err(MemError::DoubleFree));
        }
    }
}

// ─── Kani Proofs ────────────────────────────────────────────────────────────

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// Prove: size_class_index never panics for any input.
    #[kani::proof]
    fn slab_size_class_no_panic() {
        let size: usize = kani::any();
        kani::assume(size <= 8192);
        let _ = size_class_index(size);
    }

    /// Prove: size_class_index returns correct class for valid sizes.
    #[kani::proof]
    fn slab_size_class_correct() {
        let size: usize = kani::any();
        kani::assume(size > 0 && size <= 2048);
        let idx = size_class_index(size).unwrap();
        assert!(SIZE_CLASSES[idx] >= size);
        if idx > 0 {
            assert!(SIZE_CLASSES[idx - 1] < size);
        }
    }

    /// Prove: actual_size never panics for any input.
    #[kani::proof]
    fn slab_actual_size_no_panic() {
        let size: usize = kani::any();
        kani::assume(size <= 8192);
        let _ = SlabAllocator::actual_size(size);
    }
}
