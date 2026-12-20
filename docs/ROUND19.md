# Milestone 19 - Your Own Machine: disk installer, encrypted home and login

Rigel 0.19 turns the live ISO into an installed system. The live desktop now
has a guided **Install Rigel** path that writes a normal Arch Linux system to a
whole disk with a real user account, normal password-required `sudo`, an
encrypted home unlocked by the login password, and a boot chain that works
under UEFI and BIOS. The setup choices and coding agents from the live session
are carried into the new encrypted home and survive reboots.

Tagline: **a private OS for people who code.**

## What changed

### Desktop installer (`linux/desktop/src/install.rs`)

- New graphite/teal installer window rendered by the same software renderer
  as the setup wizard and desktop. It is keyboard and mouse friendly.
- Opened from the **Install Rigel** button on the setup Finish screen, or by
  running `rigel-install` in the Terminal (in a running desktop) or
  `rigel-desktop --install` when the desktop is not running.
- **Screens:**
  1. **Disk** - candidate whole disks with model and size, loaded from the
     installer helper. Clear warning that the whole disk will be erased.
     Choosing a disk leads to a typed-confirmation screen: type the disk name
     shown (for example `vda`) before continuing. Wrong text is refused with a
     plain message. The live CD/USB is never listed.
  2. **Account** - full name, username, hostname, password and password
     confirmation. The screen notes that Claude Code and Codex sign-in happens
     later in the Terminal and that Rigel never asks for or stores API keys or
     tokens.
  3. **Encryption** - **Encrypted home is ON by default** with a plain
     explanation: home is LUKS2 encrypted with the login password, root stays
     unencrypted so boot stays reliable, and there is no recovery key. The
     option can be turned off explicitly.
  4. **Summary / bootloader** - shows the chosen disk, account details, hostname,
     encryption choice and the auto-detected boot mode: **UEFI: GRUB with an
     EFI system partition** or **BIOS: GRUB with a BIOS boot partition**.
     Starts the real install helper.
  5. **Progress** - real per-step rows from the helper log:
     check, partition, format, copy root, account/login setup, bootloader and
     final sync/finish. Errors appear in plain English. On failure the helper
     rolls back and wipes the chosen disk; the screen offers Close.
  6. **Done** - says the install finished and asks you to remove the live
     medium and reboot.
- `rigel-install` (in `/usr/bin/rigel-install`) asks the running desktop to
  open the installer via a small request file, or starts
  `rigel-desktop --install` if no desktop is running.
- `rigel-setup` and the setup wizard now support Rigel **0.18 and 0.19**. The
  installer UI itself is only enabled on Rigel **0.19**. Alpine 0.16 and other
  versions do not show either window.
- The setup Finish screen now has **Close** and **Install Rigel**. Close stays
  the default focus, so existing 0.18-style flows still close the wizard with
  Enter; moving right/left reaches **Install Rigel**.

### Installer helper (`arch/airootfs/usr/bin/rigel-install-apply`)

The helper runs as root inside the live guest, invoked with `sudo -n` by the
desktop. The account password is passed over standard input, never as a
command-line argument and never written to the install log.

- **Disk list:** `rigel-install-apply --list-disks` prints whole candidate
  disks with model, size in bytes and human size. It excludes the live boot
  medium and its parent disk and reports why a disk is not a candidate.
- **Guard check:** `rigel-install-apply --check-disk DEVICE` is a
  non-destructive validation used by the tests and scripts; it prints `OK|...`
  or a plain `ERROR|...` reason. The desktop lists disks with `--list-disks`.
- **Install:** `rigel-install-apply --start --disk DEVICE --full-name NAME
  --username USER --hostname HOST --encrypt-home on|off --password-stdin
  --log PATH`. It writes pipe-safe event lines:
  `STEP|<key>|running|<text>`, `STEP|<key>|ok|<text>`,
  `STEP|<key>|failed|<plain error>`, `ROLLBACK|<text>`, and `DONE|0` on success
  or `DONE|1` on failure. The log is root-owned mode 644 so the desktop can
  read it even with `/tmp` sticky and `fs.protected_regular=2`.
- **Real work:** partitions and formats the chosen disk, copies the Arch live
  root filesystem to the new root, creates the user and login configuration,
  generates the installed initramfs, installs GRUB for the detected boot mode,
  unlocks and formats the encrypted home during install, copies the live
  setup choices and agents into the new home, and syncs before reporting
  `DONE|0`. At finish or rollback it unmounts the target tree, removes the
  `crypt-home` device-mapper node with `dmsetup remove --noudevsync` (which
  avoids a libdevmapper udev-cookie stall seen under UEFI), and flushes data.

### Installed system

