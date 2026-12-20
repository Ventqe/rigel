#!/usr/bin/env bash
# Headless QEMU acceptance test for the Rigel 0.23 "Real Display Session" installer.
#
# Usage:
#   scripts/install_test.sh                         # test build/rigel-arch.iso (build if missing)
#   RIGEL_SKIP_ARCH_BUILD=1 scripts/install_test.sh # never build; fail if the ISO is missing
#   RIGEL_REBUILD_ARCH=1 scripts/install_test.sh    # rebuild the ISO, then test
#
# The test boots the real live ISO under SeaBIOS and UEFI/OVMF with a blank
# sparse 24 GiB virtio disk image under build/ (never a host disk). It drives
# the setup wizard and the Rigel Installer with real QEMU monitor key events,
# installs Rigel with an encrypted LUKS2 home, then boots FROM THE DISK ONLY
# twice per mode and verifies login, encrypted home unlock, persistence,
# agents, pacman, network-off defaults and password-checked sudo.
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
        echo "FAIL: missing $ISO and scripts/build_arch_iso.sh is not executable" >&2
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

echo "==> Running headless Rigel 0.23 install/reboot QEMU acceptance test (SeaBIOS + UEFI)"
python3 "$ROOT/tests/arch_install_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel 0.23 installed to disk images under SeaBIOS and UEFI, booted from disk twice per mode, encrypted home and persistence verified"
else
    echo "FAIL: Rigel install QEMU test exited with status $status" >&2
fi
exit $status
