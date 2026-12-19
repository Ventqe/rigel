# Milestone 17 - Arch Base: Rigel becomes an Arch-based Linux distro

Rigel 0.17 changes the base again. Milestone 16 proved that Rigel can be a
bootable Linux distribution with the Rust Rigel desktop, using Alpine
"Linux Light" (preserved as history). Milestone 17 makes the active Rigel
product an **Arch-based Linux distribution**: a real bootable Arch Linux live
ISO with systemd, the current Arch `linux` kernel, pacman with the standard
repositories, the day-one coding tools, the Rigel desktop and privacy
defaults.

The reason is simple: coding tools and coding agents target Arch Linux, and
Arch gives Rigel current packages and normal Linux tooling. Alpine 0.16 and
the own-kernel Aegis prototype stay in the repository as history and research.

Tagline: **a private OS for people who code.**

## What changed

### Direction and preserved paths

- **Active base:** Arch Linux x86_64 live ISO built from the new
  archiso-compatible profile in `arch/` by `scripts/build_arch_iso.sh`
  -> `build/rigel-arch.iso`. `./run.sh arch` boots it.
- **Preserved unchanged:** the 0.16 Alpine image (Alpine 3.25.1 minirootfs,
  `linux-virt` 7.3.9-0, ext4 disk image, `scripts/build_linux.sh`,
  `scripts/linux_test.sh`, `linux/rootfs/`), and the own-kernel prototype
  (milestones 1 to 15: `kernel/`, `src/`, `user/`, `tests/qemu_serial_test.py`,
  old `./run.sh` modes and `Makefile`). Their build and test commands still
  work as before.
- **Shared desktop source:** `linux/desktop/` is still one Rust program for
  both Linux paths. Small changes make it read the version from
  `/etc/os-release` (0.16 on Alpine, 0.17 on Arch), start `bash` when present
  and fall back to `/bin/sh`, and scan `/dev/fb*` better for bochs-drm,
  simpledrm and efifb. A rebuilt 0.16 image still identifies as Rigel 0.16.

### Build method and verified upstream bootstrap

Arch's normal ISO tool is `mkarchiso` from the `archiso` package. It needs root
and loop mounts, and this cloud VM runs as an unprivileged user where loop
devices are denied inside user namespaces. The build script therefore runs the
**real `mkarchiso`** inside the official Arch Linux bootstrap rootfs in a
user-namespace chroot (`unshare -Urmpf`), without loop devices:

1. download and SHA-256 verify the pinned Arch bootstrap tarball;
2. extract it and enter it as fake root in a private mount namespace with DNS,
   `/proc`, `/sys` and `/dev` available;
3. install the real `archiso` package (and `edk2-ovmf` for the UEFI test) with
   pacman inside the bootstrap;
4. use small `mount`/`umount` shims in `/usr/local/bin` that turn fresh
   sysfs/devtmpfs mounts into recursive bind mounts and skip devpts, shm and
   efivarfs, so `pacstrap` and `arch-chroot` (run by `mkarchiso`) work without
   real root;
5. copy `arch/` to `build/arch-profile`, install the freshly built static
   `rigel-desktop` into its airootfs, strip `CheckSpace`/`DownloadUser` from
   the *build copy* of `pacman.conf` (needed because one mapped UID cannot
   chown the package download user), and run the real
   `mkarchiso -v -w build/arch-work -o build/arch-out build/arch-profile`;
6. copy the finished ISO to `build/rigel-arch.iso` and the OVMF firmware files
   to `build/arch-tools/ovmf/` for the QEMU UEFI test.

The profile under `arch/` stays a standard archiso profile. On a normal root
Arch host, `sudo mkarchiso -v -w work -o out arch` should build the same
profile; that direct host path was **not** tested in this environment.

Exact bootstrap source:

