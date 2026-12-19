# Rigel Browser - a private Rust browser on WebKitGTK 4.1

Branch: `rigel-browser`, created from `main` at `464714f` (Rigel 0.18 "Ready to
Code"). Date of this round: 2026-12-19. This is a parallel piece on top of
0.18: the desktop build, the Alpine 0.16 path and the own-kernel prototype are
not changed by it.

**Decision in one line:** the working engine is **WebKitGTK 4.1** (`webkit2gtk`
2.0.2 crate + `gtk` 0.18, system `webkit2gtk-4.1` 2.54.5), because it is
packaged on Arch and builds in about two minutes; a **Servo backend stays
behind the `servo-backend` Cargo feature flag and is blocked for now**, with
the evidence and the blocker written down below. Firefox stays installed as
the fallback browser.

## 1. Research (checked 2026-12-19)

### Servo embedding today

| Fact | Finding | Source |
| --- | --- | --- |
| Current release | Servo **0.9.0** (monthly release, 2026-12-11; covers November changes) | <https://github.com/servo/servo/releases/tag/v0.9.0> |
| `servo` crate | **0.9.0**, published on crates.io **2026-12-10**, MPL-2.0, edition 2024, MSRV **1.88.0** (repo `Cargo.toml` says `rust-version = "1.89.0"`) | <https://crates.io/crates/servo/versions> |
| LTS | 0.6.0 is the LTS line (security fixes only, 9 months expected support) | <https://book.servo.org/embedding/lts-release.html> |
| Toolchain | Servo `main` pins stable **1.99.1** (`rust-toolchain.toml`); no nightly needed today | <https://github.com/servo/servo/blob/main/rust-toolchain.toml> |
| SpiderMonkey | `mozjs` 0.28.0 (SpiderMonkey ESR 153); `MOZJS_ARCHIVE` can use a prebuilt archive instead of compiling SpiderMonkey | <https://github.com/servo/mozjs> |
| Embedding API | `servo` crate (libservo): implement `EventLoopWaker`; `ServoBuilder` -> `Servo`; pick a `RenderingContext` (`WindowRenderingContext`, `OffscreenRenderingContext` or `SoftwareRenderingContext`); `WebViewBuilder` + `WebViewDelegate`; on `notify_new_frame_ready` call `WebView::paint` and `RenderingContext::present` | <https://doc.servo.org/servo/>, example <https://github.com/servo/servo/blob/main/components/servo/examples/winit_minimal.rs> |
| Reference embedder | `ports/servoshell` (winit + egui demo browser, binary `servo`) | <https://book.servo.org/embedding/overview.html> |
| Prebuilt binaries | Release assets include `servo-x86_64-linux-gnu.tar.gz` (49,556,150 bytes, the **servoshell demo**, not a library) and a vendored source tarball (373,748,974 bytes) | <https://api.github.com/repos/servo/servo/releases/tags/v0.9.0> |
| No prebuilt library | Feature request opened 2026-11-28: every embedder has to compile Servo itself, "minutes to hours" | <https://github.com/servo/servo/issues/50297> |
| Arch package | **`servo` 0.9.0-2** in `extra` (40.3 MB download, 136.6 MB installed) - this is the **servoshell demo browser**, not an embeddable library crate | <https://archlinux.org/packages/extra/x86_64/servo/> |
| AUR | `servo` 0.5.0-1 (last updated 2026-09-01, stale), `servo-git` (last updated 2026-06-01); no `servoshell` AUR package | <https://aur.archlinux.org/packages/servo>, <https://aur.archlinux.org/packages/servo-git> |
| Build cost evidence | Servo CI (2024) measured the Linux job at a mean of about 29 minutes on 4-core/16 GB runners **with caches**; a third-party minimal embedder with an old `servo` crate reported a 153 MB release binary and 1000+ crates | <https://github.com/servo/project/issues/88>, <https://github.com/agisota/research-projects/blob/main/servo-crate-exploration/notes.md> |

**What this means for Rigel:** to use Servo as the engine of our own browser we
would have to compile libservo and the whole browser stack from source. On this
4-core cloud VM with 5-minute command slices a cold Servo build is not
"reasonable time": the vendored source alone is 374 MB, CI needs ~29 minutes
with warm caches, and no prebuilt embeddable library exists. Installing Arch's
`servo` gives the demo browser `servoshell`, not a library we can put our own
UI, tabs, bookmarks and history around. We did **not** measure a cold Servo
build to completion here.

### WebKitGTK 4.1 on Arch

| Piece | Version | Download / installed | Source |
| --- | --- | --- | --- |
| `webkit2gtk-4.1` (GTK3, libsoup3, ABI 4.1) | **2.54.5-1** (updated 2026-12-14) | 38.16 MiB / 138.61 MiB | <https://archlinux.org/packages/extra/x86_64/webkit2gtk-4.1/> |
| `gtk3` | **1:3.24.52-2** | 8.93 MiB / 53.22 MiB | <https://archlinux.org/packages/extra/x86_64/gtk3/> |
| `gtk4` (alternative, with `webkitgtk-6.0`) | 1:4.24.2-1 | not used | <https://archlinux.org/packages/extra/x86_64/gtk4/> |
| Rust crate `webkit2gtk` | **2.0.2** (published 2025-12-16, links `webkit2gtk-4.1`; `gtk` 0.18) - used here; 3.1.0 (2026-12-02, MSRV 1.92) is the newer fork | - | <https://crates.io/crates/webkit2gtk> |
| Rust crate `webkit6` (GTK4) | 0.6.1 (2026-03-11) | not used | <https://crates.io/crates/webkit6> |
| `firefox` fallback | **162.0.1-2** | 88.45 MiB / 308.07 MiB | <https://archlinux.org/packages/extra/x86_64/firefox/> |
| Headless display for the test | `xorg-server-xvfb` 26.1.0-4, `xorg-xwd` 1.0.10-1, `imagemagick` 7.1.2.38-1 | - | <https://archlinux.org/packages/extra/x86_64/xorg-server-xvfb/> |
| Text font for pages and UI | `ttf-liberation` 2.1.5-2 | 1.57 MiB / 4.26 MiB | <https://archlinux.org/packages/extra/x86_64/ttf-liberation/> |

(Package versions are the Arch `extra` versions on 2026-12-19; `arch/packages.x86_64` lists package names, not pinned versions.)

WebKitGTK's `Response` policy decision covers all subresources (since 4.1) and
`ignore()` blocks the transfer, which is what the tracker filter uses:
<https://webkitgtk.org/reference/webkit2gtk/stable/enum.PolicyDecisionType.html>.

### Build cost measured in this environment

Environment: Arch bootstrap `2026.12.01` chroot, `rustc`/`cargo` **1.100.1**
(Arch `rust 1:1.100.1-2`), `webkit2gtk-4.1` 2.54.5-1, `gtk3` 1:3.24.52-2,
QEMU 11.1.4-1, Python 3.14.10-1, 4 vCPU, 15 GiB RAM.

- Rigel Browser crate build (cold, with GTK 3 and WebKitGTK bindings): under
  two minutes on 4 cores; an incremental rebuild of the crate alone takes about
  2 seconds.
- Stripped release binary `build/rigel-browser`: **634,280 bytes** (SHA-256 `a58286bf6bd99556bfd4bc0a7a9c90f1cff3c4b7418aa46c373f64f303c6c01c`) (WebKitGTK
  and GTK are dynamic libraries from the Arch packages; the browser does not
  embed an engine).
- Servo: not built here (blocked, see above). The feature flag fails the build
  with the blocker text instead of silently substituting another engine.

## 2. What was built

### Separate crate and binary

- `browser/` is its own Cargo workspace (`[workspace]` in `browser/Cargo.toml`),
  package `rigel-browser` 0.1.0. It is not part of the root workspace or the
  desktop build.
- `scripts/build_browser.sh` builds it inside the pinned Arch bootstrap chroot
  (same bootstrap and checksum as the ISO build), runs its unit tests and copies
  the binary to `build/rigel-browser`.
- `scripts/arch_iso_inner.sh` installs `build/rigel-browser` as
  `/usr/bin/rigel-browser` in the live image; `scripts/build_arch_iso.sh` builds
  it if missing.
- `arch/packages.x86_64` adds `webkit2gtk-4.1`, `gtk3`, `ttf-liberation`,
  `firefox` (fallback, stays installed) and the headless test tools
  `xorg-server-xvfb`, `imagemagick` (plus `xorg-xwd` as a small manual X dump helper).
- `arch/airootfs/usr/share/applications/rigel-browser.desktop` is the standard
  desktop entry (`Exec=rigel-browser %U`) for the Store/menu. `rigel-browser`
  also runs from the Terminal; `arch/airootfs/home/rigel/README.txt` mentions
  it.

### Features

- Graphite and teal, square corners (GTK CSS, no rounded corners or glass):
  tab bar with `+` and per-tab close, Back / Forward / Reload / Home, address
  and search bar, Go, Bookmark, Bookmarks menu, History menu, Clear History,
  Find, status bar.
- **Address/search bar**: `https://`, `http://` and `file://` URLs load
  directly; host-like input (`example.com`, `localhost:8080`, IPv4) gets
  `https://`; everything else becomes a DuckDuckGo search
  (`https://duckduckgo.com/?q=...`, percent-encoded). Unknown schemes
  (`javascript:`, `data:`, `mailto:`, `ftp:`) are treated as search words and
  never executed from the address bar.
- **Local start page**: embedded HTML/CSS (no external requests), search form
  that only submits when the person presses Search, and plain privacy text.
- **History**: plain tab-separated file
  `~/.local/share/rigel-browser/history.tsv` (`unix_seconds`, URL, title;
  escaped tabs/newlines), mode 600 in a 0700 directory, capped at 2000 entries,
  repeated visits to the same URL update the last line. A real page visit is
  recorded only after a web load finishes. **Clear History** empties the file.
- **Bookmarks**: `bookmarks.tsv` in the same directory (URL, title), add,
  update, remove, toggle; Bookmarks menu lists them and opens them in the
  current tab.
- **Find in page**: Ctrl+F or Find opens a find bar with Next / Previous /
  Close and match status, using WebKit's find controller (case-insensitive,
  wrap around, up to 1000 matches).