- **Normal Arch base:** the installed root is the same Arch user space with
  `systemd`, `pacman` and the standard `core` and `extra` repositories.
  `/etc/fstab` uses filesystem UUIDs. The live archiso initramfs hook is
  removed from the installed system and a normal initramfs is generated with
  `mkinitcpio`, so the disk boots without the live ISO or `-kernel`.
- **Disk layout (GPT):**
  - UEFI: 512 MiB FAT32 EFI system partition (mounted at `/boot/efi`),
    8 GiB ext4 root, remainder as the home partition.
  - BIOS: 1 MiB BIOS boot partition, 8 GiB ext4 root, remainder as the home
    partition.
  - Encrypted home on: home partition is LUKS2 (unlocked at install time as
    `/dev/mapper/crypt-home`, formatted ext4). Encrypted home off: plain ext4
    home partition.
- **Boot chain:** GRUB for both modes. UEFI installs `x86_64-efi` GRUB on the
  EFI system partition (with the removable `EFI/BOOT/BOOTX64.EFI` fallback as
  well as the normal Rigel entry) and a GRUB menu that boots the root UUID.
  BIOS installs `i386-pc` GRUB with core.img in the BIOS boot partition.
  systemd-boot is not used by the installed system.
- **Boot mode detection:** the helper checks `/sys/firmware/efi`; UEFI and
  BIOS take different partitioning and GRUB install paths.
- **User and login:** a new user is created with the chosen full name,
  username, hostname and password, in `wheel`, `input`, `video`, `audio`,
  `render` and `tty`. The live `rigel` account and its live autologin/sudo
  files are not part of the installed login setup. Root is locked. There is
  no passwordless sudo; `/etc/sudoers.d/10-wheel` gives normal
  password-required sudo to `wheel`. There is no automatic login on tty1 or
  on the serial console; both show a normal login prompt.
- **Desktop start:** the new user's `.bash_profile` starts `rigel-desktop` on
  `tty1` after a successful login. The desktop uses the logged-in user's `HOME`
  for the wizard skip check, Files, Edit and the Terminal, so it works for the
  chosen username and not only for the live `rigel` user. Other ttys and ptys get a normal bash shell.
- **Encrypted home unlock:** a small root PAM helper
  (`/usr/local/sbin/rigel-home-unlock`), called from `pam_exec` in the login
  PAM stack with the typed password on stdin, runs
  `cryptsetup open --key-file -` on the home partition and mounts the mapper
  on `/home`. If the password cannot unlock home, login fails. After login,
  home stays mounted until shutdown. The PAM helper never logs the password.
- **Saved setup and agents:** the live user's
  `~/.config/rigel/setup.toml` and installed agents/tools in `~/.local` are
  copied into the new encrypted home and owned by the new user. If the live
  session has no setup file, the installed system starts the setup wizard
  once on the first desktop login (Rigel 0.19 desktop supports it); after a
  completed `setup.toml` it is skipped on later boots.
- **Privacy:** `rigel-net` still leaves networking OFF at boot on the installed
  system. DHCP/networkd stay masked, no telemetry is added, and no secret
  logging is added.

### Safety guard

Every destructive command (`sgdisk`, `mkfs.*`, `dd`, `wipefs`, `cryptsetup`)
is wrapped so it can only act on the installer's chosen whole disk **inside
the guest**. The guard:

- accepts only whole block devices (`/dev/vda`, `/dev/sda`, etc.), never a
  partition;
- refuses the live boot medium, its parent disk, and the live medium's
  partitions (so the live CD/USB cannot be erased);
- refuses mounted disks or disks with mounted partitions, and requires at
  least 12 GiB;
- uses only the validated chosen target and its numbered partitions in
  destructive wrappers;
- on any failure after destructive work starts, unmounts everything, closes
  the LUKS mapper and wipes the chosen target so it does not leave a
  half-broken boot.

The helper never runs on host disks: it runs inside the QEMU guest. Automated
tests create sparse disk image files under the git-ignored `build/` directory
and attach them to QEMU. Tests also call the non-destructive list/check paths
to prove that the live CD and partitions are refused.

### Version and build changes

- Version **0.19 "Your Own Machine"** in `/etc/os-release`, top bar, boot
  menus, issue/motd, home files, package comments and ISO names
  (`rigel-arch-0.19-x86_64.iso` copied to `build/rigel-arch.iso`).
- `arch/packages.x86_64` adds the installer tools needed in the live image:
  `e2fsprogs`, `dosfstools`, `gptfdisk`, `grub`, `efibootmgr`, `cryptsetup`,
  `rsync` and `arch-install-scripts` (where used). The profile remains an
  archiso profile for BIOS SYSLINUX + UEFI systemd-boot.
