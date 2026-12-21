#!/usr/bin/env python3
"""Headless QEMU acceptance test for Rigel Browser in the Rigel 0.24 Arch ISO.

Boots the real ISO (build/rigel-arch.iso) under SeaBIOS only, with QEMU user
networking attached but Rigel networking OFF at boot, then drives the root
shell on ttyS0:

  1. rigel-browser --version/--help, package checks (webkit2gtk-4.1, gtk3,
     firefox, rigel-desktop), the desktop entry file, and NET OFF at boot.
  2. Launching rigel-browser from a Terminal on the live framebuffer desktop
     (no DISPLAY/WAYLAND_DISPLAY) prints a plain message and exits; Firefox is
     named as the fallback.
  3. Network OFF: rigel-browser opens https://example.com as user rigel under
     Xvfb. It must not hang and must show the local "Network is off" page: no
     request is made and no history entry is written.
  4. Network ON (rigel-net on, real DHCP lease): the same browser opens
     https://example.com under Xvfb as user rigel, the real page title
     "Example Domain" appears in the browser log, the local plain history file
     has the visit, and a screenshot of the X display is copied back and saved
     as build/rigel-browser.png.
  5. rigel-net off again and rigel-browser --net-status says NET OFF.

No third-party Python packages are used.
"""

from __future__ import annotations

import base64
import os
import re
import shutil
import struct
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
ISO = BUILD / "rigel-arch.iso"
sys.path.insert(0, str(Path(__file__).resolve().parent))

import arch_qemu_test as aqt  # noqa: E402  (reuse the proven QEMU/serial helpers)

SCREENSHOT_OUT = BUILD / "rigel-browser.png"
OFFLINE_SCREENSHOT_OUT = BUILD / "rigel-browser-offline.png"
HOME_SCREENSHOT_OUT = BUILD / "rigel-browser-start.png"
LOG_OUT = BUILD / "rigel-browser-test.log"

OFFLINE_SCRIPT = r"""#!/bin/bash
# Run the browser as user rigel inside the real Wayland session (labwc),
# network OFF.
export HOME=/home/rigel
unset DISPLAY
RUNTIME=""
for d in /run/user/[0-9]*; do
    [ -S "$d/wayland-0" ] && RUNTIME="$d" && break
done
if [ -z "$RUNTIME" ]; then
    echo "RB_OFFLINE_SECONDS=999" > /tmp/rb-offline.meta
    echo "RB_OFFLINE_USER=none" >> /tmp/rb-offline.meta
    echo "RB_HISTORY_LINES=none" >> /tmp/rb-offline.meta
    echo "RB_WAYLAND=missing" >> /tmp/rb-offline.meta
    echo RB_OFFLINE_DONE
    exit 1
fi
export XDG_RUNTIME_DIR="$RUNTIME" WAYLAND_DISPLAY=wayland-0
export XDG_DATA_HOME=/home/rigel/.local/share
rm -rf "$XDG_DATA_HOME/rigel-browser"
START=$(date +%s)
rigel-browser --url https://example.com > /tmp/rb-offline.log 2>&1 &
BPID=$!
for i in $(seq 1 60); do
    grep -q "RIGEL_BROWSER_LOADED" /tmp/rb-offline.log && break
    sleep 0.5
done
END=$(date +%s)
BUSER=$(ps -eo user=,comm= | awk '$2=="rigel-browser"{print $1; exit}')
kill $BPID 2>/dev/null
sleep 1
kill -9 $BPID 2>/dev/null
echo "RB_OFFLINE_SECONDS=$((END-START))" > /tmp/rb-offline.meta
echo "RB_OFFLINE_USER=$BUSER" >> /tmp/rb-offline.meta
echo "RB_WAYLAND=$WAYLAND_DISPLAY" >> /tmp/rb-offline.meta
HIST=/home/rigel/.local/share/rigel-browser/history.tsv
if [ -f "$HIST" ]; then echo "RB_HISTORY_LINES=$(wc -l < "$HIST")" >> /tmp/rb-offline.meta; else echo "RB_HISTORY_LINES=none" >> /tmp/rb-offline.meta; fi
echo RB_OFFLINE_DONE
"""

