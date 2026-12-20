# Milestone 18 - Ready to Code: first-boot setup wizard

Rigel 0.18 turns the live Arch desktop into a coding machine without giving up
Rigel's privacy defaults. On first boot the **Rigel Setup** wizard opens in
front of the desktop: welcome, network choice, coding profile, optional coding
agents, privacy summary, install progress and a finish screen. Network still
starts **OFF** at boot and only the person at the keyboard can turn it on.

Tagline: **a private OS for people who code.**

## What changed

### Desktop setup wizard (`linux/desktop/src/setup.rs`)

- New graphite/teal setup window rendered by the same software framebuffer
  renderer as the rest of the desktop. It uses the same evdev keyboard/mouse
  input, works with `Up/Down/Tab/Shift+Tab/Left/Right`, `Enter`, `Space` and
  the mouse, and opens in front of the normal desktop windows.
- **Steps:** Welcome (Rigel 0.18, "Private by default, ready to code."),
  Network choice, Coding setup, Coding agents, Privacy, Install, Finish.
- **Network:** "Keep it offline" is the default. "Turn network on for setup"
  runs `/usr/bin/rigel-setup-apply --network-on`, which uses
  `sudo -n /usr/bin/rigel-net on` as the live user and shows progress or a
  plain error with Retry / Continue offline / Back. Going offline after
  turning the network on really calls `rigel-net off` again.
- **Profiles:** "Just the basics" (default: git, node, npm, python, curl),
  "Web dev" (basics + pnpm, bun, TypeScript, Vite) and "Agent coder
  preloaded" (basics + Claude Code + Codex). Profiles are editable by
  reopening the wizard.
- **Agents:** Claude Code and Codex checkboxes are enabled only when the
  Agent coder profile is chosen and the network is on. The screen explains
  what is downloaded, that the person signs in later and that Rigel never asks
  for or stores API keys or tokens.
- **Install:** shows real per-item progress from the helper log, with plain
  errors and Retry failed / Skip failed & finish. Finish lists exactly what
  was verified, failed or skipped and saves `~/.config/rigel/setup.toml`.
- **Saved file:** `/home/rigel/.config/rigel/setup.toml`, written atomically
  with mode `0600` (owner `rigel:rigel`) in a `0700` directory. It records
  `completed = true`, profile, network choice, installed agents, all 11 result
  keys and version details.
- **Reopen:** `rigel-setup` (in `/usr/bin/rigel-setup`) asks the running
  desktop to reopen the wizard, or starts `rigel-desktop --setup` if the
  desktop is not running. It is the command shown on the Finish screen.
- **Skip on later sessions:** the desktop checks `completed = true` in
  `setup.toml`; when present it logs `Rigel Setup: skipped (setup file exists)`
  and starts the normal desktop instead.
- **Automatic start:** on Rigel 0.18 with the helper present and no setup
  file, the wizard opens automatically first. Alpine 0.16 and non-0.18 images
  do not show it (the desktop checks the version).
- **Test/support hooks:** `/tmp/rigel-terminal-dump.request` makes the desktop
  write its visible Terminal lines to `/tmp/rigel-terminal-dump.txt`; the tty1
  desktop also appends its plain, secret-free log to `/tmp/rigel-desktop.log`
  through `/home/rigel/.bash_profile`. Neither hook logs shell input, API keys
  or file contents.

### Real installer helper (`arch/airootfs/usr/bin/rigel-setup-apply`)

- Runs as the non-root live user `rigel`, installs only into
  `$HOME/.local` (`~/.local/bin`), and writes a pipe-safe event log read by the
  wizard: `NET|...`, `TOOL|<key>|running|...`, `TOOL|<key>|ok|...`,
  `TOOL|<key>|failed|...`, `DONE|0|1`.
- Basics (`git`, `node`, `npm`, `python`, `curl`) are preinstalled in the ISO
  and are really executed (`--version`) and reported with their versions.
- Extra tools and agents use the **official npm packages**, pinned:
  - Claude Code: `@anthropic-ai/claude-code@2.1.353`
  - Codex: `@openai/codex@0.179.0`
  - Web dev: `pnpm@12.30.1`, `bun@1.5.0`, `typescript@7.1.2`, `vite@8.4.4`
- npm runs with `--allow-scripts=@anthropic-ai/claude-code,@openai/codex,pnpm,bun`
  so native post-install binaries are created under npm 12 as well. The
  download cache is cleared between items to keep the live RAM overlay small.
- If `/usr/share/rigel/npm-cache` exists (optional build-time injection from
  `build/rigel-npm-cache`), the helper copies it to `~/.cache/rigel-npm` and
  installs with `npm --offline`; the shipped ISO for 0.18 does **not** include
  that cache, so agent and Web dev installs use the network the person enabled
  in the wizard. Basics works fully offline.
- The helper never asks for, reads, writes or logs API keys, tokens or
  passwords.

### Live image, desktop and boot changes

