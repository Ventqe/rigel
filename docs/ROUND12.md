# Milestone 12 - Twelfth Light: real user programs

Aegis 0.12 loads and runs **static ELF64 programs from the AegisFS filesystem**
and runs several programs at the same time as separate processes with their own
address space, kernel stack, handle table and `pid`. The privacy rules from
milestone 11 stay in force: networking is off after every boot, nothing
auto-starts, there is no telemetry, and nothing is written to the persistent
data disk unless the person runs `sync`.

## What changed

### ELF64 loader (`kernel/src/elf.rs`, `kernel/src/vmm.rs`, `kernel/src/tasks.rs`)

- Pure ELF64 validation in `elf.rs` (host-tested): magic, class 64-bit, little
  endian, version 1, type `ET_EXEC`, machine x86_64, header size 64, program
  header size 56, program-header table inside the file, at most 8 program
  headers and only `PT_LOAD` segments used (other types such as
  `PT_GNU_STACK` are ignored). Each `PT_LOAD` must have `p_memsz > 0`,
  `p_filesz <= p_memsz`, page-aligned `p_vaddr` and `p_offset`, a file range
  inside the file, no address overflow, an address at or above `0x1000`, an end
  below the user limit (`0x0000_0080_0000_0000`), no overlap with the user
  stack or guard page and no overlap with another `PT_LOAD` page range. The
  total is capped at 1024 pages (4 MiB) per program and a file at the AegisFS
  limit of 64 KiB. There must be at least one `PT_LOAD` and the entry point must
  lie in an executable segment's page range. Bad files return a clear error and
  are never mapped.
- **No write+execute pages.** A `PT_LOAD` with both write and execute flags is
  rejected (`write+execute segment is not allowed`), and the page-permission
  rule never produces a page that is both writable and executable. Read-only
  and executable segments are mapped read-only user pages; read-write data and
  BSS pages are mapped writable and **non-executable** (the kernel enables
  `EFER.NXE` and sets the no-execute bit on non-executable user pages). BSS is
  zeroed by allocating zeroed frames before copying the file bytes.
- **Fresh address space per program.** `vmm::create_elf_space` builds a fresh
  PML4, shares kernel entries 1..512 supervisor-only (entry 0 is user space),
  and maps each `PT_LOAD` segment at its own virtual address. Programs link at
  base `0x4000_0000`. Every 4 KiB page and every page-table frame is tracked so
  `destroy_user_space` frees them all when the process is reaped.
- **Stack and guard page.** Each program gets a 4-page (16 KiB) user stack with
  its top at `0x0000_0000_8000_0000`. The page directly below the stack is left
  unmapped as a guard page, and an ELF segment that would cover the stack or
  guard page is rejected.
- **Arguments.** The initial user stack holds `argc`, `argc` pointers to
  NUL-terminated argument strings (argv[0] is the path typed on the command
  line) and a null terminator; the user start code reads them.

### User library and example programs (`user/`, `scripts/build_user.sh`)

- `user/src/lib.rs` is the `aegis_user` no_std library crate: its own `_start`
  assembly entry, `int 0x80` wrappers for `write`, `exit`, `yield`, `getpid`,
  `ticks`, `read`, `open` and `close`, output helpers, argument helpers and a
  panic handler that prints `user panic` and exits 101. Each program exports
  `user_main(argc, argv) -> i32`.
- Programs in `user/programs/` built offline by `make user` /
  `scripts/build_user.sh` with the installed nightly `rustc` for
  `x86_64-unknown-none` and the linker script `user/user.ld` into static ELF64
  executables in `build/user/`:
  - `hello.elf`: prints `Hello from Aegis user program!` and exits 0.
  - `args.elf`: prints `argc = N` and one `arg[i] = <text>` line per argument.
  - `cat.elf`: opens a file (argv[1]) with `open`, reads it in chunks and
    writes it to stdout, then closes it; clear errors and exit code 1 on
    failure.
  - `wc.elf`: counts lines, words and bytes of a file and prints
    `<lines> <words> <bytes> <path>`.
  - `spin.elf`: prints `spin: started pid <pid>` and loops calling `yield`.
  - `badptr.elf`: reads unmapped address 0 on purpose (page fault).
  - `divzero.elf`: divides by zero on purpose (CPU divide error).
- `user.ld` links at `0x40000000` with entry `_start` and page-aligned
  `PT_LOAD` segments: one read+execute segment for text and rodata, and one
  read+write segment for data and BSS when present. No segment is write+execute.
- The old embedded built-in programs `run hello`, `run badptr` and `run badcall`
  still work unchanged alongside ELF programs; they keep the old
  one-code-page/one-stack-page layout and the old output strings.

### Syscalls and handles (`kernel/src/syscall.rs`, `kernel/src/handles.rs`)

- Existing `int 0x80` numbers are unchanged: 1 `write`, 2 `exit`, 3 `yield`,
  4 `getpid`, 5 `ticks`, 6 `read`. New numbers: 7 `open(path_ptr, path_len,
  flags)` and 8 `close(fd)`. `write` works on fd 1 and 2 (console) and fd 3 or
  higher (files); `read` works on fd 0 (non-blocking keyboard) and fd 3 or
  higher (files). The calling convention is still RAX = number,
  RDI/RSI/RDX = arguments, RAX = return value.
