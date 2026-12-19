# Milestone 16 - Linux Light: Rigel becomes a Linux distribution

Rigel 0.16 is a change of direction. Milestones 1 to 15 built an own-kernel OS
called Aegis. Milestone 16 keeps that code as a **research prototype** and makes
the active Rigel product a small Linux distribution with the Rigel desktop as a
Rust userspace app. The reason is simple: Mark wants real Linux programs and
coding agents (Claude Code, Codex, bash, Node) to run on Rigel. Rigel 0.16 is
the first bootable Linux-based Rigel image.

Tagline: **a private OS for people who code.**

## What changed

### Direction and prototype status

- The own-kernel code from milestones 1 to 15 is **not deleted**. `kernel/`,
  `src/`, `user/`, `tests/qemu_serial_test.py`, the old `run.sh` paths,
  `Makefile` and `docs/ROUND2.md` to `docs/ROUND15.md` stay as the research
  prototype (formerly Aegis).
- Rigel 0.16 does not boot or build on the prototype kernel. `./run.sh` (no
  mode argument, `bios`, `uefi`) still runs the old own-kernel prototype;
  `./run.sh linux` runs the new Linux image.
- Internal prototype names stay for compatibility: the `AegisFS` filesystem,
  the `AEGISFS2` disk magic, the `aegis` Cargo package, the two prototype
  crates (`kernel`, `aegis`) and the `AEGIS_*` environment hooks and paths
  such as `build/aegis-data.img`. The Linux image uses normal Linux ext4, not
  AegisFS.

### Linux kernel and root filesystem

Exact upstream sources (pinned in `scripts/build_linux.sh` by URL and SHA-256;
the script downloads them into the git-ignored `build/linux-cache/`):

| Piece | Version | Source URL | SHA-256 |
| --- | --- | --- | --- |
| Alpine minirootfs x86_64 | 3.25.1 (released 2026-12-15) | `https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/x86_64/alpine-minirootfs-3.25.1-x86_64.tar.gz` | `b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53` |
| Alpine linux-virt kernel package | 7.3.9-r0 (kernel `7.3.9-0-virt`, Linux 7.3.9 LTS) | `https://dl-cdn.alpinelinux.org/alpine/v3.25/main/x86_64/linux-virt-7.3.9-r0.apk` | `e773b4a1143447d6df88c716e9e4cc54c96edba3c7eb622849bdb5d88dcc8310` |

Package page: `https://pkgs.alpinelinux.org/package/v3.25/main/x86_64/linux-virt`
(Alpine Linux 3.25.1 downloads: `https://alpinelinux.org/downloads/`).

`scripts/build_linux.sh`:

- downloads and checksum-verifies the two Alpine files above;
- extracts `boot/vmlinuz-virt` to `build/rigel-linux-vmlinuz`;
- extracts the Alpine minirootfs, overlays `linux/rootfs/`, installs the
  needed uncompressed kernel modules (virtio_blk, ext4, jbd2, mbcache, crc16
  for the initramfs; evdev, psmouse, e1000, af_packet and the bochs-drm/fbdev
  chain for the rootfs), and copies `build/rigel-desktop` to
  `/usr/bin/rigel-desktop`;
- creates a tiny gzip/newc cpio initramfs (`build/rigel-linux-initrd.img`)
  with BusyBox, the storage/filesystem modules and an `/init` that mounts
  `/dev/vda` and switches root;
- builds the ext4 root disk `build/rigel-linux.img` with `mke2fs -d` (no root
  or loop mount needed on the host).

The image is booted in QEMU with `-kernel build/rigel-linux-vmlinuz -initrd
build/rigel-linux-initrd.img -drive file=build/rigel-linux.img,if=virtio
-append "root=/dev/vda rw rootwait console=tty0 console=ttyS0,115200"` and
`-vga none -device bochs-display`. This is a kernel+initramfs boot path with an
ext4 root disk, not a BIOS/UEFI bootloader install.

### Rigel desktop (`linux/desktop/`, built by `scripts/build_desktop.sh`)

- A Rust userspace program (std plus one small bitmap font dependency,
  `noto-sans-mono-bitmap = 0.2.0`, already in the offline Cargo cache; no other
  external crates; static `x86_64-unknown-linux-musl` binary at
  `build/rigel-desktop`) that opens `/dev/fb0` through the Linux framebuffer
  ioctls, memory-maps it and draws the graphite/teal Rigel interface itself.
- Reads keyboard and mouse from `/dev/input/event*` with evdev
  (`EV_KEY`, `EV_REL`, `BTN_LEFT`), tracks modifier keys, and supports a
  stdin/serial fallback (`--serial-input`, or automatic when no evdev keyboard
  is found). If `/dev/fb0` is missing, it starts a `/bin/sh` serial fallback.
- Top bar: Rigel wordmark, **Terminal**, **Files**, **Edit** buttons, a
  **NET OFF / NET ON** badge that runs `/usr/sbin/rigel-net on|off`, and a
  clock. Windows can be focused, dragged by the title bar and closed.
