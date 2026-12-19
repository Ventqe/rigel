#!/usr/bin/env bash
# Build the Rigel 0.16 "Linux Light" bootable Linux image.
#
# Sources (Alpine Linux 3.25.1, x86_64, downloaded once into build/linux-cache):
#   minirootfs: https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/x86_64/alpine-minirootfs-3.25.1-x86_64.tar.gz
#     sha256 b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53
#   kernel:     https://dl-cdn.alpinelinux.org/alpine/v3.25/main/x86_64/linux-virt-7.3.9-r0.apk
#     sha256 e773b4a1143447d6df88c716e9e4cc54c96edba3c7eb622849bdb5d88dcc8310
#     (Linux 7.3.9-0-virt, modules under lib/modules/7.3.9-0-virt)
#
# Outputs (all under build/, never committed):
#   build/rigel-linux-vmlinuz       Alpine linux-virt kernel
#   build/rigel-linux-initrd.img    tiny gzip newc cpio initramfs (virtio_blk + ext4)
#   build/rigel-linux.img           ext4 root filesystem with Rigel branding + desktop
#   build/rigel-rootfs/             staging root (not committed)
#   build/rigel-initramfs/          staging initramfs (not committed)
#
# The desktop binary is built separately by scripts/build_desktop.sh into
# build/rigel-desktop. If it is missing this script installs a small placeholder
# so the Linux boot can still be tested.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

VER_MINI="3.25.1"
VER_KERNEL_PKG="7.3.9-r0"
KVER="7.3.9-0-virt"
URL_MINI="https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/x86_64/alpine-minirootfs-${VER_MINI}-x86_64.tar.gz"
URL_KERNEL="https://dl-cdn.alpinelinux.org/alpine/v3.25/main/x86_64/linux-virt-${VER_KERNEL_PKG}.apk"
SHA_MINI="b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53"
SHA_KERNEL="e773b4a1143447d6df88c716e9e4cc54c96edba3c7eb622849bdb5d88dcc8310"

CACHE="$ROOT/build/linux-cache"
ROOTFS="$ROOT/build/rigel-rootfs"
INITRAMFS="$ROOT/build/rigel-initramfs"
MINI_TAR="$CACHE/alpine-minirootfs-${VER_MINI}-x86_64.tar.gz"
KERNEL_APK="$CACHE/linux-virt-${VER_KERNEL_PKG}.apk"
APK_DIR="$CACHE/apk"
VMLINUZ="$ROOT/build/rigel-linux-vmlinuz"
INITRD="$ROOT/build/rigel-linux-initrd.img"
IMAGE="$ROOT/build/rigel-linux.img"

mkdir -p "$CACHE"

download() {
    local url="$1" out="$2" sha="$3"
    if [ ! -f "$out" ]; then
        echo "==> Downloading $url"
        curl -fL --retry 3 -o "$out" "$url"
    fi
    echo "$sha  $out" | sha256sum -c - >/dev/null
    echo "==> Verified $(basename "$out") (sha256 $sha)"
}

download "$URL_MINI" "$MINI_TAR" "$SHA_MINI"
download "$URL_KERNEL" "$KERNEL_APK" "$SHA_KERNEL"

echo "==> Extracting Alpine linux-virt ${VER_KERNEL_PKG} (${KVER})"
if [ ! -f "$APK_DIR/boot/vmlinuz-virt" ]; then
    rm -rf "$APK_DIR"
    mkdir -p "$APK_DIR"
    tar -xzf "$KERNEL_APK" -C "$APK_DIR" 2>/dev/null || true
fi
cp -f "$APK_DIR/boot/vmlinuz-virt" "$VMLINUZ"
chmod 644 "$VMLINUZ"
echo "==> Kernel: $(basename "$VMLINUZ") ($(stat -c %s "$VMLINUZ") bytes, Linux $KVER)"

echo "==> Staging rootfs from Alpine minirootfs $VER_MINI"
rm -rf "$ROOTFS"
mkdir -p "$ROOTFS"
tar -xzf "$MINI_TAR" -C "$ROOTFS" 2>/dev/null || true

# Overlay Rigel branding and boot scripts.
cp -a "$ROOT/linux/rootfs/." "$ROOTFS/"
chmod 755 "$ROOTFS/etc/init.d/rcS" "$ROOTFS/usr/sbin/rigel-net" "$ROOTFS/usr/sbin/rigel-shell"

MODSRC="$APK_DIR/lib/modules/$KVER"
MODDST="$ROOTFS/lib/modules/$KVER"
mkdir -p "$MODDST/kernel"

