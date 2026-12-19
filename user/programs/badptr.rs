#![no_std]
#![no_main]

use aegis_user::sys_yield;

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    // Read address 0 on purpose. The kernel must kill only this program.
    unsafe {
        let value = core::ptr::read_volatile(0x0 as *const u64);
        core::hint::black_box(value);
    }
    loop {
        sys_yield();
    }
}
