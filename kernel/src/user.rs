//! Ring 3 user programs, the `int 0x80` syscall path and user fault handling.
//!
//! Two kinds of user code run in ring 3: the small embedded blobs used by the
//! boot self-test (`run hello`, `badptr`, `badcall`) and real static ELF64
//! executables loaded from AegisFS with `run /path/to/prog [args...]`. Every
//! program gets its own address space, pid, process-table slot and file handle
//! table. Up to five user programs run at the same time alongside the shell,
//! ticker and counter kernel tasks.
//!
//! Syscalls use `int 0x80`: the IDT gate is DPL 3, the TSS switches to the
//! program's ring 3 kernel stack, and the assembly stub saves registers before
//! calling [`aegis_syscall_dispatch`].

use core::arch::global_asm;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use kernel::elf::{self, ELF_STACK_BOTTOM, ELF_STACK_TOP};
use kernel::perms::Actor;
use kernel::pipe::PipeTable;
use kernel::proc::{ProcessTable, MAX_USER_PROCESSES};
use kernel::signals::{self, SignalState, SIGINT, SIGKILL, SIGTERM};
use kernel::syscall::{
    self, ERR_BAD_ARG, ERR_BAD_FD, ERR_BAD_PID, ERR_BAD_POINTER, ERR_BAD_SIGNAL, ERR_BAD_SYSCALL,
    ERR_IO, ERR_NO_CHILD, ERR_NO_SLOTS, ERR_NOT_FOUND, ERR_PERMISSION_DENIED, ERR_TOO_LARGE,
    MAX_IO_LEN, OPEN_APPEND, OPEN_READ, OPEN_WRITE, SYS_CLOSE, SYS_EXEC, SYS_EXIT, SYS_FORK,
    SYS_GETPID, SYS_KILL, SYS_OPEN, SYS_READ, SYS_TICKS, SYS_WAITPID, SYS_WRITE, SYS_YIELD,
    USER_CODE_BASE, USER_STACK_TOP,
};
use crate::tasks::UserReturnFrame;

use crate::console;
use crate::gdt;
use crate::interrupts;
use crate::kfs;
use crate::memory;
use crate::serial;
use crate::sync::SpinLock;
use crate::tasks;
use crate::vmm;

/// Registers saved by the syscall entry stub. The field order matches the
/// pushes in `aegis_syscall_entry` from low to high stack addresses.
#[repr(C)]
pub struct SyscallFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
}

global_asm!(
    ".global aegis_syscall_entry",
    "aegis_syscall_entry:",
    "    push rax",
    "    push rcx",
    "    push rdx",
    "    push rsi",
    "    push rdi",
    "    push r8",
    "    push r9",
    "    push r10",
    "    push r11",
    "    push rbx",
    "    push rbp",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    mov rdi, rsp",
    "    call aegis_syscall_dispatch",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop rbp",
    "    pop rbx",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    add rsp, 8",
    "    iretq",
    // Embedded ring 3 program: print a message, then exit(0).
    ".global aegis_user_hello_start",
    "aegis_user_hello_start:",
    "    mov eax, 1",
    "    mov edi, 1",
    "    lea rsi, [rip + hello_msg]",
    "    mov edx, 28",
    "    int 0x80",
    "    mov eax, 2",
    "    xor edi, edi",
    "    int 0x80",
    ".Lhello_hang:",
    "    jmp .Lhello_hang",
    "hello_msg:",
    "    .ascii \"Hello from Aegis user mode!\\n\"",
    "hello_msg_end:",
    ".global aegis_user_hello_end",
    "aegis_user_hello_end:",
    // Embedded ring 3 program: read unmapped address 0, which must kill it.
    ".global aegis_user_badptr_start",
    "aegis_user_badptr_start:",
    "    xor eax, eax",
    "    mov rax, [rax]",
    "    mov eax, 2",
    "    mov edi, 1",
    "    int 0x80",
    ".Lbadptr_hang:",
    "    jmp .Lbadptr_hang",
    ".global aegis_user_badptr_end",
    "aegis_user_badptr_end:",
    // Embedded ring 3 program: bad syscall number and bad pointer must return
    // negative errors, then print a message and exit(0).
    ".global aegis_user_badcall_start",
    "aegis_user_badcall_start:",
    "    mov eax, 999",
    "    int 0x80",
    "    test rax, rax",
    "    jns .Lbadcall_fail",
    "    mov eax, 1",
    "    mov edi, 1",
    "    mov rsi, 0xdeadbeef",
    "    mov edx, 4",
    "    int 0x80",
    "    test rax, rax",
    "    jns .Lbadcall_fail",
    "    mov eax, 1",
    "    mov edi, 1",
    "    lea rsi, [rip + badcall_msg]",
    "    mov edx, 44",
    "    int 0x80",
    "    mov eax, 2",
    "    xor edi, edi",
    "    int 0x80",
    ".Lbadcall_fail:",
    "    mov eax, 2",
    "    mov edi, 3",
    "    int 0x80",
    ".Lbadcall_hang:",
    "    jmp .Lbadcall_hang",
    "badcall_msg:",
    "    .ascii \"Bad syscall and bad pointer returned errors\\n\"",
    "badcall_msg_end:",
    ".global aegis_user_badcall_end",
    "aegis_user_badcall_end:",
);

unsafe extern "C" {
    fn aegis_syscall_entry();
    static aegis_user_hello_start: u8;
    static aegis_user_hello_end: u8;
    static aegis_user_badptr_start: u8;
    static aegis_user_badptr_end: u8;
    static aegis_user_badcall_start: u8;
    static aegis_user_badcall_end: u8;
}

/// Address of the assembly syscall entry stub for the IDT.
pub fn syscall_entry_addr() -> u64 {
    aegis_syscall_entry as *const () as usize as u64
}

fn blob(start: *const u8, end: *const u8) -> &'static [u8] {
    let len = unsafe { end.offset_from(start) };
    if len <= 0 {
        return &[];
    }
    unsafe { core::slice::from_raw_parts(start, len as usize) }
}

fn hello_code() -> &'static [u8] {
    unsafe {
        blob(
            &aegis_user_hello_start as *const u8,
            &aegis_user_hello_end as *const u8,
        )
    }
}

fn badptr_code() -> &'static [u8] {
    unsafe {
        blob(
            &aegis_user_badptr_start as *const u8,
            &aegis_user_badptr_end as *const u8,
        )
    }
}

fn badcall_code() -> &'static [u8] {
    unsafe {
        blob(
            &aegis_user_badcall_start as *const u8,
            &aegis_user_badcall_end as *const u8,
        )
    }
}

struct Program {
    name: &'static str,
    code: &'static [u8],
}

