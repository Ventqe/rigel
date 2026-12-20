# Milestone 20 - Real Terminal: a VT/xterm-compatible terminal in the Rigel desktop

Rigel 0.20 "Real Terminal" replaces the old line-oriented Terminal view with a
real terminal emulator written in Rust. The desktop Terminal now keeps a full
cell grid, parses VT/xterm escape sequences and renders colours and attributes
with the existing pixel font, so full-screen programs run properly on the live
and installed Arch system: **vim**, **htop**, **less**, **fzf**, **tmux**, and
the **Claude Code** and **Codex** terminal interfaces.

The disk installer, encrypted home, normal login and privacy defaults from
0.19 are unchanged. Networking still starts OFF at boot, and the disk guard
still only touches the installer-chosen whole disk inside the guest.

Tagline: **a private OS for people who code.**

## What changed

### Terminal emulator core (`linux/desktop/src/vt.rs`)

- New dependency-free VT/xterm parser and screen model. No new crates, no web
  view, no JavaScript and no GPU; it is plain Rust in the existing static musl
  desktop binary.
- **Screen model:** a grid of cells (character, one combining mark, width,
  foreground/background colour, bold, dim, italic, underline, reverse and
  hyperlink id), independent primary and alternate buffers, cursor with
  saved-cursor slots, scroll region, tab stops, autowrap with pending-wrap,
  a 2000-line scrollback buffer for the primary screen, a current SGR state,
  a window title, a hyperlink table, modes (bracketed paste, mouse, cursor
  visibility, cursor shape, application cursor keys, insert mode, autowrap)
  and pending replies for the pty.
- **Cursor and editing:** CUP, CUU, CUD, CUF, CUB, CNL, CPL, CHA, VPA, HVP,
  save/restore cursor (`ESC 7`/`ESC 8`, CSI `s`/`u`, ?1048), CR, LF/VT/FF,
  backspace, tab, reverse index, ED (clear from/to/all and clear scrollback),
  EL, ECH, ICH, DCH, IL and DL, SU/SD and DECSTBM scroll regions, repeat
  character and default tab stops.
- **Printing and wrapping:** autowrap with a pending-wrap flag (the cursor
  stays in the last column until the next printable character), manual wrap
  and carriage-return cancellation, insert mode, wide cells for CJK, Hangul
  and common emoji ranges, and one combining mark attached to the previous
  base cell. Zero-width and continuation cells are never printed twice.
- **Colours and attributes:** SGR reset; bold (1), dim (2), italic (3),
  underline (4), reverse (7); bold/dim off (22), italic off (23), underline
  off (24), reverse off (27); indexed 30-37/40-47, bright 90-97/100-107;
  xterm 256-colour `38;5;n` / `48;5;n`; 24-bit truecolor `38;2;r;g;b` /
  `48;2;r;g;b`; default foreground/background 39/49. SGR 21 and 4:x map to
  underline, and 58/59 underline colour is consumed and ignored.
- **Screens and modes:** primary/alternate screen 47, 1047, 1048 and 1049
  (1049 saves the cursor, clears the alternate screen and restores on exit),
  cursor show/hide (?25), DECSCUSR block/underline/bar shapes, application
  cursor keys (?1), autowrap (?7), bracketed paste (?2004), mouse reporting
  (?1000 click, ?1002 drag, ?1003 any motion) with X10 and SGR (?1006)
  encoding, and cursor position/status/device-attribute replies for DSR/DA.
- **OSC:** OSC 0 and 2 set the window title. OSC 8 sets/clears a hyperlink
  attached to cells (shown with underline; links are stored for later click
  support but are not clickable in 0.20). Other OSC, DCS, PM, APC, SOS and
  unknown escape sequences are consumed and ignored safely.
- **Resize and scrollback:** `resize(cols, rows)` updates both buffers, clamps
  the cursor and scroll region and keeps content in place. Wrapped lines do
  not reflow. Scrollback keeps the last 2000 primary-screen lines; the
  active alternate screen has no scrollback. `dump_text`, `display_row` and
  `copied_text` expose the visible grid for the renderer, test hooks and
  copy selection.

### Terminal UI, input and rendering (`linux/desktop/src/app.rs`, `pty.rs`, `gfx.rs`)

