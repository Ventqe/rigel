//! Own virtual memory: page tables, mappings, guard page and fault recovery.
//!
//! At boot the kernel builds a fresh PML4 and maps only what it needs:
//! the kernel image, the bootloader stack, the boot information page, the
//! framebuffer, and a 4 GiB window of physical memory at the bootloader's
//! physical memory offset. It then switches CR3 to the new PML4.
//!
//! Low addresses and the guard page at [`GUARD_PAGE`] are not mapped. The
//! `vmm` command reads the guard page on purpose; the page-fault handler
//! recognises that controlled probe, prints a readable message and resumes
//! after the probe. Any other page fault is fatal.

use core::arch::global_asm;
use core::mem::size_of;
use core::ptr::write_bytes;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use bootloader_api::BootInfo;
use kernel::elf::{
    ELF_STACK_BOTTOM, ELF_STACK_PAGES, ELF_STACK_TOP, ElfImage,
};
use kernel::proc::AddressSpace;
use kernel::syscall::{MemRegion, USER_CODE_BASE, USER_STACK_BASE};
use x86_64::PhysAddr;
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::registers::model_specific::{Efer, EferFlags};
use x86_64::structures::paging::page_table::PageTableFlags;
use x86_64::structures::paging::{PageTable, PageTableIndex, PhysFrame};

use crate::interrupts;
use crate::memory;
use crate::sync::SpinLock;

/// A deliberately unmapped virtual address used by the guard-page test.
pub const GUARD_PAGE: u64 = 0x0000_6000_0000_0000;

const PAGE_SIZE: u64 = 4096;
/// Virtual base used for uncached device (MMIO) mappings.
const MMIO_BASE: u64 = 0x0000_5000_0000_0000;
const MMIO_FLAGS: PageTableFlags = PageTableFlags::PRESENT
    .union(PageTableFlags::WRITABLE)
    .union(PageTableFlags::WRITE_THROUGH)
    .union(PageTableFlags::NO_CACHE);
const HUGE_PAGE_SIZE: u64 = 2 * 1024 * 1024;
const GIGA_PAGE_SIZE: u64 = 1024 * 1024 * 1024;
const PHYSICAL_WINDOW_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const KERNEL_FLAGS: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE);
const STACK_FLAGS: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE);
const BOOT_INFO_FLAGS: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE);
const FRAMEBUFFER_FLAGS: PageTableFlags = PageTableFlags::PRESENT
    .union(PageTableFlags::WRITABLE)
    .union(PageTableFlags::WRITE_THROUGH)
    .union(PageTableFlags::NO_CACHE);
const PHYSICAL_FLAGS: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE);
const HEAP_FLAGS: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE);

const PROBE_IDLE: u32 = 0;
const PROBE_ARMED: u32 = 1;
const PROBE_RECOVERED: u32 = 2;

static PROBE_STATE: AtomicU32 = AtomicU32::new(PROBE_IDLE);
static PROBE_ADDR: AtomicU64 = AtomicU64::new(0);
static KERNEL_PML4: AtomicU64 = AtomicU64::new(0);

#[allow(dead_code)]
const USER_FRAME_SLOTS: usize = 16;

#[derive(Clone, Copy)]
struct VmmInfo {
    active: bool,
    pml4_phys: u64,
    cr3_phys: u64,
    physical_offset: u64,
    kernel_virt: u64,
    kernel_phys: u64,
    kernel_len: u64,
    stack_virt: u64,
    stack_len: u64,
    boot_info_virt: u64,
    framebuffer_virt: u64,
    framebuffer_len: u64,
    mapped_4k: u64,
    mapped_2m: u64,
}

impl VmmInfo {
    const fn new() -> Self {
        Self {
            active: false,
            pml4_phys: 0,
            cr3_phys: 0,
            physical_offset: 0,
            kernel_virt: 0,
            kernel_phys: 0,
            kernel_len: 0,
            stack_virt: 0,
            stack_len: 0,
            boot_info_virt: 0,
            framebuffer_virt: 0,
            framebuffer_len: 0,
            mapped_4k: 0,
            mapped_2m: 0,
        }
    }
}

static VMM: SpinLock<VmmInfo> = SpinLock::new(VmmInfo::new());

/// A copy of the page-table state for the `vmm` command.
#[derive(Clone, Copy)]
pub struct VmmSnapshot {
    pub active: bool,
    pub pml4_phys: u64,
    pub cr3_phys: u64,
    pub physical_offset: u64,
    pub kernel_virt: u64,
    pub kernel_phys: u64,
    pub kernel_len: u64,
    pub stack_virt: u64,
    pub stack_len: u64,
    pub boot_info_virt: u64,
    pub framebuffer_virt: u64,
    pub framebuffer_len: u64,
    pub mapped_4k: u64,
    pub mapped_2m: u64,
    pub guard_page: u64,
}

