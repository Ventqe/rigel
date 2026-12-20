# Rigel 0.22 "Laptop Hardware Pass"

Date: 2026-12-20. Base: 0.21 "Store and Browser" on `main` at
`822ad81497e20e30c8d9c88e235f1e60d2013901` (short `822ad81`).

Rigel 0.22 keeps every 0.21 Store, Browser, Terminal, installer and setup
feature and adds the laptop hardware pass: firmware packages, a Wi-Fi picker
on iwd, touchpad gestures and Settings toggles, brightness/volume on-screen
indicators, lid-close suspend with a post-resume password lock screen, and a
top-bar battery/power indicator. Everything below was verified in QEMU; the
physical-laptop gaps are listed in section 7.

## 1. Firmware and packages

`arch/packages.x86_64` now installs:

- `linux-firmware`, plus `linux-firmware-intel`, `linux-firmware-amdgpu`,
  `linux-firmware-radeon`, `linux-firmware-nvidia`,
  `linux-firmware-atheros`, `linux-firmware-broadcom`,
  `linux-firmware-realtek` and `linux-firmware-mediatek` for common Intel,
  AMD, NVIDIA, Atheros, Broadcom, Realtek and MediaTek Wi-Fi, Bluetooth and
  graphics cards;
- `iwd` and `iw` for Wi-Fi, `hostapd` for the simulated test access point,
  `brightnessctl` for backlights and `alsa-utils` for `amixer` volume.

Firmware is loaded from the local filesystem only. No firmware, credential or
telemetry is sent anywhere.

## 2. Wi-Fi picker: iwd, not NetworkManager

**Choice: iwd** (`/usr/bin/rigel-wifi` helper + `iwctl`), with `dhcpcd`
handling IPv4 and DNS after association.

Why iwd:

- Small footprint and a simple per-network credential file
  (`/var/lib/iwd/<ssid>.psk`, root-owned, mode 0600), which fits Rigel's
  explicit, local, off-by-default network model.
- iwd handles WPA/L2 association only. `EnableNetworkConfiguration=false` in
  `/etc/iwd/main.conf` keeps IPv4/DNS with the existing `dhcpcd` path, so Wi-Fi
  and wired networking use the same DHCP client and privacy rules.
- Neither iwd nor dhcpcd runs at boot. `iwd.service` is not enabled; the
  Settings picker (or `rigel-net`) starts iwd on demand.

NetworkManager was not chosen: it brings a larger daemon and its own
connection store/NetworkConfiguration stack for little gain here.

### Desktop Settings window

`Alt+6` or the Settings top-bar button opens the new graphite/teal **Settings**
window (`linux/desktop/src/laptop.rs` + `app.rs`). It has two panes:

- **Wi-Fi**: `R` scans and lists SSIDs, signal, security and connected state
  from `rigel-wifi list`. Up/Down selects, Enter connects to an open network
  or opens a password prompt for a secured network. The passphrase is typed
  into the desktop, saved by the helper to `/var/lib/iwd/<ssid>.psk` (mode
  600, root), and the helper runs `iwctl station <dev> connect <ssid>` (with
  short retries for association races), starts `dhcpcd -4 -b <dev>` and
  reports the connected SSID and IPv4 address. The window shows the connected
  SSID/IP and status/error text.
- **Touchpad**: three toggles (tap-to-click, two-finger scroll, Natural
  scroll) persisted to `~/.config/rigel/input.conf`.

`rigel-net` was extended so `status` reports connected Wi-Fi SSID/IP and
`off` stops iwd, dhcpcd and Wi-Fi links. Wired networking is unchanged.

The live user uses passwordless sudo as before. The installed system gets a
targeted `/etc/sudoers.d/10-rigel-helpers` rule only for `rigel-wifi`,
`rigel-hw` and `rigel-net`; normal `sudo` still asks for a password.

## 3. Touchpad

`linux/desktop/src/input.rs` now classifies evdev devices from real capability
bits (`EVIOCGBIT` per event type) and the device name: **Keyboard**, **Mouse**,
**Touchpad** and **Switch** (lid). It rescans `/dev/input` every 300 ms, so a
touchpad or lid switch added after boot is found. Touchpad names include
touchpad/trackpad/synaptics/elan/alps/cypress/goodix.

`TouchpadGestures` in `laptop.rs` provides:

- pointer movement from absolute or single-touch events;
- **tap-to-click** on a short, still touch (BTN_TOUCH or BTN_TOOL_FINGER);
- **two-finger scroll** from MT slot Y positions, respecting the Natural
  scroll setting;
- state reset on touch release and tolerance for a hotplugged device opened a
  frame late (positions still detect two fingers).

Defaults when a touchpad is found: **tap-to-click ON, two-finger scroll ON,
Natural scroll ON**. All three can be toggled in Settings; the same toggles
work for real touchpads and the uinput test touchpad.

## 4. Brightness and volume OSD

Keys 224/225 (brightness down/up) and 113/114/115 (mute/volume down/up) are
handled by `Laptop::handle_hotkey` and call `/usr/bin/rigel-hw` via the
targeted sudo rule:

