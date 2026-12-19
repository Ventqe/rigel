#!/usr/bin/env bash
# Builds the Rigel 0.16 Linux desktop as a static musl binary and copies it to
# build/rigel-desktop. The Linux image build script installs it as
# /usr/bin/rigel-desktop in the Alpine rootfs.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

if ! rustup target list --installed 2>/dev/null | grep -q '^x86_64-unknown-linux-musl$'; then
    echo "==> Adding Rust target x86_64-unknown-linux-musl"
    rustup target add x86_64-unknown-linux-musl
fi

echo "==> Building Rigel desktop (static x86_64 musl)"
cargo build --release --offline --target x86_64-unknown-linux-musl \
    --manifest-path linux/desktop/Cargo.toml "$@"

mkdir -p build
cp linux/desktop/target/x86_64-unknown-linux-musl/release/rigel-desktop build/rigel-desktop
chmod +x build/rigel-desktop
echo "Built build/rigel-desktop ($(wc -c < build/rigel-desktop) bytes)"
if command -v file >/dev/null 2>&1; then
    file build/rigel-desktop
fi
