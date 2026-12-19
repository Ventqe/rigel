# Rigel 0.21 "Store and Browser" - merging rigel-store and rigel-browser into main

Date: 2026-12-19. Base: 0.20 "Real Terminal" on `main` at
`3cb0231a51f9e73bedfc53da158e945f1fafd5e3`.

Rigel 0.21 merges the two parallel branches into `main` in order, keeping every
0.20 feature and adding the Store window plus the separate Rust browser. This
note records the merges, the conflict resolutions, the version bump and the
real test results on the merged tree.

## 1. Merges

| Order | Branch | Branch commit | Merge commit on `main` |
| --- | --- | --- | --- |
| 1 | `rigel-store` | `7eccc06` | `a2b2bb5` - Merge rigel-store into main |
| 2 | `rigel-browser` | `206c578` | `f798717` - Merge rigel-browser into main |

`rigel-store` and `rigel-browser` are kept (not deleted). History was not
rewritten and nothing was force-pushed. Both branches started from 0.18
(`464714f`), while `main` had 0.19 + 0.20, so both merges needed real conflict
resolution:

- **`rigel-store` conflicts:**
  - `linux/desktop/src/app.rs`: kept the 0.20 Terminal (VT emulator,
    copy/paste, mouse reporting, resize grip) and added `store: Store`,
    `Kind::Store`, the Store button and `Alt+5` / `Alt+4`, title subtitle and
    Store tick/click/key dispatch.
  - `linux/desktop/src/main.rs`: kept both `mod store;` and `mod vt;`, all CLI
    arguments (`--store-cli`, `--render-store`, `--store-query`,
    `--store-category`, `--store-detail`) and `--render-install`, plus the
    SIG_IGN setup before the desktop loop.
  - `arch/airootfs/root/customize_airootfs.sh`: chmod line keeps
    `rigel-install`, `rigel-install-apply`, `rigel-store` and the other
    binaries.
  - `README.md`: merged 0.20 Terminal and Store documentation.
- **`rigel-browser` conflicts:**
  - `arch/airootfs/root/customize_airootfs.sh`: chmod line keeps all of
    `rigel-desktop`, `rigel-browser`, `rigel-store`, `rigel-setup*`,
    `rigel-install*`.
  - `scripts/build_arch_iso.sh`: keeps the browser build-if-missing step and
    the desktop build-if-missing step before `mkarchiso`.
  - `README.md`: keeps Store and Browser sections; duplicate layout lines
    removed.
  - `docs/ROADMAP.md`: kept 0.19/0.20 and added milestone 21 below.
- **Clean auto-merges:** `arch/packages.x86_64` (0.20 Terminal programs plus
  WebKitGTK 4.1/GTK 3/Firefox/Xvfb/Xwd/ImageMagick), `scripts/arch_iso_inner.sh`
  (installs both `build/rigel-desktop` and `build/rigel-browser`),
  `arch/airootfs/home/rigel/README.txt`, and the browser crate/desktop entry.

## 2. Version bump to 0.21

- `arch/profiledef.sh`: `iso_label="RIGEL_021"`, `iso_version="0.21"`,
  `iso_application="Rigel 0.21 Store and Browser Live"`.
- `arch/airootfs/usr/share/rigel/os-release`:
  `PRETTY_NAME="Rigel 0.21"`, `VERSION_ID="0.21"`,
  `VERSION="0.21 (Store and Browser)"`,
  `VERSION_CODENAME="Store and Browser"`, privacy URL now points to this file.
- Boot menus (`arch/syslinux/syslinux.cfg`,
  `arch/efiboot/loader/entries/rigel.conf`), issue/motd, live user files,
  helper comments/messages, installer finish message and the desktop fallback
  version now say 0.21 "Store and Browser".
- Rust version gates accept 0.21 in `linux/desktop/src/setup.rs` (0.18-0.21)
  and `linux/desktop/src/install.rs` (0.18-0.21); `linux/desktop/src/app.rs`
  maps 0.20 "Real Terminal" and defaults to 0.21 "Store and Browser".
