<p align="center">
  <img src="https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-mark.svg" alt="Rigel star and keyhole mark" width="120">
</p>

<h1 align="center">Rigel</h1>

<p align="center"><strong>A private, Arch-based Linux distro for people who code.</strong></p>

Rigel exists to make coding and privacy the default: a real Arch Linux base, a desktop a beginner can use, and a small Rust stack built to stay light and responsive.

![Rigel Terminal running htop, with Files and Edit open](https://raw.githubusercontent.com/Ventqe/rigel/readme/docs/assets/rigel-terminal-htop.png)

*Rigel Terminal running `htop`, with Files and Edit open. QEMU capture from the 0.20 desktop.*

**Rigel 0.21** boots from a live Arch Linux image into the Rigel desktop, installs to disk with an encrypted home, and keeps networking off until you turn it on.

## What is in 0.21

| Part | What it does |
| --- | --- |
| **Rust desktop** | Top bar with app buttons and a live network badge, plus windows for Terminal, Files, Edit and Store. The setup wizard and installer use the same toolkit. It draws directly to the Linux framebuffer. |
| **Real terminal** | A VT/xterm-compatible terminal on a real bash pty. Runs vim, htop, less, fzf, tmux, Claude Code and Codex, with 256-colour and truecolor output, copy and paste, 2000 lines of scrollback, mouse reporting and window resize. |
| **Rigel Store** | A 54-app verified catalogue across Coding, Browsers, Privacy, Media, Office and Utilities. Each entry has a real "Written in Rust" or "Standard app" badge. Install and remove use real `pacman`. No account or telemetry. |
| **Rigel Browser** | A separate Rust browser on WebKitGTK 4.1 with tabs, bookmarks, history, find, downloads, tracker blocking and a local "Network is off" page. Firefox stays installed as the fallback. A `servo-backend` flag exists but is blocked for now. |
| **Setup wizard** | First-boot setup for network choice, coding profile and privacy. With the network on, it installs the official Claude Code and Codex npm packages and checks that they run. It never asks for API keys or tokens. |
| **Disk installer** | Writes a GPT disk and installs GRUB for UEFI or BIOS. Home is LUKS2-encrypted with your login password by default, root is locked, and `sudo` asks for your password. |
| **Privacy defaults** | Networking starts off after every boot until `rigel-net on` or the top-bar badge. No telemetry, no accounts and no stored secrets. |

## Try it in the live image

The live image boots to the Rigel desktop as user `rigel`. Open Terminal and run:

| Command | What it does |
| --- | --- |
| `rigel-net status` | Shows `NET OFF`, `NET IDLE` or `NET ON`, with the interface and IPv4 address. Networking starts off after every boot. |
| `rigel-net on` | Brings up the first non-loopback interface, starts `dhcpcd` on demand and waits for an IPv4 lease. |
| `rigel-setup` | Reopens the setup wizard to choose networking, a coding profile, privacy options and optional Claude Code and Codex installs. |
| `rigel-store` | Opens Rigel Store in the running desktop. Add `search ripgrep`, `info ripgrep`, `install ripgrep` or `remove ripgrep` to use the same Store code from the command line. |
| `rigel-browser` | Starts Rigel Browser when an X11 or Wayland display exists. On the framebuffer desktop it prints a plain no-display message; Firefox is the fallback. |
| `claude --version` | Prints the installed Claude Code version after setup installs it with the network on. |
| `codex --version` | Prints the installed Codex CLI version after setup installs it with the network on. |
| `pacman -Q` | Lists installed packages. The local pacman databases work offline; installs need the network on. |

The installer is available from the setup wizard's Finish screen or with `rigel-install`. Live session changes stay in RAM and disappear on power-off, so do not enter real secrets on the live image.

## How the build works

The build scripts are in `scripts/`. They build the desktop, the browser, the Arch live ISO and the headless QEMU tests.

```sh
./scripts/build_arch_iso.sh    # builds build/rigel-arch.iso
./run.sh arch                  # boots the live ISO in QEMU
```

`build_arch_iso.sh` downloads and checksum-verifies an Arch Linux bootstrap rootfs, runs the real `mkarchiso` inside a user-namespace chroot, and writes `build/rigel-arch.iso`. The ISO is not committed to git.

### Tests on 0.21

| Suite | Command | Result |
| --- | --- | --- |
| Desktop unit tests (Terminal and Store) | `cargo test --offline --manifest-path linux/desktop/Cargo.toml` | 38/38 |
| Browser unit tests | `./scripts/build_browser.sh` | 32/32 |
| Live ISO QEMU, BIOS and UEFI | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh` | 164/164 |
| Installer QEMU, BIOS and UEFI | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh` | 84/84 |
| Store QEMU | `./scripts/store_qemu_test.sh` | 23/23 |
| Browser QEMU | `./scripts/browser_test.sh` | 16/16 |

## Status and limits

- Rigel 0.21 is tested in QEMU only, under SeaBIOS and UEFI/OVMF. There has been no physical laptop pass yet. Wi-Fi, touchpad, suspend and firmware are untested, and `linux-firmware` is not in the image.
- There is no public ISO download yet. Build it from source with `./scripts/build_arch_iso.sh`.
- Rigel Browser uses WebKitGTK 4.1, not Servo. The Servo feature flag stops the build for now. The browser was tested under Xvfb in QEMU because the Rigel desktop has no X11 or Wayland session.
- Rigel Store cannot cancel a running `pacman` install or remove. Only `ripgrep` through the window and `bat` through the CLI were installed and removed in QEMU. Other catalogue entries passed metadata checks, and the AUR and Flatpak paths are untested.
- Only the home partition is encrypted. Root is unencrypted ext4 and Secure Boot is not signed. The installer erases the whole chosen disk. The live image has passwordless sudo for user `rigel` and a root rescue shell on the serial console.

## Roadmap

| Stage | Focus | Status |
| --- | --- | --- |
| 0.21 | Store and Browser on top of the real Terminal, installer and setup wizard | Done |
| 0.22 (M22) | Real laptop hardware pass: firmware, Wi-Fi, touchpad, battery, brightness, suspend and resume | Next |
| M23 | Agent hub and signed packs, firewall and network panel, lock screen, terminal polish, external security review | Planned |
| 1.0 | Signed release, recovery key, optional encrypted root, dual-boot guidance, reproducible build and stable docs | Planned |

The full milestone list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md).

## Links

- [Rigel Roadmap](docs/ROADMAP.md)
- [Rigel 0.20 release notes: Real Terminal](docs/ROUND20.md)
- [Rigel 0.21 release notes: Store and Browser](docs/ROUND21.md)
- [Rigel Store notes](docs/ROUND-STORE.md) and [Rigel Browser notes](docs/ROUND-BROWSER.md)
- [MIT License](LICENSE): Copyright (c) 2026 Mark Sikorski (Ventqe)
- Website: coming soon. The link will be added here when it is live.