- **Brightness**: `brightnessctl set 5%+/-`, falling back to
  `/sys/class/backlight/*` sysfs, then to `/run/rigel-brightness` when QEMU
  has no backlight.
- **Volume**: `amixer sset Master 5%+/-` / `toggle`, then to
  `/run/rigel-volume` when no sound card exists.

A small centered on-screen indicator (graphite panel, teal fill, percentage)
is drawn for about two seconds for brightness and volume; it is also reported
through the state hook for tests. The desktop logs `Rigel OSD: brightness N%`,
`Rigel OSD: volume N%` or `Rigel OSD: mute on|off`.

## 5. Suspend, resume and lock screen

- An input switch with `SW_LID` (0) value 1 logs `Rigel power: lid closed` and
  calls `rigel-hw suspend`.
- `rigel-hw suspend` syncs, writes `mem` to `/sys/power/state`, falls back to
  `systemctl suspend`, and returns after wake. The desktop then calls
  `Laptop::lock()` and logs `Rigel power: resumed; screen locked`.
- `/etc/udev/rules.d/70-rigel-wakeup.rules` enables wakeup for input event
  devices and the ACPI button platform device when their `power/wakeup` is
  disabled, so a key or lid open can wake a real laptop that exposes these
  attributes.
- The lock screen covers the desktop with a graphite/teal password prompt. Key
  input is captured before all other shortcuts. Enter calls
  `rigel-hw auth <user>`, which reads the password from stdin, reads the stored
  hash from `/etc/shadow` and verifies it with libxcrypt (`crypt`, yescrypt on
  Arch). Wrong passwords log `Rigel lock: wrong password`; success logs
  `Rigel lock: unlocked`. The helper is used instead of `sudo -v` because the
  live image's passwordless sudo would bypass `sudo -v` validation.

## 6. Battery and power indicator

`read_battery_from("/sys/class/power_supply")` sums `type == "battery"`
capacity (or `energy_now/energy_full`) and reads `status`. Only a supply with
`type == "mains"` and `online == 1` sets AC online; USB test supplies
(including the kernel `test_power` `test_usb` device) do not. The top bar draws
a small battery glyph plus percent and charging state (for example `72%` with
a discharge mark, or `85%` with `CHG`/plug mark) left of the clock. No battery
means no indicator.

## 7. Tests and results

All results below are from the 0.22 tree and the final 0.22 ISO unless noted.
Logs and screenshots are in `build/` (git ignored).

