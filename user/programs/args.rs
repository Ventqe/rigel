#![no_std]
#![no_main]

use aegis_user::{arg, print, print_usize};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    print("argc = ");
    print_usize(argc);
    print("\n");
    for index in 0..argc {
        print("arg[");
        print_usize(index);
        print("] = ");
        let text = unsafe { arg(argc, argv, index) }.unwrap_or("");
        print(text);
        print("\n");
    }
    0
}