| Piece | Version | Source URL | SHA-256 |
| --- | --- | --- | --- |
| Arch Linux bootstrap rootfs x86_64 | 2026.12.01 | `https://geo.mirror.pkgbuild.com/iso/latest/archlinux-bootstrap-2026.12.01-x86_64.tar.zst` | `9aae9261f3cbbbec396f73ca0173834f0f451e33679ad753f1a80a0dec7eeb0c` |

Arch downloads page: `https://archlinux.org/download/`
(checksum checked against the mirror's `sha256sums.txt`).

Other exact build inputs and outputs:

- `archiso` package version used in the bootstrap: `92-1` (`edk2-ovmf 202611-1`
  was installed alongside it for the UEFI test)
- Arch `linux` kernel version in the ISO: package `linux 7.3.9.arch1-1`, kernel
  `7.3.9-arch1-1`
- live image versions: `systemd 262.2-1`, `pacman 7.1.0.r9.g54d9411-4`,
  `mkinitcpio 42.2-1`, `mkinitcpio-archiso 73-1`, `bash 5.3.20-1`,
  `git 2.56.1-1`, `curl 8.24.0-1`, `nano 9.4-1`, `less 1:710-1`,
  `nodejs 26.15.1-1`, `npm 12.2.3-1`, `python 3.14.10-1`,
  `openssh 10.6p2-1`, `sudo 1.9.17.p2-7`, `dhcpcd 10.5.3-1`,
  `iproute2 7.3.0-1`, `inetutils 2.8-1` (171 packages installed)
- `rigel-arch.iso` size and SHA-256: `602,222,592` bytes (574.3 MiB) and
  `0284505cca55426f88006b334d2961f13f0e7a8918fea8ea5311b792bb8ab35c`
- `rigel-desktop` static binary size: `1,020,816` bytes (`--version` prints
  `Rigel desktop 0.17`; x86_64 static-pie musl)

Build details that differ from a plain archiso build:

- **Build copy only:** the user namespace maps one UID, so the bootstrap cannot
  chown files to UID 1000 or to pacman's download user. `customize_airootfs.sh`
  creates the live user `rigel` (UID 1000) and groups inside the built rootfs;
  `/home/rigel` ownership is applied at boot by
  `arch/airootfs/etc/tmpfiles.d/rigel.conf`.
- **Package-owned paths:** `/etc/os-release`, `/etc/issue`, `/etc/hosts`,
  `/etc/pacman.conf`, `/etc/pacman.d/mirrorlist` and `/etc/machine-id` are
  package-owned, so the Rigel versions live in
  `arch/airootfs/usr/share/rigel/` and `customize_airootfs.sh` installs them
  over the package defaults. `rigel-net` lives at `/usr/bin/rigel-net`
  (on Arch `/usr/sbin` is a symlink to `bin`).
- **Pacman sync database:** upstream `mkarchiso` cleanup deletes
  `/var/lib/pacman/sync`, which makes every offline `pacman -Q` warn that the
  `core`/`extra` database files are missing. The build comments out that one
  cleanup line in the bootstrap's `mkarchiso` (the script re-applies it if
  needed), so the live image keeps the sync database and offline queries are
  quiet. The live `/etc/pacman.conf` is the full standard Arch config with
  `core` and `extra` enabled.
- **Bootloaders:** `arch/profiledef.sh` enables `bios.syslinux` and
  `uefi.systemd-boot` (GRUB is not used). `arch/syslinux/syslinux.cfg` and
  `arch/efiboot/loader/entries/rigel.conf` provide the Rigel 0.17 menu
  entries; kernel command line is
  `archisobasedir=rigel archisosearchuuid=<ISO UUID> console=tty0
  console=ttyS0,115200`, so the archiso hook finds the live squashfs by ISO
  UUID.

### Live ISO and users

- Boots in QEMU under **SeaBIOS** and **UEFI (OVMF)** with a Rigel boot menu
  entry and a clean systemd boot (no emergency shell).
- Kernel/initramfs come from Arch's current `linux` package and
  `mkinitcpio`; the live root is a squashfs image on the ISO, found by the
  archiso hook through `archisosearchuuid` and `archisobasedir=rigel`.
