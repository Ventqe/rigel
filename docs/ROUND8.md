# Aegis Round 8: Desktop Apps (Terminal and Files)

This document describes milestone 8 of Aegis OS, version **0.8 "Eighth
Light"**. It builds on milestone 7 "Seventh Light" (Aegis 0.7). Milestone 8 adds
a window and focus model, top-bar app buttons, a **Terminal** app that runs
shell commands inside a desktop window, and a read-only **Files** app for the
AegisFS. The desktop code stays separate from the text shell.

## What changed

- Extended the desktop model in `kernel/src/desktop.rs` with two new window
  kinds, `WindowKind::Terminal` and `WindowKind::Files`, alongside About and
  System. There is one window per app. The topmost window is the focused
  window, and keyboard input goes only to the focused window when it is
  Terminal or Files.
- Added four app buttons to the top bar: **Terminal**, **Files**, **About** and
  **System**. A click on a button opens that app's window or brings its
  existing window to the front.
- Added the Terminal app. It reuses the existing shell command handling. While
  a command runs, console output is captured into a per-terminal buffer instead
  of the console, then added to the Terminal scrollback. It supports typing,
  Backspace, Enter, an `aegis>` prompt, a 500-line scrollback, wrapped text on a
  character grid and scrolling with the arrow keys and PageUp/PageDown. `gui`
  and `clear` are refused with a short message inside the Terminal.
- Added the Files app, a read-only browser for the AegisFS. It shows the
  current folder path, folders first then files with sizes, a `..` entry to go
  up, folders you can click to enter, and files you can click to view in a
  scrollable text pane. Empty files and files over 16 KiB show a clear notice;
  large files are truncated and say so. The window shows filesystem stats from
  `kfs::stats()`: files, folders, used bytes and free nodes. Bad or removed
  paths show a clear message and the app recovers.
- Added pure, host-testable modules `kernel/src/terminal.rs` and
  `kernel/src/files_app.rs` for the app logic. The GUI draws them in
  `kernel/src/gui.rs`; a small `KernelFs` adapter connects the Files source
  trait to `kfs::list`, `kfs::read` and `kfs::stats`.
- Added console capture hooks in `kernel/src/console.rs`:
  `begin_capture`, `end_capture` and `capturing`. While capture is active,
  `write_fmt`, `write_bytes`, `put_byte` and `set_colors` write to a capture
  `String` instead of the console framebuffer. The text console shell keeps
  working exactly as before.
- Added `gfx::char_width()` for the monospace character grid used by Terminal
  and Files. Text is drawn with `draw_text_clipped` inside the window body.
- Added keyboard support for the E0 extended arrow keys and PageUp/PageDown:
  `KEY_UP`, `KEY_DOWN`, `KEY_LEFT`, `KEY_RIGHT`, `KEY_PAGEUP` and
  `KEY_PAGEDOWN`. `KEY_ESCAPE` still leaves the desktop for the text shell.
- Changed redraws to partial updates: the whole scene is redrawn only on a
  desktop change (open, focus, drag, close); typing, scrolling or a command in
  Terminal or Files repaints only that app's body in the back buffer; a clock
  tick repaints only the top-bar clock and the System window lines that are not
  covered by a higher window; a pointer move only restores and redraws the
  cursor. The loop still calls the PIT wait (`hlt`) when idle, and the ticker
  and counter tasks keep running.
- Updated the version to `Aegis 0.8 - Eighth Light` (splash, boot log, welcome,
  about, version, top bar, kernel crate 0.8.0).
- Extended the host unit tests and the headless QEMU serial test. The QEMU test
  keeps the earlier desktop checks and adds a fifth session for the Terminal and
  Files apps. It saves a desktop screenshot with both apps open as
  `build/desktop8.png` by default.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All earlier shell commands still work in the text shell: `help`, `clear`,
`about`, `mem`, `memtest`, `heap`, `vmm`, `tasks`, `ls`, `cat`, `write`,
`echo ... >> ...`, `mkdir`, `rmdir`, `rm`, `tree`, `df`, `devices`, `pci`,
`mouse`, `disk`, `sync`, `format`, `run`, `ticks`, `privacy`, `echo`, `version`
and `gui`.

