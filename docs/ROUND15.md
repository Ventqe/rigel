# Milestone 15 - Fifteenth Light: a finished desktop

Aegis 0.15 adds the **privacy/status dashboard** with a top-bar network badge and
a `status` shell command, permission-aware **Files** actions, **Edit** Find, Go
to line, Save As and read-only handling, **desktop Sync** from the Status
window, and keyboard/mouse polish. The privacy rules stay the same: networking
is off at boot, there is no telemetry, passwords are never logged, and nothing
is written to the data disk until `sync`.

## What changed

### Privacy/status dashboard (`kernel/src/status.rs`, `gui.rs`, `main.rs`, `netstack.rs`)

- New pure module `kernel::status` with `StatusFacts`, `VaultState`,
  `network_badge`, `format_bytes`, `SyncOutcome`, `check_sync_admin` and
  `check_unsaved_edits`. `StatusFacts::lines()` is used by the shell `status`
  command; `StatusFacts::window_lines()` is used by the Status window.
- `status` prints: user and role, network state (`Network: off (NET OFF)` or
  `Network: on (NET ON) IP .../prefix gateway ... DNS ...`), data disk use/free,
  filesystem bytes and nodes, vault encryption state, RAM use, uptime, running
  user program count and the last sync notice. No telemetry and no logging.
- `netstack::info()` exposes the compact facts for the dashboard. The top bar
  draws a clear `NET OFF` badge (dark) or `NET ON` badge (gold); the clock tick
  refreshes it so `net on` / `net off` shows on the desktop. A sixth top-bar
  button **Status** opens the Status window; clicking the badge or the uptime
  clock also opens Status.
- The Status window shows all facts, a selected row controllable with
  Tab/arrows/Home/End, a **Sync** button, the current sync notice and a shortcut
  hint. `collect_status()` in `main.rs` gathers the live values for both the
  window and `status`.

### Files app (`kernel/src/fs.rs`, `kfs.rs`, `files_app.rs`, `gui.rs`)

- `FileSystem::rename_as(actor, old, new)` renames/moves a file or folder after
  write+execute checks on both parent folders and rejects overwriting or moving
  a folder into itself. `kfs::rename` wraps it for the current user.
- `kfs::list_visible` hides files the user cannot read (returns the hidden
  count) and keeps folders visible so opening another user's private home shows
  a clear `Cannot open /home/...: Permission denied` message. `kfs::revision`
  counts filesystem changes so the open Files window refreshes automatically
  when the Terminal, Editor or another app changes files.
- Files toolbar: **Refresh**, **New File**, **New Folder**, **Rename**,
  **Delete**. New/Rename use a text prompt; Delete uses a confirm prompt
  (`Enter` confirms, `Esc` or another click cancels). Validation for names and
  target paths is pure (`validate_name`, `validate_target`); every error is
  shown in the window and logged as `Files: error ...`.
- Tab/Down/Up/Home/End move the highlighted selection, Enter activates it,
  PageUp/PageDown scroll, and single-click navigation still opens folders and
  files. The viewer Edit/Back buttons are unchanged. No symlinks exist.

### Edit app (`kernel/src/editor.rs`, `keyboard.rs`, `gui.rs`)

- Keyboard decoder adds `KEY_CTRL_F`, `KEY_CTRL_G`, `KEY_CTRL_A` and
  `KEY_CTRL_SHIFT_S` (Ctrl+Shift+S is distinguished from Ctrl+S).
- **Find (Ctrl+F)**: case-insensitive ASCII search (`find_matches_in`,
  `EditorBuffer::find_matches`) shows the match count in the status bar and
  Enter jumps to the next match (wrapping); `next_match` is pure.
- **Go to line (Ctrl+G)**: `EditorBuffer::goto_line` accepts a 1-based line
  number and refuses 0 or past-the-end with a clear message.
- **Save As (Ctrl+Shift+S)**: `validate_save_as` checks an absolute path, valid
  simple names, no `.`/`..`, not a folder and the length limit; saving uses the
  current user's permissions and clears `[modified]` on success.
- **Read-only**: opening a file the user cannot write sets `read_only`, shows
  `[read-only]` and a clear status line, logs `Editor: read-only <path>`, and
  `check_save` refuses Ctrl+S with `File is read-only: saving is refused. Use
  Save As (Ctrl+Shift+S) to save a copy.` Save also still checks the 64 KiB
  limit; undo and line numbers are unchanged.