- The build script still runs the real `mkarchiso` inside the verified Arch
  bootstrap user-namespace chroot; the 0.19 ISO is not committed.

## Tests and verification

### Installer and installed-boot test (`scripts/install_test.sh`, `tests/arch_install_test.py`)

The installer test uses only sparse QEMU disk images in `build/` and QEMU
(no host disk changes). Under **BIOS** and **UEFI/OVMF** it runs a full
install, then boots the installed disk only (no ISO, no `-kernel`) for a
first boot and a second boot.

Covered checks:

- live boot, setup wizard Agent coder install of real Claude Code and Codex,
  Finish **Install Rigel** path opens the installer;
- guard checks: live medium and partitions refused; target disk listed;
- real installer UI input: disk selection, typed disk confirmation, account
  fields, default encrypted home, boot-mode summary, Install, progress to
  Done; screenshots of installer steps saved under `build/`;
- power off, boot from the installed disk only under the same firmware mode;
- normal login prompt on tty1 and serial console; no automatic root login; no
  automatic user login; root locked;
- login with the chosen user and password unlocks the LUKS2 home; a file
  written under `/home` survives shutdown and the second disk boot;
- saved `setup.toml` and agents in the new home; real
  `claude --version` (`2.1.353 (Claude Code)`) and `codex --version`
  (`codex-cli 0.179.0`);
- pacman database and `core`/`extra` repos work offline;
- networking is DOWN at boot (no IPv4, no DHCP/network daemon) and
  `rigel-net status` reports off;
- `sudo` asks for a password (no passwordless sudo); normal password sudo
  works for the new user;
- logging in on tty1 starts the Rigel desktop and the installed desktop
  screenshot is taken; screenshots of installer steps, login and installed
  desktop are saved to `build/`.

**Exact installer test counts:** **84/84 checks passed** (42/42 on BIOS and
42/42 on UEFI), exit 0. Each mode runs one live install and two disk-only boots
and takes about 5.5 to 6 minutes; the full test takes about 11 to 12 minutes.

### Live ISO, Alpine and prototype regression tests

- `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh` covers the 0.19 live ISO
  and the setup wizard (extended for 0.19 identity and the installer path).
  **Exact live counts:** **88/88 checks passed** (44/44 on BIOS and 44/44 on
  UEFI), exit 0, with the final ISO.
- `./scripts/linux_test.sh` (Alpine 0.16, untouched): **21/21 checks passed**,
  exit 0, with the shared desktop binary.
- `make test` (own-kernel prototype, untouched): **250/250 host unit tests
  passed** and **229 QEMU check lines passed**, exit 0.

### Screenshots and assets

- `build/rigel-installer-{bios,uefi}-*.png`: installer Disk, Account,
  Encryption, Summary, Progress, Done, login and installed desktop (from the
  test runs; `build/` is git-ignored).
- Committed asset `docs/assets/rigel-installer.png` is copied from the verified
  UEFI Progress screendump of the QEMU install test; it shows the real per-step
  progress screen. `docs/assets/rigel-setup.png` and
  `docs/assets/rigel-desktop.png` remain in place. Verified installer-step,
  login, installed-desktop and BIOS/UEFI screenshots stay under `build/`.

### Build output

- ISO: `build/rigel-arch.iso` (0.19), 616,902,656 bytes (about 588 MiB),
  SHA-256 `b1914209516646f6733e2bd9530c0bff3a6735d0b9cfeca271875c03eb1cf5a4`.
  It is built by `scripts/build_arch_iso.sh` and is not tracked in git.
- `rigel-desktop`: static-pie musl binary built by `scripts/build_desktop.sh`,
  1,164,176 bytes; `--selftest` reports `RIGEL_LINUX_SELFTEST_PASS`.

## Decisions made without asking

- **Root unencrypted, home LUKS2 by default.** Only home is encrypted. This
  avoids an early-boot LUKS unlock prompt in GRUB/initramfs and keeps boot
  reliable across BIOS and UEFI. The trade-off is stated clearly in the
  installer and docs: OS files and `/etc` are not encrypted.
- **GRUB for both UEFI and BIOS.** The live ISO keeps systemd-boot for UEFI
  boot; the installed system uses GRUB on both modes so one bootloader
  configuration covers EFI and BIOS boot partitions. UEFI installs the
  removable `EFI/BOOT/BOOTX64.EFI` fallback as well as the normal Rigel
  entry.
- **GPT layout with fixed 8 GiB root.** The disk minimum is 12 GiB. Root is
  fixed at 8 GiB; the remainder is the home partition (LUKS2 or ext4). This
  is simple and leaves the rest for home data and agents.
