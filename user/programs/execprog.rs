#![no_std]
#![no_main]

use aegis_user::{arg, print, print_usize, sys_exec};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    let path = unsafe { arg(argc, argv, 1) }.unwrap_or("/bin/hello");
    print("execprog: replacing image with ");
    print(path);
    print("\n");
    let result = sys_exec(path, &[]);
    print("execprog: exec failed code ");
    if result < 0 {
        print_usize((-result) as usize);
    } else {
        print("0");
    }
    print("\n");
    1
}