fn find_program(name: &str) -> Option<Program> {
    match name {
        "hello" => Some(Program {
            name: "hello",
            code: hello_code(),
        }),
        "badptr" => Some(Program {
            name: "badptr",
            code: badptr_code(),
        }),
        "badcall" => Some(Program {
            name: "badcall",
            code: badcall_code(),
        }),
        _ => None,
    }
}

/// Result of running one user program.
#[derive(Clone, Copy)]
pub struct RunResult {
    pub exit_code: i64,
    pub killed: bool,
}

/// Information about a background program started with `run /path &`.
#[derive(Debug, Clone)]
pub struct SpawnedProgram {
    pub pid: u64,
    pub slot: usize,
    pub name: String,
}

/// Result of a foreground `run /path [args...]`.
#[derive(Debug, Clone)]
pub struct FinishedProgram {
    pub name: String,
    pub exit_code: i64,
    pub killed: bool,
    pub signal: u32,
}

/// Information about a program stopped with `kill <pid>`.
#[derive(Debug, Clone)]
pub struct KilledProgram {
    pub name: String,
    pub pid: u64,
    pub signal: u32,
}

const CAPTURE_CAPACITY: usize = 256;

struct Capture {
    active: bool,
    len: usize,
    buffer: [u8; CAPTURE_CAPACITY],
}

impl Capture {
    const fn new() -> Self {
        Self {
            active: false,
            len: 0,
            buffer: [0; CAPTURE_CAPACITY],
        }
    }
}

static CAPTURE: SpinLock<Capture> = SpinLock::new(Capture::new());

/// Per-program resources, indexed like the scheduler user slots (0..5).
static PROCESSES: SpinLock<ProcessTable> = SpinLock::new(ProcessTable::new());
/// User id of the person who started each program. File syscalls use this
/// actor, so a program always runs with its starter's permissions even if the
/// shell later uses `su` or logs out.
static PROCESS_ACTORS: SpinLock<[Option<Actor>; MAX_USER_PROCESSES]> =
    SpinLock::new([None; MAX_USER_PROCESSES]);
/// Program path shown in `ps` and after `exec`.
static PROCESS_PATHS: SpinLock<[Option<String>; MAX_USER_PROCESSES]> =
    SpinLock::new([const { None }; MAX_USER_PROCESSES]);
/// Kernel pipe table shared by all processes.
static PIPES: SpinLock<PipeTable> = SpinLock::new(PipeTable::new());
/// Per-process standard streams (fd 0, fd 1, fd 2).
static PROCESS_STDIO: SpinLock<[Option<Stdio>; MAX_USER_PROCESSES]> =
    SpinLock::new([const { None }; MAX_USER_PROCESSES]);
/// Per-process signal state (pending bits; default actions).
static PROCESS_SIGNALS: SpinLock<[SignalState; MAX_USER_PROCESSES]> =
    SpinLock::new([const { SignalState::new() }; MAX_USER_PROCESSES]);
/// Last status of reaped shell-started programs, for `wait <pid>`.
static LAST_STATUS: SpinLock<[(u64, i64, bool, u32); 8]> = SpinLock::new([(0, 0, false, 0); 8]);
static LAST_STATUS_NEXT: SpinLock<usize> = SpinLock::new(0);

/// Where fd 0 reads from.
#[derive(Debug, Clone)]
pub enum StdinTarget {
    Terminal,
    Pipe(usize),
    File { data: Vec<u8>, pos: usize },
}

/// Where fd 1 or fd 2 writes to.
#[derive(Debug, Clone)]
pub enum StdoutTarget {
    Terminal,
    Pipe(usize),
    File { path: String, data: Vec<u8>, pos: usize, append: bool, dirty: bool },
}

/// The three standard streams of one process. fd 1 and fd 2 are separate.
#[derive(Debug, Clone)]
pub struct Stdio {
    pub stdin: StdinTarget,
    pub stdout: StdoutTarget,
    pub stderr: StdoutTarget,
}

impl Stdio {
    pub fn terminal() -> Self {
        Self {
            stdin: StdinTarget::Terminal,
            stdout: StdoutTarget::Terminal,
            stderr: StdoutTarget::Terminal,
        }
    }
}

/// Creates a kernel pipe and returns its id.
pub fn pipe_create() -> Result<usize, String> {
    PIPES.lock().create().map_err(|_| "too many pipes".to_string())
}

/// Writes bytes into a pipe without blocking (used to pre-fill builtin output).
pub fn pipe_write_bytes(id: usize, bytes: &[u8]) -> Result<usize, String> {
    let mut pipes = PIPES.lock();
    let pipe = pipes.get_mut(id).ok_or_else(|| "bad pipe".to_string())?;
    pipe.write(bytes).map_err(|_| "pipe write failed".to_string())
}

/// Closes the write end of a pipe (readers then see EOF after draining).
pub fn pipe_close_write(id: usize) {
    PIPES.lock().close_write(id);
}

/// Removes a pipe regardless of end state (pipeline cleanup).
pub fn pipe_cleanup(id: usize) {
    PIPES.lock().remove(id);
}

/// Writes all bytes into a pipe without a reader running yet (builtin stage).
pub fn pipe_write_all(id: usize, bytes: &[u8]) -> Result<(), String> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        let written = pipe_write_bytes(id, &bytes[offset..])?;
        if written == 0 {
            return Err("pipe is full".to_string());
        }
        offset += written;
    }
    Ok(())
}

/// Drains all bytes currently buffered in a pipe and removes it.
pub fn pipe_take_all(id: usize) -> Vec<u8> {
    let mut pipes = PIPES.lock();
    let mut out = Vec::new();
    if let Some(pipe) = pipes.get_mut(id) {
        let mut chunk = [0u8; 512];
        loop {
            let count = pipe.read(&mut chunk);
            if count == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..count]);
        }
        pipe.close_reader();
        pipe.close_writer();
    }
    pipes.remove(id);
    out
}

/// Flushes the standard streams of finished user tasks before they are
/// reaped, so a pipeline reader sees EOF when the writing program exits.
fn flush_finished_stdio() {
    for slot in 0..MAX_USER_PROCESSES {
        if tasks::user_slot_finished(slot) {
            flush_stdio(slot);
        }
    }
}

/// Reads all bytes from a pipe, blocking while writers are still open.
pub fn pipe_read_blocking(id: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let (count, eof) = {
            let mut pipes = PIPES.lock();
            let Some(pipe) = pipes.get_mut(id) else {
                break;
            };
            let count = pipe.read(&mut chunk);
            let eof = pipe.is_eof() || pipe.is_reader_closed();
            (count, eof)
        };
        if count > 0 {
            out.extend_from_slice(&chunk[..count]);
            continue;
        }
        if eof {
            break;
        }
        flush_finished_stdio();
        x86_64::instructions::interrupts::enable();
        interrupts::wait_ticks(1);
    }
    out
}

