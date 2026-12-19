//! Interrupt Descriptor Table, legacy PIC, PIT timer and PS/2 keyboard IRQs.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use kernel::keyboard::KeyboardDecoder;
use x86_64::PrivilegeLevel;
use x86_64::VirtAddr;
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

use crate::gdt;
use crate::serial;
use crate::sync::SpinLock;
use crate::tasks;
use crate::vmm;

const PIC1_COMMAND: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_COMMAND: u16 = 0xa0;
const PIC2_DATA: u16 = 0xa1;
const PIC_EOI: u8 = 0x20;

const PIT_CHANNEL0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
const PIT_FREQUENCY: u32 = 1_193_182;
pub const TIMER_HZ: u32 = 100;

const KEYBOARD_DATA_PORT: u16 = 0x60;

static mut IDT: InterruptDescriptorTable = InterruptDescriptorTable::new();

static TICKS: AtomicU64 = AtomicU64::new(0);
static KEYBOARD: SpinLock<KeyboardDecoder> = SpinLock::new(KeyboardDecoder::new());

const KEY_QUEUE_SIZE: usize = 64;

/// Single-producer (keyboard IRQ) / single-consumer (shell) byte queue.
struct KeyQueue {
    buffer: UnsafeCell<[u8; KEY_QUEUE_SIZE]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

unsafe impl Sync for KeyQueue {}

impl KeyQueue {
    const fn new() -> Self {
        Self {
            buffer: UnsafeCell::new([0; KEY_QUEUE_SIZE]),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn push(&self, byte: u8) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let next = (head + 1) % KEY_QUEUE_SIZE;
        if next == tail {
            return false;
        }
        unsafe { (*self.buffer.get())[head] = byte };
        self.head.store(next, Ordering::Release);
        true
    }

    fn pop(&self) -> Option<u8> {
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed);
        if head == tail {
            return None;
        }
        let byte = unsafe { (*self.buffer.get())[tail] };
        self.tail.store((tail + 1) % KEY_QUEUE_SIZE, Ordering::Release);
        Some(byte)
    }
}

static KEY_QUEUE: KeyQueue = KeyQueue::new();

/// Loads the IDT, remaps the PIC, starts the PIT at 100 Hz, and unmasks the
/// timer and keyboard IRQs. Interrupts stay disabled until the caller enables
/// them after all boot setup is complete.
pub fn init() {
    unsafe {
        let idt = &mut *core::ptr::addr_of_mut!(IDT);

        // CPU exceptions without an error code.
        idt.divide_error.set_handler_fn(divide_error_handler);
        idt.debug.set_handler_fn(exception_handler);
        idt.non_maskable_interrupt
            .set_handler_fn(exception_handler);
        idt.breakpoint.set_handler_fn(breakpoint_handler);
        idt.overflow.set_handler_fn(exception_handler);
        idt.bound_range_exceeded
            .set_handler_fn(exception_handler);
        idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
        // Vector 9 (coprocessor segment overrun) is reserved on x86_64 and
        // its IDT field is private in the x86_64 crate.
        idt.x87_floating_point.set_handler_fn(exception_handler);
        idt.simd_floating_point.set_handler_fn(exception_handler);
        idt.virtualization.set_handler_fn(exception_handler);
        idt.hv_injection_exception
            .set_handler_fn(exception_handler);

        // CPU exceptions that push an error code. These fields only accept a
        // handler with an error-code parameter.
        idt.double_fault
            .set_handler_fn(double_fault_handler)
            .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
        idt.invalid_tss.set_handler_fn(exception_with_code_handler);
        idt.segment_not_present
            .set_handler_fn(exception_with_code_handler);
        idt.stack_segment_fault
            .set_handler_fn(exception_with_code_handler);
        idt.general_protection_fault
            .set_handler_fn(exception_with_code_handler);
        idt.page_fault.set_handler_fn(page_fault_handler);
        idt.alignment_check
            .set_handler_fn(exception_with_code_handler);
        idt.cp_protection_exception
            .set_handler_fn(exception_with_code_handler);
        idt.vmm_communication_exception
            .set_handler_fn(exception_with_code_handler);
        idt.security_exception
            .set_handler_fn(exception_with_code_handler);
        idt.machine_check.set_handler_fn(machine_check_handler);

        // Hardware IRQs after the PIC remap: vectors 32..=47.
        for vector in 32..48 {
            idt[vector].set_handler_fn(irq_default_handler);
        }
        idt[32].set_handler_fn(timer_interrupt_handler);
        idt[33].set_handler_fn(keyboard_interrupt_handler);
        // IRQ12 (vector 44) is the PS/2 mouse on the auxiliary port.
        idt[44].set_handler_fn(mouse_interrupt_handler);

        // User syscalls enter through int 0x80. The gate must be callable from
        // ring 3. The handler is our assembly stub, which saves registers and
        // calls the Rust syscall dispatch function.
        idt[0x80]
            .set_handler_addr(VirtAddr::new(crate::user::syscall_entry_addr()))
            .set_privilege_level(PrivilegeLevel::Ring3);

        idt.load();
    }

    unsafe {
        remap_pic();
        init_pit(TIMER_HZ);
        // Unmask IRQ0 (timer), IRQ1 (keyboard) and IRQ2 (cascade) on the
        // master PIC: 0xF8 = 1111_1000b. On the slave PIC unmask only IRQ12
        // (slave line 4): 0xEF = 1110_1111b. All other lines stay masked.
        outb(PIC1_DATA, 0xf8);
        outb(PIC2_DATA, 0xef);
    }
}

pub fn enable() {
    unsafe { asm!("sti", options(nomem, nostack, preserves_flags)) };
}

pub fn disable() {
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Waits for `count` timer ticks using `hlt`.
///
/// The spin limit is a safety net so a broken timer cannot hang the boot
/// screen forever.
pub fn wait_ticks(count: u64) {
    let start = TICKS.load(Ordering::Relaxed);
    let mut spins = 0u64;
    while TICKS.load(Ordering::Relaxed).wrapping_sub(start) < count {
        x86_64::instructions::hlt();
        spins += 1;
        if spins > 200_000_000 {
            break;
        }
    }
}

/// Gets the next byte typed on the PS/2 keyboard, if one is waiting.
pub fn pop_key() -> Option<u8> {
    KEY_QUEUE.pop()
}

/// Removes one Ctrl+C marker from the keyboard queue (other keys stay in
/// order) and reports whether it was present. Used by the foreground wait
/// loops for both the text shell and the GUI Terminal.
pub fn take_ctrl_c() -> bool {
    let mut kept = [0u8; 64];
    let mut kept_len = 0usize;
    let mut found = false;
    while let Some(byte) = KEY_QUEUE.pop() {
        if byte == kernel::keyboard::KEY_CTRL_C {
            found = true;
            continue;
        }
        if kept_len < kept.len() {
            kept[kept_len] = byte;
            kept_len += 1;
        } else {
            KEY_QUEUE.push(byte);
        }
    }
    for byte in &kept[..kept_len] {
        KEY_QUEUE.push(*byte);
    }
    found
}

/// Halts the CPU forever with interrupts disabled.
pub fn halt_forever() -> ! {
    loop {
        unsafe {
            asm!(
                "cli",
                "hlt",
                options(nomem, nostack, preserves_flags)
            );
        }
    }
}

unsafe fn remap_pic() {
    unsafe {
        // ICW1: start initialization in cascade mode.
        outb(PIC1_COMMAND, 0x11);
        io_wait();
        outb(PIC2_COMMAND, 0x11);
        io_wait();

        // ICW2: vector offsets. Master starts at 32, slave at 40.
        outb(PIC1_DATA, 0x20);
        io_wait();
        outb(PIC2_DATA, 0x28);
        io_wait();

        // ICW3: slave is on IRQ2 of the master.
        outb(PIC1_DATA, 0x04);
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();

        // ICW4: 8086 mode, normal EOI.
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();

        // Mask everything until the IDT and handlers are ready.
        outb(PIC1_DATA, 0xff);
        outb(PIC2_DATA, 0xff);
    }
}

unsafe fn init_pit(hz: u32) {
    let divisor = (PIT_FREQUENCY / hz).clamp(1, 65_535) as u16;
    unsafe {
        // Channel 0, lobyte/hibyte, mode 3 (square wave), binary.
        outb(PIT_COMMAND, 0x36);
        outb(PIT_CHANNEL0, (divisor & 0xff) as u8);
        outb(PIT_CHANNEL0, (divisor >> 8) as u8);
    }
}

unsafe fn io_wait() {
    unsafe { outb(0x80, 0) };
}

unsafe fn eoi_master() {
    unsafe { outb(PIC1_COMMAND, PIC_EOI) };
}

extern "x86-interrupt" fn timer_interrupt_handler(_frame: InterruptStackFrame) {
    TICKS.fetch_add(1, Ordering::Relaxed);
    unsafe { eoi_master() };
    // The scheduler may switch to another task here. Each task keeps its own
    // interrupt frame on its own stack, so the switch is safe inside the IRQ.
    tasks::on_tick();
}

extern "x86-interrupt" fn keyboard_interrupt_handler(_frame: InterruptStackFrame) {
    let scancode = unsafe { inb(KEYBOARD_DATA_PORT) };
    if let Some(byte) = KEYBOARD.lock().feed(scancode) {
        let _ = KEY_QUEUE.push(byte);
    }
    unsafe { eoi_master() };
}

extern "x86-interrupt" fn mouse_interrupt_handler(_frame: InterruptStackFrame) {
    crate::mouse_driver::on_irq();
    // IRQ12 comes through the slave PIC, so acknowledge the slave first and
    // then the master cascade line.
    unsafe {
        outb(PIC2_COMMAND, PIC_EOI);
        outb(PIC1_COMMAND, PIC_EOI);
    }
}

extern "x86-interrupt" fn irq_default_handler(_frame: InterruptStackFrame) {
    // All IRQs except the timer and keyboard are masked. Acknowledge both PICs
    // so an unexpected interrupt cannot wedge the system.
    unsafe {
        outb(PIC2_COMMAND, PIC_EOI);
        outb(PIC1_COMMAND, PIC_EOI);
    }
}

extern "x86-interrupt" fn breakpoint_handler(frame: InterruptStackFrame) {
    serial::raw_fmt(format_args!(
        "\n[debug] breakpoint at {:#018x} (continuing)\n",
        frame.instruction_pointer.as_u64()
    ));
}

extern "x86-interrupt" fn divide_error_handler(frame: InterruptStackFrame) {
    if frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        crate::user::user_fault_exception("divide error", frame.instruction_pointer.as_u64());
    }
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: divide error at {:#018x}\nKernel halted.\n",
        frame.instruction_pointer.as_u64()
    ));
    halt_forever();
}