- **Grid and font:** a fixed 10x18 cell grid drawn with the existing Noto
  Sans Mono Bitmap pixel font (same `noto-sans-mono-bitmap` crate, with its
  Latin-1, Latin Extended-A and punctuation ranges enabled). The Terminal
  body uses the graphite background, themed ANSI 16-colour palette, xterm
  256-colour cube/grayscale and truecolor. A crisp block cursor, or
  underline/bar cursor when the program selects one, is drawn at the real
  cursor cell; it is hidden when the program hides it.
- **Attributes:** bold is drawn with a one-pixel double strike, dim reduces
  the foreground intensity, underline draws a line under the glyph, reverse
  swaps foreground and background, and italic uses a simple slant. Box-drawing
  and block elements (U+2500-U+259F) are drawn with simple line and block
  fallbacks because the bitmap font does not cover them; unsupported glyphs
  fall back to a safe placeholder.
- **No flicker:** the desktop already draws every frame into an in-memory
  canvas and copies the finished frame to the framebuffer once. The Terminal
  fills each cell background, draws glyphs and attributes and then the cursor
  inside that one canvas pass.
- **Raw input:** the pty master stays a real pty. The desktop sends raw bytes
  for printable characters and controls, including Ctrl+C, Ctrl+D, Ctrl+Z,
  Ctrl+L, Ctrl+R and all Ctrl+letter codes; Enter, Backspace, Tab,
  Shift+Tab, Escape, arrows (normal or application cursor mode), Home, End,
  PgUp, PgDn, Insert, Delete and function keys. Existing bash command
  history, pipes, redirection and the startup shell path are unchanged.
- **Scrollback keys:** on the primary screen PgUp/PgDn scroll the local
  scrollback when no program has enabled mouse reporting; Shift+PgUp/PgDn
  always scroll the local scrollback. On the alternate screen or while mouse
  reporting is active, plain PgUp/PgDn are sent to the running program so
  `less`, `fzf`, vim and tmux page correctly.
- **Copy and paste:** dragging with the left mouse button in the Terminal grid
  selects text; Ctrl+Shift+C (or the **Copy** button in the Terminal title
  bar) copies the selection to an internal desktop clipboard. Ctrl+Shift+V,
  Shift+Insert (or the **Paste** button) pastes it into the pty. If the
  running program enabled bracketed paste, the pasted text is wrapped in
  `ESC[200~` and `ESC[201~`; otherwise it is sent as plain bytes. Selection is
  cleared when the screen is resized or the window changes.
- **Mouse reporting:** when a program enables ?1000/?1002/?1003, left, middle
  and right press/release, drag motion in ?1002/?1003 mode and wheel up/down
  over the grid are sent in X10 or SGR encoding. Otherwise the wheel scrolls
  local history and the left button drags a selection. Focus events and
  extended modifier encodings are not implemented.
- **Window resize:** a drag grip in the bottom-right corner of the Terminal
  window resizes that window. Each change recalculates columns and rows from
  the window body, resizes the VT grid and calls `TIOCSWINSZ` on the pty so the
  running program receives SIGWINCH and redraws to the new size. The pty
  window size is also kept in sync when the window opens and moves.
- **Test hooks:** the existing `/tmp/rigel-terminal-dump.request` hook now
  writes the visible screen grid (trailing spaces trimmed) from the VT model.
  A new `/tmp/rigel-terminal-state.request` hook writes key=value state
  (columns, rows, alternate screen, title, bracketed paste, mouse mode, SGR
  mouse, cursor visibility and shape, scroll offset/backlog and the current
  clipboard text, capped at 200 characters) for the QEMU tests. Both hooks are
  plain files under `/tmp` and contain no secrets.

### Live ISO packages and versioning

- `arch/packages.x86_64` adds **vim**, **htop**, **fzf** and **tmux** to the
  live image; `nano` and `less` were already included. `vim` is the real vim
  package (not `vi` only), and htop/fzf/tmux run against the existing
  `xterm-256color` pty environment.
- Version **0.20 "Real Terminal"** in `/etc/os-release`, top bar, boot menus,
  issue/motd, home files, package comments, installer/setup version gates and
  ISO names (`rigel-arch-0.20-x86_64.iso` copied to `build/rigel-arch.iso`).
  The setup wizard accepts 0.18, 0.19 and 0.20; the installer accepts 0.19 and
  0.20. Alpine 0.16 and the prototype stay untouched.
- No changes to the disk installer helper, the disk guard, the PAM home
  unlock, boot configuration or network defaults.

