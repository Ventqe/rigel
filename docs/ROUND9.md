# Aegis Round 9: Text Editor (Edit app)

This document describes milestone 9 of Aegis OS, version **0.9 "Ninth
Light"**. It builds on milestone 8 "Eighth Light" (Aegis 0.8). Milestone 9 adds
an **Edit** app that writes and changes text files on the AegisFS, a fifth
top-bar app button, a Files **Edit** action, undo, save status, limit checks
and a discard prompt for unsaved changes. The desktop code stays separate from
the text shell.

## What changed

- Added `kernel/src/editor.rs`, a pure, host-testable text editor buffer:
  lines, cursor `(row, col)` in characters, a modified flag, a 32-step undo
  stack, insert, newline, Tab as 4 spaces, Backspace, Delete, joins, cursor
  movement (left/right across lines, up/down with column clamping, Home, End,
  PageUp/PageDown), the 64 KiB file limit, and a `save_text` helper that writes
  through the real AegisFS `FileSystem`.
- Extended the desktop model in `kernel/src/desktop.rs` with a fifth window
  kind, `WindowKind::Edit`, and a fifth top-bar app button **Edit**. The button
  opens a new empty file at `/untitled.txt`, or focuses the existing Edit
  window. The default Edit rectangle is `(100, 80)` with size `640x500`, to the
  left of the Files window.
- Added the Files **Edit** action. In the file viewer, an **Edit** button sits
  left of the Back button. Clicking it opens the viewed file in the Edit window
  with the cursor at the end. If the editor already has unsaved changes for a
  different file, Files refuses to open another file and the editor keeps its
  buffer.
- Extended the keyboard decoder in `kernel/src/keyboard.rs` with Home, End,
  Delete and Tab scancodes, Left Ctrl tracking, and Ctrl+S / Ctrl+Z. Other keys
  held with Ctrl are ignored so Ctrl+letter does not type. Shift symbols are
  unchanged. Arrow and page keys still work in Terminal and Files, and the text
  shell still treats Tab as a space.
- Added the editor runtime and drawing in `kernel/src/gui.rs`: gutter with line
  numbers, wrapped text on the character grid, a visible cursor, a scroll offset
  that follows the cursor, a three-line status bar (path and `[modified]` marker,
  save status, line/column/bytes and hints), the discard prompt and the Discard
  button, Ctrl+S save through `kfs::write`, limit checks, and per-window partial
  redraws.
- Updated the version to `Aegis 0.9 - Ninth Light` (splash, boot log, welcome,
  about, version, top bar, kernel crate 0.9.0). The desktop entry serial marker
  is now `Desktop mode: Aegis 0.9 - Ninth Light (Esc returns to shell)`; the
  exit marker is still `Desktop closed. Returning to shell.`.
- Extended the host unit tests and the headless QEMU serial test. The QEMU test
  keeps the earlier desktop sessions and adds a sixth session for the editor.
  It saves a screenshot with the editor open as `build/desktop9.png` by
  default (`--screenshot9 PATH` changes the path).
- Updated `README.md`, `docs/ROADMAP.md` (milestone 9 ticked for the editor
  scope) and added this document.

All earlier shell commands still work in the text shell: `help`, `clear`,
`about`, `mem`, `memtest`, `heap`, `vmm`, `tasks`, `ls`, `cat`, `write`,
`echo ... >> ...`, `mkdir`, `rmdir`, `rm`, `tree`, `df`, `devices`, `pci`,
`mouse`, `disk`, `sync`, `format`, `run`, `ticks`, `privacy`, `echo`, `version`
and `gui`. The terminal, Files, About and System windows and the drag, close,
click-to-front and `Esc` checks from milestone 7 and 8 keep working.

## Window and focus model (`desktop.rs`)

- `WindowKind` now has About, System, Terminal, Files and Edit. There is one
  window per app, and the topmost window is the focused window.
- Top-bar buttons: five buttons in the order Terminal, Files, Edit, About,
  System, starting at `x = 300` with a 100 px step, `y = 12`, width 92, height
  36:
  - Terminal: centre `(346, 30)`;
  - Files: centre `(446, 30)`;
  - Edit: centre `(546, 30)`;
  - About: centre `(646, 30)`;
  - System: centre `(746, 30)`.
- The Terminal and Files buttons did not move, so the milestone 8 app session
  is unchanged.
