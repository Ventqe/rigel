# Aegis Round 7: Graphics Layer and First Desktop

This document describes milestone 7 of Aegis OS, version **0.7 "Seventh
Light"**. It builds on milestone 6 "Sixth Light" (Aegis 0.6). Milestone 7 adds
a small graphics layer, a mouse cursor sprite and the first graphical desktop,
drawn on the framebuffer and driven by the mouse. The desktop code is separate
from the text shell.

## What changed

- Added a graphics layer in `kernel/src/gfx.rs` over the existing 32-bit
  framebuffer. It respects the pitch, works at any resolution and clips every
  draw to the screen.
- Added pixel, filled rectangle, rectangle outline, clipped line and text
  drawing. Text uses the existing Noto Sans Mono font at scale 1 for body text
  and scale 2 for titles.
- Added a back buffer when heap memory allows. The scene is drawn into the back
  buffer and copied to the screen once per frame. If the allocation fails, the
  desktop draws directly to the framebuffer.
- Added a 12x19 white arrow cursor with a dark outline. The cursor overlay saves
  the pixels under it, restores them when the cursor moves and draws the arrow
  again at the new position. It is drawn last, so it sits above all windows.
- Added a pure desktop model in `kernel/src/desktop.rs` with windows, hit
  testing, z-order, dragging and closing.
- Added the `gui` shell command and the desktop runtime in `kernel/src/gui.rs`.
  The runtime is separate from the text shell and console.
- Added a clean dark desktop with one calm teal accent: a top bar with the Aegis
  name and version, a PIT-driven uptime clock and the `Esc` / `Shell` exit hint;
  an **About** window; and a **System** window with live ticks, task count,
  kernel heap used and disk status.
- Windows have a title bar, border and close button. Click a window to bring it
  to the front, drag it by the title bar, or close it with the close button.
- Added the `Esc` key to leave the desktop. The console now keeps a grid of the
  visible shell cells (character and colour) so it can redraw the shell screen
  fully after the desktop closes. The shell prompt returns and earlier text is
  still there.
- Added a desktop loop that processes mouse and keyboard events, redraws only
  on change and halts between interrupts with the PIT wait instead of
  busy-spinning. The ticker and counter tasks keep running.
- Updated the version to `Aegis 0.7 - Seventh Light`.
- Extended the host unit tests and the headless QEMU serial test. The QEMU test
  now has a desktop session that checks pixels from screendumps and saves a
  local desktop screenshot.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All earlier commands still work: `help`, `clear`, `about`, `mem`, `memtest`,
`heap`, `vmm`, `tasks`, `ls`, `cat`, `write`, `echo ... >> ...`, `mkdir`,
`rmdir`, `rm`, `tree`, `df`, `devices`, `pci`, `mouse`, `disk`, `sync`,
`format`, `run`, `ticks`, `privacy`, `echo` and `version`.

## Graphics layer (`gfx.rs`)

`kernel/src/gfx.rs` is pure and host-testable. It does not know about windows
or the desktop.

### Surface

A `Surface` wraps a mutable byte buffer with:

- width and height in pixels;
- stride (pitch) in bytes, which can be larger than `width * bytes_per_pixel`;
- bytes per pixel (the GUI targets 32-bit pixels; 3-byte pixels also work);
- pixel format: `Rgb`, `Bgr` or `Luma`.

The buffer is always addressed through the stride, so rows with padding work.
Every draw clips to the screen bounds. Coordinates outside the screen are
ignored safely. A `Rect` has signed coordinates and a width and height, with
helpers to check containment, compute the right and bottom edges, inset and
intersect.

Operations:

- `put_pixel` and `get_pixel` (screen-clipped access);
- `clear` and `fill_rect` (clipped filled rectangle). For the common layouts
  `fill_rect` writes four 24-bit pixels at a time as three 32-bit stores (or
  one 32-bit store per 4-byte pixel), and body text uses a direct byte path,
  so the full scene stays responsive under QEMU's software emulation;
- `stroke_rect` (one-pixel outline inside the rectangle bounds);
- `line` (Bresenham line). The segment is clipped to the screen before
  drawing, so very large or far offscreen coordinates do not spin or hang;
- `draw_text` and `draw_text_clipped`: transparent, anti-aliased text using the
  existing Noto Sans Mono 16 px glyphs. Scale 1 is body text; scale 2 is the
  larger title text. Glyph pixels are blended over the pixels already on the
  surface, so text works on any background colour. Text is clipped to the
  screen or to the given clip rectangle;
- `text_width` and `text_height` helpers for laying out text;
- `copy_from`: copies a source surface into a destination surface row by row,
  respecting both strides. The GUI uses it to copy the back buffer to the
  framebuffer once per frame.