## Keyboard, mouse and paste summary

| Action | Input |
| --- | --- |
| Normal and control input | Printable keys, Enter, Backspace, Tab, Escape, Ctrl+letter codes (including Ctrl+C/D/Z/L/R) |
| Cursor and editing keys | Arrows (normal/application mode), Home, End, PgUp, PgDn, Insert, Delete, Shift+Tab, F1-F4 |
| Scroll local history | PgUp/PgDn on the primary screen with no mouse mode; Shift+PgUp/Shift+PgDn always |
| Select | Left-button drag in the Terminal grid |
| Copy | Ctrl+Shift+C or Terminal title-bar **Copy** |
| Paste | Ctrl+Shift+V, Shift+Insert or title-bar **Paste**; bracketed when ?2004 is on |
| Program mouse | Clicks, drag and wheel when the program enabled ?1000/?1002/?1003; SGR when ?1006 is on |
| Resize | Drag the bottom-right grip of the Terminal window |

The clipboard is internal to the desktop. There is no X11/Wayland server in
Rigel 0.20 and no OSC 52 support, so Terminal copy/paste does not share a
system clipboard with other machines or applications.

## Tests and verification

### Commands

```sh
# VT parser and screen-model unit tests (host, no QEMU)
cargo test --manifest-path linux/desktop/Cargo.toml

# build the desktop and live ISO
./scripts/build_desktop.sh
./scripts/build_arch_iso.sh

# live Arch ISO QEMU test (SeaBIOS + UEFI/OVMF, includes real Terminal programs)
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh

# installer + two disk-only boots under BIOS and UEFI
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh

# preserved paths
./scripts/linux_test.sh      # Alpine 0.16
make test                    # own-kernel prototype
```

### Unit tests

The `#[cfg(test)]` module in `linux/desktop/src/vt.rs` covers:

- cursor movement and addressing (CUP/CUU/CUD/CUF/CUB/CHA/VPA/CNL/CPL), bounds
  and save/restore;
- erase (ED/EL/ECH), insert/delete characters and lines, scroll regions and
  SU/SD, primary and alternate screens 47/1047/1049;
- SGR reset, bold/dim/italic/underline/reverse on and off, ANSI 0-15,
  indexed 38;5/48;5, 24-bit truecolor 38;2/48;2 and defaults;
- CR/LF/BS/TAB, pending-wrap autowrap, wide characters and continuation
  cells, one combining mark, insert mode and tab stops;
- resize (grow and shrink, content kept, cursor/scroll region clamped);
- scrollback limit, scrolling and `dump_text`/`copied_text`;
- bracketed paste wrapping and plain paste, mouse X10/SGR sequences for click,
  release, wheel and SGR mode, OSC 0/2 title, OSC 8 hyperlink storage and
  hiding, cursor show/hide and DECSCUSR styles, and DSR/DA replies.

**Result:** `cargo test --offline --manifest-path linux/desktop/Cargo.toml`
passes with exit 0: **28 passed; 0 failed** (all 28 are the VT parser and
screen-model tests in `vt.rs`).

### Live ISO QEMU test (0.20)

`tests/arch_qemu_test.py` keeps all previous live checks and adds real Terminal
checks run inside the desktop as live user `rigel`, driven by QEMU monitor key
and mouse events and the two `/tmp` test hooks:

1. **vim:** opens a new file in the Terminal, enters insert mode, types two
   lines, leaves insert mode, writes and quits with `:wq`, then runs `cat` on
   the file and checks the saved text appeared in the Terminal. A screenshot
   is taken while vim is open (`build/rigel-terminal-vim.png`).
2. **htop:** starts htop, checks its interface in the Terminal dump, takes two
   screenshots to confirm live redraw (pixels change while htop runs), takes
   the htop screenshot (`build/rigel-terminal-htop.png`), and quits with `q`
   back to the shell.
3. **less:** opens a 200-line file, checks the first page, pages down, checks
   later lines appear and quits with `q`.
4. **fzf:** runs fzf on a piped list, checks the interface renders and
   accepts typed filter text, then exits with Escape/Ctrl+C.
5. **Colours:** prints 256-colour and 24-bit truecolor background blocks with
   marker text. The Terminal dump checks the markers and the QEMU screendump
   is scanned for the exact expected RGB pixels (indexed cube/grayscale colours
   and at least three truecolor blocks) to prove real colour output, not just
   parsed text.
