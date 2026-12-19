#!/usr/bin/env bash
# Headless QEMU acceptance test for Rigel Store on the Arch live ISO.
#
# Usage:
#   scripts/store_qemu_test.sh
#   QEMU=/path/to/qemu-system-x86_64 scripts/store_qemu_test.sh
#   RIGEL_SKIP_ARCH_BUILD=1 scripts/store_qemu_test.sh   # fail if ISO is missing
#
# This wrapper expects an already-built build/rigel-arch.iso. Build it first
# with scripts/build_arch_iso.sh; this script does not build the ISO itself.
# The test boots once under SeaBIOS (QEMU KVM when usable, else TCG), turns
# the network on, installs ripgrep through `rigel-store install ripgrep`,
# runs it, opens the Store window in the desktop and captures a screenshot,
# removes ripgrep through `rigel-store remove ripgrep`, and checks the plain
# offline note. It writes build/rigel-store-qemu.png and build/store-qemu-*.log.
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT" || exit 1

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$PATH"

ISO="$ROOT/build/rigel-arch.iso"
if [[ ! -f "$ISO" ]]; then
    if [[ "${RIGEL_SKIP_ARCH_BUILD:-0}" == "1" ]]; then
        echo "FAIL: missing $ISO (RIGEL_SKIP_ARCH_BUILD=1 forbids building it)" >&2
    else
        echo "FAIL: missing $ISO; build it first with scripts/build_arch_iso.sh" >&2
    fi
    exit 1
fi

echo "==> Running headless Rigel Store QEMU test (SeaBIOS; network on; real pacman install/remove)"
python3 "$ROOT/tests/store_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel Store QEMU test passed (real install, run, desktop screenshot and remove)"
else
    echo "FAIL: Rigel Store QEMU test exited with status $status" >&2
fi
exit $status
