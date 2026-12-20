# Round 23: Rigel 0.23 "Real Display Session"

This round lands the Wayland display session on `main` on top of the 0.22
"Laptop Hardware Pass". The normal boot target is now a real Wayland graphics
session (labwc on DRM/KMS); the single-program framebuffer `rigel-desktop`
stays installed as a safe fallback when no usable `/dev/dri` node exists.
Every 0.22 laptop feature is kept and works inside the real session.

## What changed

- **Wayland session:** `rigel-session` starts **labwc 0.20** (wlroots) with
  a writable copy of `/etc/rigel/labwc` in the session runtime directory.
  labwc drives DRM/KMS with GLES2 (`virtio_gpu`, Intel, AMD) or software
  rendering (Mesa `kms_swrast`/pixman). `rigel-session` retries with
  `WLR_RENDERER=pixman`, then falls back to `rigel-desktop`.
- **Real app windows:** `rigel-shell app --app terminal|files|edit|store|settings|setup|install`
  hosts the Rigel apps in GTK toplevels on Wayland. Rigel Browser is a real
  Wayland WebKitGTK window. Rigel apps draw their own title bar (drag, resize
  grip, minimise, close); browser, setup and installer use the square-corner
  Rigel labwc theme. Focus and minimise use `wlr-foreign-toplevel-management`;
  labwc handles Alt+Tab/Alt+Shift+Tab, Alt+F4, Alt+1..6, Win+D, Win+L and
  Ctrl+Alt+L.
- **Persistent top bar and launcher:** `rigel-shell panel` draws the graphite
  top bar (Rigel wordmark and version, Menu, Terminal, Files, Edit, Store,
  Settings, Browser, clock, NET OFF/ON badge, battery badge) with the same
  monochrome/graphite-teal look, square corners and pixel font. The launcher
  lists the Rigel apps, Browser, Firefox, Setup, Installer, Lock Screen and
  Settings. Toasts appear in the lower right.
- **Lock screen:** `rigel-lock` runs `rigel-shell lock`
  (ext-session-lock-v1 via gtk-session-lock), blanks the output, asks for the
  login password and checks it through PAM (`/etc/pam.d/rigel-lock`). Empty
  passwords are refused and wrong passwords keep the session locked.
- **0.22 features kept in the real session:**
  - **Wi-Fi picker:** the Settings window (`Alt+6`, top bar Settings button or
    launcher) opens the 0.22 Wi-Fi picker and Touchpad pane. Opening Settings
    is the explicit action that starts iwd scanning; the session still boots
    with networking OFF. Wi-Fi connections are saved through iwd/dhcpcd by
    `rigel-wifi`; `rigel-net` still understands `status/on/off`.
  - **Battery indicator:** the top bar reads `/sys/class/power_supply` with
    the 0.22 `laptop::read_battery_from` parser and draws the battery glyph,
    percent and charge state (hidden when there is no battery and no AC).
  - **Brightness/volume OSD:** `XF86MonBrightnessUp/Down` runs
    `rigel-brightness`, which posts an OSD request; the volume keys run
    `rigel-volume`, which keeps the existing toast and also posts an OSD
    request. The panel calls the 0.22 `Laptop::handle_hotkey` path
    (`rigel-hw brightness|volume`) and draws the centred OSD layer for 3 s;
    logs read `Rigel OSD: brightness N%` / `volume N%` / `mute on|off`.
  - **Touchpad settings:** Settings saves the 0.22 `input.conf` toggles
    (tap-to-click, two-finger scroll, Natural scroll; all ON by default).
    `rigel-input-apply` writes the values into the session's labwc
    `<device category="touchpad">` block and sends SIGHUP, so changed toggles
    reload libinput/labwc. Touchpads are reported as detected from
    `/sys/class/input`.
  - **Suspend and lock:** `etc/systemd/logind.conf.d/rigel-lid.conf` sets
    lid-close to suspend; `/usr/lib/systemd/system-sleep/rigel-lock` locks the
    Wayland session before suspend and after resume. `rigel-shell lock` writes
    a lock marker and answers the laptop state hook with `LOCKED=1`; logs
    include both `Rigel lock: authentication failed` and
    `Rigel lock: wrong password`.
  - **Laptop state hook:** the panel owns
    `/tmp/rigel-laptop-state.request` → `/tmp/rigel-laptop-state.txt` in the
    Wayland session (the single framebuffer `App` owns it in fallback mode),
    reporting `LOCKED`, battery/AC, touchpad found + toggles, OSD and
    `WIFI_CONNECTED`.