6. **Agents:** runs `claude --version` and `codex --version` in the Terminal,
   then starts `claude` and `codex` far enough to render their terminal
   interfaces (Claude Code's theme choice screen and Codex's sign-in chooser),
   types `hello` into them and, if the picker ignores free text, presses Down
   to prove keyboard input reaches the TUI, checks recognizable interface text
   in the dump, captures a screenshot, and exits with a double Ctrl+C. No
   sign-in is performed and no keys, tokens or credentials are entered or
   stored. Claude Code's theme screen clears the primary screen and hides the
   cursor rather than using the alternate screen; Codex uses the alternate
   screen. The checks accept either full-screen style.
7. **Raw keys, paste, mouse, OSC, copy and resize:** checks bracketed paste
   (`?2004`) and pasted marker text, mouse reporting modes via the state hook,
   OSC title via `printf '\033]2;...\007'`, copy/paste with a marker string,
   raw Ctrl+C at a `cat` prompt, and window resize through the drag grip with
   `stty size` and the state hook agreeing on the new columns and rows.

All checks run on both SeaBIOS and UEFI/OVMF. Screenshots are saved under
`build/` and the verified vim and htop captures are committed as
`docs/assets/rigel-terminal-vim.png` and `docs/assets/rigel-terminal-htop.png`.

**Result:** the 0.20 live test passed under both SeaBIOS and UEFI/OVMF with
exit 0: **82/82 checks passed on SeaBIOS, 82/82 on UEFI, 164/164 total**
(`build/arch-test.log`).

### Installer and preserved suites

- `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh` - installer and two
  disk-only boots per mode, with version strings updated to 0.20:
  **84/84 checks passed** (42/42 BIOS, 42/42 UEFI), exit 0 (same check count
  as 0.19; no installer logic changed).
- `./scripts/linux_test.sh` - Alpine 0.16 with the shared desktop binary:
  **21/21 checks passed**, exit 0.
- `make test` - own-kernel prototype: **250/250 host unit tests passed** and
  **229 QEMU check lines passed**, exit 0.

### Screenshots and assets

- `docs/assets/rigel-terminal-vim.png` - vim editing a file in the Rigel
  Terminal on the live QEMU ISO (real XPM/PNG screendump).
- `docs/assets/rigel-terminal-htop.png` - htop running with live meters and
  process list in the Rigel Terminal on the live QEMU ISO.
- `docs/assets/rigel-installer.png`, `docs/assets/rigel-setup.png` and
  `docs/assets/rigel-desktop.png` remain in place from earlier milestones.
- Test-run captures stay under `build/` (git-ignored), including installer,
  login, installed-desktop, vim, htop and agent-interface screenshots.

### Build output

- ISO: `build/rigel-arch.iso` (0.20), built by `scripts/build_arch_iso.sh`;
  not tracked in git. Verified build: **631,582,720 bytes**, SHA-256
  `d6e38c846c5d8288add0de5d09bd7b2bf63adb12a215f17e8fc5111ca83e8374`.
- `rigel-desktop`: static-pie musl binary built by `scripts/build_desktop.sh`;
  `--selftest` reports `RIGEL_LINUX_SELFTEST_PASS`.

## Decisions made without asking

- **One 10x18 cell grid, no reflow.** The renderer and the VT share the existing
  Noto pixel font at a readable fixed cell size. Shrinking or growing the
  window keeps the top-left content and clamps the cursor instead of
  reflowing wrapped lines. This is simple, predictable and matches what most
  terminal programs redraw on SIGWINCH.
- **PgUp/PgDn split between local scrollback and the program.** Plain
  PgUp/PgDn scroll local history only on the primary screen with no mouse
  mode; on the alternate screen or with mouse reporting they are sent to the
  program. Shift+PgUp/PgDn always scroll local history. This keeps `less`,
  `fzf` and `tmux` usable while preserving shell scrollback.
- **Internal clipboard only.** Rigel has no display server, so the clipboard
  is an in-process string filled by selection or title-bar Copy and consumed
  by paste. It is not shared with external applications.
- **Basic mouse reporting only.** ?1000/?1002/?1003 with X10 and SGR ?1006
  covers htop, vim mouse mode (when enabled), fzf and tmux basics. Extra
  modifier bits, urxvt encoding, focus events and motion in click mode are
  left for later.
- **OSC 8 stored and underlined, not clickable.** Links are parsed and kept
  with cells so the renderer can show them and later click support can use
  them, but there is no URL launcher or browser in this milestone.
