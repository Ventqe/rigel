#!/usr/bin/env bash
# Build and test the Rigel 0.16 "Linux Light" image in headless QEMU.
#
# Usage:
#   scripts/linux_test.sh                 # build desktop + Linux image, then test
#   RIGEL_SKIP_BUILD=1 scripts/linux_test.sh   # reuse existing build artifacts
#
# The test boots the Alpine Linux kernel + ext4 rootfs twice:
#   1. rigel.selftest=1  -> rigel-desktop --selftest (pty shell, Files, Edit)
#   2. normal boot       -> framebuffer desktop, serial shell commands and a
#                           QEMU screendump saved to build/rigel-linux-desktop.png
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT" || exit 1

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$PATH"

if [[ "${RIGEL_SKIP_BUILD:-0}" != "1" ]]; then
    echo "==> Building Rigel desktop (static musl)"
    if ! "$ROOT/scripts/build_desktop.sh"; then
        echo "FAIL: scripts/build_desktop.sh failed" >&2
        exit 1
    fi
    echo "==> Building Rigel Linux image (Alpine kernel + minirootfs)"
    if ! "$ROOT/scripts/build_linux.sh"; then
        echo "FAIL: scripts/build_linux.sh failed" >&2
        exit 1
    fi
fi

for f in build/rigel-linux-vmlinuz build/rigel-linux-initrd.img build/rigel-linux.img; do
    if [[ ! -f "$ROOT/$f" ]]; then
        echo "FAIL: missing $f (run scripts/build_linux.sh first)" >&2
        exit 1
    fi
done

echo "==> Running headless Linux QEMU acceptance test"
python3 "$ROOT/tests/linux_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel 0.16 Linux Light booted and passed the Linux QEMU checks"
else
    echo "FAIL: Rigel Linux QEMU test exited with status $status" >&2
fi
exit $status
