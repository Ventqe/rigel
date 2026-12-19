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
current Arch packages and privacy defaults.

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

## M18: First-boot setup wizard with coding packs and agents

**Size:** Medium-Large

**Status: next.**

**Goal:** On first boot, a graphical Rigel setup wizard helps a person choose
what to install, in plain English, without sending data anywhere unless they
press the button.

- Plain-English choices for coding packs: editors/IDEs, shells, language
  toolchains and agent tools (Claude Code, Codex and others).
- Agent setup installs the chosen CLI tools into the live or installed user
  space and explains what each one sends when it runs; nothing is installed or
  signed in silently.
- The wizard does not enable networking by itself: it asks before turning on
  `rigel-net`, and shows the live network state.
- Settings persist where the installed system stores them; on the live ISO
  they last for the session unless persistence/install is added.
- Headless tests for the wizard logic and catalogue; screenshots for the UI.
- Must not log tokens, API keys or prompts in plain text.

**Done when:** the wizard starts on first boot (or from the top bar), can
install at least one coding pack and one agent pack on request, can be
dismissed, respects NET OFF by default and passes headless tests.

---

## M19: Disk installer and persistence

**Size:** Large

**Goal:** Turn the live ISO into a real installed Rigel system.

- Guided installer that writes the Arch base and Rigel desktop to a chosen
  disk, with an option for full-disk or dual-boot and clear warnings.
- User account creation with a password, real login and lock screen, and sudo
  that asks for the user's password instead of passwordless live sudo.
- Persist user files, packages, wizard choices and settings across reboots.
- Keep an explicit "try without installing" live mode with the current privacy
  defaults.
- Disk encryption option (LUKS) and Secure Boot documentation/signing as a
  later hardening step, not hidden defaults.
- Headless installer tests that use loopback/virtual disks only; never touch
  the host disk.

**Done when:** an installed Rigel system boots from its own disk under BIOS and
UEFI, keeps user changes after reboot, has a normal non-root login, and the
live mode still boots with networking OFF by default.

---

## M20: Real laptop hardware support

**Size:** Large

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

## Later items

- Clear network panel in the desktop (state, DHCP lease, interface choice,
  and a one-click off switch); the privacy default stays OFF at boot.
- Signed driver and tool packs with a documented trust root.
- Copy-on-write fork and faster redraw (research prototype items carried over
  from milestones 14/15).
- Optional full VT emulator and richer editor/file manager features in the
  desktop; clipboard and Unicode input.
- Native agent client and LAN agent bridge; agent setup remains explicit and
  privacy-respecting.
- Login and lock screen, package management UI, broader hardware tests and an
  external security review.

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