/// Result of a successful guard-page test.
pub struct GuardReport {
    pub address: u64,
}

// The probe reads one 64-bit word from the address in RDI. If the read faults,
// the page-fault handler moves RIP to `aegis_guard_probe_end`, which returns
// to the caller. The faulting instruction did not change the stack, so the
// return address is still on top of the stack.
global_asm!(
    ".global aegis_guard_probe",
    "aegis_guard_probe:",
    "    mov rax, [rdi]",
    "    ret",
    ".global aegis_guard_probe_end",
    "aegis_guard_probe_end:",
    "    ret",
);

unsafe extern "C" {
    fn aegis_guard_probe(address: *const u64) -> u64;
    fn aegis_guard_probe_end();
}

/// Builds the kernel's own page tables and switches to them.
///
/// `framebuffer_virt` and `framebuffer_len` describe the framebuffer that the
/// bootloader mapped. The old bootloader page tables are used to translate
/// the stack, boot information and framebuffer pages before the switch.
pub fn init(
    boot_info: &BootInfo,
    framebuffer_virt: u64,
    framebuffer_len: usize,
) -> Result<(), &'static str> {
    let physical_offset = memory::physical_offset()
        .ok_or("physical memory mapping is unavailable; cannot build page tables")?;
    let old_pml4 = Cr3::read().0.start_address().as_u64();

    let pml4_phys = alloc_table_frame(physical_offset)?;
    let mut mapped_4k = 0u64;
    let mut mapped_2m = 0u64;

    // 1. Kernel image, using 4 KiB pages. The bootloader maps each ELF
    // segment at its virtual address but backs it with frames at
    // `kernel_addr + segment file offset`, so translate every page through
    // the old tables instead of assuming a linear physical layout.
    let kernel_virt = boot_info.kernel_image_offset;
    let kernel_phys = boot_info.kernel_addr;
    let kernel_len = boot_info.kernel_len;
    if kernel_len == 0 {
        return Err("bootloader reported an empty kernel image");
    }
    if kernel_virt % PAGE_SIZE != 0 {
        return Err("kernel image virtual base is not page aligned");
    }
    // `kernel_len` is the ELF file size. The virtual span can be a little
    // larger because of segment alignment and BSS, so scan an extra margin.
    let kernel_map_end = kernel_virt + align_up(kernel_len + 0x20000, PAGE_SIZE);
    let mut virt = kernel_virt;
    while virt < kernel_map_end {
        if let Some(phys) = translate(old_pml4, physical_offset, virt) {
            map_4k(pml4_phys, physical_offset, virt, phys, KERNEL_FLAGS)?;
            mapped_4k += 1;
        }
        virt += PAGE_SIZE;
    }

    // 2. Bootloader-provided kernel stack, translated from the old tables.
    let stack_bottom = boot_info.kernel_stack_bottom;
    let stack_len = boot_info.kernel_stack_len;
    if stack_len == 0 {
        return Err("bootloader reported an empty kernel stack");
    }
    let stack_virt = align_down(stack_bottom, PAGE_SIZE);
    let stack_end = align_up(stack_bottom + stack_len, PAGE_SIZE);
    let mut virt = stack_virt;
    while virt < stack_end {
        let phys = translate(old_pml4, physical_offset, virt)
            .ok_or("kernel stack page is not mapped by the bootloader")?;
        map_4k(pml4_phys, physical_offset, virt, phys, STACK_FLAGS)?;
        mapped_4k += 1;
        virt += PAGE_SIZE;
    }

    // 3. The boot information page itself. The memory map data is copied by
    // `memory::init` before this point, so only the BootInfo struct is needed.
    let boot_info_virt = boot_info as *const BootInfo as u64;
    let boot_info_start = align_down(boot_info_virt, PAGE_SIZE);
    let boot_info_end = align_up(boot_info_virt + size_of::<BootInfo>() as u64, PAGE_SIZE);
    let mut virt = boot_info_start;
    while virt < boot_info_end {
        let phys = translate(old_pml4, physical_offset, virt)
            .ok_or("boot information page is not mapped by the bootloader")?;
        map_4k(pml4_phys, physical_offset, virt, phys, BOOT_INFO_FLAGS)?;
        mapped_4k += 1;
        virt += PAGE_SIZE;
    }

    // 4. Framebuffer, translated from the old tables and mapped write-through.
    if framebuffer_virt == 0 || framebuffer_len == 0 {
        return Err("framebuffer is unavailable");
    }
    let fb_start = align_down(framebuffer_virt, PAGE_SIZE);
    let fb_end = align_up(framebuffer_virt + framebuffer_len as u64, PAGE_SIZE);
    let mut virt = fb_start;
    while virt < fb_end {
        let phys = translate(old_pml4, physical_offset, virt)
            .ok_or("framebuffer page is not mapped by the bootloader")?;
        map_4k(pml4_phys, physical_offset, virt, phys, FRAMEBUFFER_FLAGS)?;
        mapped_4k += 1;
        virt += PAGE_SIZE;
    }

    // 5. All physical RAM at the bootloader's physical memory offset.
    map_physical_window(
        pml4_phys,
        physical_offset,
        &mut mapped_4k,
        &mut mapped_2m,
    )?;

    // 6. Enable the no-execute bit so user data and stack pages can be NX.
    unsafe {
        Efer::update(|efer| efer.insert(EferFlags::NO_EXECUTE_ENABLE));
    }

    // 7. Switch to the new PML4.
    let new_frame = PhysFrame::containing_address(PhysAddr::new(pml4_phys));
    unsafe {
        Cr3::write(new_frame, Cr3Flags::empty());
    }
    let cr3_phys = Cr3::read().0.start_address().as_u64();
    if cr3_phys != pml4_phys {
        return Err("CR3 did not switch to the new PML4");
    }

    // 7. The guard page must not be mapped in the new tables.
    if translate(pml4_phys, physical_offset, GUARD_PAGE).is_some() {
        return Err("guard page is unexpectedly mapped");
    }

    let info = VmmInfo {
        active: true,
        pml4_phys,
        cr3_phys,
        physical_offset,
        kernel_virt,
        kernel_phys,
        kernel_len,
        stack_virt,
        stack_len,
        boot_info_virt,
        framebuffer_virt,
        framebuffer_len: framebuffer_len as u64,
        mapped_4k,
        mapped_2m,
    };
    *VMM.lock() = info;
    KERNEL_PML4.store(pml4_phys, Ordering::Release);

    Ok(())
}

