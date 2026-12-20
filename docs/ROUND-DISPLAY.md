# Round: Rigel display session (Wayland + labwc)

This round replaces the single framebuffer `rigel-desktop` program as the
normal boot target of the live ISO with a real Wayland graphics session.
The old framebuffer desktop stays installed as a safe fallback.

## What runs at boot

1. `getty@tty1` auto-logs in as the non-root live user `rigel`.
   `/home/rigel/.bash_profile` redirects the session log to
   `/tmp/rigel-desktop.log` and executes `/usr/bin/rigel-session`.
2. `rigel-session` prepares `$XDG_RUNTIME_DIR/rigel` (toast FIFO, stale
   single-instance locks, stale request files), checks for a usable
   `/dev/dri/card*` node and starts **labwc** with `/etc/rigel/labwc`.
3. labwc (wlroots) is the compositor and stacking window manager. It drives
   DRM/KMS directly on real hardware and on QEMU virtio-gpu, using GLES2
   when the driver provides it and falling back to software rendering
   (Mesa `kms_swrast` / wlroots pixman) when it does not.
4. `/etc/rigel/labwc/autostart` starts:
   - `swaybg` with `/usr/share/rigel/wallpaper.png` (clean graphite backdrop);
   - `rigel-shell panel` — persistent graphite/teal top bar (Rigel wordmark and
     version, **Menu**, **Terminal**, **Files**, **Edit**, **Store**,
     **Browser** buttons, battery badge, clock, **NET OFF/NET ON** badge),
     the launcher window and the toast window (wlr-layer-shell);
   - `rigel-shell app --app terminal|files|edit` — the Rigel apps as real
     Wayland toplevel windows;
   - one second later, `rigel-shell app --app setup` — the first-boot wizard
     on top (or "skipped" when `~/.config/rigel/setup.toml` exists).
5. Any process that cannot run Wayland (no DRM node, labwc missing or labwc
   exits with an error) makes `rigel-session` fall back to
   `/usr/bin/rigel-desktop` on the framebuffer/VT, so the machine is never
   left at a blank console.

## Why labwc

- **Smallest reliable wlroots compositor with real window management.**
  labwc is a stacking (Openbox-like) window manager built on wlroots 0.20,
  packaged in Arch `extra`, with server-side decorations, window rules,
  wlr-layer-shell, ext-session-lock, a window switcher and an XML config.
  sway (tiling) or a custom compositor would be larger or more fragile for a
  desktop that only needs floating, movable windows.
- **DRM/KMS and GPU/software rendering come from wlroots + Mesa.** wlroots
  picks the DRM backend and renders with GLES2 (`virtio_gpu`, Intel, AMD) or
  falls back to pixman; the QEMU test shows `kms_swrast`/software rendering
  because QEMU virtio-gpu without virgl has no GLES2 device.
- **Standard protocol coverage** for the pieces Rigel needs:
  xdg-shell toplevels, wlr-layer-shell (top bar, launcher, toast),
  wlr-foreign-toplevel-management (focus/minimise from the top bar and the
  Alt+1..5 keys), ext-session-lock-v1 (lock screen), wl_drm/linux-dmabuf.

## Components

| Component | Where | Role |
| --- | --- | --- |
| `rigel-session` | `/usr/bin/rigel-session` | starts labwc, falls back to `rigel-desktop` when no DRM/Wayland session is possible |
| labwc config | `/etc/rigel/labwc/{rc.xml,autostart,environment}` | compositor config: Rigel theme, keybindings, window rules (initial geometry, `serverDecoration="no"` for Rigel-drawn title bars), flat 1:1 pointer profile |
| Rigel theme | `/usr/share/themes/Rigel/openbox-3/themerc` | square-corner graphite/teal SSD theme for the browser, setup and installer windows |
| `rigel-shell` | `/usr/bin/rigel-shell` (new crate `linux/session/`) | GTK3 + cairo host reusing `linux/desktop/src/*.rs` via `#[path]`: `panel`, `app`, `lock`, `menu`, `notify`, `activate`, `wallpaper` |
| Rigel apps | `rigel-shell app --app terminal\|files\|edit\|store\|setup\|install` | the same Terminal/Files/Edit/Store/Setup/Installer code as `rigel-desktop`, drawn with the Rigel pixel font into GTK toplevel windows; each draws its own Rigel title bar (close, minimise, title drag, resize grip, Terminal Copy/Paste) |
| Rigel Browser | `/usr/bin/rigel-browser` | WebKitGTK 4.1 browser as a normal Wayland toplevel (labwc title bar); uses GL/DMA-BUF when `/dev/dri` exists, software rendering otherwise |
| `rigel-lock` | `/usr/bin/rigel-lock` → `rigel-shell lock` | ext-session-lock-v1 screen lock (via gtk-session-lock) that blanks the output and asks for the login password through PAM service `rigel-lock`; refuses empty passwords; falls back to `swaylock` |
| Suspend hook | `/usr/lib/systemd/system-sleep/rigel-lock` | locks the session before and after suspend |
| Toasts | `rigel-shell notify` / `rigel-notify` → FIFO → panel | graphite/teal toast in the lower right; used by the volume keys (`rigel-volume`, XF86AudioRaiseVolume/LowerVolume/Mute) and by `rigel-net on/off/toggle` |
| `rigel-shell activate` | wlr-foreign-toplevel client in `linux/session/src/activate.rs` | focuses/raises a running window by app_id (top bar buttons, launcher, single-instance relaunch, Alt+1..5) and minimises through the same protocol |

