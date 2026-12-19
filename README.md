<p align="center">
  <img src="docs/assets/rigel-logo.jpg" alt="Rigel logo: teal and white beacon star with a keyhole above the word RIGEL" width="300">
</p>

<h1 align="center">Rigel</h1>

<p align="center"><strong>a private OS for people who code.</strong></p>

Rigel is a small Linux-based operating system for coding and privacy. It boots
a real Linux kernel and a small Alpine Linux user space, then starts the
**Rigel desktop**: a Rust program that draws a graphite-and-teal desktop on the
Linux framebuffer and gives you a real shell, a real file browser and a real
text editor.

Rigel is an early hobby OS. It runs in QEMU today, not on a daily-driver
machine.

Rigel was formerly called **Aegis**. Milestones 1 to 15 were an own-kernel
research project written from scratch in Rust. That code is still in this
repository as the **research prototype** (see below); Rigel 0.16 is the Linux
distribution direction.

![Rigel desktop running in QEMU](docs/assets/rigel-desktop.png)

*The Rigel 0.16 desktop in QEMU: top bar with Terminal, Files, Edit and the
NET OFF badge; the Terminal runs a real `/bin/sh` on a pty.*

## What Rigel 0.16 is

Rigel 0.16 "Linux Light" is the first bootable Linux-based Rigel image:

- **Linux kernel:** Alpine Linux `linux-virt` 7.3.9-r0 (kernel
  `7.3.9-0-virt`, x86_64). It has virtio block, e1000, ext4, evdev input and
  the DRM/bochs framebuffer drivers. Needed modules are loaded from a small
  initramfs and the root filesystem; the image boots with QEMU `-kernel` and an
  initrd.
- **Root filesystem:** Alpine minirootfs 3.25.1 (musl libc, BusyBox) in an
  ext4 disk image, plus Rigel branding, boot scripts and the desktop app.
- **Rigel desktop:** a static Rust/musl userspace app (`rigel-desktop`) that
  renders on `/dev/fb0`, reads keyboards and mice through Linux evdev, and
  falls back to the serial console for input when no evdev keyboard is found.
- **Real Linux commands:** the Terminal spawns `/bin/sh` in a pty. Typing
  `uname -a`, `ls`, `cat /etc/os-release`, pipes (`echo hi | tr a-z A-Z`) and
  redirection (`echo x > /tmp/f`) runs real Linux programs from the rootfs.

Built-in BusyBox applets and the shell are available; there is no graphical
package manager, no installer and no full desktop environment yet.

## The desktop

<p align="center">
  <img src="docs/assets/rigel-mark.svg" alt="Rigel beacon star mark" width="96">
</p>

| Part | What it does |
| --- | --- |
| **Top bar** | Rigel wordmark, buttons for **Terminal**, **Files** and **Edit**, the **NET OFF / NET ON** badge (click to toggle the network), and the clock. |
| **Terminal** | Spawns `/bin/sh` in a pty and shows its output. Keyboard input goes to the focused shell; the window scrolls and resizes with the window. Real Linux commands, pipes and redirection work. |
| **Files** | Lists real folders and files from the Linux disk (`/`, `/home`, `/etc`, ...), opens folders, refreshes, and opens text files in Edit. |
| **Edit** | Opens and saves real text files. `Ctrl+S` saves; the status line shows the path, size and saved/modified state. A starter note opens from `/home/rigel/notes.txt`. |
| **Network badge** | Starts as **NET OFF**. Clicking it runs `/usr/sbin/rigel-net on` or `off`. |

Useful keys: `Alt+1`, `Alt+2`, `Alt+3` focus Terminal, Files and Edit;
`Ctrl+S` saves in Edit; `Ctrl+Alt+Q` leaves the desktop loop cleanly. Drag
windows by their title bars and click the close button to close them.

You can also start the desktop by hand in the guest:

```sh
rigel-desktop                 # framebuffer desktop (default at boot)
rigel-desktop --selftest      # non-interactive Terminal/Files/Edit self-test
rigel-desktop --render-test out.ppm --size 1280x720   # draw UI to a PPM file
rigel-desktop --serial-input  # read keyboard input from stdin as a fallback
```

## Privacy defaults

- **Networking is off after every boot.** The e1000 driver is loaded so the
  interface exists, but `rcS` leaves every physical interface DOWN and starts
  no DHCP client. Nothing is sent at boot.
- **Network on only when you ask.** Run `rigel-net on` in a shell or click the
  top-bar **NET OFF** badge to bring `eth0` up and request a DHCP lease. Use
  `rigel-net off` to stop DHCP and bring the link down, or `rigel-net status`
  to inspect it.
