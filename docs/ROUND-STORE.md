# Rigel Store - a private app store inside the Rigel desktop

Rigel Store is a new window in the Rigel desktop and a matching `rigel-store`
command in the Terminal. It lists a curated catalogue of real apps, explains
plainly what each app is and where it comes from, and installs or removes
official Arch packages with real `pacman`. It has no accounts, no telemetry,
no ratings, no reviews and no background network calls. The catalogue is
plain TSV data in the repository and is compiled into the single static
`rigel-desktop` binary.

This work is on branch `rigel-store`, created from `main` at `464714f`
(Rigel 0.18 "Ready to Code"). It does not touch the disk installer work.

![Rigel Store window in the Rigel desktop, captured from QEMU](assets/rigel-store.png)

*Real QEMU screendump of the Store window in the 0.18 desktop with the network
on, after ripgrep was installed through the window's own Install action with
real PS/2 key events in the same live boot. The window shows the search for
ripgrep, the "Written in Rust" badge, the real Installed state read back from
pacman, the success message and the Remove button.*

## What changed

### Catalogue (`linux/desktop/data/store.tsv`)

A plain TSV file with one header comment block and 54 curated apps. Columns:
`id`, `name`, `description`, `category`, `section`, `source`, `package`,
`command`, `rust`, `open_source`, `license`.

| Category | Apps | Notes |
| --- | ---: | --- |
| Coding | 35 | Editors 6, Terminals 4, Git 3, Tools 9, Languages 6, Databases 3, Containers 2, Agents 2 |
| Browsers | 4 | Firefox, Chromium, Zen Browser (AUR), Rigel Browser (coming soon) |
| Privacy | 4 | KeePassXC, Signal, VeraCrypt, Mullvad VPN |
| Media | 5 | VLC, GIMP, Kdenlive, mpv, FreeTube (Flatpak) |
| Office | 3 | LibreOffice, Thunderbird, Obsidian |
| Utilities | 3 | qBittorrent, GParted, Bottles (Flatpak) |

By source: 47 official Arch packages, 2 AUR packages (`vscodium-bin`,
`zen-browser-bin`), 2 Flatpak apps (`io.freetubeapp.FreeTube`,
`com.usebottles.bottles`), 2 Rigel Setup agents (Claude Code, Codex), and 1
coming-soon entry (Rigel Browser on Servo, not installable).

Every official package name is checked against the real Arch Linux package
API by `scripts/verify_store_catalogue.py`. The current run reports
**PASS, 54/54 entries**:

- 47/47 `arch` rows exist in `core` or `extra` for x86_64 (or `any`).
- 2/2 `aur` rows exist in the AUR RPC.
- 2/2 `flatpak` rows exist on Flathub.
- Licences come from the upstream metadata. One intentional override is
  recorded: `code` (VS Code) is marked `Proprietary` with `open_source=no`,
  while Arch's Code - OSS metadata lists `MIT`.

Rust flags are conservative and honest: Zed, Lapce, Helix, Alacritty,
WezTerm, GitUI, ripgrep, fd, bat, Zellij, Starship, Bottom, Just, Mise,
rustup, Deno, Mullvad VPN and Codex are marked "Written in Rust"; everything
else is marked "Standard app" (for example Kitty, Neovim, VS Code, VSCodium,
Ghostty, Lazygit, fzf, GitHub CLI, Go, Node.js, Python, Bun, SQLite, pgcli,
Podman, Distrobox, Claude Code and Firefox). When unsure, an entry says
"Standard app" rather than overclaiming.

Inside each Coding section the TSV is ordered Rust-first, so the list shows
the Rust pick first where a real one exists and falls back to the normal app
where it does not.

### Store window (`linux/desktop/src/store.rs`, `app.rs`)

The window reuses the existing graphite-and-teal renderer, fonts, colours,
evdev keyboard and mouse handling, and single static binary. No web view and
no new dependency were added.