/// Opens an input file for `< file` redirection with the current user's
/// permissions.
pub fn open_input_file(path: &str) -> Result<StdinTarget, String> {
    let data = kfs::read_as(crate::auth::actor(), path).map_err(|error| error.as_str().to_string())?;
    Ok(StdinTarget::File { data, pos: 0 })
}

/// Opens an output file for `> file` or `>> file` with the current user's
/// permissions. Fails before the command runs when the user cannot write.
pub fn open_output_file(path: &str, append: bool) -> Result<StdoutTarget, String> {
    let actor = crate::auth::actor();
    let data = if append {
        match kfs::read_as(actor, path) {
            Ok(data) => data,
            Err(kernel::fs::FsError::NotFound) => Vec::new(),
            Err(error) => return Err(error.as_str().to_string()),
        }
    } else {
        Vec::new()
    };
    kfs::write_bytes_as(actor, path, &data).map_err(|error| error.as_str().to_string())?;
    Ok(StdoutTarget::File {
        path: path.to_string(),
        data,
        pos: if append { 0 } else { 0 },
        append,
        dirty: false,
    })
}

fn stdio_for_slot(slot: usize) -> Stdio {
    PROCESS_STDIO.lock()[slot]
        .clone()
        .unwrap_or_else(Stdio::terminal)
}

fn set_stdio_for_slot(slot: usize, stdio: Stdio) {
    if slot < MAX_USER_PROCESSES {
        PROCESS_STDIO.lock()[slot] = Some(stdio);
    }
}

fn commit_output(actor: Actor, target: &StdoutTarget) {
    if let StdoutTarget::File {
        path,
        data,
        dirty,
        ..
    } = target
    {
        if *dirty {
            let _ = kfs::write_bytes_as(actor, path, data);
        }
    }
}

fn flush_stdio(slot: usize) {
    let actor = PROCESS_ACTORS.lock()[slot].unwrap_or_else(crate::auth::actor);
    let stdio = PROCESS_STDIO.lock()[slot].take();
    if let Some(stdio) = stdio {
        commit_output(actor, &stdio.stdout);
        commit_output(actor, &stdio.stderr);
        if let StdoutTarget::Pipe(id) = stdio.stdout {
            PIPES.lock().close_write(id);
        }
        if let StdoutTarget::Pipe(id) = stdio.stderr {
            PIPES.lock().close_write(id);
        }
        if let StdinTarget::Pipe(id) = stdio.stdin {
            PIPES.lock().close_read(id);
        }
    }
}

fn record_last_status(pid: u64, exit_code: i64, killed: bool, signal: u32) {
    let mut next = LAST_STATUS_NEXT.lock();
    let index = *next % 8;
    *next += 1;
    drop(next);
    LAST_STATUS.lock()[index] = (pid, exit_code, killed, signal);
}

/// Takes a recorded reaped status for `pid`, if present.
pub fn take_last_status(pid: u64) -> Option<(i64, bool, u32)> {
    let mut table = LAST_STATUS.lock();
    for entry in table.iter_mut() {
        if entry.0 == pid {
            let result = (entry.1, entry.2, entry.3);
            *entry = (0, 0, false, 0);
            return Some(result);
        }
    }
    None
}

fn process_actor() -> Actor {
    if let Some(slot) = tasks::current_user_slot() {
        if let Some(actor) = PROCESS_ACTORS.lock()[slot] {
            return actor;
        }
    }
    crate::auth::actor()
}

fn capture_start() {
    let mut capture = CAPTURE.lock();
    capture.active = true;
    capture.len = 0;
}

fn capture_stop() {
    CAPTURE.lock().active = false;
}

/// Returns true when the last captured boot self-test output contains `needle`.
pub fn captured_contains(needle: &[u8]) -> bool {
    let capture = CAPTURE.lock();
    let haystack = &capture.buffer[..capture.len];
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn write_output(bytes: &[u8]) {
    let mut captured = false;
    {
        let mut capture = CAPTURE.lock();
        if capture.active {
            let room = capture.buffer.len() - capture.len;
            let count = bytes.len().min(room);
            let start = capture.len;
            capture.buffer[start..start + count].copy_from_slice(&bytes[..count]);
            capture.len = start + count;
            captured = true;
        }
    }
    if !captured {
        console::write_bytes(bytes);
    }
}

fn fs_error_code(error: kernel::fs::FsError) -> i64 {
    match error {
        kernel::fs::FsError::NotFound => ERR_NOT_FOUND,
        kernel::fs::FsError::PermissionDenied => ERR_PERMISSION_DENIED,
        _ => ERR_IO,
    }
}

/// Runs `f` with the current user process, if the caller is a user program.
fn with_process<R>(f: impl FnOnce(&mut kernel::proc::ProcessResources) -> R) -> Result<R, i64> {
    let slot = tasks::current_user_slot().ok_or(ERR_BAD_ARG)?;
    let mut table = PROCESSES.lock();
    let process = table.get_mut(slot).ok_or(ERR_BAD_ARG)?;
    Ok(f(process))
}

/// Validates `[ptr, ptr + len)` in the current program and returns a copy.
fn read_user(ptr: u64, len: u64, writable: bool) -> Result<Vec<u8>, i64> {
    if len > MAX_IO_LEN {
        return Err(ERR_TOO_LARGE);
    }
    let len = len as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    let bytes = with_process(|process| {
        if !process.space.validate(ptr, len as u64, writable) {
            return Err(ERR_BAD_POINTER);
        }
        let slice = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
        Ok(slice.to_vec())
    })??;
    Ok(bytes)
}

/// Validates `[ptr, ptr + bytes.len())` as writable and copies `bytes` there.
fn write_user(ptr: u64, bytes: &[u8]) -> Result<(), i64> {
    if bytes.is_empty() {
        return Ok(());
    }
    if bytes.len() as u64 > MAX_IO_LEN {
        return Err(ERR_TOO_LARGE);
    }
    with_process(|process| {
        if !process.space.validate(ptr, bytes.len() as u64, true) {
            return Err(ERR_BAD_POINTER);
        }
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        }
        Ok(())
    })?
}

