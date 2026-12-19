#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel 0.19 "Your Own Machine" live ISO.

The real ISO (build/rigel-arch.iso) is booted twice from CD-ROM with no
writable hard disk:

  1. SeaBIOS (pc machine, default BIOS)
  2. UEFI (OVMF pflash code + a per-boot copy of the OVMF variable store)

Both boots use QEMU KVM when it is usable (else TCG), 2048 MiB RAM, two CPUs,
bochs-display (bochs-drm -> /dev/fb0), and an e1000 NIC on QEMU user
networking. The live system runs a root getty on ttyS0 for scripted checks and
the Rigel desktop as the non-root live user `rigel` on tty1.

Checks cover: clean systemd boot, root shell on ttyS0, hostname and
/etc/os-release, Arch kernel / ISO cmdline, desktop process and tty1 autologin
user, bash, pacman database + repos, required developer commands, passwordless
sudo, privacy defaults (all links DOWN, no DHCP/NetworkManager/networkd, no
IPv4, rigel-net status), the first-boot Rigel Setup wizard driven through
real QEMU monitor/evdev key events (default offline path, reopen with
rigel-setup, turn network on, real npm Agent coder installation of Claude Code
and Codex, setup.toml mode 600, real agent versions in the desktop Terminal),
a second desktop session that skips the wizard, fresh desktop screendumps, and
the rigel-net on/off toggle.