- **Process ownership fix:** in the multi-process session each app handles
  only its own helper files (Setup `reopen`/setup state, Install installer
  state, Store `store-reopen` and Store jobs, Terminal the Terminal test
  hooks, panel the laptop state hook). Before this, another app process could
  consume `store-reopen` or `reopen` and focus the wrong window.
- **Version and docs:** version bumped to 0.23 everywhere (os-release, issue,
  motd, profiledef/ISO label, boot menus, setup/installer version gates,
  scripts, tests); `docs/ROUND-DISPLAY.md` keeps the detailed stack/limits,
  `docs/ROADMAP.md` records M23 complete (agent hub becomes M24), README
  updated.

## Tests on the merged 0.23 tree

All counts below were run on the final 0.23 ISO built from the merged tree:

| Suite | Result |
| --- | --- |
| `tests/display_qemu_test.py` (Wayland session, BIOS + UEFI, incl. Settings, OSD, touchpad apply, laptop state hook and lock state) | **42/42** checks passed (BIOS 35/35 + UEFI 7/7) |
| `tests/browser_qemu_test.py` (Browser in the real session) | **17/17** checks passed |
| `tests/store_qemu_test.py` (Store in the session) | **23/23** checks passed |
| `tests/arch_qemu_test.py` (full desktop, BIOS + UEFI) | **164/164** checks passed (82/82 BIOS + 82/82 UEFI) |
| `tests/arch_install_test.py` (installer, BIOS + UEFI) | **84/84** checks passed (42/42 BIOS + 42/42 UEFI) |
| Desktop unit tests (`cargo test`, incl. 6 Laptop tests) | **44 passed; 0 failed** |
| Browser unit tests (`cargo test`) | **32 passed; 0 failed** |

ISO: `build/rigel-arch.iso`, **1,739,259,904 bytes** (about 1.62 GiB), SHA-256
`2d7a213ba0061a9e0b512a5f2a58488b51083df0815c65d3d0918226a8405e09`.

## Screenshots (fresh, merged 0.23 session)

- `docs/assets/rigel-session-desktop.png`
- `docs/assets/rigel-session-htop.png`
- `docs/assets/rigel-session-lock.png`
- `docs/assets/rigel-session-toast.png`
- `docs/assets/rigel-session-settings.png` (new: Settings window with Wi-Fi
  picker and Touchpad pane in the real Wayland session)
- `docs/assets/rigel-session-uefi.png`
- `docs/assets/rigel-session-browser.png`
- `docs/assets/rigel-session-browser-menu.png`

## Limits and what still needs real hardware

- **Software rendering only in QEMU:** `virtio-gpu-pci` without virgl has no
  GLES2 device, so labwc used Mesa `kms_swrast`/software rendering. Real GPU
  GLES2 rendering, DMA-BUF/WebKitGTK GPU paths and vendor drivers were not
  exercised.
- **Real input and output:** physical keyboards, mice and touchpads (tap and
  two-finger scroll through libinput on hardware), multiple monitors/hotplug
  and native laptop panel scaling were not tested.
- **Real suspend/resume, battery and audio:** lid-close suspend through
  logind, the system-sleep lock hook, real battery/AC hardware and audio
  output (PipeWire/PulseAudio + `alsa-utils`) were not tested. QEMU OSD checks
  use the `rigel-hw` state fallback because QEMU has no backlight or sound
  card.
- **No XWayland:** X11 apps such as Firefox need `xorg-xwayland` to show in
  the session; Firefox remains in the menu and packages but was not run.
- **0.22 framebuffer suite:** `tests/laptop_qemu_test.py` exercises the
  framebuffer fallback desktop and its evdev touchpad/lid paths; in the merged
  tree the default QEMU display now boots the Wayland session, so that test
  needs a fallback-display mode or a Wayland rewrite before it can run as-is.
  The real-session 0.22 features are covered by the new checks in
  `tests/display_qemu_test.py` and by the desktop/unit tests.