fn write_stdout(fd: u64, bytes: &[u8]) -> i64 {
    let Some(slot) = tasks::current_user_slot() else {
        return ERR_BAD_FD;
    };
    let target = {
        let stdio = PROCESS_STDIO.lock();
        let Some(stdio) = stdio[slot].as_ref() else {
            write_output(bytes);
            return bytes.len() as i64;
        };
        if fd == 1 {
            stdio.stdout.clone()
        } else {
            stdio.stderr.clone()
        }
    };
    match target {
        StdoutTarget::Terminal => {
            if !bytes.is_empty() {
                write_output(bytes);
            }
            bytes.len() as i64
        }
        StdoutTarget::Pipe(id) => {
            let mut written = 0usize;
            while written < bytes.len() {
                let result = {
                    let mut pipes = PIPES.lock();
                    let Some(pipe) = pipes.get_mut(id) else {
                        return if written > 0 { written as i64 } else { ERR_BAD_FD };
                    };
                    pipe.write(&bytes[written..])
                };
                match result {
                    Ok(0) => {
                        let closed = PIPES.lock().get(id).map(|p| p.is_reader_closed()).unwrap_or(true);
                        if closed {
                            return if written > 0 { written as i64 } else { ERR_IO };
                        }
                        x86_64::instructions::interrupts::enable();
                        interrupts::wait_ticks(1);
                    }
                    Ok(count) => written += count,
                    Err(error) => return error,
                }
            }
            written as i64
        }
        StdoutTarget::File { .. } => {
            let mut guard = PROCESS_STDIO.lock();
            let Some(stdio) = guard[slot].as_mut() else {
                return ERR_BAD_FD;
            };
            let target = if fd == 1 {
                &mut stdio.stdout
            } else {
                &mut stdio.stderr
            };
            let StdoutTarget::File {
                data,
                pos,
                append,
                dirty,
                ..
            } = target
            else {
                return ERR_BAD_FD;
            };
            if *append {
                *pos = data.len();
            }
            let end = match pos.checked_add(bytes.len()) {
                Some(end) => end,
                None => return ERR_TOO_LARGE,
            };
            if data.len().max(end) > 65536 {
                return ERR_TOO_LARGE;
            }
            if *pos > data.len() {
                data.resize(*pos, 0);
            }
            if end > data.len() {
                data.resize(end, 0);
            }
            data[*pos..end].copy_from_slice(bytes);
            *pos = end;
            *dirty = true;
            bytes.len() as i64
        }
    }
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> i64 {
    if fd == 1 || fd == 2 {
        match read_user(ptr, len, false) {
            Ok(bytes) => write_stdout(fd, &bytes),
            Err(error) => error,
        }
    } else if fd >= 3 {
        let bytes = match read_user(ptr, len, false) {
            Ok(bytes) => bytes,
            Err(error) => return error,
        };
        let result = with_process(|process| -> Result<(String, Vec<u8>, usize), i64> {
            let written = process.handles.write(fd, &bytes)?;
            let handle = process.handles.get(fd).ok_or(ERR_BAD_FD)?;
            Ok((handle.path.clone(), handle.data.clone(), written))
        });
        let (path, data, written) = match result {
            Ok(inner) => match inner {
                Ok(values) => values,
                Err(error) => return error,
            },
            Err(error) => return error,
        };
        let actor = process_actor();
        match kfs::write_bytes_as(actor, &path, &data) {
            Ok(()) => written as i64,
            Err(error) => fs_error_code(error),
        }
    } else {
        ERR_BAD_FD
    }
}

fn sys_read(fd: u64, ptr: u64, len: u64) -> i64 {
    if len > MAX_IO_LEN {
        return ERR_TOO_LARGE;
    }
    if fd == 0 {
        // Validate the user buffer first so a bad pointer fails cleanly.
        let check = with_process(|process| {
            if !process.space.validate(ptr, len, true) {
                return Err(ERR_BAD_POINTER);
            }
            Ok(())
        });
        match check {
            Ok(inner) => {
                if let Err(error) = inner {
                    return error;
                }
            }
            Err(error) => return error,
        }
        if len == 0 {
            return 0;
        }
        let Some(slot) = tasks::current_user_slot() else {
            return ERR_BAD_FD;
        };
        let stdin = PROCESS_STDIO.lock()[slot]
            .as_ref()
            .map(|stdio| stdio.stdin.clone())
            .unwrap_or(StdinTarget::Terminal);
        match stdin {
            StdinTarget::Terminal => {
                let destination = ptr as *mut u8;
                let mut count = 0usize;
                while count < len as usize {
                    match interrupts::pop_key() {
                        Some(byte) => {
                            unsafe { *destination.add(count) = byte };
                            count += 1;
                        }
                        None => break,
                    }
                }
                count as i64
            }
            StdinTarget::File { .. } => {
                let mut buffer = vec![0u8; len as usize];
                let mut count = 0usize;
                {
                    let mut guard = PROCESS_STDIO.lock();
                    if let Some(stdio) = guard[slot].as_mut() {
                        if let StdinTarget::File { data, pos, .. } = &mut stdio.stdin {
                            if *pos < data.len() {
                                count = buffer.len().min(data.len() - *pos);
                                buffer[..count].copy_from_slice(&data[*pos..*pos + count]);
                                *pos += count;
                            }
                        }
                    }
                }
                match write_user(ptr, &buffer[..count]) {
                    Ok(()) => count as i64,
                    Err(error) => error,
                }
            }
            StdinTarget::Pipe(id) => {
                let mut buffer = vec![0u8; len as usize];
                loop {
                    let maybe = {
                        let mut pipes = PIPES.lock();
                        pipes.get_mut(id).map(|pipe| {
                            let count = pipe.read(&mut buffer);
                            let eof = pipe.is_eof() || pipe.is_reader_closed();
                            (count, eof)
                        })
                    };
                    let (count, eof) = match maybe {
                        Some(values) => values,
                        None => return 0,
                    };
                    if count > 0 {
                        return match write_user(ptr, &buffer[..count]) {
                            Ok(()) => count as i64,
                            Err(error) => error,
                        };
                    }
                    if eof {
                        return 0;
                    }
                    x86_64::instructions::interrupts::enable();
                    interrupts::wait_ticks(1);
                }
            }
        }
    } else if fd >= 3 {
        let result = with_process(|process| -> Result<Vec<u8>, i64> {
            let mut buffer = vec![0u8; len as usize];
            let count = process.handles.read(fd, &mut buffer)?;
            buffer.truncate(count);
            Ok(buffer)
        });
        let bytes = match result {
            Ok(inner) => match inner {
                Ok(bytes) => bytes,
                Err(error) => return error,
            },
            Err(error) => return error,
        };
        match write_user(ptr, &bytes) {
            Ok(()) => bytes.len() as i64,
            Err(error) => error,
        }
    } else {
        ERR_BAD_FD
    }
}

fn sys_open(path_ptr: u64, path_len: u64, flags: u64) -> i64 {
    if flags > OPEN_APPEND as u64 {
        return ERR_BAD_ARG;
    }
    let flags = flags as u32;
    let bytes = match read_user(path_ptr, path_len, false) {
        Ok(bytes) => bytes,
        Err(error) => return error,
    };
    if !syscall::validate_user_path(&bytes) {
        return ERR_BAD_ARG;
    }
    let Ok(path) = core::str::from_utf8(&bytes) else {
        return ERR_BAD_ARG;
    };
    let actor = process_actor();
    let data = match flags {
        OPEN_READ => match kfs::read_as(actor, path) {
            Ok(data) => data,
            Err(error) => return fs_error_code(error),
        },
        OPEN_WRITE => {
            if let Err(error) = kfs::write_bytes_as(actor, path, &[]) {
                return fs_error_code(error);
            }
            Vec::new()
        }
        OPEN_APPEND => match kfs::read_as(actor, path) {
            Ok(data) => data,
            Err(kernel::fs::FsError::NotFound) => {
                if let Err(error) = kfs::write_bytes_as(actor, path, &[]) {
                    return fs_error_code(error);
                }
                Vec::new()
            }
            Err(error) => return fs_error_code(error),
        },
        _ => return ERR_BAD_ARG,
    };
    let result = with_process(|process| process.handles.open(path.to_string(), data, flags));
    match result {
        Ok(inner) => match inner {
            Ok(fd) => fd as i64,
            Err(error) => error,
        },
        Err(error) => error,
    }
}

fn sys_close(fd: u64) -> i64 {
    let result = with_process(|process| process.handles.close(fd));
    match result {
        Ok(inner) => match inner {
            Ok(()) => 0,
            Err(error) => error,
        },
        Err(error) => error,
    }
}

fn frame_user_return(frame: *mut SyscallFrame) -> UserReturnFrame {
    let raw = frame as *const u64;
    let mut regs = [0u64; 15];
    for (index, slot) in regs.iter_mut().enumerate() {
        *slot = unsafe { *raw.add(index) };
    }
    UserReturnFrame {
        regs,
        rip: unsafe { *raw.add(15) },
        cs: unsafe { *raw.add(16) },
        rflags: unsafe { *raw.add(17) },
        rsp: unsafe { *raw.add(18) },
        ss: unsafe { *raw.add(19) },
    }
}

fn sys_fork(frame: *mut SyscallFrame) -> i64 {
    reap_finished();
    let Some(parent_slot) = tasks::current_user_slot() else {
        return ERR_BAD_ARG;
    };
    let parent_pid = tasks::current_task_pid();
    let actor = process_actor();
    let (name, space) = {
        let table = PROCESSES.lock();
        let Some(parent) = table.get(parent_slot) else {
            return ERR_BAD_ARG;
        };
        let wrapped = vmm::UserSpace {
            space: parent.space.clone(),
        };
        let child_space = match vmm::clone_user_space(&wrapped) {
            Ok(space) => space,
            Err(error) => {
                crate::console::write_bytes(format!("fork: {}\n", error).as_bytes());
                return ERR_IO;
            }
        };
        (parent.name.clone(), child_space)
    };
    let parent_path = PROCESS_PATHS.lock()[parent_slot].clone();
    let parent_stdio = stdio_for_slot(parent_slot);
    let mut table = PROCESSES.lock();
    let Some(child_slot) = (0..MAX_USER_PROCESSES)
        .find(|slot| !table.is_used(*slot) && !tasks::user_slot_used(*slot))
    else {
        drop(table);
        vmm::destroy_user_space(space);
        return ERR_NO_SLOTS;
    };
    let pid = match table.spawn_forked(child_slot, parent_slot, parent_pid, space.space.clone()) {
        Ok(pid) => pid,
        Err(_) => {
            drop(table);
            vmm::destroy_user_space(space);
            return ERR_NO_SLOTS;
        }
    };
    let cr3 = table.get(child_slot).map(|p| p.space.pml4_phys).unwrap_or(0);
    drop(table);
    PROCESS_ACTORS.lock()[child_slot] = Some(actor);
    PROCESS_PATHS.lock()[child_slot] = parent_path;
    set_stdio_for_slot(child_slot, parent_stdio);
    PROCESS_SIGNALS.lock()[child_slot] = SignalState::new();
    let mut child_frame = frame_user_return(frame);
    child_frame.regs[14] = 0; // fork returns 0 in the child
    if let Err(error) = tasks::spawn_forked_user_task(child_slot, pid, &name, cr3, &child_frame) {
        release_process(child_slot);
        return if error.contains("already in use") {
            ERR_NO_SLOTS
        } else {
            ERR_IO
        };
    }
    pid as i64
}

fn parse_exec_argv(packed: &[u8], path: &str) -> Result<Vec<String>, i64> {
    kernel::pipeline::parse_exec_argv(packed, path).map_err(|_| ERR_BAD_ARG)
}

fn sys_exec(frame: *mut SyscallFrame, path_ptr: u64, path_len: u64, argv_ptr: u64, argv_len: u64) -> i64 {
    if argv_len > MAX_IO_LEN {
        return ERR_TOO_LARGE;
    }
    let path_bytes = match read_user(path_ptr, path_len, false) {
        Ok(bytes) => bytes,
        Err(error) => return error,
    };
    if !syscall::validate_user_path(&path_bytes) {
        return ERR_BAD_ARG;
    }
    let Ok(path) = core::str::from_utf8(&path_bytes) else {
        return ERR_BAD_ARG;
    };
    let packed = match read_user(argv_ptr, argv_len, false) {
        Ok(bytes) => bytes,
        Err(error) => return error,
    };
    let argv = match parse_exec_argv(&packed, path) {
        Ok(argv) => argv,
        Err(error) => return error,
    };
    let Some(slot) = tasks::current_user_slot() else {
        return ERR_BAD_ARG;
    };
    let actor = process_actor();
    let bytes = match kfs::read_executable_as(actor, path) {
        Ok(bytes) => bytes,
        Err(error) => return fs_error_code(error),
    };
    let image = match elf::parse_elf64(&bytes) {
        Ok(image) => image,
        Err(_) => return ERR_BAD_ARG,
    };
    let space = match vmm::create_elf_space(&image, &bytes) {
        Ok(space) => space,
        Err(_) => return ERR_IO,
    };
    let user_rsp = match build_argv(&space, &argv) {
        Ok(rsp) => rsp,
        Err(_) => {
            vmm::destroy_user_space(space);
            return ERR_BAD_ARG;
        }
    };
    let new_cr3 = space.space.pml4_phys;
    let old_space = {
        let mut table = PROCESSES.lock();
        let Some(process) = table.get_mut(slot) else {
            vmm::destroy_user_space(space);
            return ERR_BAD_ARG;
        };
        let old = core::mem::replace(&mut process.space, space.space);
        process.name = basename(path).to_string();
        old
    };
    PROCESS_PATHS.lock()[slot] = Some(path.to_string());
    PROCESS_SIGNALS.lock()[slot].clear();
    tasks::set_current_user_image(new_cr3, basename(path));
    vmm::switch_cr3(new_cr3);
    vmm::destroy_user_space(vmm::UserSpace { space: old_space });
    let raw = frame as *mut u64;
    for index in 0..15 {
        unsafe { *raw.add(index) = 0 };
    }
    unsafe {
        *raw.add(15) = image.entry;
        *raw.add(16) = (gdt::USER_CODE_SELECTOR | 3) as u64;
        *raw.add(17) = 0x202;
        *raw.add(18) = user_rsp;
        *raw.add(19) = (gdt::USER_DATA_SELECTOR | 3) as u64;
    }
    0
}

fn encode_task_status(exit_code: i64, killed: bool, signal: u32) -> i64 {
    if killed {
        let sig = if signal != 0 {
            signal
        } else if exit_code == 139 {
            11
        } else {
            SIGKILL
        };
        signals::encode_signal(sig)
    } else {
        signals::encode_exit(exit_code as i32)
    }
}

fn sys_waitpid(pid_arg: u64) -> i64 {
    let Some(current_slot) = tasks::current_user_slot() else {
        return ERR_BAD_ARG;
    };
    let parent_pid = tasks::current_task_pid();
    let want_any = pid_arg == u64::MAX || pid_arg == 0;
    loop {
        let target = {
            let table = PROCESSES.lock();
            let mut found = None;
            for slot in 0..MAX_USER_PROCESSES {
                if slot == current_slot {
                    continue;
                }
                if let Some(proc) = table.get(slot) {
                    if proc.parent_pid == parent_pid && (want_any || proc.pid == pid_arg) {
                        found = Some((slot, proc.pid));
                        break;
                    }
                }
            }
            found
        };
        let Some((slot, _child_pid)) = target else {
            return ERR_NO_CHILD;
        };
        if tasks::user_slot_finished(slot) {
            let (exit_code, killed, signal) =
                tasks::task_result_signal(slot).unwrap_or((139, true, 11));
            release_process(slot);
            tasks::reap_task(slot);
            return encode_task_status(exit_code, killed, signal);
        }
        if interrupts::take_ctrl_c() {
            tasks::signal_user_slot(slot, SIGINT);
        }
        x86_64::instructions::interrupts::enable();
        interrupts::wait_ticks(1);
    }
}

fn sys_kill(pid: u64, signal_arg: u64) -> i64 {
    if signal_arg != SIGINT as u64 && signal_arg != SIGKILL as u64 && signal_arg != SIGTERM as u64 {
        return ERR_BAD_SIGNAL;
    }
    let sig = signal_arg as u32;
    let current_pid = tasks::current_task_pid();
    if pid == current_pid {
        return ERR_BAD_ARG;
    }
    let actor = process_actor();
    let target = {
        let table = PROCESSES.lock();
        let Some(slot) = table.slot_of_pid(pid) else {
            return ERR_BAD_PID;
        };
        if tasks::user_slot_finished(slot) {
            return ERR_BAD_PID;
        }
        let target_actor = PROCESS_ACTORS.lock()[slot];
        (slot, target_actor)
    };
    if let Some(target_actor) = target.1 {
        if !actor.is_admin && actor.uid != target_actor.uid {
            return ERR_PERMISSION_DENIED;
        }
    }
    match tasks::signal_user_by_pid(pid, sig) {
        Ok(_) => 0,
        Err(error) => {
            if error.contains("no task") {
                ERR_BAD_PID
            } else if error.contains("current") {
                ERR_BAD_ARG
            } else {
                ERR_BAD_SIGNAL
            }
        }
    }
}

/// Called by the `int 0x80` assembly stub with a pointer to the saved registers.
/// Returns the value that the stub puts in RAX for the user program.
#[unsafe(no_mangle)]
pub extern "C" fn aegis_syscall_dispatch(frame: *mut SyscallFrame) -> u64 {
    let frame_ptr = frame;
    let frame = unsafe { &mut *frame };
    let result: i64 = match frame.rax {
        SYS_WRITE => sys_write(frame.rdi, frame.rsi, frame.rdx),
        SYS_EXIT => tasks::exit_current_user(frame.rdi as i64),
        SYS_YIELD => {
            tasks::yield_current();
            0
        }
        SYS_GETPID => tasks::current_task_pid() as i64,
        SYS_TICKS => interrupts::ticks() as i64,
        SYS_READ => sys_read(frame.rdi, frame.rsi, frame.rdx),
        SYS_OPEN => sys_open(frame.rdi, frame.rsi, frame.rdx),
        SYS_CLOSE => sys_close(frame.rdi),
        SYS_FORK => sys_fork(frame_ptr),
        SYS_EXEC => sys_exec(frame_ptr, frame.rdi, frame.rsi, frame.rdx, frame.rcx),
        SYS_WAITPID => sys_waitpid(frame.rdi),
        SYS_KILL => sys_kill(frame.rdi, frame.rsi),
        _ => ERR_BAD_SYSCALL,
    };
    result as u64
}

/// Kills the current user task after a page fault.
pub fn user_fault_page(fault_address: u64, rip: u64, error_code: u64) -> ! {
    let name = tasks::current_task_name();
    let name = name.as_str();
    if !console::try_write_fmt(format_args!(
        "\nUSER FAULT: user program '{}' killed: page fault at {:#018x}, accessed {:#018x}, error {}\n",
        name, rip, fault_address, error_code
    )) {
        serial::raw_fmt(format_args!(
            "\nUSER FAULT: user program '{}' killed: page fault at {:#018x}, accessed {:#018x}, error {}\n",
            name, rip, fault_address, error_code
        ));
    }
    tasks::kill_current_user(139)
}

/// Kills the current user task after an exception without an error code.
pub fn user_fault_exception(kind: &str, rip: u64) -> ! {
    let name = tasks::current_task_name();
    let name = name.as_str();
    if !console::try_write_fmt(format_args!(
        "\nUSER FAULT: user program '{}' killed: {} at {:#018x}\n",
        name, kind, rip
    )) {
        serial::raw_fmt(format_args!(
            "\nUSER FAULT: user program '{}' killed: {} at {:#018x}\n",
            name, kind, rip
        ));
    }
    tasks::kill_current_user(139)
}

/// Kills the current user task after an exception with an error code.
pub fn user_fault_exception_with_code(kind: &str, rip: u64, error_code: u64) -> ! {
    let name = tasks::current_task_name();
    let name = name.as_str();
    if !console::try_write_fmt(format_args!(
        "\nUSER FAULT: user program '{}' killed: {} at {:#018x}, error code {:#x}\n",
        name, kind, rip, error_code
    )) {
        serial::raw_fmt(format_args!(
            "\nUSER FAULT: user program '{}' killed: {} at {:#018x}, error code {:#x}\n",
            name, kind, rip, error_code
        ));
    }
    tasks::kill_current_user(139)
}

/// Releases one process-table slot and frees all of its address-space frames.
fn release_process(slot: usize) -> Option<String> {
    if slot < MAX_USER_PROCESSES {
        flush_stdio(slot);
    }
    let result = tasks::task_result_signal(slot);
    let mut table = PROCESSES.lock();
    let parent_pid = table.get(slot).map(|p| p.parent_pid).unwrap_or(0);
    let removed = table.remove(slot);
    // Orphaned children become shell children so they can be reaped.
    if let Some(removed_ref) = removed.as_ref() {
        for index in 0..MAX_USER_PROCESSES {
            if let Some(proc) = table.get_mut(index) {
                if proc.parent_pid == removed_ref.pid {
                    proc.parent_pid = 0;
                }
            }
        }
    }
    drop(table);
    if let Some(removed) = removed {
        if parent_pid == 0 {
            if let Some((exit_code, killed, signal)) = result {
                record_last_status(removed.pid, exit_code, killed, signal);
            }
        }
        if slot < MAX_USER_PROCESSES {
            PROCESS_ACTORS.lock()[slot] = None;
            PROCESS_PATHS.lock()[slot] = None;
            PROCESS_SIGNALS.lock()[slot] = SignalState::new();
        }
        for frame in removed.frames {
            memory::free_frame(frame);
        }
        Some(removed.name)
    } else {
        None
    }
}

fn reserve_process(name: &str, space: vmm::UserSpace) -> Result<(usize, u64), String> {
    let mut table = PROCESSES.lock();
    let free_slot = (0..MAX_USER_PROCESSES)
        .find(|slot| !table.is_used(*slot) && !tasks::user_slot_used(*slot));
    let _ = name;
    let Some(slot) = free_slot else {
        drop(table);
        vmm::destroy_user_space(space);
        return Err("too many user programs are running (max 5)".to_string());
    };
    match table.spawn(slot, name.to_string(), space.space) {
        Ok(pid) => Ok((slot, pid)),
        Err(error) => Err(error.as_str().to_string()),
    }
}

/// Reaps user programs that finished or were killed, except `skip_slot`.
fn reap_finished_except(skip_slot: Option<usize>) {
    for slot in 0..MAX_USER_PROCESSES {
        if Some(slot) == skip_slot {
            continue;
        }
        if tasks::user_slot_finished(slot) {
            // Keep a finished child until its parent calls waitpid, but reap
            // it when the parent is gone (orphan).
            let keep_for_parent = {
                let table = PROCESSES.lock();
                match table.get(slot) {
                    Some(proc) if proc.parent_pid != 0 => table
                        .slot_of_pid(proc.parent_pid)
                        .map(|parent_slot| {
                            parent_slot != slot && !tasks::user_slot_finished(parent_slot)
                        })
                        .unwrap_or(false),
                    _ => false,
                }
            };
            if keep_for_parent {
                continue;
            }
            release_process(slot);
            tasks::reap_task(slot);
        }
    }
}

/// Reaps every finished or killed user program. Called while the shell is
/// idle and before `ps`, `kill` and memory baseline checks.
pub fn reap_finished() {
    reap_finished_except(None);
}

fn wait_for_slot(slot: usize) -> (i64, bool, u32) {
    while !tasks::user_slot_finished(slot) {
        reap_finished_except(Some(slot));
        if interrupts::take_ctrl_c() {
            tasks::signal_user_slot(slot, SIGINT);
        }
        interrupts::wait_ticks(1);
    }
    let result = tasks::task_result_signal(slot).unwrap_or((139, true, 0));
    reap_finished_except(Some(slot));
    release_process(slot);
    tasks::reap_task(slot);
    result
}

fn basename(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) if index + 1 < path.len() => &path[index + 1..],
        _ => path,
    }
}

