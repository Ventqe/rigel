# Aegis Round 4: User Space and System Calls

This document describes milestone 4 of Aegis OS, version **0.4 "Fourth Light"**.
It builds on milestone 3 "Third Light" (Aegis 0.3). Milestone 4 lets normal
programs run in ring 3, separate from the kernel, and talk to the kernel
through a small system call table.

## What changed

- Added ring 3 user mode with user code and data selectors, a TSS privilege
  stack (RSP0) and an `iretq` path into user mode.
- Added user page tables for each program. A user PML4 shares kernel mappings
  supervisor-only and adds only the program's code page and user stack page
  with user-accessible flags.
- Added an `int 0x80` system call entry path with a small stable syscall table
  and negative error codes.
- Added user-pointer validation for every syscall argument that points to user
  memory. Bad syscall numbers and bad pointers return errors; they do not crash
  the kernel.
- Added three embedded user programs: `hello`, `badptr` and `badcall`.
- Added the shell command `run <name>` to start a user program, wait for it to
  finish and show its exit code.
- User programs run as normal tasks in the existing round-robin scheduler.
  The scheduler switches CR3 when needed, so `ticker` and `counter` keep
  running while a user program runs.
- A user page fault or other user exception prints a readable `USER FAULT: ...`
  message and kills only the user task. The shell keeps working.
- Added a user-mode boot self-test. It starts `hello` in ring 3, checks the
  captured message and exit code 0, and adds the boot line:
  `[ OK ] User mode ready: ring 3 hello ran, wrote its message and exited 0`.
- The boot screen now has 15 status lines with 20 px spacing, so all 15 fit at
  1280x720 and smaller screens.
- Updated the version to `Aegis 0.4 - Fourth Light`.
- Extended the host unit tests and the headless QEMU serial test.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All milestone 1, 2 and 3 commands still work: `help`, `clear`, `about`, `mem`,
`memtest`, `heap`, `vmm`, `tasks`, `ls`, `cat`, `write`, `echo ... >> ...`,
`mkdir`, `rmdir`, `rm`, `tree`, `df`, `ticks`, `privacy`, `echo` and `version`.

## Why `int 0x80` instead of `syscall`/`sysret`

Aegis uses a software interrupt gate at vector `0x80` with DPL 3. The user
program puts the syscall number in RAX and arguments in RDI, RSI and RDX, then
runs `int 0x80`. The CPU switches to the TSS RSP0 kernel stack and enters the
kernel through the IDT.

This was chosen for four reasons:

1. The kernel already has an IDT, interrupt gates and TSS stack switching for
   timer and keyboard interrupts. `int 0x80` reuses that design.
2. It needs no model-specific register setup for `syscall`/`sysret`, no
   `swapgs`, and no separate `syscall` stack dance. There are fewer moving
   parts to get wrong in a small learning kernel.
3. The assembler entry stub can save all general registers, call the Rust
   dispatcher and return with `iretq`. That is easy to read and audit.
4. It is easy to test from the headless QEMU serial test.

A future milestone can add `syscall`/`sysret` for speed after per-task kernel
stacks and a careful audit. The syscall numbers and return values are designed
to stay the same if the entry instruction changes later.

## How ring 3 entry works

### GDT selectors

`kernel/src/gdt.rs` builds the GDT with these selectors:

| Selector | Entry |
| --- | --- |
| `0x08` | Kernel code (ring 0) |
| `0x10` | Kernel data (ring 0) |
| `0x18` | User code (ring 3) |
| `0x20` | User data (ring 3) |
| `0x28` | TSS descriptor |

The TSS has two stacks:

- IST entry 0 points to a dedicated 20 KiB double-fault stack.
- Privilege stack 0 (RSP0) points to the top of a 32 KiB static kernel stack.
  The CPU uses this stack when a ring 3 program takes an interrupt or runs
  `int 0x80`.

### User page tables

`kernel/src/vmm.rs` builds a fresh PML4 for each user program. It copies the
kernel PML4 entries into the user PML4, but those mappings do not have the
user-accessible bit. The kernel is mapped, but ring 3 code cannot read or write
it.

The user part is only two pages:

| Virtual address | Contents | Flags |
| --- | --- | --- |
| `0x0000_0000_4000_0000` | User code page | present, user, read/execute |
| `0x0000_0000_4000_1000` | User stack page | present, user, read/write |
| `0x0000_0000_4000_2000` | User stack top (not a page) | - |

