<p align="center">
  <img src="docs/assets/rigel-logo.jpg" alt="Rigel logo: teal and white beacon star with a keyhole above the word RIGEL" width="300">
</p>

<h1 align="center">Rigel</h1>

<p align="center"><strong>a private OS for people who code.</strong></p>

Rigel is an **Arch-based Linux distribution** for coding and privacy. It boots a
real Arch Linux user space with systemd, pacman and current Linux tools, then
starts the **Rigel desktop** in a real Wayland graphics session: the **labwc**
(wlroots) compositor on DRM/KMS with GPU or software rendering, a persistent
black-and-white top bar, launcher, toasts and lock screen, and the Rigel
apps (a real VT/xterm-compatible Terminal, a real file browser, a real text
editor, Store, Setup, Installer and Rigel Browser) as real windows. The old
single-program framebuffer desktop remains as a safe fallback. The whole
interface is strictly monochrome: see
[docs/ROUND24.md](docs/ROUND24.md), [docs/ROUND23.md](docs/ROUND23.md) and
[docs/ROUND-DISPLAY.md](docs/ROUND-DISPLAY.md) for the release, stack and limits.

Rigel is an early hobby OS. It installs to a disk and boots in QEMU under BIOS
and UEFI today; it is not a daily-driver or hardened system yet.

**Current release: Rigel 0.24 "Monochrome"** - built on 0.23 "Real Display
Session" (`7174a13`). Rigel 0.24 carries one strict monochrome look over the
whole 0.23 tree: the real Wayland **labwc** session on DRM/KMS, the persistent
top bar, launcher, toasts and lock screen, and every Rigel app and window
(Terminal, Files, Edit, Store, Settings, Setup, Installer and Rigel Browser).
Only neutral greys, white and black are used; corners are square, borders are
1 px hairlines, shadows and glass are gone, and one monospace type scale is
used everywhere. All 0.23 behaviour is kept: the Wayland display session, the
ext-session-lock lock screen, the Settings window (`Alt+6`) with Wi-Fi picker
and touchpad toggles, the battery badge, brightness/volume on-screen
indicators, lid-close suspend and resume lock, and the framebuffer fallback.
The palette, type scale and rules live in one file,
`linux/desktop/src/theme.rs`. QEMU tests cover the session and apps under
BIOS and UEFI; physical GPU, input, multi-monitor, suspend and audio
verification is still listed plainly below.


The 0.21 **Rigel Store** (a private 54-app store window and `rigel-store` CLI
with real `pacman` install/remove), **Rigel Browser** (a separate Rust browser
on WebKitGTK 4.1 with tabs, bookmarks, history, find, downloads, tracker
blocking and a network-off page), the 0.20 real VT/xterm-compatible Terminal,
the 0.19 disk installer, encrypted home and normal login all remain in place.
The Alpine Linux 0.16 "Linux Light" image and the earlier own-kernel **Aegis**
prototype (milestones 1 to 15) remain in this repository as history and
research, alongside the Arch path.

![Rigel Setup wizard on first boot in QEMU](docs/assets/rigel-setup.png)

*Rigel first-boot setup: monochrome wizard in front of the live desktop,
with the top bar still showing NET OFF.*

![Rigel installer in QEMU](docs/assets/rigel-installer.png)

*Rigel installer (kept in 0.21): a guided monochrome path from disk
choice to encrypted home, account and bootloader.*

![vim running in the Rigel Terminal in QEMU](docs/assets/rigel-terminal-vim.png)

*vim in the Rigel Terminal on the live ISO: the real terminal emulator draws
the full-screen editor, its line numbers and its status line.*

![htop running in the Rigel Terminal in QEMU](docs/assets/rigel-terminal-htop.png)

*htop in the Rigel Terminal on the live ISO: live meters and process list
redrawn without flicker.*

![Fresh Rigel desktop running in QEMU](docs/assets/rigel-desktop.png)

*Fresh Rigel desktop: Terminal on a real bash pty, Files, Edit and the NET OFF
badge.*

## What Rigel 0.24 "Monochrome" is

- **One monochrome theme:** `linux/desktop/src/theme.rs` is the single source
  of the palette, type scale and spacing. The desktop, the Wayland session
  shell and Rigel Browser (included by path) build every surface from it.
- **Palette:** page `#050505`, panels and desktop `#0a0a0a`, surface
  `#0f0f0f`, title bar `#131313`, hairline `#2b2b2b`, text `#f2f2f2`, muted
  `#a3a3a3`, highlights `#ffffff`. Full table in
  [docs/ROUND24.md](docs/ROUND24.md).
- **Real Wayland session, in black and white:** labwc on DRM/KMS with writable
  runtime config and Mesa software fallback; persistent top bar (wordmark,
  version, Menu, Terminal, Files, Edit, Store, Settings, Browser, clock, NET
  and battery badges), launcher, toasts, brightness/volume OSD and
  ext-session-lock lock screen. labwc decorations, menus and window switcher
  use the neutral mono theme; the wallpaper is a flat monochrome backdrop.
- **Apps as real windows, in black and white:** Terminal (ANSI 0-15 neutral
  grey ramp, xterm 256-colour and truecolor parsing unchanged), Files, Edit,
  Store, Setup wizard, Installer, Settings (Wi-Fi picker + touchpad toggles)
  and Rigel Browser (mono GTK chrome plus mono start, offline and error
  pages). White fill with black text marks active, selected and focused
  controls; hairlines and white outlines mark the rest.
- **0.23 behaviour kept:** the real Wayland display session, lock and unlock,
  Wi-Fi scan/connect, battery and AC state, brightness/volume keys, touchpad
  toggles applied to labwc/libinput, lid-close suspend with lock on resume,
  and the single-program framebuffer fallback without `/dev/dri`.
- **Honest limits:** QEMU uses software rendering only; real GPU GLES2/DMA-BUF,
  physical keyboards/touchpads, multiple monitors, real suspend/resume,
  battery hardware, backlight, audio output and real Wi-Fi hardware are
  untested; no XWayland is installed.

Detailed release notes, test counts and ISO values:
[docs/ROUND24.md](docs/ROUND24.md). The 0.23 display session release notes are
kept in [docs/ROUND23.md](docs/ROUND23.md).

## What Rigel 0.23 "Real Display Session" added

## What Rigel 0.22 "Laptop Hardware Pass" is

- **Laptop firmware:** `linux-firmware` plus `linux-firmware-intel`,
  `linux-firmware-amdgpu`, `linux-firmware-radeon`, `linux-firmware-nvidia`,
  `linux-firmware-atheros`, `linux-firmware-broadcom`,
  `linux-firmware-realtek` and `linux-firmware-mediatek` are installed, so
  common Intel, AMD and Broadcom/Realtek/Atheros/MediaTek Wi-Fi, Bluetooth and
  graphics cards get their drivers and firmware locally. Firmware is loaded
  from the local filesystem only; nothing is sent anywhere.
- **Wi-Fi picker with iwd:** the Settings window lists nearby networks, asks
  for the password, saves it through **iwd** (`/var/lib/iwd/<ssid>.psk`, root,
  mode 600), connects and shows the connected SSID and IPv4 address. **iwd**
  was chosen over NetworkManager for its small footprint, simple per-network
  `.psk` files and direct fit with the existing off-by-default `rigel-net`
  model: iwd handles WPA/L2 only, `dhcpcd` handles IPv4/DNS, and neither runs
  at boot. `rigel-net on|off|status` also understands Wi-Fi.
