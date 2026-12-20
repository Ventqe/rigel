# Rigel 0.24 "Monochrome"

Release date: December 2026. Branch: `mono`, merged into `main`.

Rigel 0.24 carries the strict black-and-white look from the `mono` branch over
the whole of Rigel 0.23 "Real Display Session" (`7174a13`). It is a restyle:
the real Wayland **labwc** session, its windows and the Rigel apps keep every
0.23 behaviour, and every surface they draw is now strictly monochrome.

## What is in 0.24

- **One shared theme.** `linux/desktop/src/theme.rs` is the single source of
  the palette, type scale, grid and metrics. The desktop and fallback
  framebuffer UI import it through `linux/desktop/src/gfx.rs`; the Wayland
  session shell uses the same `gfx.rs` through its `#[path]` module; Rigel
  Browser includes the same `theme.rs` by path and builds its GTK CSS and
  local pages from those constants.
- **Whole 0.23 tree restyled.** The restyle was merged onto 0.23, not restored
  from the old 0.21 tree. New 0.23 surfaces (Settings window, top bar,
  launcher, toasts, OSD, lock screens, battery badge, labwc theme, wallpaper,
  Wayland window host) were restyled in place.
- **No behaviour removed.** The labwc Wayland session, real app windows,
  ext-session-lock lock screen and PAM unlock, Wi-Fi picker (iwd), battery and
  AC state, brightness/volume on-screen indicators, touchpad settings applied
  to labwc/libinput, lid-close suspend with lock on resume, and the
  framebuffer fallback without `/dev/dri` all still work.

## Focus-ring fix (post-release)

The shipped 0.24 lock screen capture showed a blue ring (RGB 53, 132, 228,
`#3584e4`) around the focused password field. The cause was in
`linux/session/src/lock.rs`: the CSS styled only plain `entry`, so GTK's default
`entry:focus` rule won and painted its blue focus border. The lock CSS now
styles `entry`, `entry:focus`, `entry:focus-within`, `entry:hover` and
`entry:active` with a white (`WHITE`) border, no outline and no shadow, plus
white `caret-color`, white-fill/ink-text selection and explicit `outline: none`.
The colours come from the shared theme constants (FIELD, TEXT, WHITE, INK).

The same default-theme risk was removed from the rest of the GTK GUI:

- `browser/src/app.rs`: global outline suppression; white borders with no
  outline or shadow on focused buttons, entries, the address field, tabs,
  menu items and scrollbar sliders; white caret; white/ink selection.
- `browser/src/home.html`, `browser/src/offline.html` and the error-page
  template in `browser/src/app.rs`: white/ink `::selection`; white caret on
  the start-page search field.
- Existing custom-drawn surfaces (top bar, launcher, Settings, toasts, OSD,
  Terminal chrome, Setup, Installer, Store) already used only theme constants;
  a scan of all `docs/assets/*.png` found the lock screen as the only capture
  with any chromatic pixels, and it now has none.

## Palette

Every value is neutral: R = G = B. There is no teal, green, red, yellow or
accent colour anywhere in the desktop, session chrome, browser chrome or
local browser pages, including icons, focus rings, selection, OSD indicators,
battery states and hover states.

| Role | Hex | Use |
| --- | --- | --- |
| `BLACK` | `#050505` | Page and deepest black, fields, lock backdrop, logo keyhole |
| `DESKTOP` | `#0a0a0a` | Panels, desktop canvas, top bar, page background |
| `SURFACE` | `#0f0f0f` | Window and dialog surfaces |
| `TITLE_BAR` | `#131313` | Window title bars and quiet secondary slabs |
| `PANEL` | `#151515` | Cards, tables, quiet buttons, popovers, inactive buttons |
| `FIELD` | `#070707` | Terminal, editor, input wells, lists |
| `HAIRLINE` | `#2b2b2b` | 1 px dividers, card and button borders |
| `HAIRLINE_STRONG` | `#4a4a4a` | Resize hints, popover outlines, scrollbar thumbs |
| `WHITE` | `#ffffff` | Highlights: active fills, focus outlines, logo, emphasis |
| `TEXT` | `#f2f2f2` | Primary text on dark surfaces |
| `MUTED` | `#a3a3a3` | Secondary text, labels, hints |
| `FAINT` | `#6b6b6b` | Tertiary text and meta labels |
| `DISABLED` | `#555555` | Disabled text and controls |
| `INK` | `#0a0a0a` | Text and marks on a white fill |
| `ROW_SELECTED` | `#242424` | Quiet selected-row fill when a full white inversion is too loud |
| `HOVER` | `#1e1e1e` | Quiet hover surface |
| `BACKDROP` | `#000000` | Modal backdrop (flat, opaque, no blur) |

Old role aliases (`BG`, `WINDOW`, `BORDER`, `ACCENT`, `GOLD`, `ERROR` and so
on) remain aliases to neutral palette values in the same file so older call
sites compile. New drawing code uses the role names above.