- Default rectangles at 1280x720: About `(130, 130, 460, 260)`, System
  `(540, 220, 480, 300)`, Terminal `(70, 100, 650, 430)`, Files
  `(740, 140, 470, 450)` and Edit `(100, 80, 640, 500)`. On smaller screens
  `fit_window` still shrinks and clamps each window below the top bar.
- A press on the Edit top-bar button calls `open_or_focus(WindowKind::Edit)`.
  A new Edit window starts with an empty buffer for `/untitled.txt` and logs
  `Editor: new file /untitled.txt`. An existing Edit window is brought to the
  front and focused.
- Keyboard input goes to the focused window when it is Terminal, Files or Edit.

## Editor buffer (`editor.rs`)

`kernel/src/editor.rs` is pure and host-testable.

### State

- `lines: Vec<String>`: the file split on `\n`. An empty buffer has one empty
  line. Joining the lines with `\n` reproduces the exact text, including a
  trailing newline.
- `row`, `col`: cursor position; `col` is a character index in the current
  line.
- `modified`: true when there are unsaved changes, false after creation or
  `mark_saved`.
- `undo` stack: snapshots of `(lines, row, col, modified)` taken before each
  edit, limited to 32 entries.

### Editing

- `insert_char(c)`: inserts a character at the cursor and moves right. Refused
  when the file would pass `MAX_EDITOR_BYTES = 65536`; the buffer is unchanged
  and the call returns `false`.
- `insert_newline()`: splits the current line at the cursor, adds one line and
  moves the cursor to column 0 of the new line. Newline counts as one byte
  toward the limit.
- `insert_tab()`: inserts 4 spaces (`TAB_SPACES`), respecting the limit.
- `backspace()`: removes the character before the cursor. At column 0 it joins
  the current line onto the end of the previous line with the cursor at the
  join point.
- `delete()`: removes the character under the cursor. At the end of a line it
  joins the next line into the current line.
- Every edit pushes a snapshot first, so undoing returns to the exact earlier
  lines, cursor and modified flag.

### Cursor movement

- Left/Right move one character; at a line boundary they move to the end of
  the previous line or the start of the next line.
- Up/Down move one line and clamp the column to the target line length.
- Home/End go to column 0 or the line end.
- PageUp/PageDown move up or down by the visible row count and clamp the
  column.
- `cursor_to_end()` puts the cursor at the end of the last line; the GUI calls
  it after loading a file from Files.

### Undo, modified flag and bytes

- `undo()` restores the last snapshot (lines, cursor, modified flag) and
  returns `false` when the stack is empty. Snapshots are dropped in the GUI when
  the window closes.
- `mark_saved()` clears the modified flag.
- `text()` returns the file text; `len_bytes()` returns its byte length.

### 64 KiB limit and saving

- `MAX_EDITOR_BYTES` is the filesystem limit `MAX_FILE_SIZE = 64 * 1024`.
- `from_bytes(bytes)` decodes UTF-8 with replacement for invalid sequences and
  refuses input larger than the limit with a clear error. Opening from Files
  refuses an oversized file and shows a Files error message.
- `save_text(&mut FileSystem, path, text)` checks the limit and calls
  `FileSystem::write_file`. It returns the bytes written or a readable error
  string (for example `Invalid name` or `File is too large`). Host tests use
  the real AegisFS `FileSystem` to save, read back and check errors.

## Editor keys and keyboard decoder

New constants in `kernel/src/keyboard.rs`: `KEY_HOME = 0x96`, `KEY_END = 0x97`,
`KEY_DELETE = 0x98`, `KEY_TAB = 0x99`, `KEY_CTRL_S = 0x9a` and
`KEY_CTRL_Z = 0x9b`. `KEY_UP`..`KEY_PAGEDOWN` remain `0x90`..`0x95`.

- Tab scancode `0x0f` now returns `KEY_TAB` instead of a space. The text shell
  treats `KEY_TAB` as a space, so shell typing is unchanged.
- Left Ctrl scancode `0x1d` sets a Ctrl flag on make and clears it on release.
  While Ctrl is held: S (scancode `0x1f`) returns `KEY_CTRL_S`, Z (scancode
  `0x2c`) returns `KEY_CTRL_Z`, and all other keys return nothing. This means
  Ctrl+letter does not insert a letter.