- Version 0.18 "Ready to Code" in `/etc/os-release`, top bar (`v0.18` from
  os-release), boot menus, issue/motd, home README/notes and helper comments.
- Boot command line adds `cow_spacesize=3G` so the live RAM overlay can hold
  the installed agents (`node_modules` for both agents is roughly 1 GB).
  `./run.sh arch` uses 4096 MiB RAM for headroom; the headless QEMU tests use
  their existing 2048 MiB RAM and passed the full agent install under both
  BIOS and UEFI.
- The top-bar NET badge toggle and wizard now call `rigel-net` with
  `sudo -n` when run as the non-root live user; previously the direct call
  needed root. Network remains DOWN at boot until `rigel-net on` or the wizard
  enables it.
- tty1 login appends desktop logs to `/tmp/rigel-desktop.log`; the normal
  desktop (Terminal on real bash pty, Files, Edit) stays unchanged after
  Finish.

### Tests (`tests/arch_qemu_test.py`, `scripts/arch_test.sh`)

`scripts/arch_test.sh` runs the real `build/rigel-arch.iso` under SeaBIOS and
UEFI/OVMF. Each mode boots once and drives the wizard through **real QEMU
monitor key events** (PS/2 -> evdev in the desktop), using the Terminal dump
request hook only to read the Terminal's visible lines. Covered per mode:

1. First boot opens the wizard automatically with no `setup.toml` and network
   still off/DOWN.
2. **Offline default path:** accept the defaults (Keep it offline, Just the
   basics) with Enter keys only; Finish saves profile `basics`, network `off`,
   agents `[]`, mode 600, basics ok, claude/codex skipped; no IPv4 lease, no
   DHCP daemon, no agent binaries.
3. `rigel-setup` reopens the wizard in the running desktop.
4. **Online Agent coder path:** choose "Turn network on for setup", verify a
   real DHCP lease, choose "Agent coder preloaded", install with npm; Finish
   reports `ok=7 failed=0 skipped=0`; `setup.toml` has profile `agent`,
   network `on`, `agents = ["claude-code", "codex"]`, claude/codex `ok`,
   mode 600.
5. Real binaries exist in `/home/rigel/.local/bin`, run as user `rigel` with
   Claude `2.1.353 (Claude Code)` and Codex `codex-cli 0.179.0` (plus Codex
   help output).
6. After the wizard closes, real `Alt+1` and typed keys in the **desktop
   Terminal** run `claude --version` and `codex --version`; the visible
   Terminal dump shows the real version output.
7. **Second desktop session** (restart `getty@tty1` with the saved
   `setup.toml`) logs `Rigel Setup: skipped (setup file exists)`, does not
   open the wizard again, leaves `setup.toml` unchanged at mode 600, and
   produces a fresh 0.18 desktop screenshot that differs from the wizard
   screenshot.
8. Existing 0.18/Arch checks still run: boot cleanliness, systemd, root serial
   shell, hostname, os-release 0.18, Arch kernel/cmdline, desktop user, bash,
   pacman DB and repos, tools, sudo, network-down privacy defaults, and the
   `rigel-net on` / `rigel-net off` CLI toggle.

Screenshots saved in `build/` (git-ignored): `rigel-wizard-{bios,uefi}-*.png`
(welcome, network, coding, agents-offline, privacy, finish-offline,
coding-online, agents-online, install, finish, terminal),
`rigel-arch-{bios,uefi}.png` (fresh desktop after second session), plus
`rigel-arch-{bios,uefi}.log`.

Committed assets: `docs/assets/rigel-setup.png` (wizard Welcome) and
`docs/assets/rigel-desktop.png` (fresh 0.18 desktop, NET OFF).

### Build outputs (this run)

- ISO: `build/rigel-arch.iso`, `602,222,592` bytes (574.3 MiB), SHA-256
  `4de76f77f68fa990e1459f17dc7095db4691715becfa3ada4f5795596ea110b0`
- `rigel-desktop` static-pie musl binary: `1,094,544` bytes, `--version`
  prints `Rigel desktop 0.18`
- Build inputs unchanged from 0.17: Arch bootstrap `2026.12.01` (SHA-256
  `9aae9261...`), `archiso 92-1`, `edk2-ovmf 202611-1`, `linux
  7.3.9.arch1-1`, 171 packages.
- Live tool versions verified in the tests: git 2.56.1, node v26.15.1, npm
  12.2.3, python 3.14.10, curl 8.24.0; Claude Code 2.1.353, Codex CLI
  0.179.0. The Web dev npm packages were separately install-checked on the
  host with the offline cache (pnpm 12.30.1, bun 1.5.0, tsc 7.1.2, vite
  8.4.4) but are not installed by the passing QEMU wizard test.

### Exact test results

- `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh`: **PASS**. SeaBIOS **43/43**
  checks passed in 106.7 s; UEFI/OVMF **43/43** checks passed in 142.4 s;
  **86/86 total**, exit status 0. Both runs installed the real Claude Code and
  Codex packages from npm over QEMU user networking and printed their real
  versions in the desktop Terminal.
