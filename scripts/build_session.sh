#!/usr/bin/env bash
# Build the Rigel display session shell (crate linux/session/, binary
# rigel-shell) inside the pinned Arch bootstrap chroot, then copy the binary
# to build/rigel-shell.
#
# rigel-shell provides the Wayland top bar, launcher menu, toasts, lock screen
# and the toplevel window host for the Rigel apps (Terminal, Files, Edit,
# Store, Setup wizard, Installer). It links GTK 3, gtk-layer-shell and
# gtk-session-lock from Arch extra.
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

if [[ ! -f "$BOOTSTRAP_TAR" ]]; then
    echo "==> Downloading Arch Linux bootstrap $ARCH_BOOTSTRAP_VERSION"
    curl -fL --retry 3 -o "$BOOTSTRAP_TAR.part" "$ARCH_BOOTSTRAP_URL"
    mv -f "$BOOTSTRAP_TAR.part" "$BOOTSTRAP_TAR"
fi
echo "==> Verifying Arch bootstrap SHA-256"
echo "$ARCH_BOOTSTRAP_SHA256  $BOOTSTRAP_TAR" | sha256sum -c -

if [[ ! -x "$BOOTSTRAP_ROOT/usr/bin/pacman" ]]; then
    echo "==> Extracting Arch bootstrap"
    rm -rf "$BOOTSTRAP_DIR"
    mkdir -p "$BOOTSTRAP_DIR"
    unshare -Urpf bash -c 'tar --zstd --no-same-owner -xpf "$1" -C "$2"' _ "$BOOTSTRAP_TAR" "$BOOTSTRAP_DIR"
fi

printf 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\nServer = https://fastly.mirror.pkgbuild.com/$repo/os/$arch\n' \
    > "$BOOTSTRAP_ROOT/etc/pacman.d/mirrorlist"
sed -E -i '/^[[:space:]]*CheckSpace[[:space:]]*$/d; /^[[:space:]]*#?[[:space:]]*DownloadUser[[:space:]]*=/d' \
    "$BOOTSTRAP_ROOT/etc/pacman.conf" || true

cat > "$ROOT/build/tmp/session_inner.sh" <<'INNER'
#!/usr/bin/env bash
# Runs inside the Arch bootstrap chroot (fake root in a user namespace).
set -euo pipefail
export HOME=/root
export CARGO_HOME=/root/.cargo
export TMPDIR=/mnt/rigel/build/tmp
cd /mnt/rigel/linux/session

if ! command -v cargo >/dev/null 2>&1 \
    || ! pacman -Q rust pkgconf gtk3 gtk-layer-shell gtk-session-lock >/dev/null 2>&1; then
    echo "==> Installing Rust, GTK 3, gtk-layer-shell and gtk-session-lock build packages"
    pacman-key --init >/dev/null 2>&1 || true
    pacman-key --populate archlinux >/dev/null 2>&1 || true
    pacman -Sy --noconfirm
    pacman -S --noconfirm --needed rust pkgconf gtk3 gtk-layer-shell gtk-session-lock
fi

echo "==> Building Rigel session shell (release)"
cargo build --release
INNER
chmod 755 "$ROOT/build/tmp/session_inner.sh"

echo "==> Building Rigel session shell inside the Arch bootstrap"
unshare -Urmpf bash -euo pipefail -c '
R="$1"; ROOT="$2"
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
    TMPDIR=/mnt/rigel/build/tmp /bin/bash /mnt/rigel/build/tmp/session_inner.sh
' _ "$BOOTSTRAP_ROOT" "$ROOT"

BIN="$ROOT/linux/session/target/release/rigel-shell"
if [[ ! -x "$BIN" ]]; then
    echo "ERROR: $BIN was not produced" >&2
    exit 1
fi
install -m 0755 "$BIN" "$ROOT/build/rigel-shell"
echo "Built build/rigel-shell ($(wc -c < "$ROOT/build/rigel-shell") bytes)"
sha256sum "$ROOT/build/rigel-shell"
if command -v file >/dev/null 2>&1; then
    file "$ROOT/build/rigel-shell"
fi
