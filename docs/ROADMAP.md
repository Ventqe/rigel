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
setup wizard and real agent installs on top of that base. Milestone 19 adds a
guided disk installer with persistence, an encrypted home, a normal user login
and normal password-required `sudo`. Milestone 20 replaces the simple pty text
view with a real VT/xterm-compatible terminal emulator so full-screen coding
tools and agent interfaces work in the Rigel desktop. Milestone 21 merges the
parallel Store and Browser work into main on top of that base: a private app
store window with real `pacman` install/remove and a separate Rust browser on
WebKitGTK 4.1. Milestone 22 adds the laptop hardware pass: firmware packages,
a Wi-Fi picker on iwd, touchpad gestures and Settings toggles, brightness and
volume OSD, lid-close suspend with a post-resume lock screen, and a top-bar
battery/power indicator.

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

## M19: Disk installer, persistence and encrypted home (complete in milestone 19)

**Size:** Large

**Status: complete for the scope below; see `docs/ROUND19.md` for exact
versions, install layout, safety guard details, checks, screenshots and
unverified items.**

**Goal:** Turn the live ISO into a real installed Rigel system whose files,
packages, wizard choices and home directory survive reboot.

- Done: graphite/teal guided installer in the Rust desktop, opened from the
  setup Finish screen or with `rigel-install`. Screens: Disk (model, size,
  whole-disk warning, typed confirmation, refuses the live medium), Account
  (full name, username, hostname, password + confirmation), Encryption,
  Bootloader summary, Progress and Done. Per-step plain errors and rollback
  that wipes the chosen disk on failure.
- Done: disk guard restricts every destructive operation (`sgdisk`, `mkfs`,
  `dd`, `wipefs`, `cryptsetup`) to the installer-chosen whole disk inside the
  guest. It refuses partitions, the live USB/CD parent, mounted disks and
  disks smaller than 12 GiB. Tests use sparse QEMU disk images only.
- Done: GPT layout with an 8 GiB unencrypted ext4 root and a separate home
  partition. Encrypted home is ON by default with LUKS2 using the login
  password. Root stays unencrypted so GRUB boots reliably without an early
  unlock prompt. UEFI uses GRUB + EFI system partition; BIOS uses GRUB + BIOS
  boot partition, detected automatically.
- Done: installed system is normal Arch. New user in `wheel` with normal
  password-required `sudo`; root locked; no passwordless sudo; no automatic
  login. Normal login prompt on tty1 and the serial console; desktop starts on
  tty1 after login. A PAM helper unlocks the LUKS2 home with the login
  password and mounts `/home` until shutdown.
- Done: live setup choices (`setup.toml`) and installed agents in `~/.local`
  are copied into the new encrypted home. The setup wizard runs once only
  when there is no saved setup file; after a completed setup it does not run
  again. `rigel-net` stays off at boot; pacman has `core` and `extra`.
- Done: `scripts/install_test.sh` + `tests/arch_install_test.py` install to a
  fresh disk image and boot from the disk only for two boots under BIOS and
  UEFI. They check login, home unlock, persistence of a file in `/home`,
  agents, setup file, pacman, network off, sudo asking for a password and the
  installed desktop. Live ISO, Alpine 0.16 and own-kernel prototype suites
  stay passing.
- Limits: QEMU only; root not encrypted; no recovery key; Secure Boot not
  signed; no Windows dual-boot shrinking/help; no GUI login or lock screen;
  custom PAM unlock script; home stays mounted after login until shutdown;
  network is needed for agents in the shipped ISO. See `docs/ROUND19.md`.

---

## M20: Real Terminal (complete in milestone 20)

**Size:** Medium-Large

**Status: complete for the scope below; see `docs/ROUND20.md` for exact
counts, commands, screenshots, decisions and unverified items.**

**Goal:** Make the Rigel desktop Terminal a real terminal emulator so
full-screen programs (vim, htop, less, fzf, tmux, and the Claude Code and
Codex terminal interfaces) run correctly on the live and installed system.

