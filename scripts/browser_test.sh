#!/usr/bin/env bash
# Headless QEMU acceptance test for Rigel Browser in the Rigel Arch live ISO.
#
# Usage:
#   RIGEL_SKIP_ARCH_BUILD=1 scripts/browser_test.sh   # never build; fail if the ISO is missing
#   scripts/browser_test.sh                           # builds the ISO first if missing
#
# The test boots the real build/rigel-arch.iso under SeaBIOS with network OFF:
#   - checks rigel-browser, WebKitGTK 4.1, GTK 3, Firefox and the .desktop entry
#   - checks the plain "no display server" message on the framebuffer desktop
#   - opens https://example.com while network is OFF: the browser must not hang
#     and must show the local "Network is off" page (no request sent)
#   - turns the network on with rigel-net, opens https://example.com under Xvfb,
#     waits for the real page title "Example Domain", checks the local plain
#     history file, takes a screenshot and saves build/rigel-browser.png
#   - turns the network off again and checks rigel-browser --net-status
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT" || exit 1

ISO="$ROOT/build/rigel-arch.iso"

if [[ ! -f "$ISO" ]]; then
    if [[ "${RIGEL_SKIP_ARCH_BUILD:-0}" == "1" ]]; then
        echo "FAIL: missing $ISO (RIGEL_SKIP_ARCH_BUILD=1 forbids building it)" >&2
        exit 1
    fi
    echo "==> Missing $ISO; building Rigel Arch ISO"
    if ! "$ROOT/scripts/build_arch_iso.sh"; then
        echo "FAIL: scripts/build_arch_iso.sh failed" >&2
        exit 1
    fi
fi

echo "==> Running headless Rigel Browser QEMU test"
python3 "$ROOT/tests/browser_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel Browser checks passed in the Arch ISO (offline page, real example.com, screenshot)"
else
    echo "FAIL: Rigel Browser QEMU test exited with status $status" >&2
fi
exit $status