- **No telemetry, no accounts, no background upload.** Rigel does not include
  an updater, crash reporter, analytics or auto-login to any service.
- **No secret logging.** The desktop does not log shell input or file
  contents. The shell is a normal local root shell; anything you type is
  visible on your own screen and in the pty.
- **Local-only defaults.** Files, notes and saved edits stay on the ext4 disk
  image in `build/`.

## How to run Rigel in QEMU

Requirements:

- Linux x86_64 host (tested in a Linux container)
- Rust with `rustup`, plus the `x86_64-unknown-linux-musl` target (the desktop
  build script adds it if missing)
- QEMU (`qemu-system-x86_64`), `e2fsprogs` (`mke2fs`), `gzip`, `cpio` tools
  used by the build script, `curl` for the first Alpine download, and Python 3
  for the tests
- Internet access the first time, to download the Alpine kernel and minirootfs
  into `build/linux-cache/`

Build the desktop and the Linux image, then boot it with a window:

```sh
./run.sh linux
```

`./run.sh linux` calls `scripts/build_linux.sh` if the image is missing or
out of date, then starts QEMU with a 512 MiB RAM, one CPU, the Alpine
`linux-virt` kernel, the Rigel initramfs, the ext4 root disk
(`build/rigel-linux.img`) and an e1000 NIC on QEMU user networking. The NIC is
attached, but the guest keeps it DOWN by default. Files you save in Edit persist
in `build/rigel-linux.img` between boots; set `RIGEL_REBUILD_LINUX=1` to rebuild
the image from scratch (this resets it), or `RIGEL_NO_NET=1` to start QEMU
without a NIC.

Build pieces by hand:

```sh
./scripts/build_desktop.sh   # static musl Rust desktop -> build/rigel-desktop
./scripts/build_linux.sh     # Alpine download/cache + initramfs + ext4 image
```

### Getting a shell

- **In the desktop:** click **Terminal** in the top bar (or press `Alt+1`).
  The Terminal runs a real `/bin/sh` shell in a pty. Try `uname -a`, `ls`,
  `cat /etc/os-release`, `cat /etc/motd` or `rigel-net status`.
- **On the serial or text console:** the image starts a root shell on `ttyS0`
  and `tty1` (`/usr/sbin/rigel-shell`). With QEMU serial output enabled you see
  the login banner and can type commands directly. Early Rigel auto-logs in as
  root on these local consoles; there is no display manager or user login yet.
- **In QEMU with `./run.sh linux`:** add `-serial stdio` (extra arguments after
  `linux` go to QEMU) or use the QEMU `-display none -serial file:...` style
  setup used by the headless test.

The Linux image boot log and the desktop status lines also go to the serial
console (`Rigel desktop ready on /dev/fb0 WxH` and similar lines), which is how
the headless test follows the boot.

## Tests

Headless Linux QEMU test (boots the image, checks the Linux kernel and
userspace, runs the desktop self-test with real pty commands like `uname -a`
and `cat /etc/os-release`, checks networking is down, boots the desktop on the
framebuffer and saves a screenshot):

```sh
./scripts/linux_test.sh
```

It writes `build/rigel-linux-desktop.png` from a QEMU screendump. The Linux
build outputs stay in `build/` and are not committed (`build/rigel-linux.img`,
`build/rigel-linux-vmlinuz`, `build/rigel-linux-initrd.img`,
`build/rigel-linux-desktop.png`).

The old own-kernel prototype still has its own host and QEMU tests:

```sh
make test                    # builds prototype user programs, host tests and old QEMU suite
./scripts/build_user.sh      # old own-kernel user ELF programs
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
```

## What works

- Boots a real Linux 7.3.9-0-virt kernel to userspace in QEMU with an ext4
  rootfs and `rigel-desktop` running as a Linux process.
- Desktop renders at the framebuffer resolution on `/dev/fb0` (QEMU
  `bochs-display`), with evdev keyboard/mouse input and a serial fallback.
- Terminal runs real `/bin/sh` in a pty: `uname -a`, `ls`, `cat`, pipes,
  redirection, and BusyBox tools from the Alpine rootfs.
- Files lists real directories from the Linux filesystem and opens text files.
- Edit opens and saves real files; a saved file survives a reboot because it
  is written to the ext4 disk image.
- Network interfaces stay down at boot; `rigel-net on` / the NET badge turns
  `eth0` up with DHCP only when asked.
- Branding: hostname `rigel`, `/etc/os-release` with `NAME="Rigel"`,
  `PRETTY_NAME="Rigel 0.16"`, Rigel login banner/motd and desktop top bar.