HOME_SCRIPT = r"""#!/bin/bash
# Run the browser as user rigel on its local new-tab page under Xvfb.
export HOME=/home/rigel
unset WAYLAND_DISPLAY
export XDG_DATA_HOME=/home/rigel/.local/share
Xvfb :93 -screen 0 1280x800x24 -nolisten tcp -ac >/tmp/rb-xvfb-home.log 2>&1 &
XPID=$!
sleep 2
DISPLAY=:93 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 \
    rigel-browser > /tmp/rb-home.log 2>&1 &
BPID=$!
for i in $(seq 1 40); do
    grep -q "RIGEL_BROWSER_LOADED url=rigel://home" /tmp/rb-home.log && break
    sleep 0.5
done
sleep 1
DISPLAY=:93 import -window root /tmp/rb-home.png 2>/dev/null
kill $BPID 2>/dev/null
sleep 1
kill -9 $BPID 2>/dev/null
kill $XPID 2>/dev/null
echo RB_HOME_DONE
"""

ONLINE_SCRIPT = r"""#!/bin/bash
# Run the browser as user rigel inside the real Wayland session (labwc),
# network ON. The browser window stays open for the QEMU screendump.
export HOME=/home/rigel
unset DISPLAY
RUNTIME=""
for d in /run/user/[0-9]*; do
    [ -S "$d/wayland-0" ] && RUNTIME="$d" && break
done
if [ -z "$RUNTIME" ]; then
    echo "RB_ONLINE_USER=none" > /tmp/rb-online.meta
    echo "RB_HISTORY_MODE=missing" >> /tmp/rb-online.meta
    echo "RB_WAYLAND=missing" >> /tmp/rb-online.meta
    echo RB_ONLINE_DONE
    exit 1
fi
export XDG_RUNTIME_DIR="$RUNTIME" WAYLAND_DISPLAY=wayland-0
export XDG_DATA_HOME=/home/rigel/.local/share
nohup rigel-browser --url https://example.com > /tmp/rb-online.log 2>&1 &
BPID=$!
for i in $(seq 1 90); do
    grep -q "RIGEL_BROWSER_LOADED" /tmp/rb-online.log && break
    sleep 0.5
done
sleep 2
BUSER=$(ps -eo user=,comm= | awk '$2=="rigel-browser"{print $1; exit}')
echo "RB_ONLINE_USER=$BUSER" > /tmp/rb-online.meta
echo "RB_WAYLAND=$WAYLAND_DISPLAY" >> /tmp/rb-online.meta
HIST=/home/rigel/.local/share/rigel-browser/history.tsv
if [ -f "$HIST" ]; then stat -c "RB_HISTORY_MODE=%a" "$HIST" >> /tmp/rb-online.meta; else echo "RB_HISTORY_MODE=missing" >> /tmp/rb-online.meta; fi
echo RB_ONLINE_DONE
"""


def run_script(serial: aqt.UnixSerial, state: dict, tag: str, script: str, timeout: float = 90.0) -> None:
    """Write a small helper script into the guest and run it as user rigel."""
    b64 = base64.b64encode(script.encode()).decode()
    path = f"/tmp/rb-{tag}.sh"
    serial.run_command(
        f"printf '%s' '{b64}' | base64 -d > {path}; chmod 755 {path}; chown rigel:rigel {path}",
        state["next"],
    )
    state["next"] += 1
    chunk = serial.run_command(
        f"su - rigel -c '{path}'", state["next"], timeout=timeout
    )
    state["next"] += 1


def read_guest_file(serial: aqt.UnixSerial, state: dict, path: str) -> bytes:
    return serial.run_command(f"cat {path} 2>&1", state["next"])