- Test expectations updated: `tests/arch_qemu_test.py` and
  `tests/arch_install_test.py` expect `PRETTY_NAME="Rigel 0.21"`,
  `VERSION_ID="0.21"`; the installer persistence token is now
  `rigel-0.21-persist-b2e7`; build/test script messages and ISO file names use
  0.21.
- `browser/src/main.rs` "no display server" text no longer names 0.18; the
  browser crate stays `Rigel Browser 0.1.0`.

## 3. What 0.21 contains

### From 0.20 (kept)

Real VT/xterm-compatible Terminal with 256/truecolor, alternate screen,
scrollback, bracketed paste, mouse reporting, copy/paste, resize grip; setup
wizard with real npm agents; disk installer with GRUB UEFI/BIOS, encrypted home
and normal login; Alpine 0.16 and own-kernel prototype preserved.

### Rigel Store (from `rigel-store` at `7eccc06`)

- Store window in the Rust desktop (`Alt+5` or Store button) and `rigel-store`
  CLI (`search`, `info`, `install`, `remove`, list).
- `linux/desktop/data/store.tsv`: 54 curated apps across Coding, Browsers,
  Privacy, Media, Office and Utilities. Honest "Written in Rust" / "Standard
  app" labels and source labels (`arch`, `aur`, `flatpak`, `setup`,
  `coming-soon`).
- Real `pacman -Sy --noconfirm`, `pacman -S --noconfirm --needed <pkg>`,
  `pacman -Q` verification; `pacman -Rns --noconfirm` removal and check.
  Offline UI/CLI installs are refused with plain text. No accounts, telemetry
  or Store network code.
- Catalogue verification: `scripts/verify_store_catalogue.py` checks 47 Arch
  packages, 2 AUR names and 2 Flatpak ids (54/54 on the store branch).
- **Real Store limits:** no cancel during a running `pacman` install/remove;
  AUR and Flatpak install paths are untested (the ISO ships neither an AUR
  helper nor Flatpak); only `ripgrep` (GUI) and `bat` (CLI) were really
  installed/removed in QEMU, the rest verified by name/metadata. The catalogue
  entry for Rigel Browser still says "coming soon" because it is not a pacman
  package; Rigel Browser now ships separately in 0.21.

### Rigel Browser (from `rigel-browser` at `206c578`)

- Separate Rust crate and binary `browser/` -> `/usr/bin/rigel-browser`, with a
  standard desktop entry `/usr/share/applications/rigel-browser.desktop`.
- **Engine: WebKitGTK 4.1** (`webkit2gtk-4.1` 2.54.5 + `gtk3` 1:3.24.52, Rust
  crates `webkit2gtk` 2.0 + `gtk` 0.18). Tabs, address/search bar with
  DuckDuckGo fallback, Back/Forward/Reload/Home, plain-file bookmarks and
  history, Clear History, Find in page, downloads to `~/Downloads`.
- Privacy by default: no request until a page is opened, no telemetry or
  accounts, ephemeral WebKit session, honest user agent
  (`RigelBrowser/0.1`), small third-party tracker blocklist, and a local
  "Network is off" page while `rigel-net` is off. Firefox stays installed as
  fallback.
- **Servo backend is not used.** The `servo-backend` Cargo feature flag is
  blocked and fails the build with the reason (Servo 0.9.0 has no prebuilt
  embeddable library, Arch ships only the `servoshell` demo, a cold build takes
  hours). See `docs/ROUND-BROWSER.md`.
- **Real Browser limits:** engine is WebKitGTK, not Servo; the Rigel desktop
  draws directly to the framebuffer with no X11/Wayland display, so the browser
  window is tested under Xvfb in QEMU (it prints a plain message and exits with
  code 3 without a display); audio/video codecs and DRM are not added;
  cookies/site data are ephemeral; only `https://example.com` and the local
  pages were viewed in QEMU; downloads, live-page tracker blocking, error pages
  and popups are not exercised by the automated QEMU test; no password manager,
  sync, DoH, proxy/VPN setting or extensions UI. See `docs/ROUND-BROWSER.md`.

## 4. ISO

- Built with `./scripts/build_arch_iso.sh` after rebuilding
  `build/rigel-desktop` (2,106,296 bytes, 0.21) and `build/rigel-browser`
  (634,280 bytes, SHA-256
  `5e2f22af58da120a917a0182e6c326ee9aaadc5abd870fd17fa084e0374ccba6`).
