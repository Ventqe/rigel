#!/usr/bin/env bash
# Build Aegis and launch it in QEMU.
#
# The boot disk stays the IDE primary master. A separate 2 MiB AegisFS data
# disk is attached as the IDE secondary master, so files saved with `sync`
# survive across boots. The default data disk is build/aegis-data.img. Set
# AEGIS_DATA_DISK to use another path. Delete the data disk file to reset the
# saved filesystem to an empty image.
#
# Usage:
#   ./run.sh                  # build, then boot the old own-kernel prototype in QEMU
#   ./run.sh bios             # same as above
#   ./run.sh uefi             # boot the UEFI prototype image (needs OVMF firmware)
#   ./run.sh linux            # build and boot the Rigel 0.16 Linux image (Rigel desktop on Alpine Linux)
#   ./run.sh bios -full-screen   # extra arguments go to QEMU
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

# ---------------------------------------------------------------------------
# Rigel 0.16 "Linux Light": real Alpine Linux kernel + rootfs and the Rigel
# desktop userspace app. This mode does not build or use the old own-kernel
# prototype. Networking is attached but the guest leaves eth0 DOWN by default.
# ---------------------------------------------------------------------------
if [[ "${1:-}" == "linux" ]]; then
    shift
    # Rebuild if artifacts are missing, if RIGEL_REBUILD_LINUX=1, or if the
    # rootfs overlay, build scripts or desktop binary are newer than the image.
    # Otherwise keep the existing ext4 image so files saved in Edit persist.
    linux_need_build=0
    for f in "$ROOT/build/rigel-linux-vmlinuz" "$ROOT/build/rigel-linux-initrd.img" "$ROOT/build/rigel-linux.img"; do
        [[ -f "$f" ]] || linux_need_build=1
    done
    if [[ "${RIGEL_SKIP_LINUX_BUILD:-0}" == "1" ]]; then
        linux_need_build=0
    elif [[ "${RIGEL_REBUILD_LINUX:-0}" == "1" ]]; then
        linux_need_build=1
    elif [[ -f "$ROOT/build/rigel-linux.img" ]]; then
        for f in "$ROOT/scripts/build_linux.sh" "$ROOT/linux/rootfs" "$ROOT/build/rigel-desktop" "$ROOT/scripts/build_desktop.sh"; do
            [[ -e "$f" ]] || continue
            if [[ -n "$(find "$f" -newer "$ROOT/build/rigel-linux.img" -print -quit 2>/dev/null)" ]]; then
                linux_need_build=1
            fi
        done
    fi
    if [[ "$linux_need_build" == "1" ]]; then
        "$ROOT/scripts/build_linux.sh"
    fi
    if [[ ! -f "$ROOT/build/rigel-linux-vmlinuz" || ! -f "$ROOT/build/rigel-linux.img" || ! -f "$ROOT/build/rigel-linux-initrd.img" ]]; then
        echo "==> Missing Linux image files; run ./scripts/build_linux.sh first" >&2
        exit 1
    fi
    QEMU_BIN="${QEMU:-$(command -v qemu-system-x86_64)}"
    qemu_args=(
        -m 512M
        -smp 1
        -kernel "$ROOT/build/rigel-linux-vmlinuz"
        -initrd "$ROOT/build/rigel-linux-initrd.img"
        -drive "file=$ROOT/build/rigel-linux.img,if=virtio,format=raw"
        -append "root=/dev/vda rw rootwait console=tty0 console=ttyS0,115200"
        -vga none
        -device bochs-display
        -no-reboot
    )
    if [[ "${RIGEL_NO_NET:-0}" != "1" ]]; then
        qemu_args+=(-netdev user,id=n0 -device e1000,netdev=n0)
    fi
    echo "==> Starting QEMU with Rigel 0.16 Linux Light. Close the QEMU window to stop."
    exec "$QEMU_BIN" "${qemu_args[@]}" "$@"
fi

DATA_DISK="${AEGIS_DATA_DISK:-$ROOT/build/aegis-data.img}"
mkdir -p "$(dirname -- "$DATA_DISK")"
if [[ ! -e "$DATA_DISK" || ! -s "$DATA_DISK" ]]; then
    if command -v truncate >/dev/null 2>&1; then
        truncate -s 2M "$DATA_DISK"
    else
        dd if=/dev/zero of="$DATA_DISK" bs=1M count=2 status=none
    fi
fi
echo "==> Data disk: $DATA_DISK (persists AegisFS files; delete it to reset)"

build_args=(build --release)
if [[ "${AEGIS_OFFLINE:-0}" == "1" ]]; then
    build_args+=(--offline)
fi

echo "==> Building Aegis (${build_args[*]})"
cargo "${build_args[@]}"

if [[ $# -eq 0 ]]; then
    set -- bios
fi

echo "==> Starting QEMU. Close the QEMU window to stop Aegis."
exec "$ROOT/target/release/aegis" "$@"
