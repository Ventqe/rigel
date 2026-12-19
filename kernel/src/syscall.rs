//! Stable syscall numbers, error codes and user-pointer checks.
//!
//! The kernel and user programs share these numbers. A syscall uses
//! `RAX = number`, `RDI/RSI/RDX = arguments`, and `RAX = return value`.
//! Negative return values are errors. The code is pure and host-testable.

use alloc::vec::Vec;

/// User code page virtual address (one 4 KiB page).
pub const USER_CODE_BASE: u64 = 0x0000_0000_4000_0000;
/// User stack page virtual address (one 4 KiB page).
pub const USER_STACK_BASE: u64 = 0x0000_0000_4000_1000;
/// First address above the user stack page. The initial user RSP is just below this.
pub const USER_STACK_TOP: u64 = 0x0000_0000_4000_2000;
/// Largest single `write` or `read` request in bytes.
pub const MAX_IO_LEN: u64 = 4096;
/// Largest path accepted by `open`, in bytes.
pub const MAX_PATH_LEN: usize = 256;

/// `write(fd, ptr, len)`: fd 1 = console/serial, fd 2 = stderr (same output).
/// File descriptors from `open` also accept `write`.
pub const SYS_WRITE: u64 = 1;
/// `exit(code)`: end the user task. Does not return.
pub const SYS_EXIT: u64 = 2;
/// `yield()`: let the next runnable task run. Returns 0.
pub const SYS_YIELD: u64 = 3;
/// `getpid()`: return the current process id.
pub const SYS_GETPID: u64 = 4;
/// `ticks()`: return the timer tick count.
pub const SYS_TICKS: u64 = 5;
/// `read(fd, ptr, len)`: fd 0 = keyboard (non-blocking); file descriptors from
/// `open` also accept `read`.
pub const SYS_READ: u64 = 6;
/// `open(path_ptr, path_len, flags)`: open a file and return a handle (fd 3
/// and up), or a negative error code.
pub const SYS_OPEN: u64 = 7;
/// `close(fd)`: release a file handle. Returns 0 or a negative error code.
pub const SYS_CLOSE: u64 = 8;
/// `fork()`: copy this process (address space, handles, streams, uid).
/// Returns the child pid in the parent and 0 in the child.
pub const SYS_FORK: u64 = 9;
/// `exec(path_ptr, path_len, argv_ptr, argv_len)`: replace the image.
/// `argv` is NUL-separated strings; an empty list uses the path as argv[0].
pub const SYS_EXEC: u64 = 10;
/// `waitpid(pid)`: wait for a child (pid > 0, or -1 for any child), reap it
/// and return its wait status (see `signals.rs`).
pub const SYS_WAITPID: u64 = 11;
/// `kill(pid, signal)`: send SIGINT, SIGKILL or SIGTERM to a user process.
pub const SYS_KILL: u64 = 12;
/// Highest defined syscall number.
pub const SYS_MAX: u64 = SYS_KILL;

/// `open` flag: read-only handle.
pub const OPEN_READ: u32 = 0;
/// `open` flag: create or truncate a file and write at the start.
pub const OPEN_WRITE: u32 = 1;
/// `open` flag: create if missing and append to the end.
pub const OPEN_APPEND: u32 = 2;

/// Error: the syscall number is not in the table.
pub const ERR_BAD_SYSCALL: i64 = -1;
/// Error: a user pointer is outside the mapped user pages.
pub const ERR_BAD_POINTER: i64 = -2;
/// Error: the file descriptor is not valid for this syscall.
pub const ERR_BAD_FD: i64 = -3;
/// Error: the requested length is negative or larger than [`MAX_IO_LEN`].
pub const ERR_TOO_LARGE: i64 = -4;
/// Error: another argument is invalid.
pub const ERR_BAD_ARG: i64 = -5;
/// Error: the path does not exist in the filesystem.
pub const ERR_NOT_FOUND: i64 = -6;
/// Error: the filesystem rejected the request.
pub const ERR_IO: i64 = -7;
/// Error: the per-process file handle table is full.
pub const ERR_HANDLES_FULL: i64 = -8;
/// Error: the file handle was opened read-only.
pub const ERR_NOT_WRITABLE: i64 = -9;
/// Error: the calling user does not have permission for this file or folder,
/// or may not signal or exec that process/file.
pub const ERR_PERMISSION_DENIED: i64 = -10;
/// Error: all user process slots are in use.
pub const ERR_NO_SLOTS: i64 = -11;
/// Error: no matching child process to wait for.
pub const ERR_NO_CHILD: i64 = -12;
/// Error: no user process with that pid.
pub const ERR_BAD_PID: i64 = -13;
/// Error: unknown or unsupported signal number.
pub const ERR_BAD_SIGNAL: i64 = -14;

