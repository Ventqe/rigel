//! Real pseudo-terminal shell for the Rigel Terminal app.

use std::ffi::{CStr, CString};
use std::io;
use std::os::raw::{c_char, c_int, c_short, c_ulong, c_void};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

const O_RDWR: c_int = 2;
const O_NOCTTY: c_int = 0x100;
const O_NONBLOCK: c_int = 0x800;
const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;
const TIOCSCTTY: c_ulong = 0x540E;
const TIOCSWINSZ: c_ulong = 0x5414;
const SIGHUP: c_int = 1;
const SIGTERM: c_int = 15;
const WNOHANG: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinSize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

unsafe extern "C" {
    fn posix_openpt(flags: c_int) -> c_int;
    fn grantpt(fd: c_int) -> c_int;
    fn unlockpt(fd: c_int) -> c_int;
    fn ptsname(fd: c_int) -> *mut c_char;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn fork() -> c_int;
    fn setsid() -> c_int;
    fn dup2(old: c_int, new: c_int) -> c_int;
    fn execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int;
    fn _exit(code: c_int) -> !;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn signal(signum: c_int, handler: usize) -> usize;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

static LAST_CHILD: AtomicI32 = AtomicI32::new(0);

/// Pick bash when it is installed and executable, otherwise the POSIX shell.
pub fn shell_program() -> &'static str {
    let bash = Path::new("/bin/bash");
    if let Ok(meta) = bash.metadata() {
        if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
            return "/bin/bash";
        }
    }
    "/bin/sh"
}

pub struct PtyShell {
    pub master: c_int,
    pub child: c_int,
    pub cols: u16,
    pub rows: u16,
}

impl PtyShell {
    pub fn spawn(cols: u16, rows: u16) -> io::Result<Self> {
        let master = unsafe { posix_openpt(O_RDWR | O_NOCTTY) };
        if master < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { grantpt(master) } != 0 || unsafe { unlockpt(master) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(master) };
            return Err(err);
        }
        let name_ptr = unsafe { ptsname(master) };
        if name_ptr.is_null() {
            let err = io::Error::last_os_error();
            unsafe { close(master) };
            return Err(err);
        }
        let name = unsafe { CStr::from_ptr(name_ptr) }.to_owned();
        let slave = unsafe { open(name.as_ptr(), O_RDWR | O_NOCTTY) };
        if slave < 0 {
            let err = io::Error::last_os_error();
            unsafe { close(master) };
            return Err(err);
        }
        let ws = WinSize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        unsafe { ioctl(master, TIOCSWINSZ, &ws as *const WinSize) };

