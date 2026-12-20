#!/usr/bin/env bash
# Build the Rigel 0.22 "Laptop Hardware Pass" live ISO: build/rigel-arch.iso.
#
# The profile in arch/ is a standard archiso profile (bios.syslinux +
# uefi.systemd-boot). On a normal Arch Linux host with root you can run:
#     sudo mkarchiso -v -w work -o out arch
#
# This cloud VM is an unprivileged user namespace with no loop devices, so
# mkarchiso cannot mount loop images as real root. This script therefore:
#   1. downloads and SHA-256 verifies the pinned Arch Linux bootstrap rootfs
#      (archlinux-bootstrap-2026.12.01-x86_64);
#   2. enters it through `unshare` as fake root with a private mount namespace;
#   3. installs the real `archiso` package (and edk2-ovmf for the tests) with
#      pacman inside the bootstrap;
#   4. runs the real mkarchiso in the bootstrap with a small mount wrapper so
#      pacstrap/arch-chroot use bind mounts instead of sysfs/devtmpfs mounts;
#   5. copies the ISO to build/rigel-arch.iso and OVMF firmware to
#      build/arch-tools/ovmf/ for the QEMU UEFI test.
#
# No loop devices and no root privileges on the host are needed.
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
OVMF_DIR="$ROOT/build/arch-tools/ovmf"

mkdir -p "$DL_DIR" "$BOOTSTRAP_DIR" "$OVMF_DIR"

# 1. Pinned Arch bootstrap tarball.
if [[ ! -f "$BOOTSTRAP_TAR" ]]; then
    echo "==> Downloading Arch Linux bootstrap $ARCH_BOOTSTRAP_VERSION"
    curl -fL --retry 3 -o "$BOOTSTRAP_TAR.part" "$ARCH_BOOTSTRAP_URL"
    mv -f "$BOOTSTRAP_TAR.part" "$BOOTSTRAP_TAR"
fi
echo "==> Verifying Arch bootstrap SHA-256"
echo "$ARCH_BOOTSTRAP_SHA256  $BOOTSTRAP_TAR" | sha256sum -c -

# 2. Extract once (inside a user namespace so fake root can preserve the
# bootstrap's restrictive directory modes).
if [[ ! -x "$BOOTSTRAP_ROOT/usr/bin/pacman" ]]; then
    echo "==> Extracting Arch bootstrap"
    rm -rf "$BOOTSTRAP_DIR"
    mkdir -p "$BOOTSTRAP_DIR"
    # --no-same-owner keeps extraction working in single-uid user namespaces,
    # where tar cannot chown to the archive's other numeric uids.
    unshare -Urpf bash -c 'tar --zstd --no-same-owner -xpf "$1" -C "$2"' _ "$BOOTSTRAP_TAR" "$BOOTSTRAP_DIR"
fi

# Write the helper mount wrapper used only inside the bootstrap. pacstrap and
# arch-chroot normally mount fresh sysfs/devtmpfs, which a user namespace is
# not allowed to do; recursive binds of the host /sys and /dev work.
write_helpers() {
    local r="$1"
    mkdir -p "$r/usr/local/bin"
    cat >"$r/usr/local/bin/mount" <<'MOUNT_WRAPPER'
#!/usr/bin/env bash
# User-namespace mount compatibility shim for arch-install-scripts.
set -u
all=" $* "
if [[ "$all" == *" sysfs "* ]]; then
    for a in "$@"; do
        case "$a" in
            */sys) mkdir -p "$a"; exec /usr/bin/mount --rbind /sys "$a" ;;
        esac
    done
    exit 0
fi
if [[ "$all" == *" devtmpfs "* ]]; then
    for a in "$@"; do
        case "$a" in
            */dev) mkdir -p "$a"; exec /usr/bin/mount --rbind /dev "$a" ;;
        esac
    done
    exit 0
fi
if [[ "$all" == *" devpts "* || "$all" == *" shm "* || "$all" == *" efivarfs "* ]]; then
    # Already present through the recursive /dev bind.
    exit 0
fi
exec /usr/bin/mount "$@"
MOUNT_WRAPPER
    cat >"$r/usr/local/bin/umount" <<'UMOUNT_WRAPPER'
#!/usr/bin/env bash
# Private mount namespace: recursively/lazily unmount rbind mounts and never
# fail teardown. Without -R, a recursive bind of /sys or /dev stays busy.
for a in "$@"; do
    case "$a" in
        -*) continue ;;
        *) /usr/bin/umount -R "$a" 2>/dev/null || /usr/bin/umount -l "$a" 2>/dev/null || true ;;
    esac
done
exit 0
UMOUNT_WRAPPER
    chmod 755 "$r/usr/local/bin/mount" "$r/usr/local/bin/umount"
}

# 3+4. Prepare bootstrap if needed, then run mkarchiso in a private user and
# mount namespace.
INNER="$ROOT/scripts/arch_iso_inner.sh"
chmod 755 "$INNER"

# Mount/umount shims must exist before pacstrap/arch-chroot run.
write_helpers "$BOOTSTRAP_ROOT"