/// One mapped user memory range with permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemRegion {
    pub start: u64,
    pub end: u64,
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
}

impl MemRegion {
    /// True when `[ptr, ptr + len)` lies inside this region and the region has
    /// the needed permission. A zero length is always accepted.
    pub fn contains(&self, ptr: u64, len: u64, writable: bool) -> bool {
        if len == 0 {
            return true;
        }
        if !self.readable {
            return false;
        }
        if writable && !self.writable {
            return false;
        }
        if self.end <= self.start {
            return false;
        }
        let Some(end) = ptr.checked_add(len) else {
            return false;
        };
        ptr >= self.start && end <= self.end
    }
}

fn regions_overlap(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> bool {
    a_start < b_end && b_start < a_end
}

/// A set of mapped user memory regions for one process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserMemory {
    regions: Vec<MemRegion>,
}

impl UserMemory {
    pub const fn new() -> Self {
        Self {
            regions: Vec::new(),
        }
    }

    /// Adds a non-empty region that does not overlap any existing region.
    pub fn add_region(&mut self, region: MemRegion) -> bool {
        if region.end <= region.start {
            return false;
        }
        for existing in &self.regions {
            if regions_overlap(region.start, region.end, existing.start, existing.end) {
                return false;
            }
        }
        self.regions.push(region);
        true
    }

    /// True when some region contains `[ptr, ptr + len)` with the needed
    /// permission and the length is within [`MAX_IO_LEN`].
    pub fn validate(&self, ptr: u64, len: u64, writable: bool) -> bool {
        if len == 0 {
            return true;
        }
        if len > MAX_IO_LEN {
            return false;
        }
        self.regions.iter().any(|region| region.contains(ptr, len, writable))
    }

    pub fn regions(&self) -> &[MemRegion] {
        &self.regions
    }

