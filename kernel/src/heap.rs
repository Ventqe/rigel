//! A small free-list heap allocator.
//!
//! The allocator works on one contiguous region. Every block starts with a
//! 48-byte header. The payload starts 64 bytes after the block start, so it is
//! 16-byte aligned and there is room for a back-pointer at `payload - 8`.
//! Over-aligned allocations use that back-pointer to find their block header
//! when they are freed.
//!
//! Allocation is first fit. A block is split when the leading or trailing
//! remainder is large enough to hold a free block. Freeing a block coalesces
//! it with free physical neighbours. The code is pure and host-testable.

use core::alloc::Layout;
use core::ptr;

/// Size of a block header in bytes.
pub const HEADER_SIZE: usize = 48;
/// Distance from a block start to its payload for normally aligned blocks.
pub const PAYLOAD_OFFSET: usize = 64;
/// Smallest block we ever create (header + back-pointer slot + 16 bytes).
pub const MIN_BLOCK_SIZE: usize = 80;
/// Alignment of every block start and every block size.
const BLOCK_ALIGN: usize = 16;
const MAGIC: u32 = 0x4145_4749; // "AEGI"

#[repr(C)]
struct BlockHeader {
    /// Total block size in bytes, including this header.
    size: usize,
    /// Size of the previous physical block, or 0 for the first block.
    prev_size: usize,
    /// Next block in the free list (only valid while this block is free).
    next: *mut BlockHeader,
    /// Previous block in the free list (only valid while this block is free).
    prev: *mut BlockHeader,
    /// Requested payload size, for diagnostics.
    requested: usize,
    /// Magic marker used to catch bad back-pointers.
    magic: u32,
    /// True when the block is on the free list.
    free: bool,
    _pad: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<BlockHeader>() == HEADER_SIZE);

/// A snapshot of heap statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapStats {
    pub total_bytes: usize,
    pub used_bytes: usize,
    pub free_bytes: usize,
    pub free_blocks: usize,
    pub largest_free: usize,
    pub allocations: u64,
    pub frees: u64,
}

/// A free-list heap over one contiguous region.
pub struct Heap {
    start: *mut u8,
    size: usize,
    free_head: *mut BlockHeader,
    used_bytes: usize,
    free_bytes: usize,
    free_blocks: usize,
    allocations: u64,
    frees: u64,
}

impl Heap {
    /// Creates an uninitialized heap. Call [`Heap::init`] before allocating.
    pub const fn new() -> Self {
        Self {
            start: ptr::null_mut(),
            size: 0,
            free_head: ptr::null_mut(),
            used_bytes: 0,
            free_bytes: 0,
            free_blocks: 0,
            allocations: 0,
            frees: 0,
        }
    }

    /// Initializes the heap over `[start, start + size)`.
    ///
    /// The start is rounded up to 16 bytes and the size is rounded down to a
    /// multiple of 16. Returns an error if the region is too small.
    pub fn init(&mut self, start: *mut u8, size: usize) -> Result<(), &'static str> {
        if start.is_null() {
            return Err("heap start is null");
        }
        let aligned_start = align_up(start as usize, BLOCK_ALIGN);
        let end = (start as usize).saturating_add(size);
        let aligned_end = align_down(end, BLOCK_ALIGN);
        if aligned_end <= aligned_start {
            return Err("heap region is too small");
        }
        let total = aligned_end - aligned_start;
        if total < MIN_BLOCK_SIZE {
            return Err("heap region is smaller than one block");
        }

        self.start = aligned_start as *mut u8;
        self.size = total;
        self.used_bytes = 0;
        self.free_bytes = total;
        self.free_blocks = 1;
        self.allocations = 0;
        self.frees = 0;