/// Maps `size` bytes at `virt_start` to fresh frames for the kernel heap.
/// Returns the number of 4 KiB pages mapped.
pub fn map_heap_region(virt_start: u64, size: usize) -> Result<u64, &'static str> {
    if virt_start % PAGE_SIZE != 0 || size % PAGE_SIZE as usize != 0 {
        return Err("heap region is not page aligned");
    }
    let info = snapshot();
    if !info.active {
        return Err("page tables are not active");
    }
    let pages = (size as u64) / PAGE_SIZE;
    for page in 0..pages {
        let frame = memory::alloc_frame().ok_or("out of frames for the kernel heap")?;
        let frame_virt = info.physical_offset + frame;
        unsafe {
            write_bytes(frame_virt as *mut u8, 0, PAGE_SIZE as usize);
        }
        map_4k(
            info.pml4_phys,
            info.physical_offset,
            virt_start + page * PAGE_SIZE,
            frame,
            HEAP_FLAGS,
        )?;
    }
    VMM.lock().mapped_4k += pages;
    Ok(pages)
}

/// Translates a kernel virtual address to its physical address using the
/// active kernel page tables.
pub fn virt_to_phys(virt: u64) -> Option<u64> {
    let info = snapshot();
    if !info.active {
        return None;
    }
    translate(info.pml4_phys, info.physical_offset, virt)
}

/// Maps a physical device (MMIO) region write-through and uncached into the
/// kernel address space. `phys` must be page aligned. Returns the virtual
/// address of `phys`.
pub fn map_mmio_region(phys: u64, len: u64) -> Result<u64, &'static str> {
    if usz::is_zero(len) || phys % PAGE_SIZE != 0 {
        return Err("MMIO region is not page aligned");
    }
    let info = snapshot();
    if !info.active {
        return Err("page tables are not active");
    }
    let pages = align_up(len, PAGE_SIZE) / PAGE_SIZE;
    for page in 0..pages {
        let virt = MMIO_BASE + page * PAGE_SIZE;
        if translate(info.pml4_phys, info.physical_offset, virt).is_some() {
            return Err("MMIO virtual area is already mapped");
        }
        map_4k(
            info.pml4_phys,
            info.physical_offset,
            virt,
            phys + page * PAGE_SIZE,
            MMIO_FLAGS,
        )?;
    }
    VMM.lock().mapped_4k += pages;
    Ok(MMIO_BASE)
}

/// Physical address of the kernel PML4.
pub fn kernel_pml4_phys() -> u64 {
    KERNEL_PML4.load(Ordering::Acquire)
}