- Desktop session: `getty@tty1` auto-logs in as the normal, non-root live user
  **`rigel`** (no password), and `rigel`'s login profile starts
  `/usr/bin/rigel-desktop` on `tty1`.
- **`rigel`** is in `wheel`, `video`, `input` and `audio` (so `/dev/fb0` and
  evdev devices are readable) and has passwordless sudo through
  `/etc/sudoers.d/10-rigel-live`.
- **Root shell only on a tty:** `serial-getty@ttyS0` auto-logs in as root for
  rescue and headless tests. There is no root desktop session and no display
  manager. Normal `tty2`-style logins have no password set.
- Live-only: no installer, no disk partitioning and no persistence. Files
  saved in Edit, the shell or the home directory live in RAM and disappear on
  reboot.
- `/etc/os-release` is written by Rigel, not the Arch default:
  `NAME="Rigel"`, `PRETTY_NAME="Rigel 0.17"`, `ID=rigel`,
  `ID_LIKE=arch`, `VERSION_ID="0.17"`. Hostname is `rigel`; `/etc/issue` and
  `/etc/motd` carry the Rigel banner.

### Packages, pacman and coding base

Live packages selected in `arch/packages.x86_64` (exact installed versions
above; 171 packages total):

- `base`, Arch `linux`, `mkinitcpio`, `mkinitcpio-archiso`, `systemd`,
  `pacman`, `bash`, `coreutils`
- day-one developer tools: `git`, `curl`, `nano`, `less`, `nodejs`, `npm`,
  `python`, `openssh`, `sudo`, `ca-certificates`, `iproute2`, `dhcpcd`

pacman is configured with the standard **`core`** and **`extra`**
repositories and the Arch mirror list. The package database is populated in
the ISO by the build (installed packages are recorded), so `pacman -Q`,
`pacman -Qi` and `pacman -Ql` work offline. `pacman -S`/`-Syu` need networking;
the person must run `rigel-net on` first.

**Not installed in this turn:** Claude Code, Codex or any other coding agent.
The first-boot setup wizard with coding packs and agents is the next
milestone. `linux-firmware` is also omitted for now (see limits).

### Privacy defaults and `rigel-net`

- **Network OFF at boot:** the e1000 interface exists but stays DOWN. Nothing
  runs DHCP at boot. **NetworkManager is not installed.** The
  `dhcpcd.service`, `dhcpcd@.service`, `systemd-networkd.service` and
  `systemd-networkd.socket` units are masked in the live image, so no service
  brings an interface up on boot.
- **`rigel-net status`** prints whether the first non-loopback interface is
  UP or DOWN and its IPv4 address. It changes nothing.
- **`rigel-net on`** is the only enable action: it picks the first
  non-loopback interface (for example `enp0s3`, `ens3` or `eth0`), runs
  `ip link set dev <if> up`, starts `dhcpcd` on demand for IPv4, waits for a
  lease and prints the result. The top-bar **NET OFF** badge runs the same
  helper and switches to **NET ON** when an address is present.
- **`rigel-net off`** stops `dhcpcd` for that interface (including its
  privileged/control proxy children), flushes IPv4 addresses and sets the link
  DOWN again.
- **No telemetry, no secret logging.** There is no updater, crash reporter,
  analytics or auto-login to a remote service. The desktop does not log shell
  input or file contents. `rigel-net` does not print Wi-Fi passphrases or
  other secrets.
- **Not a hardened privacy OS yet.** The live user is passwordless with
  passwordless sudo, the serial console `ttyS0` is a root shell, and there is
  no firewall, VPN, disk encryption, Secure Boot or audit. Do not handle real
  secrets on this live image.

### Rigel desktop update

- Same program and look: `linux/desktop/`, static Rust/musl binary
  (`noto-sans-mono-bitmap = 0.2.0` is the only crate), built by
  `scripts/build_desktop.sh` and installed at `/usr/bin/rigel-desktop`.
