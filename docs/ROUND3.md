# Aegis Round 3: In-Memory Filesystem

This document describes milestone 3 of Aegis OS, version **0.3 "Third Light"**.
It builds on milestone 2 "Second Light" (Aegis 0.2). Milestone 3 adds a simple
in-memory filesystem so Aegis can keep files and folders while it runs.

## What changed

- Added an in-memory filesystem with folders and files.
- Added shell commands: `ls`, `cat`, `write`, `echo ... >> ...`, `mkdir`,
  `rmdir`, `rm`, `tree` and `df`.
- Added a filesystem boot self-test. It creates a folder, writes a file, reads
  it back, removes both, and checks that kernel heap use returns to baseline.
- Added the boot line:
  `[ OK ] Filesystem ready: in-memory tree, self-test passed (heap back to baseline)`.
- The boot screen now has 14 status lines. The line spacing is 20 px so all 14
  lines fit at 1280x720 and smaller screens.
- Updated the version to `Aegis 0.3 - Third Light`.
- Extended the host unit tests and the headless QEMU serial test.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All milestone 1 and milestone 2 commands still work: `help`, `clear`, `about`,
`mem`, `memtest`, `heap`, `vmm`, `tasks`, `ticks`, `privacy`, `echo` and
`version`.

## How the filesystem works

`kernel/src/fs.rs` is a pure, host-testable in-memory filesystem. It is a tree
of nodes. Each node has a name and either a list of children (a folder) or a
byte buffer (a file). The tree uses Rust `Vec` and `String`, so folder entries
and file data come from the kernel heap.

`kernel/src/kfs.rs` owns the live filesystem behind a spin lock. It provides
the boot self-test and the helpers that the shell commands call. The helpers
copy results out before the lock is released, so printing to the console does
not hold the filesystem lock.

### Paths and names

- Paths must be absolute and start with `/`, for example `/docs/notes.txt`.
- `/` is the root folder.
- Components are split on `/`. Empty components are ignored, so `/docs/` and
  `/docs//notes.txt` work.
- Names may contain ASCII letters, digits, `.`, `_` and `-`.
- `.` and `..` are rejected as names.
- Names are limited to 64 bytes.
- Paths are limited to 256 bytes.
- The tree is limited to 16 levels deep.

### Limits

- Maximum 256 nodes (folders and files together, including the root).
- Maximum 64 KiB per file.
- Maximum 256 bytes per path.
- Maximum 64 bytes per name.
- Maximum depth 16.

### Operations and errors

- `mkdir` creates a folder. The parent must exist and be a folder. The target
  must not already exist.
- `rmdir` removes an empty folder. The root cannot be removed. A non-empty
  folder returns an error.
- `rm` removes a file. It does not remove folders.
- `write` creates a file or overwrites an existing file. The parent must exist
  and be a folder. Writing to a folder returns an error.
- Append adds bytes to an existing file. The file must exist. The result must
  fit within the 64 KiB file limit.
- `read` returns the file bytes. Reading a folder returns an error.
- `list` returns the entries in a folder, sorted by name. Listing a file
  returns an error.
- `tree` returns the whole tree with depth, name, type and file size.
- `stats` returns file count, folder count, bytes used and node count.

Errors are clear and specific: invalid path, invalid name, path too long, path
too deep, not found, not a file, not a folder, already exists, folder is not
empty, cannot remove root, file is too large, and filesystem is full.

The filesystem is in memory only. It clears on reset. There is no disk driver
and no persistence in this milestone.

### Boot self-test

At boot, `kfs.rs` creates the live filesystem for the shell, records the
kernel heap used bytes, creates a temporary filesystem, makes a folder, writes
a file, reads it back, removes the file and the folder, drops the temporary
filesystem, and checks that heap used bytes return to the baseline. The boot
screen shows the filesystem line after the kernel heap line.

## Shell commands

| Command | What it does |
| --- | --- |
| `ls [path]` | Lists a folder. The default path is `/`. |
| `cat <path>` | Prints a file. |
| `write <path> <text>` | Creates a file or overwrites it with the text. |
| `echo <text> >> <path>` | Appends the text to an existing file. |
| `mkdir <path>` | Creates a folder. |
| `rmdir <path>` | Removes an empty folder. |
| `rm <path>` | Removes a file. |
| `tree` | Shows the folder tree. |
| `df` | Shows file count, folder count and bytes used. |

`echo <text>` without `>>` still prints the text, as before.

### Expected output

Addresses and numbers in examples are examples.