- Error codes are negative: -1 bad syscall, -2 bad pointer, -3 bad fd, -4 too
  large, -5 bad argument, -6 not found, -7 I/O error, -8 handle table full, -9
  not writable. A bad syscall number returns -1 and a bad pointer passed to a
  syscall returns -2; invalid memory access or a divide error kills only that
  program.
- Each process has a handle table of 8 file handles (fds 3..=10) in
  `handles.rs` (host-tested). `open` flags: `OPEN_READ=0`, `OPEN_WRITE=1`
  (create/truncate), `OPEN_APPEND=2`. Opening a read-only file loads its bytes;
  writes update the in-memory file through the kernel filesystem (and only the
  in-memory tree, never the disk until `sync`). Files are capped at the
  filesystem limit of 65536 bytes. `close` drops the handle; process exit,
  kill and cleanup close all handles.
- Pointer and length checks use the current process's mapped read-only and
  read-write regions (`UserMemory`/`MemRegion` in `syscall.rs`, host-tested):
  writes must lie in writable regions, reads in readable regions, zero-length
  requests touch nothing, overflows and requests over 4096 bytes are rejected,
  and the code segment is not writable. Paths must start with `/`, be printable
  ASCII and be at most 256 bytes; the kernel filesystem validates the path.

### Processes, `ps`, `kill` and `run`

- Up to **5 user processes** run at once (scheduler task slots 3..=7) beside
  the shell, ticker and counter kernel tasks. Each user task has its own
  per-slot kernel stack; the TSS RSP0 privilege stack pointer is updated on
  every switch so ring 3 syscalls and interrupts for a process use that
  process's kernel stack. `kernel/src/proc.rs` (host-tested) holds the process
  table, resource records, address-space tracking and cleanup.
- User `pid`s start at 100 and increase. `getpid` returns the process `pid`.
  The `ps` command lists kernel tasks and user programs with `PID`, `NAME`,
  `STATE` and `KIND` (`kernel` or `user`).
- `run <path> [args...]` loads the ELF at `<path>` from AegisFS, validates it,
  maps it, creates a process and waits for it; it then prints
  `User program '<name>' exited with code N` or
  `User program '<name>' killed (exit code 139)`. `run <path> [args...] &`
  starts it in the background and prints
  `Started '<name>' in the background (pid N).`. Errors print
  `run: cannot load <path>: <reason>` (or a clear usage/not-found error) and
  leave the shell and other programs running.
- `kill <pid>` marks a user program for termination, prints
  `Killed user program '<name>' (pid N).`, and its resources are reaped:
  handles closed, all user frames and page-table frames freed. Kernel tasks
  cannot be killed (`kill: that pid is a kernel task`); unknown pids get
  `kill: no task with that pid`.
- A fault in user mode prints
  `USER FAULT: user program '<name>' killed: <reason> at ...` (for example a
  page fault or a divide error), kills only that process with exit code 139,
  closes its handles, frees its frames and leaves the shell and other programs
  running. Finished and killed user tasks are reaped and their heap memory and
  frames are released.

### Uploading programs (`put <path>`, QEMU fw_cfg)

- `put <path>` writes an ELF into the in-memory AegisFS (create `/bin` first
  with `mkdir /bin`). It first looks for a QEMU fw_cfg file item named
  `opt/aegis/prog/<basename of path>` (for example `put /bin/hello` looks for
  `opt/aegis/prog/hello`). When present, the bytes are loaded into AegisFS and
  it prints `Put <path>: N bytes (from fw_cfg), in memory until sync.`.
- `./run.sh`, `make run` and `./run.sh uefi` attach every `build/user/*.elf`
  as such an fw_cfg item (the stem of the file name is the item name). This is
  a test and development convenience, not auto-run: the person still types
  `put` and `run`. Without a fw_cfg item, `put <path>` reads **hex lines from
  the shell input** until a line containing only `.` and decodes them; this is
  the path for real hardware and tiny programs.
- Uploaded files stay in memory and are saved only by `sync`, which encrypts
  the whole filesystem image as before. Networking stays off at boot; nothing
  is fetched or sent by uploading or running a program.

### Shell, boot and version

- New shell commands: `put <path>`, `ps`, `kill <pid>`, and the extended
  `run <path> [args...] [&]` (the old `run hello`, `run badptr`, `run badcall`
  names still work). Help, about, version, welcome and `privacy` text are
  updated.
- Boot keeps the existing lines and the embedded ring 3 self-test. Version is
  0.12.0; banner `Aegis 0.12 - Twelfth Light`; desktop marker
  `Desktop mode: Aegis 0.12 - Twelfth Light (Esc returns to shell)`.

## Privacy behaviour

- Networking is still off after every boot, with no automatic connections,
  DHCP, DNS, background traffic or telemetry from the kernel or from user
  programs. No network syscalls exist for user programs.
