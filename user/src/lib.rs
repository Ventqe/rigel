//! Aegis user program library: tiny no_std wrappers around the `int 0x80`
//! syscall interface (Aegis milestone 12).
//!
//! Syscall numbers match `kernel/src/syscall.rs`:
//! 1 write, 2 exit, 3 yield, 4 getpid, 5 ticks, 6 read, 7 open, 8 close,
//! 9 fork, 10 exec, 11 waitpid, 12 kill.

#![no_std]
#![allow(dead_code)]

use core::arch::global_asm;
use core::panic::PanicInfo;

/// Open a file for reading (must exist).
pub const OPEN_READ: u64 = 0;
/// Open or create a file for writing (truncates an existing file).
pub const OPEN_WRITE: u64 = 1;
/// Open or create a file for appending.
pub const OPEN_APPEND: u64 = 2;

/// Error: the syscall number is not in the table.
pub const ERR_BAD_SYSCALL: i64 = -1;
/// Error: a user pointer is outside this program's mapped pages.
pub const ERR_BAD_POINTER: i64 = -2;
/// Error: the file descriptor is not valid for this program.
pub const ERR_BAD_FD: i64 = -3;
/// Error: the request is too large.
pub const ERR_TOO_LARGE: i64 = -4;
/// Error: another argument is invalid.
pub const ERR_BAD_ARG: i64 = -5;
/// Error: the path was not found.
pub const ERR_NOT_FOUND: i64 = -6;
/// Error: the filesystem returned an error.
pub const ERR_IO: i64 = -7;
/// Error: the handle table is full.
pub const ERR_HANDLES_FULL: i64 = -8;
/// Error: the handle is not writable.
pub const ERR_NOT_WRITABLE: i64 = -9;
/// Error: permission denied (exec, logging in, signaling another user).
pub const ERR_PERMISSION_DENIED: i64 = -10;
/// Error: all user process slots are in use.
pub const ERR_NO_SLOTS: i64 = -11;
/// Error: waitpid found no matching child.
pub const ERR_NO_CHILD: i64 = -12;
/// Error: no process has that pid.
pub const ERR_BAD_PID: i64 = -13;
/// Error: unsupported signal number.
pub const ERR_BAD_SIGNAL: i64 = -14;

/// Signal numbers accepted by `kill`.
pub const SIGINT: u64 = 2;
pub const SIGKILL: u64 = 9;
pub const SIGTERM: u64 = 15;

#[inline(never)]
fn syscall3(number: u64, a: u64, b: u64, c: u64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            options(nostack)
        );
    }
    result
}

#[inline(never)]
fn syscall4(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("rcx") d,
            options(nostack)
        );
    }
    result
}

#[inline(never)]
fn syscall0(number: u64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") number => result,
            options(nostack)
        );
    }
    result
}

/// `write(fd, ptr, len)`: fd 1 = stdout, fd 2 = stderr, or a file handle.
pub fn sys_write(fd: u64, ptr: *const u8, len: u64) -> i64 {
    syscall3(1, fd, ptr as u64, len)
}