extern "x86-interrupt" fn invalid_opcode_handler(frame: InterruptStackFrame) {
    if frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        crate::user::user_fault_exception("invalid opcode", frame.instruction_pointer.as_u64());
    }
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: invalid opcode at {:#018x}\nKernel halted.\n",
        frame.instruction_pointer.as_u64()
    ));
    halt_forever();
}

extern "x86-interrupt" fn exception_handler(frame: InterruptStackFrame) {
    if frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        crate::user::user_fault_exception("unexpected exception", frame.instruction_pointer.as_u64());
    }
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: unexpected exception at {:#018x}\nKernel halted.\n",
        frame.instruction_pointer.as_u64()
    ));
    halt_forever();
}

extern "x86-interrupt" fn exception_with_code_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    if frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        crate::user::user_fault_exception_with_code(
            "CPU exception",
            frame.instruction_pointer.as_u64(),
            error_code,
        );
    }
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: fault at {:#018x}, error code {:#x}\nKernel halted.\n",
        frame.instruction_pointer.as_u64(),
        error_code
    ));
    halt_forever();
}

extern "x86-interrupt" fn double_fault_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: DOUBLE FAULT at {:#018x}, error code {:#x}\nKernel halted.\n",
        frame.instruction_pointer.as_u64(),
        error_code
    ));
    halt_forever();
}