- Top bar shows **RIGEL 0.17** on the Arch ISO. The version is read from
  `/etc/os-release` (`VERSION_ID`), so the preserved 0.16 Alpine build still
  shows 0.16.
- Terminal spawns `bash -l` when `/bin/bash` exists, else `/bin/sh -l`, on a
  real pty. On Arch it therefore runs a real bash login shell as `rigel`, with
  `rigel:~$` prompt and full Arch tools (pipes, redirection, git, node, python,
  pacman after networking is enabled). The pty view now strips OSC (window
  title, bash shell-integration markers) and CSI sequences properly; Arch
  bash/bash-completion emits OSC 3008 and title sequences that previously
  leaked as visible text.
- Files and Edit work on real live files under `/home/rigel`, `/etc`, `/tmp`
  and the mounted ISO/root. The starter files are in `/home/rigel`.
- Framebuffer lookup scans `/dev/fb*` and `/sys/class/graphics/fb*/name`, so it
  works with bochs-drm (QEMU), simpledrm and efifb (UEFI/laptops) when the
  kernel provides `/dev/fb0`. Keyboard and mouse still use evdev
  (`/dev/input/event*`), with the stdin/serial fallback.
- Network badge reflects `rigel-net status` and toggles `rigel-net on|off`.

### Tests and docs

- `scripts/arch_test.sh` + `tests/arch_qemu_test.py`: boot the real
  `build/rigel-arch.iso` headless under **SeaBIOS** and **UEFI (OVMF)**, wait
  for the desktop, take QEMU screendumps, and check:
  - clean systemd boot, no emergency shell;
  - hostname `rigel`; `/etc/os-release` with `NAME="Rigel"`,
    `PRETTY_NAME="Rigel 0.17"`, `ID=rigel`, `ID_LIKE=arch`, `VERSION_ID=0.17`;
  - `rigel-desktop` is running as user `rigel`, not root;
  - real bash works, including a pty/bash command;
  - pacman database is populated, `core` and `extra` are configured, and
    `pacman -Q` / `pacman -Qi` work;
  - required tools are present: git, curl, nano, less, node, npm, python,
    ssh, sudo (and `sudo -n` works for `rigel`);
  - network is DOWN at boot: interface state DOWN, no DHCP client and no
    NetworkManager/systemd-networkd running, `rigel-net status` reports off;
  - `rigel-net on` gets an IPv4 lease on the QEMU user network and
    `rigel-net off` brings the link down again;
  - desktop screendump is a real Rigel desktop (graphite background, teal
    accents, many colours).
- Screendumps are saved to `build/rigel-arch-bios.png` (1280x800, 61,307
  bytes; 2,009 colours, 4,991 teal pixels, 980,409 dark pixels) and
  `build/rigel-arch-uefi.png` (1280x800, 61,388 bytes; 2,008 colours, 4,991
  teal pixels, 980,425 dark pixels). Both were viewed during this milestone:
  the top bar shows `RIGEL 0.17`, the Terminal shows a clean `rigel:~$`
  bash prompt (OSC/CSI sequences stripped), Files lists `/home/rigel` and Edit shows
  `notes.txt`. `docs/assets/rigel-desktop.png` is the SeaBIOS screendump
  (61,307 bytes, same bytes as `build/rigel-arch-bios.png`).
- `README.md`, `docs/ROADMAP.md` (0.17 done; next: setup wizard with coding
  packs and agents, disk installer, real laptop hardware support) and this
  `docs/ROUND17.md` are updated. The approved logo
  (`docs/assets/rigel-mark.svg`, `docs/assets/rigel-logo.jpg`) and MIT licence
  (`Copyright (c) 2026 Mark Sikorski (Ventqe)`) are unchanged.
- `./run.sh arch` is added to `run.sh`; the old `linux`, `bios`, `uefi` and
  default modes are preserved.

## Checks and results