- **Touchpad:** evdev capability detection plus hotplug rescan finds touchpads
  and keeps them separate from mice and keyboards. Tap-to-click, two-finger
  scroll and Natural scroll are **ON by default when a touchpad is found**;
  all three have toggles in Settings and persist in
  `~/.config/rigel/input.conf`.
- **On-screen indicators:** brightness Up/Down and volume Up/Down/Mute keys
  show a small OSD. `rigel-hw` drives `brightnessctl`, sysfs backlight and
  `alsa-utils` (`amixer`) on real hardware, with a state fallback when QEMU
  has no backlight or sound card.
- **Suspend, resume and lock:** closing the lid suspends through
  `/sys/power/state`; a udev rule enables input and lid wakeup. After resume
  the desktop locks and asks for the password, verified against `/etc/shadow`
  by the targeted `rigel-hw auth` helper (not `sudo -v`, which the live image's
  passwordless sudo would bypass).
- **Battery and power:** the top bar shows the battery percent and charging
  state from `/sys/class/power_supply`; only a `mains` adapter counts as AC
  online.
- **Real Arch Linux base:** x86_64 Arch Linux packages from the standard
  `core` and `extra` repositories, the current Arch `linux` kernel, `systemd`,
  `mkinitcpio`, `pacman`, `GRUB` and the Rigel desktop.
- **Live ISO with installer:** `build/rigel-arch.iso`, built by
  `scripts/build_arch_iso.sh` from the archiso profile in `arch/`. It boots
  under **SeaBIOS** and **UEFI (OVMF)** with a Rigel boot menu entry and a
  clean systemd boot.
- **Live first-boot setup wizard:** the **Rigel Setup** window opens on first
  live boot in front of the other windows. It asks about networking (Keep it
  offline is the default), coding profile, optional Claude Code and Codex,
  privacy and then installs the selected pieces. On the **Finish** screen a
  **Install Rigel** button opens the installer. You can also run
  `rigel-install` in the Terminal.
- **Real Terminal emulator:** the desktop **Terminal** is a VT/xterm-compatible
  terminal emulator written in Rust with no new crates, no web view and no GPU
  use. It parses escape sequences and keeps a real cell grid (columns, rows,
  attributes, colours, cursor, scrollback, alternate screen) and renders it
  with the existing pixel font. Full-screen programs work: **vim**, **htop**,
  **less**, **fzf**, **tmux**, the **Claude Code** and **Codex** terminal
  interfaces, and ordinary shells, pipes and redirection. The live ISO adds
  `vim`, `htop`, `fzf` and `tmux`; `nano` and `less` were already included.
- **Terminal features:**
  - cursor addressing and movement (CUP, CUU, CUD, CUF, CUB, CHA, VPA, CNL,
    CPL), erase (ED, EL, ECH), insert/delete characters and lines (ICH, DCH,
    IL, DL), scroll regions (DECSTBM) and scroll up/down (SU, SD);
  - save/restore cursor, carriage return, line feed, backspace, tab, autowrap
    with pending-wrap, wide CJK/emoji cells and one combining mark per cell;
  - primary and alternate screen buffers (47, 1047, 1048, 1049);
  - ANSI colours 0-15 from the monochrome ramp, while the xterm 256-colour
    palette and 24-bit truecolor still render as requested, with bold, dim,
    italic, underline and reverse;
  - OSC 0/2 window title, OSC 8 hyperlinks (shown with underline, not
    clickable), cursor show/hide and block/underline/bar cursor shapes;
  - 2000 lines of scrollback with `PgUp`/`PgDn` and `Shift+PgUp`/`Shift+PgDn`;
  - bracketed paste (`?2004`), basic mouse reporting (`?1000`, `?1002`,
    `?1003`, X10 and SGR `?1006`) and DSR/DA replies;
  - raw input for `Ctrl+C`, `Ctrl+D`, `Ctrl+Z`, `Ctrl+L`, `Ctrl+R`, arrows
    (including application cursor mode), `Home`, `End`, `PgUp`, `PgDn`, `Tab`,
    `Shift+Tab` and `Escape`;
  - desktop-internal copy and paste: mouse drag selects text;
    `Ctrl+Shift+C` copies, `Ctrl+Shift+V` or `Shift+Insert` pastes, and the
    Terminal title bar has **Copy** and **Paste** buttons;
  - a resize grip in the Terminal window bottom-right corner resizes the
    window, redraws the grid and updates the pty window size (`TIOCSWINSZ`).
- **Guided disk installer:** same monochrome style, keyboard and mouse
  friendly:
  1. **Disk** - lists whole candidate disks with model and size, warns that
     the whole disk will be erased, requires typing the disk name (for example
     `vda`) to confirm, and refuses the live USB or CD itself.
  2. **Account** - full name, username, hostname, password and confirmation.
     It notes that you sign in to coding agents yourself later. Rigel never
     asks for or stores API keys or tokens.
  3. **Encryption** - **Encrypted home is ON by default**: LUKS2 with your
     login password. Root stays an unencrypted ext4 partition for reliable
     boot; only home is encrypted. You can turn encrypted home off with a
     clear explanation.
  4. **Bootloader** - detects the boot mode. **UEFI:** GRUB with an EFI system
     partition. **BIOS:** GRUB with a BIOS boot partition.
  5. **Summary and progress** - shows the chosen disk, account, encryption and
     boot mode, then real per-step progress with plain errors. If a step
     fails, the installer cleans up and wipes the chosen disk again instead
     of leaving a half-broken boot.
  6. **Done** - remove the live medium and reboot. Log in at `tty1` or the
     serial console with your user password. The desktop starts on `tty1`
     after login.
- **Installed system layout:** GPT disk with a 512 MiB EFI system partition
  (UEFI) or 1 MiB BIOS boot partition (BIOS), an 8 GiB unencrypted ext4 root,
  and a home partition that is LUKS2-encrypted by default. The encrypted home
  unlocks at login with your login password through a small PAM helper script
  and stays mounted until shutdown.
- **Normal Arch behaviour:** pacman has the standard `core` and `extra`
  repositories; the new user is in `wheel` and uses normal `sudo` with a
  password. There is **no passwordless sudo**, no automatic root login and no
  automatic user login. Root is locked. The serial console stays, but it is a
  normal login prompt.
- **Saved choices and agents:** setup choices
  (`~/.config/rigel/setup.toml`) and installed agents in `~/.local` are copied
  from the live user into the new encrypted home. The setup wizard runs once
  only when there is no saved setup file; after a completed setup it does not
  run again on later boots.
- **Privacy stays the default:** networking interfaces start DOWN on first
  boot, no DHCP client runs, the top bar shows NET OFF and no telemetry or
  secret logging is added.
- **Reopen the wizard or installer:** `rigel-setup` reopens the setup wizard;
  `rigel-install` reopens the installer in the running desktop (or starts
  `rigel-desktop --install`).
- **Live identity:** hostname `rigel`; `/etc/os-release` has `NAME="Rigel"`,
  `PRETTY_NAME="Rigel 0.22"`, `VERSION="0.22 (Laptop Hardware Pass)"`,
  `ID=rigel` and `ID_LIKE=arch`.