- **Downloads**: WebKit `download-started` saves to `~/Downloads` (or
  `RIGEL_BROWSER_DOWNLOAD_DIR`) with a sanitised name and a `-1`, `-2` ... suffix
  so existing files are never overwritten; status bar and log lines on finish
  or failure.
- **Tabs**: each tab is its own `WebView` in a `GtkStack`; Ctrl+T new tab,
  Ctrl+W close, Ctrl+L address bar, Ctrl+R reload, F3 next find match, Escape
  closes the find bar. `target=_blank` popups open in a new tab.
- **Error handling**: a failed load shows a plain local error page (not a
  hang); while Rigel networking is off, web navigations (typed or clicked) are
  stopped before any request and show the local **"Network is off"** page with
  the typed address kept in the bar for a retry after `rigel-net on`.

### Privacy by default

- No network request at startup or while idle: the start page is local, and a
  page only loads when the person submits an address/search or follows a link.
- No telemetry, no accounts, no crash reporter, no updater, no background
  requests. The browser writes plain state lines to stdout only (ready, loaded
  URL/title, offline, blocked tracker URL, bookmark added/removed, history
  cleared, download path/failure). In log lines the URL is cut at `?`/`#`, so
  search words and page parameters (for example DuckDuckGo `?q=...`) do not
  reach stdout; page text is never logged. The local history file still keeps
  the full URL as typed or visited.