- **Top bar:** a fourth **Store** button sits next to Terminal, Files and Edit.
- **Keyboard:** `Alt+5` (and `Alt+4`) opens or focuses Store. Typing any
  printable character from Categories, List or Detail starts a fresh search
  across **All** categories (so a leftover category filter never hides an
  app); `/` or `Ctrl+F` jumps to the search box; `Esc` clears the search or steps back; arrow keys move through
  categories and apps; `Tab` switches between Search, Categories, List and
  Detail; `Enter` in the list opens the detail pane and in the detail pane
  triggers the action; `Ctrl+R` or the **Refresh** button rereads installed
  state.
- **Mouse:** clicking the top-bar Store button, a category, an app row, the
  search box, Refresh, or the action button works.
- **Categories and list:** All, Coding, Browsers, Privacy, Media, Office,
  Utilities, with counts. Search is case-insensitive and all-words, and
  matches name, description, category, section, source, package, command and
  licence.
- **Detail pane:** name, "Written in Rust" or "Standard app" badge, open
  source or proprietary, installed state, one-line description, source,
  category/section, package, real app command, licence, and a plain note that
  explains the Rust-first or standard fallback rule. It also shows plain
  warnings when network is off, an AUR helper is missing, Flatpak is missing,
  or the app is coming soon.
- **Browsers:** Firefox is the normal install. Rigel Browser is listed as
  "Coming soon" on Servo with a disabled button; this branch does not build
  it.
- **Agents:** Claude Code and Codex are listed under Coding / Agents with an
  **Open Rigel Setup** button. They are still installed by the 0.18 setup
  wizard; the Store writes the same reopen request that `rigel-setup` uses
  and never asks for or stores keys or tokens.
- **Install/remove UI:** the action button shows real progress (stage text,
  elapsed seconds, an indeterminate bar and the last real package-tool line).
  Errors are plain sentences. Removal needs a second Enter or click to
  confirm before it runs.

### Real package work

- **Official Arch package install:** the Store runs
  `sudo -n pacman -Sy --noconfirm` to refresh package lists, then
  `sudo -n pacman -S --noconfirm --needed <pkg>`. After pacman exits it checks
  `pacman -Q <pkg>` and only then reports success. If the live user is root,
  pacman runs directly. In the live ISO the normal user `rigel` has
  passwordless sudo, so `sudo -n` is the privilege path. No password is
  prompted, stored or logged.
- **Official Arch package removal:** `sudo -n pacman -Rns --noconfirm <pkg>`,
  followed by a check that `pacman -Q <pkg>` now fails.
- **AUR:** only if `yay` or `paru` is already installed. The Store runs the
  helper as the live user with `-S --noconfirm --needed <pkg>` or
  `-Rns --noconfirm <pkg>`. Without a helper the button says **Needs AUR
  helper** and nothing is spawned. The ISO ships no AUR helper.
- **Flatpak:** only if `flatpak` is already installed. It runs
  `sudo -n flatpak install -y flathub <id>` and
  `sudo -n flatpak uninstall -y <id>`. Without Flatpak the button says
  **Needs Flatpak**. The ISO ships no Flatpak.
- **Installed state:** read from the real system with `pacman -Qq` and
  `flatpak list --app --columns=application`; setup agents are checked in
  `~/.local/bin`; coming-soon entries are never installed. With no pacman on
  a host, the catalogue still opens but installs fail with "pacman is not
  available" rather than pretending.
- **Network off:** UI installs show "Network is off. Turn it on with
  rigel-net on." and spawn nothing. The CLI prints
  "network is off, turn it on with rigel-net on" and exits non-zero. Download
  failures from pacman are also mapped to that plain note.
- **No fake progress or stubs:** every success message is gated on the real
  tool exit status and a follow-up installed-state check. There is no mock
  mode in the live path.

### `rigel-store` command (`arch/airootfs/usr/bin/rigel-store`)

- `rigel-store` with no arguments asks the running desktop to open Store
  (writes `~/.config/rigel/store-reopen`, which the desktop consumes) and
  exits 0.