/// Writes the initial stack layout `[argc][argv...][null][strings]` into the
/// user stack and returns the initial RSP.
fn build_argv(space: &vmm::UserSpace, argv: &[String]) -> Result<u64, String> {
    let mut strings_size = 0usize;
    for arg in argv {
        strings_size += arg.len() + 1;
    }
    if strings_size > 2048 || argv.len() > 64 {
        return Err("argument list is too long".to_string());
    }
    let table_size = (argv.len() + 2) * 8;
    let data_start = ELF_STACK_TOP - strings_size as u64;
    if data_start < ELF_STACK_BOTTOM + 256 {
        return Err("argument list does not fit on the user stack".to_string());
    }
    let table_start = data_start - table_size as u64;
    if table_start < ELF_STACK_BOTTOM + 128 {
        return Err("argument list does not fit on the user stack".to_string());
    }
    let mut cursor = data_start;
    let mut pointers: Vec<u64> = Vec::with_capacity(argv.len());
    for arg in argv {
        let bytes = arg.as_bytes();
        let mut with_nul = Vec::with_capacity(bytes.len() + 1);
        with_nul.extend_from_slice(bytes);
        with_nul.push(0);
        if !vmm::write_user_memory(space, cursor, &with_nul) {
            return Err("could not write arguments to the user stack".to_string());
        }
        pointers.push(cursor);
        cursor += with_nul.len() as u64;
    }
    let mut table = Vec::with_capacity(table_size);
    table.extend_from_slice(&(argv.len() as u64).to_le_bytes());
    for pointer in &pointers {
        table.extend_from_slice(&pointer.to_le_bytes());
    }
    table.extend_from_slice(&0u64.to_le_bytes());
    if !vmm::write_user_memory(space, table_start, &table) {
        return Err("could not write the argument table to the user stack".to_string());
    }
    Ok(table_start)
}