- Ephemeral WebKit session (`WebsiteDataManager::new_ephemeral()`): cookies,
  cache and site data stay in memory and are gone when the browser exits.
  History and bookmarks are our own plain local files.
- User agent: `Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML,
  like Gecko) Version/18.0 Safari/605.1.15 RigelBrowser/0.1`.
- **Tracker blocking**: a `Response` policy decision blocks a request only when
  the host is on a small built-in list of tracker/ad hosts
  (`google-analytics.com`, `doubleclick.net`, `googletagmanager.com`,
  `connect.facebook.net`, `hotjar.com`, `mixpanel.com`, `segment.io`,
  `criteo.com`, `taboola.com`, `outbrain.com`, `adnxs.com`, `clarity.ms`, ...)
  and the request is third-party: a different registrable site than the open
  page (common two-label suffixes such as `co.uk` handled). On local pages,
  which have no site of their own, listed hosts are blocked too. Same-site
  resources, normal CDNs and non-http(s) requests are never blocked.
- **Rigel network stays off**: the browser reads `rigel-net status` (the same
  helper as the desktop NET OFF / NET ON badge) and falls back to
  `/sys/class/net` + `/proc/net/route` when `rigel-net` is absent. While it is
  OFF, no web request is made and a plain local page says so.

### Servo backend behind a feature flag