/// Switches CR3 to `phys`, which must be a PML4 frame.
pub fn switch_cr3(phys: u64) {
    let frame = PhysFrame::containing_address(PhysAddr::new(phys));
    unsafe {
        Cr3::write(frame, Cr3Flags::empty());
    }
}

/// A user address space: a private PML4 that shares kernel mappings
/// supervisor-only, plus owned frames and the list of valid user regions.
pub struct UserSpace {
    pub space: AddressSpace,
}

fn free_space(space: &mut AddressSpace) {
    for frame in space.release() {
        memory::free_frame(frame);
    }
}

fn alloc_space_frame(physical_offset: u64, space: &mut AddressSpace) -> Result<u64, &'static str> {
    let frame = memory::alloc_frame().ok_or("out of frames for user address space")?;
    space.add_frame(frame);
    unsafe {
        write_bytes((physical_offset + frame) as *mut u8, 0, PAGE_SIZE as usize);
    }
    Ok(frame)
}

fn get_or_create_tracked(
    parent: &mut PageTable,
    index: usize,
    physical_offset: u64,
    space: &mut AddressSpace,
    flags: PageTableFlags,
) -> Result<u64, &'static str> {
    let entry = &mut parent[PageTableIndex::new_truncate(index as u16)];
    if entry.is_unused() {
        let frame = alloc_space_frame(physical_offset, space)?;
        entry.set_addr(PhysAddr::new(frame), flags);
        Ok(frame)
    } else {
        if entry.flags().contains(PageTableFlags::HUGE_PAGE) {
            return Err("unexpected huge page in a page-table path");
        }
        Ok(entry.addr().as_u64())
    }
}

fn map_user_4k_tracked(
    pml4_phys: u64,
    physical_offset: u64,
    virt: u64,
    phys: u64,
    flags: PageTableFlags,
    space: &mut AddressSpace,
) -> Result<(), &'static str> {
    if virt % PAGE_SIZE != 0 || phys % PAGE_SIZE != 0 {
        return Err("user mapping is not page aligned");
    }
    let table_flags =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let pml4 = table_mut(pml4_phys, physical_offset);
    let pdpt_phys = get_or_create_tracked(pml4, pml4_index(virt), physical_offset, space, table_flags)?;
    let pdpt = table_mut(pdpt_phys, physical_offset);
    let pd_phys = get_or_create_tracked(pdpt, pdpt_index(virt), physical_offset, space, table_flags)?;
    let pd = table_mut(pd_phys, physical_offset);
    let pt_phys = get_or_create_tracked(pd, pd_index(virt), physical_offset, space, table_flags)?;
    let pt = table_mut(pt_phys, physical_offset);
    let entry = &mut pt[PageTableIndex::new_truncate(pt_index(virt) as u16)];
    if !entry.is_unused() {
        return Err("user virtual page is already mapped");
    }
    entry.set_addr(PhysAddr::new(phys), flags);
    Ok(())
}