## Window management

- **Move:** drag any Rigel app title bar (the app calls `gtk_window_begin_move_drag`);
  the Browser, Setup and Installer windows use the labwc Rigel theme title bar.
- **Resize:** drag the bottom-right grip of a Rigel app window
  (`gtk_window_begin_resize_drag`); labwc handles edges on SSD windows.
- **Minimise:** the `-` button in the Rigel title bar sends a
  wlr-foreign-toplevel `set_minimized` request; Alt+N or the top bar button
  activates the window again.
- **Close:** the `X` button closes the app. Setup and Installer hide and stay
  ready so `rigel-setup` / `rigel-install` reopen them.
- **Focus:** clicking a window focuses it (labwc); Alt+1..5, the top bar
  buttons, the launcher and single-instance relaunch use
  wlr-foreign-toplevel `activate`.
- **Alt+Tab / Alt+Shift+Tab:** labwc `NextWindow` / `PreviousWindow`;
  **Alt+F4** closes the focused window; **Win+D** toggles the launcher;
  **Win+L** or **Ctrl+Alt+L** locks the session.
- **Top bar:** always visible (layer-shell, exclusive zone 44 px), showing
  the version from `/etc/os-release`, the app buttons, battery badge (`BAT --`
  without a battery), clock and the network badge.

## Desktop behaviour

- First boot opens the Rigel Setup wizard window on top; closing it logs
  `Rigel Setup: closed`. A saved `setup.toml` makes the next session log
  `Rigel Setup: skipped (setup file exists)`.
- The launcher (Menu button or Win+D) lists Terminal, Files, Edit, Store,
  Rigel Browser, Firefox, Rigel Setup, Rigel Installer and Lock Screen; Esc
  closes it.
- Toasts appear for volume keys and network on/off/toggle changes.
- The lock screen (Ctrl+Alt+L, Win+L, launcher "Lock Screen", or suspend)
  blanks the desktop, asks for the login password, rejects a wrong password
  and unlocks with the right one.
- Network stays OFF by default and no privacy default changed: the session
  starts no network service, the browser still shows the local offline page
  while NET OFF, and Store still refuses to install while off.

## Tested in QEMU

`tests/display_qemu_test.py` boots the real ISO with `-device virtio-gpu-pci`
(real DRM/KMS `/dev/dri/card0`, `virtio_gpu` driver, 1280x800) under SeaBIOS
and UEFI and drives the session with real PS/2 key and mouse events through
the QEMU monitor:

- BIOS (full): DRM/KMS + labwc + top bar + wallpaper + apps; setup wizard
  opens and closes; Alt+1 focuses Terminal; real pty command; htop; vim saves
  a file; title-bar drag moves Terminal; resize grip resizes it; minimise
  hides it and Alt+1 restores it; Alt+Tab/Alt+Shift+Tab switch focus; top bar
  Files button focuses Files; Menu opens the launcher; the launcher's Rigel
  Browser entry starts `rigel-browser` as a Wayland client; the volume key
  shows a toast; Ctrl+Alt+L locks, wrong password is rejected, the login
  password unlocks; a second session (getty restart) skips the wizard.
- UEFI: the same Wayland session starts, the top bar is drawn and a
  screenshot is saved.

### Test results on this branch

All counts are from runs on the final ISO (see `build/logs/iso14.log`,
`rigel-shell` build 22):

| Suite | Result |
| --- | --- |
| `tests/display_qemu_test.py` (Wayland session, BIOS + UEFI) | PASS 34/34 (`display_qemu_test`) |
| `tests/browser_qemu_test.py` (Browser in the real session) | PASS 17/17 |
| `tests/store_qemu_test.py` (Store in the session) | PASS 23/23 |
| `tests/arch_qemu_test.py` (full desktop, BIOS + UEFI) | PASS 164/164 (BIOS 82/82, UEFI 82/82) |
| `tests/arch_install_test.py` (installer, BIOS + UEFI) | PASS 84/84 (BIOS 42/42, UEFI 42/42) |
| Desktop unit tests (`cargo test`) | 38 passed, 0 failed |
| Browser unit tests (`cargo test`) | 32 passed, 0 failed |

Wayland-specific fixes that came out of the full suite runs:

- In `linux/desktop/src/app.rs`, each Rigel app process now answers only the
  helper files it owns: Setup reads `reopen`/setup state, Install reads
  installer state, Store reads `store-reopen` and runs Store jobs, and only
  the Terminal app answers the Terminal test hooks. Before, every app
  process polled every helper file and could consume `store-reopen` or
  `reopen`, logging a duplicate open or focusing the wrong window.
