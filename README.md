<p align="center">
  <img src="docs/assets/rigel-logo.jpg" alt="Rigel logo: teal and white beacon star with a keyhole above the word RIGEL" width="300">
</p>

<h1 align="center">Rigel</h1>

<p align="center"><strong>a private OS for people who code.</strong></p>

Rigel is an **Arch-based Linux distribution** for coding and privacy. It boots a
real Arch Linux user space with systemd, pacman and current Linux tools, then
starts the **Rigel desktop**: a Rust program that draws a graphite-and-teal
desktop on the Linux framebuffer and gives you a real bash shell, a real file
browser and a real text editor.

Rigel is an early hobby OS. It boots in QEMU under BIOS and UEFI today; it is
not a daily-driver or hardened system yet.

**Current release: Rigel 0.17 "Arch Base"** - a bootable Arch Linux live ISO
built from the archiso-compatible profile in `arch/`. The Alpine Linux 0.16
"Linux Light" image and the earlier own-kernel **Aegis** prototype (milestones
1 to 15) remain in this repository as history and research, alongside the Arch
path.

![Rigel desktop running in QEMU](docs/assets/rigel-desktop.png)

*The Rigel desktop in QEMU: top bar with Terminal, Files, Edit and the NET OFF
badge; the Terminal runs a real shell on a pty.*

## What Rigel 0.17 "Arch Base" is

- **Real Arch Linux base:** x86_64 Arch Linux packages from the standard
  `core` and `extra` repositories, the current Arch `linux` kernel, `systemd`,
  `mkinitcpio` (with `mkinitcpio-archiso`) and `pacman`.
- **Live ISO:** `build/rigel-arch.iso`, built by `scripts/build_arch_iso.sh`
  from the new profile in `arch/`. It boots under **SeaBIOS** and **UEFI
  (OVMF)** with a Rigel boot menu entry and a clean systemd boot.
- **Desktop session:** the existing static Rust/musl `rigel-desktop` starts
  automatically on `tty1` as the normal, non-root live user **`rigel`**
  (auto-login, no password). It uses `/dev/fb0` (bochs-drm in QEMU,
  simpledrm/efifb on UEFI laptops) and evdev keyboard/mouse input. The Terminal
  strips OSC/CSI escape sequences, so Arch bash's window-title and shell
  integration markers do not show up as text.
- **Coding base:** bash, git, curl, nano, less, coreutils, Node.js and npm,
  Python, OpenSSH and a real `sudo` are installed. **No coding agents are
  preinstalled** in this turn: Claude Code, Codex and other agents belong to
  the first-boot setup wizard in the next turn.
- **Live identity:** hostname `rigel`; `/etc/os-release` has `NAME="Rigel"`,
  `PRETTY_NAME="Rigel 0.17"`, `ID=rigel` and `ID_LIKE=arch`.
- **Simple live session:** the live user `rigel` has passwordless sudo
  (`/etc/sudoers.d/10-rigel-live`). A root auto-login shell exists only on the
  serial console `ttyS0` for rescue and headless tests. There is no display
  manager, lock screen or installer yet. Changes live in RAM and disappear on
  reboot.

## The desktop

<p align="center">
  <img src="docs/assets/rigel-mark.svg" alt="Rigel beacon star mark" width="96">
</p>

| Part | What it does |
| --- | --- |
| **Top bar** | Rigel wordmark, version from `/etc/os-release` (`0.17`), buttons for **Terminal**, **Files** and **Edit**, the **NET OFF / NET ON** badge (click to toggle the network), and the clock. |
| **Terminal** | Spawns a real login shell on a pty: `bash` on Arch, `/bin/sh` fallback on Alpine. Keyboard input goes to the focused shell; the window scrolls and resizes. Real commands, pipes and redirection work. |
| **Files** | Lists real folders and files from the live filesystem (`/`, `/home`, `/etc`, ...), opens folders, refreshes, and opens text files in Edit. |
| **Edit** | Opens and saves real text files. `Ctrl+S` saves; the status line shows the path, size and saved/modified state. A starter note opens from `/home/rigel/notes.txt`. |
| **Network badge** | Starts as **NET OFF**. Clicking it runs `/usr/sbin/rigel-net on` or `off`; the badge reads the real interface state. |