fn load_elf_space(path: &str) -> Result<(vmm::UserSpace, elf::ElfImage, String), String> {
    let actor = crate::auth::actor();
    let bytes = kfs::read_executable_as(actor, path)
        .map_err(|error| format!("cannot load {}: {}", path, error.as_str()))?;
    let image = elf::parse_elf64(&bytes).map_err(|error| format!("cannot load {}: {}", path, error))?;
    let space = vmm::create_elf_space(&image, &bytes)
        .map_err(|error| format!("cannot load {}: {}", path, error))?;
    Ok((space, image, basename(path).to_string()))
}

/// Starts a validated ELF64 from AegisFS in the background. Returns the new
/// pid, process slot and program name.
pub fn spawn_elf(path: &str, args: &[&str]) -> Result<SpawnedProgram, String> {
    spawn_elf_with_stdio(path, args, Stdio::terminal())
}

/// Like [`spawn_elf`] but sets the child's standard streams (pipes or files).
pub fn spawn_elf_with_stdio(
    path: &str,
    args: &[&str],
    stdio: Stdio,
) -> Result<SpawnedProgram, String> {
    reap_finished();
    let (space, image, name) = load_elf_space(path)?;
    let mut argv: Vec<String> = Vec::with_capacity(args.len() + 1);
    argv.push(path.to_string());
    for arg in args {
        argv.push((*arg).to_string());
    }
    let user_rsp = match build_argv(&space, &argv) {
        Ok(rsp) => rsp,
        Err(error) => {
            vmm::destroy_user_space(space);
            return Err(error);
        }
    };
    let cr3 = space.space.pml4_phys;
    let spawn_actor = crate::auth::actor();
    let (slot, pid) = reserve_process(&name, space)?;
    if slot < MAX_USER_PROCESSES {
        PROCESS_ACTORS.lock()[slot] = Some(spawn_actor);
        PROCESS_PATHS.lock()[slot] = Some(path.to_string());
        set_stdio_for_slot(slot, stdio);
        PROCESS_SIGNALS.lock()[slot] = SignalState::new();
    }
    if let Err(error) = tasks::spawn_user_task(slot, pid, &name, cr3, image.entry, user_rsp) {
        release_process(slot);
        return Err(error.to_string());
    }
    Ok(SpawnedProgram { pid, slot, name })
}

