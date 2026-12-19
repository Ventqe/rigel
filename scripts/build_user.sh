#!/usr/bin/env bash
# Build the Aegis user programs as static x86_64 ELF64 executables.
# Offline: uses rustc for target x86_64-unknown-none and the core library that
# ships with that target. Output: build/user/*.elf
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

OUT="$ROOT/build/user"
mkdir -p "$OUT"
rm -f "$OUT"/*.elf "$OUT"/*.rlib

TARGET="x86_64-unknown-none"
LIB="$OUT/libaegis_user.rlib"
COMMON=(--edition 2024 --target "$TARGET" -O -C panic=abort -C relocation-model=static)
LINK=(
    -C link-arg=-Tuser/user.ld
    -C link-arg=-e
    -C link-arg=_start
    -C link-arg=--build-id=none
    -C link-arg=--gc-sections
    -C link-arg=--strip-all
)

rustc "${COMMON[@]}" --crate-type rlib --crate-name aegis_user \
    user/src/lib.rs -o "$LIB"

PROGRAMS=(hello args cat wc echo spin badptr divzero forktest forkexec execprog sigtest)
for name in "${PROGRAMS[@]}"; do
    src="user/programs/${name}.rs"
    if [[ ! -f "$src" ]]; then
        echo "build_user: missing $src" >&2
        exit 1
    fi
    rustc "${COMMON[@]}" --crate-type bin \
        "${LINK[@]}" \
        --extern "aegis_user=${LIB}" \
        "$src" -o "$OUT/${name}.elf"
done

echo "Built Aegis user programs in build/user:"
for name in "${PROGRAMS[@]}"; do
    printf '  %s.elf (%s bytes)\n' "$name" "$(stat -c %s "$OUT/${name}.elf")"
done