```text
aegis> mkdir /docs
Created folder /docs

aegis> mkdir /docs
fs: Already exists

aegis> write /docs/notes.txt hello
Wrote 5 bytes to /docs/notes.txt

aegis> write /docs/notes.txt world
Wrote 5 bytes to /docs/notes.txt

aegis> cat /docs/notes.txt
world

aegis> echo  again >> /docs/notes.txt
Appended 5 bytes to /docs/notes.txt

aegis> cat /docs/notes.txt
worldagain

aegis> ls /docs
Directory: /docs
  notes.txt  10 bytes

aegis> tree
Filesystem tree:
/
  docs/
    notes.txt (10 bytes)

aegis> df
Filesystem usage:
  Files: 1
  Folders: 2
  Bytes used: 10
  Nodes: 3 / 256

aegis> rm /docs
fs: Not a file

aegis> rmdir /docs
fs: Folder is not empty

aegis> rm /docs/notes.txt
Removed file /docs/notes.txt

aegis> cat /docs/notes.txt
fs: Not found

aegis> rmdir /docs
Removed folder /docs

aegis> ls /docs
fs: Not found

aegis> mkdir /bad!name
fs: Invalid name
```

Error lines are printed in the error color. The exact wording of errors is
defined by `FsError` in `kernel/src/fs.rs`.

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
  existing frame allocator, heap, shell and keyboard tests plus the new
  filesystem tests. The filesystem tests cover paths, nested folders, overwrite,
  append, remove, errors and limits. Cargo prints the exact total.
- `cargo test -p aegis --test heap_alloc` runs the host integration test for
  `Vec`, `String` and `Box` through the Aegis heap. It should still pass.
- `./scripts/qemu_test.sh` boots the BIOS image headless, types through the
  QEMU monitor, and checks the serial log. The test checks the filesystem boot
  line, the new `help` entries, and the shell commands: `mkdir`, a name clash,
  `write` overwrite, `cat`, `echo ... >> ...` append, `ls`, `tree`, `df`, `rm`,
  `rmdir`, a missing path, a wrong node type, a non-empty folder and an invalid
  name. It also keeps all the earlier checks. It prints `PASS: ...` and exits 0
  on success.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.

Milestone 3 was checked on Ubuntu 24.04 with rustc 1.102.0-nightly, QEMU 11.0.0,
TCG acceleration and 2 vCPUs:

- `cargo build --release` succeeded with no warnings.
- `cargo test -p kernel --lib` passed 38 tests, 0 failed. This includes 11 new
  filesystem tests.
- `cargo test -p aegis --test heap_alloc` passed; peak heap use was 18368 bytes
  and freed memory returned to the baseline.
- `make test` exited 0. The headless QEMU test printed
  `PASS: Aegis booted in headless QEMU and passed all serial shell checks` and
  all 30 checks passed, including the filesystem boot line and the filesystem
  shell commands.
- `./run.sh uefi -display none` reached `Aegis shell ready.` with all 14
  `[ OK ]` boot lines, including the filesystem line.
- A 1280x720 framebuffer screenshot showed all 14 boot lines fit on the boot
  screen. The screenshot is a local build artifact, not committed.

## What is unverified

The automated checks do not cover these items:

- Real hardware. All checks use QEMU.
- A physical USB or laptop keyboard. QEMU sends emulated PS/2 key events.
- A visible QEMU window on a desktop. The automated checks use `-display none`.
- KVM acceleration. The checks use QEMU's software emulation.
- UEFI keyboard input. The automated keyboard test uses the BIOS image.
- Framebuffer appearance at resolutions other than 1280x720.
- Persistence across reboots. The filesystem is in memory only and clears on
  reset. There is no disk driver or disk format yet.
- Long-running filesystem stress. The tests cover small trees and the fixed
  limits, not hours of mixed create, write, remove and append work.
- Heap fragmentation under long filesystem workloads. The boot self-test checks
  that a small create/write/read/remove cycle returns heap use to baseline, not
  that the heap stays compact after many mixed-size operations.
- Concurrent access. The live filesystem is behind one spin lock, and the
  built-in tasks do not use the filesystem. Multiple tasks or CPUs using it at
  the same time are not tested.
- Permissions and security. There are no users, owners, permissions or access
  checks. All tasks run in ring 0 and can use the filesystem.
- Large files. Files are limited to 64 KiB, and the shell line editor is limited
  to 128 characters. There is no long-file editor.
- Rename, copy and move. These operations are not implemented.
- Timestamps, symlinks, hard links and extended attributes. These are not
  implemented.
- Symmetric multiprocessing (SMP). Aegis still runs on one CPU.
- User-mode isolation. All tasks run in ring 0 and share one address space.
- General page-fault recovery. Only the controlled guard-page probe resumes.
  Other page faults halt the kernel.
- Kernel mapping hardening. Kernel pages are currently writable and executable.
  There are no read-only text mappings, no no-execute heap, and no per-task
  stack guard pages yet.

## Files changed or added in round 3

New files:

- `kernel/src/fs.rs`
- `kernel/src/kfs.rs`
- `docs/ROUND3.md`

Changed files:

- `kernel/src/main.rs`
- `kernel/src/shell.rs`
- `kernel/src/console.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `Makefile`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next milestone is M3 in `docs/ROADMAP.md`: scheduling upgrades and process
objects. After that comes user space and system calls, then the drivers layer.
The disk and persistence stage of the filesystem is deferred until after the
block-device driver work in M6. Then come networking with privacy defaults, the
graphical desktop, the code editor and terminal, and the privacy tools.