The program is a flat machine-code blob embedded in the kernel image. The
kernel copies the bytes into a fresh code page. The stack page is fresh and
zeroed. The user stack pointer starts at `0x4000_1ff8` (top minus 8) so it is
inside the stack page and has the usual x86_64 entry alignment.

After the user task finishes, the shell reaps it and frees the user page tables
and user pages back to the frame allocator.

### Starting the user task

The user task is a normal entry in the scheduler task table. Its saved kernel
stack is prepared on the TSS RSP0 kernel stack with:

- six zeroed callee-saved register slots;
- a return address to the shared `iretq` trampoline;
- an interrupt frame with RIP at the user code base, CS = user code selector
  with ring 3 (`0x1b`), RFLAGS with interrupts enabled, RSP at the user stack
  pointer, and SS = user data selector with ring 3 (`0x23`).

The scheduler switches to the user PML4 and then performs the context switch.
The trampoline runs `iretq`, which enters ring 3. The first timer interrupt
after that uses TSS RSP0 and lands on the same static kernel stack.

### Returning to the kernel

`int 0x80` uses the IDT gate at vector `0x80`. The gate has DPL 3, so ring 3
may call it. The CPU switches to TSS RSP0 and pushes the user frame. The
assembler entry stub saves the general registers, passes a pointer to the saved
register frame to the Rust dispatcher, and restores them after the dispatcher
returns. The return value is in RAX. The stub then runs `iretq` back to ring 3.

`exit` and user faults do not return to ring 3. They mark the user task
finished and switch to the next task, so the user task never runs again.

## Syscall table

Calling convention: RAX = syscall number, RDI = first argument, RSI = second
argument, RDX = third argument. The return value is in RAX. Negative return
values are errors.

| Number | Name | Arguments | Returns |
| --- | --- | --- | --- |
| 1 | `write` | `fd`, `ptr`, `len` | Bytes written, or a negative error. `fd` 1 is the console/serial; `fd` 2 is stderr (same console/serial). |
| 2 | `exit` | `code` | Does not return. Ends the user task with exit code `code`. |
| 3 | `yield` | none | 0. Yields the CPU to the next runnable task. |
| 4 | `getpid` | none | The user task id. |
| 5 | `ticks` | none | The 100 Hz timer tick count. |
| 6 | `read` | `fd`, `ptr`, `len` | Bytes read, or a negative error. `fd` 0 is the keyboard. Non-blocking: returns 0 when no key is waiting. |

Error codes:

| Value | Meaning |
| --- | --- |
| `-1` | Bad syscall number |
| `-2` | Bad pointer |
| `-3` | Bad file descriptor |
| `-4` | Request too large |
| `-5` | Bad argument |

The table is defined in `kernel/src/syscall.rs` together with the error
constants and pointer checks. `write` and `read` accept at most 4096 bytes per
call.

### Pointer validation

The kernel never trusts a user pointer. Before touching user memory, it checks
the pointer and length:

- The range must lie inside the user code page and user stack page:
  from `0x4000_0000` up to `0x4000_2000`.
- The addition `ptr + len` must not wrap around.
- `len` must not be larger than 4096 bytes.
- A writable buffer for `read` must lie inside the user stack page
  (`0x4000_1000` to `0x4000_2000`), because the code page is read/execute only.
- A zero-length request returns 0 or the length without dereferencing the
  pointer.

If a check fails, the syscall returns `-2` (bad pointer) or `-4` (request too
large) and never touches the pointer. A bad syscall number returns `-1`. A bad
file descriptor returns `-3`. These paths do not crash the kernel.

`read` pops bytes that are already waiting in the keyboard queue. It does not
sleep or wait for a key. If the queue is empty, it returns 0. This keeps the
syscall handler short and avoids blocking the scheduler.

## User programs

The programs are small flat machine-code blobs in `kernel/src/user.rs`, built
with `global_asm!` and embedded in the kernel image. The kernel copies them
into the user code page before running them.

- `hello` calls `write(1, message, length)` to print
  `Hello from Aegis user mode!` and then calls `exit(0)`.
- `badptr` reads address `0x0`. That address is not mapped in the user page
  tables, so it takes a page fault. The kernel prints a readable
  `USER FAULT: ...` line and kills the task with exit code 139.
