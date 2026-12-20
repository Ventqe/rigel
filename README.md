<p align="center">
  <img src="https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-banner.svg" alt="Rigel: a private OS for people who code. A graphite star atlas banner with a white and grey four-point star and keyhole." width="100%">
</p>

<p align="center"><strong>Arch underneath. A Rust desktop on top. The network stays off until you say so.</strong></p>

- **What it is.** Arch Linux with its own Rust desktop: a real terminal, a 54-app Store wired to `pacman`, and a WebKit browser.
- **Who it is for.** Developers who want a clean machine, not a platform.
- **Why it is different.** Offline at boot. No accounts, no telemetry. Your home locked with the password you already type.

Current release: **0.22 "Laptop Hardware Pass"** on `main` at `97908cb`. [Release notes](https://github.com/Ventqe/rigel/blob/main/docs/ROUND22.md). The black and white GUI is on branch `mono`, not merged. [Website](https://rigel-1539b2.freebuff.site): real captures, the desktop layout and a 0.21 quick reference.

## New in 0.22

- `linux-firmware` with Intel, AMD, NVIDIA, Atheros, Broadcom, Realtek and MediaTek firmware for Wi-Fi, Bluetooth and graphics, loaded from the local disk only.
- A Wi-Fi picker in the new Settings window (`Alt+6`), built on `iwd`. The network stays off by default at boot.
- Touchpad support: tap to click and two-finger scroll when a touchpad is found, on by default, with toggles in Settings. Brightness and volume keys, each with a small on-screen indicator.
- Lid-close suspend and resume, with a password lock screen after resume, and a top-bar battery indicator with percent and charging state.

## See it

Real captures from branch `mono`, not mockups; that black and white restyle is not in 0.22 yet.

![Black and white Rigel desktop with Terminal, Files and Edit](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-desktop.png)
*The desktop at rest: top bar, Terminal, Files, Edit and the `NET OFF` badge.*

![htop running in Rigel Terminal beside Files and Edit](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-terminal-htop.png)
*`htop` in Rigel Terminal, a real terminal emulator on a pty, with `NET ON`.*

![Rigel Store with ripgrep installed](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-store.png)
*Rigel Store: 54 curated apps, installed through real `pacman`, no account and no telemetry.*

![Rigel Setup on the Network choice step](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-setup.png)
*First-boot setup asks about the network first, with Keep it offline selected.*

![Rigel Browser start page that reads Private by default](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-browser-start.png)
*Rigel Browser start page: nothing goes on the network until you open a page.*

![Rigel Browser showing the Network is off page](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-browser-offline.png)
*With the network off, Rigel Browser shows this page and sends no request.*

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
Rigel apps (Rust)
  rigel-desktop: top bar, Terminal, Files, Edit, Store, Setup, Installer, Settings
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

- No GUI login or manual lock hotkey yet. Login is a text prompt on `tty1`. The lock screen covers resume from suspend only.
- No firewall yet.
- Only home is encrypted. Root is unencrypted ext4, there is no recovery key yet, and Secure Boot is not signed.
- The live image is not the installed system. User `rigel` has passwordless sudo, a root rescue shell listens on the serial console, and changes live in RAM. Do not enter real secrets there.
- No external security review yet.

## Quick start

**In the live image.** It boots to the Rigel desktop as user `rigel`. Rigel Setup opens on first boot. Open Terminal for these commands. The installer opens from the Finish screen, or with `rigel-install`.

| Command | What it does |
| --- | --- |
| `rigel-net status` | Shows `NET OFF`, `NET IDLE` or `NET ON`, with the interface and IPv4 address. |
| `rigel-net on` | Brings up the first non-loopback interface, starts `dhcpcd` and waits for a lease. |
| `rigel-setup` | Reopens setup: network, coding profile, privacy, Claude Code and Codex. |
| `rigel-store` | Opens Store. Add `search`, `info`, `install` or `remove` for the CLI. |
| `rigel-browser` | Opens when an X11 or Wayland display exists. |
| `pacman -Q` | Lists installed packages. |

**Build the ISO.** The 0.22 build is 1,736,343,552 bytes, SHA-256 `9379e2ca7e9de79744ca9a85d2aa31da77fb380bffabacf7c77f7451c899141d`. The script verifies an Arch bootstrap rootfs, runs real `mkarchiso` in a user-namespace chroot and writes `build/rigel-arch.iso` (not committed).

```sh
./scripts/build_arch_iso.sh    # writes build/rigel-arch.iso
./run.sh arch                  # boots the live ISO in QEMU
```

**Run the tests.** 0.22 results:

| Suite | Result |
| --- | --- |
| Desktop unit tests (Terminal, Store, Laptop) | 44/44 |
| Browser unit tests | 32/32 |
| Store catalogue (`verify_store_catalogue.py`) | 54/54 |
| Laptop hardware QEMU | 49/49 |
| Live ISO QEMU, BIOS and UEFI | 164/164 |
| Installer QEMU, BIOS and UEFI | 84/84 |
| Store QEMU | 23/23 |
| Browser QEMU | 16/16 |

Test entry points: `cargo test --manifest-path linux/desktop/Cargo.toml`, `./scripts/build_browser.sh`, `python3 scripts/verify_store_catalogue.py`, then the QEMU scripts in `scripts/` (`laptop_test.sh`, `arch_test.sh`, `install_test.sh`, `store_qemu_test.sh`, `browser_test.sh`; set `RIGEL_SKIP_ARCH_BUILD=1` to reuse a built ISO).

## Status, limits and roadmap

`main` is 0.22 "Laptop Hardware Pass" at `97908cb`: Arch, a real terminal, a Store that installs through `pacman`, a WebKit browser and the laptop hardware pass above. Not a daily driver yet.

- **Tested in QEMU only.** Wi-Fi, Bluetooth, touchpad, battery, backlight, suspend and USB install are untested on real hardware. No physical laptop pass yet.
- **No public ISO download yet.** Build it from source with `./scripts/build_arch_iso.sh`.
- **The black and white GUI is on branch `mono`, not merged.** The real Wayland display session is in progress. The browser is tested under Xvfb because the framebuffer desktop has no X11 or Wayland session.
- **Browser engine is WebKitGTK 4.1, not Servo.** The `servo-backend` flag is blocked for now.
- **Store has no cancel during `pacman`.** Only `ripgrep` through the window and `bat` through the CLI were installed and removed in QEMU. AUR and Flatpak paths are untested.

| Stage | What lands | Status |
| --- | --- | --- |
| 0.21 | Store and Browser on the real Terminal, installer and setup wizard | Done |
| 0.22 | Laptop Hardware Pass: firmware, Wi-Fi picker, touchpad, OSD, suspend and lock, battery | Done in QEMU; real hardware untested |
| M23 | Agent hub and signed packs, network panel, lock screen polish, terminal polish, external security review | Planned |
| 1.0 | Signed release, recovery key, optional encrypted root, dual boot, reproducible build and stable docs | Planned |

The full milestone list is in [docs/ROADMAP.md](docs/ROADMAP.md).

## FAQ

**Why Arch?** Rigel should not rebuild a userland it can inherit. Arch gives it a current kernel, systemd, `pacman` and the `core` and `extra` repos. Rigel adds the Rust desktop, the privacy defaults and guided setup on top.

**Why is the browser WebKit and not Servo?** WebKitGTK 4.1 is packaged in Arch and embeds today. Servo has no prebuilt embeddable library and takes hours to build cold. The `servo-backend` flag stops the build with that reason, and Firefox stays installed as the fallback.

**Does it work on laptops yet?** Not on real hardware yet. 0.22 adds the laptop hardware pass and passes the QEMU tests, but no physical laptop pass is done.

**Can I use it without a GPU?** Yes. The Rigel desktop draws straight to the Linux framebuffer in software, with no GPU, X11 or Wayland. You lose GPU acceleration and browser media codecs and DRM.

**When can I download it?** There is no public ISO yet, and no date is promised. Build one from source with `./scripts/build_arch_iso.sh`. The road runs through M23 to a signed 1.0.

## Links

- [Rigel website](https://rigel-1539b2.freebuff.site): real captures, the desktop layout and a 0.21 quick reference.
- [Rigel Roadmap](docs/ROADMAP.md)
- [Rigel 0.20 release notes: Real Terminal](docs/ROUND20.md)
- [Rigel 0.21 release notes: Store and Browser](docs/ROUND21.md)
- [Rigel Store notes](docs/ROUND-STORE.md) and [Rigel Browser notes](docs/ROUND-BROWSER.md)

MIT License. Copyright (c) 2026 Mark Sikorski (Ventqe). See [LICENSE](LICENSE).