- **Terminal:** opens `/bin/sh` on a real pty (`openpty`/`fork`/`exec` via
  libc FFI), non-blocking reads, ANSI output cleanup, scrolling; keyboard
  input goes to the pty so real Linux commands, pipes and redirection work.
- **Files:** lists real directories with `std::fs`, navigates folders, shows
  sizes and opens text files in Edit.
- **Edit:** opens and saves real text files, Ctrl+S saves, shows path/size/
  modified state, 512 KiB limit.
- Selftest and render modes: `rigel-desktop --selftest` runs commands through
  the pty (`uname -a`, `cat /etc/os-release`, `printf`, a pipe, redirection),
  checks Files listing and Edit open/save/reopen on real `/tmp` files, checks
  the renderer colours, and prints `RIGEL_LINUX_SELFTEST_PASS`.
  `rigel-desktop --render-test OUT.ppm` draws the UI without a framebuffer.

### Rootfs branding, boot and privacy defaults (`linux/rootfs/`)

- `/etc/os-release`: `NAME="Rigel"`, `ID=rigel`, `ID_LIKE=alpine`,
  `VERSION_ID="0.16"`, `VERSION="0.16.0"`, `VERSION_CODENAME="Linux Light"`,
  `PRETTY_NAME="Rigel 0.16"`.
- Hostname `rigel`; ASCII login banner/motd
  (`Rigel 0.16 - "Linux Light"`); `/etc/profile` prompt `rigel:\w# `.
- `/etc/inittab` starts `rcS` plus a root shell on `ttyS0` and `tty1`
  (`/usr/sbin/rigel-shell`, which prints the banner; early auto-login as root,
  no display manager).
- `rcS` mounts proc/sys/devtmpfs/devpts/tmpfs, sets the hostname, loads the
  needed modules explicitly with `insmod`, brings `lo` up only, and keeps every
  physical network interface **DOWN** with no DHCP client. It prints status
  lines to `/dev/console`, starts `rigel-desktop` in the background on normal
  boots, or runs `rigel-desktop --selftest` when the kernel command line
  contains `rigel.selftest=1`.
- `/usr/sbin/rigel-net on|off|status [iface]`: `on` brings `eth0` up and runs
  BusyBox `udhcpc` (network on only when asked); `off` stops DHCP and brings
  the link down; `status` shows link/address state.

### Rebrand assets and docs

- `docs/assets/rigel-mark.svg` is a clean SVG recreation of the approved logo:
  a four-point beacon star in teal and white facets with a graphite keyhole in
  the centre on a graphite background, above the white RIGEL wordmark with a
  small teal star over the i.
- `docs/assets/rigel-logo.jpg` is a 1024x1024 JPEG version recreated from the
  same design (the original attached mockup was an attachment, not a file in
  the workspace; the JPEG was rendered from the same geometry and palette).
- `README.md` is rewritten for the Linux distribution, with the logo,
  tagline, features, screenshot, run/build instructions, privacy defaults,
  prototype note, limits and MIT licence line.
- `docs/assets/rigel-desktop.png` is a copy of the fresh QEMU screenshot
  `build/rigel-linux-desktop.png` from the Linux desktop boot.
- `docs/ROADMAP.md` marks milestone 16 complete and adds the next items.

## Checks and results

- Desktop static build: `./scripts/build_desktop.sh` - exit 0; `build/rigel-desktop`
  is a 1,000,272-byte stripped static-pie ELF x86_64 executable (Rust
  `x86_64-unknown-linux-musl`, the only crate dependency is
  `noto-sans-mono-bitmap = 0.2.0`).
- Linux image build: `./scripts/build_linux.sh` - exit 0; Alpine 3.25.1
  minirootfs and linux-virt 7.3.9-r0 checksums verified; kernel 13,521,408
  bytes, initramfs about 2.0 MiB, ext4 root image 192 MiB, 17 modules in the
  rootfs, desktop installed as `/usr/bin/rigel-desktop` (1,000,272 bytes).
- Headless Linux QEMU test: `./scripts/linux_test.sh` - exit 0 with **21 ok
  checks** (11 selftest checks + 10 desktop boot/screenshot/log checks),
  ending `PASS: Rigel 0.16 Linux Light booted and passed the Linux QEMU checks`.
  Selftest boot checks Linux 7.3.9-0-virt boot, initramfs ext4 mount,
  `/sbin/init`, Rigel banner/hostname `rigel`, `uname -a` in a real pty shell,
  `cat /etc/os-release` (`NAME="Rigel"`, `PRETTY_NAME="Rigel 0.16"`), pty
  pipe/redirection, Files/Edit save-read round trip, in-memory 1280x720
  renderer, and `RIGEL_LINUX_SELFTEST_PASS` + `RIGEL_LINUX_SELFTEST_EXIT=0`.
  Desktop boot checks the kernel booted and `Rigel desktop ready on /dev/fb0
  1280x800`, a root serial shell on ttyS0, serial commands `uname -a`,
  `cat /etc/os-release` and `hostname`, eth0 exists and `state DOWN`,
  `/sys/class/net/eth0/operstate` is `down`, no `udhcpc` runs, and a QEMU
  screendump (1280x800, 1865 colours, 4801 teal pixels) is saved. Logs:
  `build/linux-selftest.log`, `build/linux-desktop.log`,
  `build/linux-test-final.log`.