    pub fn len(&self) -> usize {
        self.regions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

/// Checks that `bytes` is a simple absolute printable path.
pub fn validate_user_path(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_PATH_LEN {
        return false;
    }
    if bytes[0] != b'/' {
        return false;
    }
    bytes.iter().all(|&byte| (0x20..=0x7e).contains(&byte))
}

/// Returns true when `number` is a defined syscall number.
pub fn is_valid_syscall(number: u64) -> bool {
    number >= SYS_WRITE && number <= SYS_MAX
}

/// Returns the short name of a syscall number, for logs and tests.
pub fn syscall_name(number: u64) -> &'static str {
    match number {
        SYS_WRITE => "write",
        SYS_EXIT => "exit",
        SYS_YIELD => "yield",
        SYS_GETPID => "getpid",
        SYS_TICKS => "ticks",
        SYS_READ => "read",
        SYS_OPEN => "open",
        SYS_CLOSE => "close",
        SYS_FORK => "fork",
        SYS_EXEC => "exec",
        SYS_WAITPID => "waitpid",
        SYS_KILL => "kill",
        _ => "unknown",
    }
}

/// Checks that `[ptr, ptr + len)` lies inside the user code and stack pages.
///
/// `writable` is true for buffers the kernel will write into (`read`). Those
/// must lie inside the user stack page; the code page is read-only. A zero
/// length is allowed for any pointer because no memory is touched.
///
/// This fixed layout is kept for the embedded boot-test programs; ELF64
/// programs use [`UserMemory`] instead.
pub fn validate_user_ptr(ptr: u64, len: u64, writable: bool) -> bool {
    if len == 0 {
        return true;
    }
    if len > MAX_IO_LEN {
        return false;
    }
    let Some(end) = ptr.checked_add(len) else {
        return false;
    };
    if ptr < USER_CODE_BASE || end > USER_STACK_TOP {
        return false;
    }
    if writable && (ptr < USER_STACK_BASE || end > USER_STACK_TOP) {
        return false;
    }
    true
}

/// Checks whether `fd` is valid for `write` on the console.
pub fn valid_write_fd(fd: u64) -> bool {
    fd == 1 || fd == 2
}

/// Checks whether `fd` is valid for `read` from the keyboard.
pub fn valid_read_fd(fd: u64) -> bool {
    fd == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syscall_numbers_are_unique_and_in_range() {
        let numbers = [
            SYS_WRITE,
            SYS_EXIT,
            SYS_YIELD,
            SYS_GETPID,
            SYS_TICKS,
            SYS_READ,
            SYS_OPEN,
            SYS_CLOSE,
            SYS_FORK,
            SYS_EXEC,
            SYS_WAITPID,
            SYS_KILL,
        ];
        for (index, number) in numbers.iter().enumerate() {
            assert_eq!(*number as usize, index + 1);
            assert!(is_valid_syscall(*number));
            assert_ne!(syscall_name(*number), "unknown");
        }
        assert_eq!(SYS_MAX, 12);
        assert_eq!(SYS_OPEN, 7);
        assert_eq!(SYS_CLOSE, 8);
        assert_eq!(SYS_FORK, 9);
        assert_eq!(SYS_WAITPID, 11);
        assert_eq!(SYS_KILL, 12);
        assert!(!is_valid_syscall(0));
        assert!(!is_valid_syscall(13));
        assert!(!is_valid_syscall(u64::MAX));
        assert_eq!(syscall_name(999), "unknown");
    }

    #[test]
    fn error_codes_are_negative_and_distinct() {
        let errors = [
            ERR_BAD_SYSCALL,
            ERR_BAD_POINTER,
            ERR_BAD_FD,
            ERR_TOO_LARGE,
            ERR_BAD_ARG,
            ERR_NOT_FOUND,
            ERR_IO,
            ERR_HANDLES_FULL,
            ERR_NOT_WRITABLE,
            ERR_PERMISSION_DENIED,
            ERR_NO_SLOTS,
            ERR_NO_CHILD,
            ERR_BAD_PID,
            ERR_BAD_SIGNAL,
        ];
        for (index, error) in errors.iter().enumerate() {
            assert!(*error < 0);
            for other in &errors[index + 1..] {
                assert_ne!(error, other);
            }
        }
        assert_eq!(ERR_NOT_FOUND, -6);
        assert_eq!(ERR_IO, -7);
        assert_eq!(ERR_HANDLES_FULL, -8);
        assert_eq!(ERR_NOT_WRITABLE, -9);
        assert_eq!(ERR_PERMISSION_DENIED, -10);
        assert_eq!(ERR_NO_SLOTS, -11);
        assert_eq!(ERR_BAD_SIGNAL, -14);
    }

    #[test]
    fn descriptor_checks_are_specific() {
        assert!(valid_write_fd(1));
        assert!(valid_write_fd(2));
        assert!(!valid_write_fd(0));
        assert!(!valid_write_fd(3));
        assert!(valid_read_fd(0));
        assert!(!valid_read_fd(1));
    }

    #[test]
    fn user_pointers_in_code_and_stack_are_accepted() {
        assert!(validate_user_ptr(USER_CODE_BASE, 1, false));
        assert!(validate_user_ptr(USER_CODE_BASE, 4096, false));
        assert!(validate_user_ptr(USER_STACK_BASE, 4096, false));
        assert!(validate_user_ptr(USER_STACK_BASE, 4096, true));
        assert!(validate_user_ptr(USER_STACK_TOP - 8, 8, true));
        assert!(validate_user_ptr(USER_CODE_BASE, 0, false));
        assert!(validate_user_ptr(0, 0, true));
    }

    #[test]
    fn readonly_code_page_is_not_writable() {
        assert!(!validate_user_ptr(USER_CODE_BASE, 1, true));
        assert!(!validate_user_ptr(USER_CODE_BASE, 4096, true));
        assert!(!validate_user_ptr(USER_CODE_BASE, 8192, true));
    }

    #[test]
    fn bad_and_overflowing_pointers_are_rejected() {
        assert!(!validate_user_ptr(0, 4, false));
        assert!(!validate_user_ptr(0xdead_beef, 4, false));
        assert!(!validate_user_ptr(USER_CODE_BASE - 1, 1, false));
        assert!(!validate_user_ptr(USER_STACK_TOP - 4, 8, false));
        assert!(!validate_user_ptr(USER_STACK_TOP - 4, 8, true));
        assert!(!validate_user_ptr(USER_STACK_TOP, 1, false));
        assert!(!validate_user_ptr(u64::MAX - 3, 8, false));
        assert!(!validate_user_ptr(USER_CODE_BASE, MAX_IO_LEN + 1, false));
        assert!(!validate_user_ptr(USER_CODE_BASE, u64::MAX, false));
    }

    #[test]
    fn mem_regions_check_permissions_and_ranges() {
        let code = MemRegion {
            start: 0x4000_0000,
            end: 0x4000_2000,
            readable: true,
            writable: false,
            executable: true,
        };
        let stack = MemRegion {
            start: 0x8000_0000 - 4096,
            end: 0x8000_0000,
            readable: true,
            writable: true,
            executable: false,
        };
        assert!(code.contains(0x4000_0000, 16, false));
        assert!(!code.contains(0x4000_0000, 16, true));
        assert!(!code.contains(0x3fff_fff0, 32, false));
        assert!(stack.contains(0x7fff_fff0, 16, true));
        assert!(stack.contains(0x8000_0000, 0, false));
        assert!(!stack.contains(0x8000_0000, 1, true));
        assert!(!stack.contains(0, 0, true) == false);
        assert!(!stack.contains(u64::MAX - 1, 8, true));
        assert!(!code.contains(0x4000_0000, 0x2001, false));
    }

    #[test]
    fn user_memory_validates_multiple_regions_and_rejects_overlap() {
        let mut memory = UserMemory::new();
        assert!(memory.is_empty());
        assert!(memory.validate(0x5000, 8, false) == false);
        let rx = MemRegion {
            start: 0x4000_0000,
            end: 0x4000_3000,
            readable: true,
            writable: false,
            executable: true,
        };
        let rw = MemRegion {
            start: 0x4000_3000,
            end: 0x4000_5000,
            readable: true,
            writable: true,
            executable: false,
        };
        assert!(memory.add_region(rx));
        assert!(memory.add_region(rw));
        assert_eq!(memory.len(), 2);
        assert_eq!(memory.regions().len(), 2);
        assert!(!memory.add_region(MemRegion { start: 0x4000_2000, end: 0x4000_4000, ..rw }));
        assert!(!memory.add_region(MemRegion { start: 0x6000, end: 0x6000, ..rw }));
        assert!(memory.validate(0x4000_0000, 32, false));
        assert!(!memory.validate(0x4000_0000, 32, true));
        assert!(memory.validate(0x4000_3000, 32, true));
        assert!(memory.validate(0x4000_4ff0, 16, true));
        assert!(!memory.validate(0x4000_2ff0, 32, true));
        assert!(!memory.validate(0x4000_2ff0, 32, false));
        assert!(!memory.validate(0x4000_3000, MAX_IO_LEN + 1, false));
        assert!(memory.validate(0, 0, true));
        assert!(!memory.validate(u64::MAX - 3, 8, true));
    }

    #[test]
    fn user_paths_are_checked() {
        assert!(validate_user_path(b"/"));
        assert!(validate_user_path(b"/bin/hello"));
        assert!(validate_user_path(b"/docs/note.txt"));
        assert!(!validate_user_path(b""));
        assert!(!validate_user_path(b"bin/hello"));
        assert!(!validate_user_path(b"/bad\0name"));
        assert!(!validate_user_path(b"/bad\nname"));
        assert!(!validate_user_path(b"/bad\x7fname"));
        let long = alloc::vec![b'a'; MAX_PATH_LEN + 1];
        let mut path = alloc::vec![b'/'];
        path.extend_from_slice(&long);
        assert!(path.len() > MAX_PATH_LEN);
        assert!(!validate_user_path(&path));
        let mut exact = alloc::vec![b'a'; MAX_PATH_LEN];
        exact[0] = b'/';
        assert!(validate_user_path(&exact));
    }
}
