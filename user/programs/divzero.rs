#![no_std]
#![no_main]

use aegis_user::sys_yield;

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    // Execute a real `div` with a zero divisor so the CPU raises #DE.
    unsafe {
        core::arch::asm!(
            "xor edx, edx",
            "mov eax, 100",
            "mov ecx, 0",
            "div ecx",
            options(nostack)
        );
    }
    loop {
        sys_yield();
    }
}