        let program = shell_program();
        let sh_path = CString::new(program).unwrap();
        let arg0 = CString::new(program.rsplit('/').next().unwrap_or("sh")).unwrap();
        let arg1 = CString::new("-l").unwrap();
        let shell_name = CString::new("SHELL").unwrap();
        let shell_val = CString::new(program).unwrap();
        let term = CString::new("TERM").unwrap();
        let term_val = CString::new("xterm-256color").unwrap();
        let colorterm = CString::new("COLORTERM").unwrap();
        let colorterm_val = CString::new("truecolor").unwrap();
        let cols_env_name = CString::new("COLUMNS").unwrap();
        let cols_env_val = CString::new(cols.to_string()).unwrap();
        let rows_env_name = CString::new("LINES").unwrap();
        let rows_env_val = CString::new(rows.to_string()).unwrap();
        // Keep the current user's home directory. The desktop runs as the
        // live user (rigel) on Arch and as root on the Alpine image.
        let home = std::env::var("HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                if Path::new("/home/rigel").is_dir() {
                    "/home/rigel".to_string()
                } else {
                    "/root".to_string()
                }
            });
        let home_name = CString::new("HOME").unwrap();
        let home_val = CString::new(home.clone()).unwrap();
        let path_name = CString::new("PATH").unwrap();
        let path_val = CString::new("/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin").unwrap();

        // Build the argument and environment pointer arrays before fork.
        let mut argv_vec: Vec<*const c_char> = vec![arg0.as_ptr(), arg1.as_ptr(), std::ptr::null()];
        // Keep the CStrings alive across fork.
        let mut env_strings: Vec<CString> = Vec::new();
        for (key, value) in std::env::vars() {
            if key == "TERM" || key == "COLORTERM" || key == "COLUMNS" || key == "LINES" || key == "HOME" || key == "PATH" {
                continue;
            }
            if let (Ok(k), Ok(v)) = (CString::new(key), CString::new(value)) {
                if let Ok(joined) = CString::new(format!("{}={}", k.to_string_lossy(), v.to_string_lossy())) {
                    env_strings.push(joined);
                }
            }
        }
        let extras = [
            (shell_name, shell_val),
            (term, term_val),
            (colorterm, colorterm_val),
            (cols_env_name, cols_env_val),
            (rows_env_name, rows_env_val),
            (home_name, home_val),
            (path_name, path_val),
        ];
        for (k, v) in extras {
            // SAFETY: both parts are simple strings without interior NUL.
            let joined = CString::new(format!("{}={}", k.to_string_lossy(), v.to_string_lossy())).unwrap();
            env_strings.push(joined);
        }
        let mut envp_vec: Vec<*const c_char> = env_strings.iter().map(|s| s.as_ptr()).collect();
        envp_vec.push(std::ptr::null());

        let pid = unsafe { fork() };
        if pid < 0 {
            let err = io::Error::last_os_error();
            unsafe {
                close(slave);
                close(master);
            }
            return Err(err);
        }
        if pid == 0 {
            // Child: new session, controlling terminal, stdio on the slave pty.
            unsafe {
                // The desktop ignores job-control signals so Ctrl+C/Z reach
                // the pty program, but ignored dispositions survive fork and
                // exec. Restore defaults for the shell and every child it runs.
                let mut sig = 1;
                while sig <= 31 {
                    if sig != 9 && sig != 19 {
                        signal(sig, 0);
                    }
                    sig += 1;
                }
                setsid();
                ioctl(slave, TIOCSCTTY, 0);
                dup2(slave, 0);
                dup2(slave, 1);
                dup2(slave, 2);
                if slave > 2 {
                    close(slave);
                }
                close(master);
                let _ = std::env::set_current_dir(&home);
                execve(sh_path.as_ptr(), argv_vec.as_mut_ptr(), envp_vec.as_ptr());
                _exit(127);
            }
        }
        // Parent.
        unsafe { close(slave) };
        let flags = unsafe { fcntl(master, F_GETFL, 0) };
        if flags >= 0 {
            unsafe { fcntl(master, F_SETFL, flags | O_NONBLOCK) };
        }
        LAST_CHILD.store(pid, Ordering::Relaxed);
        Ok(Self { master, child: pid, cols, rows })
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let ws = WinSize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        unsafe {
            ioctl(self.master, TIOCSWINSZ, &ws as *const WinSize);
        }
    }

    pub fn write_bytes(&mut self, data: &[u8]) {
        let mut offset = 0;
        while offset < data.len() {
            let n = unsafe {
                write(self.master, data[offset..].as_ptr() as *const c_void, data.len() - offset)
            };
            if n > 0 {
                offset += n as usize;
            } else if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    continue;
                }
                break;
            } else {
                break;
            }
        }
    }

    /// Non-blocking read of available bytes from the pty master.
    pub fn read_available(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = unsafe { read(self.master, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n > 0 {
                out.extend_from_slice(&buf[..n as usize]);
                if n as usize >= buf.len() {
                    continue;
                }
                // One more read may still have data; loop until EAGAIN.
                continue;
            }
            break;
        }
        out
    }

    pub fn wait_readable(&self, timeout_ms: i32) -> bool {
        let mut fd = PollFd { fd: self.master, events: 1, revents: 0 };
        let r = unsafe { poll(&mut fd, 1, timeout_ms) };
        r > 0 && (fd.revents & 1) != 0
    }
}

impl Drop for PtyShell {
    fn drop(&mut self) {
        unsafe {
            kill(self.child, SIGHUP);
            kill(self.child, SIGTERM);
            let mut status = 0;
            for _ in 0..20 {
                let r = waitpid(self.child, &mut status, WNOHANG);
                if r == self.child || r < 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            close(self.master);
        }
        if LAST_CHILD.load(Ordering::Relaxed) == self.child {
            LAST_CHILD.store(0, Ordering::Relaxed);
        }
    }
}