- Done: dependency-free VT/xterm parser and screen model in
  `linux/desktop/src/vt.rs`, rendered by the existing Rust software pixel-font
  renderer with no web views, no GPU and no new crates.
- Done: cursor addressing and movement (CUP, CUU, CUD, CUF, CUB, CHA, VPA,
  CNL, CPL), erase (ED, EL, ECH), insert/delete characters and lines (ICH,
  DCH, IL, DL), scroll regions (DECSTBM) and SU/SD, save/restore cursor,
  CR/LF/BS/TAB, alternate screen 47/1047/1048/1049, autowrap with
  pending-wrap, wide CJK/emoji cells and one combining mark per cell.
- Done: SGR colours with the graphite/teal ANSI 16 palette, xterm 256-colour
  palette and 24-bit truecolor, plus bold, dim, italic (stored and drawn with
  a simple slant), underline and reverse; OSC 0/2 window title; OSC 8
  hyperlinks (stored and underlined, not clickable); cursor show/hide and
  DECSCUSR block/underline/bar shapes; DSR/DA replies.
- Done: 2000-line scrollback with PgUp/PgDn and Shift+PgUp/PgDn; bracketed
  paste (`?2004`); basic mouse reporting (`?1000`/`?1002`/`?1003`, X10 and
  SGR `?1006`); raw input for Ctrl+C/D/Z/L/R, arrows (application cursor
  mode), Home/End/PgUp/PgDn/Tab/Shift+Tab/Escape; internal desktop clipboard
  with Ctrl+Shift+C/V, Shift+Insert and title-bar Copy/Paste buttons; mouse
  drag selection; wheel scrolling; a window resize grip that keeps the grid
  and pty window size (`TIOCSWINSZ`) in sync.
- Done: the live ISO adds `vim`, `htop`, `fzf` and `tmux` (`nano` and `less`
  were already present). Unit tests cover the parser (cursor, erase, scroll
  region, SGR, alternate screen, wide/combining characters, resize,
  scrollback, paste, mouse and OSC). QEMU live ISO tests run the real
  programs, colour patterns, copy/paste, mouse, resize and the Claude Code
  and Codex interfaces up to their sign-in screens without signing in.
  Screenshots `docs/assets/rigel-terminal-vim.png` and
  `docs/assets/rigel-terminal-htop.png` are committed. Live ISO, installer,
  Alpine 0.16 and own-kernel prototype suites stay passing.
- Limits: QEMU/OVMF only, no physical laptop pass yet; software rendering
  with no GPU acceleration; no line reflow on resize; one combining mark per
  cell with limited emoji/ZWJ and variation-selector support; bitmap font plus
  simple box-drawing/block fallback; italic is a simple slant; no blinking
  cursor or text; no sixel/Kitty/iTerm2 images; no OSC 52; OSC 8 links not
  clickable; DCS and other OSC ignored; basic mouse reporting without extra
  modifier/focus events; desktop-internal clipboard only; no tabs, splits or
  search; nested tmux/screen only basically tested. See `docs/ROUND20.md`.

---

## M21: Rigel Store and Rigel Browser merged into main (complete in milestone 21)

**Size:** Medium

**Status: complete for the scope below; see `docs/ROUND21.md` for exact
counts, commands, screenshots and unverified items.** The two parallel branches
`rigel-store` and `rigel-browser` were merged into `main` in that order, on top
of the 0.20 Terminal; all 0.20 features remain.

- Done: **Rigel Store** window in the Rust desktop (`Alt+5` or the Store
  button) and `rigel-store` CLI. The plain-TSX catalogue
  (`linux/desktop/data/store.tsv`) has 54 curated apps across Coding, Browsers,
  Privacy, Media, Office and Utilities with honest "Written in Rust" /
  "Standard app" labels, keyboard search, category and list panes, detail pane
  and real `pacman` install/remove through the live passwordless sudo. No
  accounts, telemetry or Store network code. Offline installs are refused with
  plain text. `scripts/verify_store_catalogue.py` checks all entries against
  the Arch repos, AUR RPC and Flathub.