### Back buffer

At 1280x720 with a 32-bit framebuffer, a full back buffer is about 3.7 MB. The
kernel heap is 8 MiB, so the GUI allocates the back buffer with fallible
`Vec::try_reserve_exact`. If the allocation succeeds, every scene redraw goes
into the back buffer and is copied to the screen once. If the allocation fails,
the GUI draws the scene directly into the framebuffer and still uses the cursor
overlay. The back buffer lives only while the desktop is open and is freed when
the desktop closes.

### Cursor overlay

The cursor sprite is a 12x19 arrow. Its fill is pure white (`0xffffff`) and its
outline is dark (`0x0b0f14`). `CursorOverlay` keeps:

- the screen rectangle and pixels it saved under the last draw;
- the current cursor position.

`draw` saves the pixels under the sprite rectangle (clipped to the screen), then
draws the outline and fill pixels. `restore` writes the saved pixels back to
their old positions. When the whole scene is copied to the screen, the overlay
forgets the saved pixels and draws the arrow again on top of the new frame.
Moving the cursor with no scene change only restores the old area and draws at
the new position.

## Desktop model (`desktop.rs`)

`kernel/src/desktop.rs` is pure and host-testable. It holds the windows in
bottom-to-top order and the drag state.

- `WindowKind::About` and `WindowKind::System`.
- A window has an id, a kind, a rectangle, a title, and a close button. The
  close button is 24x24 with a 10 px margin at the top-right of the title bar.
- The title bar is 44 px high. The desktop top bar is 60 px high.
- At 1280x720 the initial layout is:
  - **About**, id 1, `(130, 130)`, `460x260`, bottom;
  - **System**, id 2, `(540, 220)`, `480x300`, top.
- On other resolutions the window sizes and positions are clamped inside the
  screen below the top bar.

`hit_test(x, y)` checks windows from the topmost down. For each window it checks
the close button first, then the title bar, then the body. It returns
`Close(id)`, `TitleBar(id)` or `Body(id)`.

Pointer actions:

- `pointer_down(x, y)`:
  - close button: close the window and clear the drag;
  - title bar: bring the window to the front and start a drag with the pointer
    offset inside the title bar;
  - body: bring the window to the front;
  - empty desktop: clear the drag.
- `pointer_move(x, y)`: if dragging, move the window so the pointer keeps its
  title-bar offset. The window is clamped inside the screen and below the top
  bar.
- `pointer_up()`: end the drag.
- `bring_to_front(id)`: move the window to the top of the order if it is not
  already there.
- `close(id)`: remove the window and clear a drag on it.

Host unit tests cover hit testing (close, title, body, outside, topmost first),
click-to-front z-order, dragging by the title bar, drag clamping, closing a
window and closing the topmost window.

## GUI runtime (`gui.rs`)

`kernel/src/gui.rs` is separate from the text shell. The shell parser adds
`Command::Gui`; `main.rs` calls `gui::run()`. The GUI draws with `gfx.rs` and
mutates the model in `desktop.rs`.

### Entering and leaving

- On entry the GUI writes
  `Desktop mode: Aegis 0.7 - Seventh Light (Esc returns to shell)` to serial.
  The GUI does not use the console text writer while it owns the screen.
- It takes a framebuffer view from the console (pointer, length, width, height,
  stride, bytes per pixel and format), creates the desktop, tries to allocate a
  back buffer, and renders the first frame.
- `Esc` is scancode set 1 code `0x01`. The keyboard decoder now returns
  `KEY_ESCAPE` (`0x1b`) for it. The shell ignores this byte; the GUI checks the
  key queue for it.
- On exit the GUI writes `Desktop closed. Returning to shell.` to serial,
  asks the console to redraw the shell from its cell grid, and returns. The
  shell prints the prompt again. The header, earlier shell text and cursor are
  restored.

### Event loop and redraw rules

The loop runs on the shell task. On each pass it:

1. Reads keys from the keyboard queue. If it sees `KEY_ESCAPE`, it exits.
2. Reads the mouse snapshot from the mouse driver: cursor position, button
   state, and latched left-button press and release counters with the cursor
   position at each edge. The driver increments these counters in the IRQ12
   handler, so a press and release that both arrive between two loop passes
   (a quick QEMU monitor click) are still seen.
3. Compares the edge counters with the previous pass:
   - new press(es): `pointer_down(press_x, press_y)`;
   - while a drag is active: `pointer_move` to the current cursor position if
     the button is still held, or to the release position if it was released;
   - new release(s): `pointer_up()`.
