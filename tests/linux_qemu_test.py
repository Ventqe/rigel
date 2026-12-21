#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel 0.16 Linux image.

Boot 1 (selftest): boots the Alpine Linux kernel + initramfs + ext4 rootfs with
`rigel.selftest=1`. The rootfs init runs `rigel-desktop --selftest` through a
real pty shell, Files and Edit checks, and powers off after printing
`RIGEL_LINUX_SELFTEST_PASS`.

Boot 2 (desktop): boots normally, waits for the Rust desktop to draw on the
QEMU bochs-display framebuffer, runs `uname -a`, `cat /etc/os-release`,
`hostname` and privacy checks in the serial ttyS0 shell, and saves a QEMU
screendump as build/rigel-linux-desktop.png.

No third-party Python packages are used.
"""

from __future__ import annotations

import os
import re
import select
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
KERNEL = BUILD / "rigel-linux-vmlinuz"
INITRD = BUILD / "rigel-linux-initrd.img"
DISK = BUILD / "rigel-linux.img"
SELFTEST_LOG = BUILD / "linux-selftest.log"
DESKTOP_LOG = BUILD / "linux-desktop.log"
SCREENSHOT = BUILD / "rigel-linux-desktop.png"

KVER = "7.3.9-0-virt"


class TestFailure(Exception):
    pass


def find_qemu() -> str:
    candidates = []
    env_q = os.environ.get("QEMU")
    if env_q:
        candidates.append(env_q)
    found = shutil.which("qemu-system-x86_64")
    if found:
        candidates.append(found)
    candidates.append(str(Path.home() / ".local/bin/qemu-system-x86_64"))
    for candidate in candidates:
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise TestFailure("qemu-system-x86_64 was not found; set QEMU=/path/to/qemu-system-x86_64")


def base_qemu_args(qemu: str) -> list[str]:
    return [
        qemu,
        "-name", "rigel-linux-test",
        "-machine", "pc",
        "-m", "512M",
        "-smp", "1",
        "-display", "none",
        "-vga", "none",
        "-device", "bochs-display",
        "-kernel", str(KERNEL),
        "-initrd", str(INITRD),
        "-drive", f"file={DISK},if=virtio,format=raw",
        "-netdev", "user,id=n0",
        "-device", "e1000,netdev=n0",
        "-no-reboot",
        "-no-shutdown",
    ]


def start_qemu(args: list[str], workdir: Path) -> subprocess.Popen[bytes]:
    qemu_log = open(workdir / "qemu.log", "wb")
    proc = subprocess.Popen(args, cwd=workdir, stdin=subprocess.DEVNULL, stdout=qemu_log, stderr=subprocess.STDOUT)
    proc._rigel_log = qemu_log  # type: ignore[attr-defined]
    return proc


def stop_qemu(proc: subprocess.Popen[bytes] | None) -> None:
    if proc is None:
        return
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                pass
    log = getattr(proc, "_rigel_log", None)
    if log is not None:
        try:
            log.close()
        except OSError:
            pass


def clean_text(data: bytes) -> str:
    return data.decode("utf-8", errors="replace").replace("\r\n", "\n").replace("\r", "")


def wait_for_file(path: Path, needles: list[bytes], timeout: float, label: str, fail_needles: list[bytes] | None = None) -> bytes:
    deadline = time.time() + timeout
    while time.time() < deadline:
        data = path.read_bytes() if path.exists() else b""
        if fail_needles and any(n in data for n in fail_needles):
            raise TestFailure(f"{label}: failure marker found in serial log\n{clean_text(data[-4000:])}")
        if all(n in data for n in needles):
            return data
        time.sleep(0.2)
    data = path.read_bytes() if path.exists() else b""
    missing = [n.decode(errors="replace") for n in needles if n not in data]
    raise TestFailure(
        f"timed out after {timeout:.0f}s waiting for {label} (missing: {', '.join(missing)})\n"
        f"--- serial tail ---\n{clean_text(data[-4000:])}"
    )


class UnixSerial:
    """Bidirectional QEMU serial chardev on a unix socket with a byte buffer."""

    def __init__(self, path: Path, timeout: float = 15.0):
        self.buffer = bytearray()
        self.sock: socket.socket | None = None
        deadline = time.time() + timeout
        last_error: Exception | None = None
        while time.time() < deadline:
            if path.exists():
                try:
                    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    sock.connect(str(path))
                    sock.setblocking(False)
                    self.sock = sock
                    break
                except OSError as exc:
                    last_error = exc
                    time.sleep(0.1)
            else:
                time.sleep(0.1)
        if self.sock is None:
            raise TestFailure(f"could not connect to QEMU serial socket {path}: {last_error}")

    def close(self) -> None:
        if self.sock is not None:
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None

    def pump(self) -> bytes:
        if self.sock is None:
            return b""
        got = bytearray()
        while True:
            try:
                ready, _, _ = select.select([self.sock], [], [], 0)
            except (OSError, ValueError):
                break
            if not ready:
                break
            try:
                chunk = self.sock.recv(65536)
            except BlockingIOError:
                break
            except OSError:
                break
            if not chunk:
                break
            got.extend(chunk)
            self.buffer.extend(chunk)
        return bytes(got)

    def wait_for(self, needle: bytes, timeout: float, label: str, start: int | None = None) -> bytes:
        start_at = 0 if start is None else start
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.pump()
            window = bytes(self.buffer[start_at:])
            if needle in window:
                return window
            if b"Kernel panic" in window or b"Oops:" in window:
                raise TestFailure(f"{label}: kernel failure on serial\n{clean_text(window[-4000:])}")
            time.sleep(0.05)
        window = bytes(self.buffer[start_at:])
        raise TestFailure(
            f"timed out after {timeout:.0f}s waiting for {label} ({needle.decode(errors='replace')!r})\n"
            f"--- serial tail ---\n{clean_text(window[-4000:])}"
        )

    def send(self, text: str) -> None:
        if self.sock is None:
            raise TestFailure("serial socket is not connected")
        self.sock.sendall(text.encode("utf-8"))

    def run_command(self, command: str, checks: list[bytes], index: int, timeout: float = 20.0) -> bytes:
        marker = f"__RIGEL_DONE_{index}__".encode()
        start = len(self.buffer)
        # The printf format keeps the literal marker out of the echoed input
        # line, so seeing the marker means the command itself has finished.
        self.send(f"{command}; printf '__RIGEL_DONE_%d__\\n' {index}\n")
        # Wait for the unique marker printed after the command.
        self.wait_for(marker, timeout, f"shell command: {command}", start=start)
        self.pump()
        chunk = bytes(self.buffer[start:])
        for expected in checks:
            if expected not in chunk:
                raise TestFailure(
                    f"shell command {command!r}: missing {expected!r}\n--- output ---\n{clean_text(chunk)}"
                )
        return chunk


class QemuMonitor:
    def __init__(self, path: Path, timeout: float = 10.0):
        self.sock: socket.socket | None = None
        deadline = time.time() + timeout
        last_error: Exception | None = None
        while time.time() < deadline:
            if path.exists():
                try:
                    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    sock.connect(str(path))
                    sock.settimeout(2.0)
                    self.sock = sock
                    self._read_until_prompt()
                    break
                except OSError as exc:
                    last_error = exc
                    time.sleep(0.1)
            else:
                time.sleep(0.1)
        if self.sock is None:
            raise TestFailure(f"could not connect to QEMU monitor {path}: {last_error}")

    def _read_until_prompt(self) -> str:
        assert self.sock is not None
        data = bytearray()
        deadline = time.time() + 10.0
        while time.time() < deadline:
            try:
                chunk = self.sock.recv(65536)
            except socket.timeout:
                break
            if not chunk:
                break
            data.extend(chunk)
            if b"(qemu) " in data:
                break
        return data.decode("utf-8", errors="replace")

    def command(self, text: str) -> str:
        assert self.sock is not None
        self.sock.sendall((text + "\n").encode())
        return self._read_until_prompt()

    def close(self) -> None:
        if self.sock is not None:
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None


def screendump(monitor: QemuMonitor, ppm_path: Path, timeout: float = 10.0) -> None:
    try:
        if ppm_path.exists():
            ppm_path.unlink()
    except OSError:
        pass
    monitor.command(f"screendump {ppm_path}")
    deadline = time.time() + timeout
    while time.time() < deadline:
        if ppm_path.exists() and ppm_path.stat().st_size > 1000:
            return
        time.sleep(0.1)
    raise TestFailure(f"QEMU screendump did not create {ppm_path}")


def parse_ppm(data: bytes) -> tuple[int, int, bytes]:
    """Parse a binary P6 PPM (comments allowed in the header)."""
    pos = 0

    def next_token() -> bytes:
        nonlocal pos
        while pos < len(data):
            if data[pos : pos + 1].isspace():
                pos += 1
            elif data[pos : pos + 1] == b"#":
                while pos < len(data) and data[pos : pos + 1] != b"\n":
                    pos += 1
            else:
                break
        start = pos
        while pos < len(data) and not data[pos : pos + 1].isspace():
            pos += 1
        if start == pos:
            raise TestFailure("invalid PPM header")
        return data[start:pos]

    magic = next_token()
    try:
        width, height, maxval = (int(next_token()) for _ in range(3))
    except ValueError:
        raise TestFailure(f"invalid PPM header: {data[:80]!r}") from None
    if magic != b"P6" or maxval != 255:
        raise TestFailure(f"unexpected PPM magic/maxval: {magic!r}/{maxval}")
    # One whitespace byte follows maxval.
    if pos < len(data) and data[pos : pos + 1].isspace():
        pos += 1
    rgb = data[pos : pos + width * height * 3]
    if len(rgb) != width * height * 3:
        raise TestFailure(f"PPM pixel data is short: {len(rgb)} bytes for {width}x{height}")
    return width, height, rgb


def write_png(path: Path, width: int, height: int, rgb: bytes) -> None:
    stride = width * 3
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw.extend(rgb[y * stride : (y + 1) * stride])

    def chunk(tag: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + tag
            + payload
            + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF)
        )

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 6))
        + chunk(b"IEND", b"")
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)


def check_no_kernel_failure(text: bytes, label: str) -> None:
    for bad in (b"Kernel panic", b"Oops:", b"BUG: unable to handle", b"RIGEL_LINUX_SELFTEST_FAIL"):
        if bad in text:
            raise TestFailure(f"{label}: found failure marker {bad!r}\n{clean_text(text[-4000:])}")


def run_selftest_boot(qemu: str) -> None:
    workdir = Path(tempfile.mkdtemp(prefix="rigel-linux-selftest-", dir=BUILD))
    if SELFTEST_LOG.exists():
        SELFTEST_LOG.unlink()
    args = base_qemu_args(qemu) + [
        "-append", f"console=ttyS0,115200 root=/dev/vda rw rootwait rigel.selftest=1",
        "-serial", f"file:{SELFTEST_LOG}",
    ]
    proc = None
    try:
        print("Booting Rigel Linux selftest mode (Alpine kernel + initrd + ext4 rootfs)...", flush=True)
        proc = start_qemu(args, workdir)
        data = wait_for_file(
            SELFTEST_LOG,
            [b"RIGEL_LINUX_SELFTEST_PASS", b"RIGEL_LINUX_SELFTEST_EXIT=0"],
            timeout=90.0,
            label="Rigel Linux selftest boot",
            fail_needles=[b"Kernel panic", b"RIGEL_LINUX_SELFTEST_FAIL"],
        )
        check_no_kernel_failure(data, "selftest boot")
        text = clean_text(data)

        checks: list[tuple[str, bool, str]] = []
        def expect(label: str, condition: bool) -> None:
            checks.append((label, condition, ""))

        expect("Linux kernel 7.3.9-0-virt booted", f"Linux version {KVER}" in text)
        expect("initramfs mounted the ext4 rootfs", "EXT4-fs (vda): mounted filesystem" in text)
        expect("userspace init reached (/init -> /sbin/init)", "Run /init as init process" in text)
        expect("Rigel boot banner and hostname shown", "Rigel 0.16 - Linux Light" in text and "host rigel" in text)
        expect("uname -a in pty shell reports Linux x86_64", any(
            "Rigel selftest: uname:" in line and "Linux" in line and KVER in line and "x86_64" in line
            for line in text.splitlines()
        ))
        expect("hostname is rigel", "Rigel selftest: hostname: rigel" in text)
        expect("/etc/os-release is Rigel 0.16", 'NAME="Rigel"' in text and 'PRETTY_NAME="Rigel 0.16"' in text and 'VERSION_ID="0.16"' in text)
        expect("pty shell ran commands and pipes/redirection", "rigel-pty-ok" in text and "PIPE-TEST" in text and "Rigel selftest: redirect: redirect" in text)
        expect("Files and Edit save/read round trip passed", "Rigel selftest: Files and Edit save/read round trip ok" in text)
        expect(
            "renderer drew the 1280x720 Rigel desktop in memory with the Windows 11 theme",
            "Rigel selftest: renderer drew 1280x720" in text and "(windows11 preset)" in text,
        )
        expect(
            "the Monochrome preset renders with zero chromatic pixels",
            "Rigel selftest: monochrome preset renderer drew 1280x720" in text
            and "0 chromatic pixels" in text,
        )
        expect("selftest marker PASS and exit 0", "RIGEL_LINUX_SELFTEST_PASS" in text and "RIGEL_LINUX_SELFTEST_EXIT=0" in text)
        failed = [label for label, ok, _ in checks if not ok]
        for label, ok, _ in checks:
            if ok:
                print(f"  ok - selftest: {label}", flush=True)
            else:
                print(f"  FAIL - selftest: {label}", flush=True)
        if failed:
            raise TestFailure("selftest: failed checks: " + "; ".join(failed) + "\n--- serial tail ---\n" + text[-3000:])
    finally:
        stop_qemu(proc)
        shutil.rmtree(workdir, ignore_errors=True)


def run_desktop_boot(qemu: str) -> None:
    workdir = Path(tempfile.mkdtemp(prefix="rigel-linux-desktop-", dir=BUILD))
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    ppm_path = workdir / "desktop.ppm"
    args = base_qemu_args(qemu) + [
        "-append", "console=ttyS0,115200 root=/dev/vda rw rootwait",
        "-serial", f"unix:{serial_sock},server=on,wait=off",
        "-monitor", f"unix:{monitor_sock},server=on,wait=off",
    ]
    proc = None
    serial: UnixSerial | None = None
    monitor: QemuMonitor | None = None
    try:
        print("Booting Rigel Linux desktop mode (framebuffer + serial shell)...", flush=True)
        proc = start_qemu(args, workdir)
        serial = UnixSerial(serial_sock)
        monitor = QemuMonitor(monitor_sock)

        serial.wait_for(b"Rigel desktop ready on /dev/fb0", timeout=90.0, label="Rigel desktop ready on framebuffer")
        boot = bytes(serial.buffer)
        if f"Linux version {KVER}".encode() not in boot:
            raise TestFailure("desktop boot: Linux kernel version line missing from serial console")
        if b"EXT4-fs (vda): mounted filesystem" not in boot:
            raise TestFailure("desktop boot: ext4 rootfs mount line missing from serial console")
        match = re.search(rb"Rigel desktop ready on /dev/fb0 (\d+)x(\d+)", boot)
        if not match:
            raise TestFailure("desktop boot: could not parse framebuffer size from desktop ready line")
        fb_w, fb_h = int(match.group(1)), int(match.group(2))
        if fb_w < 800 or fb_h < 600:
            raise TestFailure(f"desktop boot: framebuffer is too small ({fb_w}x{fb_h})")
        print(f"  ok - Linux kernel booted and Rigel desktop drew on /dev/fb0 ({fb_w}x{fb_h})", flush=True)

        # Wait for the root serial shell prompt printed by rigel-shell.
        # (PS1 is rigel:\w# with HOME/cwd /root, so the prompt shows rigel:~#.)
        serial.wait_for(b"rigel:~# ", timeout=30.0, label="root serial shell prompt")
        print("  ok - userspace root shell reached on ttyS0", flush=True)

        # Non-interactive shell commands typed into the real serial console.
        out = serial.run_command("uname -a", [b"Linux rigel " + KVER.encode(), b"x86_64"], 1)
        print("  ok - serial shell: uname -a reports Linux " + KVER + " x86_64", flush=True)
        out = serial.run_command("cat /etc/os-release", [b'NAME="Rigel"', b'VERSION_ID="0.16"', b'PRETTY_NAME="Rigel 0.16"'], 2)
        print('  ok - serial shell: /etc/os-release is NAME="Rigel", PRETTY_NAME="Rigel 0.16"', flush=True)
        out = serial.run_command("hostname", [b"\nrigel"], 3)
        if b"rigel" not in out:
            raise TestFailure("hostname command did not print rigel")
        print("  ok - serial shell: hostname is rigel", flush=True)

        # Privacy default: eth0 exists, link is DOWN, and no DHCP client runs.
        out = serial.run_command("rigel-net status", [b"eth0", b"state DOWN"], 4)
        print("  ok - privacy default: eth0 exists and its link is DOWN at boot", flush=True)
        out = serial.run_command("cat /sys/class/net/eth0/operstate", [b"down"], 5)
        print("  ok - privacy default: /sys/class/net/eth0/operstate is down", flush=True)
        # Check no udhcpc is running: print the matching process count line only.
        out = serial.run_command("(ps | grep '[u]dhcpc' | wc -l)", [b"0"], 6)
        # Ensure the count line is 0, not 10 etc. Look for a standalone 0 line.
        lines = [line.strip() for line in clean_text(out).splitlines()]
        if not any(line == "0" for line in lines):
            raise TestFailure(f"udhcpc count was not 0:\n{clean_text(out)}")
        print("  ok - privacy default: no udhcpc DHCP client is running", flush=True)

        time.sleep(1.0)
        screendump(monitor, ppm_path)
        width, height, rgb = parse_ppm(ppm_path.read_bytes())
        if width < 800 or height < 600:
            raise TestFailure(f"desktop screendump is too small: {width}x{height}")
        # Check the framebuffer is a real Windows 11-style Rigel desktop: many
        # grey levels, dark grey surfaces, light text, and accent-blue pixels.
        distinct = len({rgb[index : index + 3] for index in range(0, len(rgb), 3)})
        light = 0
        dark = 0
        chromatic = 0
        for index in range(0, len(rgb), 3):
            r, g, b = rgb[index], rgb[index + 1], rgb[index + 2]
            if r == g == b:
                if r >= 235:
                    light += 1
                if r <= 80:
                    dark += 1
            if max(r, g, b) - min(r, g, b) >= 24:
                chromatic += 1
        total = width * height
        if distinct < 32:
            raise TestFailure(f"desktop screendump has only {distinct} colours")
        if light < 150:
            raise TestFailure(f"desktop screendump has too few light text pixels: {light}")
        if dark < total // 4:
            raise TestFailure(f"desktop screendump is not mostly dark grey ({dark}/{total} dark pixels)")
        if chromatic == 0:
            raise TestFailure("desktop screendump has no accent-coloured pixels (Windows 11 theme expected)")
        write_png(SCREENSHOT, width, height, rgb)
        png = SCREENSHOT.read_bytes()
        if not png.startswith(b"\x89PNG\r\n\x1a\n") or len(png) <= 5000:
            raise TestFailure(f"screenshot PNG invalid or too small ({len(png)} bytes)")
        print(
            f"  ok - QEMU screendump shows the Rigel Windows 11 desktop ({width}x{height}, {distinct} colours, "
            f"{light} light pixels, {chromatic} accent/colour pixels)",
            flush=True,
        )
        print(f"Desktop screenshot saved to {SCREENSHOT} ({width}x{height}, {len(png)} bytes)", flush=True)

        # Save the full serial console capture (boot + typed commands).
        serial.pump()
        DESKTOP_LOG.write_bytes(bytes(serial.buffer))
        check_no_kernel_failure(bytes(serial.buffer), "desktop boot")
        print("  ok - desktop boot serial log saved to build/linux-desktop.log", flush=True)
    finally:
        if serial is not None:
            try:
                if serial.sock is not None:
                    serial.pump()
            except Exception:
                pass
            serial.close()
        if monitor is not None:
            monitor.close()
        stop_qemu(proc)
        shutil.rmtree(workdir, ignore_errors=True)


def main() -> int:
    for name, path in (("kernel", KERNEL), ("initrd", INITRD), ("rootfs disk", DISK)):
        if not path.is_file():
            raise TestFailure(f"missing {name}: {path} (run scripts/build_linux.sh first)")
    if BUILD.exists():
        for old in (SCREENSHOT,):
            try:
                old.unlink()
            except FileNotFoundError:
                pass
    qemu = find_qemu()
    print(f"Using QEMU: {qemu}", flush=True)
    try:
        run_selftest_boot(qemu)
        run_desktop_boot(qemu)
    except TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print("PASS: Rigel 0.16 Linux Light booted in headless QEMU; selftest, shell commands, privacy defaults and desktop screenshot passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
