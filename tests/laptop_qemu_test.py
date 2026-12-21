#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel 0.22 laptop hardware pass.

Boots the real live ISO (build/rigel-arch.iso) under SeaBIOS with the same
devices as the other Arch tests (bochs-display, e1000 user networking with
IPv6 off, serial shell on ttyS0 and QEMU monitor). The test exercises the
laptop features through real guest interfaces:

  * network OFF at boot, then a simulated WPA2 access point (mac80211_hwsim +
    hostapd on wlan1 plus a tiny DHCP server) and the desktop Wi-Fi picker
    (iwd) connecting to RigelTestAP with a saved passphrase and a real IPv4
    default route on wlan0
  * a kernel test_power battery (ACPI batteries are not emulated by QEMU)
    discharged and charging, reflected in the desktop state hook
  * a virtual touchpad via uinput: tap-to-click opens the Settings window,
    touchpad defaults are on, the Natural scroll toggle persists, and
    two-finger scroll gestures are delivered with natural on and off
  * brightness and volume keys via a virtual keyboard -> on-screen indicators
  * lid close -> suspend -> QEMU system_wakeup -> lock screen, wrong password
    rejected, correct password unlocks

Real laptop hardware still needed: physical ACPI battery/lid/keyboard wake,
backlight and audio devices, and real Wi-Fi/BT/GPU firmware. QEMU has no ACPI
battery or S3 wake key source, so test_power and the monitor wake are used.
"""

from __future__ import annotations

import base64
import os
import re
import shlex
import shutil
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import arch_qemu_test as base  # noqa: E402

ROOT = base.ROOT
BUILD = base.BUILD
ISO = BUILD / "rigel-arch.iso"
TEST_DIR = BUILD / "laptop-test"
SERIAL_LOG = TEST_DIR / "serial.log"
QEMU_LOG = TEST_DIR / "qemu.log"

SHELL_TIMEOUT = 420.0
DESKTOP_TIMEOUT = 360.0
WIZARD_TIMEOUT = 150.0
LOG_TIMEOUT = 60.0
STATE_TIMEOUT = 15.0

WIFI_SSID = "RigelTestAP"
WIFI_PASSWORD = "rigelpass"
LOCK_PASSWORD = "rigelpass"

# ---------------------------------------------------------------------------
# Guest-side test helpers (uploaded to /tmp as real Python programs)
# ---------------------------------------------------------------------------

TOUCHPAD_SCRIPT = r'''#!/usr/bin/env python3
import fcntl
import os
import struct
import sys
import time

EV_SYN, EV_KEY, EV_ABS, EV_SW = 0, 1, 3, 5
SYN_REPORT = 0
ABS_X, ABS_Y = 0, 1
ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID = 0x2F, 0x35, 0x36, 0x39
BTN_LEFT, BTN_TOUCH = 0x110, 0x14A
BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP = 0x145, 0x14D
INPUT_PROP_POINTER = 0x00
SW_LID = 0
BUS_USB = 0x03

def _iow(t, nr, size):
    return (1 << 30) | (size << 16) | (ord(t) << 8) | nr

def _io(t, nr):
    return (ord(t) << 8) | nr

UI_DEV_SETUP = _iow('U', 3, 92)
UI_ABS_SETUP = _iow('U', 4, 28)
UI_DEV_CREATE = _io('U', 1)
UI_SET_EVBIT = _iow('U', 100, 4)
UI_SET_KEYBIT = _iow('U', 101, 4)
UI_SET_ABSBIT = _iow('U', 103, 4)
UI_SET_SWBIT = _iow('U', 109, 4)
UI_SET_PROPBIT = _iow('U', 110, 4)

def emit(fd, etype, code, value):
    os.write(fd, struct.pack('=qqHHi', 0, 0, etype, code, int(value)))

def syn(fd):
    emit(fd, EV_SYN, SYN_REPORT, 0)

def create(name, keybits=(), absbits=(), swbits=(), propbits=()):
    fd = os.open('/dev/uinput', os.O_WRONLY | os.O_NONBLOCK)
    for ev in (EV_SYN, EV_KEY, EV_ABS, EV_SW):
        fcntl.ioctl(fd, UI_SET_EVBIT, ev)
    for code in keybits:
        fcntl.ioctl(fd, UI_SET_KEYBIT, code)
    for code, mn, mx in absbits:
        try:
            fcntl.ioctl(fd, UI_ABS_SETUP, struct.pack('=HHiiiiii', code, 0, 0, mn, mx, 0, 0, 12))
        except OSError:
            fcntl.ioctl(fd, UI_SET_ABSBIT, code)
    for code in swbits:
        fcntl.ioctl(fd, UI_SET_SWBIT, code)
    for code in propbits:
        fcntl.ioctl(fd, UI_SET_PROPBIT, code)
    setup = struct.pack('=HHHH80sI', BUS_USB, 0x1209, 0x0001, 1, name.encode()[:80], 0)
    fcntl.ioctl(fd, UI_DEV_SETUP, setup)
    fcntl.ioctl(fd, UI_DEV_CREATE)
    # Give the desktop input hotplug rescan time to open the new event node.
    time.sleep(1.5)
    return fd

def make_touchpad(name='Rigel Test Touchpad', multitouch=False):
    # Real touchpads are multitouch (MT slots); libinput expects the MT axes
    # as well as ABS_X/ABS_Y for a device tagged ID_INPUT_TOUCHPAD.
    absbits = [
        (ABS_X, 0, 2000), (ABS_Y, 0, 2000),
        (ABS_MT_SLOT, 0, 9),
        (ABS_MT_TRACKING_ID, 0, 65535),
        (ABS_MT_POSITION_X, 0, 2000),
        (ABS_MT_POSITION_Y, 0, 2000),
    ]
    # BTN_TOOL_FINGER + INPUT_PROP_POINTER make udev tag the uinput device
    # ID_INPUT_TOUCHPAD so libinput/labwc drives it as a real touchpad.
    return create(name, keybits=(BTN_LEFT, BTN_TOUCH, BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP),
                  absbits=absbits, propbits=(INPUT_PROP_POINTER,))

def main():
    if len(sys.argv) < 2:
        print('usage: rigel_touchpad.py tap DX DY | scroll up|down | lid closed|open | key CODE [repeats]', file=sys.stderr)
        return 2
    mode = sys.argv[1]
    if mode == 'tap':
        import glob
        dx, dy = int(sys.argv[2]), int(sys.argv[3])
        fd = make_touchpad()
        with open('/tmp/touchpad-info.log', 'w') as info:
            for name_path in glob.glob('/sys/class/input/event*/device/name'):
                try:
                    name = open(name_path).read().strip()
                except OSError:
                    continue
                if 'Rigel Test Touchpad' in name:
                    node = '/dev/input/' + name_path.split('/')[4]
                    info.write(f'NODE={node}\n')
                    info.write(os.popen(f'udevadm info -q property -n {node} 2>&1').read())
        x, y = 1000 + dx, 1000 + dy
        emit(fd, EV_ABS, ABS_X, 1000)
        emit(fd, EV_ABS, ABS_Y, 1000)
        emit(fd, EV_ABS, ABS_MT_SLOT, 0)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, 1)
        emit(fd, EV_ABS, ABS_MT_POSITION_X, 1000)
        emit(fd, EV_ABS, ABS_MT_POSITION_Y, 1000)
        syn(fd)
        time.sleep(0.04)
        emit(fd, EV_ABS, ABS_X, x)
        emit(fd, EV_ABS, ABS_Y, y)
        emit(fd, EV_ABS, ABS_MT_SLOT, 0)
        emit(fd, EV_ABS, ABS_MT_POSITION_X, x)
        emit(fd, EV_ABS, ABS_MT_POSITION_Y, y)
        syn(fd)
        time.sleep(0.05)
        emit(fd, EV_KEY, BTN_TOOL_FINGER, 1)
        emit(fd, EV_KEY, BTN_TOUCH, 1)
        syn(fd)
        time.sleep(0.06)
        emit(fd, EV_ABS, ABS_MT_SLOT, 0)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, -1)
        emit(fd, EV_KEY, BTN_TOUCH, 0)
        emit(fd, EV_KEY, BTN_TOOL_FINGER, 0)
        syn(fd)
        time.sleep(1.2)
        return 0
    if mode == 'scroll':
        direction = sys.argv[2] if len(sys.argv) > 2 else 'up'
        fd = make_touchpad(multitouch=True)
        emit(fd, EV_ABS, ABS_MT_SLOT, 0)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, 1)
        emit(fd, EV_ABS, ABS_MT_POSITION_X, 900)
        emit(fd, EV_ABS, ABS_MT_POSITION_Y, 1000)
        syn(fd)
        emit(fd, EV_ABS, ABS_MT_SLOT, 1)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, 2)
        emit(fd, EV_ABS, ABS_MT_POSITION_X, 1100)
        emit(fd, EV_ABS, ABS_MT_POSITION_Y, 1000)
        emit(fd, EV_KEY, BTN_TOOL_DOUBLETAP, 1)
        emit(fd, EV_KEY, BTN_TOUCH, 1)
        syn(fd)
        time.sleep(0.05)
        step = -20 if direction == 'up' else 20
        for i in range(1, 9):
            y = 1000 + step * i
            emit(fd, EV_ABS, ABS_MT_SLOT, 0)
            emit(fd, EV_ABS, ABS_MT_POSITION_Y, y)
            emit(fd, EV_ABS, ABS_MT_SLOT, 1)
            emit(fd, EV_ABS, ABS_MT_POSITION_Y, y)
            syn(fd)
            time.sleep(0.03)
        emit(fd, EV_ABS, ABS_MT_SLOT, 0)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, -1)
        emit(fd, EV_ABS, ABS_MT_SLOT, 1)
        emit(fd, EV_ABS, ABS_MT_TRACKING_ID, -1)
        emit(fd, EV_KEY, BTN_TOUCH, 0)
        emit(fd, EV_KEY, BTN_TOOL_DOUBLETAP, 0)
        syn(fd)
        time.sleep(1.0)
        return 0
    if mode == 'lid':
        closed = (len(sys.argv) < 3 or sys.argv[2] != 'open')
        fd = create('Rigel Test Lid Switch', keybits=(), absbits=(), swbits=(SW_LID,))
        emit(fd, EV_SW, SW_LID, 1 if closed else 0)
        syn(fd)
        time.sleep(3.0)
        return 0
    if mode == 'key':
        code = int(sys.argv[2])
        repeats = int(sys.argv[3]) if len(sys.argv) > 3 else 4
        fd = create('Rigel Test Keyboard', keybits=(code,), absbits=())
        for i in range(repeats):
            emit(fd, EV_KEY, code, 1)
            syn(fd)
            time.sleep(0.06)
            emit(fd, EV_KEY, code, 0)
            syn(fd)
            if i + 1 < repeats:
                # Refresh the on-screen indicator while the test reads state.
                time.sleep(0.65)
        time.sleep(0.8)
        return 0
    print('unknown mode: ' + mode, file=sys.stderr)
    return 2

if __name__ == '__main__':
    sys.exit(main())
'''

DHCP_SCRIPT = r'''#!/usr/bin/env python3
"""Tiny DHCPv4 server for the simulated mac80211_hwsim access point."""
import socket
import struct
import sys
import time

iface = sys.argv[1] if len(sys.argv) > 1 else 'wlan1'
server_ip = '10.42.0.1'
lease_ip = '10.42.0.10'
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
sock.bind(('', 67))
sock.settimeout(1.0)
# Broadcast replies need a route out of the AP interface; bind a separate
# transmit socket to wlan1 (binding the receive socket to a device hides the
# broadcast DISCOVER on this kernel).
tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
tx.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
try:
    tx.bind(('10.42.0.1', 0))
except OSError:
    pass
print('dhcp ready on ' + iface, flush=True)

def dhcp_type(data):
    i = 240
    while i < len(data):
        code = data[i]
        if code == 0:
            i += 1
            continue
        if code == 255 or i + 1 >= len(data):
            break
        ln = data[i + 1]
        val = data[i + 2:i + 2 + ln]
        if code == 53 and val:
            return val[0]
        i += 2 + ln
    return None

while True:
    try:
        data, addr = sock.recvfrom(4096)
    except socket.timeout:
        continue
    except OSError:
        break
    if len(data) < 240 or data[0] != 1:
        print('dhcp ignore len=%d from=%s:%s' % (len(data), addr[0], addr[1]), flush=True)
        continue
    mtype = dhcp_type(data)
    print('dhcp recv type=%s from=%s:%s' % (mtype, addr[0], addr[1]), flush=True)
    if mtype not in (1, 3):  # DISCOVER / REQUEST
        continue
    xid = struct.unpack('!I', data[4:8])[0]
    chaddr = data[28:44]
    reply_type = 2 if mtype == 1 else 5  # OFFER / ACK
    header = struct.pack(
        '!BBBBIHH4s4s4s4s16s64s128s',
        2, 1, 6, 0, xid, 0, 0x8000,
        b'\0' * 4,
        socket.inet_aton(lease_ip),
        socket.inet_aton(server_ip),
        b'\0' * 4,
        chaddr,
        b'\0' * 64,
        b'\0' * 128,
    )
    opts = (
        bytes([53, 1, reply_type, 54, 4]) + socket.inet_aton(server_ip)
        + bytes([51, 4]) + struct.pack('!I', 3600)
        + bytes([1, 4]) + socket.inet_aton('255.255.255.0')
        + bytes([3, 4]) + socket.inet_aton(server_ip)
        + bytes([6, 4]) + socket.inet_aton(server_ip)
        + bytes([255])
    )
    pkt = header + b'\x63\x82\x53\x63' + opts
    pkt += b'\0' * max(0, 300 - len(pkt))
    try:
        tx.sendto(pkt, ('255.255.255.255', 68))
        print('dhcp reply type=%d to %s:%s' % (reply_type, addr[0], addr[1]), flush=True)
    except OSError as exc:
        print('dhcp send error: %s' % exc, flush=True)
'''


class TestFailure(Exception):
    pass


# ---------------------------------------------------------------------------
# Serial helper wrappers
# ---------------------------------------------------------------------------

_TOKEN_COUNTER = 0


def next_token(prefix: str = "laptop") -> str:
    global _TOKEN_COUNTER
    _TOKEN_COUNTER += 1
    return f"{prefix}-{int(time.time() * 1000)}-{_TOKEN_COUNTER}"


def run(serial: base.UnixSerial, state: dict[str, int], command: str, timeout: float = 30.0) -> bytes:
    chunk = serial.run_command(command, state["next"], timeout=timeout)
    state["next"] += 1
    return chunk


def as_rigel(command: str) -> str:
    return "su - rigel -c " + shlex.quote(command)


def write_guest_file(serial: base.UnixSerial, state: dict[str, int], path: str, content: str, mode: str = "644") -> None:
    """Upload a file through the serial shell in safe base64 chunks."""
    encoded = base64.b64encode(content.encode("utf-8")).decode("ascii")
    run(serial, state, "rm -f /tmp/rigel_upload.b64", timeout=10.0)
    for offset in range(0, len(encoded), 1800):
        chunk = encoded[offset:offset + 1800]
        run(serial, state, f"printf '%s' {shlex.quote(chunk)} >> /tmp/rigel_upload.b64", timeout=10.0)
    chunk = run(
        serial,
        state,
        f"base64 -d /tmp/rigel_upload.b64 > {shlex.quote(path)}; "
        f"chmod {mode} {shlex.quote(path)}; rm -f /tmp/rigel_upload.b64; "
        f"printf 'UPLOAD_OK=%s\\n' \"$(test -f {shlex.quote(path)}; echo $?)\"",
        timeout=15.0,
    )
    if base.parse_value(chunk, "UPLOAD_OK") != "0":
        raise TestFailure(f"failed to upload {path}: {base.clean_text(chunk)}")


def start_guest_bg(serial: base.UnixSerial, state: dict[str, int], command: str) -> int:
    chunk = run(
        serial,
        state,
        f"{command} >/tmp/rigel_bg.log 2>&1 & printf 'BG_PID=%s\\n' $!",
        timeout=15.0,
    )
    pid = base.parse_int(chunk, "BG_PID")
    if pid <= 0:
        raise TestFailure(f"could not start background command {command!r}: {base.clean_text(chunk)}")
    return pid


def wait_pid_gone(serial: base.UnixSerial, state: dict[str, int], pid: int, timeout: float = 15.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        chunk = run(
            serial,
            state,
            f"if [ ! -d /proc/{pid} ] || grep -q '^State:.*Z' /proc/{pid}/status 2>/dev/null; "
            f"then printf 'BG_GONE=1\\n'; else printf 'BG_GONE=0\\n'; fi",
            timeout=8.0,
        )
        if base.parse_value(chunk, "BG_GONE") == "1":
            return
        time.sleep(0.25)
    raise TestFailure(f"background guest process {pid} did not exit within {timeout:.0f}s")


def laptop_state(serial: base.UnixSerial, state: dict[str, int], timeout: float = STATE_TIMEOUT) -> dict[str, str]:
    """Read /tmp/rigel-laptop-state.txt using the documented state hook."""
    token = next_token("laptop-state")
    run(
        serial,
        state,
        "rm -f /tmp/rigel-laptop-state.txt /tmp/rigel-laptop-state.request; "
        f"printf '%s' {shlex.quote(token)} > /tmp/rigel-laptop-state.request",
        timeout=10.0,
    )
    deadline = time.time() + timeout
    ready = False
    while time.time() < deadline:
        chunk = run(
            serial,
            state,
            "test -f /tmp/rigel-laptop-state.txt; printf 'LAPTOP_STATE_READY=%s\\n' $?",
            timeout=8.0,
        )
        if base.parse_value(chunk, "LAPTOP_STATE_READY") == "0":
            ready = True
            break
        time.sleep(0.2)
    chunk = run(
        serial,
        state,
        "printf '__RIGEL_LAPTOP_STATE_BEGIN__\\n'; cat /tmp/rigel-laptop-state.txt 2>/dev/null; "
        "printf '\\n__RIGEL_LAPTOP_STATE_END__\\n'",
        timeout=8.0,
    )
    text = base.strip_terminal_noise(chunk)
    begin = text.rfind("__RIGEL_LAPTOP_STATE_BEGIN__")
    end = text.rfind("__RIGEL_LAPTOP_STATE_END__")
    body = text[begin + len("__RIGEL_LAPTOP_STATE_BEGIN__"):end] if begin >= 0 and end > begin else ""
    data: dict[str, str] = {}
    for line in body.splitlines():
        line = line.strip()
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        data[key.strip()] = value.strip()
    if not ready and not data:
        data["READY"] = "0"
    return data


def wait_laptop_state(serial: base.UnixSerial, state: dict[str, int], predicate, timeout: float = STATE_TIMEOUT, interval: float = 0.4) -> tuple[bool, dict[str, str]]:
    deadline = time.time() + timeout
    last: dict[str, str] = {}
    while time.time() < deadline:
        last = laptop_state(serial, state, timeout=8.0)
        if last and predicate(last):
            return True, last
        time.sleep(interval)
    return False, last


def wait_log_regex(
    serial: base.UnixSerial,
    state: dict[str, int],
    pattern: str,
    timeout: float = LOG_TIMEOUT,
    min_count: int = 1,
) -> int:
    deadline = time.time() + timeout
    count = 0
    while time.time() < deadline:
        chunk = run(
            serial,
            state,
            f"n=$(grep -E -c -- {shlex.quote(pattern)} /tmp/rigel-desktop.log 2>/dev/null || true); "
            "printf 'RIGEL_LOG_COUNT=%s\\n' \"${n:-0}\"",
            timeout=10.0,
        )
        count = base.parse_int(chunk, "RIGEL_LOG_COUNT")
        if count >= min_count:
            return count
        time.sleep(0.3)
    raise TestFailure(
        f"timed out waiting for desktop log regex {pattern!r} (x{min_count}); last count {count}\n"
        f"--- desktop log tail ---\n" + base.desktop_log_tail(serial, state, 60)
    )


def count_log_regex(serial: base.UnixSerial, state: dict[str, int], pattern: str) -> int:
    chunk = run(
        serial,
        state,
        f"n=$(grep -E -c -- {shlex.quote(pattern)} /tmp/rigel-desktop.log 2>/dev/null || true); "
        "printf 'RIGEL_LOG_COUNT=%s\\n' \"${n:-0}\"",
        timeout=10.0,
    )
    return base.parse_int(chunk, "RIGEL_LOG_COUNT")


def last_log_match(serial: base.UnixSerial, state: dict[str, int], pattern: str, regex: str) -> str:
    chunk = run(
        serial,
        state,
        f"grep -E -- {shlex.quote(pattern)} /tmp/rigel-desktop.log 2>/dev/null | tail -n 1 || true",
        timeout=10.0,
    )
    text = base.strip_terminal_noise(chunk)
    match = re.search(regex, text)
    return match.group(1) if match and match.groups() else ""


def wait_for_desktop_log_any(
    serial: base.UnixSerial,
    state: dict[str, int],
    needles: list[str],
    timeout: float,
) -> int:
    deadline = time.time() + timeout
    counts = [0 for _ in needles]
    while time.time() < deadline:
        parts = []
        for i, needle in enumerate(needles):
            parts.append(
                f"n{i}=$(grep -F -c -- {shlex.quote(needle)} /tmp/rigel-desktop.log 2>/dev/null || true)"
            )
        parts.append(
            "printf '"
            + "".join(f"RIGEL_COUNT_{i}=%s\\n" for i in range(len(needles)))
            + "' "
            + " ".join(f'"${{n{i}}}"' for i in range(len(needles)))
        )
        chunk = run(serial, state, "; ".join(parts), timeout=15.0)
        counts = [base.parse_int(chunk, f"RIGEL_COUNT_{i}") for i in range(len(needles))]
        for i, value in enumerate(counts):
            if value >= 1:
                return i
        time.sleep(0.6)
    raise TestFailure(
        f"timed out after {timeout:.0f}s waiting for any desktop log line {needles!r}; last counts {counts}\n"
        f"--- desktop log tail ---\n" + base.desktop_log_tail(serial, state, 50)
    )


def finish_first_boot_wizard(
    serial: base.UnixSerial,
    monitor: base.QemuMonitor,
    state: dict[str, int],
    checks: base.Checks,
) -> None:
    """Complete the default offline Basics wizard if first boot opened it."""
    which = wait_for_desktop_log_any(
        serial,
        state,
        ["Rigel Setup: opened (first boot)", "Rigel Setup: skipped (setup file exists)"],
        WIZARD_TIMEOUT,
    )
    if which == 1:
        checks.record("first-boot wizard skipped (setup file already present)", True)
        return
    base.wait_desktop_log(serial, state, "Rigel Setup: step=welcome", 30)
    base.send_monitor_key(monitor, "ret", 0.8)  # Welcome -> Network
    base.wait_desktop_log(serial, state, "Rigel Setup: step=network", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # keep "Keep it offline"
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=coding", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # keep "Just the basics"
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=agents", 45)
    base.send_monitor_key(monitor, "up", 0.8)   # wrap to Continue
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=privacy", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # Install / Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=finish", 90)
    base.send_monitor_key(monitor, "ret", 0.8)  # Close Finish
    base.wait_desktop_log(serial, state, "Rigel Setup: finished", 45)
    checks.record("first-boot wizard completed offline (default Basics) and closed", True)


def save_png(
    checks: base.Checks,
    monitor: base.QemuMonitor,
    workdir: Path,
    png_path: Path,
    label: str,
    min_light: int = 0,
    min_distinct: int = 16,
) -> dict:
    """Capture a real QEMU screendump and require the Windows 11 theme look.

    Surfaces are dark grey, text is near-white (>= 235), and the accent blue /
    gradient wallpaper gives strong colour pixels (channel spread >= 24).
    """
    info = base.capture_screen(monitor, workdir, png_path)
    total = info["width"] * info["height"]
    # Dim pixels (any hue, max channel < 110) cover wallpaper-backed screens
    # such as the lock screen; neutral dark grey surfaces still count via dark.
    rgb = info.get("rgb", b"")
    dim = sum(
        1
        for i in range(0, len(rgb) - 2, 3)
        if max(rgb[i], rgb[i + 1], rgb[i + 2]) < 110
    )
    ok = (
        info["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and info["width"] >= 1024
        and info["height"] >= 768
        and info["distinct"] >= min_distinct
        and (info["dark"] >= total // 4 or dim >= total // 2)
        and info["light"] >= min_light
        and info["chromatic"] > 0
    )
    checks.require(
        f"{label}: real QEMU screendump saved as valid PNG ({png_path.name}, "
        f"{info['width']}x{info['height']}, {info['distinct']} colours, "
        f"{info['light']} light pixels, {info['chromatic']} accent/colour pixels)",
        ok,
        f"stats={{width:{info['width']}, height:{info['height']}, distinct:{info['distinct']}, "
        f"light:{info['light']}, dark:{info['dark']}, chromatic:{info['chromatic']}, dim:{dim}}}",
    )
    return info


# ---------------------------------------------------------------------------
# Feature checks
# ---------------------------------------------------------------------------

def check_network_off(serial: base.UnixSerial, state: dict[str, int], checks: base.Checks) -> None:
    chunk = run(
        serial,
        state,
        "printf 'GLOBAL_ADDR=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"; "
        "printf 'IPV4_ROUTES=%s\\n' \"$(ip -4 route 2>/dev/null | wc -l)\"; "
        "printf 'DEFAULT_ROUTES=%s\\n' \"$(ip -4 route 2>/dev/null | grep -c '^default' || true)\"; "
        "printf 'IWD_STATE=%s\\n' \"$(systemctl is-active iwd 2>/dev/null || true)\"; "
        "printf 'NET_PROCS=%s\\n' \"$(ps -eo comm= | grep -Ec '^(dhcpcd|iwd|NetworkManager|systemd-networkd|systemd-network)$' || true)\"; "
        "rigel-net status 2>&1 | tr '\\n' ' '; printf '\\n'",
    )
    text = base.strip_terminal_noise(chunk).lower()
    checks.require(
        "network is OFF at boot (no global IPv4 address, no IPv4 route, no default route, iwd/dhcpcd not running)",
        base.parse_int(chunk, "GLOBAL_ADDR") == 0
        and base.parse_int(chunk, "IPV4_ROUTES") == 0
        and base.parse_int(chunk, "DEFAULT_ROUTES") == 0
        and base.parse_value(chunk, "IWD_STATE") in ("inactive", "unknown", "")
        and base.parse_int(chunk, "NET_PROCS") == 0
        and ("off" in text or "down" in text),
        base.clean_text(chunk),
    )


def check_battery(serial: base.UnixSerial, monitor: base.QemuMonitor, state: dict[str, int], checks: base.Checks, workdir: Path) -> None:
    chunk = run(
        serial,
        state,
        "modprobe -r test_power 2>/dev/null || true; "
        "modprobe test_power battery_capacity=72 battery_status=discharging ac_online=off; "
        "printf 'MODPROBE_RC=%s\\n' $?; "
        "printf 'BAT_CAP=%s\\n' \"$(cat /sys/class/power_supply/test_battery/capacity 2>/dev/null || true)\"; "
        "printf 'BAT_STATUS=%s\\n' \"$(cat /sys/class/power_supply/test_battery/status 2>/dev/null || true)\"; "
        "printf 'AC_ONLINE=%s\\n' \"$(cat /sys/class/power_supply/test_ac/online 2>/dev/null || true)\"",
        timeout=25.0,
    )
    sysfs_ok = (
        base.parse_value(chunk, "MODPROBE_RC") == "0"
        and base.parse_int(chunk, "BAT_CAP") == 72
        and base.parse_value(chunk, "BAT_STATUS") == "Discharging"
        and base.parse_value(chunk, "AC_ONLINE") == "0"
    )
    checks.require(
        "kernel test_power supplies a test battery at 72% Discharging with AC offline (QEMU has no ACPI battery device)",
        sysfs_ok,
        base.clean_text(chunk),
    )
    ok, st = wait_laptop_state(
        serial,
        state,
        lambda s: s.get("BATTERY_PRESENT") == "1"
        and s.get("BATTERY_PERCENT") == "72"
        and s.get("BATTERY_STATUS", "").lower().startswith("discharg")
        and s.get("AC_ONLINE") == "0",
        timeout=15.0,
    )
    checks.require(
        "desktop reads the test battery and taskbar state hook reports BATTERY_PRESENT=1, 72%, Discharging, AC_ONLINE=0",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "battery-discharging.png", "desktop with discharging battery indicator", min_light=500)

    chunk = run(
        serial,
        state,
        "modprobe -r test_power 2>/dev/null || true; "
        "modprobe test_power battery_capacity=85 battery_status=charging ac_online=on; "
        "printf 'MODPROBE_RC=%s\\n' $?; "
        "printf 'BAT_CAP=%s\\n' \"$(cat /sys/class/power_supply/test_battery/capacity 2>/dev/null || true)\"; "
        "printf 'BAT_STATUS=%s\\n' \"$(cat /sys/class/power_supply/test_battery/status 2>/dev/null || true)\"; "
        "printf 'AC_ONLINE=%s\\n' \"$(cat /sys/class/power_supply/test_ac/online 2>/dev/null || true)\"",
        timeout=25.0,
    )
    checks.require(
        "test battery reloads as 85% Charging with AC online",
        base.parse_value(chunk, "MODPROBE_RC") == "0"
        and base.parse_int(chunk, "BAT_CAP") == 85
        and base.parse_value(chunk, "BAT_STATUS") == "Charging"
        and base.parse_value(chunk, "AC_ONLINE") == "1",
        base.clean_text(chunk),
    )
    ok, st = wait_laptop_state(
        serial,
        state,
        lambda s: s.get("BATTERY_PRESENT") == "1"
        and s.get("BATTERY_PERCENT") == "85"
        and s.get("BATTERY_STATUS", "").lower().startswith("charg")
        and s.get("AC_ONLINE") == "1",
        timeout=15.0,
    )
    checks.require(
        "desktop battery indicator updates to 85%, Charging, AC_ONLINE=1 (percent plus charging state)",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "battery-charging.png", "desktop with charging battery indicator", min_light=500)


def start_simulated_ap(serial: base.UnixSerial, state: dict[str, int], checks: base.Checks) -> None:
    chunk = run(
        serial,
        state,
        "systemctl stop iwd 2>/dev/null || true; pkill -x iwd 2>/dev/null || true; "
        "modprobe mac80211_hwsim radios=2; printf 'HWSIM_RC=%s\\n' $?; "
        "for i in $(seq 1 40); do [ -d /sys/class/net/wlan0 ] && [ -d /sys/class/net/wlan1 ] && break; sleep 0.25; done; "
        "ip link set wlan0 up; ip link set wlan1 up; "
        "printf 'WLAN0=%s\\nWLAN1=%s\\n' \"$(test -d /sys/class/net/wlan0; echo $?)\" \"$(test -d /sys/class/net/wlan1; echo $?)\"",
        timeout=30.0,
    )
    checks.require(
        "mac80211_hwsim creates two wireless radios (wlan0 station, wlan1 for the simulated AP)",
        base.parse_value(chunk, "HWSIM_RC") == "0"
        and base.parse_value(chunk, "WLAN0") == "0"
        and base.parse_value(chunk, "WLAN1") == "0",
        base.clean_text(chunk),
    )
    hostapd_conf = (
        "interface=wlan1\n"
        "driver=nl80211\n"
        f"ssid={WIFI_SSID}\n"
        "hw_mode=g\n"
        "channel=6\n"
        "wpa=2\n"
        f"wpa_passphrase={WIFI_PASSWORD}\n"
        "wpa_key_mgmt=WPA-PSK\n"
        "wpa_pairwise=CCMP\n"
        "rsn_pairwise=CCMP\n"
        "auth_algs=1\n"
        "ignore_broadcast_ssid=0\n"
    )
    write_guest_file(serial, state, "/tmp/hostapd.conf", hostapd_conf, mode="600")
    chunk = run(
        serial,
        state,
        "hostapd -B /tmp/hostapd.conf >/tmp/hostapd.out 2>/tmp/hostapd.log; printf 'HOSTAPD_RC=%s\\n' $?; "
        "for i in $(seq 1 40); do iw dev wlan1 info 2>/dev/null | grep -q 'type AP' && break; sleep 0.25; done; "
        "printf 'AP_TYPE=%s\\n' \"$(iw dev wlan1 info 2>/dev/null | awk '/type /{print $2; exit}')\"",
        timeout=30.0,
    )
    checks.require(
        "hostapd starts a WPA2 access point on wlan1 (iw reports type AP)",
        base.parse_value(chunk, "HOSTAPD_RC") == "0" and base.parse_value(chunk, "AP_TYPE") == "AP",
        base.clean_text(chunk) + "\n--- hostapd log ---\n" + base.strip_terminal_noise(
            run(serial, state, "cat /tmp/hostapd.log 2>/dev/null | tail -n 20", timeout=10.0)
        ),
    )

    write_guest_file(serial, state, "/tmp/rigel_dhcp.py", DHCP_SCRIPT, mode="755")
    chunk = run(
        serial,
        state,
        "ip addr replace 10.42.0.1/24 dev wlan1 2>/dev/null || true; ip link set wlan1 up; "
        "ip route replace 255.255.255.255/32 dev wlan1 src 10.42.0.1 2>/dev/null || true; "
        "printf 'WLAN1_ADDR=%s\\n' \"$(ip -4 -o addr show dev wlan1 2>/dev/null | grep -c 'inet 10.42.0.1/' || true)\"",
        timeout=15.0,
    )
    dhcp_pid = start_guest_bg(serial, state, "python3 /tmp/rigel_dhcp.py wlan1")
    time.sleep(0.5)
    chunk2 = run(
        serial,
        state,
        f"if [ -d /proc/{dhcp_pid} ]; then printf 'DHCP_ALIVE=1\\n'; else printf 'DHCP_ALIVE=0\\n'; fi; "
        "printf 'WLAN0_ADDR=%s\\n' \"$(ip -4 -o addr show dev wlan0 2>/dev/null | wc -l)\"; "
        "printf 'DEFAULT_ROUTES=%s\\n' \"$(ip -4 route 2>/dev/null | grep -c '^default' || true)\"; "
        "printf 'IWD_STATE=%s\\n' \"$(systemctl is-active iwd 2>/dev/null || true)\"",
        timeout=10.0,
    )
    checks.require(
        "simulated AP has a DHCP server on 10.42.0.1/24; guest network is still OFF before the picker opens",
        base.parse_value(chunk, "WLAN1_ADDR") == "1"
        and base.parse_value(chunk2, "DHCP_ALIVE") == "1"
        and base.parse_int(chunk2, "WLAN0_ADDR") == 0
        and base.parse_int(chunk2, "DEFAULT_ROUTES") == 0
        and base.parse_value(chunk2, "IWD_STATE") in ("inactive", "unknown", ""),
        base.clean_text(chunk) + "\n" + base.clean_text(chunk2) + "\n--- dhcp log ---\n" + base.strip_terminal_noise(
            run(serial, state, "cat /tmp/rigel_dhcp.log 2>/dev/null | tail -n 20", timeout=10.0)
        ),
    )


def check_touchpad(serial: base.UnixSerial, monitor: base.QemuMonitor, state: dict[str, int], checks: base.Checks, workdir: Path) -> None:
    chunk = run(
        serial,
        state,
        "modprobe uinput; printf 'UINPUT_RC=%s\\n' $?; printf 'UINPUT_NODE=%s\\n' \"$(test -e /dev/uinput; echo $?)\"",
        timeout=15.0,
    )
    checks.require(
        "uinput module is available for virtual touchpad and lid input",
        base.parse_value(chunk, "UINPUT_RC") == "0" and base.parse_value(chunk, "UINPUT_NODE") == "0",
        base.clean_text(chunk),
    )
    write_guest_file(serial, state, "/tmp/rigel_touchpad.py", TOUCHPAD_SCRIPT, mode="755")

    # Move the pointer to (0, 0) with the PS/2 mouse, then let the virtual
    # touchpad tap land on the Settings taskbar button. The framebuffer
    # desktop is 1280x800; the centred taskbar has 40x40 buttons with pitch 46
    # (x0=(1280-270)/2=505, Settings is button 5 at x0+250=755, centre y=774).
    base.pointer_to(monitor, 0, 0)
    time.sleep(0.25)
    chunk = run(
        serial,
        state,
        "python3 /tmp/rigel_touchpad.py tap 755 774 >/tmp/touchpad-tap.log 2>&1; "
        "printf 'TAP_RC=%s\\n' $?; tail -n 10 /tmp/touchpad-tap.log",
        timeout=25.0,
    )
    checks.require(
        "virtual touchpad uinput helper ran and exited 0",
        base.parse_value(chunk, "TAP_RC") == "0",
        base.clean_text(chunk),
    )
    base.wait_desktop_log(serial, state, "Rigel touchpad: detected Rigel Test Touchpad", 20)
    checks.record("desktop detects the virtual touchpad via input hotplug ('Rigel Test Touchpad')", True)
    base.wait_desktop_log(serial, state, "Rigel touchpad: tap click at 755,774", 20)
    checks.record("tap-to-click synthesizes a real left click at the tapped position (755,774)", True)
    save_png(checks, monitor, workdir, TEST_DIR / "touchpad-tap.png", "desktop after the virtual touchpad tap", min_light=0, min_distinct=16)
    info_chunk = run(serial, state, "grep -E 'ID_INPUT_TOUCHPAD=' /tmp/touchpad-info.log | head -n 1", timeout=10.0)
    checks.require(
        "uinput touchpad is tagged ID_INPUT_TOUCHPAD=1 by udev (libinput/labwc drives it)",
        "ID_INPUT_TOUCHPAD=1" in base.clean_text(info_chunk),
        base.clean_text(info_chunk),
    )
    base.wait_desktop_log(serial, state, "Rigel Settings: opened", 20)
    checks.record("tap-to-click on the Settings taskbar button opens the Settings window", True)

    ok, st = wait_laptop_state(
        serial,
        state,
        lambda s: s.get("TOUCHPAD_FOUND") == "1"
        and s.get("TAP_TO_CLICK") == "1"
        and s.get("TWO_FINGER_SCROLL") == "1"
        and s.get("NATURAL_SCROLL") == "1",
        timeout=20.0,
    )
    checks.require(
        "touchpad defaults are ON for tap-to-click, two-finger scroll and natural scroll",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "settings-touchpad.png", "Settings window with Wi-Fi picker and touchpad toggles", min_light=500)

    # Settings opens with focus in Wi-Fi. Tab -> Touchpad; Down,Down -> Natural scroll.
    base.send_monitor_key(monitor, "tab", 0.35)
    base.send_monitor_key(monitor, "down", 0.25)
    base.send_monitor_key(monitor, "down", 0.25)
    base.send_monitor_key(monitor, "spc", 0.5)
    base.wait_desktop_log(
        serial,
        state,
        "Rigel touchpad: setting tap_to_click=1 two_finger_scroll=1 natural_scroll=0",
        20,
    )
    ok, st = wait_laptop_state(serial, state, lambda s: s.get("NATURAL_SCROLL") == "0", timeout=12.0)
    checks.require(
        "Settings toggle turns Natural scroll OFF (log line and persisted state NATURAL_SCROLL=0)",
        ok and st.get("TAP_TO_CLICK") == "1" and st.get("TWO_FINGER_SCROLL") == "1",
        f"state={st}",
    )

    # Two-finger scroll with natural scroll OFF.
    chunk = run(
        serial,
        state,
        "python3 /tmp/rigel_touchpad.py scroll up >/tmp/touchpad-scroll0.log 2>&1; "
        "printf 'SCROLL0_RC=%s\\n' $?; tail -n 10 /tmp/touchpad-scroll0.log",
        timeout=25.0,
    )
    checks.require(
        "virtual two-finger scroll gesture helper ran and exited 0 (natural off)",
        base.parse_value(chunk, "SCROLL0_RC") == "0",
        base.clean_text(chunk),
    )
    wait_log_regex(serial, state, r"Rigel touchpad: two-finger scroll delta=-?[1-9][0-9]* natural=0", timeout=15.0)
    checks.record("two-finger scroll produces a non-zero scroll delta in the desktop log with natural=0", True)

    # Toggle Natural scroll back ON and repeat the gesture.
    base.send_monitor_key(monitor, "spc", 0.5)
    base.wait_desktop_log(
        serial,
        state,
        "Rigel touchpad: setting tap_to_click=1 two_finger_scroll=1 natural_scroll=1",
        20,
    )
    ok, st = wait_laptop_state(serial, state, lambda s: s.get("NATURAL_SCROLL") == "1", timeout=12.0)
    checks.require("Settings toggle turns Natural scroll back ON (NATURAL_SCROLL=1)", ok, f"state={st}")
    chunk = run(
        serial,
        state,
        "python3 /tmp/rigel_touchpad.py scroll up >/tmp/touchpad-scroll1.log 2>&1; "
        "printf 'SCROLL1_RC=%s\\n' $?; tail -n 10 /tmp/touchpad-scroll1.log",
        timeout=25.0,
    )
    checks.require(
        "virtual two-finger scroll gesture helper ran and exited 0 (natural on)",
        base.parse_value(chunk, "SCROLL1_RC") == "0",
        base.clean_text(chunk),
    )
    wait_log_regex(serial, state, r"Rigel touchpad: two-finger scroll delta=-?[1-9][0-9]* natural=1", timeout=15.0)
    checks.record("two-finger scroll produces a non-zero scroll delta with natural=1 (default gesture behavior)", True)


def check_wifi(serial: base.UnixSerial, monitor: base.QemuMonitor, state: dict[str, int], checks: base.Checks, workdir: Path) -> None:
    # Focus is on Touchpad after the touchpad checks; the tab order is now
    # Wi-Fi -> Touchpad -> Appearance -> Wi-Fi, so two Tabs return to Wi-Fi,
    # then R forces a fresh scan against the running simulated AP.
    base.send_monitor_key(monitor, "tab", 0.35)
    base.send_monitor_key(monitor, "tab", 0.35)
    base.send_monitor_key(monitor, "r", 0.35)
    wait_log_regex(serial, state, r"Rigel Wi-Fi: networks=[1-9][0-9]*", timeout=45.0)
    checks.record("opening/refreshing the Wi-Fi picker starts Wi-Fi (iwd) and lists at least one network", True)

    # iwd takes ownership of every wlan netdev when it starts, including the
    # simulated AP's wlan1, and clears its IPv4 address. Restore the AP's
    # test address and limited-broadcast route so its DHCP server can reply.
    run(
        serial,
        state,
        "ip link set wlan0 up; "
        "ip addr replace 10.42.0.1/24 dev wlan1; ip link set wlan1 up; "
        "ip route replace 255.255.255.255/32 dev wlan1 src 10.42.0.1",
        timeout=10.0,
    )

    # RigelTestAP is the only simulated AP, so the first network is selected.
    base.send_monitor_key(monitor, "ret", 0.6)
    base.wait_desktop_log(serial, state, f"Rigel Wi-Fi: password for {WIFI_SSID}", 25)
    checks.record(f"selecting secured network {WIFI_SSID} asks for its password", True)

    base.type_monitor_text(monitor, WIFI_PASSWORD, delay=0.13)
    base.send_monitor_key(monitor, "ret", 0.6)
    try:
        match_count = wait_log_regex(
            serial,
            state,
            rf"Rigel Wi-Fi: connected SSID={WIFI_SSID} IP=[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+",
            timeout=100.0,
        )
    except Exception:
        diag = run(
            serial,
            state,
            "echo '---PS'; ps -eo user,comm | grep -E 'iwd|hostapd|dhcpcd|rigel-desktop'; "
            "echo '---IWCTL'; iwctl station wlan0 show 2>&1 | tail -20; "
            "echo '---NETS'; iwctl station wlan0 get-networks 2>&1 | tail -8; "
            "echo '---PSK'; ls -l /var/lib/iwd/ 2>&1; cat /var/lib/iwd/RigelTestAP.psk 2>&1 | sed 's/^Passphrase=.*/Passphrase=<redacted>/' ; "
            "echo '---HOSTAPD'; tail -20 /tmp/hostapd.log 2>&1; "
            "echo '---IW'; iw dev wlan0 link 2>&1; iw dev wlan1 info 2>&1 | head -6; "
            "echo '---DESKTOP'; tail -15 /tmp/rigel-desktop.log",
            timeout=15.0,
        )
        print(base.clean_text(diag), flush=True)
        psk = run(serial, state, "cat /var/lib/iwd/RigelTestAP.psk 2>/dev/null | grep -c '^Passphrase=rigelpass$'", timeout=10.0)
        print("PSK_MATCHES_RIGELPASS=" + base.clean_text(psk).strip(), flush=True)
        raise
    ip = last_log_match(
        serial,
        state,
        r"Rigel Wi-Fi: connected SSID=",
        rf"connected SSID={re.escape(WIFI_SSID)} IP=([0-9.]+)",
    )
    checks.require(
        f"picker connects to the simulated WPA2 AP and logs SSID={WIFI_SSID} with IP={ip or '?'}",
        match_count >= 1 and re.fullmatch(r"\d+\.\d+\.\d+\.\d+", ip or "") is not None and ip != "0.0.0.0",
        f"ip={ip!r}\n--- desktop log tail ---\n" + base.desktop_log_tail(serial, state, 60),
    )

    ok, st = wait_laptop_state(serial, state, lambda s: s.get("WIFI_CONNECTED") == WIFI_SSID, timeout=15.0)
    checks.require(
        f"desktop state hook reports WIFI_CONNECTED={WIFI_SSID}",
        ok,
        f"state={st}",
    )

    chunk = run(
        serial,
        state,
        "f=/var/lib/iwd/RigelTestAP.psk; "
        "if [ -f \"$f\" ]; then "
        "printf 'PSK_EXISTS=1\\n'; "
        "printf 'PSK_MODE=%s\\n' \"$(stat -c '%a' \"$f\")\"; "
        "printf 'PSK_OWNER=%s\\n' \"$(stat -c '%U' \"$f\")\"; "
        "printf 'PSK_SIZE=%s\\n' \"$(stat -c '%s' \"$f\")\"; "
        "printf 'PSK_SEC=%s\\n' \"$(grep -c '^\\[Security\\]' \"$f\" 2>/dev/null || true)\"; "
        "else printf 'PSK_EXISTS=0\\n'; fi",
        timeout=10.0,
    )
    checks.require(
        "Wi-Fi passphrase is saved by iwd in /var/lib/iwd/RigelTestAP.psk (root-owned, mode 600, non-empty)",
        base.parse_value(chunk, "PSK_EXISTS") == "1"
        and base.parse_value(chunk, "PSK_MODE") == "600"
        and base.parse_value(chunk, "PSK_OWNER") == "root"
        and base.parse_int(chunk, "PSK_SIZE") > 10
        and base.parse_int(chunk, "PSK_SEC") >= 1,
        base.clean_text(chunk),
    )

    chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-wifi status 2>&1; printf 'STATUS_RC=%s\\n' $?"),
        timeout=25.0,
    )
    status_text = base.strip_terminal_noise(chunk)
    checks.require(
        "rigel-wifi status (as live user rigel) reports CONNECTED with SSID and IPv4 address",
        base.parse_value(chunk, "STATUS_RC") == "0"
        and "CONNECTED" in status_text
        and WIFI_SSID in status_text
        and re.search(r"\b\d+\.\d+\.\d+\.\d+\b", status_text) is not None,
        status_text[-3000:],
    )

    chunk = run(
        serial,
        state,
        "ip -4 route; printf 'WLAN0_ADDR=%s\\n' \"$(ip -4 -o addr show dev wlan0 scope global 2>/dev/null | wc -l)\"; "
        "printf 'WLAN0_INET=%s\\n' \"$(ip -4 -o addr show dev wlan0 scope global 2>/dev/null | grep -oE 'inet [0-9.]+' | head -n1)\"; "
        "printf 'DEFAULT_DEV=%s\\n' \"$(ip -4 route show default 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i==\"dev\"){print $(i+1); exit}}')\"",
        timeout=15.0,
    )
    checks.require(
        "connecting through the picker turns networking ON: wlan0 gets a DHCP IPv4 lease and the default route",
        base.parse_int(chunk, "WLAN0_ADDR") >= 1
        and base.parse_value(chunk, "DEFAULT_DEV") == "wlan0"
        and "inet " in base.strip_terminal_noise(chunk),
        base.clean_text(chunk),
    )

    save_png(checks, monitor, workdir, TEST_DIR / "wifi-connected.png", "desktop after Wi-Fi picker connects to RigelTestAP", min_light=500)


def check_osd(serial: base.UnixSerial, monitor: base.QemuMonitor, state: dict[str, int], checks: base.Checks, workdir: Path) -> None:
    # Volume and brightness keys arrive as real evdev key events from a
    # virtual keyboard; QEMU's PS/2 keycode table has no brightness keys.
    def press_key(code: int) -> int:
        return start_guest_bg(serial, state, f"python3 /tmp/rigel_touchpad.py key {code} 4")

    # Brightness up.
    baseline = count_log_regex(serial, state, r"Rigel OSD: brightness [0-9]+%")
    pid = press_key(225)
    wait_log_regex(serial, state, r"Rigel OSD: brightness [0-9]+%", timeout=20.0, min_count=baseline + 1)
    ok, st = wait_laptop_state(
        serial,
        state,
        lambda s: s.get("OSD_VISIBLE") == "1" and s.get("OSD_KIND") == "brightness",
        timeout=10.0,
    )
    osd_value = st.get("OSD_VALUE", "")
    checks.require(
        "brightness-up key shows the on-screen brightness indicator (OSD_VISIBLE=1, OSD_KIND=brightness)",
        ok and osd_value.isdigit(),
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "osd-brightness.png", "brightness on-screen indicator", min_light=500)
    wait_pid_gone(serial, state, pid, timeout=15.0)
    up_val = int(last_log_match(serial, state, r"Rigel OSD: brightness [0-9]+%", r"brightness (\d+)%") or "-1")

    # Brightness down.
    baseline = count_log_regex(serial, state, r"Rigel OSD: brightness [0-9]+%")
    pid = press_key(224)
    wait_log_regex(serial, state, r"Rigel OSD: brightness [0-9]+%", timeout=20.0, min_count=baseline + 1)
    wait_pid_gone(serial, state, pid, timeout=15.0)
    down_val = int(last_log_match(serial, state, r"Rigel OSD: brightness [0-9]+%", r"brightness (\d+)%") or "-1")
    checks.require(
        f"brightness-down key shows the indicator and lowers the brightness level ({up_val}% -> {down_val}%)",
        up_val >= 0 and down_val >= 0 and down_val < up_val,
        f"up={up_val} down={down_val}",
    )

    # Volume up.
    baseline = count_log_regex(serial, state, r"Rigel OSD: volume [0-9]+%")
    pid = press_key(115)
    wait_log_regex(serial, state, r"Rigel OSD: volume [0-9]+%", timeout=20.0, min_count=baseline + 1)
    ok, st = wait_laptop_state(
        serial,
        state,
        lambda s: s.get("OSD_VISIBLE") == "1" and s.get("OSD_KIND") == "volume",
        timeout=10.0,
    )
    checks.require(
        "volume-up key shows the on-screen volume indicator (OSD_VISIBLE=1, OSD_KIND=volume)",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "osd-volume.png", "volume on-screen indicator", min_light=500)
    wait_pid_gone(serial, state, pid, timeout=15.0)
    vol_up = int(last_log_match(serial, state, r"Rigel OSD: volume [0-9]+%", r"volume (\d+)%") or "-1")

    # Volume down.
    baseline = count_log_regex(serial, state, r"Rigel OSD: volume [0-9]+%")
    pid = press_key(114)
    wait_log_regex(serial, state, r"Rigel OSD: volume [0-9]+%", timeout=20.0, min_count=baseline + 1)
    wait_pid_gone(serial, state, pid, timeout=15.0)
    vol_down = int(last_log_match(serial, state, r"Rigel OSD: volume [0-9]+%", r"volume (\d+)%") or "-1")
    checks.require(
        f"volume-down key shows the indicator and lowers the volume level ({vol_up}% -> {vol_down}%)",
        vol_up >= 0 and vol_down >= 0 and vol_down < vol_up,
        f"up={vol_up} down={vol_down}",
    )


def check_suspend_lock(serial: base.UnixSerial, monitor: base.QemuMonitor, state: dict[str, int], checks: base.Checks, workdir: Path) -> None:
    # The live user normally has an empty password; set a test password for
    # the lock-screen check. Send it only as base64 on the serial console.
    pw_b64 = base64.b64encode(f"rigel:{LOCK_PASSWORD}\n".encode()).decode("ascii")
    chunk = run(
        serial,
        state,
        f"printf '%s' {shlex.quote(pw_b64)} | base64 -d | chpasswd; printf 'CHPASSWD_RC=%s\\n' $?; "
        "printf 'PASSWD_STATUS=%s\\n' \"$(passwd -S rigel 2>/dev/null | awk '{print $2}')\"",
        timeout=15.0,
    )
    checks.require(
        "live user rigel has a test password set for the post-resume lock-screen check",
        base.parse_value(chunk, "CHPASSWD_RC") == "0" and base.parse_value(chunk, "PASSWD_STATUS") == "P",
        base.clean_text(chunk),
    )

    # Lid close input via uinput (EV_SW SW_LID). The helper stays alive while
    # the guest is suspended; QEMU freezes it and it exits after resume.
    start_guest_bg(serial, state, "python3 /tmp/rigel_touchpad.py lid closed")

    # While suspended the guest serial shell is frozen, so detect the QEMU
    # S3 runstate through the monitor before issuing system_wakeup.
    deadline = time.time() + 30.0
    suspended = False
    last_status = ""
    while time.time() < deadline:
        last_status = monitor.command("info status")
        if "suspended" in last_status.lower():
            suspended = True
            break
        time.sleep(0.3)
    if not suspended:
        raise TestFailure(
            "guest did not enter ACPI S3 suspend after lid-close input within 30s "
            f"(QEMU status: {last_status.strip()!r})\n--- desktop log tail ---\n"
            + base.desktop_log_tail(serial, state, 60)
        )
    checks.record("lid-close switch event suspends the guest into QEMU ACPI S3 (monitor runstate suspended)", True)
    time.sleep(0.5)
    monitor.command("system_wakeup")
    time.sleep(2.5)
    st_after = monitor.command("info status")
    if "suspended" in st_after.lower():
        # QEMU 11 HMP system_wakeup can leave the VM in the suspended state.
        # QEMU's input path requests wakeup on a key event; send a modifier
        # with no text so the lock-screen password field stays empty.
        monitor.command("sendkey shift")
        time.sleep(2.5)
    # The serial getty and bash need a moment after S3 wake; an immediate
    # command can lose its first characters. Probe with unique markers until
    # one full command round-trips, then check the desktop log.
    time.sleep(1.5)
    wake_ready = False
    deadline = time.time() + 30.0
    while time.time() < deadline:
        token = state["next"]
        state["next"] += 1
        try:
            chunk = serial.run_command("printf 'WAKE_SHELL_READY\\n'", token, timeout=4.0)
            if b"WAKE_SHELL_READY" in chunk:
                wake_ready = True
                break
        except base.TestFailure:
            pass
        time.sleep(0.8)
    if not wake_ready:
        raise TestFailure("serial shell did not become responsive after system_wakeup")
    base.wait_desktop_log(serial, state, "Rigel power: lid closed", 30)
    base.wait_desktop_log(serial, state, "Rigel power: suspending", 30)
    base.wait_desktop_log(serial, state, "Rigel power: resumed; screen locked", 35)
    checks.record("QEMU system_wakeup resumes the desktop, which logs the lid-close suspend and locks the screen", True)

    ok, st = wait_laptop_state(serial, state, lambda s: s.get("LOCKED") == "1", timeout=20.0)
    checks.require(
        "lock-screen state is active after resume (LOCKED=1) and asks for the password",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "lock-screen.png", "lock screen after suspend/resume", min_light=0, min_distinct=16)

    base.type_monitor_text(monitor, "wrongpass", delay=0.12)
    base.send_monitor_key(monitor, "ret", 0.6)
    base.wait_desktop_log(serial, state, "Rigel lock: wrong password", 20)
    ok, st = wait_laptop_state(serial, state, lambda s: s.get("LOCKED") == "1", timeout=12.0)
    checks.require(
        "wrong password is rejected on the lock screen (log + LOCKED=1 stays set)",
        ok,
        f"state={st}",
    )

    base.type_monitor_text(monitor, LOCK_PASSWORD, delay=0.12)
    base.send_monitor_key(monitor, "ret", 0.6)
    base.wait_desktop_log(serial, state, "Rigel lock: unlocked", 20)
    ok, st = wait_laptop_state(serial, state, lambda s: s.get("LOCKED") == "0", timeout=12.0)
    checks.require(
        "correct password unlocks the lock screen after resume (log + LOCKED=0)",
        ok,
        f"state={st}",
    )
    save_png(checks, monitor, workdir, TEST_DIR / "desktop-after-unlock.png", "desktop restored after unlock", min_light=500)


def run_laptop_checks(
    serial: base.UnixSerial,
    monitor: base.QemuMonitor,
    state: dict[str, int],
    checks: base.Checks,
    workdir: Path,
) -> None:
    check_network_off(serial, state, checks)
    check_battery(serial, monitor, state, checks, workdir)
    start_simulated_ap(serial, state, checks)
    check_touchpad(serial, monitor, state, checks, workdir)
    check_wifi(serial, monitor, state, checks, workdir)
    check_osd(serial, monitor, state, checks, workdir)
    check_suspend_lock(serial, monitor, state, checks, workdir)

    # No test password should ever be printed to the serial console. The
    # password is only typed through the QEMU monitor; serial commands use
    # base64 for chpasswd and the hostapd config upload.
    host_serial = bytes(serial.buffer)
    checks.require(
        "test Wi-Fi and lock-screen passwords do not appear in the serial console/log",
        WIFI_PASSWORD.encode() not in host_serial and LOCK_PASSWORD.encode() not in host_serial,
        "password substring found in serial buffer",
    )


def main() -> int:
    try:
        if not ISO.is_file():
            raise TestFailure(f"missing ISO: {ISO} (run scripts/build_arch_iso.sh first)")
        size = ISO.stat().st_size
        if size < 50 * 1024 * 1024:
            raise TestFailure(f"ISO looks too small to be a live Arch image: {ISO} ({size} bytes)")
        qemu = base.find_qemu()
        use_kvm = base.kvm_is_usable(qemu)
        accel_args = ["-enable-kvm", "-cpu", "host"] if use_kvm else ["-accel", "tcg,thread=multi"]
    except base.TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1

    shutil.rmtree(TEST_DIR, ignore_errors=True)
    TEST_DIR.mkdir(parents=True, exist_ok=True)
    workdir = TEST_DIR / "work"
    workdir.mkdir(parents=True, exist_ok=True)
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    args = base.qemu_args(qemu, "BIOS", accel_args, workdir, serial_sock, monitor_sock, None)
    # The 0.22 laptop suite exercises the framebuffer fallback desktop and its
    # evdev touchpad/lid/S3 paths (the Wayland session's laptop features are
    # covered by display_qemu_test.py). bochs-display has no DRM/KMS card, so
    # rigel-session falls back to /usr/bin/rigel-desktop.
    gpu_index = args.index("-device")
    if args[gpu_index + 1] == "virtio-gpu-pci":
        args[gpu_index + 1] = "bochs-display"

    proc = None
    serial: base.UnixSerial | None = None
    monitor: base.QemuMonitor | None = None
    checks = base.Checks("LAPTOP")
    state = {"next": 1}
    started = time.time()
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if use_kvm else 'TCG (slow; generous timeouts)'}", flush=True)
    print("\nBooting Rigel Arch ISO (SeaBIOS) for the laptop hardware QEMU test...", flush=True)
    failure: str | None = None
    try:
        proc = base.start_qemu(args, QEMU_LOG)
        serial = base.UnixSerial(serial_sock, timeout=30.0)
        monitor = base.QemuMonitor(monitor_sock, timeout=30.0)

        serial.wait_for_root_shell(timeout=SHELL_TIMEOUT)
        print(f"  root shell reached on ttyS0 after {time.time() - started:.1f}s", flush=True)
        boot = bytes(serial.buffer)
        checks.require(
            "clean Arch ISO boot with no systemd emergency shell or fatal serial markers",
            not any(marker in boot for marker in base.FATAL_BOOT_MARKERS),
            base.tail_text(boot),
        )
        # Fallback-display mode: stop the automatic Wayland session and start
        # /usr/bin/rigel-desktop directly on the framebuffer so the 0.22 evdev
        # touchpad/lid/S3 paths run (the Wayland session's laptop features are
        # covered by display_qemu_test.py).
        fallback = serial.run_command(
            "systemctl stop getty@tty1 >/dev/null 2>&1 || true; "
            "pkill -TERM -x rigel-session 2>/dev/null || true; "
            "pkill -TERM -x rigel-shell 2>/dev/null || true; "
            "pkill -TERM -x labwc 2>/dev/null || true; sleep 1; "
            "pkill -KILL -x rigel-session 2>/dev/null || true; "
            "pkill -KILL -x rigel-shell 2>/dev/null || true; "
            "pkill -KILL -x labwc 2>/dev/null || true; "
            ": > /tmp/rigel-desktop.log; "
            "systemd-run --quiet --collect --unit=rigel-fb-desktop --uid=rigel "
            "--setenv=HOME=/home/rigel --setenv=USER=rigel --setenv=LOGNAME=rigel "
            "/bin/sh -c 'exec /usr/bin/rigel-desktop >> /tmp/rigel-desktop.log 2>&1'; "
            "sleep 1; printf 'FALLBACK_STARTED=1\\n'",
            state["next"],
            timeout=20.0,
        )
        state["next"] += 1
        checks.require(
            "framebuffer fallback desktop launched for the 0.22 laptop suite",
            base.parse_value(fallback, "FALLBACK_STARTED") == "1",
            base.clean_text(fallback),
        )
        base.wait_for_desktop(serial, state, timeout=DESKTOP_TIMEOUT)
        print(f"  rigel-desktop running as rigel after {time.time() - started:.1f}s", flush=True)
        checks.record("rigel-desktop is running as the non-root live user rigel", True)

        finish_first_boot_wizard(serial, monitor, state, checks)
        run_laptop_checks(serial, monitor, state, checks, workdir)
    except (base.TestFailure, TestFailure) as exc:
        failure = str(exc)
        print(f"\nFAIL: {exc}", file=sys.stderr)
    except Exception as exc:  # noqa: BLE001 - report unexpected driver errors as test failure
        failure = f"unexpected {type(exc).__name__}: {exc}"
        print(f"\nFAIL: {failure}", file=sys.stderr)
    finally:
        if serial is not None:
            try:
                serial.pump()
                SERIAL_LOG.write_bytes(bytes(serial.buffer))
            except OSError:
                pass
            serial.close()
        if monitor is not None:
            monitor.close()
        base.stop_qemu(proc)
        if proc is not None and failure and QEMU_LOG.exists():
            print(f"--- QEMU log tail ({QEMU_LOG.name}) ---\n{base.tail_text(QEMU_LOG.read_bytes())}", file=sys.stderr)

    passed = sum(1 for _, ok in checks.results if ok)
    failed = [label for label, ok in checks.results if not ok]
    elapsed = time.time() - started
    print(f"\nRigel laptop QEMU test finished in {elapsed:.1f}s: {passed}/{len(checks.results)} checks passed")
    print(f"Logs: {SERIAL_LOG.relative_to(ROOT)}, {QEMU_LOG.relative_to(ROOT)}")
    print(f"Screenshots: {TEST_DIR.relative_to(ROOT)}/")
    if failure or failed:
        if failed:
            print("FAIL: failed checks: " + "; ".join(failed), file=sys.stderr)
        return 1
    print(
        "PASS: Rigel laptop QEMU test: battery state/charging, Wi-Fi picker against a simulated WPA2 AP "
        "with saved secret, virtual touchpad tap/two-finger/natural toggle, brightness/volume OSD, "
        "lid-close suspend + resume + password lock screen all passed"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
