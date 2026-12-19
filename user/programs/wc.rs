#![no_std]
#![no_main]

use aegis_user::{arg, eprint, print, print_usize, sys_close, sys_open, sys_read, OPEN_READ};

// Kept in .bss to exercise the kernel's BSS zeroing and read-write segment mapping.
static mut BUFFER: [u8; 4096] = [0; 4096];

fn is_space(byte: u8) -> bool {
    byte == b' ' || byte == b'\t' || byte == b'\n' || byte == b'\r'
}

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    let (fd, opened, path) = match unsafe { arg(argc, argv, 1) } {
        Some(path) => {
            let fd = sys_open(path.as_bytes(), OPEN_READ);
            if fd < 0 {
                if fd == -10 {
                    eprint("wc: Permission denied: ");
                } else {
                    eprint("wc: cannot open ");
                }
                eprint(path);
                eprint("\n");
                return 1;
            }
            (fd as u64, true, path)
        }
        None => (0, false, "-"),
    };
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(BUFFER) };
    let mut lines = 0usize;
    let mut words = 0usize;
    let mut bytes = 0usize;
    let mut in_word = false;
    loop {
        let count = sys_read(fd, buffer.as_mut_ptr(), buffer.len() as u64);
        if count < 0 {
            eprint("wc: read error\n");
            if opened {
                let _ = sys_close(fd);
            }
            return 1;
        }
        if count == 0 {
            break;
        }
        for &byte in &buffer[..count as usize] {
            bytes += 1;
            if byte == b'\n' {
                lines += 1;
            }
            if is_space(byte) {
                in_word = false;
            } else if !in_word {
                in_word = true;
                words += 1;
            }
        }
    }
    if opened {
        let _ = sys_close(fd);
    }
    print_usize(lines);
    print(" ");
    print_usize(words);
    print(" ");
    print_usize(bytes);
    print(" ");
    print(path);
    print("\n");
    0
}
