//! Host integration test: real Rust `Vec`, `String` and `Box` values must use
//! the Aegis free-list heap through a global allocator, and dropping them must
//! return the heap to its starting state.
//!
//! This test uses `harness = false` so no test-harness allocations happen
//! before the heap is initialized. Allocations made before `init` fall back to
//! the system allocator; allocations inside the static arena go to the Aegis
//! heap.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use kernel::heap::{Heap, HeapStats};
use std::alloc::System;

#[repr(align(16))]
struct Arena([u8; 1 << 20]);

static mut ARENA: Arena = Arena([0; 1 << 20]);

struct TestAlloc {
    heap: UnsafeCell<Heap>,
    lock: AtomicBool,
    ready: AtomicBool,
}

unsafe impl Sync for TestAlloc {}

impl TestAlloc {
    fn lock(&self) {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn unlock(&self) {
        self.lock.store(false, Ordering::Release);
    }

    fn stats(&self) -> HeapStats {
        self.lock();
        let stats = unsafe { (*self.heap.get()).stats() };
        self.unlock();
        stats
    }
}

unsafe impl GlobalAlloc for TestAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !self.ready.load(Ordering::Acquire) {
            return unsafe { System.alloc(layout) };
        }
        self.lock();
        let pointer = unsafe { (*self.heap.get()).alloc(layout) };
        self.unlock();
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let arena_start = core::ptr::addr_of!(ARENA) as usize;
        let arena_end = arena_start + core::mem::size_of::<Arena>();
        let address = pointer as usize;
        if address >= arena_start && address < arena_end {
            self.lock();
            unsafe {
                (*self.heap.get()).free(pointer);
            }
            self.unlock();
        } else {
            unsafe { System.dealloc(pointer, layout) };
        }
    }
}

#[global_allocator]
static GLOBAL: TestAlloc = TestAlloc {
    heap: UnsafeCell::new(Heap::new()),
    lock: AtomicBool::new(false),
    ready: AtomicBool::new(false),
};

fn init_heap() {
    let arena = unsafe { &mut *core::ptr::addr_of_mut!(ARENA) };
    let heap = unsafe { &mut *GLOBAL.heap.get() };
    heap.init(arena.0.as_mut_ptr(), arena.0.len())
        .expect("heap init failed");
    GLOBAL.ready.store(true, Ordering::Release);
}

fn main() {
    init_heap();
    let before = GLOBAL.stats();
    assert_eq!(before.used_bytes, 0, "fresh heap should be empty");

    let peak;
    {
        let mut numbers: Vec<u64> = Vec::new();
        for value in 0..2000u64 {
            numbers.push(value);
        }
        assert_eq!(numbers.len(), 2000);
        assert_eq!(numbers.iter().sum::<u64>(), 1999 * 2000 / 2);

        let mut text = String::from("Aegis");
        for _ in 0..200 {
            text.push_str(" heap");
        }
        assert!(text.starts_with("Aegis heap"));
        assert_eq!(text.len(), 5 + 200 * 5);

        let boxed = Box::new([0x5au8; 512]);
        assert_eq!(boxed[0], 0x5a);
        assert_eq!(boxed[511], 0x5a);

        let during = GLOBAL.stats();
        assert!(
            during.used_bytes > before.used_bytes,
            "Vec/String/Box did not use the Aegis heap"
        );
        assert!(
            during.allocations > before.allocations,
            "no heap allocations were recorded"
        );
        peak = during.used_bytes;
    }

    let after = GLOBAL.stats();
    assert_eq!(
        after.used_bytes, before.used_bytes,
        "dropping Vec/String/Box did not return used bytes to the baseline"
    );
    assert!(after.frees > before.frees, "no frees were recorded");
    assert!(peak > before.used_bytes);

    // Allocate again to prove the freed space is reusable.
    {
        let mut bytes: Vec<u8> = Vec::with_capacity(4096);
        bytes.extend(core::iter::repeat_n(7u8, 4096));
        assert_eq!(bytes[4095], 7);
        let during = GLOBAL.stats();
        assert!(during.used_bytes > before.used_bytes);
    }
    let after_reuse = GLOBAL.stats();
    assert_eq!(after_reuse.used_bytes, before.used_bytes);

    println!(
        "heap_alloc: Vec, String and Box used the Aegis heap; peak {} bytes; freed memory returned to baseline",
        peak
    );
}