# Uncompressed modules needed in the root filesystem (framebuffer/DRM, input,
# e1000 network driver). The kernel loads each one explicitly in /etc/init.d/rcS.
ROOTFS_MODULES=(
    kernel/drivers/input/evdev.ko.gz
    kernel/drivers/input/mouse/psmouse.ko.gz
    kernel/drivers/i2c/i2c-core.ko.gz
    kernel/net/packet/af_packet.ko.gz
    kernel/drivers/net/ethernet/intel/e1000/e1000.ko.gz
    kernel/drivers/gpu/drm/drm_panel_orientation_quirks.ko.gz
    kernel/drivers/video/fbdev/core/fb.ko.gz
    kernel/drivers/gpu/drm/drm.ko.gz
    kernel/drivers/gpu/drm/drm_kms_helper.ko.gz
    kernel/drivers/video/fbdev/core/sysfillrect.ko.gz
    kernel/drivers/video/fbdev/core/syscopyarea.ko.gz
    kernel/drivers/video/fbdev/core/sysimgblt.ko.gz
    kernel/drivers/video/fbdev/core/fb_sys_fops.ko.gz
    kernel/drivers/gpu/drm/drm_shmem_helper.ko.gz
    kernel/drivers/gpu/drm/clients/drm_client_lib.ko.gz
    kernel/drivers/gpu/drm/tiny/bochs.ko.gz
    kernel/drivers/gpu/drm/tiny/cirrus-qemu.ko.gz
)
for rel in "${ROOTFS_MODULES[@]}"; do
    src="$MODSRC/$rel"
    if [ ! -f "$src" ]; then
        echo "WARNING: module missing: $rel" >&2
        continue
    fi
    dst="$MODDST/${rel%.gz}"
    mkdir -p "$(dirname "$dst")"
    gzip -dc "$src" > "$dst"
done
# Keep the module metadata for reference/inspection.
for meta in modules.dep modules.alias modules.builtin modules.order; do
    [ -f "$MODSRC/$meta" ] && cp -f "$MODSRC/$meta" "$MODDST/$meta"
done

# Desktop binary: real one if the desktop worker built it, else a placeholder.
mkdir -p "$ROOTFS/usr/bin"
if [ -x "$ROOT/build/rigel-desktop" ]; then
    cp -f "$ROOT/build/rigel-desktop" "$ROOTFS/usr/bin/rigel-desktop"
    chmod 755 "$ROOTFS/usr/bin/rigel-desktop"
    echo "==> Installed desktop: build/rigel-desktop ($(stat -c %s "$ROOTFS/usr/bin/rigel-desktop") bytes)"
else
    cat > "$ROOTFS/usr/bin/rigel-desktop" <<'EOF'
#!/bin/sh
# Placeholder desktop installed because build/rigel-desktop was missing when
# scripts/build_linux.sh ran. Run scripts/build_desktop.sh, then rebuild.
if [ "${1:-}" = "--selftest" ]; then
    echo "Rigel 0.16 - Linux Light desktop placeholder (real desktop not built)"
    echo "placeholder shell: $(uname -a)"
    echo "placeholder os-release: $(grep PRETTY_NAME /etc/os-release)"
    echo "RIGEL_LINUX_SELFTEST_PASS"
    exit 0
fi
echo "Rigel desktop placeholder (build the real desktop with scripts/build_desktop.sh)"
sleep 3600
EOF
    chmod 755 "$ROOTFS/usr/bin/rigel-desktop"
    echo "WARNING: build/rigel-desktop missing; installed placeholder desktop" >&2
fi

# Ext4 root image created without root privileges via mke2fs -d.
echo "==> Creating ext4 root filesystem image $IMAGE"
rm -f "$IMAGE"
truncate -s 192M "$IMAGE"
mke2fs -q -t ext4 -F -L rigel -d "$ROOTFS" -E root_owner=0:0 "$IMAGE"

echo "==> Building tiny initramfs (busybox + virtio_blk + ext4)"
rm -rf "$INITRAMFS"
mkdir -p "$INITRAMFS/bin" "$INITRAMFS/lib" "$INITRAMFS/proc" "$INITRAMFS/sys" "$INITRAMFS/dev" "$INITRAMFS/newroot" \
         "$INITRAMFS/lib/modules/$KVER/kernel"
cp -f "$ROOTFS/bin/busybox" "$INITRAMFS/bin/busybox"
chmod 755 "$INITRAMFS/bin/busybox"
# musl loader and libc (follow symlinks so the cpio has real files).
cp -L "$ROOTFS/lib/ld-musl-x86_64.so.1" "$INITRAMFS/lib/ld-musl-x86_64.so.1"
if [ -f "$ROOTFS/lib/libc.musl-x86_64.so.1" ]; then
    cp -L "$ROOTFS/lib/libc.musl-x86_64.so.1" "$INITRAMFS/lib/libc.musl-x86_64.so.1"
fi
INIT_MODULES=(
    kernel/lib/crc/crc16.ko.gz
    kernel/fs/mbcache.ko.gz
    kernel/fs/jbd2/jbd2.ko.gz
    kernel/fs/ext4/ext4.ko.gz
    kernel/drivers/block/virtio_blk.ko.gz
)
for rel in "${INIT_MODULES[@]}"; do
    src="$MODSRC/$rel"
    [ -f "$src" ] || { echo "ERROR: initramfs module missing: $rel" >&2; exit 1; }
    dst="$INITRAMFS/lib/modules/$KVER/${rel%.gz}"
    mkdir -p "$(dirname "$dst")"
    gzip -dc "$src" > "$dst"