All final checks ran on the final `build/rigel-arch.iso` (SHA-256
`0284505c...bb8ab35c`) built from this tree.

- `./scripts/build_desktop.sh`: exit 0. Built `build/rigel-desktop`, 1,020,816
  bytes, x86_64 static-pie musl (stripped); `./build/rigel-desktop --version`
  prints `Rigel desktop 0.17`.
- `./scripts/build_arch_iso.sh`: exit 0. Real `mkarchiso` from `archiso 92-1`
  ran in the Arch bootstrap; output `build/rigel-arch.iso` is 602,222,592
  bytes (574.3 MiB; `mkarchiso` reports 575M), SHA-256
  `0284505cca55426f88006b334d2961f13f0e7a8918fea8ea5311b792bb8ab35c`,
  with 171 packages and kernel `7.3.9-arch1-1`.
- `./scripts/arch_test.sh` - SeaBIOS boot: **25/25 checks passed** in 50.0s,
  exit 0; screenshot `build/rigel-arch-bios.png`, 1280x800, 61,307 bytes
  (2,009 colours, 4,991 teal pixels, 980,409 dark pixels).
- `./scripts/arch_test.sh` - UEFI (OVMF) boot: **25/25 checks passed** in
  77.6s, exit 0; screenshot `build/rigel-arch-uefi.png`, 1280x800, 61,388
  bytes (2,008 colours, 4,991 teal pixels, 980,425 dark pixels).
- Total Arch test pass count: **50/50** (25 per boot), overall script exit 0
  (`PASS: Rigel 0.17 Arch Base ISO booted under SeaBIOS and UEFI in headless
  QEMU; 50 checks passed across BIOS and UEFI, desktop screenshots saved`).
  Checks cover: clean systemd boot with 0 failed units; root shell on ttyS0;
  hostname `rigel`; os-release identity; Arch kernel `7.3.9-arch1-1`; ISO boot
  parameters; `rigel-desktop` running as user `rigel`; non-root UID 1000 and
  groups; tty1 autologin profile and desktop on tty1; real bash; populated
  pacman database (171 packages); `core`/`extra` repos; required tools
  (bash, coreutils, git, curl, nano, less, node, npm, python, ssh, sudo,
  pacman, ip, dhcpcd, rigel-net); tool versions; passwordless sudo; interface
  DOWN/no IPv4/no DHCP/NetworkManager/networkd at boot; `rigel-net status`;
  desktop screendump validity and PNG; `rigel-net on` DHCP lease;
  `rigel-net off` link down/IPv4 removed; no network daemon left afterwards.
- `./run.sh arch` smoke check: `RIGEL_SKIP_ARCH_BUILD=1 timeout 30 ./run.sh
  arch -display none -serial file:/tmp/rigel-arch-run.log` launched QEMU with
  `build/rigel-arch.iso`, displayed the `Rigel 0.17 - Arch Base` boot menu
  with `Rigel 0.17 Arch Base (Live, BIOS)` and started `Loading
  /rigel/boot/x86_64/vmlinuz-linux... ok`; the command was then stopped by
  the 30s timeout (exit 124). Full desktop boot is verified by the QEMU test
  above, not by this short smoke run.
- Preserved Alpine 0.16 test (`./scripts/linux_test.sh`): exit 0, **PASS**
  (`Rigel 0.16 Linux Light booted and passed the Linux QEMU checks`; screenshot
  `build/rigel-linux-desktop.png`, 1280x800, 56,501 bytes). The Alpine image
  and build scripts were not changed.
- Preserved old prototype checks (`make test`): exit 0. Host cargo tests
  passed (kernel library suite: 250 passed, 0 failed; `heap_alloc`
  integration test passed), and the old QEMU serial suite reported 229 `ok`
  checks with `PASS: Aegis booted in headless QEMU and passed all serial
  shell checks ...`. The prototype sources were not changed.
