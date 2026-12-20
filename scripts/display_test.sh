#!/usr/bin/env bash
# Headless QEMU acceptance test for the Rigel Wayland display session.
#
# Boots build/rigel-arch.iso under SeaBIOS and UEFI with virtio-gpu
# (real DRM/KMS output) and checks the labwc session, top bar, Terminal
# (htop, vim), window move/resize/minimise, Alt+Tab, launcher and Browser
# entry, toasts, the password lock screen and the second-session skip.
# Screenshots are saved under docs/assets/.
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT" || exit 1

ISO="$ROOT/build/rigel-arch.iso"
if [[ ! -f "$ISO" ]]; then
    echo "FAIL: missing $ISO; build it first with scripts/build_arch_iso.sh" >&2
    exit 1
fi

echo "==> Running headless Rigel display session QEMU test (SeaBIOS + UEFI, virtio-gpu, labwc)"
python3 "$ROOT/tests/display_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel display session QEMU test passed (Wayland labwc session, top bar, apps, lock)"
else
    echo "FAIL: Rigel display session QEMU test exited with status $status" >&2
fi
exit $status