fn create_empty_space() -> Result<UserSpace, &'static str> {
    let info = snapshot();
    if !info.active {
        return Err("page tables are not active");
    }
    let kernel_pml4 = kernel_pml4_phys();
    if kernel_pml4 == 0 {
        return Err("kernel PML4 is not recorded");
    }
    let mut space = AddressSpace::new(0);
    let result = (|| -> Result<(), &'static str> {
        let pml4_phys = alloc_space_frame(info.physical_offset, &mut space)?;
        space.pml4_phys = pml4_phys;
        // Share kernel mappings. Entry 0 holds user space. Shared kernel
        // entries stay supervisor-only because their flags have no USER bit.
        let kernel_table = table_ref(kernel_pml4, info.physical_offset);
        let user_table = table_mut(pml4_phys, info.physical_offset);
        for index in 1..512 {
            let source = &kernel_table[PageTableIndex::new_truncate(index as u16)];
            if !source.is_unused() {
                let destination = &mut user_table[PageTableIndex::new_truncate(index as u16)];
                destination.set_addr(source.addr(), source.flags());
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(UserSpace { space }),
        Err(error) => {
            free_space(&mut space);
            Err(error)
        }
    }
}

/// Builds a fresh address space and copies `code` into the user code page.
/// Used by the built-in legacy programs (`run hello`, `badptr`, `badcall`).
pub fn create_user_space(code: &[u8]) -> Result<UserSpace, &'static str> {
    if code.is_empty() || code.len() > PAGE_SIZE as usize {
        return Err("user program does not fit in one page");
    }
    let physical_offset = snapshot().physical_offset;
    let mut user = create_empty_space()?;
    let result = (|| -> Result<(), &'static str> {
        let pml4_phys = user.space.pml4_phys;
        let code_frame = alloc_space_frame(physical_offset, &mut user.space)?;
        unsafe {
            core::ptr::copy_nonoverlapping(
                code.as_ptr(),
                (physical_offset + code_frame) as *mut u8,
                code.len(),
            );
        }
        map_user_4k_tracked(
            pml4_phys,
            physical_offset,
            USER_CODE_BASE,
            code_frame,
            PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE,
            &mut user.space,
        )?;
        let stack_frame = alloc_space_frame(physical_offset, &mut user.space)?;
        map_user_4k_tracked(
            pml4_phys,
            physical_offset,
            USER_STACK_BASE,
            stack_frame,
            PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE,
            &mut user.space,
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        free_space(&mut user.space);
        return Err(error);
    }
    if !user.space.add_region(MemRegion {
        start: USER_CODE_BASE,
        end: USER_CODE_BASE + PAGE_SIZE,
        readable: true,
        writable: false,
        executable: true,
    }) || !user.space.add_region(MemRegion {
        start: USER_STACK_BASE,
        end: USER_STACK_BASE + PAGE_SIZE,
        readable: true,
        writable: true,
        executable: false,
    }) {
        free_space(&mut user.space);
        return Err("could not record user regions");
    }
    Ok(user)
}

/// Builds a fresh address space for a validated ELF64 image. Every page is
/// mapped with its own permissions (never writable and executable), BSS bytes
/// are already zero, the stack is four writable NX pages and the guard page
/// below the stack stays unmapped.
pub fn create_elf_space(image: &ElfImage, bytes: &[u8]) -> Result<UserSpace, &'static str> {
    let physical_offset = snapshot().physical_offset;
    let mut user = create_empty_space()?;
    let result = (|| -> Result<(), &'static str> {
        let pml4_phys = user.space.pml4_phys;
        for segment in image.segments() {
            if segment.memsz == 0 {
                continue;
            }
            let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
            if segment.perm.write {
                flags |= PageTableFlags::WRITABLE;
            }
            if !segment.perm.execute {
                flags |= PageTableFlags::NO_EXECUTE;
            }
            let pages = (segment.memsz + PAGE_SIZE - 1) / PAGE_SIZE;
            for page in 0..pages {
                let page_vaddr = segment.vaddr + page * PAGE_SIZE;
                let page_offset = page * PAGE_SIZE;
                let frame = alloc_space_frame(physical_offset, &mut user.space)?;
                if page_offset < segment.filesz {
                    let remaining = segment.filesz - page_offset;
                    let copy_len = remaining.min(PAGE_SIZE) as usize;
                    let file_offset = segment.offset as usize + page_offset as usize;
                    if file_offset + copy_len > bytes.len() {
                        return Err("segment data is outside the file");
                    }
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            bytes.as_ptr().add(file_offset),
                            (physical_offset + frame) as *mut u8,
                            copy_len,
                        );
                    }
                }
                map_user_4k_tracked(
                    pml4_phys,
                    physical_offset,
                    page_vaddr,
                    frame,
                    flags,
                    &mut user.space,
                )?;
            }
            let end = segment.vaddr.checked_add(segment.memsz).ok_or("segment range overflow")?;
            if !user.space.add_region(MemRegion {
                start: segment.vaddr,
                end,
                readable: true,
                writable: segment.perm.write,
                executable: segment.perm.execute,
            }) {
                return Err("overlapping ELF segments");
            }
        }
        for page in 0..ELF_STACK_PAGES {
            let virt = ELF_STACK_BOTTOM + page * PAGE_SIZE;
            let frame = alloc_space_frame(physical_offset, &mut user.space)?;
            map_user_4k_tracked(
                pml4_phys,
                physical_offset,
                virt,
                frame,
                PageTableFlags::PRESENT
                    | PageTableFlags::WRITABLE
                    | PageTableFlags::USER_ACCESSIBLE
                    | PageTableFlags::NO_EXECUTE,
                &mut user.space,
            )?;
        }
        if !user.space.add_region(MemRegion {
            start: ELF_STACK_BOTTOM,
            end: ELF_STACK_TOP,
            readable: true,
            writable: true,
            executable: false,
        }) {
            return Err("could not record the user stack");
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(user),
        Err(error) => {
            free_space(&mut user.space);
            Err(error)
        }
    }
}

