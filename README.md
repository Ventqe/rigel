<p align="center">
  <img src="https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-banner.svg" alt="Rigel: a private OS for people who code. A graphite star atlas banner with a teal four-point star and keyhole." width="100%">
</p>

<p align="center"><strong>Arch under the hood. A Rust desktop on the screen. The network stays off until you say so.</strong></p>

**What it is.** An Arch Linux distro with its own small Rust desktop, a real terminal, a Store with 54 curated apps that calls `pacman`, and a browser of its own.

**Who it is for.** People who write code and want a clean machine, not a platform. You turn things on when you need them.

**Why it is different.** It boots with the network off, ships no accounts or telemetry, and encrypts your home with the login password you already type.

[See it](#see-it) / [Use it](#what-it-feels-like-to-use-it) / [Stack](#the-stack) / [Privacy](#privacy-is-the-default) / [Build it](#quick-start) / [Status](#status-limits-and-roadmap) / [FAQ](#faq)

## See it

Real captures from QEMU, not mockups. Some were taken on earlier releases; each caption says which.

![Rigel Terminal running htop, with Files and Edit open](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-terminal-htop.png)

*0.20 capture. `htop` in Rigel Terminal, with Files and Edit beside it.*

![Rigel Store with ripgrep installed](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-store.png)

*0.18 capture. Rigel Store with `ripgrep` installed through real `pacman`; the Store shipped in 0.21.*

![Rigel Browser showing example.com](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-browser.png)

*QEMU/Xvfb capture. Rigel Browser on `example.com`, rendered with WebKitGTK 4.1; shipped in 0.21.*

![Rigel Setup first-boot wizard](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-setup.png)

*0.18 capture. Rigel Setup: network choice, coding profile, agents and privacy on first boot.*

![Vim running in Rigel Terminal](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-terminal-vim.png)

*0.20 capture. Vim in Rigel Terminal, on the live Arch image.*

![Rigel desktop with networking off](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-desktop.png)

*0.18 capture. The Rigel desktop at rest: top bar, Terminal, Files and Edit, network off.*

## What it feels like to use it

### Turn the network on

```sh
$ rigel-net status
NET OFF: eth0 is down (no DHCP client, no traffic)

$ rigel-net on
NET ON: eth0 is up, IPv4 10.0.2.15/24 (DHCP via dhcpcd)
```

That is the usual QEMU user-network lease. Nothing starts at boot.

### Install something through the Store

```sh
$ rigel-store search ripgrep
ripgrep | Coding / Tools | Arch official | Fast recursive search tool that respects gitignore.

$ rigel-store install ripgrep
Installing ripgrep (Written in Rust)...
==> Refreshing package lists (pacman -Sy --noconfirm)
...
==> Installing ripgrep (pacman -S --noconfirm --needed ripgrep)
...
==> Checking that ripgrep is installed
Installed ripgrep. Command: rg
```

Rigel Store carries 54 curated apps across six categories, each with a "Written in Rust" or "Standard app" badge. The `...` lines stand for pacman's own progress output. With the network off, the Store refuses the install and tells you to run `rigel-net on`.

### Open the browser

```sh
$ rigel-browser --version
Rigel Browser 0.1.0 (WebKitGTK 4.1 engine; Servo backend planned)

$ rigel-browser
rigel-browser: no display server found (DISPLAY and WAYLAND_DISPLAY are not set).
...

$ xvfb-run -s "-screen 0 1280x800x24" rigel-browser --url https://example.com
RIGEL_BROWSER_READY engine=webkitgtk-4.1
RIGEL_BROWSER_LOADED url=https://example.com/ title=Example Domain
```

The framebuffer desktop has no X11 or Wayland yet, so the browser prints its no-display note there. The note continues with a command hint and exits with code 3. The live test gives the browser a display with Xvfb and checks the load. Firefox is the fallback.

### Check the agents

```sh
$ claude --version
2.1.353 (Claude Code)

$ codex --version
codex-cli 0.179.0
```

These are the pinned official npm versions that `rigel-setup` installs into `~/.local` when you turn networking on and choose the agent profile. Rigel never asks for API keys or tokens; you sign in yourself.

## The stack

```text
                    firmware: BIOS / UEFI
                              |
          live ISO: SYSLINUX / systemd-boot
          installed: GRUB
                              |
                              v
                     Arch Linux base
             kernel / systemd / pacman / core + extra
                              |
                       Rigel apps (Rust)
  rigel-desktop  top bar, Terminal, Files, Edit,
                 Store, Setup, Installer
  rigel-browser  WebKitGTK 4.1, separate process
                 (X11 or Wayland; Xvfb in tests)
                              |
                              v
             agents in Terminal: Claude Code, Codex
            installed on demand by rigel-setup
```

## Privacy is the default

Rigel starts with the network off. Not a prompt you can click through. The interfaces are down, no DHCP client runs, and the top bar reads `NET OFF` until you turn it on.

- **Networking stays off after every boot.** `systemd-networkd` and `dhcpcd` are masked and `NetworkManager` is not installed. `rigel-net on` or the top bar badge is the only switch.
- **No telemetry, no accounts, no crash reporter.** The Store has no accounts, telemetry or background network code. The browser sends no request until you open a page, uses an ephemeral session and an honest `RigelBrowser/0.1` user agent, and shows a local "Network is off" page while the link is down.
- **Installed home is LUKS2 with your login password.** Root is locked. `sudo` asks for your password. There is no automatic login.
- **Setup never asks for API keys or tokens.** It installs Claude Code and Codex from official pinned npm packages only when you turn networking on and choose them. You sign in yourself in Terminal.
- **The Store and browser are local by default.** Store traffic starts only when you install a package. The browser has no account or sync and carries a small third-party tracker blocklist.

**What is still missing.**

- No GUI lock screen or GUI login yet. Installed Rigel logs in at a text prompt on `tty1`, then starts the desktop. Lock screen polish is planned after 0.22.
- No firewall in 0.21 yet.
- Only home is encrypted. Root is unencrypted ext4, there is no recovery key yet, and Secure Boot is not signed.
- The live image is not the installed system. User `rigel` has passwordless sudo, a root rescue shell listens on the serial console, and changes live in RAM. Do not enter real secrets there.
- No external security review yet.

## Quick start

### In the live image

The live image boots to the Rigel desktop as user `rigel`. On first boot, Rigel Setup opens in front. Open Terminal when you want to try the commands below.

| Command | What it does |
| --- | --- |
| `rigel-net status` | Shows `NET OFF`, `NET IDLE` or `NET ON`, with the interface and IPv4 address. |
| `rigel-net on` | Brings up the first non-loopback interface, starts `dhcpcd` and waits for a lease. |
| `rigel-setup` | Reopens setup: network, coding profile, privacy, Claude Code and Codex. |
| `rigel-store` | Opens Store. Add `search`, `info`, `install` or `remove` for the CLI. |
| `rigel-browser` | Opens when an X11 or Wayland display exists. The framebuffer desktop has neither; Firefox is the fallback. |
| `claude --version` | Prints the Claude Code version after setup installs it. |
| `codex --version` | Prints the Codex CLI version after setup installs it. |
| `pacman -Q` | Lists installed packages. The local database works offline; installs need the network. |

The installer opens from the Finish screen in setup, or with `rigel-install`. Live changes stay in RAM and disappear on power-off.

### Build the ISO

```sh
./scripts/build_arch_iso.sh    # writes build/rigel-arch.iso
./run.sh arch                  # boots the live ISO in QEMU
```

Build scripts live in `scripts/`. `build_arch_iso.sh` downloads and checksum-verifies an Arch bootstrap rootfs, runs real `mkarchiso` in a user-namespace chroot, and writes `build/rigel-arch.iso` (about 928 MiB for 0.21). The ISO is not committed.

### Run the tests

| Suite | Result |
| --- | --- |
| Desktop unit tests (Terminal and Store) | 38/38 |
| Browser unit tests | 32/32 |
| Live ISO QEMU, BIOS and UEFI | 164/164 |
| Installer QEMU, BIOS and UEFI | 84/84 |
| Store QEMU | 23/23 |
| Browser QEMU | 16/16 |

```sh
# desktop unit tests (Terminal and Store)
cargo test --offline --manifest-path linux/desktop/Cargo.toml
# browser unit tests
./scripts/build_browser.sh
# live ISO in QEMU, BIOS and UEFI
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh
# installer in QEMU, BIOS and UEFI
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh
# Store in QEMU
./scripts/store_qemu_test.sh
# Browser in QEMU
./scripts/browser_test.sh
```

## Status, limits and roadmap

Rigel 0.21 is a real Arch system with a real terminal, a Store that installs through `pacman`, and a WebKit browser once it has a display. It is not a daily driver yet.

- **Tested in QEMU only.** SeaBIOS and UEFI/OVMF. No physical laptop pass yet. Wi-Fi, touchpad, suspend, brightness and firmware are untested, and `linux-firmware` is not in the image.
- **No public ISO download yet.** Build it from source with `./scripts/build_arch_iso.sh`.
- **Browser engine is WebKitGTK 4.1, not Servo.** The `servo-backend` flag is blocked for now. The browser is tested under Xvfb because the framebuffer desktop has no X11 or Wayland session.
- **Store has no cancel during `pacman`.** Only `ripgrep` through the window and `bat` through the CLI were installed and removed in QEMU. AUR and Flatpak paths are untested.

| Stage | What lands | Status |
| --- | --- | --- |
| 0.21 | Store and Browser on the real Terminal, installer and setup wizard | Done |
| 0.22 | Laptop hardware pass: firmware, Wi-Fi, touchpad, battery, brightness, suspend and resume | Next |
| M23 | Agent hub and signed packs, network panel, lock screen, terminal polish, external security review | Planned |
| 1.0 | Signed release, recovery key, optional encrypted root, dual boot, reproducible build and stable docs | Planned |

The full milestone list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md).

