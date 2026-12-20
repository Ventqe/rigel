#!/usr/bin/env bash
# Headless QEMU acceptance test for the Rigel 0.23 laptop hardware pass.
#
# Usage:
#   scripts/laptop_test.sh                         # test build/rigel-arch.iso (build if missing)
#   RIGEL_SKIP_ARCH_BUILD=1 scripts/laptop_test.sh # never build; fail if the ISO is missing
#   RIGEL_REBUILD_ARCH=1 scripts/laptop_test.sh    # rebuild the ISO, then test
#
# The test boots the real ISO under SeaBIOS and checks:
#   - network OFF at boot, then the desktop Wi-Fi picker (iwd) against a
#     simulated WPA2 AP (mac80211_hwsim + hostapd + DHCP) with saved passphrase
#   - a kernel test_power battery in discharging and charging states
#   - virtual touchpad tap-to-click, two-finger scroll and Natural scroll toggle
#   - brightness/volume key on-screen indicators via evdev
#   - lid-close suspend, QEMU system_wakeup resume and password lock screen
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT" || exit 1

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$PATH"

ISO="$ROOT/build/rigel-arch.iso"

if [[ "${RIGEL_REBUILD_ARCH:-0}" == "1" ]]; then
    if [[ "${RIGEL_SKIP_ARCH_BUILD:-0}" == "1" ]]; then
        echo "FAIL: RIGEL_REBUILD_ARCH=1 conflicts with RIGEL_SKIP_ARCH_BUILD=1" >&2
        exit 1
    fi
    if [[ ! -x "$ROOT/scripts/build_arch_iso.sh" ]]; then
        echo "FAIL: missing executable scripts/build_arch_iso.sh" >&2
        exit 1
    fi
    echo "==> Rebuilding Rigel 0.23 Arch ISO"
    if ! "$ROOT/scripts/build_arch_iso.sh"; then
        echo "FAIL: scripts/build_arch_iso.sh failed" >&2
        exit 1
    fi
elif [[ ! -f "$ISO" ]]; then
    if [[ "${RIGEL_SKIP_ARCH_BUILD:-0}" == "1" ]]; then
        echo "FAIL: missing $ISO (RIGEL_SKIP_ARCH_BUILD=1 forbids building it)" >&2
        exit 1
    fi
    if [[ ! -x "$ROOT/scripts/build_arch_iso.sh" ]]; then
        echo "FAIL: missing ISO and scripts/build_arch_iso.sh is not executable" >&2
        exit 1
    fi
    echo "==> Missing $ISO; building Rigel 0.23 Arch ISO"
    if ! "$ROOT/scripts/build_arch_iso.sh"; then
        echo "FAIL: scripts/build_arch_iso.sh failed" >&2
        exit 1
    fi
fi

if [[ ! -f "$ISO" ]]; then
    echo "FAIL: missing $ISO" >&2
    exit 1
fi

echo "==> Running headless Rigel 0.23 laptop hardware QEMU test (SeaBIOS)"
python3 "$ROOT/tests/laptop_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel 0.23 laptop hardware QEMU test passed (battery, Wi-Fi picker, touchpad, OSD, suspend/lock)"
else
    echo "FAIL: Rigel laptop QEMU test exited with status $status" >&2
fi
exit $status