- **Custom font ranges, no new crates.** The existing `noto-sans-mono-bitmap`
  dependency gets its extra built-in Unicode ranges enabled; box drawing and
  block elements are drawn by small renderer fallbacks rather than adding a
  second font or crate.
- **Test hooks are plain `/tmp` files.** The visible-screen dump and key=value
  state hooks let the QEMU driver check real screen content, modes and
  clipboard length without reading process memory or adding a debug socket.
  They contain no user secrets and are removed/updated by the test driver.
- **Version gates accept 0.18-0.20 for setup and 0.19-0.20 for the installer.**
  Older versions stay untouched: Alpine 0.16 still shows neither wizard.

## Honest limits and unverified items

- **QEMU/OVMF only.** All real-application Terminal checks run on the live
  Arch ISO in QEMU under SeaBIOS and UEFI. No physical laptop, real keyboard,
  real touchpad/trackpoint wheel, KMS modesetting race or USB install pass has
  been done yet. `linux-firmware` is still not in the image; that is milestone
  21.
- **Software rendering only.** The desktop draws every frame into an
  in-memory canvas with the Noto bitmap font and copies it to `/dev/fb0` once.
  There is no GPU acceleration, DRM renderer, vsync or damage tracking.
  Full-screen redraws are smooth in QEMU with KVM but frame times on slow
  hardware and very large windows are not benchmarked.
- **No reflow.** Resizing changes the columns and rows and keeps the top-left
  of the grid; wrapped lines are not reflowed. Long lines and scrollback are
  clamped to the new width.
- **Partial Unicode.** One combining mark per base cell; ZWJ emoji sequences,
  variation selectors, flags, skin-tone modifiers and stacked combining marks
  are not full grapheme clusters. Wide cells use simple range tables for CJK,
  Hangul and common emoji. The bitmap font covers Latin, Latin-1, Latin
  Extended-A and basic punctuation; other glyphs use a fallback, and box
  drawing/block elements use simple line/block drawing. This is enough for
  vim, htop, less, fzf, tmux and agent interfaces, not for every Unicode TUI.
- **Font attributes are approximations.** Italic is a simple slant; bold is a
  double strike. There is no blinking cursor, blinking text, double underline
  or curly underline. Underline colour (SGR 58) is ignored.
- **Images and advanced protocols are not supported.** No sixel, Kitty
  graphics, iTerm2 inline images, REP graphics or OSC 52 clipboard. DCS, PM,
  APC, SOS, unknown CSI/ESC sequences and OSC commands other than title and
  hyperlink are ignored safely. OSC 8 links are underlined and stored but not
  clickable. There is no terminal search, no tabs, no splits and no shell
  integration beyond OSC title.
- **Mouse reporting is basic.** ?1000/?1002/?1003 with X10 and SGR ?1006 only;
  no focus events, no extended modifier bits, no urxvt encoding, no motion in
  click mode, no alternate-scroll emulation beyond wheel buttons 64/65. Mouse
  selection uses a simple start/end range (no word/line selection or
  rectangular blocks).
- **Clipboard is desktop-internal.** Ctrl+Shift+C/V and Shift+Insert work
  inside the Rigel desktop only; there is no X11/Wayland system clipboard.
  Selecting text and pressing Copy with no selection copies nothing.
- **Nested programs are only basically tested.** tmux runs in the Terminal,
  but deep tmux/screen nesting, truecolor passthrough, clipboard passthrough
  and unusual terminfo capabilities are not exhaustively exercised. The pty
  advertises `TERM=xterm-256color`; the installed system must have matching
  ncurses terminfo (it ships with the Arch base and vim/ncurses).
- **Agent interfaces are verified only up to sign-in.** The QEMU test starts
  `claude` and `codex`, types into their onboarding/sign-in screens, captures
  the screen and exits. It does not sign in, create accounts, enter API keys
  or test an authenticated agent session. Both agents still download from npm
  during live setup when networking is enabled.
- **No authenticated/encrypted session changes.** 0.19 limits still apply:
  root unencrypted, home LUKS2 tied to the login password with no recovery
  key, Secure Boot not signed, no Windows dual-boot shrinking, no GUI login or
  lock screen, no external security review. Agent sign-in and any data those
  agents send are outside Rigel's control and privacy default once the person
  turns networking on and runs them.
