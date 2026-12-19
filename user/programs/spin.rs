#![no_std]
#![no_main]

use aegis_user::{print, sys_getpid, sys_yield};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    print("spin: started pid ");
    let pid = sys_getpid();
    if pid >= 0 {
        print_pid(pid as usize);
    } else {
        print("-1");
    }
    print("\n");
    loop {
        sys_yield();
    }
}

fn print_pid(pid: usize) {
    let mut digits = [0u8; 24];
    let mut count = 0usize;
    let mut value = pid;
    if value == 0 {
        print("0");
        return;
    }
    while value > 0 {
        digits[count] = b'0' + (value % 10) as u8;
        value /= 10;
        count += 1;
    }
    let mut text = [0u8; 24];
    for index in 0..count {
        text[index] = digits[count - 1 - index];
    }
    let _ = aegis_user::write_all(1, &text[..count]);
}
