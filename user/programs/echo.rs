#![no_std]
#![no_main]

use aegis_user::{arg, print, write_all};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    let mut first = true;
    for index in 1..argc {
        if let Some(part) = unsafe { arg(argc, argv, index) } {
            if !first {
                print(" ");
            }
            first = false;
            print(part);
        }
    }
    let _ = write_all(1, b"\n");
    0
}
