# Rigel Roadmap

Rigel is a small, private operating system for people who code. It is a
learning/hobby project by Mark Sikorski (Ventqe). It is not a daily-driver
replacement for Linux or Windows yet.

Rigel started as an own-kernel project called **Aegis** (milestones 1 to 15).
Those milestones are kept in this repository as a research prototype under
`kernel/`, `src/`, `user/` and `tests/qemu_serial_test.py`. From milestone 16
the active direction is a Linux-based distribution with the Rigel desktop as
a Rust userspace app, so real Linux tools and programs run on Rigel.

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

## M16: Linux Light (complete in milestone 16)

**Size:** Medium

**Status: complete for the scope below; see `docs/ROUND16.md` for the change
list, exact source versions, checks and unverified items.**

**Goal:** Get a bootable Linux-based Rigel image running in QEMU with the Rigel
desktop on top, so real Linux commands and programs run on Rigel.

- **Linux kernel:** Alpine `linux-virt` 7.3.9-r0 (Linux `7.3.9-0-virt`,
  x86_64) with virtio block, e1000, ext4, evdev input and DRM bochs
  framebuffer modules; pinned by URL and SHA-256 in `scripts/build_linux.sh`.
- **Root filesystem:** Alpine minirootfs 3.25.1 (musl + BusyBox) assembled into
  an ext4 disk image `build/rigel-linux.img`, with a tiny gzip/newc initramfs
  that mounts it. QEMU boots with `-kernel` and `-initrd`; `./run.sh linux`
  runs it.
- **Rigel desktop:** new Rust userspace app in `linux/desktop/` built static
  for `x86_64-unknown-linux-musl` and installed as `/usr/bin/rigel-desktop`.
  It renders the graphite-and-teal Rigel UI on `/dev/fb0`, reads keyboard and
  mouse from evdev, and falls back to stdin/serial input when no evdev
  keyboard is found.
- **Apps:** top bar with Terminal, Files, Edit and a NET OFF/NET ON badge.
  Terminal spawns real `/bin/sh` in a pty (real `uname -a`, `ls`,
  `cat /etc/os-release`, pipes, redirection). Files lists real folders and
  opens text files in Edit. Edit opens and saves real text files with Ctrl+S.
- **Privacy defaults:** physical network interfaces start DOWN, no DHCP
  client runs at boot and no telemetry exists. `rigel-net on|off|status` (and
  the top-bar badge) brings `eth0` up with DHCP only when asked.
- **Rebrand and assets:** hostname `rigel`, `/etc/os-release`
  (`NAME="Rigel"`, `PRETTY_NAME="Rigel 0.16"`), login banner/motd, desktop
  top bar and README now say Rigel; `docs/assets/rigel-mark.svg` and
  `docs/assets/rigel-logo.jpg` hold the teal/white star-and-keyhole logo.
- **Tests:** headless QEMU serial test (`scripts/linux_test.sh`) checks the
  Linux kernel boot, userspace, desktop self-test with pty commands, Rigel
  `/etc/os-release`, hostname, network-down default and desktop framebuffer
  boot, and saves `build/rigel-linux-desktop.png`.

**Still to do after milestone 16**

- GUI first-boot setup wizard with coding and agent packs (plain-English
  choices for editors, shells and coding agents).
- DHCP management in the desktop and a clear network panel (the privacy
  default stays OFF at boot).
- USB keyboard and mouse plus AHCI storage for laptops and physical machines.
- Copy-on-write fork and faster redraw (research prototype items, carried
  over from milestone 14/15).
- TLS 1.3 and HTTPS support, so package installs and downloads can be
  authenticated.
- Signed driver and tool packs.
- Native agent client and LAN agent bridge.
- Installer/image writer, normal user accounts and login/lock screen, broader
  hardware support, package management UI, and tests on physical hardware.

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