No third-party Python packages are used, and no secrets are sent or logged.
"""

from __future__ import annotations

import os
import re
import shlex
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
ISO = BUILD / "rigel-arch.iso"

MODES = ("BIOS", "UEFI")
RAM = "2048M"
SMP = "2"
BOOT_TIMEOUT = 180.0
SHELL_TIMEOUT = 180.0
COMMAND_TIMEOUT = 25.0
DESKTOP_TIMEOUT = 120.0
SCREENSHOT_TIMEOUT = 60.0

# These strings would mean a broken boot even if a root shell later appears.
FATAL_BOOT_MARKERS = (
    b"You are in emergency mode",
    b"Kernel panic",
    b"Oops:",
    b"BUG: unable to handle",
    b"Failed to mount",
    b"Failed to switch root",
    b"cannot open access to console",
)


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


def kvm_is_usable(qemu: str) -> bool:
    """Probe KVM with a tiny, display-less QEMU start. Timeout means it started."""
    if os.environ.get("RIGEL_FORCE_TCG", "0") == "1":
        return False
    kvm = Path("/dev/kvm")
    if not (kvm.exists() and os.access(kvm, os.R_OK | os.W_OK)):
        return False
    probe = [
        qemu,
        "-machine", "pc",
        "-accel", "kvm",
        "-cpu", "host",
        "-m", "64",
        "-display", "none",
        "-nodefaults",
        "-S",
        "-monitor", "none",
        "-serial", "none",
    ]
    try:
        proc = subprocess.run(
            probe,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=2.0,
        )
        return proc.returncode == 0
    except subprocess.TimeoutExpired:
        # QEMU was still running after 2 seconds with -S: KVM initialized.
        return True
    except OSError:
        return False


def _ovmf_pairs() -> list[tuple[Path, Path]]:
    pairs: list[tuple[Path, Path]] = []
    tool_dir = BUILD / "arch-tools" / "ovmf"
    pairs.extend(
        [
            (tool_dir / "OVMF_CODE.fd", tool_dir / "OVMF_VARS.fd"),
            (tool_dir / "OVMF_CODE.4m.fd", tool_dir / "OVMF_VARS.4m.fd"),
            (tool_dir / "OVMF_CODE_4M.fd", tool_dir / "OVMF_VARS_4M.fd"),
        ]
    )
    common_dirs = (
        Path("/usr/share/edk2/x64"),
        Path("/usr/share/edk2/ovmf"),
        Path("/usr/share/edk2-ovmf/x64"),
        Path("/usr/share/OVMF"),
        Path("/usr/share/ovmf"),
        Path("/usr/share/ovmf/OVMF"),
        Path("/usr/local/share/ovmf"),
        Path("/usr/local/share/edk2/x64"),
    )
    for directory in common_dirs:
        pairs.extend(
            [
                (directory / "OVMF_CODE.4m.fd", directory / "OVMF_VARS.4m.fd"),
                (directory / "OVMF_CODE_4M.fd", directory / "OVMF_VARS_4M.fd"),
                (directory / "OVMF_CODE.fd", directory / "OVMF_VARS.fd"),
                (directory / "OVMF_CODE.ms.fd", directory / "OVMF_VARS.ms.fd"),
            ]
        )
        # Generic fallback: pair every OVMF_CODE* file with an OVMF_VARS* file
        # that has the same suffix (e.g. _4M.fd or .fd).
        if directory.is_dir():
            try:
                codes = sorted(directory.glob("OVMF_CODE*"))
            except OSError:
                codes = []
            for code in codes:
                if not code.is_file():
                    continue
                suffix = code.name[len("OVMF_CODE") :]
                vars_candidates = [
                    directory / f"OVMF_VARS{suffix}",
                    directory / "OVMF_VARS.fd",
                    directory / "OVMF_VARS_4M.fd",
                ]
                for vars_path in vars_candidates:
                    if vars_path.is_file():
                        pairs.append((code, vars_path))
                        break
    return pairs


def find_ovmf() -> tuple[Path, Path]:
    env_code = os.environ.get("RIGEL_OVMF_CODE")
    env_vars = os.environ.get("RIGEL_OVMF_VARS")
    if env_code or env_vars:
        if not (env_code and env_vars):
            raise TestFailure(
                "set both RIGEL_OVMF_CODE and RIGEL_OVMF_VARS, or neither "
                "(only one was set)"
            )
        code, vars_path = Path(env_code), Path(env_vars)
        if not code.is_file():
            raise TestFailure(f"RIGEL_OVMF_CODE does not exist: {code}")
        if not vars_path.is_file():
            raise TestFailure(f"RIGEL_OVMF_VARS does not exist: {vars_path}")
        return code, vars_path

    seen: set[tuple[Path, Path]] = set()
    for code, vars_path in _ovmf_pairs():
        key = (code, vars_path)
        if key in seen:
            continue
        seen.add(key)
        if code.is_file() and vars_path.is_file():
            return code, vars_path

    raise TestFailure(
        "OVMF firmware was not found. Set RIGEL_OVMF_CODE and RIGEL_OVMF_VARS "
        "to the OVMF code and vars files, or install edk2-ovmf / put them in "
        "build/arch-tools/ovmf/OVMF_CODE.fd and OVMF_VARS.fd."
    )


def clean_text(data: bytes) -> str:
    return data.decode("utf-8", errors="replace").replace("\r\n", "\n").replace("\r", "")


def tail_text(data: bytes, limit: int = 5000) -> str:
    return clean_text(data[-limit:])


def check_boot_markers(data: bytes, label: str) -> None:
    for bad in FATAL_BOOT_MARKERS:
        if bad in data:
            raise TestFailure(
                f"{label}: boot failure marker {bad.decode(errors='replace')!r} found on serial\n"
                f"--- serial tail ---\n{tail_text(data)}"
            )


class UnixSerial:
    """Bidirectional QEMU serial chardev on a unix socket with a byte buffer."""

    def __init__(self, path: Path, timeout: float = 20.0):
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

    def send(self, text: str) -> None:
        if self.sock is None:
            raise TestFailure("serial socket is not connected")
        self.sock.sendall(text.encode("utf-8"))

    def wait_for(
        self,
        needle: bytes,
        timeout: float,
        label: str,
        start: int | None = None,
        fatal: bool = True,
    ) -> bytes:
        start_at = 0 if start is None else start
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.pump()
            window = bytes(self.buffer[start_at:])
            if fatal:
                check_boot_markers(window, label)
            if needle in window:
                return window
            time.sleep(0.05)
        window = bytes(self.buffer[start_at:])
        raise TestFailure(
            f"timed out after {timeout:.0f}s waiting for {label} "
            f"({needle.decode(errors='replace')!r})\n--- serial tail ---\n{tail_text(window)}"
        )

    def wait_for_root_shell(self, timeout: float = SHELL_TIMEOUT) -> None:
        """Wait for the ttyS0 serial getty to give a root shell.

        Handles both --autologin root (prompt appears directly) and a
        'rigel login:' prompt (send 'root'). The prompt is checked after
        stripping ANSI CSI/OSC sequences and bash shell-integration noise.
        """
        deadline = time.time() + timeout
        last_root_sent = 0.0
        ansi_osc = re.compile(rb"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
        ansi_csi = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")
        while time.time() < deadline:
            self.pump()
            data = bytes(self.buffer)
            check_boot_markers(data, "serial boot")
            raw_tail = data[-4000:]
            cleaned = ansi_csi.sub(b"", ansi_osc.sub(b"", raw_tail))
            last_line = cleaned.replace(b"\r", b"").split(b"\n")[-1]
            # A real root prompt from the autologin shell.
            if re.search(rb"(?:^|\[)root@[^\r\n]{0,80}#[ \t]*", last_line):
                probe_start = len(self.buffer)
                self.send("printf '__RIGEL_%s__\\n' SHELL_READY\n")
                probe_deadline = time.time() + 8.0
                while time.time() < probe_deadline:
                    self.pump()
                    if b"__RIGEL_SHELL_READY__" in bytes(self.buffer[probe_start:]):
                        self.pump()
                        return
                    time.sleep(0.05)
            # Only send 'root' for a standalone login prompt, not for the
            # 'login: root (automatic login)' message from agetty.
            if re.search(rb"login:[ \t]*$", last_line) and time.time() - last_root_sent > 2.0:
                self.send("root\n")
                last_root_sent = time.time()
                time.sleep(0.2)
                continue
            time.sleep(0.1)
        data = bytes(self.buffer)
        raise TestFailure(
            f"timed out after {timeout:.0f}s waiting for the root shell on ttyS0\n"
            f"--- serial tail ---\n{tail_text(data)}"
        )

    def run_command(
        self,
        command: str,
        index: int,
        checks: list[bytes] | None = None,
        timeout: float = COMMAND_TIMEOUT,
    ) -> bytes:
        marker = f"__RIGEL_DONE_{index}__".encode()
        start = len(self.buffer)
        # The printf format keeps the literal marker out of the echoed input
        # line, so seeing the complete marker means the command has finished.
        self.send(f"{command}; printf '__RIGEL_DONE_%d__\\n' {index}\n")
        self.wait_for(marker, timeout, f"shell command: {command}", start=start, fatal=False)
        self.pump()
        chunk = bytes(self.buffer[start:])
        for expected in checks or []:
            if expected not in chunk:
                raise TestFailure(
                    f"shell command {command!r}: missing {expected!r}\n"
                    f"--- output ---\n{clean_text(chunk)}"
                )
        return chunk


class QemuMonitor:
    def __init__(self, path: Path, timeout: float = 15.0):
        self.sock: socket.socket | None = None
        deadline = time.time() + timeout
        last_error: Exception | None = None
        while time.time() < deadline:
            if path.exists():
                try:
                    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    sock.connect(str(path))
                    sock.settimeout(3.0)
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
        deadline = time.time() + 8.0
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


def analyze_screendump(ppm_path: Path) -> tuple[int, int, int, int, int]:
    """Return (width, height, distinct_colours, teal_pixels, dark_pixels)."""
    width, height, rgb = parse_ppm(ppm_path.read_bytes())
    distinct = len({rgb[index : index + 3] for index in range(0, len(rgb), 3)})
    teal = 0
    dark = 0
    for index in range(0, len(rgb), 3):
        r, g, b = rgb[index], rgb[index + 1], rgb[index + 2]
        if g > 150 and b > 130 and r < 150 and g > r + 40:
            teal += 1
        if r < 60 and g < 65 and b < 80:
            dark += 1
    return width, height, distinct, teal, dark


def start_qemu(args: list[str], qemu_log_path: Path) -> subprocess.Popen[bytes]:
    qemu_log = open(qemu_log_path, "wb")
    proc = subprocess.Popen(
        args,
        cwd=BUILD,
        stdin=subprocess.DEVNULL,
        stdout=qemu_log,
        stderr=subprocess.STDOUT,
    )
    proc._rigel_log = qemu_log  # type: ignore[attr-defined]
    return proc


def stop_qemu(proc: subprocess.Popen[bytes] | None) -> None:
    if proc is None:
        return
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=4)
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


def qemu_args(
    qemu: str,
    mode: str,
    accel_args: list[str],
    workdir: Path,
    serial_sock: Path,
    monitor_sock: Path,
    ovmf: tuple[Path, Path] | None,
) -> list[str]:
    args = [
        qemu,
        "-name", f"rigel-arch-{mode.lower()}-test",
        "-machine", "pc",
        "-m", RAM,
        "-smp", SMP,
        "-display", "none",
        "-vga", "none",
        "-device", "bochs-display",
        *accel_args,
        "-drive", f"file={ISO},media=cdrom,readonly=on,format=raw",
        "-netdev", "user,id=n0",
        "-device", "e1000,netdev=n0",
        "-serial", f"unix:{serial_sock},server=on,wait=off",
        "-monitor", f"unix:{monitor_sock},server=on,wait=off",
        "-no-reboot",
    ]
    if mode == "UEFI":
        assert ovmf is not None
        code, vars_src = ovmf
        vars_copy = workdir / "OVMF_VARS.fd"
        shutil.copyfile(vars_src, vars_copy)
        os.chmod(vars_copy, 0o644)
        args.extend(
            [
                "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
                "-drive", f"if=pflash,format=raw,file={vars_copy}",
            ]
        )
    return args


class Checks:
    """Collects and prints named checks for one boot mode."""

    def __init__(self, mode: str):
        self.mode = mode
        self.results: list[tuple[str, bool]] = []

    def record(self, label: str, ok: bool) -> None:
        self.results.append((label, ok))
        if ok:
            print(f"  ok - [{self.mode}] {label}", flush=True)
        else:
            print(f"  FAIL - [{self.mode}] {label}", flush=True)

    def require(self, label: str, ok: bool, detail: str = "") -> None:
        self.record(label, ok)
        if not ok:
            raise TestFailure(
                f"[{self.mode}] failed check: {label}" + (f"\n{detail}" if detail else "")
            )


def strip_terminal_noise(data: bytes) -> str:
    """Decode serial bytes and remove OSC/CSI escape sequences."""
    text = clean_text(data)
    text = re.sub(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)", "", text)
    text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text)
    return text


def parse_value(chunk: bytes, key: str) -> str:
    """Find KEY=value in the command output (last occurrence)."""
    text = strip_terminal_noise(chunk)
    matches = re.findall(rf"(?m)^{re.escape(key)}=(.*)$", text)
    return matches[-1].strip() if matches else ""


def parse_int(chunk: bytes, key: str) -> int:
    raw = parse_value(chunk, key)
    try:
        return int(raw.strip())
    except (TypeError, ValueError):
        return -1


def wait_for_systemd(serial: UnixSerial, state: dict[str, int]) -> bytes:
    """Poll systemctl is-system-running until it leaves 'starting'."""
    last = b""
    for _ in range(20):
        chunk = serial.run_command(
            "st=$(systemctl is-system-running 2>&1 | tr -d '\\n'); "
            "fu=$(systemctl --failed --no-legend --plain 2>/dev/null | wc -l); "
            "printf 'SYSTEMD_STATE=%s\\nFAILED_UNITS=%s\\n' \"$st\" \"$fu\"",
            state["next"],
        )
        state["next"] += 1
        last = chunk
        value = parse_value(chunk, "SYSTEMD_STATE")
        if value not in ("starting", "initializing"):
            return chunk
        time.sleep(1.0)
    return last


def wait_for_desktop(serial: UnixSerial, state: dict[str, int], timeout: float = DESKTOP_TIMEOUT) -> bytes:
    deadline = time.time() + timeout
    last = b""
    while time.time() < deadline:
        chunk = serial.run_command(
            "u=$(ps -eo user=,comm= | awk '$2==\"rigel-desktop\"{print $1; exit}'); "
            "n=$(ps -eo comm= | awk '$1==\"rigel-desktop\"{c++} END{print c+0}'); "
            "printf 'DESKTOP_USER=%s\\nDESKTOP_COUNT=%s\\n' \"$u\" \"$n\"",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        last = chunk
        if parse_value(chunk, "DESKTOP_USER") == "rigel" and parse_int(chunk, "DESKTOP_COUNT") >= 1:
            return chunk
        time.sleep(1.5)
    raise TestFailure(
        f"desktop process (rigel-desktop as user rigel) did not appear within {timeout:.0f}s\n"
        f"--- last process check ---\n{clean_text(last)}"
    )


def wait_for_desktop_screenshot(
    monitor: QemuMonitor,
    workdir: Path,
    checks: Checks,
    label: str,
    png_path: Path,
) -> None:
    ppm_path = workdir / "desktop.ppm"
    deadline = time.time() + SCREENSHOT_TIMEOUT
    best: tuple[int, int, int, int, int] | None = None
    stable_good = 0
    while time.time() < deadline:
        try:
            screendump(monitor, ppm_path)
            width, height, distinct, teal, dark = analyze_screendump(ppm_path)
        except TestFailure:
            time.sleep(1.0)
            continue
        best = (width, height, distinct, teal, dark)
        total = max(1, width * height)
        good = (
            width >= 1024
            and height >= 768
            and distinct >= 32
            and teal >= 500
            and dark >= total // 4
        )
        if good:
            stable_good += 1
            if stable_good >= 2:
                break
        else:
            stable_good = 0
        time.sleep(1.0)
    if best is None:
        raise TestFailure(f"[{label}] no framebuffer screendump could be read")
    width, height, distinct, teal, dark = best
    total = width * height
    if width < 1024 or height < 768:
        raise TestFailure(f"[{label}] desktop screendump is too small: {width}x{height} (need >= 1024x768)")
    if distinct < 32:
        raise TestFailure(f"[{label}] desktop screendump has only {distinct} colours")
    if teal < 500:
        raise TestFailure(f"[{label}] desktop screendump has too few teal accent pixels: {teal}")
    if dark < total // 4:
        raise TestFailure(
            f"[{label}] desktop screendump is not mostly dark graphite ({dark}/{total} dark pixels)"
        )
    checks.record(
        f"QEMU screendump shows the Rigel desktop ({width}x{height}, {distinct} colours, "
        f"{teal} teal pixels, {dark} dark pixels)",
        True,
    )
    # Save the verified screenshot as PNG.
    _, _, rgb = parse_ppm(ppm_path.read_bytes())
    write_png(png_path, width, height, rgb)
    png = png_path.read_bytes()
    checks.require(
        f"desktop screenshot saved as valid PNG ({png_path.name}, {width}x{height}, {len(png)} bytes)",
        png.startswith(b"\x89PNG\r\n\x1a\n") and len(png) > 5000,
    )


# ---------------------------------------------------------------------------
# Rigel 0.19 setup wizard helpers (real QEMU monitor/evdev input + test hooks)
# ---------------------------------------------------------------------------

def send_monitor_key(monitor: QemuMonitor, key: str, delay: float = 0.28) -> None:
    """Send one real PS/2 key event through the QEMU monitor."""
    monitor.command(f"sendkey {key}")
    time.sleep(delay)


def type_monitor_text(monitor: QemuMonitor, text: str, delay: float = 0.10) -> None:
    """Type text into the focused desktop window with real key events."""
    names = {ch: ch for ch in "abcdefghijklmnopqrstuvwxyz0123456789"}
    names.update({" ": "spc", "-": "minus", ".": "dot", "/": "slash"})
    for ch in text:
        send_monitor_key(monitor, names[ch], delay)


def desktop_log_tail(serial: UnixSerial, state: dict[str, int], lines: int = 60) -> str:
    chunk = serial.run_command(f"tail -n {lines} /tmp/rigel-desktop.log 2>/dev/null", state["next"], timeout=10.0)
    state["next"] += 1
    return strip_terminal_noise(chunk)


def wait_desktop_log(
    serial: UnixSerial,
    state: dict[str, int],
    needle: str,
    timeout: float = 45.0,
    min_count: int = 1,
) -> int:
    """Wait until /tmp/rigel-desktop.log contains at least min_count copies."""
    deadline = time.time() + timeout
    count = 0
    while time.time() < deadline:
        cmd = (
            "n=$(grep -F -c -- "
            + shlex.quote(needle)
            + " /tmp/rigel-desktop.log 2>/dev/null || true); "
            "printf 'RIGEL_LOG_COUNT=%s\\n' \"${n:-0}\""
        )
        chunk = serial.run_command(cmd, state["next"], timeout=10.0)
        state["next"] += 1
        count = parse_int(chunk, "RIGEL_LOG_COUNT")
        if count >= min_count:
            return count
        time.sleep(0.25)
    raise TestFailure(
        f"timed out waiting for desktop log {needle!r} (x{min_count}); last count {count}\n"
        f"--- desktop log tail ---\n{desktop_log_tail(serial, state)}"
    )


def count_desktop_log(serial: UnixSerial, state: dict[str, int], needle: str) -> int:
    cmd = (
        "n=$(grep -F -c -- "
        + shlex.quote(needle)
        + " /tmp/rigel-desktop.log 2>/dev/null || true); "
        "printf 'RIGEL_LOG_COUNT=%s\\n' \"${n:-0}\""
    )
    chunk = serial.run_command(cmd, state["next"], timeout=10.0)
    state["next"] += 1
    return parse_int(chunk, "RIGEL_LOG_COUNT")


def capture_screen(monitor: QemuMonitor, workdir: Path, png_path: Path) -> dict:
    """Take a real QEMU screendump, save it as PNG, and return pixel stats."""
    time.sleep(0.25)
    ppm_path = workdir / (png_path.stem + ".ppm")
    screendump(monitor, ppm_path)
    width, height, distinct, teal, dark = analyze_screendump(ppm_path)
    _, _, rgb = parse_ppm(ppm_path.read_bytes())
    write_png(png_path, width, height, rgb)
    return {
        "width": width,
        "height": height,
        "distinct": distinct,
        "teal": teal,
        "dark": dark,
        "rgb": rgb,
        "bytes": png_path.read_bytes(),
    }


def image_diff_fraction(rgb_a: bytes, rgb_b: bytes) -> float:
    """Fraction of sampled pixels that differ between two RGB framebuffers."""
    n = min(len(rgb_a), len(rgb_b))
    step = 3 * 11
    total = 0
    diff = 0
    for index in range(0, n - 2, step):
        total += 1
        if rgb_a[index : index + 3] != rgb_b[index : index + 3]:
            diff += 1
    return diff / total if total else 0.0


def terminal_dump(serial: UnixSerial, state: dict[str, int], token: str, timeout: float = 12.0) -> tuple[str, bool]:
    """Use the documented /tmp/rigel-terminal-dump.request test hook.

    The desktop writes its visible Terminal lines to /tmp/rigel-terminal-dump.txt.
    The token must change on each request so the desktop handles it again.
    """
    chunk = serial.run_command(
        "rm -f /tmp/rigel-terminal-dump.txt /tmp/rigel-terminal-dump.request; "
        f"printf '%s' {shlex.quote(token)} > /tmp/rigel-terminal-dump.request",
        state["next"],
        timeout=10.0,
    )
    state["next"] += 1
    deadline = time.time() + timeout
    ready = False
    while time.time() < deadline:
        chunk = serial.run_command(
            "test -f /tmp/rigel-terminal-dump.txt; printf 'RIGEL_DUMP_READY=%s\\n' $?",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        if parse_value(chunk, "RIGEL_DUMP_READY") == "0":
            ready = True
            break
        time.sleep(0.2)
    chunk = serial.run_command(
        "cat /tmp/rigel-terminal-dump.txt 2>/dev/null; printf '\\n__RIGEL_TERM_END__\\n'",
        state["next"],
        timeout=8.0,
    )
    state["next"] += 1
    return strip_terminal_noise(chunk), ready


def read_setup_file(serial: UnixSerial, state: dict[str, int], user: str = "rigel") -> dict:
    home = f"/home/{user}"
    chunk = serial.run_command(
        f"stat -c 'SETUP_DIR_MODE=%a' {home}/.config/rigel 2>/dev/null; "
        f"stat -c 'SETUP_FILE_MODE=%a OWNER=%U:%G' {home}/.config/rigel/setup.toml 2>/dev/null; "
        f"printf '__SETUP_BEGIN__\\n'; cat {home}/.config/rigel/setup.toml 2>/dev/null; "
        "printf '\\n__SETUP_END__\\n'",
        state["next"],
        timeout=10.0,
    )
    state["next"] += 1
    text = strip_terminal_noise(chunk)
    begin = text.rfind("__SETUP_BEGIN__")
    end = text.rfind("__SETUP_END__")
    body = text[begin + len("__SETUP_BEGIN__") : end].strip() if begin >= 0 and end > begin else ""
    return {
        "dir_mode": parse_value(chunk, "SETUP_DIR_MODE"),
        "file_mode": parse_value(chunk, "SETUP_FILE_MODE"),
        "body": body,
        "raw": text,
    }


def run_wizard_checks(
    serial: UnixSerial,
    monitor: QemuMonitor,
    state: dict[str, int],
    checks: Checks,
    workdir: Path,
    mode: str,
    desktop_png: Path,
) -> None:
    """Drive the first-boot wizard with real monitor key events and verify it."""
    prefix = f"rigel-wizard-{mode.lower()}"
    wiz = lambda name: BUILD / f"{prefix}-{name}.png"

    # A. First boot: wizard opens automatically, in front, before any setup file.
    wait_desktop_log(serial, state, "Rigel Setup: opened (first boot)", 45)
    wait_desktop_log(serial, state, "Rigel Setup: step=welcome", 15)
    chunk = serial.run_command(
        "test -e /home/rigel/.config/rigel/setup.toml; printf 'SETUP_EXISTS=%s\\n' $?; "
        "printf 'GLOBAL_ADDR=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"; "
        "rigel-net status 2>&1 | tr '\\n' ' '; printf '\\n'",
        state["next"],
    )
    state["next"] += 1
    status_text = strip_terminal_noise(chunk).lower()
    checks.require(
        "first boot opens the Rigel Setup wizard automatically (no setup.toml yet; network still off/DOWN)",
        parse_value(chunk, "SETUP_EXISTS") == "1"
        and parse_int(chunk, "GLOBAL_ADDR") == 0
        and ("down" in status_text or "off" in status_text),
        clean_text(chunk),
    )
    welcome = capture_screen(monitor, workdir, wiz("welcome"))
    checks.require(
        f"wizard Welcome screendump saved as valid PNG ({wiz('welcome').name}, "
        f"{welcome['width']}x{welcome['height']}, {welcome['teal']} teal pixels)",
        welcome["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and welcome["width"] >= 1024
        and welcome["height"] >= 768
        and welcome["teal"] >= 500
        and welcome["dark"] >= (welcome["width"] * welcome["height"]) // 4,
    )

    # B. Offline default path: Keep it offline + Just the basics, without changing defaults.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: step=network", 15)
    capture_screen(monitor, workdir, wiz("network"))
    send_monitor_key(monitor, "ret")  # keeps the default "Keep it offline"
    send_monitor_key(monitor, "ret")  # Continue
    wait_desktop_log(serial, state, "Rigel Setup: network=off", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=coding", 15)
    capture_screen(monitor, workdir, wiz("coding"))
    send_monitor_key(monitor, "ret")  # keeps the default "Just the basics"
    send_monitor_key(monitor, "ret")  # Continue
    wait_desktop_log(serial, state, "Rigel Setup: profile=basics", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=agents", 15)
    capture_screen(monitor, workdir, wiz("agents-offline"))
    send_monitor_key(monitor, "up")  # wrap from Claude Code to Continue
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: step=privacy", 15)
    capture_screen(monitor, workdir, wiz("privacy"))
    send_monitor_key(monitor, "ret")  # Install is focused by default on Privacy
    wait_desktop_log(serial, state, "Rigel Setup: step=finish", 45)
    offline_finish = capture_screen(monitor, workdir, wiz("finish-offline"))
    checks.require(
        f"offline default profile finishes without network (finish screendump {wiz('finish-offline').name})",
        offline_finish["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and offline_finish["teal"] >= 500
        and offline_finish["dark"] >= (offline_finish["width"] * offline_finish["height"]) // 4,
    )
    setup = read_setup_file(serial, state)
    body = setup["body"]
    checks.require(
        "offline setup.toml is mode 600 owned by rigel (dir 700), profile basics, network off, agents [], basics ok",
        setup["dir_mode"] == "700"
        and setup["file_mode"].startswith("600")
        and "OWNER=rigel:rigel" in setup["file_mode"]
        and "completed = true" in body
        and 'profile = "basics"' in body
        and 'network = "off"' in body
        and "agents = []" in body
        and all(f"{key} = \"ok\"" in body for key in ("git", "node", "npm", "python", "curl"))
        and 'claude = "skipped"' in body
        and 'codex = "skipped"' in body,
        f"dir={setup['dir_mode']} file={setup['file_mode']}\n{body}\n{setup['raw']}",
    )
    chunk = serial.run_command(
        "printf 'GLOBAL_ADDR=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"; "
        "n=$(ps -eo comm= | grep -Ec '^(dhcpcd|NetworkManager|systemd-networkd|systemd-network)$'); "
        "printf 'NET_PROCS=%s\\n' \"$n\"; "
        "su - rigel -c 'test -x /home/rigel/.local/bin/claude; echo CLAUDE=$?; test -x /home/rigel/.local/bin/codex; echo CODEX=$?'",
        state["next"],
    )
    state["next"] += 1
    checks.require(
        "Keep it offline path leaves no IPv4 lease, no DHCP daemon and no agent binaries installed",
        parse_int(chunk, "GLOBAL_ADDR") == 0
        and parse_int(chunk, "NET_PROCS") == 0
        and "CLAUDE=1" in strip_terminal_noise(chunk)
        and "CODEX=1" in strip_terminal_noise(chunk),
        clean_text(chunk),
    )
    send_monitor_key(monitor, "ret")  # Close Finish
    wait_desktop_log(serial, state, "Rigel Setup: finished", 15)

    # C. rigel-setup reopens the wizard in the running desktop.
    chunk = serial.run_command("su - rigel -c 'rigel-setup' 2>&1; printf 'REOPEN_RC=%s\\n' $?", state["next"])
    state["next"] += 1
    checks.require(
        "rigel-setup command reopens the wizard in the running desktop",
        parse_value(chunk, "REOPEN_RC") == "0" and "reopening wizard" in strip_terminal_noise(chunk).lower(),
        clean_text(chunk),
    )
    wait_desktop_log(serial, state, "Rigel Setup: reopened", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=welcome", 15, min_count=2)

    # D. Online Agent coder path: real monitor key events turn network on, pick
    #    Agent coder preloaded, and install Claude Code + Codex with npm.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: step=network", 15, min_count=2)
    send_monitor_key(monitor, "down")  # move to "Turn network on for setup"
    send_monitor_key(monitor, "ret")   # choose it (focus moves to Continue)
    send_monitor_key(monitor, "ret")   # Continue -> rigel-setup-apply --network-on
    wait_desktop_log(serial, state, "Rigel Setup: network=starting", 15)
    wait_desktop_log(serial, state, "Rigel Setup: network=on", 60)
    wait_desktop_log(serial, state, "Rigel Setup: step=coding", 15, min_count=2)
    lease = serial.run_command(
        "ip -4 -o addr show scope global 2>/dev/null; "
        "printf 'LEASED=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | grep -c 'inet ')\"",
        state["next"],
    )
    state["next"] += 1
    checks.require(
        "wizard network choice runs rigel-net on and gets a real IPv4 DHCP lease (top bar NET ON)",
        parse_int(lease, "LEASED") >= 1 and "inet " in strip_terminal_noise(lease),
        clean_text(lease),
    )
    capture_screen(monitor, workdir, wiz("coding-online"))
    send_monitor_key(monitor, "down")
    send_monitor_key(monitor, "down")
    send_monitor_key(monitor, "ret")  # select Agent coder preloaded (focus Continue)
    send_monitor_key(monitor, "ret")  # Continue
    wait_desktop_log(serial, state, "Rigel Setup: profile=agent", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=agents", 15, min_count=2)
    capture_screen(monitor, workdir, wiz("agents-online"))
    send_monitor_key(monitor, "up")   # wrap from Claude Code to Continue
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: agents=claude,codex", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=privacy", 15, min_count=2)
    send_monitor_key(monitor, "ret")  # Install
    wait_desktop_log(serial, state, "Rigel Setup: step=install", 15, min_count=2)
    wait_desktop_log(serial, state, "Rigel Setup: install started", 15)
    time.sleep(1.0)
    capture_screen(monitor, workdir, wiz("install"))
    wait_desktop_log(serial, state, "Rigel Setup: install done", 300)
    wait_desktop_log(serial, state, "Rigel Setup: step=finish", 30, min_count=2)
    finish = capture_screen(monitor, workdir, wiz("finish"))
    checks.require(
        f"online Agent coder install reaches the Finish screen with all 7 items verified ({wiz('finish').name})",
        finish["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and finish["teal"] >= 500
        and finish["dark"] >= (finish["width"] * finish["height"]) // 4,
    )
    done_line = serial.run_command(
        "grep -F 'Rigel Setup: install done' /tmp/rigel-desktop.log | tail -n 1; "
        "grep -F 'Rigel Setup: saved ' /tmp/rigel-desktop.log | tail -n 1",
        state["next"],
    )
    state["next"] += 1
    done_text = strip_terminal_noise(done_line)
    checks.require(
        "wizard reports real install results ok=7 failed=0 skipped=0 and saves setup.toml",
        "install done ok=7 failed=0 skipped=0" in done_text
        and "saved /home/rigel/.config/rigel/setup.toml" in done_text,
        done_text,
    )
    helper = serial.run_command("cat /tmp/rigel-setup-install.log 2>/dev/null; printf '\\n__HELPER_END__\\n'", state["next"])
    state["next"] += 1
    helper_text = strip_terminal_noise(helper)
    helper_lower = helper_text.lower()
    checks.require(
        "installer log has real claude/codex npm install results, DONE|0 and no API keys or tokens",
        "TOOL|claude|ok|2.1.353 (Claude Code)" in helper_text
        and "TOOL|codex|ok|codex-cli 0.179.0" in helper_text
        and "DONE|0" in helper_text
        and "api_key" not in helper_lower
        and "sk-ant" not in helper_lower
        and "bearer " not in helper_lower,
        helper_text,
    )
    setup = read_setup_file(serial, state)
    body = setup["body"]
    checks.require(
        "online setup.toml says profile agent, network on, agents claude-code+codex, claude=ok codex=ok, mode 600",
        setup["file_mode"].startswith("600")
        and "OWNER=rigel:rigel" in setup["file_mode"]
        and 'profile = "agent"' in body
        and 'network = "on"' in body
        and 'agents = ["claude-code", "codex"]' in body
        and 'claude = "ok"' in body
        and 'codex = "ok"' in body
        and all(f"{key} = \"ok\"" in body for key in ("git", "node", "npm", "python", "curl"))
        and 'claude = "2.1.353 (Claude Code)"' in body
        and 'codex = "codex-cli 0.179.0"' in body,
        f"file={setup['file_mode']}\n{body}\n{setup['raw']}",
    )

    # E. Real binaries installed for user rigel, real versions and help output.
    chunk = serial.run_command(
        "su - rigel -c 'B=/home/rigel/.local/bin; "
        "printf \"CLAUDE_PATH=%s\\n\" \"$B/claude\"; test -x \"$B/claude\"; printf \"CLAUDE_EXEC=%s\\n\" $?; "
        "printf \"CLAUDE_VERSION=%s\\n\" \"$(\"$B/claude\" --version 2>&1 | head -n1)\"; "
        "printf \"CODEX_PATH=%s\\n\" \"$B/codex\"; test -x \"$B/codex\"; printf \"CODEX_EXEC=%s\\n\" $?; "
        "printf \"CODEX_VERSION=%s\\n\" \"$(\"$B/codex\" --version 2>&1 | head -n1)\"; "
        "printf \"CODEX_HELP=%s\\n\" \"$(\"$B/codex\" --help 2>&1 | head -n1)\"'",
        state["next"],
        timeout=45.0,
    )
    state["next"] += 1
    agent_paths = strip_terminal_noise(chunk)
    checks.require(
        "real Claude Code and Codex binaries exist in ~/.local/bin and run --version/--help as rigel "
        "(claude 2.1.353, codex-cli 0.179.0)",
        parse_value(chunk, "CLAUDE_PATH") == "/home/rigel/.local/bin/claude"
        and parse_value(chunk, "CLAUDE_EXEC") == "0"
        and parse_value(chunk, "CLAUDE_VERSION") == "2.1.353 (Claude Code)"
        and parse_value(chunk, "CODEX_PATH") == "/home/rigel/.local/bin/codex"
        and parse_value(chunk, "CODEX_EXEC") == "0"
        and parse_value(chunk, "CODEX_VERSION") == "codex-cli 0.179.0"
        and bool(parse_value(chunk, "CODEX_HELP")),
        agent_paths,
    )

    # F. Close Finish; open the desktop Terminal with real Alt+1 key and run
    #    the installed agents there. Read visible Terminal lines with the
    #    documented dump hook.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: finished", 15, min_count=2)
    send_monitor_key(monitor, "alt-1", 0.6)
    initial, ready0 = terminal_dump(serial, state, "t0")
    checks.require(
        "desktop Terminal opens after Finish (Alt+1) and shows the live rigel bash prompt",
        ready0 and "rigel:" in initial,
        initial,
    )
    type_monitor_text(monitor, "claude --version")
    send_monitor_key(monitor, "ret", 1.2)
    claude_dump, ready1 = terminal_dump(serial, state, "t1")
    checks.require(
        "Terminal runs the installed Claude Code binary in the desktop and prints 2.1.353 (Claude Code)",
        ready1 and "claude --version" in claude_dump and "2.1.353 (Claude Code)" in claude_dump,
        claude_dump,
    )
    type_monitor_text(monitor, "codex --version")
    send_monitor_key(monitor, "ret", 1.2)
    codex_dump, ready2 = terminal_dump(serial, state, "t2")
    checks.require(
        "Terminal runs the installed Codex binary in the desktop and prints codex-cli 0.179.0",
        ready2 and "codex --version" in codex_dump and "codex-cli 0.179.0" in codex_dump,
        codex_dump,
    )
    capture_screen(monitor, workdir, wiz("terminal"))

    # G. Second desktop session (same saved setup.toml) skips the wizard.
    #    The live ISO has no disk persistence yet; restarting tty1's desktop
    #    session proves the skip path without pretending a power cycle works.
    serial.run_command("rigel-net off >/dev/null 2>&1; sleep 1", state["next"], timeout=20.0)
    state["next"] += 1
    opened_before = count_desktop_log(serial, state, "Rigel Setup: opened (first boot)")
    hash_before = serial.run_command(
        "sha256sum /home/rigel/.config/rigel/setup.toml | cut -d' ' -f1; "
        "printf 'SETUP_MODE=%s\\n' \"$(stat -c '%a' /home/rigel/.config/rigel/setup.toml)\"",
        state["next"],
    )
    state["next"] += 1
    serial.run_command("systemctl restart getty@tty1", state["next"], timeout=20.0)
    state["next"] += 1
    wait_desktop_log(serial, state, "Rigel Setup: skipped (setup file exists)", 60)
    time.sleep(1.0)
    wait_for_desktop(serial, state)
    opened_after = count_desktop_log(serial, state, "Rigel Setup: opened (first boot)")
    skipped_after = count_desktop_log(serial, state, "Rigel Setup: skipped (setup file exists)")
    checks.require(
        "second desktop session with saved setup.toml skips the wizard (opened first boot once, skipped once)",
        opened_before == 1 and opened_after == 1 and skipped_after >= 1,
        f"opened before={opened_before} after={opened_after} skipped={skipped_after}\n"
        + desktop_log_tail(serial, state, 20),
    )
    hash_after = serial.run_command(
        "sha256sum /home/rigel/.config/rigel/setup.toml | cut -d' ' -f1; "
        "printf 'SETUP_MODE=%s\\n' \"$(stat -c '%a' /home/rigel/.config/rigel/setup.toml)\"",
        state["next"],
    )
    state["next"] += 1
    hash_a = strip_terminal_noise(hash_before)
    hash_b = strip_terminal_noise(hash_after)
    first_hash = next((ln.strip() for ln in hash_a.splitlines() if re.match(r"^[0-9a-f]{64}$", ln.strip())), "")
    second_hash = next((ln.strip() for ln in hash_b.splitlines() if re.match(r"^[0-9a-f]{64}$", ln.strip())), "")
    checks.require(
        "setup.toml stays unchanged, mode 600 after a second desktop session",
        bool(first_hash) and first_hash == second_hash
        and parse_value(hash_after, "SETUP_MODE") == "600",
        hash_a + "\n---\n" + hash_b,
    )

    # Fresh 0.19 desktop screenshot after the second session (wizard skipped).
    wait_for_desktop_screenshot(monitor, workdir, checks, mode, desktop_png)
    _, _, desktop_rgb = parse_ppm((workdir / "desktop.ppm").read_bytes())
    diff = image_diff_fraction(welcome["rgb"], desktop_rgb)
    checks.require(
        f"fresh 0.19 desktop screenshot is normal desktop without wizard overlay (pixel diff {diff:.2%} from Welcome)",
        diff > 0.05,
    )


def run_mode(
    qemu: str,
    mode: str,
    accel_args: list[str],
    ovmf: tuple[Path, Path] | None,
) -> list[tuple[str, bool]]:
    prefix = "arch-bios" if mode == "BIOS" else "arch-uefi"
    serial_log = BUILD / f"{prefix}.log"
    qemu_log_path = BUILD / f"{prefix}-qemu.log"
    screenshot = BUILD / f"rigel-arch-{mode.lower()}.png"
    for old in (serial_log, qemu_log_path, screenshot):
        try:
            old.unlink()
        except FileNotFoundError:
            pass

    workdir = Path(tempfile.mkdtemp(prefix=f"rigel-{prefix}-", dir=BUILD))
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    args = qemu_args(qemu, mode, accel_args, workdir, serial_sock, monitor_sock, ovmf)
    proc: subprocess.Popen[bytes] | None = None
    serial: UnixSerial | None = None
    monitor: QemuMonitor | None = None
    checks = Checks(mode)
    state = {"next": 1}
    started = time.time()
    print(f"\nBooting Rigel Arch ISO under {mode} ({' '.join(accel_args) or 'default accel'})...", flush=True)
    try:
        proc = start_qemu(args, qemu_log_path)
        serial = UnixSerial(serial_sock, timeout=20.0)
        monitor = QemuMonitor(monitor_sock, timeout=20.0)

        serial.wait_for_root_shell(timeout=SHELL_TIMEOUT)
        print(f"  root shell reached on ttyS0 after {time.time() - started:.1f}s", flush=True)

        # 1. Clean boot: no fatal markers, systemd not in emergency/maintenance,
        #    and no failed units.
        boot_serial = bytes(serial.buffer)
        clean = not any(marker in boot_serial for marker in FATAL_BOOT_MARKERS)
        checks.require(
            "clean boot with no systemd emergency shell or fatal serial markers",
            clean,
            tail_text(boot_serial),
        )
        systemd_chunk = wait_for_systemd(serial, state)
        systemd_state = parse_value(systemd_chunk, "SYSTEMD_STATE")
        failed_units = parse_int(systemd_chunk, "FAILED_UNITS")
        checks.require(
            f"systemd is '{systemd_state or 'unknown'}' with {failed_units} failed units",
            systemd_state in ("running", "degraded") and failed_units == 0,
            clean_text(systemd_chunk),
        )

        # 2. Root shell on ttyS0, hostname and os-release.
        chunk = serial.run_command(
            "printf 'WHOAMI=%s\\nTTY_DEV=%s\\nHOSTNAME_NOW=%s\\n' "
            "\"$(whoami)\" \"$(tty)\" \"$(hostnamectl --static 2>/dev/null || cat /etc/hostname)\"",
            state["next"],
        )
        state["next"] += 1
        root_ok = parse_value(chunk, "WHOAMI") == "root" and parse_value(chunk, "TTY_DEV") == "/dev/ttyS0"
        checks.require(
            "root serial shell runs on /dev/ttyS0 (root shell only on a tty)",
            root_ok,
            clean_text(chunk),
        )
        checks.require(
            "hostname is rigel",
            parse_value(chunk, "HOSTNAME_NOW") == "rigel",
            clean_text(chunk),
        )

        os_chunk = serial.run_command("cat /etc/os-release", state["next"])
        state["next"] += 1
        os_text = strip_terminal_noise(os_chunk)
        os_ok = (
            re.search(r'(?m)^NAME="Rigel"$', os_text) is not None
            and re.search(r'(?m)^PRETTY_NAME="Rigel 0\.19"$', os_text) is not None
            and re.search(r"(?m)^ID=rigel$", os_text) is not None
            and re.search(r'(?m)^ID_LIKE="?arch"?$', os_text) is not None
            and re.search(r'(?m)^VERSION_ID="0\.19"$', os_text) is not None
            and re.search(r'(?m)^VERSION="0\.19', os_text) is not None
        )
        missing_os = [
            needle
            for needle in (
                'NAME="Rigel"',
                'PRETTY_NAME="Rigel 0.19"',
                "ID=rigel",
                "ID_LIKE=arch",
                'VERSION_ID="0.19"',
            )
            if needle not in os_text
        ]
        checks.require(
            'os-release is NAME="Rigel", PRETTY_NAME="Rigel 0.19", ID=rigel, ID_LIKE=arch, VERSION_ID="0.19"',
            os_ok,
            f"missing: {missing_os}\n{os_text}",
        )

        # 3. Arch kernel, Linux x86_64 and ISO boot cmdline.
        chunk = serial.run_command(
            "printf 'UNAME_S=%s\\nUNAME_R=%s\\nUNAME_M=%s\\nLINUX_PKG=%s\\nCMDLINE=%s\\n' "
            "\"$(uname -s)\" \"$(uname -r)\" \"$(uname -m)\" "
            "\"$(pacman -Q linux 2>/dev/null)\" \"$(cat /proc/cmdline)\"",
            state["next"],
        )
        state["next"] += 1
        kernel_text = clean_text(chunk)
        uname_s = parse_value(chunk, "UNAME_S")
        uname_r = parse_value(chunk, "UNAME_R")
        uname_m = parse_value(chunk, "UNAME_M")
        linux_pkg = parse_value(chunk, "LINUX_PKG")
        cmdline = parse_value(chunk, "CMDLINE")
        checks.require(
            f"Arch Linux kernel is running (Linux {uname_r} {uname_m}; package: {linux_pkg})",
            uname_s == "Linux"
            and uname_m == "x86_64"
            and bool(uname_r)
            and re.match(r"^linux \d+\.\d+", linux_pkg) is not None,
            kernel_text,
        )
        checks.require(
            "booted from the Rigel Arch ISO (cmdline has archisobasedir=rigel and archiso search uuid/label)",
            "archisobasedir=rigel" in cmdline
            and ("archisosearchuuid=" in cmdline or "archisolabel=RIGEL" in cmdline),
            kernel_text,
        )

        # 4. Desktop runs as the non-root live user rigel; tty1 getty uses rigel.
        wait_for_desktop(serial, state)
        chunk = serial.run_command(
            "u=$(ps -eo user=,comm= | awk '$2==\"rigel-desktop\"{print $1; exit}'); "
            "n=$(ps -eo comm= | awk '$1==\"rigel-desktop\"{c++} END{print c+0}'); "
            "printf 'DESKTOP_USER=%s\\nDESKTOP_COUNT=%s\\n' \"$u\" \"$n\"",
            state["next"],
        )
        state["next"] += 1
        desktop_user = parse_value(chunk, "DESKTOP_USER")
        desktop_count = parse_int(chunk, "DESKTOP_COUNT")
        checks.require(
            f"Rigel desktop process is running as user '{desktop_user}' ({desktop_count} process)",
            desktop_user == "rigel" and desktop_count >= 1,
            clean_text(chunk),
        )
        chunk = serial.run_command(
            "uid=$(id -u rigel 2>&1); groups=$(id -nG rigel 2>&1); home=$(test -d /home/rigel && echo yes || echo no); "
            "printf 'RIGEL_UID=%s\\nRIGEL_GROUPS=%s\\nRIGEL_HOME=%s\\n' \"$uid\" \"$groups\" \"$home\"",
            state["next"],
        )
        state["next"] += 1
        rigel_uid = parse_int(chunk, "RIGEL_UID")
        groups = parse_value(chunk, "RIGEL_GROUPS")
        checks.require(
            f"live user rigel is non-root (uid {rigel_uid}), has /home/rigel and groups: {groups}",
            rigel_uid > 0
            and parse_value(chunk, "RIGEL_HOME") == "yes"
            and "wheel" in groups.split()
            and "video" in groups.split()
            and "input" in groups.split(),
            clean_text(chunk),
        )
        chunk = serial.run_command(
            "l=$(grep -h 'ExecStart=' /etc/systemd/system/getty@tty1.service.d/autologin.conf 2>/dev/null | tr -d '\\n'); "
            "dt=$(ps -eo tty=,comm= | awk '$2==\"rigel-desktop\"{print $1; exit}'); "
            "printf 'TTY1_GETTY=%s\\nTTY1_DESKTOP_TTY=%s\\n' \"$l\" \"$dt\"",
            state["next"],
        )
        state["next"] += 1
        getty_line = parse_value(chunk, "TTY1_GETTY")
        checks.require(
            "tty1 getty auto-logs in the non-root live user rigel",
            "tty1" in getty_line
            and "--autologin rigel" in getty_line
            and parse_value(chunk, "TTY1_DESKTOP_TTY") == "tty1",
            clean_text(chunk),
        )

        # 5. bash works and is the login shell in a real shell.
        chunk = serial.run_command(
            "bash -c 'printf \"BASH_VERSION=%s\\n\" \"$BASH_VERSION\"'; "
            "printf 'BASH_PATH=%s\\nSHELL_COMM=%s\\n' \"$(command -v bash)\" \"$(ps -p $$ -o comm= | tr -d ' ')\"",
            state["next"],
        )
        state["next"] += 1
        bash_version = parse_value(chunk, "BASH_VERSION")
        shell_comm = parse_value(chunk, "SHELL_COMM")
        checks.require(
            f"bash works (GNU bash {bash_version}; serial shell process: {shell_comm}; {parse_value(chunk, 'BASH_PATH')})",
            re.match(r"^\d+\.\d+", bash_version) is not None
            and parse_value(chunk, "BASH_PATH") in ("/usr/bin/bash", "/bin/bash")
            and shell_comm == "bash",
            clean_text(chunk),
        )

        # 6. pacman works offline with a populated database and core/extra repos.
        chunk = serial.run_command(
            "count=$(pacman -Q 2>/dev/null | wc -l); "
            "linux_pkg=$(pacman -Q linux 2>/dev/null); bash_pkg=$(pacman -Q bash 2>/dev/null); "
            "sudo_pkg=$(pacman -Q sudo 2>/dev/null); "
            "repos=$(pacman-conf --repo-list 2>&1 | paste -sd, -); "
            "printf 'PKG_COUNT=%s\\nPKG_LINUX=%s\\nPKG_BASH=%s\\nPKG_SUDO=%s\\nREPOS=%s\\n' "
            "\"$count\" \"$linux_pkg\" \"$bash_pkg\" \"$sudo_pkg\" \"$repos\"",
            state["next"],
        )
        state["next"] += 1
        pkg_count = parse_int(chunk, "PKG_COUNT")
        pkg_linux = parse_value(chunk, "PKG_LINUX")
        pkg_bash = parse_value(chunk, "PKG_BASH")
        pkg_sudo = parse_value(chunk, "PKG_SUDO")
        checks.require(
            f"pacman database is populated and works offline ({pkg_count} packages; {pkg_linux}; {pkg_bash}; {pkg_sudo})",
            pkg_count > 50
            and re.match(r"^linux \d+\.\d+", pkg_linux) is not None
            and re.match(r"^bash \d+\.\d+", pkg_bash) is not None
            and re.match(r"^sudo \d+\.\d+", pkg_sudo) is not None,
            clean_text(chunk),
        )
        repos = [r.strip() for r in parse_value(chunk, "REPOS").split(",") if r.strip()]
        checks.require(
            f"pacman standard repos are enabled ({', '.join(repos) or 'none'})",
            "core" in repos and "extra" in repos,
            clean_text(chunk),
        )

        # 7. Required developer tools are installed and run.
        commands = "bash cp git curl nano less node npm python ssh sudo pacman ip dhcpcd rigel-net"
        chunk = serial.run_command(
            "for c in " + commands + "; do p=$(command -v \"$c\" 2>/dev/null); "
            "printf 'CMD_%s=%s\\n' \"$c\" \"${p:-MISSING}\"; done",
            state["next"],
        )
        state["next"] += 1
        missing_cmds = [
            c for c in commands.split() if not parse_value(chunk, "CMD_" + c).startswith("/")
        ]
        checks.require(
            "required commands exist (bash, coreutils cp, git, curl, nano, less, node, npm, python, ssh, sudo, pacman, ip, dhcpcd, rigel-net)",
            not missing_cmds,
            f"missing: {missing_cmds}\n{clean_text(chunk)}",
        )

        chunk = serial.run_command(
            "printf 'VER_GIT=%s\\n' \"$(git --version 2>&1 | head -n1)\"; "
            "printf 'VER_CURL=%s\\n' \"$(curl --version 2>&1 | head -n1)\"; "
            "printf 'VER_NANO=%s\\n' \"$(nano --version 2>&1 | head -n1)\"; "
            "printf 'VER_LESS=%s\\n' \"$(less --version 2>&1 | head -n1)\"; "
            "printf 'VER_NODE=%s\\n' \"$(node --version 2>&1)\"; "
            "printf 'VER_NPM=%s\\n' \"$(npm --version 2>&1 | tail -n1)\"; "
            "printf 'VER_PYTHON=%s\\n' \"$(python --version 2>&1 | head -n1)\"; "
            "printf 'VER_SSH=%s\\n' \"$(ssh -V 2>&1 | head -n1)\"; "
            "printf 'VER_SUDO=%s\\n' \"$(sudo --version 2>&1 | head -n1)\"; "
            "printf 'VER_PACMAN=%s\\n' \"$(pacman --version 2>&1 | tr '\\n' ' ' | grep -o 'Pacman v[^ ]*' | head -n1)\"; "
            "printf 'VER_BASH=%s\\n' \"$(bash --version 2>&1 | head -n1)\"; "
            "printf 'VER_CP=%s\\n' \"$(cp --version 2>&1 | head -n1)\"",
            state["next"],
        )
        state["next"] += 1
        version_text = clean_text(chunk)
        ver = {
            key: parse_value(chunk, "VER_" + key)
            for key in ("GIT", "CURL", "NANO", "LESS", "NODE", "NPM", "PYTHON", "SSH", "SUDO", "PACMAN", "BASH", "CP")
        }
        checks.require(
            "developer tools run (git, curl, nano, less, node, npm, python, ssh, sudo, pacman, bash, coreutils)",
            ver["GIT"].startswith("git version ")
            and ver["CURL"].startswith("curl ")
            and ver["NANO"].startswith("GNU nano")
            and ver["LESS"].startswith("less ")
            and re.match(r"^v\d+\.", ver["NODE"]) is not None
            and re.match(r"^\d+\.\d+", ver["NPM"]) is not None
            and ver["PYTHON"].startswith("Python 3.")
            and ver["SSH"].startswith("OpenSSH_")
            and ver["SUDO"].startswith("Sudo version ")
            and "Pacman v" in ver["PACMAN"]
            and ver["BASH"].startswith("GNU bash, version ")
            and "GNU coreutils" in ver["CP"],
            version_text,
        )

        # 7b. Rigel 0.19 installer commands exist and the disk list excludes the live CD.
        chunk = serial.run_command(
            "printf 'INSTALL_HELP_RC=%s\\n' \"$(/usr/bin/rigel-install --help >/dev/null 2>&1; echo $?)\"; "
            "printf 'APPLY_HELP_RC=%s\\n' \"$(/usr/bin/rigel-install-apply --help >/dev/null 2>&1; echo $?)\"; "
            "/usr/bin/rigel-install-apply --list-disks > /tmp/rigel-install-disks.out 2>&1; "
            "printf 'LIST_RC=%s\\n' \"$?\"; cat /tmp/rigel-install-disks.out; printf '\\n'",
            state["next"],
            timeout=20.0,
        )
        state["next"] += 1
        disk_list_text = strip_terminal_noise(chunk)
        checks.require(
            "rigel-install and rigel-install-apply exist with --help; --list-disks excludes the live CD",
            parse_value(chunk, "INSTALL_HELP_RC") == "0"
            and parse_value(chunk, "APPLY_HELP_RC") == "0"
            and parse_value(chunk, "LIST_RC") == "0"
            and "/dev/sr0" not in disk_list_text
            and "/dev/cdrom" not in disk_list_text
            and "DISK|/dev/loop" not in disk_list_text,
            clean_text(chunk),
        )

        # 8. Real sudo works passwordless for the non-root live user.
        chunk = serial.run_command(
            "out=$(su - rigel -c 'sudo -n id -u' 2>&1); rc=$?; "
            "printf 'SUDO_OUT=%s\\nSUDO_RC=%s\\n' \"$out\" \"$rc\"",
            state["next"],
        )
        state["next"] += 1
        checks.require(
            "sudo works without a password for user rigel (sudo -n id -u = 0)",
            parse_value(chunk, "SUDO_OUT") == "0" and parse_value(chunk, "SUDO_RC") == "0",
            clean_text(chunk),
        )

        # 9. Privacy defaults at boot: first non-lo link DOWN, no IPv4, no DHCP
        #    or network daemon, and rigel-net status reports off/down.
        iface_expr = (
            "IFACE=$(ip -o link show | awk -F': ' '$2 != \"lo\" {sub(/@.*/,\"\",$2); print $2; exit}'); "
        )
        chunk = serial.run_command(
            iface_expr
            + "printf 'IFACE=%s\\n' \"$IFACE\"; "
            "if [ -n \"$IFACE\" ]; then "
            "oper=$(cat \"/sys/class/net/$IFACE/operstate\" 2>&1); "
            "addr=$(ip -4 -o addr show dev \"$IFACE\" scope global 2>/dev/null | wc -l); "
            "link=$(ip -o link show dev \"$IFACE\"); "
            "printf 'OPERSTATE=%s\\nADDR_COUNT=%s\\nLINK=%s\\n' \"$oper\" \"$addr\" \"$link\"; fi",
            state["next"],
        )
        state["next"] += 1
        iface = parse_value(chunk, "IFACE")
        oper = parse_value(chunk, "OPERSTATE")
        addr_count = parse_int(chunk, "ADDR_COUNT")
        link = parse_value(chunk, "LINK")
        checks.require(
            f"network interface {iface or '(none)'} exists and is DOWN at boot (operstate={oper})",
            bool(iface) and oper == "down" and "state DOWN" in link,
            clean_text(chunk),
        )
        checks.require(
            "network interface has no IPv4 address at boot (no DHCP client ran)",
            bool(iface) and addr_count == 0,
            clean_text(chunk),
        )
        chunk = serial.run_command(
            "n=$(ps -eo comm= | grep -Ec '^(dhcpcd|NetworkManager|systemd-networkd|systemd-network)$'); "
            "printf 'NET_PROCS=%s\\n' \"$n\"",
            state["next"],
        )
        state["next"] += 1
        checks.require(
            "no dhcpcd, NetworkManager or systemd-networkd process is running at boot",
            parse_int(chunk, "NET_PROCS") == 0,
            clean_text(chunk),
        )
        chunk = serial.run_command(
            iface_expr + "rigel-net status 2>&1",
            state["next"],
        )
        state["next"] += 1
        status_text = clean_text(chunk)
        status_lower = status_text.lower()
        checks.require(
            "rigel-net status reports network off/DOWN at boot",
            ("down" in status_lower or "off" in status_lower)
            and "error" not in status_lower
            and "command not found" not in status_lower,
            status_text,
        )

        # 10. Drive the first-boot setup wizard with real key events:
        #     offline defaults, rigel-setup reopen, network on, real npm agent
        #     install, setup.toml, Terminal agent versions, second session skip.
        run_wizard_checks(serial, monitor, state, checks, workdir, mode, screenshot)

        # 11. Exercise the on-demand network toggle. This is a real check: the
        #     interface must get a lease with QEMU user networking, then go down.
        chunk = serial.run_command(
            "rigel-net on > /tmp/rigel-net-on.out 2>&1; rc=$?; "
            "printf 'NET_ON_RC=%s\\n' \"$rc\"; cat /tmp/rigel-net-on.out",
            state["next"],
            timeout=45.0,
        )
        state["next"] += 1
        net_on_rc = parse_value(chunk, "NET_ON_RC")
        on_text = clean_text(chunk)
        on_addr = 0
        on_chunk = chunk
        if net_on_rc == "0":
            deadline = time.time() + 25.0
            while time.time() < deadline:
                on_chunk = serial.run_command(
                    iface_expr
                    + "n=$(ip -4 -o addr show dev \"$IFACE\" scope global 2>/dev/null | grep -c 'inet '); "
                    "printf 'ON_ADDR=%s\\n' \"$n\"; "
                    "ip -4 -o addr show dev \"$IFACE\" scope global 2>/dev/null",
                    state["next"],
                    timeout=10.0,
                )
                state["next"] += 1
                on_addr = parse_int(on_chunk, "ON_ADDR")
                if on_addr >= 1:
                    break
                time.sleep(1.0)
        checks.require(
            f"rigel-net on succeeds and eth0-style interface gets an IPv4 DHCP lease ({on_addr} address)",
            net_on_rc == "0" and on_addr >= 1 and "inet " in clean_text(on_chunk),
            f"rc={net_on_rc}\n--- on output ---\n{on_text}\n--- lease check ---\n{clean_text(on_chunk)}",
        )

        chunk = serial.run_command(
            "rigel-net off > /tmp/rigel-net-off.out 2>&1; rc=$?; "
            "printf 'NET_OFF_RC=%s\\n' \"$rc\"; cat /tmp/rigel-net-off.out; "
            + iface_expr
            + "printf 'POST_IFACE=%s\\nPOST_OPER=%s\\n' \"$IFACE\" \"$(cat /sys/class/net/$IFACE/operstate 2>&1)\"; "
            "printf 'POST_ADDR=%s\\n' \"$(ip -4 -o addr show dev \"$IFACE\" scope global 2>/dev/null | wc -l)\"",
            state["next"],
        )
        state["next"] += 1
        post_oper = parse_value(chunk, "POST_OPER")
        post_addr = parse_int(chunk, "POST_ADDR")
        checks.require(
            f"rigel-net off returns success, removes IPv4 and brings the link DOWN (operstate={post_oper})",
            parse_value(chunk, "NET_OFF_RC") == "0" and post_oper == "down" and post_addr == 0,
            clean_text(chunk),
        )
        chunk = serial.run_command(
            "sleep 1; n=$(ps -eo comm= | grep -Ec '^(dhcpcd|NetworkManager|systemd-networkd|systemd-network)$'); "
            "printf 'NET_PROCS_AFTER=%s\\n' \"$n\"",
            state["next"],
        )
        state["next"] += 1
        checks.require(
            "no DHCP or network daemon is left running after rigel-net off",
            parse_int(chunk, "NET_PROCS_AFTER") == 0,
            clean_text(chunk),
        )

        # Final serial check for failures that may have appeared later.
        serial.pump()
        check_boot_markers(bytes(serial.buffer), f"{mode} boot")
        elapsed = time.time() - started
        print(
            f"  [{mode}] {sum(1 for _, ok in checks.results if ok)}/{len(checks.results)} checks passed "
            f"in {elapsed:.1f}s; screenshot {screenshot}",
            flush=True,
        )
        return checks.results
    except TestFailure as exc:
        if checks.results and any(not ok for _, ok in checks.results):
            failed = [label for label, ok in checks.results if not ok]
            raise TestFailure(str(exc) + "\nFailed checks so far: " + "; ".join(failed)) from None
        raise
    finally:
        if serial is not None:
            try:
                serial.pump()
                serial_log.write_bytes(bytes(serial.buffer))
            except Exception:
                pass
            serial.close()
        if monitor is not None:
            monitor.close()
        stop_qemu(proc)
        # Keep the logs and screenshots outside workdir; remove temporary files.
        shutil.rmtree(workdir, ignore_errors=True)
        if proc is not None and qemu_log_path.exists() and not serial_log.exists():
            # If serial never connected, the QEMU log is the only diagnostic.
            print(f"--- QEMU log tail ({qemu_log_path.name}) ---\n{tail_text(qemu_log_path.read_bytes())}", file=sys.stderr)


def main() -> int:
    try:
        if not ISO.is_file():
            raise TestFailure(f"missing ISO: {ISO} (run scripts/build_arch_iso.sh first)")
        size = ISO.stat().st_size
        if size < 50 * 1024 * 1024:
            raise TestFailure(f"ISO looks too small to be a live Arch image: {ISO} ({size} bytes)")
        qemu = find_qemu()
        use_kvm = kvm_is_usable(qemu)
        accel_args = ["-enable-kvm", "-cpu", "host"] if use_kvm else ["-accel", "tcg,thread=multi"]
        ovmf = find_ovmf()
    except TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if use_kvm else 'TCG'}", flush=True)
    print(f"OVMF code: {ovmf[0]}", flush=True)
    print(f"OVMF vars: {ovmf[1]}", flush=True)

    all_results: list[tuple[str, bool]] = []
    try:
        for mode in MODES:
            results = run_mode(qemu, mode, accel_args, ovmf)
            all_results.extend((f"[{mode}] {label}", ok) for label, ok in results)
    except TestFailure as exc:
        print(f"\nFAIL: {exc}", file=sys.stderr)
        return 1

    failed = [label for label, ok in all_results if not ok]
    passed = sum(1 for _, ok in all_results if ok)
    if failed:
        print("FAIL: failed checks: " + "; ".join(failed), file=sys.stderr)
        return 1
    print(
        f"\nPASS: Rigel 0.19 Your Own Machine ISO booted under SeaBIOS and UEFI in headless QEMU; "
        f"{passed} checks passed across BIOS and UEFI, desktop screenshots saved"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