/// Loads and runs a static ELF64 from AegisFS in the foreground and waits for
/// it to exit or be killed. `args` does not include argv[0]; the path is used.
pub fn run_elf(path: &str, args: &[&str]) -> Result<FinishedProgram, String> {
    run_elf_with_stdio(path, args, Stdio::terminal())
}

/// Runs an ELF in the foreground with the given standard streams.
pub fn run_elf_with_stdio(
    path: &str,
    args: &[&str],
    stdio: Stdio,
) -> Result<FinishedProgram, String> {
    let started = spawn_elf_with_stdio(path, args, stdio)?;
    let (exit_code, killed, signal) = wait_for_slot(started.slot);
    Ok(FinishedProgram {
        name: started.name,
        exit_code,
        killed,
        signal,
    })
}

/// Waits for a specific spawned program (used by the pipeline engine).
pub fn wait_program(spawned: &SpawnedProgram) -> FinishedProgram {
    let (exit_code, killed, signal) = wait_for_slot(spawned.slot);
    FinishedProgram {
        name: spawned.name.clone(),
        exit_code,
        killed,
        signal,
    }
}

/// Writes a whole buffer to a redirected file for a builtin pipeline stage.
pub fn write_file_redirect(path: &str, append: bool, bytes: &[u8]) -> Result<(), String> {
    let actor = crate::auth::actor();
    let mut data = if append {
        match kfs::read_as(actor, path) {
            Ok(data) => data,
            Err(kernel::fs::FsError::NotFound) => Vec::new(),
            Err(error) => return Err(error.as_str().to_string()),
        }
    } else {
        Vec::new()
    };
    if append {
        data.extend_from_slice(bytes);
    } else {
        data = bytes.to_vec();
    }
    kfs::write_bytes_as(actor, path, &data).map_err(|error| error.as_str().to_string())
}