## Type scale

One monospace family everywhere; no sans-serif headings and no second font.

Desktop and session shell use **Noto Sans Mono Bitmap**:

| Role | Bitmap size | Weight | Line height | Use |
| --- | ---: | --- | ---: | --- |
| `Font::Body` | 16 px | Regular | 18 px | Body copy, buttons, labels, terminal |
| `Font::Title` | 20 px | Bold | 24 px | Window titles, cards, app names |
| `Font::Heading` | 24 px | Bold | 28 px | Wizard and installer page titles |
| `Font::Brand` | 32 px | Bold | 38 px | Top-bar wordmark, welcome display |

labwc decorations, menus and the window switcher use a monospace font family.
GTK CSS in Rigel Browser and the lock screen uses **Liberation Mono** (fallback
DejaVu Sans Mono, `monospace`):

| Role | Size | Use |
| --- | ---: | --- |
| Meta / status | 12 px | Status bar, meta labels, menu titles |
| Body / controls | 14 px | Body, buttons, inputs |
| Headline | 32 px bold | Local start, offline and error page headline |

## Rules

1. **Monochrome only.** Every colour is a neutral grey. No coloured accents,
   status dots, coloured badges or coloured focus rings.
2. **Square and flat.** No rounded corners, shadows, gradients, glow,
   translucency, glass, decorative pieces, double borders or mixed button
   shapes. Borders and dividers are 1 px hairlines.
3. **Clear states.** Active, selected, focused and hovered controls use a
   white fill with black text, or a white outline/underline. Disabled controls
   are plain grey (`#555555`). Rows can use the quiet `#242424` fill where a
   full white inversion would be too loud.
4. **Words for status.** Status is text (`NET ON` / `NET OFF`, `CHG` /
   `DISCHG` / `FULL` / `AC`, `ON` / `OFF`), not colour dots. Battery charge
   state uses the same white/grey palette and the state word; there is no
   coloured battery state.
5. **Calm grid.** 32 px outer margin, 16 px gutters, 12 px inner padding,
   48 px top bar, 28 px bottom bar, 34 px window title bar, 32 px buttons,
   28 px file rows.
6. **Terminal content stays a terminal.** ANSI 0-15 default colours use a
   neutral grey ramp; xterm 256-colour and 24-bit truecolor parsing and
   rendering are unchanged so programs that emit colour still work.

## Surfaces restyled

- **Framebuffer fallback desktop:** plain near-black wallpaper, top bar
  (wordmark, version, Terminal/Files/Edit/Store/Settings buttons, NET badge,
  battery, clock), bottom bar, window frames and title bars (minimise, close,
  Copy/Paste, resize grip, focus outline), Terminal chrome, Files, Edit,
  Store list and detail, dialogs.
- **Wayland session shell:** persistent top bar, launcher menu and hover rows,
  toasts, brightness/volume OSD panel, lock screen canvas, GTK password entry
  CSS, swaylock fallback colours, and labwc theme (`themerc`: window borders,
  title bars, buttons, menus, OSD, window switcher).
- **Wallpaper:** `arch/airootfs/usr/share/rigel/wallpaper.png` is a flat
  monochrome 1280x800 backdrop.
- **Apps:** Terminal (ANSI parsing intact), Files, Edit, Store, Setup wizard,
  Installer, Settings window (Wi-Fi picker, password prompt, touchpad toggles)
  and Rigel Browser (tabs, toolbar, address bar, find bar, status bar, menus,
  popovers, scrollbars, tooltips, and local start, offline and error pages).

## Verification

Commands run on the 0.24 tree with the rebuilt ISO:

```sh
cargo test --offline --manifest-path linux/desktop/Cargo.toml
./scripts/build_browser.sh                 # builds and runs Browser unit tests
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/display_test.sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/laptop_test.sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/store_qemu_test.sh
python3 tests/browser_qemu_test.py
```

Results on the focus-fix ISO (SHA-256 `3070e143...dfaa`):

- Desktop unit tests: 44 passed, 0 failed
- Browser unit tests (browser/): 32 passed, 0 failed
- Display session QEMU (BIOS and UEFI): 42/42 (35/35 BIOS in 144.5 s, 7/7 UEFI in 115.4 s)
- Browser QEMU: 17/17 in 85.4 s

Results on the previous 0.24 ISO (SHA-256 `86fdd241...3d83`), NOT re-run on the
focus-fix ISO:

- Laptop hardware QEMU: 52/52 in 156.7 s (fallback-display mode, see limits)
- Live Arch ISO QEMU (BIOS and UEFI): 164/164 (82/82 BIOS in 324.5 s, 82/82 UEFI in 396.5 s)
  (UEFI root shell appeared at 117.5 s; SHELL_TIMEOUT raised from 180 s to 300 s
  after one 180 s timeout during UEFI boot, checks unchanged)