## What is unfinished and honest limits

- **QEMU only.** Tested with QEMU TCG, one CPU, Bochs display and e1000; no
  physical hardware, no UEFI Secure Boot, no laptops/Wi-Fi/suspend/audio.
- **No installer or disk partitioning.** Rigel runs from a prepared ext4 image
  (`build/rigel-linux.img`) in QEMU; it does not install itself to a PC disk.
- **No package manager in the image.** It is a small Alpine minirootfs with
  BusyBox and the Rigel desktop. To install extra tools you would need to
  enable networking (`rigel-net on`), use `apk` manually after setting up
  repositories/DNS, or extend `scripts/build_linux.sh`.
- **Root auto-login.** Local and serial consoles log in as root without a
  password. There are no normal user accounts, no lock screen and no display
  manager yet.
- **Desktop is deliberately simple:** three windows, top bar buttons, fixed
  simple widgets, no clipboard, no multi-line selection, no Unicode input
  method, no file rename/delete UI, no drag-and-drop. Edit has a 512 KiB text
  limit and basic ASCII editing; Files opens text files in Edit.
- **Display support:** only the Linux framebuffer through `bochs-drm`
  (`/dev/fb0`) is tested. DRM dumb-buffer and other GPUs are not implemented or
  tested.
- **Network:** e1000 on QEMU user networking only; `rigel-net on` runs BusyBox
  `udhcpc` if present. No firewall, TLS client tooling or VPN. There is no
  telemetry, but there is also no network sandbox beyond the default link-down
  state.
- **Serial fallback input:** when no evdev keyboard is found the desktop reads
  stdin, and a text console shell is available; graphical behaviour without
  evdev is not fully tested.
- **Kernel/rootfs supply chain:** Alpine packages are pinned by version and
  SHA-256 in `scripts/build_linux.sh`; they are downloaded from Alpine's CDN.
  There is no offline mirror or signature check beyond the checksum.
- **No external security audit.** The build scripts, initramfs, desktop app
  and rootfs configuration are hobby code and have not been audited.

## Research prototype: own-kernel Aegis (milestones 1 to 15)

The `kernel/` crate, `src/`, `user/`, `tests/qemu_serial_test.py`, `run.sh`
without `linux`, and `docs/ROUND2.md` to `docs/ROUND15.md` are the earlier
own-kernel project (formerly named Aegis). It is a complete-for-scope learning
kernel: its own page tables and heap, scheduler, in-memory and encrypted
AegisFS data disk, user accounts and permissions, ELF64 user programs,
`fork`/`exec`/`waitpid`/signals/pipes, a privacy-default network stack, and a
framebuffer GUI with Terminal, Files, Edit and Status windows.

It is kept in this repository as a **research prototype**. Rigel 0.16 does not
boot it and does not build on it; the Linux image is the active product path.
Internal names such as the `AegisFS` filesystem, the `AEGISFS2` disk magic, the
`aegis` Cargo package, and `AEGIS_*` environment hooks remain in the prototype
for compatibility. The old prototype still builds with its pinned Rust offline
toolchain dependencies and has its own tests (`make test`); it is not part of
the Rigel 0.16 Linux image.

See `docs/ROUND15.md` for the prototype's final desktop milestone and
`docs/ROUND16.md` for the Linux pivot.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1 to 15 (research prototype);
  milestone 16 **Linux Light** (Linux kernel + Alpine rootfs + Rigel desktop
  running in QEMU).
- **Next:** GUI first-boot setup wizard with coding and agent packs; DHCP;
  USB keyboard and mouse plus AHCI for laptops; copy-on-write fork and faster
  redraw (prototype); TLS 1.3 and HTTPS; signed driver and tool packs; native
  agent client and LAN agent bridge.

The full list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md).

## Repository layout

```text
linux/desktop/      Rigel desktop app (Rust, static musl): fbdev, evdev, pty, Files, Edit
linux/rootfs/       Overlay files for the Alpine rootfs (rcS, inittab, os-release, motd, rigel-net)
scripts/build_linux.sh    Build the Alpine Linux image, kernel copy and initramfs
scripts/build_desktop.sh  Build build/rigel-desktop
scripts/linux_test.sh     Headless Linux QEMU logic/screenshot test
docs/               Roadmap, round notes and assets (docs/assets/rigel-mark.svg, rigel-logo.jpg)
kernel/, src/, user/, tests/, run.sh   Own-kernel research prototype (milestones 1-15)
build/              Local build outputs and disk images (git ignored)
```

## Licence

MIT License. See [LICENSE](LICENSE).

Copyright (c) 2026 Mark Sikorski (Ventqe)