- Alpine 0.16 `./scripts/linux_test.sh`: unchanged and passing (wizard is not
  shown on 0.16). PASS, 21/21 checks, exit status 0.
- Own-kernel prototype `make test`: unchanged and passing, exit status 0 -
  **250/250 host tests passed** and **229/229 QEMU serial check lines ok**
  (including desktop GUI, apps, encryption, networking, accounts and
  fork/exec tests).

## Decisions made without asking

- **Online install instead of a staged ISO cache.** The shipped ISO stays
  ~574 MiB. QEMU user networking downloads the real official npm packages in
  the test (BIOS and UEFI), so no fake/stub agent scripts are involved. The
  optional `/usr/share/rigel/npm-cache` path exists in the build script and
  helper for a future offline staged variant, but it is not in this ISO.
- **3 GiB cowspace for agents.** Installing both native agent binaries takes
  about 1 GB in `/home/rigel`; the previous 256 MiB live overlay could not
  hold them. The profile now passes `cow_spacesize=3G`. The headless tests
  stayed at 2048 MiB RAM and still passed both agents under BIOS and UEFI;
  `./run.sh arch` uses 4096 MiB RAM for headroom. A 2 GiB machine can still
  use the offline basics path; both agents fit in the tested 2 GiB VM, but
  4 GiB is recommended.
- **Second session, not a fake power cycle.** The live ISO has no disk
  persistence yet, so a true QEMU power cycle necessarily returns to first
  boot. The test restarts the tty1 desktop session with the saved setup file
  to prove the skip path and documents this limit honestly. Persistent
  second-boot skipping belongs to the disk installer milestone.
- **Web dev profile needs network (unless a cache is staged).** Basics is
  offline in the ISO; pnpm/bun/TypeScript/Vite and the agents are installed
  with npm after the person turns the network on.
- **Terminal hook is read-only.** The test drives keys through the QEMU
  monitor and uses `/tmp/rigel-terminal-dump.request` only to read visible
  Terminal lines; it does not inject shell commands.

## Honest limits and unverified items

- **QEMU only.** Verified headless under SeaBIOS and UEFI/OVMF with
  `bochs-display` and e1000 on QEMU user networking. No physical laptop,
  Wi-Fi, USB, audio, suspend or real hardware network was tested.
- **Live-only RAM changes.** Everything installed by the wizard (agents in
  `~/.local`, `setup.toml`, network choice) lives in RAM and disappears on
  power-off/reboot until the disk installer lands. A true second boot skipping
  the wizard was not tested because it cannot work without persistence.
- **Network required for agents/Web dev.** The online path was verified in
  QEMU user networking (real npm downloads from the public registry). A
  corporate proxy, no-internet network, registry outage or offline agent
  install without the optional staged cache is not covered; the wizard shows
  the error with Retry / Skip. No offline agent install was verified in QEMU.
- **Web dev profile runtime not covered in QEMU.** Its four pinned packages
  were version/CLI-checked on the host from the npm cache; the QEMU wizard
  tests install and run the Agent coder profile, not Web dev. Agent sign-in
  flows (Claude Code / Codex login) were not exercised and must be done by
  the user in Terminal; Rigel never asks for keys or tokens.
- **Not security hardened.** Passwordless sudo for the live user, root
  auto-login on ttyS0, no firewall, no Secure Boot, no disk encryption, no
  login/lock screen, no external audit. Do not enter real secrets on the live
  image.
- **Desktop limits.** Software framebuffer only; no GPU acceleration, DRM
  dumb-buffer, clipboard, Unicode input method or window manager. Terminal is
  a basic pty view, not a full VT emulator. Edit has a 512 KiB limit.
- **Build environment.** ISO built by real `mkarchiso` inside a checksummed
  Arch bootstrap user-namespace chroot with mount shims. A direct
  `sudo mkarchiso -v -w work -o out arch` build on a normal Arch host and
  reproducible builds were not tested here.
- **Firmware/boot variants.** Only QEMU SeaBIOS + SYSLINUX and OVMF +
  systemd-boot were exercised. No BIOS/CSM edge cases, Secure Boot, Ventoy or
  USB install were tested.

## Roadmap summary

- **Done:** own-kernel prototype milestones 1-15 (research prototype);
  milestone 16 **Linux Light** (Alpine, preserved); milestone 17 **Arch
  Base**; milestone 18 **Ready to Code** (setup wizard, real agent install,
  profiles, privacy defaults, Terminal verification).
- **Next:** milestone 19 disk installer with persistence and encrypted home;
  milestone 20 real laptop hardware pass; then agent hub and signed packs.

See [docs/ROADMAP.md](docs/ROADMAP.md) for the full list and
[docs/ROUND17.md](docs/ROUND17.md) for the previous milestone notes.
