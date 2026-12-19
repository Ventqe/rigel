//! Boot memory map handling and the kernel's global frame allocator.
//!
//! The bootloader passes a physical memory map in `BootInfo`. Usable ranges
//! at or above 1 MiB are released into a bitmap allocator. Low memory is left
//! alone because firmware and the bootloader may still rely on it.

use bootloader_api::BootInfo;
use bootloader_api::info::MemoryRegionKind;
use kernel::allocator::{AllocatorStats, FrameAllocator, MemoryRegion, FRAME_SIZE};

use crate::sync::SpinLock;

/// 16,384 words * 64 bits = 1,048,576 frames = 4 GiB of addressable RAM.
const BITMAP_WORDS: usize = 16_384;
/// Frames below this address are never handed out.
const MIN_USABLE_ADDRESS: u64 = 1 << 20;
const MAX_REGIONS: usize = 32;

static ALLOCATOR: SpinLock<FrameAllocator<BITMAP_WORDS>> = SpinLock::new(FrameAllocator::new());

#[derive(Clone, Copy)]
struct MemoryInfo {
    regions: [MemoryRegion; MAX_REGIONS],
    region_count: usize,
    physical_offset: Option<u64>,
}

impl MemoryInfo {
    const fn new() -> Self {
        Self {
            regions: [MemoryRegion::new(0, 0, false); MAX_REGIONS],
            region_count: 0,
            physical_offset: None,
        }
    }
}

static INFO: SpinLock<MemoryInfo> = SpinLock::new(MemoryInfo::new());

/// Summary of what `init` found, for the boot screen and serial log.
pub struct MemorySummary {
    pub total_regions: usize,
    pub usable_regions: usize,
    pub usable_bytes: u64,
    pub free_frames: usize,
    pub total_frames: usize,
}

/// A copy of the current memory state, safe to print without holding locks.
#[derive(Clone, Copy)]
pub struct MemorySnapshot {
    pub regions: [MemoryRegion; MAX_REGIONS],
    pub region_count: usize,
    pub physical_offset: Option<u64>,
    pub stats: AllocatorStats,
}

pub struct SelfTestReport {
    pub frame_a: u64,
    pub frame_b: u64,
    pub wrote_memory: bool,
}

/// Reads the bootloader memory map and fills the global frame allocator.
pub fn init(boot_info: &BootInfo) -> MemorySummary {
    let physical_offset = boot_info
        .physical_memory_offset
        .as_ref()
        .copied();

    let mut info = MemoryInfo::new();
    info.physical_offset = physical_offset;

    let mut usable_regions = 0usize;
    let mut total_regions = 0usize;

    {
        let mut allocator = ALLOCATOR.lock();
        for region in boot_info.memory_regions.iter() {
            total_regions += 1;
            let usable = matches!(region.kind, MemoryRegionKind::Usable);
            if usable {
                usable_regions += 1;
                let start = region.start.max(MIN_USABLE_ADDRESS);
                allocator.add_usable_region(start, region.end);
            }
            if info.region_count < MAX_REGIONS {
                info.regions[info.region_count] = MemoryRegion::new(region.start, region.end, usable);
                info.region_count += 1;
            }
        }
    }
    let stats = ALLOCATOR.lock().stats();
    let summary = MemorySummary {
        total_regions,
        usable_regions,
        usable_bytes: stats.usable_frames as u64 * FRAME_SIZE as u64,
        free_frames: stats.free_frames,
        total_frames: stats.total_frames,
    };

    *INFO.lock() = info;
    summary
}

pub fn snapshot() -> MemorySnapshot {
    let info = *INFO.lock();
    let stats = ALLOCATOR.lock().stats();
    MemorySnapshot {
        regions: info.regions,
        region_count: info.region_count,
        physical_offset: info.physical_offset,
        stats,
    }
}

pub fn alloc_frame() -> Option<u64> {
    ALLOCATOR.lock().alloc_frame()
}

pub fn free_frame(address: u64) -> bool {
    ALLOCATOR.lock().free_frame(address)
}

/// Returns the bootloader's physical memory mapping offset, if available.
pub fn physical_offset() -> Option<u64> {
    INFO.lock().physical_offset
}

fn check_frame_pair(first: u64, second: u64) -> Result<bool, &'static str> {
    if first == second {
        return Err("allocator returned the same frame twice");
    }
    let frame_bytes = FRAME_SIZE as u64;
    if !first.is_multiple_of(frame_bytes) || !second.is_multiple_of(frame_bytes) {
        return Err("allocator returned an unaligned frame");
    }
    let offset = match physical_offset() {
        Some(offset) => offset,
        None => {
            // Allocation itself worked; without the physical memory mapping we
            // cannot safely touch the frames to test them.
            return Ok(false);
        }
    };

    const PATTERN_A: u64 = 0x4145_4749_5300_0001; // "AEGIS" marker
    const PATTERN_B: u64 = 0x4145_4749_5300_0002;
    unsafe {
        let page_a = (offset + first) as *mut u64;
        let page_b = (offset + second) as *mut u64;
        core::ptr::write_volatile(page_a, PATTERN_A);
        core::ptr::write_volatile(page_b, PATTERN_B);
        let read_a = core::ptr::read_volatile(page_a);
        let read_b = core::ptr::read_volatile(page_b);
        // Leave the pages clean before they go back to the allocator.
        core::ptr::write_volatile(page_a, 0);
        core::ptr::write_volatile(page_b, 0);
        if read_a != PATTERN_A || read_b != PATTERN_B {
            return Err("allocated frames did not keep the data written to them");
        }
    }
    Ok(true)
}

/// Allocates two frames, writes and reads both, then frees them.
///
/// This proves that the allocator returns distinct, aligned, usable frames.
pub fn self_test() -> Result<SelfTestReport, &'static str> {
    let first = match alloc_frame() {
        Some(frame) => frame,
        None => return Err("no free frame for the first test page"),
    };
    let second = match alloc_frame() {
        Some(frame) => frame,
        None => {
            free_frame(first);
            return Err("no free frame for the second test page");
        }
    };

    let result = check_frame_pair(first, second);
    let freed_a = free_frame(first);
    let freed_b = free_frame(second);

    if !freed_a || !freed_b {
        return Err("could not free the self-test frames");
    }
    let wrote_memory = result?;
    Ok(SelfTestReport {
        frame_a: first,
        frame_b: second,
        wrote_memory,
    })
}