extern "x86-interrupt" fn page_fault_handler(
    mut frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    let fault_address = Cr2::read()
        .map(|address| address.as_u64())
        .unwrap_or(0);
    let rip = frame.instruction_pointer.as_u64();

    // A controlled guard-page probe is the only recoverable page fault.
    if let Some(resume_rip) =
        vmm::try_recover_guard_fault(fault_address, rip, error_code.bits())
    {
        serial::raw_fmt(format_args!(
            "\nPAGE FAULT (recovered): guard page {:#x} is not mapped; read at {:#x}. Resuming.\n",
            fault_address, rip
        ));
        unsafe {
            let mut value = frame.as_mut();
            let mut inner = value.read();
            inner.instruction_pointer = VirtAddr::new(resume_rip);
            value.write(inner);
        }
        return;
    }

    if frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        crate::user::user_fault_page(fault_address, rip, error_code.bits());
    }

    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    serial::raw_fmt(format_args!(
        "\nCPU EXCEPTION: page fault at {:#018x}, accessed {:#018x}, error {:?}\nKernel halted.\n",
        rip, fault_address, error_code
    ));
    halt_forever();
}

extern "x86-interrupt" fn machine_check_handler(_frame: InterruptStackFrame) -> ! {
    serial::raw_str("\nCPU EXCEPTION: machine check\nKernel halted.\n");
    halt_forever();
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    unsafe {
        asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        asm!(
            "in al, dx",
            out("al") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}