- **Copy live setup and agents into the new home.** The installer carries
  over `~/.config/rigel/setup.toml` and `~/.local` from the live user. If the
  live setup was completed, the installed system already has choices and
  agents and does not rerun the wizard. If there is no saved setup file, the
  wizard runs once on the first installed desktop login.
- **Normal login, desktop after login.** There is no display manager or
  graphical login. `agetty`/`login` on tty1 and the serial console use normal
  password login; `.bash_profile` starts the desktop on tty1 after login. The
  serial console is a normal login prompt, not a root shell.
- **No root password set.** Root is locked in the installed system. The new
  user has password sudo. A root rescue path is not provided in this
  milestone; that belongs to recovery hardening.
- **Custom PAM helper for home unlock.** A small root `pam_exec` script runs
  `cryptsetup` with the login password. This avoids a display manager while
  still unlocking home at login. It is simple and auditable but not an
  externally reviewed login stack.
- **Installer helper log and password via stdin.** The desktop talks to the
  root helper through a pipe-safe line log and passes the account password on
  stdin. The password is never placed in argv or written to logs.

## Honest limits and unverified items

- **QEMU only.** Install and both disk boots are tested under QEMU SeaBIOS and
  UEFI/OVMF with a virtio disk, bochs-display and e1000 user networking. No
  physical laptop, real firmware, USB install, NVMe/SATA quirks, Wi-Fi,
  touchpad, audio or suspend/resume was tested. `linux-firmware` is not in the
  image yet.
- **Secure Boot is not signed.** The installed GRUB is unsigned and Secure
  Boot is not configured or tested. OVMF in the test is non-Secure-Boot.
- **No Windows dual-boot help yet.** The installer erases the whole chosen
  disk. It does not shrink Windows, preserve other partitions or add other
  operating systems to the boot menu. Manual partitioning and dual-boot
  guidance are not part of 0.19.
- **Encryption scope and recovery.** Only home is encrypted; root is
  unencrypted ext4. There is no recovery key, no password reset for the
  encrypted home, and a damaged LUKS2 header means the home data is lost. If
  you forget the login password, home cannot be unlocked. Home stays mounted
  after login until shutdown.
- **PAM unlock behaviour.** Login runs a custom script with `cryptsetup` and
  mounts `/home`. If unlock fails, login fails. There is no GUI prompt beyond
  the text login prompt, no screen lock, and no automatic re-lock on idle.
- **Independent login stacks:** serial console and tty1 use normal
  `agetty`/`login`; root is locked, so root cannot log in. If the user forgets
  their password, the installed system has no supported recovery path yet.
- **Live mode is still RAM-only.** The live user `rigel` keeps passwordless
  sudo and a root shell on ttyS0 for rescue/tests. Changes in live mode
  disappear on power-off; install first to persist data. Do not enter real
  secrets in live mode.
- **Network needed for agents in the shipped ISO.** No npm cache is staged in
  the 0.19 ISO; Claude Code, Codex and Web dev packages download during live
  setup when network is enabled. Offline agent install is not verified in
  QEMU. Agent sign-in after install is not exercised; the user signs in
  themselves in the Terminal.
- **Installer constraints.** Requires a clean whole disk of at least 12 GiB;
  refuses smaller disks, partitions, the live medium and mounted targets.
  There is no partition editor, resume/retry of a failed install, or offline
  install mode. On failure the target is wiped again; any existing data on it
  is gone.
- **Live ISO size and build environment.** The ISO is built by real
  `mkarchiso` inside a checksummed Arch bootstrap in a user-namespace chroot
  with mount shims. A direct `sudo mkarchiso` build on a normal Arch host and
  reproducible builds are not tested here.
- **Desktop and UI limits.** Software framebuffer only; no GPU acceleration,
  clipboard, Unicode input or window manager. The installer text fields are
  ASCII-focused; no fancy input method. No visual package manager or full
  network panel.
- **No external security review.** Installer guard, partition commands,
  bootloader setup, PAM home unlock, cryptsetup usage and desktop are hobby
  code. Treat 0.19 as an early installable system, not a hardened product.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1-15 (research prototype);
  milestone 16 **Linux Light** (Alpine, preserved); milestone 17 **Arch
  Base**; milestone 18 **Ready to Code**; milestone 19 **Your Own Machine**
  (disk installer, persistence, encrypted home, normal login and sudo).
- **Next:** **milestone 20 real laptop hardware pass with Wi-Fi, touchpad and
  suspend**; then **milestone 21 agent hub and signed packs**; then **1.0**.

See [docs/ROADMAP.md](docs/ROADMAP.md) for the full list and
[docs/ROUND18.md](docs/ROUND18.md) for the previous milestone notes.