/// Clones a user address space for `fork`: every mapped user page is copied
/// into a new frame in a fresh PML4, with the same permissions and regions.
/// Kernel entries are shared supervisor-only exactly like a new user space.
pub fn clone_user_space(parent: &UserSpace) -> Result<UserSpace, &'static str> {
    let physical_offset = snapshot().physical_offset;
    let mut child = create_empty_space()?;
    let result = (|| -> Result<(), &'static str> {
        let child_pml4 = child.space.pml4_phys;
        for region in parent.space.regions.clone() {
            let start = region.start & !(PAGE_SIZE - 1);
            let end = (region.end + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
            let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
            if region.writable {
                flags |= PageTableFlags::WRITABLE;
            }
            if !region.executable {
                flags |= PageTableFlags::NO_EXECUTE;
            }
            let mut virt = start;
            while virt < end {
                let phys = translate(parent.space.pml4_phys, physical_offset, virt)
                    .ok_or("fork: parent page is not mapped")?;
                let frame = alloc_space_frame(physical_offset, &mut child.space)?;
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        (physical_offset + phys) as *const u8,
                        (physical_offset + frame) as *mut u8,
                        PAGE_SIZE as usize,
                    );
                }
                map_user_4k_tracked(
                    child_pml4,
                    physical_offset,
                    virt,
                    frame,
                    flags,
                    &mut child.space,
                )?;
                virt += PAGE_SIZE;
            }
            if !child.space.add_region(region) {
                return Err("fork: overlapping user regions");
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(child),
        Err(error) => {
            free_space(&mut child.space);
            Err(error)
        }
    }
}

/// Frees the frames owned by a user address space. CR3 must not point at it.
pub fn destroy_user_space(space: UserSpace) {
    let mut user = space;
    free_space(&mut user.space);
}

/// Writes bytes into a validated writable user region (used to place argv
/// on the new stack). Returns false when the range is not writable.
pub fn write_user_memory(space: &UserSpace, vaddr: u64, bytes: &[u8]) -> bool {
    if space.space.pml4_phys == 0 {
        return false;
    }
    if !space.space.validate(vaddr, bytes.len() as u64, true) {
        return false;
    }
    let physical_offset = snapshot().physical_offset;
    for (index, &byte) in bytes.iter().enumerate() {
        let virt = vaddr + index as u64;
        let Some(phys) = translate(space.space.pml4_phys, physical_offset, virt) else {
            return false;
        };
        unsafe {
            *((physical_offset + phys) as *mut u8) = byte;
        }
    }
    true
}

/// Returns a copy of the current page-table state.
pub fn snapshot() -> VmmSnapshot {
    let info = *VMM.lock();
    VmmSnapshot {
        active: info.active,
        pml4_phys: info.pml4_phys,
        cr3_phys: info.cr3_phys,
        physical_offset: info.physical_offset,
        kernel_virt: info.kernel_virt,
        kernel_phys: info.kernel_phys,
        kernel_len: info.kernel_len,
        stack_virt: info.stack_virt,
        stack_len: info.stack_len,
        boot_info_virt: info.boot_info_virt,
        framebuffer_virt: info.framebuffer_virt,
        framebuffer_len: info.framebuffer_len,
        mapped_4k: info.mapped_4k,
        mapped_2m: info.mapped_2m,
        guard_page: GUARD_PAGE,
    }
}

/// Runs the controlled guard-page probe. The page-fault handler must recover
/// the fault and resume at the end of the probe.
pub fn guard_test() -> Result<GuardReport, &'static str> {
    let info = snapshot();
    if !info.active {
        return Err("page tables are not active");
    }
    if translate(info.pml4_phys, info.physical_offset, GUARD_PAGE).is_some() {
        return Err("guard page is mapped");
    }

    PROBE_ADDR.store(GUARD_PAGE, Ordering::Relaxed);
    interrupts::disable();
    PROBE_STATE.store(PROBE_ARMED, Ordering::Release);
    let _ = unsafe { aegis_guard_probe(GUARD_PAGE as *const u64) };
    let state = PROBE_STATE.swap(PROBE_IDLE, Ordering::AcqRel);
    interrupts::enable();

    if state == PROBE_RECOVERED {
        Ok(GuardReport {
            address: GUARD_PAGE,
        })
    } else {
        Err("guard probe did not fault")
    }
}

/// Called by the page-fault handler. Returns the resume address when the fault
/// is the armed guard-page probe; returns `None` for every other fault.
pub fn try_recover_guard_fault(fault_address: u64, rip: u64, error_code: u64) -> Option<u64> {
    if PROBE_STATE.load(Ordering::Acquire) != PROBE_ARMED {
        return None;
    }
    if fault_address != PROBE_ADDR.load(Ordering::Relaxed) {
        return None;
    }
    if rip != aegis_guard_probe as *const () as usize as u64 {
        return None;
    }
    // Bit 0 of the error code is the present bit. A not-present fault is an
    // unmapped page; a present fault would be a protection problem.
    if error_code & 1 != 0 {
        return None;
    }
    PROBE_STATE.store(PROBE_RECOVERED, Ordering::Release);
    Some(aegis_guard_probe_end as *const () as usize as u64)
}

