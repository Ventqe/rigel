//! Kernel heap: maps 8 MiB of real frames and installs the global allocator.
//!
//! The allocator itself lives in `kernel::heap` and is host-testable. This
//! module maps the heap region with the kernel's own page tables, initializes
//! the allocator there, and wires it into Rust's `alloc` crate.

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicU64, Ordering};

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use kernel::heap::{Heap, HeapStats};

use crate::sync::SpinLock;
use crate::vmm;

/// Virtual base of the kernel heap.
pub const HEAP_START: u64 = 0x0000_7000_0000_0000;
/// Size of the kernel heap in bytes.
pub const HEAP_SIZE: usize = 8 * 1024 * 1024;

static HEAP: SpinLock<Heap> = SpinLock::new(Heap::new());
static MAPPED_PAGES: AtomicU64 = AtomicU64::new(0);

struct KernelAllocator;

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP.lock().alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, _layout: Layout) {
        HEAP.lock().free(pointer);
    }
}

/// Result of the boot-time heap self-test.
pub struct HeapSelfTest;

/// Maps the heap region, initializes the allocator, and runs a self-test.
pub fn init() -> Result<HeapSelfTest, &'static str> {
    let pages = vmm::map_heap_region(HEAP_START, HEAP_SIZE)?;
    MAPPED_PAGES.store(pages, Ordering::Release);

    {
        let mut heap = HEAP.lock();
        heap.init(HEAP_START as *mut u8, HEAP_SIZE)?;
    }

    self_test()
}

/// Allocates a `Vec`, a `String` and a `Box`, checks them, drops them, and
/// verifies that the heap returns to its starting used-byte count.
pub fn self_test() -> Result<HeapSelfTest, &'static str> {
    let before = stats();
    {
        let mut values: Vec<u64> = Vec::new();
        for value in 0..128u64 {
            values.push(value);
        }
        if values.len() != 128 || values[127] != 127 {
            return Err("Vec contents did not survive allocation");
        }

        let mut text = String::from("Aegis");
        text.push_str(" heap");
        if text != "Aegis heap" {
            return Err("String contents did not survive allocation");
        }

        let boxed = Box::new(0x4145_4749_0000_0002u64);
        if *boxed != 0x4145_4749_0000_0002 {
            return Err("Box contents did not survive allocation");
        }
    }

    let after = stats();
    if after.used_bytes != before.used_bytes {
        return Err("heap self-test did not return used bytes to the starting value");
    }
    if after.allocations <= before.allocations || after.frees <= before.frees {
        return Err("heap self-test did not record allocations and frees");
    }
    Ok(HeapSelfTest)
}

/// Returns a snapshot of the kernel heap statistics.
pub fn stats() -> HeapStats {
    HEAP.lock().stats()
}

/// Returns the number of 4 KiB pages mapped for the heap.
pub fn mapped_pages() -> u64 {
    MAPPED_PAGES.load(Ordering::Acquire)
}