- No program starts by itself. `put` only copies bytes into the in-memory
  filesystem; `run` and `run ... &` start programs only when typed.
- ELF files, arguments, program output and handle writes stay in memory.
  Nothing touches the persistent data disk until the person runs `sync`.
- No process or file logging is kept. The console and serial mirror show only
  the output that commands and programs print.
- A fault kills only the faulty program. Other programs, kernel tasks and the
  shell keep running.

## Tests

- Host tests in `kernel/src/elf.rs` cover strict ELF64 validation and segment
  parsing, the no-write+execute rule and entry/overlap/alignment/size limits;
  `handles.rs` covers the handle table, read/write/append limits, bad flags and
  cleanup; `proc.rs` covers the process table, pid allocation, slot reuse and
  address-space cleanup; `syscall.rs` covers syscall numbers, error codes,
  per-process memory region pointer checks and path validation. Shell parser
  tests cover `put`, `ps`, `kill` and `run` arguments.
- The headless QEMU tests add a user-program session (`-nic none`, fresh data
  disk, programs attached via fw_cfg): upload and run `hello`; `args` with
  arguments; `cat` and `wc` reading a file through syscalls; `spin` in the
  background while the shell still answers; two background `spin` programs at
  once with different pids seen in `ps`; `kill` of both; `badptr` and `divzero`
  killed alone with the shell still working; a bad ELF rejected with a clear
  message; heap and frame counts returning to baseline after all programs exit;
  and the raw data disk left unchanged because no `sync` ran. A GUI Terminal
  session loads and runs a user program inside the desktop Terminal and saves
  the screenshot `build/desktop12.png`.
- Results are in the README milestone 12 verification section.

## Security notes and what is unverified

- **No external audit or fuzzing.** The ELF loader, process handling, handle
  table, syscalls and user library are Aegis's own code and have not been
  audited or reviewed by a security expert. The loader validation is tested
  with fixed host cases and synthetic files, not with a fuzzer or a broad
  corpus of real-world ELFs.
- **No ASLR or PIE.** Programs are loaded at a fixed base (`0x40000000`), the
  stack top is fixed and the kernel uses a deterministic layout. ELF files
  must be type `ET_EXEC` with page-aligned `PT_LOAD` segments that do not
  overlap and fit within 64 KiB (the AegisFS file limit) and 4 MiB of mapped
  pages. Position-independent executables, dynamic linking, shared objects,
  interpreters (`PT_INTERP`), relocations, TLS and symlinks are not supported.
  Section headers are ignored.
- **User programs have full user privileges.** There are no user IDs, file
  permissions, groups or per-process capability limits. Any user program can
  open, read, overwrite or create any file in the in-memory AegisFS that the
  kernel filesystem allows, and can call `yield`, `ticks` and the other
  syscalls. There is no sandbox beyond ring 3, the per-process page tables and
  the syscall checks.
- **Kernel mappings are shared supervisor-only** in every user page table, but
  the kernel's own pages are still writable and executable (no kernel text
  write protection or NX for kernel data/heap yet). The no-execute protection
  for user data pages depends on the CPU supporting NX and on `EFER.NXE` being
  enabled at boot; on a CPU without NX the page-table bit would be reserved, so
  QEMU with a normal x86_64 CPU is assumed. Only QEMU TCG was tested.
- **Lifecycle is minimal.** There is no `fork`, `exec` from a running process,
  `waitpid`, exit-status query syscall, signals, job control, `sleep`, blocking
  `read`, `brk`/`mmap`, copy-on-write, demand paging or swap. `kill` only
  targets user programs and is issued from the shell (single CPU); a process
  that calls `exit` or faults is reaped when the shell next cleans up finished
  tasks. There is no core dump. Background programs share the console and
  serial output with the shell, so their output can interleave with commands.
- **Faults and bad syscalls.** Invalid memory access and CPU exceptions in
  ring 3 kill only that program with exit code 139. A bad syscall number
  returns `-1` and a bad pointer passed to a syscall returns `-2`; these are
  errors, not kills. There is no timeout for a program that spins in ring 3;
  the scheduler still preempts it and the shell can `kill` it.
- **Handle table and writes.** Handles are capped at 8 per process and files
  at 64 KiB. Writes go to the in-memory AegisFS immediately and are only
  persisted by `sync`. A program killed after a file write keeps the in-memory
  change (there is no transaction or rollback). The handle table is dropped on
  exit/kill/reap; buffers are not explicitly zeroised.
- **Upload hook.** The fw_cfg program upload is a QEMU test and development
  convenience like the passphrase hook; in a real machine fw_cfg is absent, so
  `put` falls back to hex input from the shell. `put` does not validate the
  file as an ELF until `run`; a bad file is stored as bytes and rejected at
  load. The hex fallback is slow for large files and is only meant for small
  programs.
- **Limits of the test environment.** Only QEMU TCG on one host, BIOS and UEFI
  boot to the shell, and fixed host tests were run. Real hardware, KVM,
  multiple CPUs, heavy program loads, many concurrent processes (the cap is 5),
  malicious ELF files beyond the fixed cases, huge arguments, and long-running
  background programs were not stress-tested.