## Window and focus model (`desktop.rs`)

`kernel/src/desktop.rs` is pure and host-testable. It owns windows in
bottom-to-top order, the drag state and the top-bar app button hit test.

### Window kinds and default layout

- `WindowKind::About`, `WindowKind::System`, `WindowKind::Terminal`,
  `WindowKind::Files`.
- One window per app: `open_or_focus(kind)` returns the existing window's id and
  brings it to the front, or creates a new window with the next id and
  default placement.
- At 1280x720 the default rectangles are:
  - **About**, id 1, `(130, 130)`, `460x260`;
  - **System**, id 2, `(540, 220)`, `480x300`;
  - **Terminal**, `(70, 100)`, `650x430`;
  - **Files**, `(740, 140)`, `470x450`.
- About and System still start open, with System on top, as in milestone 7.
- On other resolutions `fit_window` shrinks and clamps each window so it fits
  inside the screen below the top bar. Drawing and text are clipped to the
  window body and to the screen.

### Top-bar app buttons

- Constants in `desktop.rs`: buttons start at `x = 300`, step `100`, `y = 12`,
  width `92`, height `36`, in the order Terminal, Files, About, System.
  - Terminal button: x 300..392, centre `(346, 30)`;
  - Files button: x 400..492, centre `(446, 30)`;
  - About button: x 500..592, centre `(546, 30)`;
  - System button: x 600..692, centre `(646, 30)`.
- `app_button_at(x, y)` returns the `WindowKind` under the pointer.
- A left press on a button calls `open_or_focus` and does not start a drag.
  A press on empty top bar space or on the background clears any drag.

### Focus and pointer rules

- `active_id()` is the id of the topmost window. `focused_kind()` returns that
  window's kind.
- `hit_test(x, y)` checks the topmost window first and returns `Close`,
  `TitleBar` or `Body`, as before.
- `pointer_down` on a close button closes the window; on a title bar it raises
  the window and starts a drag with the pointer offset; on a body it raises the
  window. Click-to-front, title-bar drag, screen clamping and close still work.
- A window dragged to the screen edge stays clamped inside the screen and below
  the top bar, so it stays reachable. A window larger than the screen is shrunk
  at creation. All draws clip, so a partially clipped window never writes
  outside its area.
- Closing a window removes its app state in the GUI. Opening the app again
  starts a fresh Terminal scrollback or a fresh Files view at `/`.

## Terminal app (`terminal.rs` and `gui.rs`)

### Pure state

`kernel/src/terminal.rs` holds:

- `lines: Vec<String>`: completed scrollback lines (submitted prompt lines and
  command output). Capacity `SCROLLBACK_LINES = 500` (at least 200 is required);
  the oldest line is dropped when the limit is reached.
- `input: String`: the current input line without the prompt.
- `prompt`: `aegis>` by default.
- `scroll`: visual rows scrolled up from the bottom; 0 follows the bottom.

Operations:

- `push_char(c)` adds one printable character and returns to the bottom.
- `backspace()` removes the last input character.
- `submit()` pushes the prompt line (`aegis> <input>`) into the scrollback,
  clears the input, returns the command text and returns to the bottom.
- `append_output(text)` splits on newlines, strips `\r`, pushes each line and
  applies the scrollback cap. A trailing newline does not add an extra blank
  line.
- `wrap_text(text, cols)` splits a line into character chunks of `cols`
  characters. A non-empty line whose length is an exact multiple of `cols` gets
  one extra empty chunk so the cursor can sit after the last character.
- `visible_rows(cols, rows)` returns the wrapped scrollback plus the wrapped
  prompt and input line, shifted by `scroll`, with empty rows at the top when
  the content is shorter than the window. Every returned row is at most `cols`
  characters.
- `cursor_position(cols, rows)` returns the `(row, col)` of the input cursor if
  the input line is visible.
- `scroll_up`, `scroll_down`, `scroll_page_up`, `scroll_page_down` move the
  scroll offset and clamp it to `max_scroll`.
- `refuse_command(line)` checks the first word, ignoring case, and returns a
  message for `gui` or `clear`.

