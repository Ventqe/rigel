//! Global Descriptor Table and Task State Segment setup.
//!
//! Long mode does not use segmentation for memory protection, but the CPU
//! still needs a valid GDT. The TSS gives the double-fault handler a known
//! good stack through the Interrupt Stack Table (IST). It also gives ring 3
//! code a kernel stack through privilege stack 0 (RSP0) when a syscall or
//! interrupt enters the kernel.

use core::ptr::{addr_of, addr_of_mut};

use x86_64::VirtAddr;
use x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable};
use x86_64::structures::tss::TaskStateSegment;

pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;
/// Selector of the kernel code segment in our GDT (entry 1).
pub const KERNEL_CODE_SELECTOR: u16 = 0x08;
/// Selector of the kernel data segment in our GDT (entry 2).
pub const KERNEL_DATA_SELECTOR: u16 = 0x10;
/// Selector of the ring 3 code segment in our GDT (entry 3).
pub const USER_CODE_SELECTOR: u16 = 0x18;
/// Selector of the ring 3 data segment in our GDT (entry 4).
pub const USER_DATA_SELECTOR: u16 = 0x20;

const DOUBLE_FAULT_STACK_SIZE: usize = 4096 * 5;
/// Dedicated kernel stack that ring 3 interrupts and syscalls enter through TSS RSP0.
pub const USER_KERNEL_STACK_SIZE: usize = 32 * 1024;

static mut TSS: TaskStateSegment = TaskStateSegment::new();
static mut GDT: GlobalDescriptorTable = GlobalDescriptorTable::new();
static mut DOUBLE_FAULT_STACK: [u8; DOUBLE_FAULT_STACK_SIZE] = [0; DOUBLE_FAULT_STACK_SIZE];
/// One kernel stack per user process slot (scheduler tasks 3..7).
pub const USER_KERNEL_STACK_COUNT: usize = kernel::proc::MAX_USER_PROCESSES;
static mut USER_KERNEL_STACKS: [[u8; USER_KERNEL_STACK_SIZE]; USER_KERNEL_STACK_COUNT] =
    [[0; USER_KERNEL_STACK_SIZE]; USER_KERNEL_STACK_COUNT];

/// Bottom address of the kernel stack used for ring 3 entries of `slot`.
pub fn user_kernel_stack_bottom_for(slot: usize) -> u64 {
    let index = slot.min(USER_KERNEL_STACK_COUNT - 1);
    unsafe { addr_of!(USER_KERNEL_STACKS[index]) as u64 }
}

/// Top address of the kernel stack used for ring 3 entries of `slot`.
pub fn user_kernel_stack_top_for(slot: usize) -> u64 {
    let bottom = user_kernel_stack_bottom_for(slot);
    (bottom + USER_KERNEL_STACK_SIZE as u64) & !0xf
}

/// Points TSS privilege stack 0 at the kernel stack of the user task that is
/// about to run. Called with interrupts disabled (inside the timer IRQ or
/// during task setup).
pub fn set_user_kernel_stack(top: u64) {
    unsafe {
        let tss = &mut *addr_of_mut!(TSS);
        tss.privilege_stack_table[0] = VirtAddr::new(top);
    }
}

/// Installs Aegis's own GDT, reloads the segment registers and loads the TSS.
pub fn init() {
    unsafe {
        // Give the double-fault handler its own stack.
        let tss = &mut *addr_of_mut!(TSS);
        let stack_start = addr_of_mut!(DOUBLE_FAULT_STACK) as u64;
        let stack_top = (stack_start + DOUBLE_FAULT_STACK_SIZE as u64) & !0xf;
        tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = VirtAddr::new(stack_top);
        // Ring 3 syscalls and interrupts switch to this kernel stack.
        tss.privilege_stack_table[0] = VirtAddr::new(user_kernel_stack_top_for(0));

        let gdt = &mut *addr_of_mut!(GDT);
        let code_selector = gdt.append(Descriptor::kernel_code_segment());
        let data_selector = gdt.append(Descriptor::kernel_data_segment());
        let _user_code_selector = gdt.append(Descriptor::user_code_segment());
        let _user_data_selector = gdt.append(Descriptor::user_data_segment());
        let tss_selector = gdt.append(Descriptor::tss_segment(&*addr_of!(TSS)));

        gdt.load();
        CS::set_reg(code_selector);
        SS::set_reg(data_selector);
        DS::set_reg(data_selector);
        ES::set_reg(data_selector);
        load_tss(tss_selector);
    }
}