`browser/Cargo.toml` has `servo-backend = []` (not default) and
`browser/build.rs` stops any build that enables it with:

> Rigel Browser: the `servo-backend` feature is blocked and not buildable yet.
> Servo 0.9.0 has no prebuilt embeddable library, Arch only packages the
> servoshell demo (`servo`), and a cold Servo build takes hours on 4 cores. See
> docs/ROUND-BROWSER.md. Build with the default WebKitGTK backend instead.

Verified: `cargo build --release --no-default-features --features servo-backend`
exits 101 with that message. No fake Servo code is present.

## 3. Tests and verification

### Unit tests (32 passed)

Command: `scripts/build_browser.sh` (runs `cargo test --release` inside the Arch
bootstrap chroot). Result: **32 passed, 0 failed**.

- `url::tests` (9): empty/control input, plain domain -> `https://`, explicit
  schemes, localhost/IPv4/IPv6 hosts, DuckDuckGo search with encoding, words
  and unknown schemes become searches, bad host heuristic inputs, URL kind
  helpers.
- `storage::tests` (9): plain history file format and escaping, repeated-visit
  update, 2000-entry cap, Clear History empties the file, malformed lines
  skipped, bookmark add/toggle/remove/reload, 0600/0700 permissions, field
  escaping roundtrip.
- `tracker::tests` (8): host parsing, listed third-party trackers blocked,
  first-party and normal CDN requests allowed, same-site tracker-named hosts
  not blocked, subdomain and `co.uk` site keys, suffix match is not a partial
  label match, local/non-http requests, case and port do not bypass the list.
- `net::tests` (2): `rigel-net status` parsing, sysfs/default-route fallback.
- `app::tests` (5): download filename sanitising, unique download path,
  user-agent content, title truncation, error page HTML escaping.

### Existing suites

- The desktop, kernel, Alpine 0.16 and own-kernel sources are **not changed**
  by this branch (only `customize_airootfs.sh` chmods `/usr/bin/rigel-browser`
  and the Arch package list/ISO scripts changed). The Arch ISO acceptance test
  (`scripts/arch_test.sh`) is rerun on the new ISO below. The Alpine 0.16,
  own-kernel and desktop host suites were not rerun in this round because their
  toolchains (Alpine image build, pinned nightly) were not set up in this
  environment; see the honest limits.

### QEMU check in the Arch live ISO