- `badcall` calls syscall number 999 and then `write(1, 0xdeadbeef, 4)`. It
  checks that both calls return negative values. If both are errors, it prints
  `Bad syscall and bad pointer returned errors` and exits 0. If either call
  returns a non-negative value, it exits 3.

## Shell command: `run`

| Command | What it does |
| --- | --- |
| `run hello` | Runs `hello`, prints its message and shows exit code 0. |
| `run badptr` | Runs `badptr`; it is killed by a page fault and the shell shows exit code 139. |
| `run badcall` | Runs `badcall`, prints the syscall error check message and shows exit code 0. |
| `run missing` | Prints `run: unknown program`. |
| `run` | Prints `Usage: run <hello|badptr|badcall>`. |

The shell starts one user task, then waits in a short `hlt` loop until the task
is finished. During that wait the timer keeps scheduling `ticker`, `counter`
and the user task in round-robin order. When the user task exits or is killed,
the shell resumes, reaps the task slot, frees the user page-table frames, and
prints the result.

## Fault handling

`kernel/src/interrupts.rs` checks the code segment of each CPU exception. If
the exception came from ring 3 (`CS` low bits = 3), the kernel treats it as a
user fault:

- It prints a readable line such as
  `USER FAULT: user program 'badptr' killed: page fault at 0x..., accessed 0x0, error ...`.
- It prints the line to the console if the console lock is free, and always to
  serial.
- It calls the user-task kill path with exit code 139. This marks the user task
  finished, switches CR3 back to the kernel PML4, and switches to the next
  task.

The user task's saved kernel stack is never resumed. The shell task resumes
from its wait loop, prints `User program 'badptr' killed (exit code 139)`, and
shows a new prompt. The kernel and the other tasks keep running.

The controlled guard-page probe from milestone 2 is still checked first for
kernel faults. A user fault never matches the guard-page recovery path. Kernel
faults that are not the guard probe print details and halt as before.

## Scheduler integration

The scheduler in `kernel/src/tasks.rs` uses a fixed task table with:

- task 0: `shell` (boot stack);
- task 1: `ticker` (32 KiB stack);
- task 2: `counter` (32 KiB stack);
- task 3: one user task slot, created by `run` or the boot self-test and
  removed when reaped.

Each task stores a CR3 value. Kernel tasks use the kernel PML4. A user task uses
its own user PML4. When the timer switches between a kernel task and a user
task, the scheduler writes the new CR3 before loading the new context. This is
safe because the kernel image, stack, heap and IDT mappings are shared in both
page tables. (The user mappings are added on top; kernel mappings stay
supervisor-only.)

The user task is picked in the same round-robin order as the other tasks. The
built-in `ticker` and `counter` tasks keep running while the user program runs.
`yield` from a user program calls the scheduler switch path and returns to the
user program when it is scheduled again.

## Boot self-test

After the scheduler starts and before the shell begins, `kernel/src/main.rs`
calls the user-mode self-test:

1. It starts `hello` in ring 3 with output capture enabled.
2. It waits for the user task to finish.
3. It checks that the captured output contains
   `Hello from Aegis user mode!` and that the exit code is 0.
4. It reaps the task and frees the user page tables.
5. It adds the boot line
   `[ OK ] User mode ready: ring 3 hello ran, wrote its message and exited 0`.

The captured output is not printed during boot, so the boot log stays tidy.
The boot screen shows the user-mode line after the scheduler line.

## Expected output

Addresses and numbers in examples are examples.

```text
aegis> run hello
Hello from Aegis user mode!
User program 'hello' exited with code 0

aegis> run badptr
USER FAULT: user program 'badptr' killed: page fault at 0x..., accessed 0x0, error ...
User program 'badptr' killed (exit code 139)

aegis> echo shell alive
shell alive

aegis> run badcall
Bad syscall and bad pointer returned errors
User program 'badcall' exited with code 0

aegis> run missing
run: unknown program

aegis> run
Usage: run <hello|badptr|badcall>
```

The exact address and error text in the `USER FAULT` line depend on the fault.
The important parts are `USER FAULT`, the program name, `page fault`, the
accessed address, and the shell's `killed (exit code 139)` line.

## How to test

From the repository root:

```sh
cargo build --release
cargo test -p kernel --lib
cargo test -p aegis --test heap_alloc
./scripts/qemu_test.sh --keep-serial build/serial.log
make test
```

- `cargo test -p kernel --lib` runs the host unit tests. These include the
  existing frame allocator, heap, filesystem, shell and keyboard tests plus the
  new syscall tests (numbers, error codes and user-pointer validation). Cargo
  prints the exact total.
