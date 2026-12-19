# Rigel Roadmap

Rigel is a small, private operating system for people who code. It is a
learning/hobby project by Mark Sikorski (Ventqe). It is not a daily-driver
replacement for Linux or Windows yet.

Rigel started as an own-kernel project called **Aegis** (milestones 1 to 15).
Those milestones are kept in this repository as a research prototype under
`kernel/`, `src/`, `user/` and `tests/qemu_serial_test.py`. Milestone 16 made
the active direction a Linux distribution with the Rigel desktop as a Rust
userspace app (Alpine "Linux Light", preserved as history). From milestone 17
the active base is **Arch Linux**: a real Arch live ISO with systemd, pacman,
current Arch packages and privacy defaults. Milestone 18 adds the first-boot
setup wizard and real agent installs on top of that base.

## How to read this roadmap

- The order is deliberate. Do not skip a milestone unless its "done when"
  checks already pass.
- Each milestone has a size. **Small** means a few focused work sessions.
  **Medium** means several weeks of part-time work. **Large** means months of
  part-time work, or a smaller first version plus later extensions.
- No dates are promised.
- Every milestone keeps the privacy rules: no telemetry, nothing sent without
  an explicit person's action, local-only defaults, clear documentation, and
  tests that run without a screen.

---

## M1-M15: Own-kernel Aegis prototype (historical research prototype)

**Status: complete for their scope; kept as a research prototype, not the
active product path.**

These milestones built an operating system from scratch in Rust on x86_64:
boot screen and serial shell; own page tables and kernel heap; preemptive
kernel tasks; an in-memory filesystem and a persistent, passphrase-encrypted
AegisFS data disk (format v2, ChaCha20-Poly1305 with PBKDF2-HMAC-SHA256, own
unaudited crypto); PCI and an ATA PIO disk driver; PS/2 mouse; framebuffer
drawing with a back buffer and mouse cursor; the Terminal, Files and Edit
apps; a privacy-default network stack on the Intel e1000 NIC (off after every
boot); ELF64 user programs loaded from AegisFS with file syscalls; user
accounts, a login prompt and per-file permissions; `fork`, `exec`, `waitpid`,
`kill`, signals, standard streams, pipes, redirection and background jobs; and
milestone 15's Status/Privacy dashboard, network badge, permission-aware Files
actions, Edit Find/Go to line/Save As and desktop Sync.

The change notes and unverified lists are in `docs/ROUND2.md` through
`docs/ROUND15.md`. The prototype still has its own tests (`make test`, old
`./run.sh`, old UEFI probe). Internal names such as `AegisFS`, `AEGISFS2`,
the `aegis` package and `AEGIS_*` hooks remain for compatibility.

---

## M16: Linux Light (complete in milestone 16; preserved Alpine path)

**Status: complete for the scope below; kept as history. See
`docs/ROUND16.md` for the change list, exact source versions, checks and
unverified items.**

**Goal:** Get a bootable Linux-based Rigel image running in QEMU with the Rigel
desktop on top, so real Linux commands and programs run on Rigel.

- Alpine 3.25.1 minirootfs and `linux-virt` 7.3.9-r0 (Linux `7.3.9-0-virt`)
  in an ext4 disk image, booted with QEMU `-kernel`/`-initrd`.
- Static Rust/musl Rigel desktop on `/dev/fb0` with evdev input, Terminal
  (`/bin/sh` pty), Files and Edit, top bar and NET OFF badge.
- Hostname `rigel`, Rigel branding, privacy defaults (interfaces DOWN, no
  DHCP at boot), `rigel-net on|off|status`, headless QEMU tests and a
  screenshot.
- No package manager in the image, root auto-login, Alpine/BusyBox only.

---

## M17: Arch Base (complete in milestone 17)

**Size:** Medium

**Status: complete for the scope below; see `docs/ROUND17.md` for exact
versions, build details, checks and unverified items.**

**Goal:** Replace Alpine as the active base with a real Arch Linux live ISO
that carries the Rigel desktop, pacman and the coding tools people expect,
while keeping privacy defaults and the old paths intact.

- **Arch profile:** `arch/` is an archiso-compatible profile for Arch Linux
  x86_64 using the current Arch `linux` kernel, `systemd`, `mkinitcpio` with
  `mkinitcpio-archiso`, and `pacman` with `core` and `extra` enabled.
- **Build:** `scripts/build_arch_iso.sh` produces `build/rigel-arch.iso` by
  running the real `mkarchiso` from the `archiso` package inside a
  checksum-verified Arch bootstrap rootfs in a user-namespace chroot with
  small mount compatibility shims (the non-root cloud VM cannot use loop
  devices). The profile remains compatible with normal archiso tooling.