fn map_physical_window(
    pml4_phys: u64,
    physical_offset: u64,
    mapped_4k: &mut u64,
    mapped_2m: &mut u64,
) -> Result<(), &'static str> {
    if physical_offset % HUGE_PAGE_SIZE == 0 {
        let pages = PHYSICAL_WINDOW_BYTES / HUGE_PAGE_SIZE;
        for page in 0..pages {
            let virt = physical_offset + page * HUGE_PAGE_SIZE;
            let phys = page * HUGE_PAGE_SIZE;
            map_2m(pml4_phys, physical_offset, virt, phys, PHYSICAL_FLAGS)?;
            *mapped_2m += 1;
        }
    } else {
        // Rare fallback: the bootloader chose an offset that is not 2 MiB
        // aligned, so 2 MiB pages cannot express `offset + phys -> phys`.
        let pages = PHYSICAL_WINDOW_BYTES / PAGE_SIZE;
        for page in 0..pages {
            let virt = physical_offset + page * PAGE_SIZE;
            let phys = page * PAGE_SIZE;
            map_4k(pml4_phys, physical_offset, virt, phys, PHYSICAL_FLAGS)?;
            *mapped_4k += 1;
        }
    }
    Ok(())
}

fn alloc_table_frame(physical_offset: u64) -> Result<u64, &'static str> {
    let frame = memory::alloc_frame().ok_or("out of frames for page tables")?;
    let virt = physical_offset + frame;
    unsafe {
        write_bytes(virt as *mut u8, 0, PAGE_SIZE as usize);
    }
    Ok(frame)
}

fn table_mut(phys: u64, physical_offset: u64) -> &'static mut PageTable {
    unsafe { &mut *((physical_offset + phys) as *mut PageTable) }
}

fn table_ref(phys: u64, physical_offset: u64) -> &'static PageTable {
    unsafe { &*((physical_offset + phys) as *const PageTable) }
}

fn get_or_create(
    parent: &mut PageTable,
    index: usize,
    physical_offset: u64,
) -> Result<u64, &'static str> {
    get_or_create_with_flags(
        parent,
        index,
        physical_offset,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    )
}

fn get_or_create_with_flags(
    parent: &mut PageTable,
    index: usize,
    physical_offset: u64,
    flags: PageTableFlags,
) -> Result<u64, &'static str> {
    let entry = &mut parent[PageTableIndex::new_truncate(index as u16)];
    if entry.is_unused() {
        let frame = alloc_table_frame(physical_offset)?;
        entry.set_addr(PhysAddr::new(frame), flags);
        Ok(frame)
    } else {
        if entry.flags().contains(PageTableFlags::HUGE_PAGE) {
            return Err("unexpected huge page in a page-table path");
        }
        Ok(entry.addr().as_u64())
    }
}

#[allow(dead_code)]
fn map_user_4k(
    pml4_phys: u64,
    physical_offset: u64,
    virt: u64,
    phys: u64,
    flags: PageTableFlags,
) -> Result<(), &'static str> {
    if virt % PAGE_SIZE != 0 || phys % PAGE_SIZE != 0 {
        return Err("user mapping is not page aligned");
    }
    let table_flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let pml4 = table_mut(pml4_phys, physical_offset);
    let pdpt_phys = get_or_create_with_flags(pml4, pml4_index(virt), physical_offset, table_flags)?;
    let pdpt = table_mut(pdpt_phys, physical_offset);
    let pd_phys = get_or_create_with_flags(pdpt, pdpt_index(virt), physical_offset, table_flags)?;
    let pd = table_mut(pd_phys, physical_offset);
    let pt_phys = get_or_create_with_flags(pd, pd_index(virt), physical_offset, table_flags)?;
    let pt = table_mut(pt_phys, physical_offset);
    let entry = &mut pt[PageTableIndex::new_truncate(pt_index(virt) as u16)];
    if !entry.is_unused() {
        return Err("user virtual page is already mapped");
    }
    entry.set_addr(PhysAddr::new(phys), flags);
    Ok(())
}

#[allow(dead_code)]
fn alloc_tracked_frame(
    physical_offset: u64,
    frames: &mut [u64; USER_FRAME_SLOTS],
    frame_count: &mut usize,
) -> Result<u64, &'static str> {
    let frame = memory::alloc_frame().ok_or("out of frames for user address space")?;
    if *frame_count >= frames.len() {
        memory::free_frame(frame);
        return Err("user address space uses too many frames");
    }
    frames[*frame_count] = frame;
    *frame_count += 1;
    unsafe {
        write_bytes((physical_offset + frame) as *mut u8, 0, PAGE_SIZE as usize);
    }
    Ok(frame)
}