- `rigel-store --help`, `list [category]`, `search QUERY`, `info APP`,
  `installed`, `install APP...` and `remove APP...` call
  `rigel-desktop --store-cli ...`, so the CLI and the window share the same
  catalogue, search, state checks and real package code. The CLI entry point
  restores the default SIGPIPE handler first, so `rigel-store list | head`
  exits quietly instead of panicking on a closed stdout pipe.
- The script is installed by the archiso overlay and marked executable in
  `customize_airootfs.sh`. No data file needs copying: the TSV is compiled
  into `rigel-desktop`.

### Privacy

- No account, login, sign-in, telemetry, analytics, ratings, reviews or
  usage upload exists anywhere in the Store. There is no Store-specific
  network code at all; the only network traffic happens when a user starts a
  package install and pacman (or an already-installed AUR helper or Flatpak)
  contacts its normal upstream.
- Catalogue browsing, search, detail and installed-state checks work fully
  offline.
- The Store logs plain state lines only (`Rigel Store: opened`, job start,
  success or failure, and the package app id). It never logs passwords,
  tokens or API keys.

### Build tooling note

`scripts/build_arch_iso.sh` now extracts the pinned Arch bootstrap tarball
with `tar --no-same-owner`. In this cloud VM's single-uid user namespace tar
could not chown to other numeric uids and aborted; `--no-same-owner` keeps
the same checksum-verified bootstrap and lets the existing fake-root build
work. This is a build-environment fix, not a Store feature.

## Tests and results

### Unit tests and catalogue verification

- `cargo test --manifest-path linux/desktop/Cargo.toml`: **10/10 passed**.
  The tests cover catalogue parsing and validation (missing columns, bad ids,
  duplicate ids, bad category/section/source/rust values, bad commands,
  coming-soon package rule, missing categories), case-insensitive and
  all-words search, category filtering, required Coding apps, honest
  Rust/Standard badges, Rust-first ordering, Firefox plus Servo Rigel Browser,
  Setup-wizard agent links, lookup by id/package/name/command, and text
  wrapping.
- `python3 scripts/verify_store_catalogue.py`: **PASS, 54/54 entries**,
  schema plus live Arch/AUR/Flathub checks. `--offline` runs schema only.
- `python3 -m py_compile tests/store_qemu_test.py` and `bash -n` on the
  scripts pass.

### QEMU Store acceptance test (`tests/store_qemu_test.py`)

Run command in this environment:

```sh
QEMU=/workspace/chats/378832a6086175d2c15000df/tools/bin/qemu-system-x86_64 \
  ./scripts/store_qemu_test.sh
```

Result: **PASS, 23/23 checks in 78.9 s** under SeaBIOS with KVM, on the real
`build/rigel-arch.iso` (`602,222,592` bytes, SHA-256
`df587414430479dddebb6f4689dabd6773ae9f8f60174162557c7f25a141873b`). The test:

1. Boots the live ISO, waits for the root serial shell and `rigel-desktop`,
   completes the default offline first-boot wizard with real QEMU monitor
   key events, and confirms network is still off.
2. Runs `rigel-net on`, confirms a global IPv4 lease and reachable Arch
   mirror.
3. Checks `/usr/bin/rigel-store --help`, `list` (ripgrep, Firefox, Rigel
   Browser coming soon), `search ripgrep`, `info ripgrep` ("Written in Rust",
   official Arch source), and that catalogue output has no account, login,
   telemetry, rating or review wording.
4. Confirms ripgrep is not installed before the install.
5. Runs `rigel-store` with no arguments, checks it exits 0, and waits for
   `Rigel Store: opened` from the running desktop.
6. Drives the **Store window** with real PS/2 key events as live user
   `rigel`: types `ripgrep` in Search, presses Down (List), Enter (Detail) and
   Enter (Install). Waits for `Rigel Store: install ripgrep started` and
   `Rigel Store: install ripgrep ok` (the real `sudo -n pacman -Sy` and
   `pacman -S --noconfirm --needed ripgrep` worker). Checks `pacman -Q
   ripgrep` and `rg --version` printing `ripgrep` as user `rigel`.