- **Live session remains:** the live user `rigel` has passwordless sudo for
  the live demo; a root shell exists only on the serial console `ttyS0`. On
  the installed system, only the targeted helpers (`rigel-wifi`, `rigel-hw`,
  `rigel-net`) have a NOPASSWD rule in `/etc/sudoers.d/10-rigel-helpers`;
  normal `sudo` still asks for a password.
  **Changes in the live session live in RAM and disappear on power-off.**

## How to install Rigel 0.22

### Requirements

- A clean **whole disk of at least 12 GiB** for the installed system. The
  installer erases the whole chosen disk: partition table, filesystems and all
  data on it.
- A machine that boots from the live ISO under UEFI or BIOS. The automated
  tests use QEMU with a sparse disk image; never point the installer at a host
  disk.
- For the live **Agent coder preloaded** profile, networking is needed during
  the live setup to download Claude Code and Codex from npm. 4 GiB RAM is
  recommended for the live session (the automated tests pass with 2 GiB).
  The offline **Just the basics** profile works without networking.
- The installer is included in `build/rigel-arch.iso`. See "How to build and
  run the Arch ISO" below.

### Install steps

1. Boot the live ISO under UEFI or BIOS. The Rigel desktop starts as the live
   user `rigel`.
2. Complete **Rigel Setup** (network choice, profile, agents, privacy, Install,
   Finish). This saves your choices to `~/.config/rigel/setup.toml` and
   installs any chosen agents into `~/.local`. If you want agents on the
   installed system, turn the network on for setup and choose **Agent coder
   preloaded** (or **Web dev**) here first.
3. On the Finish screen choose **Install Rigel**, or close the wizard and run
   `rigel-install` in the Terminal.
4. In the installer, pick the target disk. Read the warning. Type the disk
   name shown (for example `vda` or `sda`) to confirm that the whole disk may
   be erased.
5. Enter your full name, username, hostname and password twice. You sign in
   to Claude Code or Codex yourself later in the Terminal.
6. Leave **Encrypted home** on (recommended). Read the plain-language
   explanation: home is LUKS2-encrypted with your login password; root stays
   unencrypted so the system boots reliably without an extra unlock prompt.
7. Check the summary. The installer detects **UEFI** (GRUB + EFI system
   partition) or **BIOS** (GRUB + BIOS boot partition).
8. Press **Install** and watch the real per-step progress. If a step fails,
   read the plain error; the installer rolls back and wipes the chosen disk so
   it is not left half-broken.
9. When it says **Done**, close the installer, remove the live USB or CD, and
   reboot. Log in at the tty1 login prompt or the serial console with your
   user password. The first desktop login starts Rigel; the encrypted home
   unlocks with that password. If there is no saved setup file, the setup
   wizard opens once; after it finishes it does not open again.

### Disk layout, encryption and dual boot

- **Partitions (GPT):** UEFI: 512 MiB FAT32 EFI system partition, 8 GiB ext4
  root, remainder as the home partition. BIOS: 1 MiB BIOS boot partition,
  8 GiB ext4 root, remainder as the home partition.
- **Encryption:** LUKS2 on the home partition with the login password, by
  default. Root is unencrypted ext4. There is no separate recovery key and no
  password-reset path for the encrypted home: if you forget the password, the
  home data cannot be unlocked. If the LUKS header is damaged, the home data
  is lost. The home partition stays mounted while you are logged in until
  shutdown.
- **Root unencrypted is a deliberate choice.** It keeps GRUB and boot simple
  and reliable for this milestone. Only home is encrypted. See the limits
  below.
- **Dual boot:** the installer erases the whole chosen disk. It does not
  shrink Windows or other partitions and does not add a Windows entry to the
  boot menu. Do not install over a disk that holds another operating system
  or data you need. Manual partitioning for dual boot is outside this
  installer's scope.
- **Serial console:** it stays available, but it is a normal login prompt, not
  a root shell. Log in as your user with your password; root is locked.

## Safety guard for disk changes

All destructive disk work runs inside the guest and only through the
installer helper. The helper:

- accepts only a whole block device (for example `/dev/vda` or `/dev/sda`),
  never a partition;
- refuses the live boot medium and its parent disk (the live CD or live USB is
  never a target), and refuses disks that are mounted or have mounted
  partitions;
- requires a minimum disk size of 12 GiB;
- routes `sgdisk`, `mkfs`, `dd`, `wipefs` and `cryptsetup` through wrapper
  functions that first validate the chosen target and then use only that
  device;
- on failure, unmounts everything and wipes the chosen disk so it does not
  leave a half-broken boot.

The installer never touches host disks. The automated tests use only QEMU with
sparse disk image files under `build/` (git-ignored). The guard also has
non-destructive checks: the disk list and `--check-disk` refuse the live
medium and partitions. The 0.21 Store and Browser changes do not touch the
disk guard or any installer code path.

## The desktop

<p align="center">
  <img src="docs/assets/rigel-mark.svg" alt="Rigel beacon star mark" width="96">
</p>