fn map_4k(
    pml4_phys: u64,
    physical_offset: u64,
    virt: u64,
    phys: u64,
    flags: PageTableFlags,
) -> Result<(), &'static str> {
    if virt % PAGE_SIZE != 0 || phys % PAGE_SIZE != 0 {
        return Err("4 KiB mapping is not page aligned");
    }
    let pml4 = table_mut(pml4_phys, physical_offset);
    let pdpt_phys = get_or_create(pml4, pml4_index(virt), physical_offset)?;
    let pdpt = table_mut(pdpt_phys, physical_offset);
    let pd_phys = get_or_create(pdpt, pdpt_index(virt), physical_offset)?;
    let pd = table_mut(pd_phys, physical_offset);
    let pt_phys = get_or_create(pd, pd_index(virt), physical_offset)?;
    let pt = table_mut(pt_phys, physical_offset);
    let entry = &mut pt[PageTableIndex::new_truncate(pt_index(virt) as u16)];
    if !entry.is_unused() {
        return Err("virtual page is already mapped");
    }
    entry.set_addr(PhysAddr::new(phys), flags);
    Ok(())
}

fn map_2m(
    pml4_phys: u64,
    physical_offset: u64,
    virt: u64,
    phys: u64,
    flags: PageTableFlags,
) -> Result<(), &'static str> {
    if virt % HUGE_PAGE_SIZE != 0 || phys % HUGE_PAGE_SIZE != 0 {
        return Err("2 MiB mapping is not huge-page aligned");
    }
    let pml4 = table_mut(pml4_phys, physical_offset);
    let pdpt_phys = get_or_create(pml4, pml4_index(virt), physical_offset)?;
    let pdpt = table_mut(pdpt_phys, physical_offset);
    let pd_phys = get_or_create(pdpt, pdpt_index(virt), physical_offset)?;
    let pd = table_mut(pd_phys, physical_offset);
    let entry = &mut pd[PageTableIndex::new_truncate(pd_index(virt) as u16)];
    if !entry.is_unused() {
        return Err("virtual 2 MiB page is already mapped");
    }
    entry.set_addr(PhysAddr::new(phys), flags | PageTableFlags::HUGE_PAGE);
    Ok(())
}

fn translate(pml4_phys: u64, physical_offset: u64, virt: u64) -> Option<u64> {
    let pml4 = table_ref(pml4_phys, physical_offset);
    let e4 = &pml4[PageTableIndex::new_truncate(pml4_index(virt) as u16)];
    if !e4.flags().contains(PageTableFlags::PRESENT) {
        return None;
    }
    let pdpt = table_ref(e4.addr().as_u64(), physical_offset);
    let e3 = &pdpt[PageTableIndex::new_truncate(pdpt_index(virt) as u16)];
    if !e3.flags().contains(PageTableFlags::PRESENT) {
        return None;
    }
    if e3.flags().contains(PageTableFlags::HUGE_PAGE) {
        return Some(e3.addr().as_u64() + (virt & (GIGA_PAGE_SIZE - 1)));
    }
    let pd = table_ref(e3.addr().as_u64(), physical_offset);
    let e2 = &pd[PageTableIndex::new_truncate(pd_index(virt) as u16)];
    if !e2.flags().contains(PageTableFlags::PRESENT) {
        return None;
    }
    if e2.flags().contains(PageTableFlags::HUGE_PAGE) {
        return Some(e2.addr().as_u64() + (virt & (HUGE_PAGE_SIZE - 1)));
    }
    let pt = table_ref(e2.addr().as_u64(), physical_offset);
    let e1 = &pt[PageTableIndex::new_truncate(pt_index(virt) as u16)];
    if !e1.flags().contains(PageTableFlags::PRESENT) {
        return None;
    }
    Some(e1.addr().as_u64() + (virt & (PAGE_SIZE - 1)))
}

mod usz {
    pub fn is_zero(value: u64) -> bool {
        value == 0
    }
}

fn pml4_index(virt: u64) -> usize {
    ((virt >> 39) & 0x1ff) as usize
}

fn pdpt_index(virt: u64) -> usize {
    ((virt >> 30) & 0x1ff) as usize
}

fn pd_index(virt: u64) -> usize {
    ((virt >> 21) & 0x1ff) as usize
}

fn pt_index(virt: u64) -> usize {
    ((virt >> 12) & 0x1ff) as usize
}

fn align_down(value: u64, align: u64) -> u64 {
    value & !(align - 1)
}

fn align_up(value: u64, align: u64) -> u64 {
    (value + (align - 1)) & !(align - 1)
}