- E0 extended keys add Home (`0x47`), End (`0x4f`) and Delete (`0x53`) next to
  the existing arrows and PageUp/PageDown. Release codes and unknown extended
  codes return nothing.
- Shift symbols (`!`, `@`, `#`, `$`, `%`, `^`, `&`, `*`, `(`, `)`, `_`, `+`,
  `{`, `}`, `|`, `:`, `"`, `<`, `>`, `?`, `~`) are unchanged.

Editor keys when the Edit window is focused and no discard prompt is open:

- Printable ASCII (`0x20..=0x7e`): insert at the cursor.
- Enter: new line.
- Backspace: delete before the cursor (or join lines).
- Delete: delete under the cursor (or join lines).
- Tab: insert 4 spaces.
- Left/Right/Up/Down: move the cursor.
- Home/End: start or end of line.
- PageUp/PageDown: move one visible page.
- Ctrl+S: save the file through `kfs::write`.
- Ctrl+Z: undo one step.
- `Esc`: leaves the desktop to the text shell, unless the discard prompt is
  open. When the prompt is open, `Esc` cancels the prompt and the desktop stays
  open.

Arrow and page keys still scroll the Terminal scrollback and the Files viewer
or list when those windows are focused.

## Editor window layout and drawing

The window body starts at `y + 44` (below the title bar).

- **Text area**: from the top of the body to above the status bar. Text uses a
  9 px monospace character cell (`gfx::char_width()`) and a 20 px line height.
  Each logical line is wrapped at the window width in characters, so long lines
  wrap and there is no horizontal scrolling. Every row is drawn with
  `draw_text_clipped` inside the body.
- **Gutter**: left of the text, with 4-digit right-aligned line numbers (1-based
  logical line numbers, shown on the first wrapped row of each line), accent
  colour for the cursor line and dim colour for other lines, and a vertical
  separator line. Editor text starts at `body.x + 60`.
- **Cursor**: a vertical accent bar at the cursor character cell, drawn only
  when the cursor row is scrolled into view (the GUI keeps it visible).
- **Scroll**: the editor has a first-visible wrapped row offset. After every
  edit or cursor move, the offset is adjusted so the cursor row is inside the
  visible rows: scrolling up when the cursor is above the view and down when it
  is below it. PageUp/PageDown move by the visible row count.
- **Status bar**: 64 px high at the bottom of the body, with a top border and
  three text lines:
  1. the path (for example `/docs/note.txt` or `/untitled.txt`), followed by
     `[modified]` in amber when there are unsaved changes;
  2. the save status: `New file. Ctrl+S saves.` for a new file, `Saved N bytes
     to /path` after a save, or an error such as `Could not save /path:
     <error>` or a 64 KiB limit message;
  3. `Ln R, Col C`, the byte count, and the hints `Ctrl+S Save  Ctrl+Z Undo`.
- **Title**: the window title is `Edit`, with the path shown in the status bar.
- **Discard prompt**: when the close button is clicked and the buffer has
  unsaved changes, the window does not close. A panel is drawn over the editor
  body with the text `Discard unsaved changes?`, a **Discard** button, and a
  hint that `Esc` or a click elsewhere cancels. Pressing `Esc` or clicking
  anywhere except the Discard button closes the prompt and keeps the changes.
  Clicking **Discard** closes the editor window and drops the buffer. A saved
  editor closes without a prompt.
- The window title bar, border and close button are drawn as for the other
  apps; the close button works as described above.

## Saving, errors and safety

- Ctrl+S checks the buffer byte count against the 64 KiB limit, then calls
  `kfs::write(path, &text)` (the same AegisFS write path as the shell `write`
  command).
- On success the buffer is marked saved and the status shows `Saved N bytes to
  /path`. Serial: `Editor: saved /path (N bytes)`.
- On a bad path or filesystem error the file is not changed, the buffer stays
  modified, and the status shows `Could not save /path: <error>`. Serial:
  `Editor: save failed /path: <error>`.
- Saving writes the file to the in-memory AegisFS. Like the shell `write`
  command, it does not write the data disk by itself. Run `sync` in the text
  shell to save the filesystem image to the data disk; without a data disk
  `sync` reports an error and the file stays in memory only.
- Typing or pasting through the editor stops at 65536 bytes. Further inserts
  are refused, the buffer is unchanged, and the status shows a clear limit
  message. Serial: `Editor: limit reached`.