## FAQ

**Why Arch?**

A small distro should not rebuild a userland it can inherit. Arch gives Rigel a current kernel, systemd, `pacman` and the `core` and `extra` repositories. Rigel adds the Rust desktop, the privacy defaults and the guided setup on top of a base developers already know how to inspect.

**Why is the browser WebKit and not Servo?**

WebKitGTK 4.1 is packaged in Arch and embeds today. Servo 0.9 has no prebuilt embeddable library; Arch ships only the `servoshell` demo, and a cold Servo build takes hours. The `servo-backend` Cargo feature exists but stops the build with that reason. Firefox stays installed as the fallback.

**Does it work on laptops yet?**

Not yet. Rigel 0.21 is tested in QEMU under BIOS and UEFI only. There has been no physical laptop pass. Firmware, Wi-Fi, touchpad, battery, brightness and suspend are untested, and `linux-firmware` is not in the image. That is the next milestone, 0.22.

**Can I use it without a GPU?**

Yes. The Rigel desktop draws straight to the Linux framebuffer in software. It does not need a GPU, X11 or Wayland. The trade-off is no GPU acceleration and no browser media codecs or DRM, and real laptop graphics are still untested.

**When can I download it?**

There is no public ISO yet, and no date is promised. Build it from source with `./scripts/build_arch_iso.sh`. The road goes through the 0.22 laptop pass, then the M23 agent hub and signed packs, then a signed 1.0 release.

## Links

- [Rigel Roadmap](docs/ROADMAP.md)
- [Rigel 0.20 release notes: Real Terminal](docs/ROUND20.md)
- [Rigel 0.21 release notes: Store and Browser](docs/ROUND21.md)
- [Rigel Store notes](docs/ROUND-STORE.md) and [Rigel Browser notes](docs/ROUND-BROWSER.md)
- Website: coming soon. The link goes here when it is live.

Rigel starts with the network off. Everything after that is your call.

MIT License. Copyright (c) 2026 Mark Sikorski (Ventqe). See [LICENSE](LICENSE).
