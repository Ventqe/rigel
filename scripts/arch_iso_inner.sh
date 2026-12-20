#!/usr/bin/env bash
# Runs inside the Arch Linux bootstrap chroot (as fake root in a user
# namespace). Prepares a build copy of the archiso profile and runs mkarchiso.
set -euo pipefail

REPO="${1:-/mnt/rigel}"
BUILD="$REPO/build"
PROFILE="$BUILD/arch-profile"
WORK="$BUILD/arch-work"
OUT="$BUILD/arch-out"

export PATH="/usr/local/bin:$PATH"

if [[ ! -f "$REPO/build/rigel-desktop" ]]; then
    echo "ERROR: build/rigel-desktop is missing; run scripts/build_desktop.sh first" >&2
    exit 1
fi
if [[ ! -f "$REPO/build/rigel-browser" ]]; then
    echo "ERROR: build/rigel-browser is missing; run scripts/build_browser.sh first" >&2
    exit 1
fi
if [[ ! -f "$REPO/build/rigel-shell" ]]; then
    echo "ERROR: build/rigel-shell is missing; run scripts/build_session.sh first" >&2
    exit 1
fi
if [[ ! -x /usr/bin/mkarchiso ]]; then
    echo "ERROR: mkarchiso is not installed in the bootstrap rootfs" >&2
    exit 1
fi

rm -rf "$PROFILE" "$WORK" "$OUT"
mkdir -p "$PROFILE" "$OUT"
cp -a "$REPO/arch/." "$PROFILE/"

# Add the freshly built static desktop to the live rootfs.
install -d -m 0755 "$PROFILE/airootfs/usr/bin"
install -m 0755 "$REPO/build/rigel-desktop" "$PROFILE/airootfs/usr/bin/rigel-desktop"
# Add the Rigel Browser binary (WebKitGTK 4.1 engine). It is a separate binary
# so the desktop build and the desktop binary stay independent.
install -m 0755 "$REPO/build/rigel-browser" "$PROFILE/airootfs/usr/bin/rigel-browser"
# Add the Rigel session shell (Wayland top bar, launcher, toasts, lock screen
# and the toplevel window host for the Rigel apps).
install -m 0755 "$REPO/build/rigel-shell" "$PROFILE/airootfs/usr/bin/rigel-shell"

# Add the live pacman config to the rootfs; customize_airootfs.sh installs it
# over the pacman package default (a file in airootfs would conflict).
install -d -m 0755 "$PROFILE/airootfs/usr/share/rigel"
install -m 0644 "$PROFILE/pacman.conf" "$PROFILE/airootfs/usr/share/rigel/pacman.conf"

# Optional pre-staged npm cache (not committed; build/ only). When present,
# rigel-setup-apply installs profile tools and agents with npm --offline from
# a local copy of this cache. Without it, the wizard installs online after the
# user turns networking on.
if [[ -d "$REPO/build/rigel-npm-cache" ]]; then
    CACHE_DST="$PROFILE/airootfs/usr/share/rigel/npm-cache"
    rm -rf "$CACHE_DST"
    install -d -m 0755 "$CACHE_DST"
    cp -R "$REPO/build/rigel-npm-cache/." "$CACHE_DST/"
    # Live user rigel only needs read access; npm copies the cache to ~/.cache.
    chmod -R a+rX,go-w "$CACHE_DST" 2>/dev/null || true
    echo "==> Included pre-staged npm cache ($(du -sh "$CACHE_DST" 2>/dev/null | awk '{print $1}'))"
fi

# The cloud build runs in a user namespace (one mapped uid) and on a root
# filesystem that is not a mountpoint. Strip options that need a real root
# mountpoint / chown to the package download user. The live image keeps the
# unmodified standard arch/pacman.conf from airootfs/etc/pacman.conf.
sed -E -i '/^[[:space:]]*CheckSpace[[:space:]]*$/d; /^[[:space:]]*#?[[:space:]]*DownloadUser[[:space:]]*=/d' \
    "$PROFILE/pacman.conf"
# The live mirrorlist is part of airootfs; make sure pacstrap can use it.
if [[ ! -s "$PROFILE/airootfs/usr/share/rigel/mirrorlist" ]]; then
    echo "ERROR: profile airootfs/usr/share/rigel/mirrorlist is missing" >&2
    exit 1
fi

echo "==> Running archiso mkarchiso ($(mkarchiso -h 2>&1 | head -1 || true))"
mkarchiso -v -w "$WORK" -o "$OUT" "$PROFILE"

ISO="$OUT/rigel-arch-0.23-x86_64.iso"
if [[ ! -f "$ISO" ]]; then
    ISO="$(find "$OUT" -maxdepth 1 -name '*.iso' -print -quit)"
fi
if [[ -z "$ISO" || ! -f "$ISO" ]]; then
    echo "ERROR: mkarchiso did not produce an ISO in $OUT" >&2
    exit 1
fi
echo "==> Built $(basename "$ISO") ($(wc -c <"$ISO") bytes)"
