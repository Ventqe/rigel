#![no_std]
#![no_main]

use aegis_user::write_all;

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    let _ = write_all(1, b"Hello from Aegis user program!\n");
    0
}
