# Aegis Round 2: Memory Management and Tasks

This document describes milestone 2 of Aegis OS, version **0.2 "Second Light"**.
Milestone 1 was version 0.1 "First Light". Round 2 keeps every milestone 1
feature and adds own page tables, a reusable kernel heap and preemptive kernel
tasks.

The licence is still MIT with `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## What changed

- **Own virtual memory.** The kernel builds its own page tables from physical
  frames, maps everything it needs, and switches CR3 to its own PML4. A
  controlled guard-page probe proves that an unmapped page faults into the
  kernel's page-fault handler with a readable message and can resume.
- **Kernel heap.** An 8 MiB virtual heap is backed by real frames. A free-list
  allocator with splitting, coalescing and alignment support backs Rust `alloc`
  types: `Vec`, `String` and `Box`. Freeing memory makes it reusable.
- **Tasks and scheduler.** Three kernel tasks run with their own stacks:
  `shell`, `ticker` and `counter`. The 100 Hz timer interrupt preempts them and
  a round-robin scheduler switches their saved kernel contexts.
- **New shell commands.** `heap`, `vmm` and `tasks` join the existing commands.
- **New boot lines.** The boot screen and serial log report the page tables,
  guard-page test, kernel heap and scheduler.
- **New tests.** Host unit tests cover the heap allocator. A host integration
  test uses `Vec`, `String` and `Box` through a global allocator backed by the
  heap. The headless QEMU test checks the heap, the recovered guard-page fault
  and that both built-in tasks ran and were switched.

## Virtual memory

The new code is in `kernel/src/vmm.rs`. The bootloader still loads the kernel
and provides the initial page tables, the framebuffer, the memory map and a
mapping of physical memory. Aegis no longer keeps using the bootloader's page
tables.

At boot, `vmm::init` does this:

1. Reads the current CR3 and the bootloader's physical memory mapping offset.
2. Allocates a fresh 4 KiB frame for a new PML4 and clears it.
3. Maps the kernel image at the bootloader's kernel virtual base with 4 KiB
   pages. This covers code, read-only data, data and BSS, including the new
   static task stacks and heap metadata.
4. Maps the bootloader-provided kernel stack with 4 KiB pages. Each page is
   translated through the old page tables first.
5. Maps the boot information page so the kernel can finish using it safely.
6. Maps the framebuffer at its bootloader virtual address with write-through
   and no-cache flags.
7. Maps all physical RAM at the bootloader's physical memory offset, using
   2 MiB pages over a 4 GiB window. The frame allocator, page-table builder and
   heap all use this mapping to reach physical frames.
8. Writes the new PML4 physical address to CR3.
9. Checks that the guard page is not mapped.

Low and null addresses are not mapped. The dedicated guard page is at
`0x0000_6000_0000_0000`. The heap region is at `0x0000_7000_0000_0000`.

### Guard-page test

`vmm::self_test` disables interrupts, arms a small probe state, and calls a
tiny assembly function that reads one 64-bit word from the guard page. The read
causes a page fault. The page-fault handler:

- reads CR2 and the saved instruction pointer;
- checks that the fault address is the guard page, the fault came from the
  probe, and the page was not present;
- prints a readable line to serial:

  ```text
  PAGE FAULT (recovered): guard page 0x600000000000 is not mapped; read at 0x... Resuming.
  ```

- changes the saved instruction pointer to the end of the probe and returns.

The probe function then returns normally. The `vmm` command reports the test as
passed. Any other page fault prints the faulting address, instruction pointer
and error code, then halts the kernel. This is a controlled test path, not a
general recovery system.

## Kernel heap

The allocator is in `kernel/src/heap.rs`. It is pure Rust and can be tested on
the host. The kernel wrapper is in `kernel/src/kheap.rs`.

The heap is one contiguous 8 MiB virtual region at
`0x0000_7000_0000_0000`. At boot, `kheap::init` allocates 2048 frames from the
frame allocator, maps them with 4 KiB pages, and initializes the allocator over
the region. It then installs the `#[global_allocator]`.

Each block has a 48-byte header with:

- total block size;
- a free flag;
- physical previous and next block pointers;
- free-list previous and next pointers.