| Part | What it does |
| --- | --- |
| **Top bar** | Rigel wordmark, version from `/etc/os-release` (`0.22` on the live ISO and installed system), buttons for **Terminal**, **Files**, **Edit**, **Store** and **Settings**, the **NET OFF / NET ON** badge (click to toggle the network), the battery/power indicator (percent + charging state) and the clock. |
| **Store** | Curated app catalogue with categories, keyboard search, detail pane with honest "Written in Rust" / "Standard app" badges, and real `pacman` install/remove. `rigel-store` opens it or runs the same code as a CLI. No account or telemetry. See [Rigel Store](#rigel-store). |
| **Setup wizard** | Modal first-boot window drawn by the same renderer: Welcome, Network, Coding, Agents, Privacy, Install and Finish. Reopen with `rigel-setup`. |
| **Installer** | Guided monochrome disk installer: Disk, Account, Encryption, Summary, Progress and Done. Open from the setup Finish screen or with `rigel-install`. |
| **Terminal** | Real VT/xterm-compatible terminal emulator on a pty: `bash` on Arch, `/bin/sh` fallback on Alpine. Draws a live cell grid with colours and cursor; runs full-screen programs such as vim, htop, less, fzf, tmux, `claude` and `codex`. Has scrollback, mouse selection, copy/paste, mouse reporting and a resize grip. |
| **Files** | Lists real folders and files from the live filesystem (`/`, `/home`, `/etc`, ...), opens folders, refreshes, and opens text files in Edit. |
| **Edit** | Opens and saves real text files. `Ctrl+S` saves; the status line shows the path, size and saved/modified state. A starter note opens from `/home/rigel/notes.txt`. |
| **Settings** | Wi-Fi picker (list networks, ask password, save, connect, show connected SSID/IP) and touchpad toggles (tap-to-click, two-finger scroll, Natural scroll). Opens with `Alt+6` or the Settings top-bar button. |
| **Network badge** | Starts as **NET OFF**. Clicking it runs `rigel-net on` or `off` (with `sudo -n` as the live user); the badge reads the real interface state. Wi-Fi stays off until the Settings picker scans/connects. |

### Terminal keys and mouse

| Action | Keys or mouse |
| --- | --- |
| Send a normal key or control code | Typing, `Tab`, `Escape`, `Ctrl+C`, `Ctrl+D`, `Ctrl+Z`, `Ctrl+L`, `Ctrl+R` and other `Ctrl+<letter>` codes go to the focused program as raw bytes. |
| Arrows and navigation | Arrow keys, `Home`, `End`, `PgUp`, `PgDn`, `Shift+Tab`; arrows switch to application cursor mode when a program asks for it. |
| Scrollback (main screen) | `PgUp`/`PgDn` or `Shift+PgUp`/`Shift+PgDn` scroll the 2000-line buffer. On the alternate screen, `PgUp`/`PgDn` go to the program (for example `less` and `tmux`). |
| Select and copy | Drag with the left mouse button in the Terminal grid to select text, then press `Ctrl+Shift+C` or click **Copy** in the Terminal title bar. |
| Paste | Press `Ctrl+Shift+V` or `Shift+Insert`, or click **Paste** in the Terminal title bar. If the running program enabled bracketed paste, Rigel wraps the text in `ESC[200~` ... `ESC[201~`. |
| Program mouse | When a program enables mouse reporting (`?1000`, `?1002`, `?1003`), clicks, drags (in drag/any mode) and the wheel are sent to the program in X10 or SGR format. Otherwise the mouse selects text or scrolls locally. |
| Resize | Drag the bottom-right corner grip of the Terminal window. The grid resizes and the pty window size is updated so programs redraw to the new size. |

The clipboard is **inside the Rigel desktop only** (Rigel Terminal's own
copy/paste buffer); the session exports no external system clipboard to
other apps in 0.24. The Rigel session runs in Wayland (labwc); the old
single-program framebuffer desktop remains as a fallback. Useful keys:
`Alt+1`, `Alt+2`, `Alt+3` focus Terminal, Files and Edit; `Alt+4`/`Alt+5`
open Store; `Alt+6` opens Settings; `Alt+Tab` switches windows; `Alt+F4`
closes the focused window; `Ctrl+Alt+L` or `Win+L` locks the screen;
`Win+D` opens the launcher; `Ctrl+S` saves in Edit. In the fallback
framebuffer desktop `Ctrl+Alt+Q` leaves the desktop loop cleanly. In
Settings, `Tab` switches Wi-Fi/Touchpad,
arrows select, `R` rescans Wi-Fi, `Enter` connects or opens the password
prompt, and `Space`/`Enter` toggles touchpad options. In the password prompt
type the passphrase and press `Enter`, or `Esc` to cancel. In Store, just type to search, use `Tab` to switch panes, arrows to
move, `Enter` to select or act, `Esc` to go back and `Ctrl+R` to reread
installed state. In the setup wizard and installer use
`Up/Down/Tab/Shift+Tab/Left/Right` to move, `Enter` to activate, `Space` to
tick a checkbox and normal typing in text fields; clicking works too.

You can also start the desktop by hand in the guest:

```sh
rigel-session                 # Wayland session (labwc); falls back to rigel-desktop without DRM
rigel-shell activate rigel-terminal   # focus a running Rigel window (app_id, e.g. rigel-files)
rigel-lock                    # lock the session now
rigel-desktop                 # framebuffer desktop (fallback / manual start)
rigel-desktop --setup         # start with the setup wizard open
rigel-desktop --install       # start with the installer open
rigel-desktop --selftest      # non-interactive Terminal/Files/Edit self-test
rigel-desktop --render-test out.ppm --size 1280x800   # draw UI to a PPM file
rigel-desktop --render-store out.ppm --store-query ripgrep --store-detail
rigel-setup                   # reopen the setup wizard in the running desktop
rigel-install                 # reopen the installer in the running desktop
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

Rigel Store is a window in the same black-and-white desktop and a command in
the Terminal. The catalogue is plain TSV data (`linux/desktop/data/store.tsv`)
compiled into `rigel-desktop`: 54 curated apps across Coding, Browsers, Privacy,
Media, Office and Utilities. It includes the Coding sections (editors,
terminals, git, tools, languages, databases, containers and agents), Firefox as
the normal browser. The Store catalogue entry for **Rigel Browser** still says
"coming soon" because it is not a pacman package; Rigel Browser now ships in
0.21 as a separate binary (see [Rigel Browser](#rigel-browser)).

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
  offline install is refused. Result: **23/23 checks passed in 95.7 s** under SeaBIOS/KVM on the 0.22 ISO

Details, exact commands and limits: [docs/ROUND-STORE.md](docs/ROUND-STORE.md).

## Rigel Browser

![Rigel Browser in QEMU under Xvfb loading https://example.com](docs/assets/rigel-browser.png)

*Rigel Browser on the live Arch ISO (QEMU): real WebKitGTK 4.1 engine, real TLS,
real page title "Example Domain". The Rigel desktop is raw framebuffer with no
X11/Wayland display, so the test runs the window under Xvfb; see the display
limit below.*

**Rigel Browser** is a separate Rust binary and crate in
`browser/`, installed in the Arch image as `/usr/bin/rigel-browser`. It does not
touch the desktop build.

- **Engine:** WebKitGTK 4.1 (crate `webkit2gtk` 2.0 + `gtk` 0.18; Arch packages
  `webkit2gtk-4.1` 2.54.5 and `gtk3` 1:3.24.52). A Servo backend stays behind
  the `servo-backend` Cargo feature flag and is **blocked for now**; the build
  fails with the reason written down in [docs/ROUND-BROWSER.md](docs/ROUND-BROWSER.md).
- **Why not Servo yet:** Servo 0.9.0 (`servo` crate) has no prebuilt embeddable
  library, Arch only packages the `servo` demo shell (`servoshell`), and a cold
  Servo build takes hours and several GB on 4 cores. WebKitGTK builds here in
  about two minutes and ships a 634 KB binary.
- **Look:** black and white minimalist, square corners, monospace chrome and
  pages, no glass: tab bar, address and
  search bar (DuckDuckGo fallback), Back/Forward/Reload/Home, bookmarks,
  history, Clear History, Find in page, downloads to `~/Downloads`.
- **Privacy by default:** the browser makes no network request until you open a
  page, has no telemetry and no accounts, uses an ephemeral WebKit session
  (cookies and cache stay in RAM), sends an honest user agent ending in
  `RigelBrowser/0.1`, and blocks third-party requests to a small built-in list
  of tracker and ad hosts (unit tested).
- **Rigel network stays off:** while `rigel-net status` is off, opening a web
  page shows a local **"Network is off"** page and sends nothing; it does not
  hang. Turn the network on with `rigel-net on` or the top-bar NET OFF badge.
- **Local plain files:** history (`~/.local/share/rigel-browser/history.tsv`)
  and bookmarks (`bookmarks.tsv`) are tab-separated text, mode 600; Clear
  History empties the history file.
- **Firefox stays installed** as the fallback browser for sites that fail in
  Rigel Browser.
- **Launchers:** a standard desktop entry (`/usr/share/applications/rigel-browser.desktop`)
  is installed for the desktop menu, and `rigel-browser` runs from the
  Terminal. The live desktop draws directly to the framebuffer with no
  X11/Wayland display: on that desktop `rigel-browser` prints a plain message
  and exits. The browser window needs an X11 or Wayland session; the QEMU check
  runs it under Xvfb.

```sh
rigel-browser                      # local start page (no network)
rigel-browser --url https://example.com
rigel-browser --net-status         # NET ON / NET IDLE / NET OFF
rigel-browser --help
./scripts/build_browser.sh         # build the crate in the Arch bootstrap + unit tests
./scripts/browser_test.sh          # QEMU test on the Arch ISO (offline + online + screenshot)
```

Details, evidence, research links, tests and honest limits:
[docs/ROUND-BROWSER.md](docs/ROUND-BROWSER.md).


## Privacy defaults

- **Networking is off after every boot.** Both the live ISO and the installed
  system leave network interfaces DOWN at boot; no DHCP client runs, iwd is
  not enabled at boot, and no NetworkManager is installed. `systemd-networkd`
  and `dhcpcd` services are masked. The top bar shows **NET OFF** until the
  Wi-Fi picker or `rigel-net` turns networking on explicitly.
- **The wizard asks first.** "Keep it offline" is the default and finishes
  without any network. Only your explicit "Turn network on for setup" choice
  (or `rigel-net on` / clicking the badge) brings the link up and starts DHCP.
- **Explicit switches only.** Run `rigel-net on` in a shell, click the
  top-bar **NET OFF** badge (wired), or use the desktop **Settings Wi-Fi
  picker** (wireless). `rigel-net on` brings the first non-loopback interface
  up and gets an IPv4 lease with `dhcpcd`. The Wi-Fi picker starts `iwd` on
  demand, saves the passphrase with iwd and runs `dhcpcd` on the station after
  association. **`rigel-net off`** stops `iwd`, `dhcpcd` and Wi-Fi links or
  flushes wired IPv4 and brings the link down; **`rigel-net status`** prints
  the state including a connected Wi-Fi SSID/IP.
- **No telemetry, no accounts, no background upload.** Rigel does not include
  an updater, crash reporter, analytics or automatic sign-in to any service.
  Setup installs packages only from npm when you enable the network and choose
  a profile that needs them. pacman only contacts mirrors when you run it.
- **No secrets requested or logged.** Setup never asks for API keys, tokens or
  passwords. Sign in to Claude Code or Codex yourself in the Terminal later.
  The tests start the agent interfaces only up to their sign-in screens and do
  not sign in, enter credentials or store API keys. The installer never logs
  your account password; the desktop logs plain state messages (no shell
  input, file contents or secrets) to `/tmp/rigel-desktop.log`; the setup
  helper log has tool states and versions only. `setup.toml` is mode `0600`
  in a `0700` directory.
- **Installed system is stricter than live:** no passwordless sudo, root
  locked, no automatic login, and encrypted home by default. The live image
  still has passwordless sudo and a root serial shell for rescue and tests; do
  not enter real secrets on the live image.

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
./run.sh arch                    # boot the live ISO in QEMU (SeaBIOS by default)
./run.sh arch -serial stdio      # extra arguments go to QEMU
RIGEL_ARCH_UEFI=1 ./run.sh arch  # boot with UEFI/OVMF
```

`./run.sh arch` builds the ISO if it is missing or sources are newer and starts
QEMU with the ISO as a CD-ROM, an e1000 NIC on QEMU user networking and
4096 MiB RAM. The NIC is attached, but the guest leaves it DOWN by default.
The wizard's online Agent coder profile needs room in the live RAM overlay:
installing both agents is roughly 1 GB, so `arch/profiledef.sh` passes
`cow_spacesize=3G`. The live headless tests use 2048 MiB RAM; `./run.sh arch`
uses 4096 MiB for headroom. The basics path works fully offline.

The installer needs a spare disk if you try it interactively. Use a QEMU disk
image, never a host disk, for example:

```sh
truncate -s 20G build/rigel-target.img
qemu-system-x86_64 -m 4096M -smp 2 \
  -drive file=build/rigel-arch.iso,media=cdrom,readonly=on,format=raw \
  -drive file=build/rigel-target.img,format=raw,if=virtio \
  -netdev user,id=n0 -device e1000,netdev=n0 \
  -vga none -device bochs-display
```

To pre-stage npm packages into an ISO (optional, not used by the shipped 0.22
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

Exact version, build details, package changes and ISO details: see
[docs/ROUND24.md](docs/ROUND24.md) (0.23: [docs/ROUND23.md](docs/ROUND23.md),
0.22: [docs/ROUND22.md](docs/ROUND22.md)).
The 0.24 ISO is built to
`build/rigel-arch.iso`; ISO files are never committed (`.gitignore` excludes
`*.iso`). The local ISO size and SHA-256 are printed by the build script and
can be checked with `sha256sum build/rigel-arch.iso`; the verified values are
recorded in `docs/ROUND24.md`.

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
version from `/etc/os-release`; the setup wizard and installer are disabled
when the version is not 0.18, 0.19, 0.20, 0.21, 0.22, 0.23 or 0.24, so a rebuilt 0.16 image
still identifies as Rigel 0.16 and does not show them.

### Research prototype: own-kernel Aegis (milestones 1 to 15)

The `kernel/` crate, `src/`, `user/`, `tests/qemu_serial_test.py`, old
`./run.sh` modes (no argument, `bios`, `uefi`), `Makefile`, and
`docs/ROUND2.md` to `docs/ROUND15.md` are the earlier own-kernel project
(formerly named Aegis). It is a complete-for-scope learning kernel kept as a
**research prototype**. Rigel 0.22 does not boot it and does not build on it.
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

### Desktop, Terminal, Store and Laptop unit tests (0.24)

The VT parser and screen model in `linux/desktop/src/vt.rs` has **28** host
unit tests that run without QEMU. They cover cursor movement and addressing,
erase, insert/delete, scroll regions, SGR colours (16, 256 and truecolor),
alternate screen, wide and combining characters, resize, scrollback, bracketed
paste, mouse encoding, OSC title/hyperlinks and DSR/DA replies. The Store has
**10** host unit tests in `linux/desktop/src/store.rs` covering catalogue
parsing, validation, required apps, search and categories, honest Rust/Standard
badges, honest source labels, install/remove command construction and layout
helpers. The 0.22 laptop module (`linux/desktop/src/laptop.rs`) has **6** host
unit tests covering Wi-Fi list parsing, touchpad defaults and two-finger scroll
(including a second hotplugged touchpad), battery/mains parsing, the AC test
power-supply rule and helper key/value parsing.

```sh
cargo test --manifest-path linux/desktop/Cargo.toml
```

Result on the 0.24 tree: 44 passed, 0 failed.
Browser unit tests: 32 passed, 0 failed. See
[docs/ROUND24.md](docs/ROUND24.md).

### Live ISO test

Headless Arch ISO QEMU test (boots `build/rigel-arch.iso` under both SeaBIOS
and UEFI/OVMF, drives the first-boot wizard with real QEMU monitor key events,
installs real Claude Code and Codex from npm over QEMU user networking, checks
the saved setup file and the second-session skip, and saves screendumps). For
0.21 it also drives the real desktop Terminal with keyboard and mouse events:
vim edits, saves and `cat`s a file; htop shows live redraw; less pages a long
file; fzf runs on a list; 256-colour and truecolor blocks are checked in
screenshots; bracketed paste, mouse reporting, OSC title, copy/paste and
window resize are checked; and the Claude Code and Codex interfaces are
started up to their sign-in screens without signing in, with typed input
reaching them. Screenshots of vim and htop in the Terminal are saved to
`build/rigel-terminal-vim.png` and `build/rigel-terminal-htop.png`.

```sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh
./scripts/arch_test.sh        # builds the ISO first if missing
```

It writes wizard screenshots `build/rigel-wizard-{bios,uefi}-*.png`, fresh
desktop screenshots `build/rigel-arch-{bios,uefi}.png` and logs in `build/`
(build outputs stay in `build/` and are not committed). The committed
`docs/assets/rigel-setup.png` and `docs/assets/rigel-desktop.png` were copied
from verified QEMU screendumps (SeaBIOS run) and viewed during this milestone.
Result for 0.22: **164/164 checks passed** (82/82 BIOS in 307.5 s, 82/82 UEFI in
368.2 s) under SeaBIOS and UEFI/OVMF on the 0.22 ISO. Log: `build/arch_final.log`.
0.24 result: **164/164 checks passed** (82/82 BIOS in 324.5 s, 82/82 UEFI in 396.5 s)
on the previous 0.24 ISO (not re-run on the focus-fix ISO; see `docs/ROUND24.md`).

### Laptop hardware QEMU test (0.22)

`tests/laptop_qemu_test.py` + `scripts/laptop_test.sh` boot `build/rigel-arch.iso`
under SeaBIOS and check the laptop hardware pass through real guest interfaces:

- network OFF at boot, then a simulated WPA2 AP (`mac80211_hwsim` + `hostapd`
  on `wlan1` with a small DHCP server) and the desktop **Settings Wi-Fi
  picker** (real key events) scanning, asking for the password, saving
  `/var/lib/iwd/RigelTestAP.psk` (root, 600), connecting to the simulated AP,
  showing the connected SSID/IP and getting an IPv4 lease/default route on
  `wlan0`;
- a kernel `test_power` battery at 72% Discharging with AC offline, then 85%
  Charging with AC online, reflected in the top-bar state hook and saved
  screenshots (`battery-discharging.png`, `battery-charging.png`);
- a uinput virtual touchpad: hotplug detection, tap-to-click opening Settings,
  defaults ON, Natural scroll toggle off/on with persisted state, and
  two-finger scroll deltas with `natural=0` and `natural=1`;
- brightness-up/down and volume-up/down keys from a uinput keyboard showing
  the on-screen indicators (`OSD_VISIBLE=1`, `OSD_KIND=brightness|volume`) and
  changing levels, with screenshots;
- a uinput lid switch (`SW_LID`) suspending the guest into QEMU ACPI S3,
  QEMU `system_wakeup` (with a no-text modifier key event if QEMU 11 leaves the
  VM suspended) resuming it, the desktop locking, wrong password rejected and
  correct password unlocking, with lock-screen/after-unlock screenshots.

```sh
RIGEL_SKIP_ARCH_BUILD=1 ./scripts/laptop_test.sh
./scripts/laptop_test.sh        # builds the ISO first if missing
```

Result for 0.22: **49/49 checks passed in 152.3 s** under SeaBIOS/KVM on the
0.22 ISO (SHA-256 `9379e2ca7e9de79744ca9a85d2aa31da77fb380bffabacf7c77f7451c899141d`),
including all screenshots listed above and the check that neither test password
appears in the serial console/log. Log: `build/laptop_test_final.log`.
0.24 result: **52/52 checks passed in 156.7 s** in fallback-display mode (previous
0.24 ISO; not re-run on the focus-fix ISO; see `docs/ROUND24.md`).
The display session QEMU suite (Wayland labwc): **42/42** (35/35 BIOS in 144.5 s,
7/7 UEFI in 115.4 s) on the focus-fix ISO.

Rigel Store acceptance test (uses the same `build/rigel-arch.iso`; boot once
under SeaBIOS, network on, real `pacman` install/run/remove of ripgrep, Store
window screenshot and `Alt+5` check, offline install refusal):

```sh
./scripts/store_qemu_test.sh
```

It writes `build/rigel-store-qemu.png` and `build/store-qemu-*.log`. 0.22
result: **23/23 checks passed in 95.7 s** under SeaBIOS/KVM on the 0.22 ISO.
`cargo test` Store unit tests **10/10**;
`python3 scripts/verify_store_catalogue.py` **54/54**. See
[docs/ROUND22.md](docs/ROUND22.md) and [docs/ROUND-STORE.md](docs/ROUND-STORE.md).
0.24 result: **23/23 checks passed in 102.8 s** on the previous 0.24 ISO (not
re-run on the focus-fix ISO; see `docs/ROUND24.md`).

Rigel Browser acceptance test (uses the same `build/rigel-arch.iso`; SeaBIOS,
network off then on, real `https://example.com` under Xvfb, screenshot):

```sh
./scripts/browser_test.sh
```

It writes `build/rigel-browser.png` and `build/rigel-browser-test.log`. 0.22
result: **16/16 checks passed in 99.8 s** under SeaBIOS/KVM with Xvfb on the
0.22 ISO (`build/browser_final.log`). `cargo test --release` in `browser/` passes
**32/32** unit tests (run by `scripts/build_browser.sh`). See
[docs/ROUND22.md](docs/ROUND22.md) and [docs/ROUND-BROWSER.md](docs/ROUND-BROWSER.md).
0.24 result: **17/17 checks passed in 85.4 s** on the focus-fix ISO (see `docs/ROUND24.md`).

### Installer test (0.19 to 0.22)

The installer test creates sparse disk images under `build/` (git-ignored)
and runs QEMU only; it never touches host disks. Under **both BIOS and UEFI**
it:

1. boots the live ISO, completes the setup wizard with the real agents, and
   opens the installer from the Finish screen (and checks the guard);
2. drives the real installer UI with monitor key events: disk picker, typed
   disk confirmation, account fields, default encrypted home, boot-mode
   summary and progress to Done;
3. powers off and boots **from the installed disk only** (no ISO, no
   `-kernel`) for a first boot and a second boot after writing a file in
   `/home`;
4. checks normal login prompts (no automatic root login), home unlock with
   the login password, setup file and agents present, real
   `claude --version` / `codex --version`, pacman repos, network DOWN at
   boot, `sudo` asking for a password, the file surviving reboot, and the
   installed desktop starting on tty1 after login;
5. saves installer-step, login and installed-desktop screenshots to
   `build/rigel-installer-{bios,uefi}-*.png`.

```sh
./scripts/install_test.sh
```

Exact installer test counts on the 0.22 tree: **84/84** (42/42 BIOS in 422.4 s,
42/42 UEFI in 485.9 s; `build/install_final2.log` and
`build/install_uefi_final.log`). 0.24 result: **84/84** (42/42 BIOS in 415.2 s,
42/42 UEFI in 503.3 s) on the previous 0.24 ISO (not re-run on the focus-fix ISO;
see `docs/ROUND24.md`). Each mode
installs once and boots from the disk only twice; the test takes about 11 to 12
minutes in total. The committed `docs/assets/rigel-installer.png` is copied
from a verified QEMU installer screendump.

### Preserved tests

```sh
./scripts/linux_test.sh      # Rigel 0.16 Alpine image (preserved)
make test                    # old own-kernel prototype suite (preserved)
```

Exact results: Alpine **21/21 checks passed**, exit 0; prototype **250/250 host
unit tests passed** plus **229 QEMU check lines passed**, exit 0.

## What works (verified so far)

- Builds a real Arch Linux live ISO with an Arch kernel, systemd, pacman
  databases and the standard `core` and `extra` repositories enabled.
- Boots the live ISO in QEMU under SeaBIOS and UEFI/OVMF through the Rigel
  boot menu.
- Live session: `rigel-desktop` starts on `tty1` as user `rigel`; the Terminal
  opens a real bash pty and runs as a real VT/xterm-compatible terminal
  emulator; Files and Edit work; the top bar shows `RIGEL 0.22`, Settings and
  the battery indicator when a battery is present.
- Terminal emulator: parser unit tests pass for cursor, erase, scroll region,
  SGR (16/256/truecolor), alternate screen, wide and combining characters,
  resize, scrollback, bracketed paste, mouse and OSC; the QEMU live ISO test
  verifies real vim, htop, less, fzf, colour blocks, raw keys, mouse reporting,
  OSC title, copy/paste, resize and the Claude Code and Codex interfaces up to
  their sign-in screens without signing in. Screenshots are saved under
  `build/` and the vim and htop captures are committed as
  `docs/assets/rigel-terminal-vim.png` and `docs/assets/rigel-terminal-htop.png`.
- Live setup wizard: default offline path, `rigel-setup` reopen, network on
  with real DHCP, real Claude Code 2.1.353 and Codex CLI 0.179.0 from npm,
  Terminal version output, mode-600 `setup.toml`, and second-session skip
  (see the live test results).
- Installer: disk list and guard checks, real UI install to a clean whole disk
  under BIOS and UEFI, per-step progress, normal login and encrypted-home
  unlock, boot from the installed disk only, persistence across two disk
  boots, saved setup and agents, pacman, network off and password-required
  sudo. Exact checks: **84/84** (42/42 BIOS, 42/42 UEFI).
- `pacman -Q` / `pacman -Qi` work offline from the populated local and sync
  databases; `core` and `extra` are configured.
- Rigel Store opens from the top bar, `Alt+5` or `rigel-store`, lists the
  54-entry curated catalogue, searches with the keyboard, shows honest Rust /
  Standard badges, and installs/removes a real official package (`ripgrep`)
  through real pacman and sudo in the live ISO.
- `python3 scripts/verify_store_catalogue.py` checks all 54 catalogue entries
  against the real Arch repos, AUR and Flathub: 54/54 pass.
- `rigel-net status` reports networking off at boot; `on` gets a DHCP lease
  and `off` stops it again; `rigel-net off/status` also handle Wi-Fi.
- Laptop pass in QEMU: Wi-Fi picker with iwd against a simulated WPA2 AP
  (saved `.psk`, connected SSID/IP, DHCP lease/default route), test_power
  battery discharging/charging in the top bar, virtual touchpad tap /
  two-finger scroll / Natural toggle, brightness and volume OSD, lid-switch
  S3 suspend + `system_wakeup` resume + password lock screen. Exact checks:
  **49/49** in 152.3 s (`build/laptop_test_final.log`).
- Rigel Browser is installed as `/usr/bin/rigel-browser` with WebKitGTK 4.1
  and GTK 3, Firefox as fallback and a standard `.desktop` entry. It prints a
  plain "no display server" message on the framebuffer desktop, shows the local
  "Network is off" page with no request while `rigel-net` is off, and opens
  real `https://example.com` over TLS under Xvfb with the title "Example
  Domain", a mode-600 plain history file and a saved screenshot.
- `os-release` reports `NAME="Rigel"`, `PRETTY_NAME="Rigel 0.22"`,
  `VERSION="0.22 (Laptop Hardware Pass)"`, `ID=rigel`, `ID_LIKE=arch`; hostname
  on the live ISO is `rigel` and on the installed system is the hostname you
  chose.

Exact test counts and versions are in [docs/ROUND22.md](docs/ROUND22.md).

## What is still unverified and limited

- **QEMU only; real laptop hardware still needs a physical pass.** Installer,
  installed boot and the 0.22 laptop checks are verified in QEMU (SeaBIOS and
  UEFI/OVMF, virtio disk, e1000 user networking, mac80211_hwsim + hostapd,
  kernel `test_power`, uinput, QEMU monitor wake). Still unverified on a real
  laptop: physical Wi-Fi/Bluetooth/GPU firmware loading and radio kill
  switches, real touchpad hardware/timings and libinput-style quirks, a real
  ACPI battery/AC adapter and lid switch, a key or lid-open wake source,
  backlight and audio controls, native panel/DRM modes and scaling, USB
  install, and firmware/GRUB boot on real UEFI/BIOS. The automated test uses a
  kernel test battery (QEMU has no ACPI battery), a uinput touchpad/lid, and
  QEMU `system_wakeup` (plus a modifier key event when QEMU 11 HMP wakeup
  leaves the VM suspended) because QEMU has no ACPI wake key source.
- **Terminal is software-rendered with no GPU acceleration.** Every frame is
  drawn into an in-memory canvas with the Noto Sans Mono Bitmap pixel font and
  copied to the framebuffer once, so there is no flicker, but redraw speed
  depends on the CPU. Full-screen apps are smooth in QEMU with KVM; slow
  machines and very large windows are not benchmarked.
- **Terminal limits.** Wrapped lines do not reflow on resize (the grid keeps
  its columns and clamps content). Wide and combining characters are stored
  correctly (one base plus one combining mark per cell), but the bitmap font
  covers Latin and basic punctuation: box-drawing and block elements use a
  simple line/block fallback, and emoji/ZWJ sequences, variation selectors and
  stacked combining marks are limited. Italic is stored and drawn with a
  simple slant, not a true italic font. No blinking cursor or text blink, no
  sixel/Kitty/iTerm2 images, no OSC 52 clipboard, OSC 8 links are underlined
  but not clickable, DCS and other OSC commands are ignored. Mouse reporting
  is basic (no motion in click mode, no extra modifier encoding, no focus
  events). The clipboard is desktop-internal only. There are no tabs or
  splits, no search, and nested tmux/screen has had only basic testing.
- **Root is not encrypted.** Only the home partition is LUKS2-encrypted by
  default. The OS files, installed packages, boot files and `/etc` stay on an
  unencrypted ext4 root. Full-disk encryption is future work.
- **Encryption recovery is limited.** The home LUKS2 key is tied to the login
  password. There is no recovery key, no password reset for home, and a
  damaged LUKS header means the home data is lost. The home stays mounted
  after login until shutdown.
- **Secure Boot is not signed.** The installed GRUB setup is not signed and
  Secure Boot is not configured. The ISO itself uses systemd-boot on UEFI;
  the installed system uses GRUB on both UEFI and BIOS.
- **No dual-boot help yet.** The installer erases the entire chosen disk. It
  does not resize Windows or other partitions and does not add Windows to the
  boot menu. Manual partitioning is needed for dual boot and is not provided
  by the installer.
- **Lock screen only after resume.** Login is still the normal text prompt
  from `agetty`/`login` on tty1 and the serial console; the desktop starts
  after tty1 login. The 0.22 lock screen asks for the password after lid-close
  suspend/resume only; there is no manual lock hotkey, display manager, GUI
  login or recovery shell yet.
- **Installed system needs a clean whole disk of at least 12 GiB.** The
  installer refuses smaller disks, partitions, the live medium and mounted
  disks. There is no partition editor.
- **Network is still needed to download agents.** The shipped ISO has no
  pre-staged npm cache, so Claude Code, Codex and Web dev packages download
  from npm during live setup when you enable the network. Offline agent
  install is not verified. Agent sign-in is done by the user later.
- **Live mode is RAM-only.** The live user `rigel` still has passwordless
  sudo and a root shell on the serial console for rescue and tests. Changes in
  the live session disappear on power-off. Do not enter real secrets on the
  live image.
- **Desktop limits.** Software framebuffer rendering only; no GPU
  acceleration, DRM dumb-buffer, Unicode input method or window manager. Edit
  has a 512 KiB limit. There is a Wi-Fi picker in Settings, not yet a full
  network panel (wired interface choice, DHCP lease details, VPN/proxy).
- **Store limits.** No cancel during a running `pacman` install or remove.
  AUR and Flatpak paths are untested (the ISO ships neither a helper nor
  Flatpak). Only a small set of packages was really installed and removed in
  QEMU; the rest of the catalogue was verified by name and metadata. The
  Store catalogue still labels Rigel Browser "coming soon" because it is not
  a pacman package. See [docs/ROUND-STORE.md](docs/ROUND-STORE.md).
- **Browser limits.** The engine is **WebKitGTK 4.1, not Servo**. The
  `servo-backend` feature flag only refuses the build with the reason (Servo
  0.9.0 has no prebuilt embeddable library, Arch ships only the demo shell and
  a cold build takes hours). The Rigel desktop has no X11/Wayland display, so
  the browser window is verified in QEMU under Xvfb, not on a native Rigel
  display session. Only `https://example.com` and the local start/offline pages
  were viewed in QEMU; downloads, live-page tracker blocking, error pages and
  popups are not exercised by the automated QEMU test. Audio/video codecs and
  DRM are not added to the ISO; cookies and site data are ephemeral by design;
  there is no password manager, sync, DoH, proxy/VPN setting or extensions UI.
  See [docs/ROUND-BROWSER.md](docs/ROUND-BROWSER.md).
- **Build environment.** ISO built by real `mkarchiso` in a checksummed Arch
  bootstrap user-namespace chroot with mount shims. A direct `sudo mkarchiso`
  build on a normal Arch host and reproducible builds were not tested here.
- **No external security review.** The installer, PAM helper, boot setup and
  desktop are hobby code. The PAM home unlock is a small custom script, not an
  audited login stack.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1 to 15 (research prototype);
  milestone 16 **Linux Light** (Alpine, preserved); milestone 17 **Arch
  Base**; milestone 18 **Ready to Code** (setup wizard, real agents, Terminal
  verification); milestone 19 **Your Own Machine** (disk installer,
  persistence, encrypted home, normal login and sudo); milestone 20 **Real
  Terminal** (VT/xterm-compatible Terminal emulator, full-screen programs,
  copy/paste, mouse, scrollback and resize); milestone 21 **Store and
  Browser** (Rigel Store merged with real `pacman` install/remove, and Rigel
  Browser merged on WebKitGTK 4.1 with the Servo backend still blocked);
  milestone 22 **Laptop Hardware Pass** (firmware packages, Wi-Fi picker on
  iwd, touchpad gestures/toggles, brightness/volume OSD, lid suspend + lock
  screen, battery indicator - QEMU-verified, physical laptop pass still open).
- **Next:** physical-laptop verification of milestone 22; then **milestone 23
  agent hub and signed packs**; then **1.0**. After that: clearer network
  panel, richer desktop, broader hardware testing and an external security
  review.

The full list and working rules are in [docs/ROADMAP.md](docs/ROADMAP.md). See
[docs/ROUND22.md](docs/ROUND22.md) for the current milestone notes, exact
versions, tests and limits. Earlier notes: [docs/ROUND21.md](docs/ROUND21.md),
[docs/ROUND20.md](docs/ROUND20.md), [docs/ROUND-STORE.md](docs/ROUND-STORE.md)
and [docs/ROUND-BROWSER.md](docs/ROUND-BROWSER.md).

## Repository layout

```text
arch/                         Arch archiso profile (airootfs overlay, packages, pacman.conf, boot menus, installer helper)
scripts/build_arch_iso.sh     Build build/rigel-arch.iso from a verified Arch bootstrap rootfs
scripts/arch_test.sh          Headless live Arch ISO QEMU test (SeaBIOS + UEFI/OVMF, wizard, real agents, Terminal checks)
scripts/install_test.sh       Headless install + two disk boots QEMU test (BIOS + UEFI, encrypted home)
tests/arch_qemu_test.py       Python test driver for the live Arch ISO (including the real Terminal programs)
tests/arch_install_test.py    Python test driver for the installer and installed-disk boots
linux/desktop/                Rigel desktop app (Rust, static musl): fbdev, evdev, pty, VT emulator, Files, Edit, Store, setup wizard, installer
linux/desktop/src/vt.rs       Dependency-free VT/xterm parser, screen model, scrollback, mouse/paste encoding and unit tests
linux/desktop/data/store.tsv  Curated Rigel Store catalogue (plain TSV, verified online)
scripts/verify_store_catalogue.py  Verify catalogue entries against Arch, AUR and Flathub
scripts/store_qemu_test.sh    Headless Store QEMU test on the Arch live ISO
tests/store_qemu_test.py      Python driver for the Store QEMU test
browser/                      Rigel Browser (Rust, WebKitGTK 4.1): tabs, address bar, bookmarks, history, find, downloads
scripts/build_desktop.sh      Build build/rigel-desktop
scripts/build_browser.sh      Build build/rigel-browser in the Arch bootstrap chroot + unit tests
scripts/browser_test.sh       Headless QEMU test for Rigel Browser on the Arch ISO
tests/browser_qemu_test.py    Browser test driver (offline message, real example.com, screenshot)
scripts/laptop_test.sh        Headless laptop hardware QEMU test (battery, Wi-Fi picker, touchpad, OSD, suspend/lock)
tests/laptop_qemu_test.py     Python driver for the 0.22 laptop hardware QEMU test
linux/desktop/src/laptop.rs   Wi-Fi picker, touchpad gestures/toggles, OSD, battery, suspend and lock screen
linux/desktop/src/input.rs    Evdev capability classification and hotplug rescan (keyboard/mouse/touchpad/switch)
linux/rootfs/                 Overlay for the 0.16 Alpine rootfs (preserved)
scripts/build_linux.sh        Build the 0.16 Alpine Linux image (preserved)
scripts/linux_test.sh         Headless 0.16 Alpine QEMU test (preserved)
tests/linux_qemu_test.py      Python test driver for the 0.16 image
docs/                         Roadmap, round notes (ROUND22.md current; ROUND21.md, ROUND-STORE.md and ROUND-BROWSER.md earlier), assets
kernel/, src/, user/, tests/, run.sh   Own-kernel research prototype (milestones 1-15) plus run modes
build/                        Local build outputs, ISO, disk images and caches (git ignored)
```

## Licence

MIT License. See [LICENSE](LICENSE).

Copyright (c) 2026 Mark Sikorski (Ventqe)