### Command capture and reuse

The GUI owns the keyboard focus. When Enter is pressed in the Terminal:

1. `terminal.submit()` adds the prompt line and returns the command text.
2. If `refuse_command(line)` returns a message, the GUI appends that message to
   the Terminal (and writes `Terminal refused> <line>` to serial). `gui` shows
   `'gui' is not available in the Terminal. Press Esc to return to the shell.`
   and `clear` shows `'clear' is not available in the Terminal.`.
3. Otherwise the GUI calls `console::begin_capture()`, calls the existing
   `crate::execute_command(parse(line))` in `main.rs`, calls
   `console::end_capture()` and appends the captured text to the Terminal.
4. Each output line is also written to serial as `Terminal out> <line>`, and
   the submitted line as `Terminal> <line>`.

While capture is active, the console's `write_fmt`, `write_bytes`, `put_byte`
and `set_colors` go into the capture `String` and not to the console
framebuffer or serial. That means `ls`, `cat`, `write`, `mkdir`, `df`, `tree`,
`tasks`, `ticks`, `about` and the other commands run unchanged inside the
Terminal. The console shell code is not changed.

`clear` is refused because it clears the text console and writes a serial clear
sequence. `gui` is refused because the desktop is already open. Other commands
that touch local state (files, disk sync, format, run) are still available.

### Keys

- Printable ASCII (`0x20..=0x7e`): add to the input line.
- Backspace: delete the last input character.
- Enter: submit and run the line.
- Up / Down: scroll one row.
- PageUp / PageDown: scroll one page.
- `Esc`: always leaves the desktop to the text shell; it is never sent to the
  Terminal.

## Files app (`files_app.rs` and `gui.rs`)

### Pure state

`kernel/src/files_app.rs` defines a small `Source` trait with `list`, `read`
and `stats`, so host tests can use a fake filesystem. `FilesState` keeps:

- `cwd`: current folder path (`/` at start).
- `items`: `ListItem`s with `Parent`, `Folder` or `File` kind, path, name and
  size.
- `list_scroll`: first visible row of the list.
- `view`: optional file view with path, lines, scroll offset, truncation flag,
  shown bytes, total bytes and notice text.
- `summary`: optional `FsSummary` (files, folders, bytes, nodes, max nodes).
- `message`: the last error text, if any.

### Navigation and `..`

- `refresh(source)` reloads the current folder and stats. If the current folder
  no longer exists, it sets a message and falls back to `/`.
- `open_dir(source, path)` normalises the path, lists it, puts a `..` entry
  first when the path is not `/`, then folders sorted by name, then files
  sorted by name with sizes. It clears the view, scroll and message. On error
  it keeps the previous folder and list and sets
  `Cannot open <path>: <error>`.
- `go_up(source)` goes to the parent folder using `parent_path`. At `/` it does
  nothing. If the parent no longer exists, `refresh`/`open_dir` report the
  error and fall back to `/`.
- `activate(source, index)` handles a click on a list row: `..` goes up, a
  folder opens, a file opens in the viewer.
- Path helpers: `parent_path("/docs/a") == "/docs"`, `parent_path("/docs") ==
  "/"`, `parent_path("/") == "/"`; `join_path("/", "x") == "/x"`;
  `normalize_path` ensures a leading `/`, removes a trailing `/` except at the
  root and collapses empty segments.

### File viewer

`build_view(path, bytes)`:

- Decodes bytes as UTF-8 with replacement for invalid sequences.
- Empty file: no text lines and the notice `File is empty.`.
- File up to `MAX_VIEW_BYTES = 16384` bytes: all lines, no notice.
- File larger than 16 KiB: the first 16384 bytes, `truncated = true`,
  `shown_bytes = 16384`, `total_bytes = bytes.len()` and the notice
  `File is large: showing first 16384 of N bytes.`.
- Lines are split on newlines with `\r` removed.

Reading a missing or removed file sets `Cannot open <path>: <error>` and
clears the view, so the list stays usable. `close_view()` returns from the
viewer to the list.

### Window layout and drawing