- `cargo test -p aegis --test heap_alloc` runs the host integration test for
  `Vec`, `String` and `Box` through the Aegis heap. It should still pass.
- `./scripts/qemu_test.sh` boots the BIOS image headless, types through the
  QEMU monitor, and checks the serial log. It checks the user-mode boot line,
  the `run` help entry, `run hello`, `run badptr` (killed, shell still answers
  `echo shell alive`), `run badcall`, `run missing` and `run` with no
  argument, plus all earlier checks. It prints `PASS: ...` and exits 0 on
  success.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.

Milestone 4 was checked on Ubuntu 24.04 with rustc 1.102.0-nightly, QEMU 11.0.0,
TCG acceleration and 2 vCPUs:

- `cargo build --release` succeeded with no warnings.
- `cargo test -p kernel --lib` passed 44 tests, 0 failed. This includes 6 new
  syscall validation tests.
- `cargo test -p aegis --test heap_alloc` passed; peak heap use was 18368 bytes
  and freed memory returned to the baseline.
- `make test` exited 0. The headless QEMU test printed
  `PASS: Aegis booted in headless QEMU and passed all serial shell checks` and
  all 36 checks passed, including the user-mode boot line, `run hello`,
  `run badptr`, `run badcall`, `run missing`, `run` with no argument, and
  `echo shell alive` after the user fault.
- `./run.sh uefi -display none` reached `Aegis shell ready.` with all 15
  `[ OK ]` boot lines, including the user-mode line.
- A 1280x720 framebuffer screenshot showed all 15 boot lines fit on the boot
  screen. The screenshot is a local build artifact, not committed.

## What is unverified

The automated checks do not cover these items:

- Real hardware. All checks use QEMU.
- A physical USB or laptop keyboard. QEMU sends emulated PS/2 key events.
- A visible QEMU window on a desktop. The automated checks use `-display none`.
- KVM acceleration. The checks use QEMU's software emulation.
- UEFI keyboard input. The automated keyboard test uses the BIOS image.
- Framebuffer appearance at resolutions other than 1280x720.
- Persistence across reboots, real disk storage and the disk stage of the
  filesystem. There is no disk driver or disk format yet.
- Long-running user program stress. The tests use three small programs.
- Multiple user programs running at once, concurrent user tasks, and per-user
  kernel stacks. Milestone 4 runs one user program at a time, and the shell
  waits for it.
- ELF loading, a user program toolchain, and loading programs from the
  filesystem. Programs are flat blobs embedded in the kernel image.
- File syscalls (`open`, `close`, file `read`/`write`), permissions, user IDs
  and access checks.
- `fork`, `exec`, `waitpid`, job control and signals.
- Blocking `read`, `sleep`, `brk`/`mmap`, copy-on-write, demand paging and swap.
- User pointer edge cases beyond the tested ranges. The host tests cover the
  range checks, but the QEMU test only uses a few bad pointers.
- The `yield`, `getpid`, `ticks` and non-blocking keyboard `read` syscalls are
  implemented and their numbers and pointer checks are host-tested, but no
  QEMU user program calls them yet.
- Permissions and security. User programs run in ring 3 with user page tables,
  but there are no user IDs or file permissions, and kernel mappings are still
  writable and executable.
- Symmetric multiprocessing (SMP). Aegis still runs on one CPU.
- General page-fault recovery for kernel faults. Only the controlled guard-page
  probe resumes; user faults kill only the user task.
- Kernel mapping hardening: read-only text, no-execute data and heap, and
  per-task stack guard pages.

## Files changed or added in round 4

New files:

- `kernel/src/syscall.rs`
- `kernel/src/user.rs`
- `docs/ROUND4.md`

Changed files:

- `kernel/src/gdt.rs`
- `kernel/src/interrupts.rs`
- `kernel/src/tasks.rs`
- `kernel/src/vmm.rs`
- `kernel/src/main.rs`
- `kernel/src/shell.rs`
- `kernel/src/console.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next roadmap item is M3: scheduling upgrades and process objects. After
that come the drivers layer, the disk and persistence stage of the filesystem
(after the block-device driver), networking with privacy defaults, the
graphical desktop, the code editor and terminal, and the privacy tools. User
space can grow with an ELF loader, file syscalls, process lifecycle calls and
more user programs.
