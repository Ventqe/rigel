<p align="center">
  <img src="https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-banner.svg" alt="Rigel: a private OS for people who code. A graphite star atlas banner with a white and grey four-point star and keyhole." width="100%">
</p>

<p align="center"><strong>Arch underneath. A Rust desktop on top. The network stays off until you say so.</strong></p>

- **What it is.** Arch Linux with its own Rust desktop: a real Wayland session, a real terminal, Files, Edit, a 54-app Store wired to `pacman`, and a WebKit browser.
- **Who it is for.** Developers who want a clean machine, not a platform.
- **Why it is different.** Offline at boot. No accounts, no telemetry. Your home locked with the password you already type.

Current release: **0.24 "Monochrome"** on `main` at `b6ddef4`. [0.24 release notes](https://github.com/Ventqe/rigel/blob/main/docs/ROUND24.md). 0.24 is a black and white restyle over 0.23 "Real Display Session" (`7174a13`), which added the real Wayland desktop. 0.22 "Laptop Hardware Pass" (`97908cb`) came before it. [Website](https://rigel-1539b2.freebuff.site): older captures and 0.22 text.

## New in 0.24

- **Real Wayland display session.** `rigel-session` starts labwc 0.20 on DRM/KMS. A persistent top bar holds the wordmark, Menu, Terminal, Files, Edit, Store, Settings, Browser, clock, NET badge and battery badge. The launcher opens with `Win+D`, toasts sit in the lower right, and brightness and volume keys show a centred on-screen indicator.
- **Real windows.** Terminal, Files, Edit, Store, Setup, Installer, Settings (`Alt+6`: Wi-Fi picker and Touchpad toggles) and Rigel Browser run as Wayland windows. The single-window framebuffer desktop stays as a fallback when no usable `/dev/dri` node exists.
- **One monochrome theme.** `linux/desktop/src/theme.rs` is the single source of colour, type and spacing. Every surface uses neutral greys, white and black only: square corners, 1 px hairlines, no shadows, one monospace type scale. Status is shown as words (`NET ON`, `NET OFF`, `CHG`, `DISCHG`, `FULL`, `AC`), not colour dots.
- **Lock screen.** `rigel-lock` uses ext-session-lock and checks the login password through PAM. It locks on `Win+L` or `Ctrl+Alt+L` and before and after lid-close suspend.
- **No 0.23 or 0.22 behaviour removed.** 0.23 added the real session, lock screen, toasts, Settings window and browser in the session. 0.22 added the `linux-firmware` set, the Wi-Fi picker on `iwd` (the network still starts off at boot), touchpad tap and two-finger scroll, brightness and volume keys, suspend and resume with lock, and the battery badge. Browser is WebKitGTK 4.1, not Servo.

## See it

Captures from the final 0.24 ISO in QEMU. The first eight are from the real Wayland session. The Settings title-bar subtitle clips its last characters in these captures; see the limits section.

![The real Wayland session with Terminal, Files and Edit windows and a NET OFF top bar](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-desktop.png)
*The real Wayland session: top bar with Menu, apps, clock and NET OFF, with Terminal, Files and Edit as separate windows.*

![Settings window in the Wayland session with the Wi-Fi picker and Touchpad toggles](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-settings.png)
*Settings in the session: Wi-Fi picker and Touchpad toggles (tap to click, two-finger scroll, Natural scroll).*

![htop running in Rigel Terminal as a window in the Wayland session](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-htop.png)
*`htop` in Rigel Terminal, a real terminal emulator, as a window in the session.*

![Rigel Browser on example.com in the Wayland session with the NET ON badge](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-browser.png)
*Rigel Browser on `example.com` in the session, with `NET ON`, an ephemeral session and no saved history.*

![Rigel Browser start page as a window in the Wayland session with the History menu open](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-browser-menu.png)
*Rigel Browser start page with the History menu open: private by default, and nothing goes on the network until you open a page.*

![Volume indicator at 55 percent and a no audio device toast in the Wayland session](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-toast.png)
*The volume indicator and a toast. QEMU has no audio device, so the toast says so.*

![Rigel lock screen asking for the password below the RIGEL star](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-lock.png)
*The lock screen: Screen locked, type your password and press Enter.*

![Rigel 0.24 Wayland session booted under UEFI in QEMU](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-session-uefi.png)
*The same session booted under UEFI.*

The next two captures are from the fallback framebuffer desktop in the laptop QEMU suite. The access point and touchpad are simulated test devices.

![Fallback desktop Settings window with Wi-Fi connected to a test access point, battery at 85 percent charging](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-laptop-wifi-connected.png)
*Fallback desktop in QEMU: connected to the simulated test access point, with the battery badge at `85% CHG`.*

![Fallback desktop Settings window with one scanned test network and the Touchpad pane](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-laptop-settings-touchpad.png)
*Fallback desktop in QEMU: one scanned test network and the Touchpad pane with the simulated test touchpad.*

![Rigel Store with ripgrep installed](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-store.png)
*Rigel Store in the session: 54 curated apps, installed through real `pacman`, no account and no telemetry.*

![Rigel Setup privacy step in the Wayland session](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-setup.png)
*Rigel Setup, step 5 of 6 (Privacy), inside the real session.*

## What it feels like to use it

**Network.**

```sh
$ rigel-net on
NET ON: eth0 is up, IPv4 10.0.2.15/24 (DHCP via dhcpcd)
```

**Store.** 54 curated apps across six categories, installed through real `pacman`:

```sh
$ rigel-store search ripgrep
ripgrep | Coding / Tools | Arch official | Fast recursive search tool that respects gitignore.

$ rigel-store install ripgrep
Installing ripgrep (Written in Rust)...
[pacman progress omitted]
Installed ripgrep. Command: rg
```

**Browser.** Rigel Browser 0.1.0 (WebKitGTK 4.1 engine; Servo backend planned), loading `example.com` in the QEMU test:

```text
RIGEL_BROWSER_READY engine=webkitgtk-4.1
RIGEL_BROWSER_LOADED url=https://example.com/ title=Example Domain
```

## The stack

```text
firmware: BIOS / UEFI
  live ISO: SYSLINUX / systemd-boot
  installed: GRUB
        |
        v
Arch Linux base: kernel / systemd / pacman / core + extra
        |
Rigel session (Rust)
  rigel-session: labwc 0.20 Wayland compositor on DRM/KMS, or rigel-desktop fallback
  rigel-shell: top bar, launcher, toasts, OSD, lock screen, apps as real windows
    Terminal, Files, Edit, Store, Setup, Installer, Settings
  rigel-browser: WebKitGTK 4.1, separate process
  agents in Terminal: Claude Code, Codex, installed by rigel-setup on demand
```

## Privacy is the default

Rigel starts with the network off. The interfaces are down, no DHCP client runs, and the top bar reads `NET OFF` until you turn it on.

- **Networking stays off after every boot.** `systemd-networkd` and `dhcpcd` are masked and `NetworkManager` is not installed. `rigel-net on`, the top bar badge or the Wi-Fi picker is the only switch. `iwd` starts only when you ask for it.
- **No telemetry, no accounts, no crash reporter.** The Store has no accounts, telemetry or background network code. Store traffic starts only when you install a package. The browser sends no request until you open a page, uses an ephemeral session and an honest `RigelBrowser/0.1` user agent, and shows a local "Network is off" page while the link is down.
- **Installed home is LUKS2 with your login password.** Root is locked, `sudo` asks for your password, and there is no automatic login.
- **Setup never asks for API keys or tokens.** It installs Claude Code and Codex only when you turn networking on and choose them. You sign in yourself in Terminal.

**What is still missing.**

- No GUI login. Login is a text prompt on `tty1` in installed systems. The live image logs in as `rigel` and starts the session.
- No firewall yet.
- Only home is encrypted. Root is unencrypted ext4, there is no recovery key yet, and Secure Boot is not signed.
- No XWayland. X11 apps such as Firefox need `xorg-xwayland` to show in the session; Firefox is in the menu and packages but was not run.
- The live image is not the installed system. User `rigel` has passwordless sudo, a root rescue shell listens on the serial console, and changes live in RAM. Do not enter real secrets there.
- No external security review yet.

## Quick start

**In the live image.** It boots to the real Wayland session as user `rigel`. Rigel Setup opens on first boot. Open Terminal for these commands. The installer opens from the Finish screen, or with `rigel-install`.

| Command | What it does |
| --- | --- |
| `rigel-net status` | Shows `NET OFF`, `NET IDLE` or `NET ON`, with the interface and IPv4 address. |
| `rigel-net on` | Brings up the first non-loopback interface, starts `dhcpcd` and waits for a lease. |
| `rigel-setup` | Reopens setup: network, coding profile, privacy, Claude Code and Codex. |
| `rigel-store` | Opens Store. Add `search`, `info`, `install` or `remove` for the CLI. |
| `rigel-browser` | Opens Rigel Browser in the Wayland session. |
| `rigel-install` | Opens the Installer. |
| `pacman -Q` | Lists installed packages. |

Keys: `Alt+Tab` switches windows, `Alt+F4` closes one, `Alt+1` to `Alt+6` opens an app, `Win+D` opens the launcher, and `Win+L` or `Ctrl+Alt+L` locks the session.

**Build the ISO.** The 0.24 build is 1,739,259,904 bytes, SHA-256 `3070e143e531bb8940de78fe1008c6b6ed541dafe75b4a674efb85f4e0cddfaa`. The script verifies an Arch bootstrap rootfs, runs real `mkarchiso` in a user-namespace chroot and writes `build/rigel-arch.iso` (not committed).

```sh
./scripts/build_arch_iso.sh    # writes build/rigel-arch.iso
./run.sh arch                  # boots the live ISO in QEMU
```

**Run the tests.** All eight suites ran on this one ISO (`build/rigel-arch.iso`) and passed:

| Suite | Result |
| --- | --- |
| Desktop unit tests | 44/44 |
| Browser unit tests | 32/32 |
| Display session QEMU (BIOS and UEFI) | 42/42 |
| Laptop hardware QEMU (fallback display) | 52/52 |
| Live Arch ISO QEMU (BIOS and UEFI) | 164/164 |
| Installer QEMU (BIOS and UEFI) | 84/84 |
| Store QEMU | 23/23 |
| Browser QEMU | 17/17 |

Test entry points: `cargo test --offline --manifest-path linux/desktop/Cargo.toml`, `./scripts/build_browser.sh`, then `RIGEL_SKIP_ARCH_BUILD=1` with `./scripts/display_test.sh`, `./scripts/laptop_test.sh`, `./scripts/arch_test.sh`, `./scripts/install_test.sh`, `./scripts/store_qemu_test.sh`, and `python3 tests/browser_qemu_test.py`.

## Status, limits and roadmap

`main` is 0.24 "Monochrome" at `b6ddef4`: the Arch base, a real Wayland session with labwc, Terminal, Files, Edit, Store, Setup, Installer, Settings, Rigel Browser, a framebuffer fallback and the full monochrome restyle. Not a daily driver yet.

- **Tested in QEMU only, with software rendering.** Every 0.24 test ran in QEMU with Mesa software rendering. No physical laptop or desktop was tested. These items are unverified on real hardware:
  - Physical GPU rendering: GLES2, DMA-BUF and real DRM/KMS drivers.
  - Physical keyboard, mouse and laptop touchpad, including tap, two-finger scroll, Natural scroll and libinput settings.
  - Real Wi-Fi firmware and radio. The picker ran against a simulated access point (`mac80211_hwsim`), hostapd and a local DHCP server.
  - Real audio output and real backlight control for the volume and brightness keys.
  - Suspend, resume and lid-close on real firmware (QEMU ACPI S3 only).
  - Battery and AC readings from a real ACPI battery.
  - Displays above 1280x800, multiple monitors, hotplug and display scaling.
  - Secure Boot (not signed) and the `sudo mkarchiso` host build path.
- **Known cosmetic bug.** The Settings title-bar subtitle clips its last characters (`Wi-Fi and touchpac-`); it is visible in the captures above. No source change was made.
- **Laptop suite runs in fallback-display mode.** The 52/52 laptop result uses `bochs-display` and the framebuffer desktop, because suspend and resume on the virtio-gpu Wayland session leaves the QEMU scanout blank on resume. Wayland laptop features are covered by the display session suite (42/42).
- **Browser engine is WebKitGTK 4.1, not Servo.** The `servo-backend` flag is blocked for now.
- **Store has no cancel during `pacman`.** Only `ripgrep` through the window and `bat` through the CLI were installed and removed in QEMU. AUR and Flatpak paths are untested.
- **Colour in content.** Web pages and terminal programs can still emit their own colours; Rigel's own chrome and local pages stay monochrome. All 26 captures in `docs/assets/` use neutral greys only, with zero colour.
- **No public ISO download yet.** Build it from source with `./scripts/build_arch_iso.sh`.

| Stage | What lands | Status |
| --- | --- | --- |
| 0.21 | Store and Browser on the real Terminal, installer and setup wizard | Done |
| 0.22 | Laptop Hardware Pass: firmware, Wi-Fi picker, touchpad, OSD, suspend and lock, battery | Done in QEMU; real hardware untested |
| 0.23 | Real Display Session: labwc Wayland session, top bar, launcher, toasts, lock screen, Settings, browser in the session | Done in QEMU; real hardware untested |
| 0.24 | Monochrome restyle across the session, apps and browser | Done in QEMU; real hardware untested |
| M25 | Agent hub and signed packs | Planned |
| 1.0 | Signed release, recovery key, optional encrypted root, dual boot, reproducible build and stable docs | Planned |

The full milestone list is in [docs/ROADMAP.md](docs/ROADMAP.md).

## FAQ

**Why Arch?** Rigel should not rebuild a userland it can inherit. Arch gives it a current kernel, systemd, `pacman` and the `core` and `extra` repos. Rigel adds the Rust session, the apps, the privacy defaults and guided setup on top.

**Why is the browser WebKit and not Servo?** WebKitGTK 4.1 is packaged in Arch and embeds today. Servo has no prebuilt embeddable library and takes hours to build cold. The `servo-backend` flag stops the build with that reason, and Firefox stays installed as the fallback.

**Does it work on laptops yet?** Not on physical hardware yet. 0.22 added the laptop pass, and 0.23 and 0.24 carry it into the real session, but every test ran in QEMU with software rendering.

**Can I use it without a GPU?** Yes. If there is no usable `/dev/dri` node, Rigel falls back to the framebuffer desktop, drawn in software with no GPU, X11 or Wayland. You lose GPU acceleration, windowed apps and the browser; those need the Wayland session.

**When can I download it?** There is no public ISO yet, and no date is promised. Build one from source with `./scripts/build_arch_iso.sh`. The road runs through M25 to a signed 1.0.

## Links

- [Rigel website](https://rigel-1539b2.freebuff.site): older captures and 0.22 text.
- [Rigel Roadmap](docs/ROADMAP.md)
- [Rigel 0.24 release notes: Monochrome](docs/ROUND24.md)
- [Rigel 0.23 release notes: Real Display Session](docs/ROUND23.md)
- [Rigel 0.22 release notes: Laptop Hardware Pass](docs/ROUND22.md)
- [Rigel 0.21 release notes: Store and Browser](docs/ROUND21.md) and [0.20: Real Terminal](docs/ROUND20.md)
- [Display session stack and limits](docs/ROUND-DISPLAY.md)
- [Rigel Store notes](docs/ROUND-STORE.md) and [Rigel Browser notes](docs/ROUND-BROWSER.md)

MIT License. Copyright (c) 2026 Mark Sikorski (Ventqe). See [LICENSE](LICENSE).