- `./run.sh linux` was also checked headless with
  `RIGEL_SKIP_LINUX_BUILD=1 ./run.sh linux -display none -serial file:/tmp/rigel-run.log`:
  the log showed the serial `rigel:~#` shell, `Rigel Terminal: shell started pid
  557` and `Rigel desktop ready on /dev/fb0 1280x800` (QEMU was stopped by a
  20 s timeout as expected).
- Screenshot: `build/rigel-linux-desktop.png` (1280x800 PNG, **56,713 bytes**)
  was saved by the test and viewed during this round. A copy is committed as
  `docs/assets/rigel-desktop.png`. It shows the graphite/teal Rigel desktop:
  top bar `RIGEL 0.16` with `Terminal`, `Files`, `Edit`, `up 00:01`, `NET OFF`;
  the Terminal window with a real pty prompt `rigel:/#`; the Files window at
  `/home/rigel` listing `hello.sh`, `notes.txt`, `README.txt`; the Edit window
  with `/home/rigel/notes.txt` and its 4-line starter text; the footer tagline
  `a private OS for people who code.` and status hints.
- Old own-kernel prototype: kept unchanged in the repo (it still builds and
  its tests still target the prototype). Host checks this turn:
  `cargo test -p kernel --lib --offline` passed **250 tests**,
  `cargo test -p aegis --test heap_alloc --offline` passed (`peak 18368
  bytes`), `cargo build --release --offline` exited 0 and
  `./scripts/build_user.sh` exited 0. Full old QEMU suite (run separately from
  the Linux image): `CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1
  ./scripts/qemu_test.sh --keep-serial build/m16-old2-test.log` exited 0 with
  **229 ok checks** and ended
  `PASS: Aegis booted in headless QEMU and passed all serial shell checks`.
- Git: source is committed and pushed to the public repository
  `https://github.com/Ventqe/rigel` (branch `main`) using the connected Ventqe
  GitHub account. The final commit hash is reported in the chat final report;
  the pushed tree contains this file.

## What is unverified and limits

- **Only QEMU TCG** with one CPU, 512 MiB RAM, `bochs-display` and e1000 on
  user networking was tested. No physical hardware, no UEFI boot path, no real
  display/GPU, no laptops, Wi-Fi, USB, audio or suspend.
- **No installer, disk writer or bootloader install.** Rigel boots as a
  QEMU `-kernel` + initrd + ext4 root disk image. The ext4 image is built on
  the host with `mke2fs -d` as a normal user; ownership/permissions come from
  the host user mapping and the guest runs as root.
- **Root-only, auto-login.** No normal user accounts, no password login, no
  lock screen, no display manager.
- **Minimal user space.** Alpine minirootfs + BusyBox applets + Rigel
  desktop. No graphical package manager, no `apk` repository setup in the
  image, no coding agents or editors pre-installed yet. Installing extra
  packages needs network setup/repositories by hand or a build-script change.
- **Desktop limits:** framebuffer only (`/dev/fb0`, bochs-drm), no DRM
  dumb-buffer/atomic API, no clipboard, no Unicode input, simple text
  rendering, Edit 512 KiB limit, Files opens text files in Edit but has no
  create/rename/delete UI, Terminal is a basic pty view without a full VT
  emulator (no alternate screen/cursor addressing beyond simple cleanup).
- **Network:** e1000 + QEMU user networking; `rigel-net on` uses BusyBox
  `udhcpc` if available. No TLS, firewall, proxy or packet filter; no DHCP
  client runs at boot. The serial console shell is root and networking can be
  enabled from it.
- **Boot security:** no Secure Boot, no signed kernel/rootfs verification
  beyond the Alpine download checksums, no disk encryption, root shell on
  serial/tty1. Do not put secrets on a Rigel image yet.
- **Kernel/rootfs supply chain:** Alpine 3.25.1 / linux-virt 7.3.9-r0 are
  pinned by version and SHA-256 but downloaded live from Alpine's CDN on the
  first build; offline builds need a pre-populated `build/linux-cache/`.
- **No security audit.** Rigel desktop, initramfs, rcS and build scripts are
  hobby code and unaudited. The old own-kernel prototype's own unverified list
  (in `docs/ROUND15.md`) still applies to that prototype only.
- **Logo JPEG**: recreated locally from the approved mockup geometry because
  the attached image was not present as a workspace file; the SVG is the clean
  vector source.