Useful keys: `Alt+1`, `Alt+2`, `Alt+3` focus Terminal, Files and Edit;
`Ctrl+S` saves in Edit; `Ctrl+Alt+Q` leaves the desktop loop cleanly. Drag
windows by their title bars and click the close button to close them.

You can also start the desktop by hand in the guest:

```sh
rigel-desktop                 # framebuffer desktop (started on tty1 at boot)
rigel-desktop --selftest      # non-interactive Terminal/Files/Edit self-test
rigel-desktop --render-test out.ppm --size 1280x800   # draw UI to a PPM file
rigel-desktop --serial-input  # read keyboard input from stdin as a fallback
```

## Privacy defaults

- **Networking is off after every boot.** The e1000 driver is loaded so the
  interface exists, but nothing brings it up, no DHCP client runs, and no
  NetworkManager is installed. `systemd-networkd` and the `dhcpcd` services
  are masked in the live image.
- **`rigel-net on` is the only switch.** Run `rigel-net on` in a shell or click
  the top-bar **NET OFF** badge. It finds the first non-loopback interface
  (for example `enp0s3` or `eth0`), brings the link up, starts `dhcpcd` on
  demand and waits for an IPv4 lease.
- **`rigel-net off`** stops `dhcpcd`, flushes IPv4 addresses on that interface
  and brings the link down again. **`rigel-net status`** prints the link state
  and address; it does not change anything.
- **No telemetry, no accounts, no background upload.** Rigel does not include
  an updater, crash reporter, analytics or automatic sign-in to any service.
  pacman only contacts mirrors when you run it after enabling networking.
- **No secret logging.** The desktop does not log shell input or file
  contents.
- **Local-only by default, not hardened.** The live user is passwordless with
  passwordless sudo and the serial console gives a root shell. There is no
  firewall, no disk encryption, no Secure Boot and no audit yet. Do not enter
  secrets on this live image.

## How to build and run the Arch ISO

Requirements for the build path used here:

- Linux x86_64 host with user namespaces enabled (`unshare -Urmpf` works)
- `curl`, `zstd`, GNU `tar`, Python 3 and QEMU (`qemu-system-x86_64`) for the
  tests; OVMF firmware files for the UEFI test
- Rust with the `x86_64-unknown-linux-musl` target for the desktop
- Internet access: the first build downloads the Arch Linux bootstrap rootfs
  and Arch packages from official mirrors, and the build script stores them
  under the git-ignored `build/` directory

Build the desktop and the Arch ISO:

```sh
./scripts/build_arch_iso.sh      # -> build/rigel-arch.iso
./run.sh arch                    # boot the ISO in QEMU (SeaBIOS by default)
```

`./run.sh arch` builds the ISO if it is missing and starts QEMU with the ISO as
a CD-ROM and an e1000 NIC on QEMU user networking. The NIC is attached, but the
guest leaves it DOWN by default. Extra arguments after `arch` go to QEMU, so
you can add `-serial stdio`, `-display none`, or OVMF `-drive if=pflash,...`
options. The headless test (`scripts/arch_test.sh`) shows a full UEFI/OVMF
command line.

### How the ISO is built in this cloud environment

Arch's normal ISO tool is `mkarchiso` from the `archiso` package. It wants root
and loop mounts, which the non-root cloud VM cannot do (loop devices are
denied inside user namespaces). The build script still runs the **real
`mkarchiso`** (from the `archiso` package): it downloads and checksum-verifies
an Arch Linux bootstrap rootfs
(`archlinux-bootstrap-2026.12.01-x86_64.tar.zst`), installs `archiso` and
`edk2-ovmf` with pacman inside it, and runs `mkarchiso -v -w build/arch-work
-o build/arch-out build/arch-profile` inside a user-namespace chroot
(`unshare -Urmpf`). Small `mount`/`umount` shims replace fresh sysfs/devtmpfs
mounts with recursive bind mounts so `pacstrap` and `arch-chroot` work without
real root. The finished ISO is copied to `build/rigel-arch.iso`.

