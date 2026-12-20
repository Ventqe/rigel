#!/usr/bin/env bash
# Build Rigel Browser (crate `browser/`, binary `rigel-browser`) on Arch Linux
# inside the pinned Arch bootstrap chroot, then copy the binary to
# build/rigel-browser. Also runs the browser unit tests.
#
# The default engine is WebKitGTK 4.1 (crates `webkit2gtk` 2.x + `gtk` 0.18),
# because Arch packages `webkit2gtk-4.1` and `gtk3` in `extra`, so the build
# takes seconds. The Servo backend stays behind the `servo-backend` feature
# flag and is blocked for now; see docs/ROUND-BROWSER.md for the evidence.
#
# Requirements: Linux x86_64 with user namespaces (`unshare -Urmpf` works),
# curl, zstd, tar, and internet access for the first build.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$PATH"

ARCH_BOOTSTRAP_VERSION="2026.12.01"
ARCH_BOOTSTRAP_URL="https://geo.mirror.pkgbuild.com/iso/latest/archlinux-bootstrap-${ARCH_BOOTSTRAP_VERSION}-x86_64.tar.zst"
ARCH_BOOTSTRAP_SHA256="9aae9261f3cbbbec396f73ca0173834f0f451e33679ad753f1a80a0dec7eeb0c"
DL_DIR="$ROOT/build/arch-dl"
BOOTSTRAP_TAR="$DL_DIR/archlinux-bootstrap-${ARCH_BOOTSTRAP_VERSION}-x86_64.tar.zst"
BOOTSTRAP_DIR="$ROOT/build/arch-bootstrap"
BOOTSTRAP_ROOT="$BOOTSTRAP_DIR/root.x86_64"

mkdir -p "$DL_DIR" "$BOOTSTRAP_DIR" "$ROOT/build/tmp"

# 1. Pinned Arch bootstrap (shared with scripts/build_arch_iso.sh).
if [[ ! -f "$BOOTSTRAP_TAR" ]]; then
    echo "==> Downloading Arch Linux bootstrap $ARCH_BOOTSTRAP_VERSION"
    curl -fL --retry 3 -o "$BOOTSTRAP_TAR.part" "$ARCH_BOOTSTRAP_URL"
    mv -f "$BOOTSTRAP_TAR.part" "$BOOTSTRAP_TAR"
fi
echo "==> Verifying Arch bootstrap SHA-256"
echo "$ARCH_BOOTSTRAP_SHA256  $BOOTSTRAP_TAR" | sha256sum -c -

# 2. Extract once inside a user namespace (the tarball has root-owned modes).
if [[ ! -x "$BOOTSTRAP_ROOT/usr/bin/pacman" ]]; then
    echo "==> Extracting Arch bootstrap"
    rm -rf "$BOOTSTRAP_DIR"
    mkdir -p "$BOOTSTRAP_DIR"
    unshare -Urpf bash -c 'tar --zstd --numeric-owner -xpf "$1" -C "$2" || true' _ "$BOOTSTRAP_TAR" "$BOOTSTRAP_DIR"
    if [[ ! -x "$BOOTSTRAP_ROOT/usr/bin/pacman" ]]; then
        echo "ERROR: Arch bootstrap extraction did not produce pacman" >&2
        exit 1
    fi
fi

# Mirror and pacman settings for the unprivileged user-namespace build.
printf 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\nServer = https://fastly.mirror.pkgbuild.com/$repo/os/$arch\n' \
    > "$BOOTSTRAP_ROOT/etc/pacman.d/mirrorlist"
sed -E -i '/^[[:space:]]*CheckSpace[[:space:]]*$/d; /^[[:space:]]*#?[[:space:]]*DownloadUser[[:space:]]*=/d' \
    "$BOOTSTRAP_ROOT/etc/pacman.conf" || true

cat > "$ROOT/build/tmp/browser_inner.sh" <<'INNER'
#!/usr/bin/env bash
# Runs inside the Arch bootstrap chroot (fake root in a user namespace).
set -euo pipefail
export HOME=/root
export CARGO_HOME=/root/.cargo
export TMPDIR=/mnt/rigel/build/tmp
cd /mnt/rigel/browser

if ! command -v cargo >/dev/null 2>&1 \
    || ! pacman -Q rust webkit2gtk-4.1 gtk3 base-devel >/dev/null 2>&1; then
    echo "==> Installing Rust, WebKitGTK 4.1 and GTK 3 build packages in the Arch bootstrap"
    pacman-key --init >/dev/null 2>&1 || true
    pacman-key --populate archlinux >/dev/null 2>&1 || true
    pacman -Sy --noconfirm
    pacman -S --noconfirm --needed base-devel rust pkgconf webkit2gtk-4.1 gtk3
fi

echo "==> Building Rigel Browser (release, WebKitGTK 4.1 backend)"
cargo build --release
echo "==> Running Rigel Browser unit tests"
cargo test --release
INNER
chmod 755 "$ROOT/build/tmp/browser_inner.sh"

run_in_chroot() {
    unshare -Urmpf bash -euo pipefail -c '
    R="$1"; ROOT="$2"; shift 2
    mkdir -p "$R/proc" "$R/dev" "$R/sys" "$R/run" "$R/tmp" "$R/mnt/rigel"
    mount -t proc proc "$R/proc"
    mount --rbind /dev "$R/dev"
    mount --rbind /sys "$R/sys"
    mount --bind /run "$R/run"
    mount -t tmpfs tmpfs "$R/tmp"
    mount --bind "$ROOT" "$R/mnt/rigel"
    cp /etc/resolv.conf "$R/etc/resolv.conf"
    chroot "$R" /usr/bin/env -i HOME=/root TERM=dumb \
        PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin \
        TMPDIR=/mnt/rigel/build/tmp "$@"
    ' _ "$BOOTSTRAP_ROOT" "$ROOT" "$@"
}

echo "==> Building Rigel Browser inside the Arch bootstrap"
run_in_chroot /bin/bash /mnt/rigel/build/tmp/browser_inner.sh

BIN="$ROOT/browser/target/release/rigel-browser"
if [[ ! -x "$BIN" ]]; then
    echo "ERROR: $BIN was not produced" >&2
    exit 1
fi
install -m 0755 "$BIN" "$ROOT/build/rigel-browser"
echo "Built build/rigel-browser ($(wc -c < "$ROOT/build/rigel-browser") bytes)"
sha256sum "$ROOT/build/rigel-browser"
if command -v file >/dev/null 2>&1; then
    file "$ROOT/build/rigel-browser"
fi