- **Boot:** boots in QEMU under SeaBIOS (SYSLINUX) and UEFI/OVMF
  (systemd-boot) through a Rigel boot menu, with a clean systemd boot.
- **Live session:** `rigel-desktop` starts on `tty1` as non-root live user
  `rigel` (auto-login); passwordless sudo for `rigel`; root serial shell only
  on `ttyS0`. Terminal spawns real bash on Arch. Desktop reads its version
  (`0.17`) from `/etc/os-release`; `/dev/fb0` support covers bochs-drm,
  simpledrm and efifb.
- **Coding base:** bash, git, curl, nano, less, coreutils, Node.js and npm,
  Python, OpenSSH and real `sudo`; pacman database populated in the ISO. No
  Claude Code, Codex or other coding agents are preinstalled yet.
- **Identity:** hostname `rigel`; `/etc/os-release` has `NAME="Rigel"`,
  `PRETTY_NAME="Rigel 0.17"`, `ID=rigel`, `ID_LIKE=arch`.
- **Privacy defaults:** network interfaces DOWN at boot, no DHCP client
  running, NetworkManager not installed, `dhcpcd` and `systemd-networkd`
  services masked. `rigel-net on|off|status` and the top-bar NET OFF badge are
  the only switch; `on` brings the first non-loopback interface up and starts
  `dhcpcd` on demand; `off` stops it and brings the link down. No telemetry,
  no secret logging.
- **Tests and docs:** `scripts/arch_test.sh` boots the real ISO under BIOS and
  UEFI, checks the desktop user/process, hostname, os-release, bash, pacman,
  tools, sudo and network-down default, and saves screendumps; README,
  ROADMAP and ROUND17 updated; Alpine 0.16, the prototype and their tests
  stay intact.
- **Not in 0.17:** installer/persistence, coding agents, `linux-firmware` and
  laptop hardware support, login/lock screen, firewall, disk encryption or
  Secure Boot.

---

## M18: First-boot setup wizard with coding packs and agents (complete in milestone 18)

**Size:** Medium-Large

**Status: complete for the scope below; see `docs/ROUND18.md` for exact
versions, checks, screenshots and unverified items.**

**Goal:** On first boot, a graphical Rigel setup wizard helps a person choose
what to install, in plain English, without sending data anywhere unless they
press the button.

- Done: graphite/teal **Rigel Setup** wizard in the Rust desktop (Welcome,
  Network choice, Coding profile, Agents, Privacy, Install, Finish), keyboard
  and mouse friendly, opens automatically on first boot in front of other
  windows, and reopens with `rigel-setup`.
- Done: Keep it offline is the default. The wizard asks before turning on
  `rigel-net` and shows progress and plain failure text. Profiles: Just the
  basics (git, node, npm, python, curl), Web dev (+ pnpm, bun, TypeScript,
  Vite) and Agent coder preloaded (+ Claude Code and Codex).
- Done: agent setup installs the real official npm packages
  (`@anthropic-ai/claude-code`, `@openai/codex`) into `~/.local` for user
  `rigel`, verifies the real binaries with `--version`, and tells the person
  they sign in themselves later. Nothing is installed or signed in silently;
  no API keys or tokens are requested, stored or logged.
- Done: Install shows real per-tool progress with Retry failed / Skip failed,
  Finish lists exactly what succeeded/failed, and choices are saved to
  `/home/rigel/.config/rigel/setup.toml` (mode 600, owner rigel). On the live
  ISO choices last for the session; persistence arrives with the installer.
- Done: headless QEMU tests drive the wizard with real monitor key events
  under BIOS and UEFI, install Claude Code and Codex over QEMU user
  networking, run them in the desktop Terminal, verify the setup file, and
  prove a second desktop session skips the wizard. Committed screenshots:
  `docs/assets/rigel-setup.png` and `docs/assets/rigel-desktop.png`.
- Limits: live-only RAM changes, network needed for agents and Web dev,
  QEMU only, no installer or hardening yet. See `docs/ROUND18.md`.

---

## Parallel piece: Rigel Browser (complete for scope; see docs/ROUND-BROWSER.md)

**Size:** Medium. **Status:** built on branch `rigel-browser` on top of 0.18.

**Goal:** a private Rigel browser written in Rust for the desktop and the
store, with Firefox kept as the fallback for sites that fail.

- Done: separate Rust crate and binary `browser/` -> `rigel-browser`, installed
  in the Arch image without touching the desktop build. Real engine: WebKitGTK
  4.1 (Arch `webkit2gtk-4.1` 2.54.5 + `gtk3` 1:3.24.52), real pages and TLS.
- Done: graphite/teal square window with tab bar, address and search bar
  (DuckDuckGo fallback), Back/Forward/Reload/Home, local plain-file bookmarks
  and history, Clear History, Find in page, downloads to `~/Downloads`.