The profile in `arch/` is a standard archiso profile with a Rigel menu entry
for **BIOS (SYSLINUX)** and **UEFI (systemd-boot)**. On a normal root Arch host
you can also run `sudo mkarchiso -v -w work -o out arch`; that direct
root-host path was not tested here.

Exact version, URL, checksum and ISO size details: see
[docs/ROUND17.md](docs/ROUND17.md). The ISO is 602,222,592 bytes (574.3 MiB;
`mkarchiso` reports 575M) and is never committed (`.gitignore` excludes
`*.iso`).

## Older Rigel paths kept for history

### Rigel 0.16 "Linux Light" (Alpine, preserved)

Rigel 0.16 is the first bootable Linux-based Rigel image: Alpine 3.25.1
minirootfs and `linux-virt` 7.3.9-r0 (kernel `7.3.9-0-virt`) in an ext4 disk
image, started with QEMU `-kernel`/`-initrd`, with the static Rust desktop and
BusyBox tools. It is kept unchanged as history, and its build and tests still
work:

```sh
./run.sh linux               # boot the 0.16 Alpine image
./scripts/linux_test.sh      # headless Alpine QEMU test
```

See [docs/ROUND16.md](docs/ROUND16.md). The shared Rust desktop source reads
the version from `/etc/os-release`, so a rebuilt 0.16 image still identifies
as Rigel 0.16, while 0.17 shows Rigel 0.17.

### Research prototype: own-kernel Aegis (milestones 1 to 15)

The `kernel/` crate, `src/`, `user/`, `tests/qemu_serial_test.py`, old
`./run.sh` modes (no argument, `bios`, `uefi`), `Makefile`, and
`docs/ROUND2.md` to `docs/ROUND15.md` are the earlier own-kernel project
(formerly named Aegis). It is a complete-for-scope learning kernel kept as a
**research prototype**. Rigel 0.17 does not boot it and does not build on it.
Internal names such as `AegisFS`, `AEGISFS2`, the `aegis` package and
`AEGIS_*` hooks remain in the prototype for compatibility. It still builds
with its pinned Rust offline dependencies and has its own tests:

```sh
make test                    # builds prototype user programs, host tests and old QEMU suite
./scripts/build_user.sh      # old own-kernel user ELF programs
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
```

Internal milestone names: `docs/ROUND15.md` is the prototype's final desktop
milestone, `docs/ROUND16.md` the Alpine pivot, and `docs/ROUND17.md` the Arch
base.

## Tests

Headless Arch ISO QEMU test (boots the real `build/rigel-arch.iso` under both
SeaBIOS and UEFI/OVMF, waits for the desktop, takes screendumps, and checks
hostname, `/etc/os-release`, the desktop process user, bash, pacman, required
tools, sudo and the network-down default):

```sh
./scripts/arch_test.sh
```

It writes `build/rigel-arch-bios.png` and `build/rigel-arch-uefi.png` (both
1280x800; build outputs stay in `build/` and are not committed). The committed
`docs/assets/rigel-desktop.png` is copied from the verified Arch QEMU SeaBIOS
screendump, and both Arch screenshots were viewed during this milestone.
Current result: **PASS**, 25/25 checks under SeaBIOS and 25/25 under UEFI/OVMF
(50 total), exit status 0.

The Alpine 0.16 and old prototype tests stay separate:

```sh
./scripts/linux_test.sh      # Rigel 0.16 Alpine image
make test                    # old own-kernel prototype
```

## What works (verified so far)

- Builds a real Arch Linux live ISO with an Arch kernel, systemd, pacman
  databases and the standard `core` and `extra` repositories enabled.
- Boots in QEMU under SeaBIOS and UEFI/OVMF through the Rigel boot menu.
- Auto-starts `rigel-desktop` on `tty1` as user `rigel`; the Terminal opens a
  real bash pty; Files and Edit work on real live files; the top bar shows
  `RIGEL 0.17` and the NET OFF badge.
- `pacman -Q` / `pacman -Qi` work offline from the populated local and sync
  databases; `core` and `extra` are configured. Online `pacman -Sy`/package
  installation was not part of the passing automated checks (see limits).
- `rigel-net status` reports networking off at boot; `on` gets a DHCP lease
  and `off` stops it again.