- Header line: `Path: /docs` in list mode or `File: /docs/note.txt` in viewer
  mode, plus a **Back** button in viewer mode.
- Summary line: `Files: N  Used: N B  Free: N/256 nodes` from `kfs::stats()`
  (free nodes = `MAX_NODES` minus `nodes`; folders are also in `FsSummary`).
- List rows: 22 px high. Each row shows `..`, a folder name with a trailing `/`,
  or a file name and its size in bytes (`N B`, right aligned). Long names and
  text are clipped to the window body.
- Viewer rows: 20 px high, wrapped to the window width in characters, clipped to
  the body, scrolled with Up/Down (and PageUp/PageDown). The message line shows
  `File is empty.`, the truncation notice, or an error message.
- Click rows in the list to activate them. Click **Back** to close the viewer.
  Keyboard arrows go to the focused Files window and scroll the viewer when it
  is open, otherwise the list.
- Every Files action writes a serial hook: `Files: open dir <path> (<n>
  entries)`, one `Files: item ...` line per entry, `Files: open file <path>
  (<bytes> bytes)`, or `Files: error <message>`.

## Keyboard and drawing details

- `kernel/src/keyboard.rs` adds constants `KEY_UP = 0x90`, `KEY_DOWN = 0x91`,
  `KEY_LEFT = 0x92`, `KEY_RIGHT = 0x93`, `KEY_PAGEUP = 0x94` and
  `KEY_PAGEDOWN = 0x95`. In the extended (`0xE0`) branch the decoder maps
  scancode `0x48` to Up, `0x50` to Down, `0x4b` to Left, `0x4d` to Right,
  `0x49` to PageUp and `0x51` to PageDown on make codes; release codes and
  unknown extended codes return nothing. The text shell ignores these bytes.
- `gfx::char_width()` returns `get_raster_width(FONT, BODY_FONT)` as an `i32`
  (the body font is Noto Sans Mono 16 px). Terminal text and Files text use
  this width as the character cell. Terminal line height is 20 px. Files file
  text line height is 20 px and the list row height is 22 px.
- Text is drawn with `Surface::draw_text_clipped` inside the body rectangle.
  Every row string is wrapped to the number of character columns that fit in
  the body, so text stays aligned on the character grid and clipped.
- The Terminal cursor is a small accent block or underline at the input cursor
  position; it is drawn only when the input row is visible.

## Redraw and idle rules

On each loop pass the GUI:

1. Reads all queued keys. `Esc` exits; other keys go to the focused window.
   If the key changes Terminal or Files state, that window is marked dirty.
2. Reads the mouse snapshot. A new press is handled by the desktop (app
   buttons, close, title bar, body) and, for a Files body press, by the Files
   list. Drag moves and releases work as before. A desktop change marks the
   scene dirty. A new window or a closed window updates the app state table and
   writes `Desktop: opened <Kind> (window <id>)` or, when a button focuses an
   existing window, `Desktop: focused <Kind> (window <id>)`.
3. On a clock bucket change (every 10 ticks, 10 times a second at 100 Hz),
   marks the clock dirty.
4. If the scene is dirty: draws the whole scene into the back buffer, copies it
   once to the screen, forgets the old cursor and draws the cursor on top.
5. Otherwise, if an app window or the clock is dirty: patches only those parts
   of the back buffer (the app body, the top-bar clock and any System lines not
   covered by a higher window), copies the back buffer once and redraws the
   cursor on top. Without a back buffer it falls back to a full direct redraw.
6. Otherwise, if the pointer moved, restores the old cursor area and draws the
   arrow at the new position.
7. Calls `interrupts::wait_ticks(1)`, which halts with `hlt` until the next PIT
   interrupt. The timer interrupt also runs the round-robin scheduler, so the
   ticker and counter tasks keep running while the desktop is open.

The clock patch checks z-order: a System window that is covered by a higher
window is not patched in that area, so the higher window keeps its pixels.

## Serial test hooks

These markers go to COM1 only and are not drawn on the framebuffer:

- `Desktop: opened <Kind> (window <id>)` when a new window is created by an app
  button (kinds `Terminal`, `Files`, `About`, `System`).
- `Desktop: focused <Kind> (window <id>)` when a button focuses an existing
  window.