- Done: privacy by default - no request until a page is opened, no telemetry,
  no accounts, ephemeral session, honest user agent, simple unit-tested
  third-party tracker blocking. Network off shows a local "Network is off" page
  and sends nothing.
- Done: Servo backend kept behind the `servo-backend` feature flag with the
  blocker written down (no prebuilt embeddable Servo 0.9 library, Arch only
  ships the servoshell demo, cold build takes hours). Firefox stays in the ISO.
- Done: unit tests (URL parsing, search fallback, history/bookmarks storage,
  network state, tracker rules) and a headless QEMU check on the live ISO with
  network off and on, real https://example.com and a saved screenshot.
- Limit: the 0.18 live desktop is raw framebuffer with no X11/Wayland display,
  so the browser window is verified under Xvfb in QEMU; Rigel 0.18 has no Store
  app, so the launcher is a standard `.desktop` entry plus the Terminal.

## M19: Disk installer, persistence and encrypted home

**Size:** Large

**Status: next.**

**Goal:** Turn the live ISO into a real installed Rigel system whose files,
packages, wizard choices and home directory survive reboot.

- Guided installer that writes the Arch base and Rigel desktop to a chosen
  disk, with an option for full-disk or dual-boot and clear warnings.
- Persist user files, packages, wizard choices and settings across reboots;
  a true second boot with a saved setup file must skip the wizard.
- User account creation with a password, real login and lock screen, and sudo
  that asks for the user's password instead of passwordless live sudo.
- **Encrypted home option:** LUKS-encrypted root or home (clear choice at
  install time, never a hidden default), with honest recovery-key warnings.
- Keep an explicit "try without installing" live mode with the current privacy
  defaults (network OFF at boot, no telemetry).
- Secure Boot documentation/signing and other hardening as later explicit
  steps, not hidden defaults.
- Headless installer tests that use loopback/virtual disks only; never touch
  the host disk.

**Done when:** an installed Rigel system boots from its own disk under BIOS and
UEFI, keeps user changes (including wizard choices) after reboot, can encrypt
the home/root with LUKS, has a normal non-root login, and the live mode still
boots with networking OFF by default.

---

## M20: Real laptop hardware pass

**Size:** Large

**Status: planned after the disk installer.**

**Goal:** Make Rigel usable on common x86_64 laptops, not only QEMU.

- Include and document firmware (`linux-firmware`) for Wi-Fi and graphics,
  with a clear statement that firmware is loaded locally.
- Display support beyond basic fbdev: KMS/DRM fallback and scaling for common
  laptop panels, plus keyboard backlight/function keys where practical.
- Input and power: touchpad, USB keyboard/mouse, battery status, suspend and
  resume basics.
- Wi-Fi stays off by default like wired networking; `rigel-net` or the setup
  wizard turns it on only with an explicit action, using the user's local
  credentials.
- Hardware compatibility list and a clear tester guide for physical machines;
  QEMU remains the automated baseline.

**Done when:** at least one real x86_64 laptop boots Rigel (UEFI and BIOS
where available), desktop shows at its native panel resolution, keyboard and
touchpad work, and Wi-Fi can be enabled on demand while networking stays OFF
at boot.

---

## M21: Agent hub and signed packs

**Size:** Large

**Status: planned after the laptop hardware pass.**

**Goal:** Make coding agents and tool packs easy to discover and update
without weakening Rigel's privacy rules.

- Agent hub in the desktop to list, install, update and remove supported
  coding agents (Claude Code, Codex and others), with explicit confirmation of
  what each tool downloads and what it sends when run. Setup stays explicit;
  no silent installs, sign-ins or API-key storage.
- Signed tool and agent packs with a documented trust root, reproducible
  package metadata and signature verification before install.
- Clear network panel in the desktop (state, DHCP lease, interface choice and
  one-click off switch); the privacy default stays OFF at boot.
- Copy-on-write fork and faster redraw (research prototype items carried over
  from milestones 14/15).
- Optional full VT emulator and richer editor/file manager features; clipboard
  and Unicode input.
- Native agent client and LAN agent bridge, off by default.
- Login and lock screen polish, package management UI, broader hardware tests
  and an external security review.

---

## Working rules for every milestone

1. Keep `docs/` up to date. Write down decisions while they are fresh.
2. Keep a headless test for every milestone that can run without a screen.
3. Add host tests for logic that does not need the CPU, such as parsers,
   allocators and schedules.
4. Do not add a feature that sends data out without an explicit user action.
5. Keep networking OFF at boot and keep local-only defaults.
6. Keep the code small and readable. Clever code is hard to debug at 2 a.m.
7. Commit only when the build and tests pass. Never commit secrets, keys or
   disk images.

Rigel is a long project. Finishing one milestone well is better than starting
three. Keep the boot log green.