Command: `python3 tests/browser_qemu_test.py` (needs `qemu-system-x86_64` on
`PATH`; in this VM it was run inside the Arch bootstrap chroot, which carried
the test QEMU; `scripts/browser_test.sh` wraps the same command and builds the
ISO if it is missing).
SeaBIOS boot of the real `build/rigel-arch.iso`, QEMU user networking, network
OFF at boot.

Result: **PASS - 16/16 checks, 105.2 s** (log `build/browser_qemu.log`). Covered:

- `/usr/bin/rigel-browser` exists and `--version` prints `Rigel Browser 0.1.0
  (WebKitGTK 4.1 engine; Servo backend planned)`; `webkit2gtk-4.1` 2.54.5-1,
  `gtk3` 1:3.24.52-2 and `firefox` 162.0.1-2 are installed; `rigel-browser` is
  not a pacman package and the separate `rigel-desktop` binary is still
  installed; `/usr/share/applications/rigel-browser.desktop` has
  `Exec=rigel-browser` and `Name=Rigel Browser`.
- Starting the browser from a Terminal with no display server prints a plain
  message and exits with code 3.
- Network OFF at boot: `rigel-browser --net-status` says `NET OFF`; after 6 s
  the browser shows the local "Network is off" page for `https://example.com`
  with no request sent, writes no history entry, and the link stays down.
- `rigel-net on` gets a real DHCP lease (one IPv4 address) and
  `rigel-browser --net-status` reports `NET ON`.
- Network ON: the browser opens `https://example.com` as user `rigel` under
  Xvfb, logs `title=Example Domain`, the local plain history file (mode 600)
  has the visit with URL and title, and the screenshot of the X display is
  copied back (1280x800, 66,069 bytes) to `build/rigel-browser.png`.
- `rigel-net off` brings networking down again and `rigel-browser --net-status`
  says `NET OFF`.

### Interactive UI check (host chroot, Xvfb + xdotool)

On the host Arch chroot (same WebKitGTK 4.1 and the same `build/rigel-browser`
binary as the ISO) the window was driven with real X11 mouse clicks and keys
under Xvfb 1280x800 and the result was viewed:

- `rigel-browser --url https://example.com` logs `RIGEL_BROWSER_LOADED
  url=https://example.com/ title=Example Domain`.
- Click Bookmark: `bookmarks.tsv` gets `https://example.com/  Example Domain`
  and the log says `RIGEL_BROWSER_BOOKMARK added url=https://example.com/`; the
  Bookmarks popover shows the entry and the tab bar shows the tab.
- Click Home: the local start page loads (`url=rigel://home title=Rigel Browser
  - Start`), no panic (this click exposed and fixed a state-borrow bug).
- Ctrl+F, type "Private", Enter: the find bar appears, the page highlights the
  match and the label says "Match 1"; Escape closes the find bar.
- Ctrl+T opens a second home tab, Ctrl+W closes it.
- Click Clear History: `history.tsv` becomes 0 bytes and the status bar says
  "History cleared. The local history file is empty."

Not exercised this way: downloads, tracker blocking on a live page, the
load-failure page, new-window popups and the address-bar search fallback in the
GUI (URL parsing/search is unit tested).

### Existing Arch ISO test

Command: `python3 tests/arch_qemu_test.py` on the same new
`build/rigel-arch.iso`. Result: **PASS - 86 checks across BIOS and UEFI (43/43
under SeaBIOS in 142.8 s, 43/43 under UEFI/OVMF in 147.2 s)**, exit 0. This is
the full existing 0.18 suite: boot, desktop, setup wizard offline and online
agent paths, real npm-installed Claude Code and Codex binaries, Terminal keys,
second session, and the `rigel-net` toggle. The browser did not break any of
it. The older own-kernel and Alpine-image suites were not run here (their
toolchains were not set up in this environment).

### Screenshot