- `os-release` reports `NAME="Rigel"`, `PRETTY_NAME="Rigel 0.17"`,
  `ID=rigel`, `ID_LIKE=arch`; hostname is `rigel`.

Exact test counts and package versions are in
[docs/ROUND17.md](docs/ROUND17.md).

## What is still unverified and limited

- **QEMU only.** Tested headless in QEMU (SeaBIOS and UEFI/OVMF) with
  `bochs-display` and e1000. No physical hardware, laptop, Wi-Fi, USB, audio
  or suspend support is tested. `linux-firmware` is not in the live image yet.
- **No installer or persistence.** It is a live ISO: there is no disk
  partitioning, install-to-disk or persistence; files saved in Edit or the
  shell are lost on reboot.
- **No security hardening.** The live user has passwordless sudo, the serial
  console `ttyS0` auto-logs in as root, there is no disk encryption, no Secure
  Boot, no firewall, no user login/lock screen and no security audit. pacman
  package signatures are Arch's normal keyring; downloads use HTTPS mirrors
  but there is no extra TLS pinning or VPN.
- **No coding agents yet.** Claude Code, Codex and other agents are not
  installed; the first-boot setup wizard comes next.
- **Desktop limits.** Software framebuffer rendering (`/dev/fb0`) only; no
  GPU acceleration, DRM dumb-buffer, clipboard, Unicode input method or
  window manager. Edit has a 512 KiB limit. Terminal is a basic pty view, not
  a full VT emulator. No visual package manager or network panel.
- **Build environment.** The ISO is built by the real `mkarchiso` inside a
  checksum-verified Arch bootstrap in a user-namespace chroot with mount
  compatibility shims, not as root on an Arch host. A direct
  `sudo mkarchiso -v -w work -o out arch` build on a normal Arch host and
  reproducible builds were not tested here.
- **Firmware and boot variants:** only the QEMU firmware versions used by the
  test were exercised (SeaBIOS with SYSLINUX, OVMF with systemd-boot). No
  BIOS/CSM oddities, Secure Boot, Ventoy or dd-to-USB install was tested.
- **No external security review.** Build scripts, rootfs overlay, systemd
  units, `rigel-net` and desktop are hobby code.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1 to 15 (research prototype);
  milestone 16 **Linux Light** (Alpine, preserved); milestone 17 **Arch Base**
  (Arch Linux live ISO with desktop, pacman and privacy defaults).
- **Next:** first-boot setup wizard with coding packs and agents; disk
  installer with persistence; real laptop hardware support (Wi-Fi firmware,
  KMS/display, input, power management); then a clearer network panel, login
  and lock screen, signed tool packs and broader hardware testing.

The full list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md). See
[docs/ROUND17.md](docs/ROUND17.md) for the current milestone notes, exact
versions, tests and limits.

## Repository layout

```text
arch/                         Arch archiso profile (airootfs overlay, packages, pacman.conf, SYSLINUX + systemd-boot menus)
scripts/build_arch_iso.sh     Build build/rigel-arch.iso from a verified Arch bootstrap rootfs
scripts/arch_test.sh          Headless Arch ISO QEMU test (SeaBIOS + UEFI/OVMF)
tests/arch_qemu_test.py       Python test driver for the Arch ISO
linux/desktop/                Rigel desktop app (Rust, static musl): fbdev, evdev, pty, Files, Edit
scripts/build_desktop.sh      Build build/rigel-desktop
linux/rootfs/                 Overlay for the 0.16 Alpine rootfs (preserved)
scripts/build_linux.sh        Build the 0.16 Alpine Linux image (preserved)
scripts/linux_test.sh         Headless 0.16 Alpine QEMU test (preserved)
tests/linux_qemu_test.py      Python test driver for the 0.16 image
docs/                         Roadmap, round notes and assets
kernel/, src/, user/, tests/, run.sh   Own-kernel research prototype (milestones 1-15) plus run modes
build/                        Local build outputs, ISO and caches (git ignored)
```

## Licence

MIT License. See [LICENSE](LICENSE).

Copyright (c) 2026 Mark Sikorski (Ventqe)
