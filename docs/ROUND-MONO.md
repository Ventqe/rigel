# Rigel Mono - black and white minimalist restyle

Branch: `mono`, created from `main` at `822ad81` (Rigel 0.21 "Store and
Browser"). This is a pure restyle: no app was split, merged or restructured,
and no installer, Store, Terminal, Browser or setup behaviour changed.

The theme lives in **one file**:

`linux/desktop/src/theme.rs`

The desktop modules import it through `gfx.rs` (`pub use crate::theme::*;`).
Rigel Browser includes the same file by path in `browser/src/app.rs` and builds
its GTK CSS and local pages from those constants. To carry the look to another
branch, carry that one file and the calls to its names.

## Palette

Every value is neutral: R = G = B. There is no teal, green, red, yellow or
accent colour anywhere in the desktop chrome or the browser chrome and local
pages.

| Role | Hex | Use |
| --- | --- | --- |
| `BLACK` | `#050505` | Bottom bar, logo keyhole, deepest marks |
| `DESKTOP` | `#0a0a0a` | Desktop canvas, top bar, page background |
| `SURFACE` | `#0f0f0f` | Window and dialog surfaces |
| `TITLE_BAR` | `#121212` | Window title bars, quiet secondary rows |
| `PANEL` | `#151515` | Cards, tables, quiet buttons, popovers |
| `FIELD` | `#070707` | Terminal, editor, input wells, lists |
| `HAIRLINE` | `#2b2b2b` | 1 px dividers, card and button borders |
| `HAIRLINE_STRONG` | `#4a4a4a` | Resize hints, popover outlines, scrollbar thumbs |
| `WHITE` | `#ffffff` | Active fills, focus outlines, logo, emphasis |
| `TEXT` | `#f2f2f2` | Primary text on dark surfaces |
| `MUTED` | `#a3a3a3` | Secondary text, labels, hints |
| `FAINT` | `#6b6b6b` | Tertiary text and meta labels |
| `DISABLED` | `#555555` | Disabled text and controls |
| `INK` | `#0a0a0a` | Text and marks on a white fill |
| `ROW_SELECTED` | `#242424` | Quiet selected-card fill where white would be too loud |
| `HOVER` | `#1e1e1e` | Browser hover surface |
| `BACKDROP` | `#000000` | Modal backdrop (flat, no blur or alpha) |

Role-compatible names from the old renderer (`BG`, `BG_DARK`, `WINDOW`,
`BORDER`, `ACCENT`, `GOLD`, `ERROR`, and so on) are aliases in the same file so
older code still compiles. New drawing code uses the role names above.

## Type scale

One typeface everywhere: **Noto Sans Mono Bitmap** in the desktop (regular 16,
bold 20/24/32). There are no sans-serif headings and no second font.

| Role | Bitmap size | Weight | Line height | Use |
| --- | ---: | --- | ---: | --- |
| `Font::Body` | 16 px | Regular | 18 px | Body copy, buttons, labels, terminal |
| `Font::Title` | 20 px | Bold | 24 px | Window titles, cards, app names |
| `Font::Heading` | 24 px | Bold | 28 px | Wizard and installer page titles |
| `Font::Brand` | 32 px | Bold | 38 px | Top-bar wordmark, welcome display |

Browser chrome and local pages use Liberation Mono (fallback DejaVu Sans Mono):
14 px body, labels, buttons and inputs; 12 px meta and status; 32 px bold page
headline. Headings stay in the same monospace family.

Spacing follows a 4/8 px grid: 32 px outer margin, 16 px gutters, 12 px inner
padding, 48 px top bar, 28 px bottom bar, 34 px window title bar, 32 px
buttons and 28 px file rows.

## Rules

1. **Monochrome only.** All colours are neutral greys. No coloured accents,
   status dots, coloured badges or coloured focus rings.
2. **Square and flat.** No rounded corners, shadows, gradients, glow,
   translucency, blur or glass. Surfaces are separated by 1 px hairlines.
3. **One border.** No double borders. Focus uses a single white outline where
   a control is not already inverted.
4. **Buttons are rectangles.** A plain 1 px hairline border; normal state is
   dark with light text; focused, primary or active state inverts to white fill
   with black (`INK`) text. Disabled uses `DISABLED` text and a hairline border,
   never a random dim.
5. **Selection and focus.** Selected rows, tabs and top-bar buttons invert to
   white fill with black text. Selected or focused cards use a single white
   outline (plus a short white focus rule where useful).
6. **Status is words.** `ok`, `running`, `pending`, `failed`, `NET ON`,
   `NET OFF`, `Installed` and `[modified]` are written out. Colour is never the
   only signal. Step dots are replaced by a quiet segmented progress rule.
7. **Logo.** The Rigel star and keyhole stay white on black inside the GUI.
8. **Terminal.** Chrome and the default ANSI 0-15 ramp are monochrome (a black
   to white grey ramp). The xterm 256-colour cube, greyscale ramp and 24-bit
   truecolor still render exactly as requested, and all SGR attributes work.
   Selection is white fill with black text.
9. **Browser.** GTK chrome, popovers, find bar, scrollbars, new-tab page,
   offline page and error page use the same palette and square rules. Only the
   remote web page content (and the Terminal's explicit colour output) can
   contain colour.
10. **Quiet.** No wallpaper watermark, decorative bands or mixed button
    shapes. Generous margins, aligned columns and calm spacing replace crowded
    rows.

## Surfaces covered

- Top bar: white star/keyhole mark, wordmark, version, Terminal / Files / Edit /
  Store buttons, clock, `NET ON` / `NET OFF` badge.
- Terminal chrome and title bar: Copy, Paste, close, resize grip, selection,
  cursor, scrollback badge, default palette.
- Files: path field, Refresh button, message line, rows, directory/file
  markers, empty state, hint.
- Edit: text well, line-number gutter, cursor, status row.
- Store: search field, Refresh, category sidebar, app list, detail pane, tags,
  facts, warnings, messages, Install / Remove / Open Rigel Setup action, job
  panel, scrollbar, hints.
- Rigel Browser: tabs, navigation and library toolbars, address and find bars,
  status bar, bookmarks and history popovers, menu items, scrollbars, tooltips,
  new-tab page, offline page and error page.
- Setup wizard: every step from Welcome to Finish, cards, radio/checkbox
  squares, progress rule, result rows, footer buttons.
- Disk installer: Disk, Confirm, Account, Encryption, Summary, Progress, Done
  and Error, plus fields, warnings and footer buttons.

## Verification and screenshots

Run on the final `mono` tree with a fresh `build/rigel-arch.iso` built by
`scripts/build_arch_iso.sh`.

| Suite | Result |
| --- | --- |
| Desktop unit tests (`cargo test --offline --manifest-path linux/desktop/Cargo.toml`) | **38 passed, 0 failed** |
| Browser unit tests (`./scripts/build_browser.sh`) | **32 passed, 0 failed** |
| Live Arch ISO QEMU suite (`RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh`) | **PASS - 164/164 checks** (82/82 SeaBIOS, 82/82 UEFI) |
| Installer QEMU suite (`RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh`) | **PASS - 84/84 checks** (42/42 BIOS, 42/42 UEFI; disk-only boots, encrypted home unlock and persistence) |
| Store QEMU suite (`./scripts/store_qemu_test.sh`) | **PASS - 23/23 checks** (real pacman install/remove, screenshot) |
| Browser QEMU suite (`python3 tests/browser_qemu_test.py`) | **PASS - 16/16 checks** (offline page, real example.com, screenshot) |

The GUI checks now require neutral pixels and zero chromatic pixels in
desktop, setup, installer, Store and Browser chrome frames. The Terminal
colour-block check still expects exact 256-colour and truecolour pixels, as
required by the brief.

Fresh real QEMU screenshots saved under `docs/assets/` (all overwritten in
place with the monochrome UI):

| File | Surface |
| --- | --- |
| `rigel-desktop.png` | Live desktop with Terminal, Files and Edit |
| `rigel-terminal-vim.png` | vim in the Rigel Terminal |
| `rigel-terminal-htop.png` | htop in the Rigel Terminal |
| `rigel-setup.png` | Setup wizard, Network step |
| `rigel-setup-welcome.png` | Setup wizard, Welcome step |
| `rigel-installer.png` | Disk installer, Summary step |
| `rigel-store.png` | Store window after installing ripgrep |
| `rigel-browser.png` | Rigel Browser with real example.com loaded |
| `rigel-browser-start.png` | Rigel Browser new-tab start page |
| `rigel-browser-offline.png` | Rigel Browser offline page with network off |

Screenshots are QEMU monitor screendumps except the three Browser captures,
which are Xvfb framebuffer captures taken inside the running QEMU guest.
Remote web page content and explicit Terminal xterm/truecolour output can
still contain colour; Rigel's own surfaces do not.