- Installer QEMU (BIOS and UEFI): 84/84 (42/42 BIOS in 415.2 s, 42/42 UEFI in 503.3 s)
- Store QEMU: 23/23 in 102.8 s

ISO:

- Path: `build/rigel-arch.iso`
- Size: 1739259904 bytes
- SHA-256: 3070e143e531bb8940de78fe1008c6b6ed541dafe75b4a674efb85f4e0cddfaa
- Previous 0.24 ISO (before the focus-ring fix): size 1739259904 bytes,
  SHA-256 86fdd2413b0b326bb88561e38761bc2daf36c4a60678fea1d94435f3f9083d83

All visual checks now require neutral white/dark pixels and zero chromatic
pixels (channel spread threshold) instead of teal/graphite pixels.

## Screenshots

Fresh QEMU screenshots of the restyled 0.24 build are saved in `docs/assets/`.
The display session suite and the browser suite recaptured their screenshots on
the focus-fix ISO, including the fixed lock screen. Captures from the laptop,
terminal, setup, installer, store and framebuffer suites are from the previous
0.24 ISO and were not recaptured (those suites were not re-run).

- `docs/assets/rigel-session-desktop.png` - real Wayland session desktop and top bar
- `docs/assets/rigel-session-settings.png` - Settings window (Wi-Fi picker, touchpad)
- `docs/assets/rigel-session-browser.png` - Rigel Browser on `https://example.com` (Browser QEMU)
- `docs/assets/rigel-session-browser-menu.png` - Browser window as a session window (page area still blank at capture)
- `docs/assets/rigel-session-htop.png` - Terminal (htop) as a real window
- `docs/assets/rigel-session-toast.png` - top-bar toast with volume OSD
- `docs/assets/rigel-session-lock.png` - lock screen (focused password field now has a white 1 px border, no colour)
- `docs/assets/rigel-session-uefi.png` - session under UEFI
- `docs/assets/rigel-laptop-*.png` - fallback-display laptop run: battery, Wi-Fi picker,
  touchpad settings and tap, brightness/volume OSD, lock screen, desktop after unlock
- `docs/assets/rigel-desktop.png` - fallback desktop after UEFI install
- `docs/assets/rigel-terminal-vim.png`, `docs/assets/rigel-terminal-htop.png` - Terminal
- `docs/assets/rigel-setup.png`, `docs/assets/rigel-setup-welcome.png` - Setup wizard
- `docs/assets/rigel-installer.png` - Installer summary (UEFI)
- `docs/assets/rigel-store.png` - Store
- `docs/assets/rigel-browser.png`, `docs/assets/rigel-browser-start.png` - Browser online and start pages

Each screenshot was opened and checked for overlap, tiny text and misaligned
rows during the QEMU runs.

## Honest limits

- Laptop, live Arch ISO, installer and store QEMU suites were not re-run on the
  focus-fix ISO. Their listed counts are from the previous 0.24 ISO; the fix
  changes only the lock-entry CSS and browser GTK/page CSS, and the display and
  browser suites (which cover those surfaces) passed on the new ISO.
- Everything below was verified in QEMU with software rendering only; no
  physical laptop or desktop was tested for this release.
- **Still needs real hardware:**
  - physical GPU GLES2/DMA-BUF rendering and real DRM/KMS drivers;
  - physical keyboard, mouse and laptop touchpad (tap, two-finger scroll,
    Natural scroll and libinput settings);
  - real Wi-Fi hardware and firmware (the picker was tested with iwd against
    the kernel `mac80211_hwsim` simulated AP, hostapd and a local DHCP server);
  - real audio output and real backlight control for the brightness/volume
    keys;
  - suspend, resume and lid-close behaviour on real firmware (QEMU ACPI S3
    with `system_wakeup` only);
  - battery/AC readings from a real ACPI battery;
  - multiple monitors, display scaling and panel resolution other than
    1280x800;
  - hardware compatibility list and tester guide.
- No XWayland is installed. The installer root-host path (`sudo mkarchiso`)
  and physical-firmware GRUB/Secure Boot checks are still untested.
- The laptop hardware QEMU suite now runs in fallback-display mode
  (`bochs-display` with the framebuffer `rigel-desktop`) because suspend/resume
  on the virtio-gpu Wayland session leaves the QEMU scanout blank on resume
  (`virtio_gpu_dequeue_ctrl_func ERROR`). Wayland labwc laptop features (top bar
  battery, brightness/volume OSD, lock screen, Settings) are covered by the
  display session QEMU suite; the laptop suite keeps the touchpad, battery,
  Wi-Fi picker, OSD, suspend and lock checks on the fallback desktop.
- In the framebuffer fallback desktop, the Settings title-bar subtitle clips its
  last characters (`Wi-Fi and touchpac-`); no source change was made for this.
- Browser colour content: web pages and terminal programs can still emit
  their own colours; Rigel's own chrome and local pages stay monochrome.