def read_guest_file_b64(serial: aqt.UnixSerial, state: dict, path: str) -> bytes:
    chunk = serial.run_command(
        f"printf '\\n__RIGEL_B64_BEGIN__\\n'; base64 -w0 {path}; printf '\\n__RIGEL_B64_END__\\n'",
        state["next"],
        timeout=60.0,
    )
    state["next"] += 1
    text = chunk.decode("utf-8", errors="replace")
    start = text.rfind("__RIGEL_B64_BEGIN__")
    end = text.rfind("__RIGEL_B64_END__")
    if start < 0 or end < 0 or end <= start:
        raise aqt.TestFailure("could not find base64 markers for guest file")
    payload = text[start + len("__RIGEL_B64_BEGIN__") : end]
    payload = re.sub(r"[^A-Za-z0-9+/=]", "", payload)
    try:
        return base64.b64decode(payload, validate=False)
    except Exception as exc:  # noqa: BLE001
        raise aqt.TestFailure(f"guest file base64 decode failed: {exc}") from None


def parse_and_check_png(data: bytes) -> tuple[int, int, int, int, int, int, int, int]:
    """Return width, height, bytes, distinct colours, light page pixels,
    plus light, dark and chromatic pixel counts in the top chrome band
    (the first 136 rows, above the web page: Windows 11 grey chrome with a
    strong accent colour)."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise aqt.TestFailure("screenshot is not a PNG")
    pos = 8
    width = height = 0
    idat = bytearray()
    while pos + 8 <= len(data):
        length, tag = struct.unpack(">I4s", data[pos : pos + 8])
        body = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if tag == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", body[:10])
            if bit_depth != 8 or color_type not in (0, 2, 4, 6):
                raise aqt.TestFailure(f"unexpected PNG format: depth {bit_depth}, type {color_type}")
            # Grayscale (0/4) is a valid PNG for an all-monochrome frame.
            bpp = {0: 1, 2: 3, 4: 2, 6: 4}[color_type]
        elif tag == b"IDAT":
            idat.extend(body)
        elif tag == b"IEND":
            break
    raw = zlib.decompress(bytes(idat))
    stride = width * bpp
    rows: list[bytearray] = []
    prev = bytearray(stride)
    idx = 0
    for _ in range(height):
        filter_type = raw[idx]
        idx += 1
        row = bytearray(raw[idx : idx + stride])
        idx += stride
        for x in range(stride):
            left = row[x - bpp] if x >= bpp else 0
            up = prev[x]
            up_left = prev[x - bpp] if x >= bpp else 0
            if filter_type == 1:
                row[x] = (row[x] + left) & 0xFF
            elif filter_type == 2:
                row[x] = (row[x] + up) & 0xFF
            elif filter_type == 3:
                row[x] = (row[x] + ((left + up) >> 1)) & 0xFF
            elif filter_type == 4:
                p = left + up - up_left
                pa, pb, pc = abs(p - left), abs(p - up), abs(p - up_left)
                pred = left if (pa <= pb and pa <= pc) else (up if pb <= pc else up_left)
                row[x] = (row[x] + pred) & 0xFF
        rows.append(row)
        prev = row
    # Count distinct RGB colours (sampled) and light page pixels in the content
    # area below the browser chrome (y 220..760). The top 136 rows are Rigel
    # Browser chrome (tabs, address bar, bookmarks bar): dark grey surfaces,
    # light text and an accent-blue colour (selection/focus/active tab).
    colours = set()
    light_page = 0
    chrome_light = 0
    chrome_dark = 0
    chrome_chromatic = 0
    for y in range(0, height, 2):
        row = rows[y]
        for x in range(0, width, 4):
            off = x * bpp
            if bpp <= 2:
                r = g = b = row[off]
            else:
                r, g, b = row[off], row[off + 1], row[off + 2]
            colours.add((r >> 3, g >> 3, b >> 3))
            if 220 <= y <= 760 and r > 200 and g > 200 and b > 200:
                light_page += 1
            if y < 136:
                if r == g == b:
                    if r >= 235:
                        chrome_light += 1
                    if r <= 80:
                        chrome_dark += 1
                if max(r, g, b) - min(r, g, b) >= 24:
                    chrome_chromatic += 1
    return (
        width,
        height,
        len(data),
        len(colours),
        light_page,
        chrome_light,
        chrome_dark,
        chrome_chromatic,
    )


def run_boot(qemu: str, accel_args: list[str]) -> list[tuple[str, bool]]:
    checks = aqt.Checks("BIOS")
    workdir = BUILD / f"browser-test-{os.getpid()}"
    shutil.rmtree(workdir, ignore_errors=True)
    workdir.mkdir(parents=True, exist_ok=True)
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    qemu_log = BUILD / "rigel-browser-qemu.log"
    args = aqt.qemu_args(qemu, "BIOS", accel_args, workdir, serial_sock, monitor_sock, None)
    proc = None
    serial = None
    state = {"next": 1}
    started = time.time()
    try:
        proc = aqt.start_qemu(args, qemu_log)
        serial = aqt.UnixSerial(serial_sock, timeout=30.0)
        monitor = aqt.QemuMonitor(monitor_sock, timeout=30.0)
        serial.wait_for_root_shell(timeout=aqt.SHELL_TIMEOUT)
        print(f"  root shell reached on ttyS0 after {time.time() - started:.1f}s", flush=True)
        aqt.wait_for_desktop(serial, state, timeout=120.0)
        aqt.wait_desktop_log(serial, state, "Rigel desktop ready", 90.0)
        print(f"  Wayland session ready after {time.time() - started:.1f}s", flush=True)

        # 1. Binary, packages, engine libraries, desktop entry, version.
        chunk = serial.run_command(
            "printf 'RB_FILE=%s\\nRB_VER=%s\\n' "
            "\"$(test -x /usr/bin/rigel-browser && echo yes || echo no)\" "
            "\"$(rigel-browser --version 2>&1 | head -n1)\"; "
            "printf 'DESKTOP_BIN=%s\\nDESKTOP_VER=%s\\n' "
            "\"$(test -x /usr/bin/rigel-desktop && echo yes || echo no)\" "
            "\"$(rigel-desktop --version 2>&1 | head -n1)\"; "
            "for p in rigel-browser webkit2gtk-4.1 gtk3 firefox rigel-desktop; do "
            "printf 'PKG_%s=%s\\n' \"$p\" \"$(pacman -Q $p 2>/dev/null || echo NOT_A_PACKAGE)\"; done; "
            "printf 'DESKTOP_EXEC=%s\\n' \"$(grep -c '^Exec=rigel-browser' /usr/share/applications/rigel-browser.desktop 2>/dev/null || echo 0)\"; "
            "printf 'DESKTOP_NAME=%s\\n' \"$(grep -m1 '^Name=' /usr/share/applications/rigel-browser.desktop 2>/dev/null)\"",
            state["next"],
        )
        state["next"] += 1
        rb_file = aqt.parse_value(chunk, "RB_FILE")
        rb_ver = aqt.parse_value(chunk, "RB_VER")
        pkgs = {
            name: aqt.parse_value(chunk, "PKG_" + name)
            for name in ("rigel-browser", "webkit2gtk-4.1", "gtk3", "firefox", "rigel-desktop")
        }
        pkg_text = aqt.clean_text(chunk)
        checks.require(
            f"rigel-browser binary is installed and prints: {rb_ver}",
            rb_file == "yes"
            and rb_ver.startswith("Rigel Browser 0.24.0")
            and "WebKitGTK 4.1" in rb_ver,
            pkg_text,
        )
        checks.require(
            "WebKitGTK 4.1 and GTK 3 engine packages are installed with the browser",
            pkgs["webkit2gtk-4.1"].startswith("webkit2gtk-4.1 2.")
            and pkgs["gtk3"].startswith("gtk3 1:"),
            pkg_text,
        )
        desktop_bin = aqt.parse_value(chunk, "DESKTOP_BIN")
        desktop_ver = aqt.parse_value(chunk, "DESKTOP_VER")
        checks.require(
            "rigel-browser is a separate binary/package; the rigel-desktop binary is still installed",
            pkgs["rigel-browser"] == "NOT_A_PACKAGE"
            and desktop_bin == "yes"
            and "Rigel desktop" in desktop_ver,
            pkg_text,
        )
        checks.require(
            f"Firefox stays installed as the fallback browser ({pkgs['firefox']})",
            pkgs["firefox"].startswith("firefox "),
            pkg_text,
        )
        checks.require(
            "desktop/store entry rigel-browser.desktop exists with Exec=rigel-browser",
            aqt.parse_value(chunk, "DESKTOP_EXEC") == "1"
            and "Name=Rigel Browser" in aqt.parse_value(chunk, "DESKTOP_NAME"),
            pkg_text,
        )

        # 2. No display server on the live framebuffer desktop: plain message.
        chunk = serial.run_command(
            "out=$(su - rigel -c 'env -u DISPLAY -u WAYLAND_DISPLAY rigel-browser --url https://example.com' 2>&1); rc=$?; "
            "printf 'NODISP_RC=%s\\nNODISP_HAS_MSG=%s\\nNODISP_FALLBACK=%s\\n' \"$rc\" "
            "\"$(printf '%s' \"$out\" | grep -c 'no display server found')\" "
            "\"$(printf '%s' \"$out\" | grep -c 'Firefox is the fallback')\"",
            state["next"],
            timeout=20.0,
        )
        state["next"] += 1
        checks.require(
            "launch from Terminal without a display server prints a plain message and exits (code 3)",
            aqt.parse_value(chunk, "NODISP_RC") == "3"
            and aqt.parse_value(chunk, "NODISP_HAS_MSG") == "1"
            and aqt.parse_value(chunk, "NODISP_FALLBACK") == "1",
            aqt.clean_text(chunk),
        )

        # 3. Privacy default and offline behaviour: no request, no hang.
        chunk = serial.run_command(
            "printf 'NET_STATUS=%s\\nBROWSER_NET=%s\\nOPER=%s\\n' "
            "\"$(rigel-net status 2>&1 | head -n1)\" "
            "\"$(rigel-browser --net-status 2>&1 | head -n1)\" "
            "\"$(cat /sys/class/net/$(ls /sys/class/net | grep -v '^lo$' | head -n1)/operstate 2>&1)\"",
            state["next"],
        )
        state["next"] += 1
        checks.require(
            "network is OFF at boot and rigel-browser --net-status agrees (NET OFF)",
            "NET OFF" in aqt.parse_value(chunk, "NET_STATUS")
            and aqt.parse_value(chunk, "BROWSER_NET") == "NET OFF"
            and aqt.parse_value(chunk, "OPER") == "down",
            aqt.clean_text(chunk),
        )

        run_script(serial, state, "offline", OFFLINE_SCRIPT, timeout=90.0)
        # Save the real QEMU/Xvfb offline page screenshot for docs (artifact only).
        OFFLINE_SCREENSHOT_OUT.write_bytes(
            read_guest_file_b64(serial, state, "/tmp/rb-offline.png")
        )
        state["next"] += 1
        # Save the real QEMU/Xvfb new-tab page screenshot for docs (artifact only).
        run_script(serial, state, "home", HOME_SCRIPT, timeout=60.0)
        HOME_SCREENSHOT_OUT.write_bytes(
            read_guest_file_b64(serial, state, "/tmp/rb-home.png")
        )
        state["next"] += 1
        meta = read_guest_file(serial, state, "/tmp/rb-offline.meta")
        state["next"] += 1
        log = read_guest_file(serial, state, "/tmp/rb-offline.log")
        state["next"] += 1
        meta_text = aqt.clean_text(meta)
        log_text = aqt.clean_text(log)
        seconds = aqt.parse_value(meta, "RB_OFFLINE_SECONDS")
        checks.require(
            "network OFF: browser shows the local 'Network is off' page instead of hanging "
            f"({seconds}s to page, no request sent)",
            "RIGEL_BROWSER_OFFLINE url=https://example.com" in log_text
            and "RIGEL_BROWSER_LOADED url=rigel://offline title=Rigel Browser - Network is off" in log_text
            and int(seconds or 999) <= 20
            and aqt.parse_value(meta, "RB_HISTORY_LINES") in ("none", "0"),
            f"{meta_text}\n--- browser log ---\n{log_text}",
        )
        checks.require(
            "network OFF: no history entry was written for the blocked visit",
            aqt.parse_value(meta, "RB_HISTORY_LINES") in ("none", "0"),
            meta_text,
        )
        chunk = serial.run_command(
            "printf 'STILL_UP=%s\\n' \"$(cat /sys/class/net/$(ls /sys/class/net | grep -v '^lo$' | head -n1)/operstate 2>&1)\"; "
            "rigel-browser --net-status",
            state["next"],
        )
        state["next"] += 1
        checks.require(
            "network OFF: link stays down after the offline attempt",
            aqt.parse_value(chunk, "STILL_UP") == "down" and "NET OFF" in aqt.clean_text(chunk),
            aqt.clean_text(chunk),
        )

        # 4. Turn the network on with the real helper and wait for a DHCP lease.
        chunk = serial.run_command(
            "rigel-net on > /tmp/rb-net-on.out 2>&1; rc=$?; printf 'NET_ON_RC=%s\\n' \"$rc\"; cat /tmp/rb-net-on.out",
            state["next"],
            timeout=45.0,
        )
        state["next"] += 1
        net_on_rc = aqt.parse_value(chunk, "NET_ON_RC")
        on_addr = 0
        for _ in range(25):
            on_chunk = serial.run_command(
                "printf 'ON_ADDR=%s\n' \"$(ip -4 -o addr show scope global 2>/dev/null | grep -c 'inet ')\"; "
                "printf 'ON_OPER=%s\n' \"$(cat /sys/class/net/$(ls /sys/class/net | grep -v '^lo$' | head -n1)/operstate 2>&1)\"",
                state["next"],
                timeout=10.0,
            )
            state["next"] += 1
            on_addr = int(aqt.parse_value(on_chunk, "ON_ADDR") or 0)
            if on_addr >= 1:
                break
            time.sleep(1.0)
        checks.require(
            f"rigel-net on gets a real DHCP lease ({on_addr} IPv4 address)",
            net_on_rc == "0" and on_addr >= 1,
            aqt.clean_text(chunk) + "\n" + aqt.clean_text(on_chunk),
        )
        chunk = serial.run_command("rigel-browser --net-status", state["next"])
        state["next"] += 1
        checks.require(
            "rigel-browser --net-status reports NET ON after the lease",
            "NET ON" in aqt.clean_text(chunk),
            aqt.clean_text(chunk),
        )

        # 5. Real page load over HTTPS as user rigel under Xvfb, with screenshot.
        online_started = time.time()
        run_script(serial, state, "online", ONLINE_SCRIPT, timeout=120.0)
        online_elapsed = time.time() - online_started
        meta = read_guest_file(serial, state, "/tmp/rb-online.meta")
        state["next"] += 1
        log = read_guest_file(serial, state, "/tmp/rb-online.log")
        state["next"] += 1
        log_text = aqt.clean_text(log)
        hist = read_guest_file(serial, state, "/home/rigel/.local/share/rigel-browser/history.tsv")
        state["next"] += 1
        hist_text = aqt.clean_text(hist)
        checks.require(
            "network ON: Rigel Browser loads https://example.com with a real page title (Example Domain)",
            "RIGEL_BROWSER_READY engine=webkitgtk-4.1" in log_text
            and "RIGEL_BROWSER_LOADED url=https://example.com/ title=Example Domain" in log_text
            and aqt.parse_value(meta, "RB_ONLINE_USER") == "rigel"
            and aqt.parse_value(meta, "RB_WAYLAND") == "wayland-0",
            f"elapsed {online_elapsed:.1f}s\n--- meta ---\n{aqt.clean_text(meta)}\n--- browser log ---\n{log_text}",
        )
        checks.require(
            "Rigel Browser runs as a real Wayland toplevel in the labwc session (not Xvfb)",
            "engine=webkitgtk-4.1" in log_text
            and "RIGEL_BROWSER_RENDER" in log_text
            and "Xvfb" not in log_text,
            log_text,
        )
        checks.require(
            "real visit is stored in the local plain history file (mode 600, url + title)",
            aqt.parse_value(meta, "RB_HISTORY_MODE") == "600"
            and "https://example.com/" in hist_text
            and "Example Domain" in hist_text
            and "RIGEL_BROWSER_OFFLINE" not in log_text,
            f"meta: {aqt.clean_text(meta)}\nhistory: {hist_text}\nlog: {log_text}",
        )

        # Screenshot from the QEMU display (real DRM/KMS output of the session).
        ppm_path = workdir / "browser-online.ppm"
        aqt.screendump(monitor, ppm_path)
        shot_w, shot_h, rgb = aqt.parse_ppm(ppm_path.read_bytes())
        aqt.write_png(SCREENSHOT_OUT, shot_w, shot_h, rgb)
        png = SCREENSHOT_OUT.read_bytes()
        (
            width,
            height,
            size,
            colours,
            light_page,
            chrome_light,
            chrome_dark,
            chrome_chromatic,
        ) = parse_and_check_png(png)
        checks.require(
            f"screenshot saved to build/rigel-browser.png ({width}x{height}, {size} bytes, "
            f"{colours} sampled colours, {light_page} light page pixels, "
            f"chrome {chrome_light} light / {chrome_dark} dark / {chrome_chromatic} accent-colour pixels)",
            width == 1280
            and height == 800
            and size > 20000
            and colours >= 24
            and light_page > 2000
            and chrome_light >= 20
            and chrome_dark >= 4000
            and chrome_chromatic >= 5,
            f"width={width} height={height} size={size} colours={colours} light_page={light_page} "
            f"chrome_light={chrome_light} chrome_dark={chrome_dark} "
            f"chrome_chromatic={chrome_chromatic}",
        )

        # Close the browser window/process before turning networking off.
        serial.run_command("pkill -u rigel -x rigel-browser 2>/dev/null; sleep 1; true", state["next"])
        state["next"] += 1

        # 6. Turn networking off again and re-check.
        chunk = serial.run_command(
            "rigel-net off > /tmp/rb-net-off.out 2>&1; printf 'NET_OFF_RC=%s\\n' \"$?\"; "
            "rigel-net status 2>&1 | head -n1; rigel-browser --net-status; "
            "printf 'OFF_OPER=%s\\n' \"$(cat /sys/class/net/$(ls /sys/class/net | grep -v '^lo$' | head -n1)/operstate 2>&1)\"",
            state["next"],
        )
        state["next"] += 1
        off_text = aqt.clean_text(chunk)
        checks.require(
            "rigel-net off brings networking down again; rigel-browser --net-status says NET OFF",
            aqt.parse_value(chunk, "NET_OFF_RC") == "0"
            and aqt.parse_value(chunk, "OFF_OPER") == "down"
            and "NET OFF" in off_text,
            off_text,
        )

        serial.pump()
        elapsed = time.time() - started
        print(
            f"  [BIOS] {sum(1 for _, ok in checks.results if ok)}/{len(checks.results)} checks passed in {elapsed:.1f}s",
            flush=True,
        )
        return checks.results
    finally:
        if serial is not None:
            try:
                serial.pump()
                LOG_OUT.write_bytes(bytes(serial.buffer))
            except Exception:  # noqa: BLE001
                pass
            serial.close()
        aqt.stop_qemu(proc)
        shutil.rmtree(workdir, ignore_errors=True)


def main() -> int:
    try:
        if not ISO.is_file():
            raise aqt.TestFailure(f"missing ISO: {ISO} (run scripts/build_arch_iso.sh first)")
        qemu = aqt.find_qemu()
        use_kvm = aqt.kvm_is_usable(qemu)
        accel_args = ["-enable-kvm", "-cpu", "host"] if use_kvm else ["-accel", "tcg,thread=multi"]
    except aqt.TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({ISO.stat().st_size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if use_kvm else 'TCG'}", flush=True)
    try:
        results = run_boot(qemu, accel_args)
    except aqt.TestFailure as exc:
        print(f"\nFAIL: {exc}", file=sys.stderr)
        return 1
    failed = [label for label, ok in results if not ok]
    passed = sum(1 for _, ok in results if ok)
    if failed:
        print("FAIL: failed checks: " + "; ".join(failed), file=sys.stderr)
        return 1
    print(
        f"\nPASS: Rigel Browser QEMU test: {passed}/{len(results)} checks passed; "
        f"screenshot saved to {SCREENSHOT_OUT.relative_to(ROOT)}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