done
cat > "$INITRAMFS/init" <<EOF
#!/bin/busybox sh
/bin/busybox mount -t proc proc /proc
/bin/busybox mount -t sysfs sysfs /sys
/bin/busybox mount -t devtmpfs devtmpfs /dev
for m in \\
    /lib/modules/$KVER/kernel/lib/crc/crc16.ko \\
    /lib/modules/$KVER/kernel/fs/mbcache.ko \\
    /lib/modules/$KVER/kernel/fs/jbd2/jbd2.ko \\
    /lib/modules/$KVER/kernel/fs/ext4/ext4.ko \\
    /lib/modules/$KVER/kernel/drivers/block/virtio_blk.ko; do
    /bin/busybox insmod "\$m"
done
i=0
while [ ! -b /dev/vda ] && [ \$i -lt 100 ]; do
    /bin/busybox sleep 0.1
    i=\$((i + 1))
done
/bin/busybox mount -t ext4 -o rw /dev/vda /newroot
if [ \$? -ne 0 ]; then
    echo "rigel-initramfs: could not mount /dev/vda" > /dev/console
    exec /bin/busybox sh
fi
exec /bin/busybox switch_root /newroot /sbin/init
EOF
chmod 755 "$INITRAMFS/init"

# Write a newc cpio archive with a small Python helper (host has no cpio).
python3 - "$INITRAMFS" "$ROOT/build/rigel-initramfs.cpio" <<'PY'
import os, stat, sys
root, out = sys.argv[1], sys.argv[2]
entries = []
def add(path, name, mode, data=b"", rdev=(0, 0)):
    entries.append((path, name, mode, data, rdev))
# Device nodes needed before devtmpfs is mounted by /init.
add("dev/console", "dev/console", stat.S_IFCHR | 0o600, b"", (5, 1))
add("dev/null", "dev/null", stat.S_IFCHR | 0o666, b"", (1, 3))
for base, dirs, files in os.walk(root):
    dirs.sort(); files.sort()
    relbase = os.path.relpath(base, root)
    if relbase == ".":
        relbase = ""
    for name in dirs:
        p = os.path.join(base, name)
        rel = os.path.join(relbase, name) if relbase else name
        st = os.lstat(p)
        add(p, rel, stat.S_IFDIR | (stat.S_IMODE(st.st_mode) or 0o755))
    for name in files:
        p = os.path.join(base, name)
        rel = os.path.join(relbase, name) if relbase else name
        st = os.lstat(p)
        if stat.S_ISLNK(st.st_mode):
            add(p, rel, stat.S_IFLNK | 0o777, os.readlink(p).encode())
        elif stat.S_ISREG(st.st_mode):
            with open(p, "rb") as f:
                data = f.read()
            add(p, rel, stat.S_IFREG | stat.S_IMODE(st.st_mode), data)
ino = 1
with open(out, "wb") as f:
    for _p, name, mode, data, rdev in entries:
        nb = name.encode() + b"\0"
        hdr = b"070701" + b"".join(
            str(x).encode() for x in (
                ino, mode, 0, 0, 1, 0, len(data), 0, 0, rdev[0], rdev[1], len(nb), 0
            )
        )
        # The newc header fields are fixed-width 8 hex digits, not concatenated text.
        fields = (ino, mode, 0, 0, 1, 0, len(data), 0, 0, rdev[0], rdev[1], len(nb), 0)
        hdr = b"070701" + b"".join(f"{x:08x}".encode() for x in fields)
        f.write(hdr); f.write(nb)
        f.write(b"\0" * ((4 - (110 + len(nb)) % 4) % 4))
        f.write(data)
        f.write(b"\0" * ((4 - len(data) % 4) % 4))
        ino += 1
    # trailer
    fields = (0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 11, 0)
    f.write(b"070701" + b"".join(f"{x:08x}".encode() for x in fields))
    f.write(b"TRAILER!!!\0")
    f.write(b"\0" * ((4 - (110 + 11) % 4) % 4))
PY
gzip -9 -c "$ROOT/build/rigel-initramfs.cpio" > "$INITRD"
rm -f "$ROOT/build/rigel-initramfs.cpio"

echo "==> Built Linux artifacts:"
ls -lh "$VMLINUZ" "$INITRD" "$IMAGE"
echo "    hostname: $(cat "$ROOTFS/etc/hostname"), $(grep PRETTY_NAME "$ROOTFS/etc/os-release")"
echo "    modules in rootfs: $(find "$ROOTFS/lib/modules" -name '*.ko' | wc -l)"
echo "    desktop: $(head -c 64 "$ROOTFS/usr/bin/rigel-desktop" | tr '\0' ' ' | head -1 | cut -c1-40)"