- Opening a file larger than 65536 bytes from Files is refused with a clear
  Files message. Within the editor, files that big can still be opened only if
  they are at or below the limit.
- New files start at `/untitled.txt`. The editor does not create missing
  folders; saving to a path whose folder does not exist shows the AegisFS
  error.
- Closing the editor with unsaved changes uses the discard prompt described
  above. `Esc` cancels the prompt instead of leaving the desktop. Opening a
  different file from Files while the editor has unsaved changes for the
  current file is refused; the editor keeps its buffer.
- `sync` in the text shell still saves the whole filesystem to the data disk.
  A reboot restores only what was last synced.

## Redraw and idle rules

- Typing, cursor movement, scrolling, undo and the save status message mark only
  the Edit window body dirty. The loop repaints that window body in the back
  buffer, copies the frame once and redraws the cursor on top. The clock is not
  redrawn by editor changes.
- Opening, raising or closing the Edit window, and opening or cancelling the
  discard prompt where the scene changes, follows the same desktop rules as the
  other apps: a full scene redraw when the desktop model changes, a body patch
  when only the editor content or prompt changes. When there is no back buffer,
  the loop falls back to a full direct redraw.
- When nothing happens the loop still calls the PIT wait, which halts with
  `hlt` until the next interrupt. The ticker and counter tasks keep running.

## Files viewer changes

- The viewer header now has an **Edit** button left of **Back**, both 64x24.
  For the default Files window `(740, 140, 470, 450)`:
  - Back rect `(1116..1180, 192..216)`, centre `(1148, 204)`;
  - Edit rect `(1044..1108, 192..216)`, centre `(1076, 204)`.
- The Edit button is drawn and active only in the file viewer, not in the
  folder list. Back behaviour is unchanged.
- Clicking Edit reads the viewed file with `kfs::read` and opens it in the Edit
  window with the cursor at the end. A file over the 64 KiB limit is refused
  with a Files error message. A missing or unreadable file shows a clear error.
- If the Edit window already exists with unsaved changes for a different file,
  Files does not replace its buffer: it shows a message and logs an error. If
  the editor is not modified, or the same file is already open, it loads or
  focuses the file.
- Serial: `Files: edit <path>` when the Edit action is used, and the usual
  `Files: error <message>` on failure.

## Serial test hooks

These markers go to COM1 only and are not drawn on the framebuffer:

- `Desktop: opened <Kind> (window <id>)` (now also `Edit`) and
  `Desktop: focused <Kind> (window <id>)` as before.
- `Editor: new file /untitled.txt` when the top-bar Edit button creates a new
  editor.
- `Editor: opened <path> (<bytes> bytes)` when a file is loaded from Files.
- `Editor: saved <path> (<bytes> bytes)` after a successful save.
- `Editor: save failed <path>: <error>` when saving fails.
- `Editor: limit reached` when an edit is refused at the 64 KiB limit.
- `Editor: unsaved changes prompt` when a close attempt on a modified editor is
  stopped by the discard prompt.
- `Editor: discard cancelled` when the prompt is closed with `Esc` or a click
  elsewhere.
- `Editor: discarded <path>` when the Discard button closes the editor.
- `Editor: closed <path>` when the editor window closes (after a saved close or
  after Discard).
- `Files: edit <path>` when the Files Edit button opens a file in the editor.

## QEMU desktop test and screenshot (`tests/qemu_serial_test.py`)

The earlier four sessions stay. The milestone 7 and milestone 8 desktop
sessions now expect `Desktop mode: Aegis 0.9 - Ninth Light (Esc returns to
shell)`. The Terminal and Files button centres did not move, so the milestone 8
apps session checks are unchanged.

A sixth session runs with a fresh 2 MiB data disk and checks the editor:

1. Boots to the shell, runs `mkdir /docs` and `write /docs/note.txt start
   text`, then types `gui` and waits for the desktop marker.
2. Clicks the Files top-bar button at `(446, 30)`, waits for the Files hooks,
   clicks the `docs` row and then the `note.txt` row to open the viewer.
3. Clicks the Files **Edit** button at `(1076, 204)`. Waits for `Desktop:
   opened Edit (window 4)`, `Files: edit /docs/note.txt` and `Editor: opened
   /docs/note.txt (10 bytes)`. Checks with a screendump that the editor body
   draws text-coloured pixels.