| Suite | Command | Result |
| --- | --- | --- |
| Desktop host unit tests (VT 28 + Store 10 + Laptop 6) | `cargo test --manifest-path linux/desktop/Cargo.toml` | **44/44 passed**, 0 failed |
| Browser unit tests (Arch bootstrap) | `./scripts/build_browser.sh` (`cargo test --release`) | **32/32 passed**, 0 failed |
| Laptop hardware QEMU (SeaBIOS) | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/laptop_test.sh` | **49/49 passed** in 152.3 s |
| Live Arch ISO QEMU (BIOS + UEFI) | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh` | **164/164 passed** (82/82 BIOS, 307.5 s; 82/82 UEFI, 368.2 s) |
| Installer QEMU (BIOS + UEFI, install + two disk boots) | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh` | **84/84 passed** (42/42 BIOS, 422.4 s; 42/42 UEFI, 485.9 s) |
| Store QEMU (SeaBIOS, real pacman) | `./scripts/store_qemu_test.sh` | **23/23 passed** in 95.7 s |
| Browser QEMU (SeaBIOS, Xvfb) | `./scripts/browser_test.sh` | **16/16 passed** in 99.8 s |

### Laptop QEMU test details

`tests/laptop_qemu_test.py` boots the real live ISO under SeaBIOS with KVM and
uses real guest interfaces:

- **Battery**: QEMU has no ACPI battery, so the kernel `test_power` module
  supplies `test_battery` at 72% Discharging with AC offline, then at 85%
  Charging with AC online. The desktop state hook and real QEMU screendumps
  (`build/laptop-test/battery-discharging.png`, `battery-charging.png`) are
  checked. This also guards the bug where `test_usb` online=1 wrongly set
  AC online; only `type == "mains"` counts.
- **Wi-Fi picker against a simulated AP**: `mac80211_hwsim radios=2` creates
  `wlan0` (station) and `wlan1` (AP); `hostapd` runs a WPA2-PSK AP named
  `RigelTestAP` on `wlan1`, and a tiny guest Python DHCP server serves
  `10.42.0.1/24`. The desktop Settings picker is driven with real QEMU
  monitor key events: `R` scan, Enter on `RigelTestAP`, type the passphrase,
  Enter connect. The test checks the password prompt, connected SSID and IPv4
  address log/state, the saved `.psk` file (root, mode 600, non-empty),
  `rigel-wifi status` as user `rigel`, and that `wlan0` gets a DHCP IPv4 lease
  and default route. iwd starts when the picker scans; it initially clears the
  AP interface's test IP (because iwd takes ownership of all wlan netdevs), so
  the test restores the AP's test address/route after iwd starts.
- **Virtual touchpad**: `/tmp/rigel_touchpad.py` creates a uinput device named
  `Rigel Test Touchpad`. Tap at delta (+642, +22) opens Settings and checks
  tap-to-click; defaults are ON; Space toggles Natural scroll off, two-finger
  scroll produces nonzero deltas with `natural=0`, Space toggles it back on,
  and the second scroll produces `natural=1` deltas. A bug where the second
  hotplugged device's first frame could be missed was fixed by tracking finger
  positions independent of tracking IDs and clearing slots on touch release.
- **OSD**: brightness 225/224 and volume 115/114 are sent through a uinput
  keyboard (QEMU's PS/2 table has no brightness keys). The test checks the
  desktop log, state hook (`OSD_VISIBLE=1`, kind, value), screenshots and that
  down keys lower the level.
- **Suspend/resume/lock**: the live user gets a test password via base64 on
  the serial console; a uinput SW_LID=1 switch event makes the desktop call
  `rigel-hw suspend`, and the test waits for QEMU monitor runstate `suspended`,
  then sends `system_wakeup`. If QEMU 11 still reports `paused (suspended)`
  after 2.5 s, the test sends a `sendkey shift` monitor key event (QEMU's input
  path requests wakeup; a modifier adds no text to the password field). After
  the serial shell settles, it checks the lid-close/suspending/resumed-locked
  log lines, `LOCKED=1`, rejects
  `wrongpass`, accepts the correct password, checks `LOCKED=0`, and saves
  lock-screen/after-unlock screenshots. The test also checks neither test
  password appears in the serial log.

## 8. ISO and version

- Version 0.22 "Laptop Hardware Pass" is applied to `arch/profiledef.sh`
  (`iso_label="RIGEL_022"`, `iso_version="0.22"`), `/etc/os-release`
  (`PRETTY_NAME="Rigel 0.22"`, `VERSION="0.22 (Laptop Hardware Pass)"`,
  `VERSION_CODENAME="Laptop Hardware Pass"`, privacy URL this file), issue,
  motd, boot menus, live user files, helper messages, installer finish,
  scripts/tests, `linux/desktop/Cargo.toml` (`0.22.0`) and the desktop
  fallback version. Setup and installer version gates accept 0.18-0.22; the
  codename map keeps 0.21 "Store and Browser" and defaults to 0.22.
- `build/rigel-desktop`: 2,171,832 bytes static-pie musl; `--selftest` prints
  `RIGEL_LINUX_SELFTEST_PASS`.
- `build/rigel-arch.iso`: **1,736,343,552 bytes**, SHA-256
  **`9379e2ca7e9de79744ca9a85d2aa31da77fb380bffabacf7c77f7451c899141d`**.
- Contains `linux-firmware*`, iwd/iw/hostapd, brightnessctl/alsa-utils,
  `/usr/bin/rigel-wifi`, `/usr/bin/rigel-hw`, `/usr/bin/rigel-net`, the iwd
  config, udev wakeup rule and targeted installed-system sudoers rule, plus
  all 0.21 Store/Browser/Terminal/installer content.

## 9. Real hardware still needed

The QEMU test proves the desktop code paths, but these need a real x86_64
laptop:

- **Firmware and drivers**: real Intel/AMD/Realtek/Broadcom/Atheros/MediaTek
  Wi-Fi, Bluetooth and GPU firmware loading, rfkill switches and suspend
  firmware re-initialisation.
- **Wi-Fi**: real access-point scan/association/WPA2/WPA3 behaviour, signal
  strength, regulatory domain and roaming; the test uses hwsim + hostapd + a
  tiny DHCP server, not a physical radio.
- **Touchpad**: real touchpad event timing, clickpads/physical buttons,
  palms, edge cases and device quirks; the test uses uinput MT events with
  default ON toggles.
- **Battery/lid/power**: real ACPI battery and AC adapter readings, lid
  switch, keyboard/lid wake sources, S3 or s2idle behaviour and firmware
  suspend; the test uses kernel `test_power`, a uinput lid switch and QEMU
  `system_wakeup` (plus a modifier key event when QEMU 11 leaves the VM
  suspended).
- **Backlight/audio**: real `/sys/class/backlight`/`brightnessctl` and ALSA
  mixer controls; QEMU exercises the state-file fallback plus OSD rendering.
- **Display**: native panel resolution, DRM/KMS drivers, scaling/rotation and
  brightness on real panels.
- **Installed system**: GRUB UEFI/BIOS boot on real firmware (Secure Boot off
  for now), USB install, and the installed-system targeted sudoers plus lock
  screen on real hardware. QEMU installer/ISO suites cover the code but not
  physical firmware.

These items are intentionally not claimed as verified. Milestone 22's
software pass is complete and QEMU-tested; a physical-laptop tester pass and
hardware compatibility list remain open in `ROADMAP.md`.