- `build/rigel-arch.iso`: **973,418,496 bytes (about 928 MiB)**, SHA-256
  `3ae4e71dbe95c06c3d2c6b288c4b9688a3197222aba38faec41fc8076c4778d3`.
- Contains `/usr/bin/rigel-desktop` (0.21 with Terminal + Store),
  `/usr/bin/rigel-store`, `/usr/bin/rigel-browser`,
  `/usr/share/applications/rigel-browser.desktop`, WebKitGTK 4.1/GTK 3/Firefox,
  0.20 Terminal programs and 0.21 boot menus/os-release.

## 5. Tests on the merged 0.21 tree

All commands run against the merged `main` tree and the 0.21 ISO unless noted.

| Suite | Command | Result |
| --- | --- | --- |
| Desktop host unit tests (Terminal/VT 28 + Store 10) | `cargo test --offline --manifest-path linux/desktop/Cargo.toml` | **38/38 passed** (28 VT + 10 Store), 0 failed |
| Browser unit tests (in Arch bootstrap) | `./scripts/build_browser.sh` (`cargo test --release`) | **32/32 passed**, 0 failed |
| Live Arch ISO QEMU (BIOS + UEFI, wizard, agents, Terminal) | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/arch_test.sh` | **164/164 checks passed** (82/82 SeaBIOS in 295.0 s and 82/82 UEFI/OVMF in 330.7 s), exit 0. |
| Installer QEMU (BIOS + UEFI, install + two disk boots) | `RIGEL_SKIP_ARCH_BUILD=1 ./scripts/install_test.sh` | **84/84 checks passed** (42/42 on BIOS in 365.0 s and 42/42 on UEFI in 434.1 s), exit 0. |
| Store QEMU (SeaBIOS, real pacman install/run/remove) | `./scripts/store_qemu_test.sh` | **PASS, 23/23 checks in 76.0 s** (SeaBIOS, KVM) |
| Browser QEMU (SeaBIOS, network off/on, Xvfb) | `./scripts/browser_test.sh` | **PASS, 16/16 checks in 81.3 s** (SeaBIOS, KVM) |

The QEMU test drivers use `-netdev user,id=n0,ipv6=off`: QEMU slirp
advertised an IPv6 default route in the guest with no working IPv6 path, so
curl/WebKit tried IPv6 first and timed out; IPv4 networking is what these
tests verify. No product code was changed for this test-harness fix.

Logs and screenshots are in `build/` (git ignored). The committed screenshots
`docs/assets/rigel-store.png` and `docs/assets/rigel-browser.png` come from the
branch QEMU runs; `docs/assets/rigel-terminal-vim.png` and
`docs/assets/rigel-terminal-htop.png` remain the 0.20 Terminal proof.

## 6. Still unverified / limits

- QEMU/OVMF only; no physical laptop hardware pass (Wi-Fi, touchpad, suspend,
  brightness, firmware) yet. `linux-firmware` is still not in the ISO.
- Store: no cancel during pacman; AUR and Flatpak paths untested; only a small
  set of packages installed/removed in QEMU; real mouse clicks on Store GUI
  buttons were not driven by QEMU (real PS/2 key events were used).
- Browser: WebKitGTK, not Servo; tested under Xvfb, not on a native Rigel
  X11/Wayland session; limited site/media/codec support; ephemeral sessions;
  small tracker blocklist; many UI paths only exercised on the host chroot,
  not inside QEMU (see `docs/ROUND-BROWSER.md`).
- Existing 0.20 limits remain: root not encrypted (only home), no recovery key,
  Secure Boot not signed, no dual-boot help, no GUI login/lock screen, QEMU-only
  installer, network needed for agents, RAM-only live session, software
  framebuffer rendering. Alpine 0.16 and own-kernel prototype suites were not
  re-run in this milestone (their toolchains were not set up here); they were
  last passing at 0.20 (Alpine 21/21; prototype 250 host + 229 QEMU lines).
- Direct `sudo mkarchiso` build on a normal root Arch host and reproducible
  builds were not tested here.