/// `exit(code)`: end this program. Does not return.
pub fn sys_exit(code: i64) -> ! {
    let _ = syscall3(2, code as u64, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

/// `yield()`: let the next runnable task run.
pub fn sys_yield() -> i64 {
    syscall0(3)
}

/// `getpid()`: return this user program's pid.
pub fn sys_getpid() -> i64 {
    syscall0(4)
}

/// `ticks()`: return the timer tick count (100 Hz).
pub fn sys_ticks() -> i64 {
    syscall0(5)
}

/// `read(fd, ptr, len)`: fd 0 = keyboard, or a file handle.
pub fn sys_read(fd: u64, ptr: *mut u8, len: u64) -> i64 {
    syscall3(6, fd, ptr as u64, len)
}

/// `open(path_ptr, path_len, flags)`: returns a file descriptor (>= 3) or a negative error.
pub fn sys_open(path: &[u8], flags: u64) -> i64 {
    syscall3(7, path.as_ptr() as u64, path.len() as u64, flags)
}

/// `close(fd)`: close a file handle.
pub fn sys_close(fd: u64) -> i64 {
    syscall3(8, fd, 0, 0)
}

/// `fork()`: returns the child pid in the parent, 0 in the child, or a negative error.
pub fn sys_fork() -> i64 {
    syscall0(9)
}

/// `exec(path, args)`: replaces this program image with the ELF at `path`,
/// keeping pid, uid and permissions. argv[0] is `path`. Returns only on error.
pub fn sys_exec(path: &str, args: &[&str]) -> i64 {
    let mut packed = [0u8; 1024];
    let mut len = 0usize;
    for part in core::iter::once(&path).chain(args.iter()) {
        let bytes = part.as_bytes();
        if len + bytes.len() + 1 > packed.len() {
            return ERR_BAD_ARG;
        }
        packed[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
        packed[len] = 0;
        len += 1;
    }
    syscall4(
        10,
        path.as_ptr() as u64,
        path.len() as u64,
        packed.as_ptr() as u64,
        len as u64,
    )
}

/// `waitpid(pid)`: waits for a child (`pid` or any child with `u64::MAX` as -1)
/// and returns the encoded POSIX-like status, or a negative error.
pub fn sys_waitpid(pid: u64) -> i64 {
    syscall3(11, pid, 0, 0)
}

/// `kill(pid, signal)`: sends SIGINT (2), SIGKILL (9) or SIGTERM (15).
pub fn sys_kill(pid: u64, signal: u64) -> i64 {
    syscall3(12, pid, signal, 0)
}

/// True when an encoded wait status is a normal exit.
pub fn wifexited(status: i64) -> bool {
    (status & 0x7f) == 0
}

/// Exit code from an encoded wait status.
pub fn wexitstatus(status: i64) -> i64 {
    (status >> 8) & 0xff
}

/// True when an encoded wait status is a signal termination.
pub fn wifsignaled(status: i64) -> bool {
    let low = status & 0x7f;
    low != 0 && low != 0x7f
}

/// Signal number from an encoded wait status.
pub fn wtermsig(status: i64) -> i64 {
    status & 0x7f
}

/// Writes all bytes to `fd`, retrying short writes and returning any error.
pub fn write_all(fd: u64, mut bytes: &[u8]) -> i64 {
    while !bytes.is_empty() {
        let result = sys_write(fd, bytes.as_ptr(), bytes.len() as u64);
        if result <= 0 {
            return result;
        }
        bytes = &bytes[result as usize..];
    }
    0
}

/// Writes text to stdout (fd 1).
pub fn print(text: &str) {
    let _ = write_all(1, text.as_bytes());
}

/// Writes text to stderr (fd 2).
pub fn eprint(text: &str) {
    let _ = write_all(2, text.as_bytes());
}

/// Writes an unsigned decimal number to stdout.
pub fn print_usize(mut value: usize) {
    let mut digits = [0u8; 24];
    let mut count = 0usize;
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
    let _ = write_all(1, &text[..count]);
}

/// Returns argv[index] as text, if it exists and is valid UTF-8.
///
/// # Safety
/// `argv` must be the pointer array the kernel passed to `user_main`.
pub unsafe fn arg<'a>(argc: usize, argv: *const *const u8, index: usize) -> Option<&'a str> {
    if index >= argc || argv.is_null() {
        return None;
    }
    let pointer = unsafe { *argv.add(index) };
    if pointer.is_null() {
        return None;
    }
    let mut length = 0usize;
    while length < 4096 {
        let byte = unsafe { *pointer.add(length) };
        if byte == 0 {
            break;
        }
        length += 1;
    }
    let bytes = unsafe { core::slice::from_raw_parts(pointer, length) };
    core::str::from_utf8(bytes).ok()
}

global_asm!(
    ".global _start",
    "_start:",
    "    mov rdi, [rsp]",
    "    lea rsi, [rsp + 8]",
    "    and rsp, -16",
    "    call aegis_user_start",
    "    ud2",
);

unsafe extern "C" {
    /// Program entry point exported by each user program.
    fn user_main(argc: usize, argv: *const *const u8) -> i32;
}

/// Runtime start: calls the program's `user_main` and exits with its code.
///
/// # Safety
/// Called from `_start` with the kernel's initial stack layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aegis_user_start(argc: usize, argv: *const *const u8) -> ! {
    let code = unsafe { user_main(argc, argv) };
    sys_exit(code as i64)
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    eprint("user panic\n");
    sys_exit(101)
}
