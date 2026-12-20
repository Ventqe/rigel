#!/usr/bin/env bash
# Headless QEMU acceptance test for the Rigel 0.23 "Real Display Session" live ISO.
#
# Usage:
#   scripts/arch_test.sh                    # test build/rigel-arch.iso (build it if missing)
#   RIGEL_SKIP_ARCH_BUILD=1 scripts/arch_test.sh   # never build; fail if the ISO is missing
#   RIGEL_REBUILD_ARCH=1 scripts/arch_test.sh      # rebuild the ISO, then test
#
# The test boots the real ISO twice:
#   1. SeaBIOS (pc machine)
#   2. UEFI (OVMF pflash; set RIGEL_OVMF_CODE and RIGEL_OVMF_VARS to override discovery)
# Each boot waits for the Rigel desktop, checks the live system through the root
# shell on ttyS0, checks privacy defaults, drives the first-boot setup wizard
# with real QEMU monitor key events (offline defaults, reopen, network on, real
# npm Claude Code + Codex install, setup.toml, Terminal versions, second-session
# skip), saves screendumps and tests rigel-net on/off.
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

echo "==> Running headless Arch ISO QEMU acceptance test (SeaBIOS + UEFI)"
python3 "$ROOT/tests/arch_qemu_test.py"
status=$?
if [[ $status -eq 0 ]]; then
    echo "PASS: Rigel 0.23 Real Display Session ISO booted under SeaBIOS and UEFI and passed the Arch QEMU checks"
else
    echo "FAIL: Rigel Arch QEMU test exited with status $status" >&2
fi
exit $status