- Esc cancels Find/Go to line/Save As and the discard prompt without leaving
  the desktop. With no prompt open Esc returns to the shell as the desktop
  marker says.

### Desktop Sync (`gui.rs`, `kfs.rs`)

- The Status window Sync button checks unsaved Edit changes, admin status and
  the passphrase requirement, then calls `kfs::sync_to_disk`. Every result is
  honest: success logs `Sync: Synced filesystem to data disk: ...`, errors log
  the actual reason, and the Status window shows the latest notice
  (`kfs::sync_note` / `record_sync_note`). Non-admins get
  `Sync: Permission denied (admin only)`. If the disk still needs a new
  passphrase, the GUI refuses and asks the person to run `sync` in the Terminal
  (the GUI has no passphrase prompt).
- The shell `sync` command records the same notice for `status`.

### Version, help and privacy

- Version **0.15.0**; banner `Aegis 0.15 - Fifteenth Light`; desktop marker
  `Desktop mode: Aegis 0.15 - Fifteenth Light (Esc returns to shell)`; top bar
  shows `0.15`; About still has the MIT licence and `Copyright (c) 2026 Mark
  Sikorski (Ventqe)`.
- `help` lists `status`; the Edit status bar shows the new shortcuts; the
  Status window shows the sync and keyboard hints.
- Privacy rules are unchanged: networking is off at boot, no telemetry, no
  password logging, and nothing is written to the data disk until `sync`.

## Tests added

- Host unit tests (250 total, 13 more than milestone 14's 237):
  - `status.rs` (6 tests): badge labels, default offline status text and
    window lines, online network details, byte formatting, honest sync messages
    and admin/unsaved guards, vault labels.
  - `editor.rs` (4 new tests): case-insensitive Find and match count/next with
    wrapping and Unicode columns, Go to line accept/refuse, Save As path
    validation, read-only and oversized save refusal.
  - `files_app.rs` (3 new tests): name/target validation, permission filtering
    with hidden count and denied-folder message, and a mutable fake source
    covering create file/folder, rename, delete errors (invalid, duplicate,
    non-empty, root), messages and revision-based auto-refresh.
  - `keyboard.rs`: Ctrl+F, Ctrl+G, Ctrl+A and Ctrl+Shift+S decoding.
- Headless QEMU serial test (`tests/qemu_serial_test.py`): sessions 1-19 keep
  running; new **session 20** (alice) covers `status` with NET OFF, Files
  opening `/home`, denied `/home/bob`, create file/folder, rename, delete with
  confirm, read-only Edit open, refused Ctrl+S, case-insensitive Ctrl+F with 2
  matches, Esc cancelling the Find prompt, Ctrl+G, Save As copy, admin-only
  desktop Sync, the desktop 15 screenshot and unchanged raw disk before sync.
  New **session 21** (owner) covers `status` NET OFF, `net on` and NET ON with
  IP/gateway/DNS, writing a file, clicking the network badge to open Status,
  the gold NET ON badge screendump check, desktop Sync success, the Status
  sync notice and encrypted raw disk without plaintext. New **session 22**
  reboots and verifies the desktop-synced file is still present.
  The full suite exits 0 with **229 serial checks** (217 from milestone 14
  plus 12 new), and `build/desktop15.png` is 61,081 bytes.
- UEFI probe on a fresh zeroed data disk (run separately) checks the 18 boot
  `[ OK ]` lines, 0 `[FAIL]` lines and the 0.15 banner.

## Unverified and limits

- Only QEMU TCG with one CPU was tested; no physical machine or SMP testing.
- Desktop Sync has no GUI passphrase prompt: on a blank or legacy disk it
  refuses and asks the person to run `sync` in the Terminal. The admin-only
  rule and encrypted-disk success path are tested.
- Esc closes prompts and otherwise returns to the shell (matching the desktop
  marker); it does not close a normal window one at a time. Window closing
  still uses the close button.
- Find is case-insensitive ASCII only (no Unicode case folding, no regex, no
  wrap highlight); Go to line and Save As use single-line text prompts.
- The Files app hides unreadable files but keeps unreadable folders visible so
  opening them gives a clear denial; directory listings are not recursively
  filtered, and there is no copy/move between folders in the GUI.
- There is still no telemetry, network packet filter or IPsec; the Status
  window reports state only.
- The in-tree crypto, permission, process and GUI code remain unaudited own
  implementations; PBKDF2 iteration count is still low.
- UEFI probe output is checked manually by an external timeout (the UEFI
  path is not part of `make test`).