4. Marks the scene dirty when the desktop changed (focus, drag, close).
5. If the scene is dirty, draws the whole scene (background, top bar, windows
   bottom to top) into the back buffer (or directly to the screen), copies the
   back buffer to the screen once, forgets the old cursor saved pixels, and
   draws the cursor sprite at the current position.
6. Otherwise, when the clock update bucket changed (about every 10 ticks, so
   10 times a second at 100 Hz), repaints only the top-bar clock and the
   System window value lines in the back buffer, copies it to the screen once,
   and redraws the cursor on top. Without a back buffer this step falls back to
   a full direct redraw.
7. Otherwise, if only the cursor moved, restores the old cursor pixels and
   draws the arrow at the new position.
8. Calls the PIT wait (`hlt` until the next timer tick). This means the loop
   does not busy-spin. The timer interrupt also runs the round-robin scheduler,
   so the ticker and counter tasks keep running while the desktop is open.

The desktop reads `interrupts::ticks()`, `tasks::snapshot().count`,
`kheap::stats().used_bytes`, the `disk` driver status from the driver registry
and whether the ATA data disk is present. The System window shows these values.
The top bar shows the uptime clock derived from PIT ticks.

## Visual design

| Element | Colour |
| --- | --- |
| Desktop background | `0x0e141b` |
| Top bar | `0x121b26` |
| Accent (teal) | `0x5eead4` |
| Window body | `0x17212b` |
| Title bar | `0x22303d` |
| Window border | `0x2f3f4f` |
| Window shadow | `0x070b10` |
| Main text | `0xe6edf3` |
| Dim text | `0x93a4b5` |
| Close button fill | `0xb45454` (dark X) |
| Cursor arrow fill | `0xffffff` |
| Cursor arrow outline | `0x0b0f14` |

The look is a dark, modern desktop with one calm teal accent. It does not use a
retro terminal style.

**Top bar.** A teal accent line sits under a dark top bar. On the left are the
AEGIS wordmark in the accent colour and the version text
`0.7 - Seventh Light`. On the right are the PIT uptime clock and the
`Esc` / `Shell` exit hint. The hint is always visible while the desktop is open.

**About window.** Title bar with the larger text scale and a close button. The
body shows the Aegis name, `Aegis 0.7 - Seventh Light`,
`Mark Sikorski (Ventqe)`, `MIT licence` and a short privacy tagline.

**System window.** Title bar with the larger text scale and a close button. The
body shows labeled live values: timer ticks and uptime, task count, kernel heap
bytes used, and ATA disk status (the `disk` driver status and whether the data
disk is present).

**Windows.** Each window draws a dark shadow offset behind it, a filled body, a
one-pixel border, a title bar and a close button with an X. Text is drawn with
the existing font; window titles and top-bar branding use scale 2.

## Keyboard `Esc`

`kernel/src/keyboard.rs` adds `KEY_ESCAPE = 0x1b`. Pressing scancode `0x01`
returns it; releasing it returns nothing. The shell line editor ignores
non-printable bytes other than Enter and Backspace, so `Esc` does not change
shell input. The desktop loop consumes it to leave the desktop. The host
keyboard test checks the new key.

## QEMU desktop test and screenshot

The headless test now runs a fourth QEMU session with a fresh 2 MiB data disk:

1. Boots to the shell and types `gui`.
2. Waits for the serial marker
   `Desktop mode: Aegis 0.7 - Seventh Light (Esc returns to shell)`.
3. Takes a screendump through the QEMU monitor (PPM) and checks pixels:
   - the desktop background, top-bar, window body, title bar, accent and close
     button colours are present;
   - the white cursor arrow is at the screen centre `(640, 360)`.
4. Moves the mouse to `(300, 250)`, which is inside the About window, and
   clicks the left button. About comes to the front. The test checks the
   overlap pixel `(560, 242)` changes from System's title-bar colour to About's
   body colour, and the white cursor is now at `(300, 250)`.
5. Moves the mouse to `(700, 242)`, on the now-visible System title bar. Presses
   the left button, moves by `(+100, +70)` while held to `(800, 312)`, then
   releases. System moves from `(540, 220)` to `(640, 290)`. The test checks:
   - the old System title-bar pixel `(800, 242)` becomes the desktop background
     colour;
   - the new System title-bar pixel `(800, 312)` becomes the title-bar colour;
   - the white cursor arrow moved to `(800, 312)`.
6. Moves to About's close button at `(568, 152)` and clicks it. The test checks
   the old About title-bar pixel `(300, 150)` becomes the desktop background
   colour, and the white cursor is at `(568, 152)`.
7. Sends `Esc` (`sendkey esc` in QEMU) and waits for
   `Desktop closed. Returning to shell.` and the shell prompt. Types
   `echo gui returned` and checks the output.