- In `linux/desktop/src/app.rs`, the Terminal dump/state test hooks now
  answer only in the Terminal app process (or in the single-process
  framebuffer desktop). Before, the Setup, Files and Edit processes could
  overwrite the dump with their own empty Terminal grid.
- `tests/arch_qemu_test.py` now homes the pointer to the top-left corner
  before each absolute mouse move, because the labwc session uses the flat
  1:1 pointer profile and small relative tracking errors would otherwise
  move a drag selection off the target text.

Screenshots saved under `docs/assets/`:

- `rigel-session-desktop.png` — the session desktop: top bar, Terminal,
  Files, Edit on the graphite wallpaper.
- `rigel-session-htop.png` — htop running in the Terminal window.
- `rigel-session-lock.png` — the ext-session-lock lock screen.
- `rigel-session-uefi.png` — the session desktop under UEFI.
- `rigel-session-browser.png` — Rigel Browser loading `https://example.com`
  in the real Wayland session (from `tests/browser_qemu_test.py`).

Existing suites were adapted only where the architecture changed:
`tests/arch_qemu_test.py`, `tests/arch_install_test.py` and
`tests/store_qemu_test.py` use `virtio-gpu-pci` instead of `bochs-display`
and accept `labwc` as the desktop process; `tests/browser_qemu_test.py` runs
the browser inside the real Wayland session instead of Xvfb and takes its
screenshot from the QEMU display. The `/tmp/rigel-desktop.log` line contract
is unchanged (`Rigel desktop ready`, `Rigel Setup: opened/skipped/step=*/closed/reopened/finished`,
`Rigel Install: opened/step=*/done/closed/reopened`, `Rigel Store: opened`).

## Limits and what still needs real hardware

- **GPU acceleration was not exercised under QEMU.** `virtio-gpu-pci` in
  this test has no virgl/GLES2, so labwc used Mesa `kms_swrast`/software
  rendering. GLES2 rendering, virtio-gpu virgl, Intel/AMD/NVIDIA Mesa drivers,
  DMA-BUF and WebKitGTK DMA-BUF rendering need a real GPU (or QEMU with
  virgl/EGL); the code paths select them at runtime.
- **Real hardware input, output and power:** physical keyboards/mice and
  touchpads (libinput), multiple monitors and hotplug, display suspend/resume,
  lid and backlight, battery reporting (`BAT`), and actual system suspend
  with the lock hook need a laptop/desktop.
- **Audio:** no audio server is started by Rigel; `rigel-volume` drives
  PipeWire/PulseAudio with `pactl`/`wpctl` when an audio server is running,
  otherwise the volume keys only show the "no audio device" toast. Sound
  output itself was not tested.
- **PAM in the installed system:** the lock screen password was tested on
  the live ISO after setting `rigel:rigelpass` with `chpasswd`. On an
  installed system with an encrypted home it uses the same login password;
  lock/unlock with a real installed account was not run under QEMU.
- **Network toggle toast and DHCP:** the toast path is tested; the real
  network on/off behaviour is covered by the existing arch, Store and
  Browser suites.
- **XWayland** is not installed; X11 apps (for example Firefox) need
  `xorg-xwayland` to show inside the session. Firefox remains in the menu
  and packages but was not run in this session.

## 0.23 update: merged into main with the 0.22 laptop pass

Rigel 0.23 "Real Display Session" is the release that lands this session on
`main` on top of 0.22 "Laptop Hardware Pass". The Wayland stack above is
unchanged in look and behaviour, with these additions:

- Settings is a real Wayland window (`rigel-shell app --app settings`,
  `Alt+6`, top bar or launcher) hosting the 0.22 Wi-Fi picker and Touchpad
  pane. Opening Settings starts the Wi-Fi scan on a background thread; the
  session still boots with networking OFF.
- The persistent top bar keeps the 0.22 battery badge (hidden without a
  battery/AC), and `rigel-brightness`/`rigel-volume` post OSD requests that the
  panel turns into the 0.22 brightness/volume/mute on-screen indicator through
  `rigel-hw`.
- Touchpad toggles are written into the runtime labwc `<device
  category="touchpad">` config by `rigel-input-apply` and reloaded with
  SIGHUP.
- `/etc/systemd/logind.conf.d/rigel-lid.conf` suspends on lid close and the
  existing system-sleep hook locks before suspend and after resume;
  `rigel-shell lock` answers the laptop state hook with `LOCKED=1`.
- Each app process handles only its own helper files (Store, Setup, Install,
  Terminal, panel), so helper files cannot be consumed by the wrong window.

The updated test counts, ISO size/SHA-256, screenshots and remaining
real-hardware limits are recorded in [ROUND23.md](ROUND23.md). In particular,
`tests/display_qemu_test.py` now also checks the real-session Settings window,
volume/brightness OSD logs, touchpad apply/reload, laptop state hook and lock
state, and saves `docs/assets/rigel-session-settings.png`.
