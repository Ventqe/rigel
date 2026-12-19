#![no_std]
#![no_main]

use aegis_user::{arg, eprint, sys_close, sys_open, sys_read, write_all, OPEN_READ};

// Kept in .bss to exercise the kernel's BSS zeroing and read-write segment mapping.
static mut BUFFER: [u8; 4096] = [0; 4096];

#[unsafe(no_mangle)]
pub extern "C" fn user_main(argc: usize, argv: *const *const u8) -> i32 {
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(BUFFER) };
    let (fd, opened) = match unsafe { arg(argc, argv, 1) } {
        Some(path) => {
            let fd = sys_open(path.as_bytes(), OPEN_READ);
            if fd < 0 {
                if fd == -10 {
                    eprint(format_denied("cat", path).as_str());
                } else {
                    eprint(format_open("cat", path).as_str());
                }
                return 1;
            }
            (fd as u64, true)
        }
        None => (0, false),
    };
    loop {
        let count = sys_read(fd, buffer.as_mut_ptr(), buffer.len() as u64);
        if count < 0 {
            eprint("cat: read error\n");
            if opened {
                let _ = sys_close(fd);
            }
            return 1;
        }
        if count == 0 {
            break;
        }
        if write_all(1, &buffer[..count as usize]) < 0 {
            if opened {
                let _ = sys_close(fd);
            }
            return 1;
        }
    }
    if opened {
        let _ = sys_close(fd);
    }
    0
}

fn format_denied(tool: &str, path: &str) -> alloc_string::Text {
    let mut text = alloc_string::Text::new();
    text.push(tool);
    text.push(": Permission denied: ");
    text.push(path);
    text.push("\n");
    text
}

fn format_open(tool: &str, path: &str) -> alloc_string::Text {
    let mut text = alloc_string::Text::new();
    text.push(tool);
    text.push(": cannot open ");
    text.push(path);
    text.push("\n");
    text
}

mod alloc_string {
    pub struct Text {
        bytes: [u8; 256],
        len: usize,
    }
    impl Text {
        pub fn new() -> Self {
            Self { bytes: [0; 256], len: 0 }
        }
        pub fn push(&mut self, part: &str) {
            for &byte in part.as_bytes() {
                if self.len < self.bytes.len() {
                    self.bytes[self.len] = byte;
                    self.len += 1;
                }
            }
        }
        pub fn as_str(&self) -> &str {
            core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
        }
    }
}