if [[ ! -x "$BOOTSTRAP_ROOT/usr/bin/mkarchiso" ]]; then
    echo "==> Installing archiso and edk2-ovmf in the Arch bootstrap"
    unshare -Urmpf bash -euo pipefail -c '
    set -euo pipefail
    R="$1"
    mkdir -p "$R/proc" "$R/dev" "$R/sys" "$R/run" "$R/tmp"
    mount -t proc proc "$R/proc"
    mount --rbind /dev "$R/dev"
    mount --rbind /sys "$R/sys"
    mount --bind /run "$R/run"
    mount -t tmpfs tmpfs "$R/tmp"
    cp /etc/resolv.conf "$R/etc/resolv.conf"
    printf "Server = https://geo.mirror.pkgbuild.com/\$repo/os/\$arch\nServer = https://fastly.mirror.pkgbuild.com/\$repo/os/\$arch\n" > "$R/etc/pacman.d/mirrorlist"
    sed -E -i "/^[[:space:]]*CheckSpace[[:space:]]*$/d; /^[[:space:]]*#?[[:space:]]*DownloadUser[[:space:]]*=/d" "$R/etc/pacman.conf" || true
    chroot "$R" /bin/bash -c "pacman-key --init >/dev/null 2>&1 || true; pacman-key --populate archlinux >/dev/null 2>&1 || true; pacman -Sy --noconfirm && pacman -S --noconfirm --needed archiso edk2-ovmf"
    ' _ "$BOOTSTRAP_ROOT"
fi

# Publish OVMF firmware for the QEMU UEFI test (not committed; build/ only).
if [[ -f "$BOOTSTRAP_ROOT/usr/share/edk2/x64/OVMF_CODE.4m.fd" ]]; then
    cp -f "$BOOTSTRAP_ROOT/usr/share/edk2/x64/OVMF_CODE.4m.fd" "$OVMF_DIR/OVMF_CODE.fd"
    cp -f "$BOOTSTRAP_ROOT/usr/share/edk2/x64/OVMF_VARS.4m.fd" "$OVMF_DIR/OVMF_VARS.fd"
fi

# Keep the pacman sync database in the live image. Upstream mkarchiso deletes
# /var/lib/pacman/sync during cleanup; pacman -Q then warns on every query
# because core/extra database files are missing. The local database is
# already populated, so keeping the sync files gives a quiet working pacman.
if grep -q 'find "${pacstrap_dir}/var/lib/pacman/sync" -delete' "$BOOTSTRAP_ROOT/usr/bin/mkarchiso"; then
    sed -i 's|^    \[\[ -d "${pacstrap_dir}/var/lib/pacman/sync" \]\] && _unshare find "${pacstrap_dir}/var/lib/pacman/sync" -delete|    # Rigel: keep the pacman sync database in the live image.|' "$BOOTSTRAP_ROOT/usr/bin/mkarchiso"
fi

# Desktop binary must exist before running mkarchiso.
if [[ ! -f "$ROOT/build/rigel-desktop" ]]; then
    echo "==> Building Rigel desktop (static musl)"
    "$ROOT/scripts/build_desktop.sh"
fi

# Rigel Browser binary must exist before running mkarchiso (WebKitGTK 4.1).
if [[ ! -f "$ROOT/build/rigel-browser" ]]; then
    echo "==> Building Rigel Browser (Arch bootstrap chroot, WebKitGTK 4.1)"
    "$ROOT/scripts/build_browser.sh"
fi

# Rigel session shell (GTK 3 + gtk-layer-shell + gtk-session-lock).
if [[ ! -f "$ROOT/build/rigel-shell" ]]; then
    echo "==> Building Rigel session shell (Arch bootstrap chroot)"
    "$ROOT/scripts/build_session.sh"
fi

echo "==> Building Rigel 0.23 Arch ISO with mkarchiso inside the bootstrap"
unshare -Urmpf bash -euo pipefail -c '
set -euo pipefail
ROOT="$1"
R="$ROOT/build/arch-bootstrap/root.x86_64"
inner="/mnt/rigel/scripts/arch_iso_inner.sh"
mkdir -p "$R/proc" "$R/dev" "$R/sys" "$R/run" "$R/tmp" "$R/mnt/rigel"
mount -t proc proc "$R/proc"
mount --rbind /dev "$R/dev"
mount --rbind /sys "$R/sys"
mount --bind /run "$R/run"
mount -t tmpfs tmpfs "$R/tmp"
mount --bind "$ROOT" "$R/mnt/rigel"
cp /etc/resolv.conf "$R/etc/resolv.conf"
export PATH="/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
chroot "$R" /usr/bin/env PATH="/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" bash "$inner" /mnt/rigel
' _ "$ROOT"

SRC_ISO="$ROOT/build/arch-out/rigel-arch-0.22-x86_64.iso"
if [[ ! -f "$SRC_ISO" ]]; then
    SRC_ISO="$(find "$ROOT/build/arch-out" -maxdepth 1 -name '*.iso' -print -quit)"
fi
if [[ -z "${SRC_ISO:-}" || ! -f "$SRC_ISO" ]]; then
    echo "ERROR: ISO was not produced" >&2
    exit 1
fi
cp -f "$SRC_ISO" "$ROOT/build/rigel-arch.iso"
echo "==> Built build/rigel-arch.iso ($(wc -c <"$ROOT/build/rigel-arch.iso") bytes)"
sha256sum "$ROOT/build/rigel-arch.iso"
