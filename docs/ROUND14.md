# Milestone 14 - Fourteenth Light: real processes and a coding shell

Aegis 0.14 adds **process control** (`fork`, `exec`, `waitpid`, `kill`),
**signals with default actions**, **per-process standard streams**, **pipes and
redirection**, and a **process listing with pid, parent pid, user, state and
program path**. It stays a privacy-first OS: networking is off at boot, there
is no telemetry, passwords are never logged, and nothing is written to the
data disk until `sync`.

## What changed

### Process-control syscalls (`kernel/src/syscall.rs`, `user.rs`, `vmm.rs`, `tasks.rs`, `proc.rs`)

- New syscall numbers continue the old table: **9 `fork`**, **10 `exec`**,
  **11 `waitpid`**, **12 `kill`**. Old numbers 1..8 keep the same behaviour.
  New error codes: **-11** no free user process slot, **-12** no matching
  child, **-13** bad pid, **-14** bad signal.
- **`fork`**: `vmm::clone_user_space` creates a new PML4 and copies every
  mapped user page into new physical frames with the same permissions and
  regions. The process table `spawn_forked` gets a new pid, the same name,
  `parent_pid`, a copy of the parent's handle table and the cloned address
  space. The child gets copies of the actor/uid, standard streams, signal
  state and program path. A kernel stack is prepared from the parent's saved
  syscall frame (`aegis_user_return`: pop 15 registers, `iretq`) with RAX = 0;
  the parent returns the child pid. When all 5 user task slots are in use,
  `fork` frees the cloned space and returns `-11`.
- **`exec`**: reads the path and a NUL-separated argv buffer from user memory
  (64 args / 2048 bytes cap), checks read+execute permission and folder
  traverse with `kfs::read_executable_as` for the process's **starter actor**
  (not the current shell user), loads and validates the ELF64, builds a new
  address space and argv stack, replaces the process's space/name/path, keeps
  pid, uid, handle table and standard streams, switches CR3, rewrites the
  syscall frame hardware RIP/RSP/CS/SS and entry point, frees the old space,
  and returns 0. On any failure the old image keeps running with a negative
  error (`-10` permission denied, `-6` not found, etc.). Exec never gains
  another user's rights because the actor is inherited unchanged.
- **`waitpid`**: takes a pid (or `u64::MAX` / 0 for any child), waits for a
  child of the calling process, reaps it (`release_process` frees frames and
  closes handles/streams, `tasks::reap_task` clears the slot), and returns a
  POSIX-like encoded status: normal exit `code << 8`; killed by signal `S` as
  `S` in the low 7 bits. `-12` when there is no matching child. While blocked
  it enables interrupts, yields with `wait_ticks(1)` and honors Ctrl+C by
  signalling the child SIGINT.
- **`kill`**: accepts SIGINT (2), SIGKILL (9) or SIGTERM (15); returns `-14`
  otherwise. Rejects self (`-5`), unknown pid (`-13`), kernel tasks and
  finished tasks. A normal user may only signal a process with the same uid
  as its starter; an admin may signal any user process; otherwise `-10`.
  The target is marked finished with `exit_code = 128 + signal`, `killed =
  true` and `signal = S`; its parent sees the signal through `waitpid` (or the
  shell reaps/reports it).
- Faults still call the existing handlers: bad pointer, divide error and bad
  syscall kill only that program with exit code 139; the shell and other
  programs keep running.
- **Cleanup**: reaping frees all address-space frames, closes file handles and
  streams, and records shell-started statuses for `wait <pid>`. When a process
  is released, its children's `parent_pid` becomes 0 (reparented to the
  shell); `reap_finished_except` keeps a finished child while its parent is
  alive (for `waitpid`) and reaps orphans, so dead parents do not leak frames
  or handles.

### Signals (`kernel/src/signals.rs`, `keyboard.rs`, `interrupts.rs`)

- Exactly what exists: **default actions only**, one per process. SIGINT (2),
  SIGTERM (15) and SIGKILL (9) terminate the target; SIGCHLD is ignored;
  SIGKILL cannot be ignored or caught. There are **no user-installed signal
  handlers, no signal masks, no pending delivery to a running user handler and
  no stop/continue states**.
- `signal_name` maps 2/9/11/15 to `SIGINT`/`SIGKILL`/`SIGSEGV`/`SIGTERM`.
  `kernel/src/signals.rs` also has a small `SignalState` (pending bits and
  default/ignore dispositions) used for the process's signal record; delivery
  is immediate default-action termination.
- Keyboard decoder maps **Ctrl+C** to the internal `KEY_CTRL_C = 0x9c` byte.
  `interrupts::take_ctrl_c` removes one Ctrl+C marker from the keyboard queue
  (keeping typed text in order). The foreground wait loops in the text shell
  and the GUI Terminal call it and mark the foreground program with SIGINT
  (exit code 130).