7. Captures `build/rigel-store-qemu.png` (1280x800, 2007 colours, 9,110 teal
   pixels, 950,678 dark pixels, 0.528 image difference from the pre-Store
   frame).
8. Checks `rigel-store installed` lists ripgrep.
9. Sends a real `Alt+5` key event and checks a second `Rigel Store: opened`
   log line.
10. Drives **GUI Remove** in the window: Enter asks for confirmation, Enter
    confirms and runs the real `pacman -Rns --noconfirm ripgrep` worker. Waits
    for the remove started/ok log lines, checks `pacman -Q ripgrep` fails,
    `rg` is gone for root and rigel, and `rigel-store installed` no longer
    lists ripgrep.
11. Exercises the CLI package path with a second small Rust app: `rigel-store
    install bat` exits 0, `pacman -Q bat` succeeds, `bat --version` runs as
    rigel; `rigel-store remove bat` exits 0 and bat is gone.
12. Runs `rigel-net off`, tries `rigel-store install bat`, and confirms it
    exits non-zero with `network is off` and `rigel-net on`, and that bat was
    not installed.

The committed `docs/assets/rigel-store.png` is a copy of that QEMU
screendump, viewed during this milestone.

### Existing suite

`RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh` (SeaBIOS + UEFI/OVMF) was
run against the same rebuilt ISO (SHA-256 `df587414430479dddebb6f4689dabd67
73ae9f8f60174162557c7f25a141873b`). Result: **PASS, 86/86 checks** - 43/43
under SeaBIOS in 114.5 s and 43/43 under UEFI/OVMF in 122.1 s, exit status 0.
This run includes the pre-existing timing race fix in
`tests/arch_qemu_test.py` described under Decisions: the online agent install
now finishes and the second session skips the wizard with the saved
`setup.toml`. No 0.18 wizard, desktop, agent, network or offline check was
skipped or weakened.

The Alpine 0.16 test, old own-kernel prototype tests and their sources were
not changed.

## Honest limits and unverified items

- **Two real installs/removals were run in QEMU (ripgrep via the window,
  bat via the CLI).** The other 45 official package names were verified to
  exist in the live Arch repos by the API script, but were not downloaded or
  installed in QEMU. Large apps such as LibreOffice, GIMP, Kdenlive or VS
  Code can be hundreds of MiB; the live RAM overlay is limited.
- **GUI actions were driven by keyboard, not mouse clicks.** Real PS/2 key
  events typed the search, moved focus into List and Detail, activated
  Install, confirmed Remove and activated Remove in the Store window. QEMU
  does not synthesize mouse clicks here; mouse hit-testing and the mouse
  handlers were checked only in local previews and by code review. Structurally
  the mouse path calls the same Store methods as Enter.
- **AUR path not tested in QEMU.** The ISO has no `yay` or `paru`, so only
  the "Needs AUR helper" state is relevant there; a real AUR install/removal
  was not exercised. No AUR helper is bundled.
- **Flatpak path not tested in QEMU.** The ISO has no Flatpak, so only the
  "Needs Flatpak" state is relevant there; a real Flathub install/removal was
  not exercised. System Flatpak installs assume a configured `flathub`
  remote and passwordless sudo.
- **Removal confirmation is UI-only.** The CLI `remove` runs immediately
  because the command itself is the explicit request. In the window, a second
  Enter or click confirms. The second-Enter path was driven in QEMU; the
  second-click path was not.
- **`pacman -Sy` before install.** The Store refreshes package lists so a
  live ISO built earlier can still find current package versions on mirrors.
  On a long-lived installed Arch system, partial-upgrade rules normally
  advise against `-Sy <pkg>`; Rigel 0.18 is live-only today, so that case is
  not covered.
- **Privilege model.** Installs rely on the live user's passwordless sudo,
  exactly like the existing `rigel-net` badge and setup helper. If sudo asks
  for a password, the Store fails with a plain root-permission error and does
  not prompt or store anything. No polkit helper or setuid binary was added.
