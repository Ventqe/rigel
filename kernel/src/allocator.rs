//! Bitmap physical frame allocator.
//!
//! One bit per 4 KiB frame: `1` means unavailable, `0` means free. A fresh
//! allocator has every frame marked as unavailable. Usable memory regions
//! from the bootloader memory map are then released into it.

pub const FRAME_SIZE: usize = 4096;

/// A physical memory range. Only `usable` ranges can be given to the allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    pub start: u64,
    pub end: u64,
    pub usable: bool,
}

impl MemoryRegion {
    pub const fn new(start: u64, end: u64, usable: bool) -> Self {
        Self { start, end, usable }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocatorStats {
    pub total_frames: usize,
    pub usable_frames: usize,
    pub free_frames: usize,
    pub used_frames: usize,
}

/// A frame allocator with a fixed bitmap of `WORDS * 64` frames.
///
/// `WORDS = 16_384` covers 1,048,576 frames, which is 4 GiB of physical RAM.
pub struct FrameAllocator<const WORDS: usize> {
    bitmap: [u64; WORDS],
    free_frames: usize,
    usable_frames: usize,
    next_hint: usize,
}

impl<const WORDS: usize> FrameAllocator<WORDS> {
    /// Creates an allocator where no frame is free yet.
    pub const fn new() -> Self {
        Self {
            bitmap: [!0u64; WORDS],
            free_frames: 0,
            usable_frames: 0,
            next_hint: 0,
        }
    }

    pub const fn total_frames(&self) -> usize {
        WORDS * 64
    }

    /// Releases every complete frame in `[start, end)` that fits in the bitmap.
    ///
    /// Returns the number of frames that became free. Overlapping regions are
    /// counted only once. Unaligned ends are rounded inward to frame borders.
    pub fn add_usable_region(&mut self, start: u64, end: u64) -> usize {
        let frame_bytes = FRAME_SIZE as u64;
        let capacity_bytes = (self.total_frames() as u64).saturating_mul(frame_bytes);
        let first = align_up(start, frame_bytes).min(capacity_bytes);
        let last = align_down(end.min(capacity_bytes), frame_bytes);
        if last <= first {
            return 0;
        }

        let mut newly_free = 0usize;
        let first_frame = (first / frame_bytes) as usize;
        let last_frame = (last / frame_bytes) as usize;
        for frame in first_frame..last_frame {
            let word = frame / 64;
            let bit = frame % 64;
            let mask = 1u64 << bit;
            if self.bitmap[word] & mask != 0 {
                self.bitmap[word] &= !mask;
                newly_free += 1;
            }
        }
        self.free_frames += newly_free;
        self.usable_frames += newly_free;
        newly_free
    }

    /// Allocates one frame and returns its physical base address.
    pub fn alloc_frame(&mut self) -> Option<u64> {
        if self.free_frames == 0 {
            return None;
        }
        let total = self.total_frames();
        let start_word = self.next_hint / 64;
        for offset in 0..WORDS {
            let word_index = (start_word + offset) % WORDS;
            let word = self.bitmap[word_index];
            if word == u64::MAX {
                continue;
            }
            // A zero bit means free, so invert the word before counting zeros.
            let bit = (!word).trailing_zeros() as usize;
            let frame = word_index * 64 + bit;
            if frame >= total {
                continue;
            }
            // Mark the frame as used (bit = 1, unavailable).
            self.bitmap[word_index] |= 1u64 << bit;
            self.free_frames -= 1;
            self.next_hint = (frame + 1) % total;
            return Some((frame * FRAME_SIZE) as u64);
        }
        None
    }

    /// Frees a frame that was returned by [`Self::alloc_frame`].
    ///
    /// Returns `false` for an unaligned address, an out-of-range frame, or a
    /// frame that is already free.
    pub fn free_frame(&mut self, address: u64) -> bool {
        let frame_bytes = FRAME_SIZE as u64;
        if !address.is_multiple_of(frame_bytes) {
            return false;
        }
        let frame = (address / frame_bytes) as usize;
        if frame >= self.total_frames() {
            return false;
        }
        let word = frame / 64;
        let bit = frame % 64;
        let mask = 1u64 << bit;
        if self.bitmap[word] & mask == 0 {
            return false;
        }
        // Mark the frame as free (bit = 0).
        self.bitmap[word] &= !mask;
        self.free_frames += 1;
        true
    }

    /// Returns `true` when the frame is unavailable: either it is currently
    /// allocated, or it was never released as usable memory.
    pub fn is_allocated(&self, address: u64) -> bool {
        let frame_bytes = FRAME_SIZE as u64;
        if !address.is_multiple_of(frame_bytes) {
            return false;
        }
        let frame = (address / frame_bytes) as usize;
        if frame >= self.total_frames() {
            return false;
        }
        self.bitmap[frame / 64] & (1u64 << (frame % 64)) != 0
    }

    pub const fn stats(&self) -> AllocatorStats {
        AllocatorStats {
            total_frames: self.total_frames(),
            usable_frames: self.usable_frames,
            free_frames: self.free_frames,
            used_frames: self.usable_frames.saturating_sub(self.free_frames),
        }
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    let mask = align - 1;
    match value.checked_add(mask) {
        Some(v) => v & !mask,
        None => u64::MAX & !mask,
    }
}

fn align_down(value: u64, align: u64) -> u64 {
    value & !(align - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: u64 = FRAME_SIZE as u64;

    /// Four words = 256 frames = 1 MiB, small enough for quick host tests.
    fn allocator() -> FrameAllocator<4> {
        FrameAllocator::new()
    }

    #[test]
    fn fresh_allocator_has_no_memory() {
        let mut alloc = allocator();
        assert_eq!(alloc.total_frames(), 256);
        assert_eq!(alloc.alloc_frame(), None);
        let stats = alloc.stats();
        assert_eq!(stats.usable_frames, 0);
        assert_eq!(stats.free_frames, 0);
    }

    #[test]
    fn usable_region_frames_are_allocated_in_order() {
        let mut alloc = allocator();
        assert_eq!(alloc.add_usable_region(4 * FRAME, 8 * FRAME), 4);
        for expected in 4..8 {
            assert_eq!(alloc.alloc_frame(), Some(expected * FRAME));
        }
        assert_eq!(alloc.alloc_frame(), None);
        let stats = alloc.stats();
        assert_eq!(stats.usable_frames, 4);
        assert_eq!(stats.free_frames, 0);
        assert_eq!(stats.used_frames, 4);
    }

    #[test]
    fn unaligned_regions_are_rounded_inward() {
        let mut alloc = allocator();
        // 0x2001..0x4fff is rounded inward to 0x3000..0x4000: one frame.
        assert_eq!(alloc.add_usable_region(2 * FRAME + 1, 5 * FRAME - 1), 1);
        assert_eq!(alloc.alloc_frame(), Some(3 * FRAME));
        assert_eq!(alloc.alloc_frame(), None);
    }

    #[test]
    fn freed_frame_is_reused() {
        let mut alloc = allocator();
        alloc.add_usable_region(FRAME, 4 * FRAME);
        let first = alloc.alloc_frame().unwrap();
        let second = alloc.alloc_frame().unwrap();
        assert_ne!(first, second);
        assert!(alloc.is_allocated(first));
        assert!(!alloc.free_frame(first + 1), "unaligned free must fail");
        assert!(alloc.free_frame(first));
        assert!(!alloc.free_frame(first), "double free must fail");
        assert!(!alloc.is_allocated(first));
        // The freed frame is reused immediately; the fourth frame comes next.
        assert_eq!(alloc.alloc_frame(), Some(first));
        assert_eq!(alloc.alloc_frame(), Some(3 * FRAME));
    }

    #[test]
    fn overlapping_regions_count_once() {
        let mut alloc = allocator();
        assert_eq!(alloc.add_usable_region(0, 3 * FRAME), 3);
        assert_eq!(alloc.add_usable_region(2 * FRAME, 5 * FRAME), 2);
        assert_eq!(alloc.stats().usable_frames, 5);
        assert_eq!(alloc.stats().free_frames, 5);
    }

    #[test]
    fn unusable_and_empty_regions_are_ignored() {
        let mut alloc = allocator();
        assert_eq!(alloc.add_usable_region(10 * FRAME, 10 * FRAME), 0);
        assert_eq!(alloc.add_usable_region(20 * FRAME, 19 * FRAME), 0);
        assert_eq!(alloc.add_usable_region(0, 0), 0);
        assert_eq!(alloc.alloc_frame(), None);
    }

    #[test]
    fn region_larger_than_bitmap_is_clamped() {
        let mut alloc = allocator();
        // This region is far larger than the 1 MiB capacity of this allocator.
        let added = alloc.add_usable_region(0, 1 << 40);
        assert_eq!(added, 256);
        assert_eq!(alloc.stats().usable_frames, 256);
        let mut count = 0;
        let mut last = None;
        while let Some(frame) = alloc.alloc_frame() {
            if let Some(prev) = last {
                assert!(frame > prev, "frames must be distinct and increasing");
            }
            last = Some(frame);
            count += 1;
        }
        assert_eq!(count, 256);
        assert_eq!(last, Some(255 * FRAME));
    }

    #[test]
    fn allocations_outside_usable_memory_stay_reserved() {
        let mut alloc = allocator();
        alloc.add_usable_region(10 * FRAME, 12 * FRAME);
        let a = alloc.alloc_frame().unwrap();
        let b = alloc.alloc_frame().unwrap();
        assert!(a >= 10 * FRAME && a < 12 * FRAME);
        assert!(b >= 10 * FRAME && b < 12 * FRAME);
        assert_ne!(a, b);
        assert_eq!(a % FRAME, 0);
        assert_eq!(b % FRAME, 0);
        assert!(alloc.is_allocated(a));
        assert!(alloc.is_allocated(b));
        // Only the two released frames were handed out.
        assert_eq!(alloc.alloc_frame(), None);
        // Reserved frames were never part of the usable range.
        assert!(alloc.is_allocated(0));
        assert!(alloc.is_allocated(9 * FRAME));
    }
}