- Git commit pushed to `https://github.com/Ventqe/rigel` branch `main`: yes
  (final commit hash is in the hand-off message and `git log`; a document
  cannot contain the SHA of the commit that adds it). The temporary SSH deploy
  key used for the push was deleted immediately afterwards.

## What is unverified and limits

- **QEMU only.** Both boots were tested only in headless QEMU with the test's
  SeaBIOS and OVMF firmware, `bochs-display` and e1000 on QEMU user
  networking. No physical hardware, laptop panel, touchpad, USB boot media,
  Secure Boot, Ventoy or GPU was tested.
- **Build environment.** The ISO is built by the real `mkarchiso` inside a
  checksum-verified Arch bootstrap in a user-namespace chroot with mount
  compatibility shims, because this cloud VM is non-root and has no loop
  devices. A direct `sudo mkarchiso -v -w work -o out arch` build on a normal
  Arch host, and reproducible builds, are not verified here.
- **Live only, no persistence.** There is no installer, disk partitioning,
  persistence or disk encryption. All changes disappear on reboot.
- **Weak live security.** Live user `rigel` has no password and passwordless
  sudo; `ttyS0` auto-logs in as root; there is no login/lock screen, firewall,
  audit, Secure Boot or signed boot chain. Do not store secrets on this image.
- **No Wi-Fi or firmware.** `linux-firmware` is not installed, so Wi-Fi,
  many GPUs and some laptop keyboards/touchpads will not work. Networking was
  only tested with QEMU e1000 on user networking.
- **No coding agents.** Claude Code, Codex and other agents are deliberately
  not in 0.17; the setup wizard is the next milestone. No editor beyond nano
  and no IDE are installed.
- **pacman limits:** the local and sync databases and repos are present and
  `pacman -Q` works offline. Online `pacman -Sy`/package installation was not
  part of the final passing checks; one manual attempt in UEFI was slow and
  was not relied on. Full system upgrades are untested on the live media.
  `multilib` is not enabled. Package keys are Arch's normal keyring.
- **Desktop limits.** Software framebuffer rendering (`/dev/fb0`) only; no GPU
  acceleration, DRM dumb-buffer or Wayland/X11. No clipboard, Unicode input
  method or window manager. Edit is limited to 512 KiB. Terminal is a basic
  pty view, not a full VT emulator. Keyboard/mouse evdev was verified by device
  detection and framebuffer output, not by clicking every widget in an
  automated test. Serial fallback input is basic.
- **No DRM/KMS fallback if the kernel exposes no `/dev/fb0`.** simpledrm and
  efifb should give `/dev/fb0` and are supported by the scan, but only the
  QEMU bochs-display framebuffer path was actually tested here.
- **Network helper is simple.** `rigel-net` uses `dhcpcd` on the first
  non-loopback interface only; no Wi-Fi, static IP, proxy, VPN, firewall,
  interface chooser or TLS hardening beyond HTTPS clients. The top-bar badge
  runs the same helper; any failure is shown as a status message.
- **No external security review.** Build scripts, bootstrap chroot setup,
  rootfs overlay, systemd units, `rigel-net`, boot configuration and desktop
  are hobby code and have not been audited.
- **Preserved paths.** Alpine 0.16 and the own-kernel prototype are kept for
  history; they are not the active product and are not supported on Arch
  hardware/package changes. Only their existing checks are re-run.

## Repository map for this milestone

```text
arch/                         archiso-compatible profile: packages, pacman.conf, airootfs overlay, boot menu
scripts/build_arch_iso.sh     Arch bootstrap + real mkarchiso build -> build/rigel-arch.iso
scripts/arch_test.sh          Headless BIOS + UEFI QEMU test
tests/arch_qemu_test.py       Test driver and screenshot/check logic
run.sh                        new `arch` mode; old modes preserved
linux/desktop/                Shared desktop (version read from os-release, bash pty, fb scan)
docs/ROUND17.md               This milestone note
docs/assets/                  Logo and desktop screenshot (updated from Arch boot)
```