4. Types ` edited`, presses Enter and types `line two`. Presses `Ctrl+S` and
   waits for `Editor: saved /docs/note.txt (26 bytes)`. Checks with a
   screendump that the editor body changed. Saves a screenshot with the editor
   open as `build/desktop9.png` by default (`--screenshot9 PATH` changes the
   path); the screenshot is a local build artifact ignored by Git.
5. Clicks the editor close button at `(718, 102)`. The editor is saved, so it
   closes without a prompt and logs `Editor: closed /docs/note.txt`.
6. Clicks the Files Edit button again to reopen the file, types ` more`, and
   clicks the editor close button again. The editor must stay open and log
   `Editor: unsaved changes prompt`. (The test does not screendump the prompt
   itself; it checks the prompt hook, then checks the editor text after
   cancelling.)
7. Presses `Esc`, waits for `Editor: discard cancelled`, and checks that no
   `Desktop closed.` line appeared and that the editor body still has text
   pixels (the changes were kept).
8. Presses `Ctrl+S` and waits for `Editor: saved /docs/note.txt (31 bytes)`
   (the ` more` typed after the cancel was saved). Clicks the editor close
   button and waits for `Editor: closed /docs/note.txt`.
9. Presses `Esc`, waits for `Desktop closed. Returning to shell.` and the
   shell prompt, types `cat /docs/note.txt` and checks that the saved lines
   `start text edited` and `line two more` appear. Types `echo editor returned`
   and checks the shell output.

The final test results and counts are recorded in `README.md`.

## How to run by hand

From the repository root:

```sh
./run.sh
```

At the `aegis>` prompt type `gui`. Click **Files** in the top bar, enter a
folder, click a file and click **Edit** in the viewer; or click **Edit** in the
top bar to start `/untitled.txt`. Type text, press `Ctrl+S` to save, and press
`Esc` to return to the shell. To keep the saved file across a reboot, type
`sync` in the shell before closing QEMU. To try the unsaved-changes prompt,
type more text and click the editor's close button: press `Esc` or click
outside **Discard** to cancel, or click **Discard** to close and lose the
changes. To use another screenshot path, run
`python3 tests/qemu_serial_test.py --screenshot9 build/desktop9.png`.

## What is still unverified

- Real hardware, a physical keyboard and display, and QEMU with KVM
  acceleration. All checks ran under QEMU TCG with a USB-less PS/2 keyboard
  and mouse model.
- Any screen size or framebuffer format other than 1280x720 with 32-bit BGR
  pixels, apart from the host tests for small-screen window clamping.
- Keyboard layouts other than the US scancode set 1 layout; Alt, right Ctrl,
  Ctrl+Left/Right word movement, function keys, dead keys and non-ASCII input
  are not mapped. Ctrl+letter combinations other than S and Z are ignored.
- A desktop without a mouse: the discard prompt's Cancel path is scripted with
  `Esc` in QEMU. The click-elsewhere cancel and the **Discard** button are not
  covered by any automated test; only their code paths exist.
- Files near the 64 KiB limit in the real GUI: the limit refusal and the
  oversized-open refusal are covered by host tests; the QEMU session uses a
  small file. The "limit reached" and "save failed" status messages were not
  triggered in the QEMU session.
- Bad-name save errors in the GUI: the error path is covered by host tests for
  `save_text` against AegisFS, not by a scripted QEMU save with a bad path.
- A save with no data disk: Ctrl+S writes the in-memory filesystem; only `sync`
  reports the missing data disk. No test checks a Ctrl+S save followed by a
  failed `sync` and a reboot with the editor specific flow.
- Long typing sessions, very long single lines, files with thousands of
  wrapped rows, undo across many edits in the GUI, and scrolling performance
  under QEMU TCG.
- Recovery from a corrupted or missing file while it is open in the editor
  (for example a file removed by a shell command in the Terminal while the
  editor is open). Ctrl+S follows the AegisFS write path and creates or
  overwrites a file; the GUI does not detect outside changes.
- Non-UTF-8 files are decoded with replacement characters; saving such a file
  writes the replacement form. No test covers binary files in the GUI.
- Persistent storage of editor changes across a reboot still depends on the
  shell `sync` command; the QEMU editor session does not reboot.
- The Files viewer is a snapshot: it does not reload automatically after the
  editor saves the viewed file. The QEMU screenshot shows the viewer's
  pre-edit text beside the updated editor text; opening the file again reads
  the new bytes.