8. Saves the dragged desktop screendump as `build/desktop.png` by default. Use
   `--screenshot PATH` to save it elsewhere.

The earlier QEMU sessions still run: first boot with a fresh data disk and all
milestone 2 to 6 checks, reboot with the same data disk for persistence and
format, and boot with no data disk.

## How to run by hand

From the repository root:

```sh
./run.sh
```

At the `aegis>` prompt type `gui`. Move the mouse inside the QEMU window and
click inside the window first so QEMU captures the pointer. Click About or
System to bring it to the front. Drag a window by its title bar. Click the
close button at the top-right of a title bar to close a window. Press `Esc` to
leave the desktop and return to the shell. The shell screen and earlier text
are restored. To release the mouse from QEMU, press `Ctrl+Alt+G` or the host
shortcut.

The data disk is attached as before; `sync` and `format` still work in the
shell. The desktop itself does not save anything.

## How to test

```sh
cargo build --release --offline
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1 make test
./run.sh uefi -display none
```

- `cargo test -p kernel --lib --offline` runs the host unit tests. New tests
  cover graphics clipping and pitch/format handling, cursor save and restore,
  back-buffer copying, desktop hit testing, z-order, dragging and closing,
  the `Esc` key, and shell parsing of `gui`.
- `cargo test -p aegis --test heap_alloc --offline` runs the heap integration
  test.
- `./scripts/qemu_test.sh` boots the BIOS image headless and runs all four QEMU
  sessions, including the desktop pixel checks and screenshot.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.
- The desktop screenshot from the test is `build/desktop.png` (ignored by Git).
  Use `--screenshot PATH` to change the path.

The final milestone 7 test results are recorded in `README.md`.

## What is unverified

The automated checks do not cover these items:

- Real hardware, a physical mouse and keyboard, real graphics hardware or a
  physical display. The tests use QEMU's emulated PS/2 mouse and keyboard and
  QEMU's 1280x720 BGR framebuffer with `-display none`.
- Framebuffer resolutions other than 1280x720 in QEMU. The graphics layer has
  host tests for clipping, pitch and formats, and the desktop clamps windows on
  other resolutions, but the QEMU desktop test checks only 1280x720.
- Framebuffer formats other than QEMU's 32-bit BGR layout. The layer supports
  RGB, BGR and Luma host-tested surfaces, and the GUI targets a 32-bit
  framebuffer, but other pixel layouts and hardware framebuffers are not tested
  in QEMU.
- A boot with no framebuffer or a framebuffer the GUI cannot use. `gui` prints
  an error and returns to the shell in code, but this path is not part of the
  QEMU test.
- Real mouse movement under a visible QEMU window and KVM acceleration. The
  test injects movement and buttons through the QEMU monitor.
- A machine with no mouse in the desktop. The desktop still runs, but only
  `Esc` works. The QEMU desktop session has a mouse.
- Keyboard input inside the desktop other than `Esc`. There is no text input,
  Tab focus, arrow-key navigation or keyboard shortcuts.
- Mouse buttons other than the left button in the desktop, and the mouse wheel.
- Window overlap edge cases beyond the two fixed windows, dragging outside the
  screen, and windows larger than the screen. The clamping and hit-test rules
  are host-tested; the QEMU test uses the default layout.
- A heap too small for the back buffer. The direct-draw fallback is implemented
  but not forced in a test. The back buffer allocation is about 3.7 MB at
  1280x720 on the fixed 8 MiB kernel heap.
- Performance on slow hardware, screen tearing if the scene copy is not atomic
  from the display's point of view, and long-running desktop or drag stress.
- Window resize, minimise, maximise, many windows, a taskbar or dock, a toolkit,
  applications inside the desktop, a graphical terminal or editor, a file
  manager, window persistence across a reboot and damage tracking. These belong
  to later M8, M9 and M10 work.
- UEFI desktop interaction beyond booting with the data disk attached. The
  scripted desktop test uses the BIOS image.
- SMP and concurrent access to the framebuffer or GUI state.

## Files changed or added in round 7

New files:

- `kernel/src/gfx.rs`
- `kernel/src/desktop.rs`
- `kernel/src/gui.rs`
- `docs/ROUND7.md`

Changed files:

- `kernel/src/lib.rs`
- `kernel/src/console.rs`
- `kernel/src/keyboard.rs`
- `kernel/src/shell.rs`
- `kernel/src/main.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next roadmap item is M3: scheduling upgrades and process objects, followed
by the remaining driver work (input class, display driver class, and more
drivers), networking with privacy defaults, the rest of the window manager and
toolkit, the graphical code editor and terminal, and the privacy tools
including encryption. See `docs/ROADMAP.md`.