- Done: **Rigel Browser** separate Rust crate and binary (`browser/` ->
  `/usr/bin/rigel-browser`), built on WebKitGTK 4.1 (`webkit2gtk-4.1` + `gtk3`)
  with a `servo-backend` Cargo feature flag that is blocked for now with the
  reason written down. Graphite/teal window with tabs, address/search bar,
  Back/Forward/Reload/Home, plain-file bookmarks and history, Clear History,
  Find in page and downloads. Privacy by default: no request until a page is
  opened, no telemetry, ephemeral session, honest user agent, small
  third-party tracker blocklist, and a local "Network is off" page while
  `rigel-net` is off. Firefox stays installed as the fallback. Standard
  `.desktop` entry installed.
- Done: both branches resolved into the 0.20 tree: the desktop keeps the
  0.20 VT/xterm Terminal, copy/paste, mouse reporting and resize grip and adds
  the Store window; the Arch package list and ISO script keep 0.20 Terminal
  packages plus WebKitGTK/GTK/Xvfb test tools; the ISO ships
  `/usr/bin/rigel-store` and `/usr/bin/rigel-browser` plus the browser desktop
  entry.
- Limits: QEMU/OVMF only, no physical laptop pass yet. Store has no cancel
  during a running `pacman` action and its AUR/Flatpak install paths are
  untested (the ISO ships neither an AUR helper nor Flatpak); only a small set
  of packages was really installed/removed in QEMU. Browser uses WebKitGTK, not
  Servo (blocked), and was tested under Xvfb in QEMU because the Rigel desktop
  draws directly to the framebuffer with no X11/Wayland display; audio/video
  codecs and DRM are not included. See `docs/ROUND21.md`,
  `docs/ROUND-STORE.md` and `docs/ROUND-BROWSER.md`.

---

## M22: Real laptop hardware pass (Wi-Fi, touchpad and suspend)

**Size:** Large

**Status: software pass complete in 0.22 and verified in QEMU; physical laptop
verification is still needed. See `docs/ROUND22.md` for the exact test counts,
ISO values, decisions and real-hardware gaps.**

**Goal:** Make Rigel usable on common x86_64 laptops, not only QEMU, and tune
the installed system for real portable machines.

- Done in 0.22: `linux-firmware` plus Intel, AMD, NVIDIA, Atheros, Broadcom,
  Realtek and MediaTek firmware packages in `arch/packages.x86_64`; `iwd`,
  `iw`, `hostapd` (test AP), `brightnessctl` and `alsa-utils`.
- Done in 0.22: desktop **Wi-Fi picker** in the new Settings window (`Alt+6`).
  It lists networks, asks for the password, saves it through iwd at
  `/var/lib/iwd/<ssid>.psk` (mode 600, root), connects and shows the connected
  SSID and IPv4 address. **iwd** was chosen for WPA/L2 only; `dhcpcd` keeps
  IPv4/DNS. Networking stays OFF at boot and iwd is not enabled at boot; the
  picker (or `rigel-net`) is how it turns on. `rigel-net status/off` also
  understands Wi-Fi.
- Done in 0.22: touchpad detection through evdev capabilities and hotplug
  rescan; tap-to-click, two-finger scroll and Natural scroll ON by default when
  a touchpad is found, with toggles in Settings persisted to
  `~/.config/rigel/input.conf`. Touchpad/trackpad device names are classified
  separately from mice and keyboards.
- Done in 0.22: brightness Up/Down and volume Up/Down/Mute keys show a small
  on-screen indicator. `rigel-hw` uses `brightnessctl`, sysfs backlight and
  `amixer` on real hardware, with a state-file fallback when QEMU has no
  backlight or sound card.