- `kill <pid>` at the shell defaults to SIGKILL; `kill -15 <pid>` and
  `kill -2 <pid>` are accepted. The shell keeps the old
  `Killed user program 'name' (pid N).` line and adds
  `Program 'name' terminated by signal S (SIGNAME).`. A signal-killed
  foreground program prints the old `killed (exit code 130)` line plus
  `killed by signal 2 (SIGINT)`. The shell `kill` checks the same uid/admin
  rule as the syscall (`Permission denied` for another user's program).

### Standard streams and pipes (`user.rs`, `pipe.rs`)

- `pipe.rs` is a pure ring-buffer pipe table: `PIPE_CAPACITY = 4096`,
  `MAX_PIPES = 8`, reader/writer closed flags, EOF and finish detection,
  `PipeTable::{create, get_mut, close_read, close_write, remove, count}`.
- Every process slot has a `Stdio { stdin, stdout, stderr }` record:
  - fd 0 reads the terminal (non-blocking, as before), a redirected file
    (`StdinTarget::File`), or a pipe (`StdinTarget::Pipe`). Pipe reads block
    with interrupts enabled until bytes arrive or the writer closes.
  - fd 1 and fd 2 are separate targets; each can be the terminal, a pipe, or a
    redirected file with its own offset/dirty flag. Pipe writes block when the
    buffer is full and fail with `-7` when the reader is gone. File writes are
    limited to 65536 bytes and stay in memory until the process ends.
  - File handles remain fds 3..=10 in the existing handle table with the same
    `open`/`read`/`write`/`close` checks; fd 0/1/2 are not stored in that
    table.
- `spawn_elf_with_stdio`, `run_elf_with_stdio` and `wait_program` start and
  wait for programs with chosen streams. On process release, dirty redirected
  files are written with `kfs::write_bytes_as` using the process's starter
  actor, pipe write ends are closed (readers see EOF), and pipe read ends are
  closed.
- `fork` copies the streams; `exec` keeps them.

### Shell plumbing (`pipeline.rs`, `main.rs`, `shell.rs`, `user/`)

- `pipeline.rs` is a quote-aware parser for `|` (max 4 stages), `<`, `>`,
  `>>` and a trailing `&`. Lines with operators go to the pipeline engine;
  the old `echo text >> path` form still uses the old single-command parser so
  its `Appended N bytes` output is unchanged. Other lines still use the old
  command parser.
- Built-in stages (`echo`, `cat`, `wc`, `ls`, and simple other built-ins via a
  nested console capture) run in the shell; user stages start with `run
  /path ...` or `/path ...`. Chained stages are connected with kernel pipes.
  Redirection: input `< file` is read with the current actor's permissions;
  output `>` / `>>` checks and creates/opens the file with the current actor's
  permissions before the stage runs, so a user can never overwrite a file they
  cannot write. Built-in output is written to the next pipe, the redirected
  file, or the console; user-program output goes through fd 1 to the pipe/file
  and is committed when the program ends.
- Background `&`: a single user program stage starts in the background with the
  old `Started 'name' in the background (pid N).` line and any redirections;
  built-ins in the background run immediately.
- New shell commands: `jobs` (running user programs with pid, parent pid,
  state and path), `wait <pid>` (waits for a shell-started background program,
  using a recorded status if it already finished, and prints exit or signal
  status), `wc [path]` (counts lines/words/bytes with the current actor's
  permissions), and `kill [-2|-9|-15] <pid>`. `ps` now prints
  `PID PPID USER STATE PATH` (user name from the starter uid, `kernel` for
  kernel tasks).
- Helper ELF programs updated/added under `user/programs/`:
  - `cat [path]`: reads fd 0 when no path is given; only closes a file it
    opened.
  - `wc [path]`: reads fd 0 when no path is given; labels stdin `-`.
  - `echo args...`: prints space-separated arguments and a newline to fd 1.
  - `forktest`: forks, child prints its pid and exits 7, parent waits and
    prints the exit status.
  - `forkexec`: forks, child execs `/bin/echo exec-ok`, parent waits.
  - `execprog [path]`: prints a line then execs `path` (default `/bin/hello`);
    on failure prints the negative error code and exits 1.
  - `sigtest <pid> [signal]`: calls `sys_kill` and prints the result (used to
    show alice getting `-10` for bob's process).
  - `user/src/lib.rs` adds `sys_fork`, `sys_exec` (4-argument wrapper using
    RCX for argv length), `sys_waitpid`, `sys_kill`, error constants `-10` to
    `-14`, signal constants and `wifexited`/`wexitstatus`/`wifsignaled`/
    `wtermsig` helpers. `scripts/build_user.sh` builds all 12 programs.

### Version, GUI and help

- Version is **0.14.0**; banner is `Aegis 0.14 - Fourteenth Light`; desktop
  marker is `Desktop mode: Aegis 0.14 - Fourteenth Light (Esc returns to
  shell)`; the top bar shows `0.14`; the MIT licence line
  `Copyright (c) 2026 Mark Sikorski (Ventqe)` is unchanged.
- The GUI Terminal uses `execute_line`, so pipelines and redirection work
  there too. While a foreground program runs inside the Terminal, Ctrl+C is
  read by the foreground wait loop and sends SIGINT.
- `help` lists the new commands and the pipe/redirection syntax.

## Tests added

- Host unit tests (237 total, 24 more than milestone 13's 213):
  - `pipe.rs` (6 tests): ring buffer wrap, full/empty, EOF after writer close,
    reader-closed write error, flush, table create/close/remove limits.
  - `signals.rs` (6 tests): signal validity/names, default actions, SIGKILL
    cannot be ignored, pending bits, dispositions, status encoding and text.
  - `pipeline.rs` (10 tests): operator detection, old echo-append exclusion,
    quoting, attached operators, chains, redirects, trailing `&`, error cases,
    exec argv NUL decoding with fallback and size/invalid-UTF-8 rejection.
  - `proc.rs` (2 new tests): `fork` copies handles, address-space regions and
    frame count without sharing removal; fork rejects a full table, bad slot
    and bad parent.
  - `syscall.rs`: syscall numbers 9..12 are contiguous/unique/named, new error
    codes are negative and distinct, fd checks unchanged.
  - `keyboard.rs`: Ctrl+C scancode decoding.
  - `shell.rs`: existing parser tests still pass; `kill` now keeps the full
    argument text for optional `-2/-9/-15`.
- Headless QEMU serial test (`tests/qemu_serial_test.py`): sessions 1..17 keep
  running (session 13 `ps` regexes updated for the new columns); new **session
  18** covers upload of helper ELFs, bob-owned background spin, alice fork +
  waitpid exit 7, fork+exec, direct exec, denied exec of bob's file, denied
  `kill` and `sigtest` on bob's process, `echo > /home/alice/f`, `cat`,
  `cat < file`, `>>`, denied redirect into bob's home, `ls | wc`, multi-stage
  `echo | cat | wc`, user program piped to `wc`, ELF `echo` output/redirect,
  `jobs`, new `ps` columns, `kill -15` signal status, `wait <pid>`, Ctrl+C on a
  foreground spin, raw disk unchanged before `sync`, admin kill and encrypted
  sync; new **session 19** opens the GUI Terminal as alice, runs pipelines,
  redirection, background spin, `ps`, saves `build/desktop14.png`, then kills
  the spin and verifies the disk is unchanged.
- UEFI probe on a fresh zeroed data disk (run separately) checks the 18 boot
  `[ OK ]` lines and the 0.14 banner.

## Unverified and limits

- Only QEMU TCG with one CPU was tested; no physical machine or SMP testing.
- Signals are default-action only: no user handlers, masks, stop/continue,
  process groups, sessions or `fg`/`bg`. SIGCHLD is ignored and there is no
  asynchronous notification beyond `waitpid` polling.
- Pipeline execution is not fully streaming: the shell processes stages in
  order and drains a link pipe before starting the next stage. A built-in
  stage that produces more than 4096 bytes before a downstream reader starts
  reports `pipeline: pipe is full`; user program stages run concurrently once
  started, but `fork` copies pipe ids without reference counts, so a forked
  child closing its copy closes that pipe end for the parent too. Multiple
  readers/writers on one pipe and `dup2`/per-fd redirection (for example only
  stderr) are not implemented.
- `wait <pid>` knows statuses of shell-started background programs (a small
  recorded ring of 8 entries) and live still-running shell children; it is not
  a general `wait` for arbitrary pids and `wait` without a pid is not
  implemented.
- `fork` copies every page eagerly (no copy-on-write, no demand paging);
  address spaces remain capped by the existing 4 MiB / 64 KiB limits and five
  user process slots.
- Terminal `read` on fd 0 stays non-blocking (no line discipline or sleep);
  programs reading stdin from the keyboard must poll.
- A redirection target is created/truncated before a user program stage starts;
  if the program is later killed or fails to commit, the file may remain empty
  or at its previous in-memory content. Redirected stderr for user stages goes
  to the terminal, not to the output file.
- Only one foreground pipeline runs at a time; background built-in pipelines
  and background multi-stage pipelines are refused.
- The in-tree crypto, permission, signal and process code remain unaudited
  own implementations; PBKDF2 iteration count is still low.
- UEFI probe output is checked manually by an external timeout (the UEFI
  path is not part of `make test`).
