#![no_std]
#![no_main]

use aegis_user::{arg, print, print_usize, sys_kill, SIGTERM};

fn parse_u64(text: &str) -> Option<u64> {
    let mut value = 0u64;
    if text.is_empty() {
        return None;
    }
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((byte - b'0') as u64)?;
    }
    Some(value)
}

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    let Some(pid_text) = (unsafe { arg(argc, argv, 1) }) else {
        print("sigtest: usage: sigtest <pid> [signal]\n");
        return 1;
    };
    let Some(pid) = parse_u64(pid_text) else {
        print("sigtest: bad pid\n");
        return 1;
    };
    let signal = unsafe { arg(argc, argv, 2) }
        .and_then(parse_u64)
        .unwrap_or(SIGTERM);
    let result = sys_kill(pid, signal);
    if result == 0 {
        print("sigtest: kill returned 0\n");
        0
    } else {
        print("sigtest: kill returned ");
        print_usize((-result) as usize);
        print("\n");
        if result == -10 {
            10
        } else {
            1
        }
    }
}