- `Terminal> <line>` on each submitted Terminal command.
- `Terminal refused> <line>` on a refused command (`gui`, `clear`).
- `Terminal out> <line>` for each output line added to the Terminal.
- `Files: open dir <path> (<n> entries)` when a folder opens, followed by one
  `Files: item <path> folder|file <size>` line per folder or file and
  `Files: item .. parent <parent_path>` for the parent entry.
- `Files: open file <path> (<bytes> bytes)` when a file view opens.
- `Files: error <message>` when a folder or file cannot be opened.

## QEMU desktop test and screenshots

The headless test keeps the earlier four sessions (first boot, reboot
persistence, no-data-disk boot and the milestone 7 desktop session with click,
drag, close and `Esc`). The milestone 7 desktop entry marker is now
`Desktop mode: Aegis 0.8 - Eighth Light (Esc returns to shell)`. All earlier
desktop checks still pass: palette, cursor at the centre, click-to-front,
dragging System and closing About.

A fifth session runs with a fresh 2 MiB data disk and checks the apps:

1. Boots to the shell, types `gui` and waits for the desktop marker.
2. Moves the mouse to the Terminal button at `(346, 30)` and clicks. Waits for
   `Desktop: opened Terminal (window 3)`.
3. Clicks into the Terminal body, types commands and waits for the Terminal
   hooks:
   - `echo hello terminal` -> `Terminal out> hello terminal`;
   - `write /app.txt hello aegis files` -> wrote line naming `/app.txt`;
   - `cat /app.txt` -> `Terminal out> hello aegis files`;
   - `mkdir /docs` and `write /docs/note.txt file in docs`;
   - `ls` -> directory listing with `app.txt` and `docs`;
   - `clear` and `gui` -> `Terminal refused>` hooks and messages inside the
     Terminal.
   It takes screendumps and checks that the Terminal body pixels changed and
   the palette is still drawn.
4. Moves the mouse to the Files button at `(446, 30)` and clicks. Waits for
   `Desktop: opened Files (window 4)` and checks the Files hooks and a
   screendump (the Files window shows the files created in the Terminal).
5. Clicks the `docs` folder row and then the `note.txt` row in the Files list.
   Waits for `Files: open dir /docs` and `Files: open file /docs/note.txt` and
   checks screendumps for the changed list and viewer.
6. Saves a screenshot with both apps open as `build/desktop8.png` by default
   (`--screenshot8 PATH` changes the path). The milestone 7 screenshot
   `build/desktop.png` is still saved by the fourth session.
7. Presses `Esc`, waits for `Desktop closed. Returning to shell.` and the
   shell prompt, then types `echo apps returned` and checks the shell output.

The final test results and counts are recorded in `README.md`.

## How to run by hand

From the repository root:

```sh
./run.sh
```

At the `aegis>` prompt type `gui`. Click **Terminal** in the top bar, click
inside the Terminal window, and type commands such as `ls`, `write /app.txt
hello`, `cat /app.txt` and `mkdir /docs`. Use the Up/Down arrows and
PageUp/PageDown to scroll the Terminal. Try `clear` and `gui` to see the
refusal messages.

Click **Files** in the top bar. Click a folder to enter it, click `..` to go up,
and click a file to read it. Use the arrow keys to scroll the file view and
click **Back** to return to the list. Click a window to focus it; keys go to
the focused Terminal or Files window. Drag windows by their title bars, close
them with the close button, and press `Esc` to leave the desktop and return to
the text shell.

## How to test

```sh
cargo build --release --offline
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1 make test
./run.sh uefi -display none
```

- `cargo test -p kernel --lib --offline` runs the host unit tests. New tests
  cover Terminal input line editing and scrollback, wrapping, scrolling,
  cursor position, output capture helpers and refused commands; Files
  navigation, the `..` entry, the file viewer, empty files, 16 KiB truncation
  and errors with recovery; desktop app buttons, open-or-focus, focus and new
  window kinds; and keyboard arrow and PageUp/PageDown decoding.
- `cargo test -p aegis --test heap_alloc --offline` runs the heap integration
  test.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.