Allocation uses first fit. If a free block is large enough, it is split when
the remainder can hold a valid block. Freeing a block marks it free and merges
it with free physical neighbours. Alignments up to 16 bytes are served
directly. Larger alignments use an over-allocated block and store a
back-pointer just before the returned pointer.

The heap self-test creates a `Vec<u64>`, a `String` and a `Box<u64>`, checks
their contents, drops them, and checks that used bytes return to the value
before the test. The boot log and the `heap` command both run this self-test.

## Tasks and scheduler

The task code is in `kernel/src/tasks.rs`.

There are three tasks:

| Id | Name | Stack | Job |
| --- | --- | --- | --- |
| 0 | `shell` | bootloader kernel stack | Runs the interactive shell. |
| 1 | `ticker` | own 32 KiB static stack | Watches the PIT tick and counts beats. |
| 2 | `counter` | own 32 KiB static stack | Increments a counter in a loop. |

Each task has a saved kernel context: callee-saved registers and a stack
pointer. A new task's stack is prepared so the context switch returns into a
small trampoline. The trampoline reads the current task and calls its entry
function.

The PIT fires at 100 Hz. On each timer interrupt the handler increments the
tick counter, sends EOI, and calls the scheduler. The scheduler saves the
current task's context with a small assembly routine, picks the next ready task
in round-robin order, and loads the next task's context. Because the switch
happens inside the timer interrupt, each task keeps its own interrupt frame on
its own stack. The shell stays responsive because it gets a time slice on every
round.

The built-in tasks are quiet. They do not print, so they do not disturb the
shell or the serial test. Their progress is visible in the `tasks` command.

## New commands and expected output

Addresses and counts depend on the boot and on timing. The text below shows the
shape of the output.

### `heap`

```text
Kernel heap:
  Region: 0x700000000000 - 0x700000800000 (8192 KiB, 2048 mapped pages)
  Used: 0 bytes, free: 8388608 bytes, total: 8388608 bytes
  Allocations: 0, frees: 0, free blocks: 1
Heap self-test: passed (Vec, String and Box allocated, checked and freed)
```

The used and free numbers are taken before the self-test runs. The self-test
allocates and frees its own values, so the heap returns to the same used byte
count afterwards.

### `vmm`

```text
Virtual memory:
  Page tables: own PML4 at physical 0x...
  CR3: 0x...
  Kernel image: 0x... - 0x... (4 KiB pages)
  Kernel stack: 0x... - 0x... (4 KiB pages)
  Framebuffer: 0x... - 0x... (4 KiB pages, write-through, no-cache)
  Physical memory map: 0x... - 0x... (4 GiB window, 2 MiB pages)
  Heap region: 0x700000000000 - 0x700000800000 (8 MiB, 4 KiB pages)
  Guard page: 0x600000000000 (not mapped)
  Mapped pages: ... x 4 KiB, ... x 2 MiB
Guard page test: passed (read from unmapped 0x600000000000 faulted and was recovered)
```

During this command, the page-fault handler also prints the
`PAGE FAULT (recovered): ...` line to serial. That line is expected.

### `tasks`

```text
Scheduler: round-robin, preemptive at 100 Hz
Tasks:
  id  name      state     runs  switches  ticks  stack
  0   shell     running   ...   ...       ...    boot stack
  1   ticker    ready     ...   ...       ...    0x... (32 KiB)
  2   counter   ready     ...   ...       ...    0x... (32 KiB)
Context switches: ...
ticker: beats=..., last tick=...
counter: value=...
```

`runs` is the number of times a task was dispatched. `switches` is the number
of times it was switched out. `ticks` is the number of timer ticks observed
while it was the current task. The `ticker` and `counter` rows should show
non-zero runs and switches after the system has been up for a moment.

### Existing commands

`help`, `clear`, `about`, `mem`, `memtest`, `ticks`, `privacy`, `echo` and
`version` still work. `help` now also lists `heap`, `vmm` and `tasks`. `mem`
still shows the bootloader memory map, frame allocator statistics and the frame
self-test. `version` now reports the own page tables, heap and scheduler.

## Boot log additions

The serial boot log now includes these lines before `Aegis shell ready.`:

```text
[ OK ] Page tables: own PML4 active (kernel, framebuffer, physical map)
[ OK ] Guard page test: unmapped page fault caught and recovered
[ OK ] Kernel heap ready: 8 MiB mapped; Vec/String/Box self-test passed
[ OK ] Scheduler ready: 3 tasks (shell, ticker, counter), round-robin 100 Hz
```

The boot screen has room for 13 status lines. The version line is now
`Aegis 0.2 - Second Light`.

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
  existing frame allocator, shell and keyboard tests plus the new heap
  allocator tests. Cargo prints the exact total.
- `cargo test -p aegis --test heap_alloc` runs the host integration test. It
  installs a global allocator backed by the Aegis heap over a static host arena
  and uses real `Vec`, `String` and `Box` values. It checks that dropping them
  makes the memory reusable.
- `./scripts/qemu_test.sh` boots the BIOS image headless, types through the
  QEMU monitor, and checks the serial log. The test now covers the new boot
  lines, `help` entries, `heap`, `vmm` (including the recovered guard-page
  fault), `tasks` (both built-in tasks ran and were switched), and all the old
  checks. It prints `PASS: ...` and exits 0 on success.
- `make test` runs the host tests and the QEMU test.

## What was checked

On Ubuntu 24.04 with rustc 1.102.0-nightly, QEMU 11.0.0, TCG acceleration and
2 vCPUs:

- `cargo build --release` succeeded with no warnings.
- `cargo test -p kernel --lib` passed 27 tests, 0 failed.
- `cargo test -p aegis --test heap_alloc` passed. `Vec`, `String` and `Box`
  used the Aegis heap, peak use was 18368 bytes, and freed memory returned to
  the baseline.
- `./scripts/qemu_test.sh --keep-serial build/serial.log` printed `PASS` and
  exited 0. All 12 checks passed, including the recovered guard-page fault and
  the ticker/counter run and switch counts.
- `make test` exited 0.
- `./run.sh uefi -display none` reached `Aegis shell ready.` with all 13
  `[ OK ]` boot lines.
- A 1280x720 framebuffer screenshot showed all 13 boot lines fit on the boot
  screen.

## What is unverified

These items are not covered by the checks above:

- Real hardware. All checks use QEMU.
- A physical USB or laptop keyboard. QEMU sends emulated PS/2 key events.
- A visible QEMU window on a desktop. The checks use `-display none`.
- KVM acceleration. The checks use QEMU's software emulation.
- UEFI keyboard input. The automated keyboard test uses the BIOS image; the
  UEFI probe only reached the shell prompt.
- The install commands for Fedora, Arch Linux and macOS.
- Long-running scheduler stress. The test checks that both built-in tasks ran
  and switched, not that the scheduler stays correct for hours under load.
- Symmetric multiprocessing (SMP). Aegis still runs on one CPU.
- User-mode isolation. All tasks run in ring 0 and share one address space.
- General page-fault recovery. Only the controlled guard-page probe resumes.
  Other page faults halt the kernel.
- Heap fragmentation under long or adversarial workloads. The host tests cover
  splitting, coalescing, reuse and exhaustion on small arenas, not hours of
  mixed-size allocation.
- Security of the kernel mappings. Kernel pages are currently writable and
  executable. There are no read-only text mappings, no no-execute heap, and no
  per-task stack guard pages yet.
- Framebuffer appearance at resolutions other than 1280x720.

## Files changed or added in round 2

New files:

- `kernel/src/heap.rs`
- `kernel/src/kheap.rs`
- `kernel/src/vmm.rs`
- `kernel/src/tasks.rs`
- `kernel/tests/heap_alloc.rs`
- `docs/ROUND2.md`

Changed files:

- `kernel/src/main.rs`
- `kernel/src/memory.rs`
- `kernel/src/interrupts.rs`
- `kernel/src/console.rs`
- `kernel/src/shell.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.toml` / `Cargo.lock`
- `Makefile`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

## Next steps

The next milestone is described in `docs/ROADMAP.md` as M3: scheduling upgrades
and process objects. It builds on the existing kernel tasks with blocking,
sleeping, wait queues, task exit and reaping, better accounting, and stress
tests. After that come the filesystem, user space and system calls, drivers,
networking with privacy defaults, the graphical desktop, the code editor and
terminal, and the privacy tools.
