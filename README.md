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

**Current release: Rigel 0.18 "Ready to Code"** - a bootable Arch Linux live
ISO with a first-boot setup wizard that installs real coding agents (Claude
Code and Codex) and coding profiles, while keeping networking OFF at boot until
you turn it on. The Alpine Linux 0.16 "Linux Light" image and the earlier
own-kernel **Aegis** prototype (milestones 1 to 15) remain in this repository
as history and research, alongside the Arch path.

The parallel branch `rigel-store` adds **Rigel Store**, a private app store
window inside the desktop with a real `pacman` install/remove path, CLI and
screenshot. See [Rigel Store](#rigel-store) below and
[docs/ROUND-STORE.md](docs/ROUND-STORE.md).

![Rigel Setup wizard on first boot in QEMU](docs/assets/rigel-setup.png)

*Rigel 0.18 first-boot setup: graphite/teal wizard in front of the desktop,
with the top bar still showing NET OFF.*

![Fresh Rigel 0.18 desktop running in QEMU](docs/assets/rigel-desktop.png)

*Fresh 0.18 desktop after the wizard was completed and skipped on a later
session: Terminal on a real bash pty, Files, Edit and the NET OFF badge.*

## What Rigel 0.18 "Ready to Code" is

- **Real Arch Linux base:** x86_64 Arch Linux packages from the standard
  `core` and `extra` repositories, the current Arch `linux` kernel, `systemd`,
  `mkinitcpio` (with `mkinitcpio-archiso`) and `pacman`.
- **Live ISO:** `build/rigel-arch.iso`, built by `scripts/build_arch_iso.sh`
  from the archiso profile in `arch/`. It boots under **SeaBIOS** and **UEFI
  (OVMF)** with a Rigel boot menu entry and a clean systemd boot.
- **Desktop session:** the static Rust/musl `rigel-desktop` starts
  automatically on `tty1` as the normal, non-root live user **`rigel`**
  (auto-login, no password). It uses `/dev/fb0` (bochs-drm in QEMU,
  simpledrm/efifb on UEFI laptops) and evdev keyboard/mouse input.
- **First-boot setup wizard:** on first boot, with no saved setup file, the
  **Rigel Setup** window opens in front of the other windows. It is keyboard
  and mouse friendly (arrow keys/Tab, Enter, Space, or click) and has six
  steps plus Finish:
  1. **Welcome** - Rigel 0.18, "Private by default, ready to code."
  2. **Network choice** - **Keep it offline** (default) or **Turn network on
     for setup** (runs `rigel-net on`, shows progress, and on failure offers
     Retry, Continue offline or Back).
  3. **Coding setup** - pick a profile: **Just the basics** (default: git,
     node, npm, python, curl), **Web dev** (basics + pnpm, bun, TypeScript,
     Vite) or **Agent coder preloaded** (basics + Claude Code + Codex).
  4. **Coding agents** - Claude Code and Codex checkboxes, enabled only when
     the Agent coder profile is chosen and the network is on. The screen says
     what will be downloaded and that you sign in yourself later. Rigel never
     asks for or stores API keys or tokens.
  5. **Privacy** - shows the defaults plainly: network stays off at boot, no
     telemetry, no secret logging, live-only storage, setup file readable only
     by `rigel`.
  6. **Install** - real per-tool progress, plain errors with **Retry failed**
     or **Skip failed & finish**.
  7. **Finish** - lists exactly what was verified, failed or skipped and saves
     `/home/rigel/.config/rigel/setup.toml` (mode `0600`, owner
     `rigel:rigel`, directory `0700`).
- **Running agents for real:** the wizard calls
  `/usr/bin/rigel-setup-apply` as the live user. It runs the official npm
  packages pinned to `@anthropic-ai/claude-code@2.1.353` and
  `@openai/codex@0.179.0` (Web dev adds `pnpm@12.30.1`, `bun@1.5.0`,
  `typescript@7.1.2`, `vite@8.4.4`) and installs into `~/.local` so
  `claude` and `codex` resolve on the Terminal PATH. The helper checks the
  real binaries with `--version`; it is not a stub script.
- **Reopen the wizard:** run `rigel-setup` in the Terminal (or any shell as
  `rigel`); it asks the running desktop to show the wizard again, or starts
  `rigel-desktop --setup` if the desktop is not running.
- **Later sessions:** when `setup.toml` has `completed = true`, the desktop
  logs `Rigel Setup: skipped (setup file exists)` and does not show the wizard.
- **Coding base offline:** bash, git, curl, nano, less, coreutils, Node.js and
  npm, Python, OpenSSH and a real `sudo` are preinstalled in the ISO.
- **Live identity:** hostname `rigel`; `/etc/os-release` has `NAME="Rigel"`,
  `PRETTY_NAME="Rigel 0.18"`, `VERSION="0.18 (Ready to Code)"`, `ID=rigel` and
  `ID_LIKE=arch`.
- **Simple live session:** the live user `rigel` has passwordless sudo
  (`/etc/sudoers.d/10-rigel-live`). A root auto-login shell exists only on the
  serial console `ttyS0` for rescue and headless tests. There is no display
  manager, lock screen or installer yet. **Changes live in RAM and disappear
  on power-off/reboot.**

## The desktop

<p align="center">
  <img src="docs/assets/rigel-mark.svg" alt="Rigel beacon star mark" width="96">
</p>

| Part | What it does |
| --- | --- |
| **Top bar** | Rigel wordmark, version from `/etc/os-release` (`0.18`), buttons for **Terminal**, **Files**, **Edit** and **Store**, the **NET OFF / NET ON** badge (click to toggle the network), and the clock. |
| **Store** | Curated app catalogue with categories, keyboard search, detail pane with honest "Written in Rust" / "Standard app" badges, and real `pacman` install/remove. `rigel-store` opens it or runs the same code as a CLI. No account or telemetry. See [Rigel Store](#rigel-store). |
| **Setup wizard** | Modal first-boot window drawn by the same renderer: Welcome, Network, Coding, Agents, Privacy, Install and Finish. Reopen with `rigel-setup`. |
| **Terminal** | Spawns a real login shell on a pty: `bash` on Arch, `/bin/sh` fallback on Alpine. Keyboard input goes to the focused shell; the window scrolls and resizes. Real commands, pipes and redirection work; `claude --version` and `codex --version` run the installed agents. |
| **Files** | Lists real folders and files from the live filesystem (`/`, `/home`, `/etc`, ...), opens folders, refreshes, and opens text files in Edit. |
| **Edit** | Opens and saves real text files. `Ctrl+S` saves; the status line shows the path, size and saved/modified state. A starter note opens from `/home/rigel/notes.txt`. |
| **Network badge** | Starts as **NET OFF**. Clicking it runs `rigel-net on` or `off` (with `sudo -n` as `rigel`); the badge reads the real interface state. |

Useful keys: `Alt+1`, `Alt+2`, `Alt+3` focus Terminal, Files and Edit;
`Alt+5` (or `Alt+4`) opens Store; `Ctrl+S` saves in Edit; `Ctrl+Alt+Q` leaves
the desktop loop cleanly. In Store, just type to search, use `Tab` to switch
panes, arrows to move, `Enter` to select or act, `Esc` to go back and `Ctrl+R`
to reread installed state. In the setup wizard use
`Up/Down/Tab/Shift+Tab/Left/Right` to move, `Enter` to activate and `Space` to
tick a checkbox; clicking works too.

You can also start the desktop by hand in the guest:

```sh
rigel-desktop                 # framebuffer desktop (started on tty1 at boot)
rigel-desktop --setup         # start with the setup wizard open
rigel-desktop --selftest      # non-interactive Terminal/Files/Edit self-test
rigel-desktop --render-test out.ppm --size 1280x800   # draw UI to a PPM file
rigel-desktop --render-store out.ppm --store-query ripgrep --store-detail
rigel-setup                   # reopen the wizard in the running desktop
rigel-store                   # open Store in the running desktop
rigel-store search ripgrep    # search the catalogue from the Terminal
rigel-store info ripgrep      # show source, badge, licence, command, state
rigel-store install ripgrep   # real pacman install (network must be on)
rigel-store remove ripgrep    # real pacman -Rns removal
```

## Rigel Store

![Rigel Store in the Rigel desktop, captured from QEMU](docs/assets/rigel-store.png)

*Real QEMU screendump: Store window after ripgrep was installed through the
window's own Install action (real PS/2 key events) in the live ISO, with the
network on and the installed state read back from pacman.*

Rigel Store is a window in the same graphite-and-teal desktop and a command in
the Terminal. The catalogue is plain TSV data (`linux/desktop/data/store.tsv`)
compiled into `rigel-desktop`: 54 curated apps across Coding, Browsers, Privacy,
Media, Office and Utilities. It includes the Coding sections (editors,
terminals, git, tools, languages, databases, containers and agents), Firefox as
the normal browser, and **Rigel Browser** marked coming soon on Servo (not
built here).

- **Honest labels:** every app shows **Written in Rust** or **Standard app**.
  Rust picks come first inside each Coding section; where no real Rust app
exists, the normal app is listed. Claude Code and Codex stay in the Setup
wizard and Store links to it.
- **Verified catalogue:** `scripts/verify_store_catalogue.py` checks all 47
official package names against the live Arch repos, the 2 AUR names against
the AUR RPC, and the 2 Flatpak ids on Flathub. Current result: **54/54 PASS**.
- **Real install and remove:** official packages run
  `pacman -Sy --noconfirm`, then `pacman -S --noconfirm --needed <pkg>`, then
  verify with `pacman -Q`; removal runs `pacman -Rns --noconfirm <pkg>` and
  checks it is gone. The live ISO's passwordless `sudo -n` is used; no password
  is prompted or stored. AUR apps work only if `yay` or `paru` is already
  installed; Flatpak apps only if `flatpak` is installed. Otherwise the button
  plainly says what is missing.
- **Network off:** UI installs say "Network is off. Turn it on with
  rigel-net on." and start nothing. The CLI prints `network is off, turn it on
  with rigel-net on` and exits non-zero.
- **Private:** no accounts, no telemetry, no ratings, no reviews and no Store
  network code. Browsing, search and installed-state checks work offline.
- **Keyboard and mouse:** `Alt+5` or the Store button opens it; type to search
  (typing from Categories/List/Detail starts a fresh search across All
  categories); `Tab` switches Search/Categories/List/Detail; arrows move;
  `Enter` selects or acts; `Esc` goes back; `Ctrl+R` refreshes. Removal asks
  for a second Enter or click. Clicking rows and buttons works too.
- **QEMU check:** `tests/store_qemu_test.py` boots the real Arch live ISO,
turns the network on, opens the Store window with `rigel-store`, installs
  `ripgrep` by typing and pressing Enter in the window (real PS/2 key events),
  runs `rg --version` as `rigel`, captures the Store window and sends a real
  `Alt+5`, removes `ripgrep` through the window with confirmation, confirms it
  is gone, then installs and removes `bat` through the CLI, and confirms the
  offline install is refused. Result: **23/23 checks passed in 78.9 s** under
  SeaBIOS/KVM on the rebuilt ISO.

Details, exact commands and limits: [docs/ROUND-STORE.md](docs/ROUND-STORE.md).

## Privacy defaults

- **Networking is off after every boot.** The e1000 driver is loaded so the
  interface exists, but nothing brings it up, no DHCP client runs, and no
  NetworkManager is installed. `systemd-networkd` and the `dhcpcd` services
  are masked in the live image. The top bar shows **NET OFF**.
- **The wizard asks first.** "Keep it offline" is the default and finishes
  without any network. Only your explicit "Turn network on for setup" choice
  (or `rigel-net on` / clicking the badge) brings the link up and starts DHCP.
- **`rigel-net on` is the only switch.** Run `rigel-net on` in a shell or click
  the top-bar **NET OFF** badge. It finds the first non-loopback interface
  (for example `enp0s3` or `eth0`), brings the link up, starts `dhcpcd` on
  demand and waits for an IPv4 lease. **`rigel-net off`** stops it, flushes
  IPv4 and brings the link down; **`rigel-net status`** prints the state.
- **No telemetry, no accounts, no background upload.** Rigel does not include
  an updater, crash reporter, analytics or automatic sign-in to any service.
  Setup installs packages only from npm when you enable the network and choose
  a profile that needs them. pacman only contacts mirrors when you run it.
- **No secrets requested or logged.** Setup never asks for API keys, tokens or
  passwords. Sign in to Claude Code or Codex yourself in the Terminal later.
  The desktop logs plain state messages (no shell input, file contents or
  secrets) to `/tmp/rigel-desktop.log`; the helper log has tool states and
  versions only. `setup.toml` is mode `0600` in a `0700` directory.
- **Local-only by default, not hardened.** The live user is passwordless with
  passwordless sudo and the serial console gives a root shell. There is no
  firewall, no disk encryption, no Secure Boot and no audit yet. Do not enter
  real secrets on this live image.

## How to build and run the Arch ISO

Requirements for the build path used here:

- Linux x86_64 host with user namespaces enabled (`unshare -Urmpf` works)
- `curl`, `zstd`, GNU `tar`, Python 3 and QEMU (`qemu-system-x86_64`) for the
  tests; OVMF firmware files for the UEFI test
- Rust with the `x86_64-unknown-linux-musl` target for the desktop
- Internet access: the first build downloads the Arch bootstrap rootfs and
  packages; the setup wizard downloads agents from npm when you enable network

```sh
./scripts/build_arch_iso.sh      # -> build/rigel-arch.iso
./run.sh arch                    # boot the ISO in QEMU (SeaBIOS by default)
./run.sh arch -serial stdio      # extra arguments go to QEMU
RIGEL_ARCH_UEFI=1 ./run.sh arch  # boot with UEFI/OVMF
```

`./run.sh arch` builds the ISO if it is missing or sources are newer and starts
QEMU with the ISO as a CD-ROM, an e1000 NIC on QEMU user networking and
4096 MiB RAM. The NIC is attached, but the guest leaves it DOWN by default.
The wizard's online Agent coder profile needs room in the live RAM overlay:
installing both agents is roughly 1 GB, so `arch/profiledef.sh` passes
`cow_spacesize=3G`. The headless tests run with 2048 MiB RAM and passed both
agents under BIOS and UEFI; `./run.sh arch` uses 4096 MiB for headroom. The
basics path works fully offline.

To pre-stage npm packages into an ISO (optional, not used by the shipped 0.18
ISO), put a populated npm cache in `build/rigel-npm-cache` before building;
`scripts/arch_iso_inner.sh` copies it to `/usr/share/rigel/npm-cache` and
`rigel-setup-apply` installs with `npm --offline` from a local user copy.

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
[docs/ROUND18.md](docs/ROUND18.md). The 0.18 ISO is `602,222,592` bytes
(574.3 MiB) with SHA-256
`4de76f77f68fa990e1459f17dc7095db4691715becfa3ada4f5795596ea110b0`; ISO files
are never committed (`.gitignore` excludes `*.iso`).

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

See [docs/ROUND16.md](docs/ROUND16.md). The shared Rust desktop reads the
version from `/etc/os-release`; the 0.18 setup wizard is disabled when the
version is not 0.18, so a rebuilt 0.16 image still identifies as Rigel 0.16
and does not show it.

### Research prototype: own-kernel Aegis (milestones 1 to 15)

The `kernel/` crate, `src/`, `user/`, `tests/qemu_serial_test.py`, old
`./run.sh` modes (no argument, `bios`, `uefi`), `Makefile`, and
`docs/ROUND2.md` to `docs/ROUND15.md` are the earlier own-kernel project
(formerly named Aegis). It is a complete-for-scope learning kernel kept as a
**research prototype**. Rigel 0.18 does not boot it and does not build on it.
Internal names such as `AegisFS`, `AEGISFS2`, the `aegis` package and
`AEGIS_*` hooks remain in the prototype for compatibility. It still builds
with its pinned Rust offline dependencies and has its own tests:

```sh
make test                    # builds prototype user programs, host tests and old QEMU suite
./scripts/build_user.sh      # old own-kernel user ELF programs
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
```

## Tests

Headless Arch ISO QEMU test (boots the real `build/rigel-arch.iso` under both
SeaBIOS and UEFI/OVMF, drives the first-boot wizard with real QEMU monitor
key events, installs real Claude Code and Codex from npm over QEMU user
networking, runs them in the desktop Terminal, checks the saved setup file and
the second-session skip, and saves screendumps):

```sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh
./scripts/arch_test.sh        # builds the ISO first if missing
```

It writes wizard screenshots `build/rigel-wizard-{bios,uefi}-*.png`, fresh
desktop screenshots `build/rigel-arch-{bios,uefi}.png` and logs in `build/`
(build outputs stay in `build/` and are not committed). The committed
`docs/assets/rigel-setup.png` and `docs/assets/rigel-desktop.png` were copied
from verified QEMU screendumps (SeaBIOS run) and viewed during this milestone.
Current result on the Store-era ISO: **PASS**, 43/43 checks under SeaBIOS
(114.5 s) and 43/43 under UEFI/OVMF (122.1 s) - 86 total, exit status 0. The
console log also records every check label and any failure detail. The
Store-era run also fixed a pre-existing test race in `tests/arch_qemu_test.py`:
the wait for the second `install done` now requires `min_count=2`, so it waits
for the real online agent install instead of matching the earlier offline
line and failing a 30 s `step=finish` wait.

Rigel Store acceptance test (uses the same `build/rigel-arch.iso`; boot once
under SeaBIOS, network on, real `pacman` install/run/remove of ripgrep, Store
window screenshot and `Alt+5` check, offline install refusal):

```sh
./scripts/store_qemu_test.sh
```

It writes `build/rigel-store-qemu.png` and `build/store-qemu-*.log`. Current
result: **PASS, 23/23 checks in 78.9 s** (SeaBIOS, KVM) on the rebuilt ISO
with SHA-256 `df587414430479dddebb6f4689dabd6773ae9f8f60174162557c7f25a141873b`.
`cargo test --manifest-path linux/desktop/Cargo.toml` passes **10/10** Store
unit tests, and `python3 scripts/verify_store_catalogue.py` passes **54/54**.
The existing `arch_test.sh` suite was re-run on the same ISO: **PASS, 86/86**
(BIOS 43/43 in 114.5 s, UEFI 43/43 in 122.1 s), exit status 0; details in
[docs/ROUND-STORE.md](docs/ROUND-STORE.md).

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
  `RIGEL 0.18`.
- First boot opens Rigel Setup in front; the default offline path (Keep it
  offline + Just the basics) finishes with no network, saves mode-600
  `setup.toml` and leaves no DHCP lease or daemon.
- `rigel-setup` reopens the wizard; turning the network on in the wizard gets
  a real DHCP lease and shows NET ON.
- Agent coder preloaded installs the real official npm packages for Claude
  Code 2.1.353 and Codex CLI 0.179.0 into `/home/rigel/.local/bin`; both print
  their real versions (and Codex help) in the desktop Terminal; `setup.toml`
  records profile `agent`, network `on`, agents `claude-code` + `codex`, both
  `ok`.
- A second desktop session with the saved setup file skips the wizard and
  shows the normal 0.18 desktop with NET OFF.
- `pacman -Q` / `pacman -Qi` work offline from the populated local and sync
  databases; `core` and `extra` are configured.
- Rigel Store opens from the top bar, `Alt+5` or `rigel-store`, lists the
  54-entry curated catalogue, searches with the keyboard, shows honest Rust /
  Standard badges, and installs/removes a real official package (`ripgrep`)
  through real pacman and sudo in the live ISO.
- `python3 scripts/verify_store_catalogue.py` checks all 54 catalogue entries
  against the real Arch repos, AUR and Flathub: 54/54 pass.
- `rigel-net status` reports networking off at boot; `on` gets a DHCP lease
  and `off` stops it again.
- `os-release` reports `NAME="Rigel"`, `PRETTY_NAME="Rigel 0.18"`,
  `VERSION="0.18 (Ready to Code)"`, `ID=rigel`, `ID_LIKE=arch`; hostname is
  `rigel`.

Exact test counts and versions are in [docs/ROUND18.md](docs/ROUND18.md).

## What is still unverified and limited

- **QEMU only.** Tested headless in QEMU (SeaBIOS and UEFI/OVMF) with
  `bochs-display` and e1000. No physical hardware, laptop, Wi-Fi, USB, audio
  or suspend support is tested. `linux-firmware` is not in the live image yet.
- **No installer or persistence.** It is a live ISO: there is no disk
  partitioning, install-to-disk or persistence. `rigel-setup`, the agents in
  `~/.local` and `setup.toml` live in RAM and are lost on power-off/reboot.
  The "second boot skips the wizard" check restarts the desktop session on the
  same live boot; a true second boot cannot skip until persistence lands.
- **Network needed for agents and Web dev.** The online Agent path was proven
  in QEMU user networking with real npm downloads. Offline agent install is
  not verified in QEMU (the optional `build/rigel-npm-cache` staging path was
  not used in the shipped ISO). The Web dev profile's four pinned packages
  were CLI-checked on the host from the npm cache, not installed in the QEMU
  wizard test. Agent sign-in after install was not exercised; users sign in
  themselves in the Terminal.
- **Memory.** Both agents need about 1 GB in the RAM overlay; the ISO uses
  `cow_spacesize=3G`, the headless tests use 2048 MiB RAM (and passed) and
  `./run.sh arch` uses 4096 MiB for headroom. A 2 GiB machine can still use
  the offline basics path; both agents fit in the tested 2 GiB VM but 4 GiB is
  recommended.
- **No security hardening.** The live user has passwordless sudo, the serial
  console `ttyS0` auto-logs in as root, there is no disk encryption, no Secure
  Boot, no firewall, no user login/lock screen and no security audit. pacman
  package signatures are Arch's normal keyring.
- **Desktop limits.** Software framebuffer rendering only; no GPU
  acceleration, DRM dumb-buffer, clipboard, Unicode input method or window
  manager. Edit has a 512 KiB limit. Terminal is a basic pty view, not a full
  VT emulator. No full network panel.
- **Store limits.** Only `ripgrep` (through the Store window) and `bat`
  (through the CLI) were really installed and removed in QEMU; the other
  verified package names were not downloaded. The GUI Install and confirmed
  Remove actions were driven by real PS/2 key events; a real mouse click on
  the GUI buttons was not driven by QEMU. AUR and Flatpak install paths were
  not tested in QEMU because the ISO ships neither a helper nor Flatpak.
  Store installs use `pacman -Sy` before `-S` so an older live ISO can find
  current packages, and it relies on the live passwordless sudo. See
  [docs/ROUND-STORE.md](docs/ROUND-STORE.md).
- **Build environment.** ISO built by real `mkarchiso` in a checksummed Arch
  bootstrap user-namespace chroot with mount shims. A direct `sudo mkarchiso`
  build on a normal Arch host and reproducible builds were not tested here.
- **Boot variants.** Only QEMU SeaBIOS + SYSLINUX and OVMF + systemd-boot were
  exercised. No Secure Boot, Ventoy or USB install was tested.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1 to 15 (research prototype);
  milestone 16 **Linux Light** (Alpine, preserved); milestone 17 **Arch
  Base**; milestone 18 **Ready to Code** (setup wizard, real agent install,
  profiles, privacy defaults, Terminal verification).
- **Next:** **milestone 19 disk installer with persistence and encrypted
  home**; then **milestone 20 real laptop hardware pass**; then **agent hub
  and signed packs**. After that: clearer network panel, login/lock screen,
  richer desktop and broader hardware testing.

The full list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md). See
[docs/ROUND18.md](docs/ROUND18.md) for the current milestone notes, exact
versions, tests and limits.

## Repository layout

```text
arch/                         Arch archiso profile (airootfs overlay, packages, pacman.conf, SYSLINUX + systemd-boot menus)
scripts/build_arch_iso.sh     Build build/rigel-arch.iso from a verified Arch bootstrap rootfs
scripts/arch_test.sh          Headless Arch ISO QEMU test (SeaBIOS + UEFI/OVMF, wizard, real agents)
tests/arch_qemu_test.py       Python test driver for the Arch ISO (monitor key events + test hooks)
linux/desktop/                Rigel desktop app (Rust, static musl): fbdev, evdev, pty, Files, Edit, Store, setup wizard
linux/desktop/data/store.tsv  Curated Rigel Store catalogue (plain TSV, verified online)
scripts/verify_store_catalogue.py  Verify catalogue entries against Arch, AUR and Flathub
scripts/store_qemu_test.sh    Headless Store QEMU test on the Arch live ISO
tests/store_qemu_test.py      Python driver for the Store QEMU test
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