- **No queue.** One package job runs at a time; starting a second is refused
  until the first finishes. There is no cancel button while pacman is
  running.
- **Catalogue size and freshness.** 54 entries are curated by hand. Package
  names and licences were verified online on 2026-12-19; future Arch moves or
  removals need a new run of `scripts/verify_store_catalogue.py`. Rust-origin
  flags are curated knowledge and not generated from package metadata.
- **Licence strings are short summaries.** Some are long SPDX expressions
  and may wrap in the detail pane; they are not legal advice.
- **Live-only storage.** Packages installed by Store live in RAM until
  reboot, like the rest of the 0.18 live image. Persistence belongs to the
  disk installer work.
- **QEMU only.** Verified under QEMU SeaBIOS with real Arch network access for
  the Store test, and the existing suite uses SeaBIOS and UEFI/OVMF. No
  physical hardware or real Wi-Fi was tested. The existing suite was run in
  this cloud VM with a locally extracted QEMU binary and KVM; no host system
  packages were changed.

## Decisions made without asking

- **One static binary, no new dependency.** The Store is a module in
  `rigel-desktop`, compiled with the TSV via `include_str!`. The Terminal
  command is a small shell wrapper that forwards to `rigel-desktop
  --store-cli` or writes the reopen request. This keeps the existing
  framebuffer/evdev style and avoids a second large binary or a web view.
- **Real pacman through `sudo -n`.** This matches the live ISO's existing
  passwordless-sudo model and the `rigel-net` helper. No helper daemon or
  stored credentials were introduced.
- **`pacman -Sy` then `-S --noconfirm --needed`.** The exact install command
  is still `pacman -S --noconfirm --needed <pkg>`; the refresh step exists so
  the live ISO's older sync database does not point at removed package
  versions. Success is verified with `pacman -Q`.
- **Agents link to Setup instead of npm installs in Store.** Claude Code and
  Codex keep one installer (the 0.18 wizard), so Store only opens Setup and
  never duplicates npm or credential logic.
- **Rigel Browser is catalogue-only.** It appears as coming soon on Servo
  with no install action; another chat owns that build.
- **Ripgrep as the GUI QEMU smoke-test app, bat as the CLI one.** Both are
  small, official, Rust-written and have obvious real binaries
  (`rg --version`, `bat --version`).
- **Type-to-search resets the category to All.** Typing from Categories, List
  or Detail used to keep the old category filter, so typing "firefox" while
  Coding was selected showed a false "No apps match." It now starts a fresh
  search across All categories; typing while already in Search still filters
  within the chosen category, which is shown in the categories pane.
- **Existing-suite timing fix.** `tests/arch_qemu_test.py` waited for the
  second (online agent) `Rigel Setup: install done` without `min_count=2`, so
  it matched the first offline install's old line and then failed a 30 s wait
  for `step=finish` whenever the npm download took longer than 30 s. That was
  a pre-existing test race, not a Store regression. The wait now requires the
  second `install done` line (up to 300 s) and allows 45 s for `step=finish`;
  it waits for the real online install instead of hiding it.
- **Restore default SIGPIPE in the CLI.** `rigel-desktop` is built with
  `panic=abort`; the default Rust SIGPIPE ignore turned `rigel-store list |
  head` into an abort on broken pipe. `run_store_cli` now restores `SIG_DFL`,
  so the command exits quietly like other Unix tools.
- **Running the existing suite on the same rebuilt ISO.** This checks that
  the Store integration did not break the 0.18 wizard, desktop or network
  behavior, rather than assuming it from unchanged files.

## Roadmap summary

- Store is a parallel piece on branch `rigel-store`, separate from the disk
  installer work on `main`.
- Next for Store: drive a real mouse-click install/remove in QEMU, test AUR
  and Flatpak on an image that has those helpers, add a cancel path if pacman
  is slow, and keep the catalogue verified as Arch packages move.

See the repository [README](../README.md) for the short Store section and
[docs/ROUND18.md](ROUND18.md) for the 0.18 setup wizard and privacy defaults.