- The desktop screenshots from the test are `build/desktop.png` and
  `build/desktop8.png` (local build artifacts, ignored by Git). Use
  `--screenshot PATH` and `--screenshot8 PATH` to change the paths.

## What is unverified

The automated checks do not cover these items:

- Real hardware, a physical mouse and keyboard, real graphics hardware or a
  physical display. The tests use QEMU's emulated PS/2 mouse and keyboard and
  QEMU's 1280x720 BGR framebuffer with `-display none`.
- Framebuffer resolutions other than 1280x720 in QEMU. The graphics layer and
  desktop have host tests for clipping, pitch, formats and small resolutions,
  but the QEMU app test checks only 1280x720.
- Framebuffer formats other than QEMU's 32-bit BGR layout. Other layouts are
  host-tested, but not tested in QEMU.
- A boot with no framebuffer or a framebuffer the GUI cannot use. `gui` prints
  an error and returns to the shell in code, but this path is not part of the
  QEMU test.
- Real mouse movement under a visible QEMU window and KVM acceleration. The
  test injects movement and buttons through the QEMU monitor.
- A machine with no mouse in the desktop. The desktop still runs, but only
  `Esc` and keyboard input work. The QEMU desktop sessions have a mouse.
- Keyboard layouts other than US scancode set 1, and keys beyond printable
  ASCII, Backspace, Enter, `Esc`, arrows and PageUp/PageDown. There is no Tab
  focus, no keyboard shortcuts other than `Esc`, and no modifier-key use in the
  desktop apps.
- Mouse buttons other than the left button in the desktop, the mouse wheel,
  and click-drag inside the Terminal (text selection) or Files (no drag to
  scroll).
- Long-running Terminal sessions: the scrollback is capped at 500 lines and
  tested at that limit on the host, but the QEMU test types a small number of
  short commands. Very long command output, output with control characters,
  and output that is not UTF-8 are not covered in QEMU.
- Running every shell command inside the Terminal. The QEMU test uses `echo`,
  `write`, `cat`, `mkdir`, `ls`, `clear` and `gui`. Commands that use the
  serial port, user programs or disk sync inside the Terminal are not covered
  by QEMU checks, and user fault messages from `run` may use the console path.
- The `gui` and `clear` refusal messages are checked from the serial hooks and
  screendump changes; the exact pixel positions of every character are not
  tested.
- Files edge cases in QEMU: empty files, files over 16 KiB, binary files,
  removed folders and bad paths are host-tested (and the viewer notice logic is
  shared), but the QEMU session only opens normal folders and a short text
  file. Very long file names, deep paths and many files are not scrolled in
  QEMU.
- A heap too small for the back buffer. The direct-draw fallback is implemented
  but not forced in a test.
- Windows dragged partly off screen in QEMU. The desktop clamps dragged windows
  inside the screen below the top bar, and clipping for small resolutions is
  host-tested; the QEMU session uses the default layout.
- Performance on slow hardware, screen tearing if the scene copy is not atomic
  from the display's point of view, and long-running desktop, drag or typing
  stress.
- Window resize, minimise, maximise, many windows per app, tabs, a taskbar or
  dock, a toolkit, a text editor, ANSI terminal colours or cursor movement,
  file editing in the Files app, and window persistence across a reboot. These
  belong to later M8, M9 and M10 work.
- UEFI app interaction beyond booting with a data disk attached. The scripted
  desktop test uses the BIOS image.
- SMP and concurrent access to the framebuffer, console capture or GUI state.

## Files changed or added in round 8

New files:

- `kernel/src/terminal.rs`
- `kernel/src/files_app.rs`
- `docs/ROUND8.md`

Changed files:

- `kernel/src/desktop.rs`
- `kernel/src/gui.rs`
- `kernel/src/console.rs`
- `kernel/src/main.rs`
- `kernel/src/keyboard.rs`
- `kernel/src/gfx.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next roadmap item is M9: a full graphical terminal with ANSI handling and a
code editor, followed by the remaining window manager and toolkit work, the
remaining driver work, networking with privacy defaults, and the privacy tools
including encryption. See `docs/ROADMAP.md`.