Committed: `docs/assets/rigel-browser.png` - copied from the
`build/rigel-browser.png` screenshot taken inside the QEMU guest (Xvfb 1280x800
display of the real Rigel Browser window after loading `https://example.com`
over the network turned on with `rigel-net on`). Viewed during this round: the
graphite/teal square chrome, the tab title "Example Domain", the address
`https://example.com/`, the real page text ("This domain is for use in
documentation examples...") and the status bar "Done." are visible.

### Build outputs

- Arch live ISO: `build/rigel-arch.iso`, **944,058,368 bytes** (900 MiB),
  SHA-256 `abd2f893e1639fdc42eae9060b7be06c117a2d727daba39709a34e4f66cb6d00`.
- `rigel-browser` binary in the ISO: 634,280 bytes, SHA-256
  `a58286bf6bd99556bfd4bc0a7a9c90f1cff3c4b7418aa46c373f64f303c6c01c`.
- Committed screenshot `docs/assets/rigel-browser.png`: 66,069 bytes, SHA-256
  `5f1ea4dc8638fa667bb6eb13d9f10db12156b753f4d428e179434f03013ddd7c`.

## 4. Honest limits and unverified items

- **Engine is WebKitGTK 4.1, not Servo.** Servo is blocked (no prebuilt
  embeddable library, Arch only ships the servoshell demo, cold build takes
  hours). The Servo backend has no code yet; the flag only refuses to build.
- **Display server needed.** The Rigel 0.18 live desktop draws straight to the
  framebuffer and has no X11 or Wayland display. On that desktop the browser
  cannot show a window; launched from the Terminal it prints a plain message
  (tested) and exits with code 3. The browser window was verified in QEMU under
  Xvfb (1280x800), with the same real engine and TLS, not yet on a real Rigel
  X11/Wayland session because 0.18 has none.
- **No Store app yet in 0.18.** The launcher is a standard desktop entry
  (`/usr/share/applications/rigel-browser.desktop`) plus the Terminal command.
  There is no Store UI entry to click in the framebuffer desktop yet.
- **Not tested in QEMU:** the automated ISO test does not click the UI.
  Clicking Bookmark, Home, Find in page, Ctrl+T/Ctrl+W, Clear History and the
  Bookmarks popover were exercised separately on the host Arch chroot under
  Xvfb with xdotool (see above), not inside QEMU. Still not exercised anywhere
  in the GUI: downloads, tracker blocking against a live page with real
  third-party trackers, the load-failure error page, new-window popups, the
  History popover list and address-bar search submission in the GUI (its URL
  logic is unit tested).
- **Sites that fail or are limited:** WebKitGTK renders most modern sites, but
  it is not Chrome or Firefox. Sites that require Chrome/Firefox-specific
  features, DRM (Widevine), passkeys/WebAuthn hardware, browser extensions or
  media codecs may fail; GStreamer plugins are not added to the ISO, so audio
  and video playback is likely to fail. Only `https://example.com` and the two
  local pages (start page, Network is off) were viewed in this round. Firefox
  162.0.1 is installed as the fallback for sites that fail.
- **Ephemeral by design.** Cookies, logins and site storage are lost when the
  browser exits; history and bookmarks are plain unencrypted files (mode 600)
  readable by user `rigel`. There is no password manager, sync, DoH, proxy/VPN
  setting, per-site permissions UI or private-window toggle.
- **Tracker list is small** (28 host suffixes) and third-party only; it is not
  a general ad blocker and can be bypassed by first-party or unlisted hosts.
- **QEMU only.** No physical laptop, GPU acceleration or real desktop session
  was tested. Software rendering under Xvfb was used; WebKit sandbox behaviour
  as the non-root live user was exercised in QEMU (see results) but not on
  real hardware.
- **ISO build cost with the browser packages:** with Firefox and WebKitGTK the
  xz squashfs step takes roughly half an hour on 4 cores in this VM (rootfs
  about 2.4 GB before compression).