        let block = self.start as *mut BlockHeader;
        unsafe {
            write_header(block, total, 0, true);
        }
        self.free_head = block;
        Ok(())
    }

    /// Allocates a block that satisfies `layout`, or returns null.
    pub fn alloc(&mut self, layout: Layout) -> *mut u8 {
        if self.start.is_null() {
            return ptr::null_mut();
        }
        let requested = layout.size().max(1);
        let align = layout.align().max(BLOCK_ALIGN);
        let payload_size = align_up(requested, BLOCK_ALIGN);

        let Some(block) = self.find_fit(payload_size, align) else {
            return ptr::null_mut();
        };

        let block_addr = block as usize;
        let old_prev_size = unsafe { (*block).prev_size };
        let old_size = unsafe { (*block).size };
        let payload = align_up(block_addr + PAYLOAD_OFFSET, align);
        let leading = payload - (block_addr + PAYLOAD_OFFSET);

        self.remove_free(block);

        let mut alloc_block = block;
        if leading >= MIN_BLOCK_SIZE {
            // Turn the space before the aligned payload into its own free block.
            let lead = block;
            unsafe {
                write_header(lead, leading, old_prev_size, true);
            }
            self.insert_free(lead);

            let new_block = (block_addr + leading) as *mut BlockHeader;
            unsafe {
                write_header(new_block, old_size - leading, leading, false);
            }
            alloc_block = new_block;
        }

        let alloc_addr = alloc_block as usize;
        let payload = align_up(alloc_addr + PAYLOAD_OFFSET, align);
        let used_total = (payload - alloc_addr) + payload_size;
        let block_size = unsafe { (*alloc_block).size };
        let prev_size = unsafe { (*alloc_block).prev_size };

        let final_size = if block_size.saturating_sub(used_total) >= MIN_BLOCK_SIZE {
            let tail_addr = alloc_addr + used_total;
            let tail_size = block_size - used_total;
            let tail = tail_addr as *mut BlockHeader;
            unsafe {
                write_header(tail, tail_size, used_total, true);
            }
            self.insert_free(tail);

            let after_tail = tail_addr + tail_size;
            if after_tail < self.heap_end() {
                unsafe {
                    (*(after_tail as *mut BlockHeader)).prev_size = tail_size;
                }
            }
            unsafe {
                write_header(alloc_block, used_total, prev_size, false);
            }
            used_total
        } else {
            let after = alloc_addr + block_size;
            if after < self.heap_end() {
                unsafe {
                    (*(after as *mut BlockHeader)).prev_size = block_size;
                }
            }
            block_size
        };

        unsafe {
            (*alloc_block).free = false;
            (*alloc_block).magic = MAGIC;
            (*alloc_block).requested = requested;
            // The back-pointer sits in the 8 bytes before the payload.
            *((payload - 8) as *mut *mut BlockHeader) = alloc_block;
        }

        self.used_bytes += final_size;
        self.free_bytes -= final_size;
        self.allocations += 1;
        payload as *mut u8
    }

    /// Frees a pointer returned by [`Heap::alloc`]. Null and double frees are
    /// ignored.
    pub fn free(&mut self, pointer: *mut u8) {
        if pointer.is_null() || self.start.is_null() {
            return;
        }
        let pointer_addr = pointer as usize;
        if pointer_addr < self.start as usize + PAYLOAD_OFFSET
            || pointer_addr >= self.heap_end()
        {
            return;
        }

        let block = unsafe { *((pointer_addr - 8) as *const *mut BlockHeader) };
        if block.is_null() {
            return;
        }
        let block_addr = block as usize;
        if block_addr < self.start as usize
            || block_addr >= self.heap_end()
            || (block_addr - self.start as usize) % BLOCK_ALIGN != 0
        {
            return;
        }
        let (magic, free, original_size) =
            unsafe { ((*block).magic, (*block).free, (*block).size) };
        if magic != MAGIC || free || original_size < MIN_BLOCK_SIZE {
            return;
        }

        let mut merged = block;
        let mut merged_addr = block_addr;
        let mut merged_size = original_size;

        // Coalesce with the next physical block when it is free.
        let next_addr = block_addr + original_size;
        if next_addr < self.heap_end() {
            let next = next_addr as *mut BlockHeader;
            let next_is_free = unsafe { (*next).magic == MAGIC && (*next).free };
            if next_is_free {
                self.remove_free(next);
                merged_size += unsafe { (*next).size };
            }
        }

        // Coalesce with the previous physical block when it is free.
        let prev_size = unsafe { (*block).prev_size };
        if prev_size != 0 && prev_size <= block_addr - self.start as usize {
            let prev_addr = block_addr - prev_size;
            let prev = prev_addr as *mut BlockHeader;
            let prev_is_free = unsafe { (*prev).magic == MAGIC && (*prev).free };
            if prev_is_free {
                self.remove_free(prev);
                merged = prev;
                merged_addr = prev_addr;
                merged_size += unsafe { (*prev).size };
            }
        }

        let merged_prev_size = unsafe { (*merged).prev_size };
        unsafe {
            write_header(merged, merged_size, merged_prev_size, true);
        }
        let after = merged_addr + merged_size;
        if after < self.heap_end() {
            unsafe {
                (*(after as *mut BlockHeader)).prev_size = merged_size;
            }
        }
        self.insert_free(merged);

        self.used_bytes = self.used_bytes.saturating_sub(original_size);
        self.free_bytes += original_size;
        self.frees += 1;
    }

    /// Returns a snapshot of the heap statistics.
    pub fn stats(&self) -> HeapStats {
        let mut largest_free = 0usize;
        let mut cursor = self.free_head;
        let mut guard = 0usize;
        while !cursor.is_null() && guard < 1_000_000 {
            let size = unsafe { (*cursor).size };
            if size > largest_free {
                largest_free = size;
            }
            cursor = unsafe { (*cursor).next };
            guard += 1;
        }
        HeapStats {
            total_bytes: self.size,
            used_bytes: self.used_bytes,
            free_bytes: self.free_bytes,
            free_blocks: self.free_blocks,
            largest_free,
            allocations: self.allocations,
            frees: self.frees,
        }
    }

    /// Checks the physical block chain and the free list. Used by host tests.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.start.is_null() {
            return Ok(());
        }
        let start = self.start as usize;
        let end = self.heap_end();
        let mut address = start;
        let mut expected_prev = 0usize;
        let mut physical_blocks = 0usize;
        let mut used_sum = 0usize;
        let mut free_sum = 0usize;
        let mut free_count = 0usize;

        while address < end {
            let block = address as *mut BlockHeader;
            let (size, prev_size, magic, free) = unsafe {
                (
                    (*block).size,
                    (*block).prev_size,
                    (*block).magic,
                    (*block).free,
                )
            };
            if magic != MAGIC {
                return Err("physical block has a bad magic value");
            }
            if size < MIN_BLOCK_SIZE || size % BLOCK_ALIGN != 0 {
                return Err("physical block has an invalid size");
            }
            if address + size > end {
                return Err("physical block runs past the end of the heap");
            }
            if prev_size != expected_prev {
                return Err("physical block prev_size does not match its neighbour");
            }
            if free {
                free_sum += size;
                free_count += 1;
            } else {
                used_sum += size;
            }
            expected_prev = size;
            address += size;
            physical_blocks += 1;
            if physical_blocks > 1_000_000 {
                return Err("physical block chain loops");
            }
        }
        if address != end {
            return Err("physical block chain does not reach the heap end");
        }
        if used_sum != self.used_bytes {
            return Err("used byte count does not match the physical blocks");
        }
        if free_sum != self.free_bytes {
            return Err("free byte count does not match the physical blocks");
        }
        if free_count != self.free_blocks {
            return Err("free block count does not match the physical blocks");
        }

        let mut cursor = self.free_head;
        let mut previous: *mut BlockHeader = ptr::null_mut();
        let mut list_count = 0usize;
        let mut list_sum = 0usize;
        while !cursor.is_null() {
            let addr = cursor as usize;
            if addr < start || addr >= end || (addr - start) % BLOCK_ALIGN != 0 {
                return Err("free list contains an out-of-range block");
            }
            let (size, magic, free, next, prev) = unsafe {
                (
                    (*cursor).size,
                    (*cursor).magic,
                    (*cursor).free,
                    (*cursor).next,
                    (*cursor).prev,
                )
            };
            if magic != MAGIC || !free {
                return Err("free list contains a block that is not free");
            }
            if prev != previous {
                return Err("free list prev link is broken");
            }
            list_sum += size;
            list_count += 1;
            if list_count > 1_000_000 {
                return Err("free list loops");
            }
            previous = cursor;
            cursor = next;
        }
        if list_count != self.free_blocks || list_sum != self.free_bytes {
            return Err("free list does not match the free statistics");
        }
        Ok(())
    }

    fn heap_end(&self) -> usize {
        self.start as usize + self.size
    }

    fn find_fit(&self, payload_size: usize, align: usize) -> Option<*mut BlockHeader> {
        let mut cursor = self.free_head;
        let mut guard = 0usize;
        while !cursor.is_null() && guard < 1_000_000 {
            let block_addr = cursor as usize;
            let block_size = unsafe { (*cursor).size };
            let payload = align_up(block_addr + PAYLOAD_OFFSET, align);
            let end = payload.checked_add(payload_size)?;
            if end <= block_addr + block_size {
                return Some(cursor);
            }
            cursor = unsafe { (*cursor).next };
            guard += 1;
        }
        None
    }

    fn insert_free(&mut self, block: *mut BlockHeader) {
        unsafe {
            (*block).next = self.free_head;
            (*block).prev = ptr::null_mut();
            if !self.free_head.is_null() {
                (*self.free_head).prev = block;
            }
        }
        self.free_head = block;
        self.free_blocks += 1;
    }

    fn remove_free(&mut self, block: *mut BlockHeader) {
        let (next, prev) = unsafe { ((*block).next, (*block).prev) };
        if prev.is_null() {
            self.free_head = next;
        } else {
            unsafe {
                (*prev).next = next;
            }
        }
        if !next.is_null() {
            unsafe {
                (*next).prev = prev;
            }
        }
        unsafe {
            (*block).next = ptr::null_mut();
            (*block).prev = ptr::null_mut();
        }
        self.free_blocks = self.free_blocks.saturating_sub(1);
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

// The heap is only accessed while its owner holds a lock. Raw pointers inside
// it point into the heap region, which is owned by the heap itself.
unsafe impl Send for Heap {}

unsafe fn write_header(block: *mut BlockHeader, size: usize, prev_size: usize, free: bool) {
    unsafe {
        (*block).size = size;
        (*block).prev_size = prev_size;
        (*block).next = ptr::null_mut();
        (*block).prev = ptr::null_mut();
        (*block).requested = 0;
        (*block).magic = MAGIC;
        (*block).free = free;
        (*block)._pad = [0; 3];
    }
}

fn align_up(value: usize, align: usize) -> usize {
    debug_assert!(align.is_power_of_two());
    (value + (align - 1)) & !(align - 1)
}

fn align_down(value: usize, align: usize) -> usize {
    debug_assert!(align.is_power_of_two());
    value & !(align - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(16))]
    struct Arena<const N: usize>([u8; N]);

    impl<const N: usize> Arena<N> {
        const fn new() -> Self {
            Self([0; N])
        }
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn allocates_writes_and_reuses_freed_memory() {
        let mut arena = Arena::<{64 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();
        let total = heap.stats().total_bytes;

        let first = heap.alloc(layout(64, 8));
        assert!(!first.is_null());
        assert_eq!(first as usize % 16, 0);
        unsafe {
            ptr::write_bytes(first, 0x5a, 64);
        }
        let used = heap.stats().used_bytes;
        assert!(used >= 64);
        heap.free(first);
        assert_eq!(heap.stats().used_bytes, 0);
        assert_eq!(heap.stats().free_bytes, total);
        assert_eq!(heap.stats().frees, 1);
        heap.check().unwrap();

        let second = heap.alloc(layout(64, 8));
        assert_eq!(first, second, "freed block should be reused");
        heap.free(second);
        heap.check().unwrap();
    }

    #[test]
    fn splits_blocks_and_coalesces_all_neighbours() {
        let mut arena = Arena::<{64 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();
        let total = heap.stats().total_bytes;

        let a = heap.alloc(layout(128, 8));
        let b = heap.alloc(layout(256, 8));
        let c = heap.alloc(layout(512, 8));
        assert!(!a.is_null() && !b.is_null() && !c.is_null());
        assert_eq!(heap.stats().free_blocks, 1);
        heap.check().unwrap();

        heap.free(b);
        heap.check().unwrap();
        heap.free(a);
        heap.check().unwrap();
        heap.free(c);
        heap.check().unwrap();

        let stats = heap.stats();
        assert_eq!(stats.used_bytes, 0);
        assert_eq!(stats.free_bytes, total);
        assert_eq!(stats.free_blocks, 1, "all free neighbours should merge");
        assert_eq!(stats.largest_free, total);
    }

    #[test]
    fn respects_alignments_above_sixteen_bytes() {
        let mut arena = Arena::<{128 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();

        for align in [16usize, 32, 64, 128, 256, 4096] {
            let pointer = heap.alloc(layout(100, align));
            assert!(!pointer.is_null(), "allocation for align {align} failed");
            assert_eq!(pointer as usize % align, 0, "align {align} was not met");
            unsafe {
                ptr::write_bytes(pointer, 0xa5, 100);
            }
            heap.check().unwrap();
            heap.free(pointer);
            heap.check().unwrap();
        }
        assert_eq!(heap.stats().used_bytes, 0);
    }

    #[test]
    fn zero_size_allocation_is_non_null_and_freeable() {
        let mut arena = Arena::<{16 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();
        let pointer = heap.alloc(layout(0, 1));
        assert!(!pointer.is_null());
        heap.free(pointer);
        assert_eq!(heap.stats().used_bytes, 0);
        heap.check().unwrap();
    }

    #[test]
    fn exhaustion_returns_null_and_freeing_recovers_space() {
        let mut arena = Arena::<{16 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();

        let mut pointers = [ptr::null_mut::<u8>(); 64];
        let mut count = 0usize;
        while count < pointers.len() {
            let pointer = heap.alloc(layout(512, 8));
            if pointer.is_null() {
                break;
            }
            pointers[count] = pointer;
            count += 1;
        }
        assert!(count > 0 && count < pointers.len());
        assert!(heap.alloc(layout(512, 8)).is_null());
        heap.check().unwrap();

        for pointer in pointers.iter().take(count) {
            heap.free(*pointer);
        }
        assert_eq!(heap.stats().used_bytes, 0);
        heap.check().unwrap();
        let again = heap.alloc(layout(512, 8));
        assert!(!again.is_null());
        heap.free(again);
    }

    #[test]
    fn double_free_and_null_free_are_ignored() {
        let mut arena = Arena::<{16 * 1024}>::new();
        let mut heap = Heap::new();
        heap.init(arena.0.as_mut_ptr(), arena.0.len()).unwrap();
        let pointer = heap.alloc(layout(64, 8));
        heap.free(pointer);
        let frees = heap.stats().frees;
        heap.free(pointer);
        heap.free(ptr::null_mut());
        assert_eq!(heap.stats().frees, frees);
        heap.check().unwrap();
    }

    #[test]
    fn rejects_bad_regions() {
        let mut heap = Heap::new();
        assert!(heap.init(ptr::null_mut(), 4096).is_err());
        let mut small = [0u8; 32];
        assert!(heap.init(small.as_mut_ptr(), small.len()).is_err());
    }
}