/// Reads all bytes of an input redirection file for a builtin pipeline stage.
pub fn read_input_file(path: &str) -> Result<Vec<u8>, String> {
    kfs::read_as(crate::auth::actor(), path).map_err(|error| error.as_str().to_string())
}

/// Waits for a program started by the shell in the background, from the
/// shell's `wait <pid>` command. Returns `(exit_code, killed, signal)`.
pub fn wait_shell_pid(pid: u64) -> Result<(i64, bool, u32), String> {
    if let Some(status) = take_last_status(pid) {
        return Ok(status);
    }
    let slot = {
        let table = PROCESSES.lock();
        table.slot_of_pid(pid)
    };
    let Some(slot) = slot else {
        return Err(format!("no user program with pid {}", pid));
    };
    loop {
        if tasks::user_slot_finished(slot) {
            let result = tasks::task_result_signal(slot).unwrap_or((139, true, 0));
            release_process(slot);
            tasks::reap_task(slot);
            let _ = take_last_status(pid);
            return Ok(result);
        }
        reap_finished_except(Some(slot));
        interrupts::wait_ticks(1);
    }
}

/// Stops a user program with `signal` after checking that the current shell
/// user may signal it (admin, or the same uid as the program's starter).
pub fn kill_pid_signal(pid: u64, sig: u32) -> Result<KilledProgram, String> {
    reap_finished();
    let actor = crate::auth::actor();
    {
        let table = PROCESSES.lock();
        let Some(slot) = table.slot_of_pid(pid) else {
            return Err(String::from("no task with that pid"));
        };
        if let Some(target_actor) = PROCESS_ACTORS.lock()[slot] {
            if !actor.is_admin && actor.uid != target_actor.uid {
                return Err(String::from("Permission denied"));
            }
        }
    }
    let killed = tasks::signal_user_by_pid(pid, sig).map_err(|error| error.to_string())?;
    release_process(killed.slot);
    tasks::reap_task(killed.slot);
    Ok(KilledProgram {
        name: killed.name.as_str().to_string(),
        pid: killed.pid,
        signal: sig,
    })
}

/// Metadata for `ps`: parent pid, program path and owning uid of a process.
pub fn process_extra(pid: u64) -> (u64, String, Option<u32>) {
    let table = PROCESSES.lock();
    let Some(slot) = table.slot_of_pid(pid) else {
        return (0, String::new(), None);
    };
    let parent = table.get(slot).map(|p| p.parent_pid).unwrap_or(0);
    drop(table);
    let path = PROCESS_PATHS.lock()[slot].clone().unwrap_or_default();
    let uid = PROCESS_ACTORS.lock()[slot].map(|actor| actor.uid);
    (parent, path, uid)
}

/// Runs an embedded legacy user program in ring 3 and waits for it to finish.
///
/// Only the shell task calls this. When `capture` is true, the program's
/// console output is saved for the boot self-test instead of being printed.
pub fn run_program(name: &str, capture: bool) -> Result<RunResult, &'static str> {
    let program = find_program(name).ok_or("unknown program")?;
    let space = vmm::create_user_space(program.code)?;
    let cr3 = space.space.pml4_phys;

    if capture {
        capture_start();
    }
    let (slot, pid) = match reserve_process(program.name, space) {
        Ok(values) => values,
        Err(_) => {
            if capture {
                capture_stop();
            }
            return Err("too many user programs are running");
        }
    };
    let user_rsp = USER_STACK_TOP - 8;
    let spawn_actor = crate::auth::actor();
    if slot < MAX_USER_PROCESSES {
        PROCESS_ACTORS.lock()[slot] = Some(spawn_actor);
        PROCESS_PATHS.lock()[slot] = None;
        set_stdio_for_slot(slot, Stdio::terminal());
        PROCESS_SIGNALS.lock()[slot] = SignalState::new();
    }
    if let Err(error) = tasks::spawn_user_task(
        slot,
        pid,
        program.name,
        cr3,
        USER_CODE_BASE,
        user_rsp,
    ) {
        if capture {
            capture_stop();
        }
        release_process(slot);
        return Err(error);
    }

    while !tasks::user_slot_finished(slot) {
        reap_finished_except(Some(slot));
        if interrupts::take_ctrl_c() {
            tasks::signal_user_slot(slot, SIGINT);
        }
        interrupts::wait_ticks(1);
    }
    if capture {
        capture_stop();
    }
    let (exit_code, killed) = tasks::task_result(slot).unwrap_or((139, true));
    reap_finished_except(Some(slot));
    release_process(slot);
    tasks::reap_task(slot);
    Ok(RunResult { exit_code, killed })
}