- Done in 0.22: lid-close switch suspends through `/sys/power/state` (`mem`);
  wake enables input/lid wakeup via a udev rule; the desktop locks on resume
  and verifies the password against `/etc/shadow` through the targeted
  `rigel-hw auth` sudo helper (not `sudo -v`, which would be bypassed by the
  live image's passwordless sudo).
- Done in 0.22: top-bar battery indicator with percent and charging state;
  reads `/sys/class/power_supply` batteries and mains adapters (USB test power
  supplies do not count as AC).
- Done in 0.22: `tests/laptop_qemu_test.py` + `scripts/laptop_test.sh` cover
  a kernel `test_power` battery, a simulated WPA2 AP (mac80211_hwsim + hostapd
  + DHCP), a uinput touchpad, key events for OSD, lid switch, QEMU
  `system_wakeup` (plus a modifier key event when QEMU 11 leaves the VM
  suspended), and the password lock screen. Real ACPI battery, lid/key wake,
  backlight, audio and physical Wi-Fi/BT/GPU firmware still need a real
  laptop.
- Still open for a physical pass: hardware compatibility list, tester guide,
  real firmware/GRUB boot checks and native panel/scaling checks.

- Include and document firmware (`linux-firmware`) for Wi-Fi and graphics,
  with a clear statement that firmware is loaded locally.
- Wi-Fi setup and `rigel-net` integration. Wi-Fi stays off by default just
  like wired networking; the person turns it on explicitly and uses local
  credentials.
- Touchpad support (tap-to-click, two-finger scroll, basic gestures where
  practical), USB keyboard/mouse and function keys.
- Power and display: battery status in the desktop, suspend and resume
  basics, brightness keys, KMS/DRM fallback and scaling for common laptop
  panels.
- Hardware compatibility list and a clear tester guide for physical
  machines; QEMU remains the automated baseline. The installer test should
  gain a physical-hardware checklist.
- Check that the installer's GRUB UEFI/BIOS setup boots on real firmware and
  document firmware settings (Secure Boot off for now, fast boot, etc.).

**Done when:** at least one real x86_64 laptop boots the installed Rigel
system from disk (UEFI and BIOS where available), the desktop shows at its
native panel resolution, keyboard and touchpad work, Wi-Fi can be enabled on
demand while networking stays OFF at boot, and suspend/resume works at a basic
level with battery status shown.

---

## M23: Real display session (Wayland + labwc) (complete in 0.23)

**Size:** Medium

**Status:** complete in 0.23 and verified in QEMU under SeaBIOS and UEFI;
physical GPU/input/multi-monitor/suspend/audio checks are still needed. See
`docs/ROUND23.md` and `docs/ROUND-DISPLAY.md` for the stack, test counts, ISO
values and real-hardware gaps.

**Goal:** Replace the single framebuffer `rigel-desktop` program as the normal
boot target with a real Wayland graphics session while keeping the 0.22 laptop
features inside it.

- Done in 0.23: **labwc 0.20** (wlroots) compositor on DRM/KMS with GPU GLES2
  or Mesa software rendering (`kms_swrast`/pixman fallback), and safe fallback
  to the framebuffer desktop when no usable `/dev/dri` node exists.
- Done in 0.23: the Rigel apps (Terminal, Files, Edit, Store, Setup, Installer,
  Settings) and Rigel Browser run as real Wayland toplevel windows; move,
  resize, minimise, close, focus, Alt+Tab, Alt+1..6, Win+D, Win+L and
  Ctrl+Alt+L work.
- Done in 0.23: persistent top bar with Rigel wordmark/version, Menu, Terminal,
  Files, Edit, Store, Settings and Browser buttons, clock, NET OFF/ON badge,
  battery badge, launcher and toasts. Square corners, graphite/teal palette.
- Done in 0.23: ext-session-lock screen lock (`rigel-lock` → `rigel-shell
  lock`) with PAM password check; system-sleep hook locks before and after
  suspend; lid close suspends through logind (`rigel-lid.conf`).
- Done in 0.23: 0.22 features kept in the real session: Settings window
  (Wi-Fi picker + Touchpad toggles via `Alt+6` / top bar), touchpad settings
  applied to the labwc/libinput config and reloaded with SIGHUP, battery badge
  from `/sys/class/power_supply`, brightness/volume OSD from the real keys,
  laptop state hook, and lock state.
- Limits: QEMU virtio-gpu uses software rendering; real GPU GLES2/DMA-BUF,
  physical keyboards/touchpads, multiple monitors, real suspend/resume,
  battery hardware and audio output are untested; no XWayland is installed.

---

## M24: Monochrome restyle across the display session (complete in 0.24)

**Size:** Medium

**Status:** complete in 0.24 and verified in QEMU under SeaBIOS and UEFI;
physical hardware verification is still needed. See `docs/ROUND24.md` for the
palette, type scale, rules, test counts, ISO values and real-hardware gaps.

**Goal:** Carry the strict monochrome black-and-white look from the `mono`
branch over the whole 0.23 Real Display Session tree without losing any 0.23
behaviour.

- Done in 0.24: one shared theme file (`linux/desktop/src/theme.rs`) with a
  strictly neutral palette (page `#050505`, panels `#0a0a0a`, surface
  `#0f0f0f`, title bar `#131313`, hairline `#2b2b2b`, text `#f2f2f2`, muted
  `#a3a3a3`, highlights `#ffffff`) and one monospace type scale.
- Done in 0.24: the framebuffer fallback desktop and all windows restyled:
  top bar, launcher, Terminal, Files, Edit, Store, Settings window (Wi-Fi
  picker, touchpad toggles), Setup wizard, Installer, dialogs, OSD and lock
  screen. Square corners, 1 px hairlines, no shadows, gradients or accent
  colour; active/selected/hover use white fill with black text or white
  outlines; battery states use words (CHG/DISCHG/FULL/AC), not colour.
- Done in 0.24: the real Wayland session restyled: panel, launcher, toasts,
  OSD, ext-session-lock lock screen, swaylock fallback, labwc theme/decorations
  and menus/window switcher, and a flat monochrome wallpaper.
- Done in 0.24: Rigel Browser chrome and local start, offline and error pages
  built from the shared theme, with monospace type and no colour.
- Done in 0.24: 0.23 behaviour kept (Wayland labwc session, lock/unlock,
  Wi-Fi picker, battery, brightness/volume OSD, touchpad settings, suspend
  and resume) and the full QEMU/unit suite rerun on the rebuilt 0.24 ISO.
- Still open for real hardware: GPU, input, multi-monitor, suspend/resume,
  backlight, audio and Wi-Fi verification on physical machines.

---

## M25: Agent hub and signed packs

**Size:** Large

**Status: planned after the 0.24 monochrome release and physical-laptop
verification, before 1.0.**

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
- Terminal polish: tabs and splits, clickable OSC 8 links, external system
  clipboard integration, larger scrollback, reflow on resize and fuller
  Unicode/emoji grapheme coverage; richer editor and file manager features.
- Native agent client and LAN agent bridge, off by default.
- Login and lock screen polish, package management UI, broader hardware tests
  and an external security review.

---

## 1.0: Stable release

**Size:** Large

**Status: planned after the agent hub and signed packs.**

**Goal:** Turn the hobby milestones into a documented, signed 1.0 release
that a careful person can install and use on real hardware.

- Signed release ISO and installed boot chain, with documented Secure Boot
  support or a clear supported configuration.
- Recovery and encryption hardening: recovery key for the encrypted home,
  optional encrypted root, password reset path that does not silently destroy
  home data, backup guidance, and a documented repair path.
- Installer polish: optional manual partitioning and documented Windows dual
  boot, clear upgrade path and release channels, offline/staged agent packs
  where size allows.
- Complete hardware compatibility list from the laptop pass, tester guide and
  known-issues page.
- External security review of installer, PAM home unlock, boot setup, network
  tools and desktop; publish findings and fixes.
- Stable documentation, versioned release notes, issue tracker workflow and a
  reproducible release build.

**Done when:** a signed 1.0 image installs on documented real hardware,
updates and recovers safely, passes the full automated suite (live, installer,
hardware smoke tests), and has an external review summary with no unresolved
critical findings.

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
