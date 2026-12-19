#!/usr/bin/env bash
# Build Aegis and run the headless QEMU serial acceptance test.
# Usage: scripts/qemu_test.sh [extra args for tests/qemu_serial_test.py]
set -uo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
cd "$ROOT" || exit 1

build_args=(build --release)
if [[ "${AEGIS_OFFLINE:-0}" == "1" ]]; then
    build_args+=(--offline)
fi

if ! cargo "${build_args[@]}"; then
    echo "FAIL: cargo ${build_args[*]} failed" >&2
    exit 1
fi

python3 "$ROOT/tests/qemu_serial_test.py" "$@"
exit $?
