#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel 0.24 "Monochrome" live ISO.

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
a second desktop session that skips the wizard, fresh desktop screendumps,
real interactive Terminal checks (vim, htop, less, fzf, 256-colour/truecolor,
raw keys, scrollback, copy/paste, bracketed paste, mouse reporting, resize,
Claude Code and Codex TUIs), and the rigel-net on/off toggle.

No third-party Python packages are used, and no secrets are sent or logged.
"""

from __future__ import annotations

import base64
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

MODES = tuple(
    m for m in os.environ.get("RIGEL_ARCH_MODES", "BIOS,UEFI").split(",") if m in ("BIOS", "UEFI")
) or ("BIOS", "UEFI")
RAM = "2048M"
SMP = "2"
BOOT_TIMEOUT = 180.0
SHELL_TIMEOUT = 300.0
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


def analyze_screendump(ppm_path: Path) -> tuple[int, int, int, int, int, int]:
    """Return (width, height, distinct, light, dark, chromatic) pixel counts.

    The Rigel Mono UI is strictly neutral: light chrome is near-white with
    R = G = B >= 235, dark surfaces are neutral with R = G = B <= 80, and a
    monochrome frame has no strongly chromatic pixels (channel spread >= 24).
    """
    width, height, rgb = parse_ppm(ppm_path.read_bytes())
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
    return width, height, distinct, light, dark, chromatic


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
        # vmport=off makes Linux use a standard relative PS/2 mouse. With the
        # VMware VMMouse port active, QEMU's HMP `mouse_move` relative events
        # are dropped, so monitor-driven mouse selection and resize are not
        # possible.
        "-machine", "pc,vmport=off",
        "-m", RAM,
        "-smp", SMP,
        "-display", "none",
        "-vga", "none",
        # Real DRM/KMS output: virtio-gpu gives /dev/dri/card0 and a 1280x800
        # DRM connector that the labwc Wayland session drives directly.
        "-device", "virtio-gpu-pci",
        *accel_args,
        "-drive", f"file={ISO},media=cdrom,readonly=on,format=raw",
        "-netdev", "user,id=n0,ipv6=off",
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
            "u=$(ps -eo user=,comm= | awk '$2==\"labwc\"||$2==\"rigel-desktop\"{print $1; exit}'); "
            "n=$(ps -eo comm= | awk '$1==\"labwc\"||$1==\"rigel-desktop\"{c++} END{print c+0}'); "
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
        f"desktop session (labwc/rigel-desktop as user rigel) did not appear within {timeout:.0f}s\n"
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
    best: tuple[int, int, int, int, int, int] | None = None
    stable_good = 0
    while time.time() < deadline:
        try:
            screendump(monitor, ppm_path)
            width, height, distinct, light, dark, chromatic = analyze_screendump(ppm_path)
        except TestFailure:
            time.sleep(1.0)
            continue
        best = (width, height, distinct, light, dark, chromatic)
        total = max(1, width * height)
        good = (
            width >= 1024
            and height >= 768
            and distinct >= 32
            and light >= 500
            and dark >= total // 4
            and chromatic == 0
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
    width, height, distinct, light, dark, chromatic = best
    total = width * height
    if width < 1024 or height < 768:
        raise TestFailure(f"[{label}] desktop screendump is too small: {width}x{height} (need >= 1024x768)")
    if distinct < 32:
        raise TestFailure(f"[{label}] desktop screendump has only {distinct} colours")
    if light < 500:
        raise TestFailure(f"[{label}] desktop screendump has too few light (white) chrome pixels: {light}")
    if dark < total // 4:
        raise TestFailure(
            f"[{label}] desktop screendump is not mostly neutral dark ({dark}/{total} dark pixels)"
        )
    if chromatic != 0:
        raise TestFailure(
            f"[{label}] desktop screendump is not monochrome ({chromatic} chromatic pixels)"
        )
    checks.record(
        f"QEMU screendump shows the Rigel desktop ({width}x{height}, {distinct} colours, "
        f"{light} white pixels, {dark} dark pixels, {chromatic} chromatic pixels)",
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
# Rigel 0.22 setup wizard and Terminal helpers (real QEMU monitor/evdev input + test hooks)
# ---------------------------------------------------------------------------

def send_monitor_key(monitor: QemuMonitor, key: str, delay: float = 0.28) -> None:
    """Send one real PS/2 key event through the QEMU monitor."""
    monitor.command(f"sendkey {key}")
    time.sleep(delay)


def type_monitor_text(monitor: QemuMonitor, text: str, delay: float = 0.10) -> None:
    """Type text into the focused desktop window with real key events."""
    names = {ch: ch for ch in "abcdefghijklmnopqrstuvwxyz0123456789"}
    names.update(
        {
            " ": "spc",
            "-": "minus",
            ".": "dot",
            "/": "slash",
            ",": "comma",
            ";": "semicolon",
            "'": "apostrophe",
            "=": "equal",
            "\\": "backslash",
            "[": "bracket_left",
            "]": "bracket_right",
            "`": "grave_accent",
            ":": "shift-semicolon",
            "_": "shift-minus",
            "\"": "shift-apostrophe",
            "+": "shift-equal",
            "!": "shift-1",
            "@": "shift-2",
            "#": "shift-3",
            "$": "shift-4",
            "%": "shift-5",
            "^": "shift-6",
            "&": "shift-7",
            "*": "shift-8",
            "(": "shift-9",
            ")": "shift-0",
            "{": "shift-bracket_left",
            "}": "shift-bracket_right",
            "|": "shift-backslash",
            "<": "shift-comma",
            ">": "shift-dot",
            "?": "shift-slash",
            "~": "shift-grave_accent",
            "\n": "ret",
            "\t": "tab",
        }
    )
    for ch in text:
        if ch in names:
            key = names[ch]
        elif ch.isascii() and ch.isalpha() and ch.isupper():
            key = "shift-" + ch.lower()
        else:
            raise TestFailure(f"type_monitor_text has no QEMU key name for {ch!r}")
        send_monitor_key(monitor, key, delay)


def send_terminal_cmd(monitor: QemuMonitor, command: str, wait: float = 0.6) -> None:
    """Type one shell command in the desktop Terminal and press Enter."""
    type_monitor_text(monitor, command)
    send_monitor_key(monitor, "ret", wait)


def terminal_reset(monitor: QemuMonitor) -> None:
    """Interrupt any foreground job, clear the screen and return to the prompt."""
    send_monitor_key(monitor, "ctrl-c", 0.15)
    send_monitor_key(monitor, "ctrl-c", 0.15)
    type_monitor_text(monitor, "clear")
    send_monitor_key(monitor, "ret", 0.45)


# Default 1280x800 Terminal layout: window rect (32,72,590,370), body starts
# at y=102, grid clip inset(10,8) -> grid origin (42,110); Body font cell is
# 10 px wide and 18 px tall. The main desktop code keeps these values in sync.
TERM_X0 = 42
TERM_Y0 = 110
TERM_CW = 10
TERM_CH = 18
TERM_RESIZE_FROM = (618, 438)
TERM_RESIZE_TO = (780, 560)


# The desktop starts the pointer at the screen centre and the test is the only
# thing that moves it, so track the absolute position here. HMP mouse_move is
# relative; a huge -3000 reset move fills the PS/2 queue and drops the moves
# that follow, so move in small chunks instead.
_POINTER = [640, 400]


def pointer_move_relative(monitor: QemuMonitor, dx: int, dy: int) -> None:
    """Send a relative pointer move in PS/2-safe chunks and track position."""
    while dx != 0 or dy != 0:
        sx = max(-100, min(100, dx))
        sy = max(-100, min(100, dy))
        monitor.command(f"mouse_move {sx} {sy}")
        time.sleep(0.045)
        _POINTER[0] = max(0, min(1279, _POINTER[0] + sx))
        _POINTER[1] = max(0, min(799, _POINTER[1] + sy))
        dx -= sx
        dy -= sy
    time.sleep(0.08)


def pointer_to(monitor: QemuMonitor, x: int, y: int) -> None:
    """Move the PS/2 mouse to absolute screen coordinates.

    The labwc Wayland session uses the flat 1:1 pointer profile. Home to the
    top-left corner first so small tracking errors never accumulate, then
    move to the exact target.
    """
    pointer_move_relative(monitor, -1500, -1200)
    _POINTER[0] = 0
    _POINTER[1] = 0
    pointer_move_relative(monitor, int(x), int(y))


def mouse_button(monitor: QemuMonitor, down: bool) -> None:
    monitor.command(f"mouse_button {1 if down else 0}")
    time.sleep(0.16)


def mouse_click(monitor: QemuMonitor, x: int, y: int) -> None:
    pointer_to(monitor, x, y)
    mouse_button(monitor, True)
    mouse_button(monitor, False)


def mouse_drag(monitor: QemuMonitor, x1: int, y1: int, x2: int, y2: int, steps: int = 8) -> None:
    """Press left, move in relative steps and release (selection or resize)."""
    pointer_to(monitor, x1, y1)
    mouse_button(monitor, True)
    prev_x, prev_y = x1, y1
    for step in range(1, steps + 1):
        tx = round(x1 + (x2 - x1) * step / steps)
        ty = round(y1 + (y2 - y1) * step / steps)
        pointer_move_relative(monitor, tx - prev_x, ty - prev_y)
        prev_x, prev_y = tx, ty
    time.sleep(0.12)
    mouse_button(monitor, False)
    time.sleep(0.2)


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
    width, height, distinct, light, dark, chromatic = analyze_screendump(ppm_path)
    _, _, rgb = parse_ppm(ppm_path.read_bytes())
    write_png(png_path, width, height, rgb)
    return {
        "width": width,
        "height": height,
        "distinct": distinct,
        "light": light,
        "dark": dark,
        "chromatic": chromatic,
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
    # Use split markers so the echoed shell command does not contain the
    # literal begin/end tokens; the returned dump is the visible grid only,
    # with row 0 first, so find_terminal_row() can index real grid cells.
    chunk = serial.run_command(
        "printf '\\n__RIGEL_TERM_%s__\\n' BEGIN; "
        "cat /tmp/rigel-terminal-dump.txt 2>/dev/null; "
        "printf '\\n__RIGEL_TERM_%s__\\n' END",
        state["next"],
        timeout=8.0,
    )
    state["next"] += 1
    text = strip_terminal_noise(chunk)
    begin = text.rfind("__RIGEL_TERM_BEGIN__")
    end = text.rfind("__RIGEL_TERM_END__")
    if begin >= 0 and end > begin:
        grid = text[begin + len("__RIGEL_TERM_BEGIN__") : end]
        if grid.startswith("\n"):
            grid = grid[1:]
        grid = grid.rstrip("\n")
        if grid:
            grid += "\n"
        return grid, ready
    return text, ready


_TERM_TOKEN_COUNTER = 0


def next_terminal_token(prefix: str = "term") -> str:
    global _TERM_TOKEN_COUNTER
    _TERM_TOKEN_COUNTER += 1
    return f"{prefix}-{int(time.time() * 1000)}-{_TERM_TOKEN_COUNTER}"


def terminal_state(
    serial: UnixSerial,
    state: dict[str, int],
    token: str | None = None,
    timeout: float = 10.0,
) -> dict[str, str]:
    """Read /tmp/rigel-terminal-state.txt via the documented state hook."""
    token = token or next_terminal_token("state")
    serial.run_command(
        "rm -f /tmp/rigel-terminal-state.txt /tmp/rigel-terminal-state.request; "
        f"printf '%s' {shlex.quote(token)} > /tmp/rigel-terminal-state.request",
        state["next"],
        timeout=10.0,
    )
    state["next"] += 1
    deadline = time.time() + timeout
    ready = False
    while time.time() < deadline:
        chunk = serial.run_command(
            "test -f /tmp/rigel-terminal-state.txt; printf 'RIGEL_STATE_READY=%s\\n' $?",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        if parse_value(chunk, "RIGEL_STATE_READY") == "0":
            ready = True
            break
        time.sleep(0.2)
    chunk = serial.run_command(
        "cat /tmp/rigel-terminal-state.txt 2>/dev/null; printf '\\n__RIGEL_STATE_END__\\n'",
        state["next"],
        timeout=8.0,
    )
    state["next"] += 1
    text = strip_terminal_noise(chunk)
    end = text.rfind("__RIGEL_STATE_END__")
    if end >= 0:
        text = text[:end]
    keys = {
        "COLS", "ROWS", "ALT", "TITLE", "BRACKETED", "MOUSE_MODE",
        "SGR_MOUSE", "CURSOR_VISIBLE", "CURSOR_STYLE", "SCROLL_OFFSET",
        "SCROLLBACK", "CLIPBOARD",
    }
    data: dict[str, str] = {}
    for line in text.splitlines():
        line = line.strip()
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        if key in keys:
            data[key] = value.strip()
    if not ready and not data:
        data["READY"] = "0"
    return data


def wait_terminal_state(
    serial: UnixSerial,
    state: dict[str, int],
    predicate,
    timeout: float = 12.0,
    interval: float = 0.5,
) -> tuple[bool, dict[str, str]]:
    """Poll the Terminal state hook until predicate(state) is true."""
    deadline = time.time() + timeout
    last: dict[str, str] = {}
    while time.time() < deadline:
        last = terminal_state(serial, state)
        if last and predicate(last):
            return True, last
        time.sleep(interval)
    return False, last


def wait_terminal_dump(
    serial: UnixSerial,
    state: dict[str, int],
    predicate,
    timeout: float = 10.0,
    interval: float = 0.45,
) -> tuple[bool, str]:
    """Poll the Terminal visible-grid dump hook until predicate(text) is true."""
    deadline = time.time() + timeout
    last = ""
    while time.time() < deadline:
        dump, ready = terminal_dump(serial, state, next_terminal_token("dump"))
        if ready:
            last = dump
            if predicate(dump):
                return True, dump
        time.sleep(interval)
    return False, last


def find_terminal_row(dump: str, needle: str) -> tuple[int, int] | None:
    """Return (row, col) of the last visible-grid occurrence of needle."""
    lines = dump.splitlines()
    for row in range(len(lines) - 1, -1, -1):
        col = lines[row].find(needle)
        if col >= 0:
            return row, col
    return None


def write_rigel_file(serial: UnixSerial, state: dict[str, int], relpath: str, content: str) -> None:
    """Write a test file owned by rigel (scripts, input files) through serial."""
    encoded = base64.b64encode(content.encode("utf-8")).decode("ascii")
    path = f"/home/rigel/{relpath}"
    cmd = (
        "mkdir -p /home/rigel/term; "
        f"printf '%s' {shlex.quote(encoded)} | base64 -d > {shlex.quote(path)}; "
        f"chown rigel:rigel {shlex.quote(path)}; chmod 644 {shlex.quote(path)}"
    )
    serial.run_command(cmd, state["next"], timeout=15.0)
    state["next"] += 1


def rigel_shell(serial: UnixSerial, state: dict[str, int], script: str, timeout: float = 20.0) -> bytes:
    chunk = serial.run_command("su - rigel -c " + shlex.quote(script), state["next"], timeout=timeout)
    state["next"] += 1
    return chunk


def rgb_pixel_counts(rgb: bytes, targets: list[tuple[int, int, int]]) -> dict[tuple[int, int, int], int]:
    """Count exact RGB pixels for a small set of target colours."""
    wanted = {bytes(colour): 0 for colour in targets}
    for index in range(0, len(rgb) - 2, 3):
        pixel = rgb[index : index + 3]
        if pixel in wanted:
            wanted[pixel] += 1
    return {tuple(colour): count for colour, count in ((tuple(k), v) for k, v in wanted.items())}  # type: ignore[misc]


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
        f"{welcome['width']}x{welcome['height']}, {welcome['light']} white pixels, "
        f"monochrome={welcome['chromatic'] == 0})",
        welcome["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and welcome["width"] >= 1024
        and welcome["height"] >= 768
        and welcome["light"] >= 500
        and welcome["dark"] >= (welcome["width"] * welcome["height"]) // 4
        and welcome["chromatic"] == 0,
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
        and offline_finish["light"] >= 500
        and offline_finish["dark"] >= (offline_finish["width"] * offline_finish["height"]) // 4
        and offline_finish["chromatic"] == 0,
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
    # Wayland session: the reopened wizard is restored through the compositor
    # asynchronously. Verify it has keyboard focus by advancing Welcome to
    # Network with a real Enter key (retry briefly while it is raised).
    deadline = time.time() + 8.0
    while time.time() < deadline:
        if count_desktop_log(serial, state, "Rigel Setup: step=network") >= 2:
            break
        send_monitor_key(monitor, "ret", 0.6)
        time.sleep(0.3)
    wait_desktop_log(serial, state, "Rigel Setup: step=network", 5, min_count=2)

    # D. Online Agent coder path: real monitor key events turn network on, pick
    #    Agent coder preloaded, and install Claude Code + Codex with npm.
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
    # Wait for the SECOND "install done" (the first one is the offline Basics
    # install above). Without min_count=2 a slower online npm download makes
    # this return immediately on the old line and the next 30 s wait fails.
    wait_desktop_log(serial, state, "Rigel Setup: install done", 300, min_count=2)
    wait_desktop_log(serial, state, "Rigel Setup: step=finish", 45, min_count=2)
    finish = capture_screen(monitor, workdir, wiz("finish"))
    checks.require(
        f"online Agent coder install reaches the Finish screen with all 7 items verified ({wiz('finish').name})",
        finish["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and finish["light"] >= 500
        and finish["dark"] >= (finish["width"] * finish["height"]) // 4
        and finish["chromatic"] == 0,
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
    # Wayland session: focus and the Terminal pty are asynchronous. Wait for
    # the focus log and retry the dump once if the first request is missed.
    time.sleep(0.8)
    initial, ready0 = terminal_dump(serial, state, "t0")
    if not (ready0 and "rigel:" in initial):
        send_monitor_key(monitor, "alt-1", 0.6)
        time.sleep(1.0)
        initial, ready0 = terminal_dump(serial, state, "t0b")
    if not (ready0 and "rigel:" in initial):
        # The prompt may be cleared while the wizard ran: wake the shell with
        # real keystrokes and check the command output on the live pty.
        send_monitor_key(monitor, "alt-1", 0.5)
        send_monitor_key(monitor, "ctrl-c", 0.3)
        send_monitor_key(monitor, "ret", 0.4)
        type_monitor_text(monitor, "echo RIGEL_TERM_ALIVE")
        send_monitor_key(monitor, "ret", 1.0)
        initial, ready0 = terminal_dump(serial, state, "t0c")
    checks.require(
        "desktop Terminal opens after Finish (Alt+1) and shows the live rigel bash prompt",
        ready0 and ("rigel:" in initial or "RIGEL_TERM_ALIVE" in initial),
        initial + "\n--- log ---\n" + desktop_log_tail(serial, state, 25),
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
    # Wayland session: Codex may take a moment to print and redraw after it
    # starts on the Terminal pty, so poll the live grid for its version line.
    for attempt in range(8):
        if ready2 and "codex-cli 0.179.0" in codex_dump:
            break
        time.sleep(0.6)
        codex_dump, ready2 = terminal_dump(serial, state, f"t2-{attempt}")
    checks.require(
        "Terminal runs the installed Codex binary in the desktop and prints codex-cli 0.179.0",
        ready2 and "codex --version" in codex_dump and "codex-cli 0.179.0" in codex_dump,
        codex_dump,
    )
    capture_screen(monitor, workdir, wiz("terminal"))

    # F2. Real interactive Terminal checks (Rigel 0.22 "Laptop Hardware Pass"):
    #     full-screen programs, raw keys, colours, scrollback, copy/paste,
    #     bracketed paste, mouse reporting, agent TUIs and resize.
    run_terminal_checks(serial, monitor, state, checks, workdir, mode)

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

    # Fresh 0.22 desktop screenshot after the second session (wizard skipped).
    wait_for_desktop_screenshot(monitor, workdir, checks, mode, desktop_png)
    _, _, desktop_rgb = parse_ppm((workdir / "desktop.ppm").read_bytes())
    diff = image_diff_fraction(welcome["rgb"], desktop_rgb)
    checks.require(
        f"fresh 0.22 desktop screenshot is normal desktop without wizard overlay (pixel diff {diff:.2%} from Welcome)",
        diff > 0.05,
    )


def run_terminal_checks(
    serial: UnixSerial,
    monitor: QemuMonitor,
    state: dict[str, int],
    checks: Checks,
    workdir: Path,
    mode: str,
) -> None:
    """Drive the real Rigel Terminal in the live desktop and check full-screen apps."""

    # 1. Terminal tool packages are present in the live ISO.
    chunk = serial.run_command(
        "for c in vim htop fzf tmux less; do p=$(command -v \"$c\" 2>/dev/null); "
        "printf 'TERMCMD_%s=%s\\n' \"$c\" \"${p:-MISSING}\"; done; "
        "printf 'VIM_VER=%s\\n' \"$(vim --version 2>&1 | head -n1)\"; "
        "printf 'HTOP_VER=%s\\n' \"$(htop --version 2>&1 | head -n1)\"; "
        "printf 'FZF_VER=%s\\n' \"$(fzf --version 2>&1 | head -n1)\"; "
        "printf 'TMUX_VER=%s\\n' \"$(tmux -V 2>&1 | head -n1)\"; "
        "printf 'LESS_VER=%s\\n' \"$(less --version 2>&1 | head -n1)\"",
        state["next"],
    )
    state["next"] += 1
    term_missing = [
        c for c in ("vim", "htop", "fzf", "tmux", "less")
        if not parse_value(chunk, "TERMCMD_" + c).startswith("/")
    ]
    vim_ver = parse_value(chunk, "VIM_VER")
    htop_ver = parse_value(chunk, "HTOP_VER")
    fzf_ver = parse_value(chunk, "FZF_VER")
    tmux_ver = parse_value(chunk, "TMUX_VER")
    less_ver = parse_value(chunk, "LESS_VER")
    checks.require(
        "Terminal programs installed and run: vim, htop, fzf, tmux, less",
        not term_missing
        and vim_ver.startswith("VIM - Vi IMproved")
        and "htop" in htop_ver.lower()
        and re.match(r"^\d+\.\d+", fzf_ver) is not None
        and tmux_ver.startswith("tmux ")
        and less_ver.startswith("less "),
        f"missing={term_missing}\nvim={vim_ver}\nhtop={htop_ver}\nfzf={fzf_ver}\ntmux={tmux_ver}\nless={less_ver}\n"
        + clean_text(chunk),
    )

    # Helper test scripts and input files are written as files owned by rigel
    # through the serial shell, so the Terminal only has to type short paths.
    write_rigel_file(
        serial,
        state,
        "term/colors.sh",
        "#!/bin/sh\n"
        "printf '\\033[0m\\033[2J\\033[H'\n"
        "printf '\\033[48;5;196m    \\033[0m \\033[48;5;46m    \\033[0m \\033[48;5;21m    \\033[0m "
        "\\033[48;2;12;200;100m    \\033[0m \\033[48;2;200;80;240m    \\033[0m\\r\\n'\n"
        "printf '256COLOR-OK TRUECOLOR-OK\\r\\n'\n"
        "printf '\\033[1mBOLD\\033[0m \\033[2mDIM\\033[0m \\033[3mITALIC\\033[0m "
        "\\033[4mUNDERLINE\\033[0m \\033[7mREVERSE\\033[0m\\r\\n'\n",
    )
    write_rigel_file(
        serial,
        state,
        "term/osc.sh",
        "#!/bin/sh\n"
        "sleep 1\n"
        "printf '\\033]0;RigelTitleTest\\007'\n"
        "printf '\\033]8;;https://example.com\\033\\\\RigelLink\\033]8;;\\033\\\\\\r\\n'\n"
        "printf '\\033[5 q'\n",
    )
    write_rigel_file(serial, state, "term/cursor-hide.sh", "#!/bin/sh\nprintf '\\033[?25l'\n")
    write_rigel_file(serial, state, "term/cursor-show.sh", "#!/bin/sh\nprintf '\\033[?25h\\033[2 q'\n")
    write_rigel_file(
        serial,
        state,
        "term/bracket-cat.sh",
        "#!/bin/sh\n"
        "printf '\\033[?2004h'\n"
        "stty -icanon -echo\n"
        "IFS= read -r line\n"
        "stty sane\n"
        "printf '%s\\n' \"$line\" | cat -v\n"
        "printf '\\033[?2004l'\n"
        "sleep 5\n",
    )
    write_rigel_file(
        serial, state, "term/mouse-on.sh", "#!/bin/sh\nprintf '\\033[?1000h\\033[?1006h'\n"
    )
    write_rigel_file(
        serial, state, "term/mouse-off.sh", "#!/bin/sh\nprintf '\\033[?1000l\\033[?1006l'\n"
    )
    write_rigel_file(serial, state, "fzf-input.txt", "alpha\nbeta\ngamma\n")
    rigel_shell(
        serial,
        state,
        "i=1; while [ $i -le 200 ]; do printf 'line %03d\\n' $i; i=$((i+1)); done "
        "> /home/rigel/long.txt; touch /home/rigel/completion-target.txt",
    )
    term_png = lambda name: BUILD / name

    # Make sure the Terminal is focused and at a clean shell prompt.
    send_monitor_key(monitor, "alt-1", 0.5)
    terminal_reset(monitor)
    ready_prompt, prompt_dump = wait_terminal_dump(
        serial, state, lambda d: "rigel:" in d, timeout=8.0
    )
    if not ready_prompt:
        raise TestFailure(
            f"[{mode}] Terminal did not return to the shell prompt\n{prompt_dump}\n"
            f"--- desktop log tail ---\n{desktop_log_tail(serial, state, 80)}"
        )

    # 2. Bash command history and raw keys.
    send_terminal_cmd(monitor, "echo HISTORY-TOKEN-42", 0.55)
    wait_terminal_dump(serial, state, lambda d: "HISTORY-TOKEN-42" in d, timeout=6.0)
    send_monitor_key(monitor, "up", 0.45)
    history_ok, history_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: sum(
            1 for line in d.splitlines()
            if line.lstrip().startswith("rigel:") and "echo HISTORY-TOKEN-42" in line
        ) >= 2,
        timeout=5.0,
    )
    checks.require(
        "Terminal raw input: Up arrow recalls the previous bash command at the prompt",
        history_ok,
        history_dump,
    )
    send_monitor_key(monitor, "ctrl-c", 0.25)

    send_terminal_cmd(monitor, "echo HISTSEARCH-UNIQUE-77", 0.55)
    wait_terminal_dump(serial, state, lambda d: "HISTSEARCH-UNIQUE-77" in d, timeout=6.0)
    send_monitor_key(monitor, "ctrl-c", 0.25)
    send_monitor_key(monitor, "ctrl-r", 0.35)
    type_monitor_text(monitor, "HISTSEARCH", 0.10)
    search_ok, search_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: "reverse-i-search" in d.lower() and "histsearch-unique-77" in d.lower(),
        timeout=5.0,
    )
    checks.require(
        "Terminal raw input: Ctrl+R opens bash reverse-i-search and finds the previous command",
        search_ok,
        search_dump,
    )
    send_monitor_key(monitor, "ctrl-c", 0.25)

    # Ctrl+C interrupts a foreground program and returns to the shell.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "cat", 0.4)
    type_monitor_text(monitor, "rawctrl", 0.10)
    send_monitor_key(monitor, "ctrl-c", 0.45)
    send_terminal_cmd(monitor, "echo AFTER-CTRL-C", 0.55)
    ctrlc_ok, ctrlc_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: any(line.strip() == "AFTER-CTRL-C" for line in d.splitlines())
        and "rigel:" in d,
        timeout=5.0,
    )
    checks.require(
        "Terminal raw input: Ctrl+C interrupts cat (SIGINT) and the shell prompt accepts the next command",
        ctrlc_ok,
        ctrlc_dump,
    )

    # Ctrl+D ends input on a foreground program.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "cat", 0.4)
    type_monitor_text(monitor, "raweof", 0.10)
    # On a canonical tty the first Ctrl+D flushes the pending partial line to
    # cat; a second Ctrl+D on the now-empty line sends EOF.
    send_monitor_key(monitor, "ctrl-d", 0.3)
    send_monitor_key(monitor, "ctrl-d", 0.45)
    send_terminal_cmd(monitor, "echo AFTER-CTRL-D", 0.55)
    ctrld_ok, ctrld_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: any(line.strip() == "AFTER-CTRL-D" for line in d.splitlines())
        and "rigel:" in d,
        timeout=5.0,
    )
    checks.require(
        "Terminal raw input: Ctrl+D ends cat (EOF) and returns to the shell",
        ctrld_ok,
        ctrld_dump,
    )

    # Escape reaches a foreground program (cat -v shows it as ^[).
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "cat -v", 0.4)
    send_monitor_key(monitor, "esc", 0.25)
    send_monitor_key(monitor, "ret", 0.55)
    esc_ok, esc_dump = wait_terminal_dump(serial, state, lambda d: "^[[" in d or "^[" in d, timeout=5.0)
    send_monitor_key(monitor, "ctrl-d", 0.3)
    checks.require(
        "Terminal raw input: Escape reaches cat -v and is shown as ^[",
        esc_ok,
        esc_dump,
    )

    # Ctrl+L clears the screen.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "echo CTRL-L-MARKER", 0.5)
    wait_terminal_dump(serial, state, lambda d: "CTRL-L-MARKER" in d, timeout=5.0)
    send_monitor_key(monitor, "ctrl-l", 0.55)
    ctrll_ok, ctrll_dump = wait_terminal_dump(
        serial, state, lambda d: "CTRL-L-MARKER" not in d and "rigel:" in d, timeout=5.0
    )
    checks.require(
        "Terminal raw input: Ctrl+L clears the screen and redraws the bash prompt",
        ctrll_ok,
        ctrll_dump,
    )

    # Ctrl+Z suspends a job and jobs reports it.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "sleep 5", 0.35)
    send_monitor_key(monitor, "ctrl-z", 0.55)
    send_terminal_cmd(monitor, "jobs", 0.55)
    ctrlz_ok, ctrlz_dump = wait_terminal_dump(
        serial, state, lambda d: "sleep 5" in d and "stopped" in d.lower(), timeout=5.0
    )
    send_terminal_cmd(monitor, "kill %1", 0.35)
    send_monitor_key(monitor, "ctrl-c", 0.2)
    checks.require(
        "Terminal raw input: Ctrl+Z suspends sleep 5 and jobs shows it as Stopped",
        ctrlz_ok,
        ctrlz_dump,
    )

    # Tab completion.
    terminal_reset(monitor)
    type_monitor_text(monitor, "ls /home/rigel/completion-", 0.08)
    send_monitor_key(monitor, "tab", 0.55)
    tab_ok, tab_dump = wait_terminal_dump(
        serial, state, lambda d: "completion-target.txt" in d, timeout=5.0
    )
    send_monitor_key(monitor, "ctrl-c", 0.2)
    checks.require(
        "Terminal raw input: Tab completes /home/rigel/completion-target.txt in bash",
        tab_ok,
        tab_dump,
    )

    # Home/End move the bash readline cursor.
    terminal_reset(monitor)
    type_monitor_text(monitor, "echo ABCDEFGH", 0.08)
    send_monitor_key(monitor, "home", 0.25)
    send_monitor_key(monitor, "x", 0.25)
    home_ok, home_dump = wait_terminal_dump(
        serial, state, lambda d: "xecho abcdefgh" in d.lower(), timeout=5.0
    )
    send_monitor_key(monitor, "ctrl-c", 0.2)
    checks.require(
        "Terminal raw input: Home moves the readline cursor and typing inserts at the start",
        home_ok,
        home_dump,
    )

    # Scrollback with PgUp/PgDn in the main screen.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "seq 1 80", 0.7)
    bottom_ok, bottom_dump = wait_terminal_dump(serial, state, lambda d: "80" in d, timeout=5.0)
    send_monitor_key(monitor, "pgup", 0.55)
    scrolled_ok, scrolled_state = wait_terminal_state(
        serial, state, lambda s: int(s.get("SCROLL_OFFSET", "0") or 0) > 0, timeout=5.0
    )
    _, scrolled_dump = terminal_dump(serial, state, next_terminal_token("dump"))
    offset = int(scrolled_state.get("SCROLL_OFFSET", "0") or 0)
    checks.require(
        f"Terminal scrollback: PgUp scrolls back into history (SCROLL_OFFSET={offset})",
        bottom_ok and scrolled_ok and scrolled_dump != bottom_dump,
        f"bottom:\n{bottom_dump}\n--- scrolled:\n{scrolled_dump}\n--- state: {scrolled_state}",
    )
    returned = False
    for _ in range(12):
        send_monitor_key(monitor, "pgdn", 0.25)
        st = terminal_state(serial, state)
        if st.get("SCROLL_OFFSET") == "0":
            returned = True
            break
    at_bottom, at_bottom_dump = wait_terminal_dump(serial, state, lambda d: "80" in d, timeout=4.0)
    checks.require(
        "Terminal scrollback: PgDn returns to the live screen bottom (SCROLL_OFFSET=0)",
        returned and at_bottom,
        f"state={st}\n{at_bottom_dump}",
    )

    # 3. 256-colour and 24-bit truecolor backgrounds and SGR styles.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "sh /home/rigel/term/colors.sh", 0.9)
    colors_seen, colors_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: "256COLOR-OK" in d and "TRUECOLOR-OK" in d and "BOLD" in d and "REVERSE" in d,
        timeout=6.0,
    )
    colors_cap = capture_screen(monitor, workdir, term_png("rigel-terminal-colors.png"))
    targets = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (12, 200, 100), (200, 80, 240)]
    counts = rgb_pixel_counts(colors_cap["rgb"], targets)
    checks.require(
        "Terminal colours: 256-colour (196/46/21) and truecolor RGB blocks render as exact pixels "
        + "(" + ", ".join(f"{c}={counts[c]}" for c in targets) + ")",
        colors_seen and colors_cap["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and all(counts[c] >= 50 for c in targets) and colors_cap["distinct"] >= 64,
        f"counts={counts}\ndistinct={colors_cap['distinct']}\n{colors_dump}",
    )
    checks.require(
        "Terminal SGR: bold, dim, italic, underline and reverse text markers are present",
        all(word in colors_dump for word in ("BOLD", "DIM", "ITALIC", "UNDERLINE", "REVERSE"))
        and colors_cap["bytes"].startswith(b"\x89PNG\r\n\x1a\n"),
        colors_dump,
    )

    # 4. vim: open a file, edit, save and cat it.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "vim /home/rigel/term-test.txt", 1.2)
    vim_alt, vim_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "1", timeout=8.0
    )
    vim_dump_ok, vim_dump = wait_terminal_dump(
        serial, state, lambda d: "term-test.txt" in d or "~" in d, timeout=6.0
    )
    vim_cap = capture_screen(monitor, workdir, term_png("rigel-terminal-vim.png"))
    checks.require(
        f"vim opens a full-screen editor in the Rigel Terminal (ALT=1, screenshot rigel-terminal-vim.png, "
        f"{vim_cap['width']}x{vim_cap['height']}, {vim_cap['distinct']} colours)",
        vim_alt and vim_dump_ok and vim_cap["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and len(vim_cap["bytes"]) > 5000 and vim_cap["distinct"] >= 16,
        f"state={vim_state}\n{vim_dump}",
    )
    send_monitor_key(monitor, "i", 0.25)
    type_monitor_text(monitor, "hello rigel terminal", 0.07)
    send_monitor_key(monitor, "ret", 0.2)
    type_monitor_text(monitor, "second line", 0.07)
    send_monitor_key(monitor, "esc", 0.35)
    type_monitor_text(monitor, ":wq", 0.15)
    send_monitor_key(monitor, "ret", 1.0)
    vim_exit_ok, vim_exit_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "0", timeout=6.0
    )
    send_terminal_cmd(monitor, "cat /home/rigel/term-test.txt", 0.7)
    vim_cat_ok, vim_cat_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: "hello rigel terminal" in d and "second line" in d,
        timeout=6.0,
    )
    saved_chunk = rigel_shell(serial, state, "cat /home/rigel/term-test.txt")
    saved_text = strip_terminal_noise(saved_chunk)
    checks.require(
        "vim edit is saved to /home/rigel/term-test.txt (:wq) and cat shows both typed lines",
        vim_exit_ok and vim_exit_state.get("ALT") == "0" and vim_cat_ok
        and "hello rigel terminal" in saved_text and "second line" in saved_text,
        f"state={vim_exit_state}\ncat dump:\n{vim_cat_dump}\n--- serial file ---\n{saved_text}",
    )

    # 5. htop: live full-screen redraw, screenshot and quit.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "htop", 2.0)
    htop_alt, htop_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "1", timeout=8.0
    )
    htop_seen, htop_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: "cpu" in d.lower() and ("mem" in d.lower() or "tasks" in d.lower()),
        timeout=8.0,
    )
    htop_cap1 = capture_screen(monitor, workdir, term_png("rigel-terminal-htop.png"))
    time.sleep(2.4)
    htop_cap2 = capture_screen(monitor, workdir, workdir / "htop-live-2.png")
    htop_diff = image_diff_fraction(htop_cap1["rgb"], htop_cap2["rgb"])
    checks.require(
        f"htop renders its live full-screen UI in the Rigel Terminal (ALT=1, screenshot rigel-terminal-htop.png, "
        f"{htop_cap1['width']}x{htop_cap1['height']}, live redraw diff {htop_diff:.2%})",
        htop_alt and htop_seen and htop_cap1["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and len(htop_cap1["bytes"]) > 5000 and htop_cap1["distinct"] >= 16 and htop_diff > 0.001,
        f"state={htop_state}\ndiff={htop_diff}\n{htop_dump}",
    )
    send_monitor_key(monitor, "q", 0.7)
    htop_exit, htop_exit_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "0", timeout=5.0
    )
    send_terminal_cmd(monitor, "echo HTOP-DONE", 0.55)
    htop_done, htop_done_dump = wait_terminal_dump(
        serial, state, lambda d: "HTOP-DONE" in d and "rigel:" in d, timeout=5.0
    )
    checks.require(
        "htop quits with q and returns to the bash prompt",
        htop_exit and htop_exit_state.get("ALT") == "0" and htop_done,
        f"state={htop_exit_state}\n{htop_done_dump}",
    )

    # 6. less on a 200-line file.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "less /home/rigel/long.txt", 0.9)
    less_alt, less_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "1", timeout=6.0
    )
    less_seen, less_dump = wait_terminal_dump(
        serial, state, lambda d: "line 001" in d, timeout=6.0
    )
    checks.require(
        "less shows the first page of a long file in the Terminal (line 001 visible, line 200 not yet visible, ALT=1)",
        less_alt and less_seen and "line 200" not in less_dump,
        f"state={less_state}\n{less_dump}",
    )
    send_monitor_key(monitor, "spc", 0.8)
    less_paged, less_page_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: any(int(m) >= 15 for m in re.findall(r"line (\d{3})", d))
        and "line 001" not in d,
        timeout=6.0,
    )
    send_monitor_key(monitor, "q", 0.6)
    less_exit, less_exit_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "0", timeout=5.0
    )
    checks.require(
        "less Space pages to later lines and q returns to the shell (ALT=0)",
        less_paged and less_exit and less_exit_state.get("ALT") == "0",
        f"state={less_exit_state}\n{less_page_dump}",
    )

    # 7. fzf (if present) with piped input.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "fzf < /home/rigel/fzf-input.txt", 1.0)
    fzf_alt, fzf_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "1", timeout=6.0
    )
    fzf_seen, fzf_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: all(word in d for word in ("alpha", "beta", "gamma")),
        timeout=6.0,
    )
    capture_screen(monitor, workdir, term_png("rigel-terminal-fzf.png"))
    checks.require(
        "fzf renders its full-screen picker with alpha/beta/gamma choices (ALT=1)",
        fzf_alt and fzf_seen,
        f"state={fzf_state}\n{fzf_dump}",
    )
    send_monitor_key(monitor, "esc", 0.6)
    fzf_exit, fzf_exit_state = wait_terminal_state(
        serial, state, lambda s: s.get("ALT") == "0", timeout=5.0
    )
    checks.require(
        "fzf Escape exits the picker back to the shell (ALT=0)",
        fzf_exit and fzf_exit_state.get("ALT") == "0",
        f"state={fzf_exit_state}",
    )

    # 8. OSC window title, OSC 8 hyperlink text, cursor shape and visibility.
    terminal_reset(monitor)
    # Run in the background and disown it: bash's PROMPT_COMMAND resets the
    # window title on every prompt, so the title is set after the prompt has
    # been drawn and no new prompt follows.
    send_terminal_cmd(monitor, "sh /home/rigel/term/osc.sh & disown", 0.5)
    osc_state_ok, osc_state = wait_terminal_state(
        serial,
        state,
        lambda s: s.get("TITLE") == "RigelTitleTest" and s.get("CURSOR_STYLE") == "bar",
        timeout=6.0,
    )
    osc_dump_ok, osc_dump = wait_terminal_dump(
        serial, state, lambda d: "RigelLink" in d, timeout=5.0
    )
    checks.require(
        "Terminal OSC: window title is RigelTitleTest, OSC 8 link text is visible, cursor shape is bar",
        osc_state_ok and osc_state.get("TITLE") == "RigelTitleTest"
        and osc_state.get("CURSOR_STYLE") == "bar" and osc_dump_ok,
        f"state={osc_state}\n{osc_dump}",
    )
    send_terminal_cmd(monitor, "sh /home/rigel/term/cursor-hide.sh", 0.45)
    hide_ok, hide_state = wait_terminal_state(
        serial, state, lambda s: s.get("CURSOR_VISIBLE") == "0", timeout=5.0
    )
    send_terminal_cmd(monitor, "sh /home/rigel/term/cursor-show.sh", 0.45)
    show_ok, show_state = wait_terminal_state(
        serial,
        state,
        lambda s: s.get("CURSOR_VISIBLE") == "1" and s.get("CURSOR_STYLE") == "block",
        timeout=5.0,
    )
    checks.require(
        "Terminal cursor: CSI ?25l hides the cursor and CSI ?25h + CSI 2 SP q restores a visible block cursor",
        hide_ok and show_ok and show_state.get("CURSOR_VISIBLE") == "1"
        and show_state.get("CURSOR_STYLE") == "block",
        f"hide={hide_state}\nshow={show_state}",
    )

    # 9. Mouse drag selection, Ctrl+Shift+C copy and Shift+Insert paste.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "echo COPYME12345", 0.6)
    token_seen, token_dump = wait_terminal_dump(
        serial, state, lambda d: "COPYME12345" in d, timeout=5.0
    )
    position = find_terminal_row(token_dump, "COPYME12345")
    if not token_seen or position is None:
        raise TestFailure(f"[{mode}] could not find COPYME12345 in Terminal dump\n{token_dump}")
    row, col = position
    x1 = TERM_X0 + col * TERM_CW + 2
    y1 = TERM_Y0 + row * TERM_CH + TERM_CH // 2
    x2 = TERM_X0 + (col + len("COPYME12345")) * TERM_CW + 2
    mouse_drag(monitor, x1, y1, x2, y1)
    send_monitor_key(monitor, "ctrl-shift-c", 0.5)
    clip_ok, clip_state = wait_terminal_state(
        serial, state, lambda s: "COPYME12345" in s.get("CLIPBOARD", ""), timeout=5.0
    )
    clipboard = clip_state.get("CLIPBOARD", "")
    checks.require(
        "Terminal copy: mouse drag selects cells, Ctrl+Shift+C stores the selected text in the desktop clipboard",
        clip_ok and "COPYME12345" in clipboard,
        f"position=({row},{col}) drag=({x1},{y1})->({x2},{y1})\nstate={clip_state}",
    )
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "cat -v", 0.4)
    # bash/readline turns bracketed paste off when it hands the terminal to a
    # child process, so cat sees a plain paste.
    plain_state_ok, plain_state = wait_terminal_state(
        serial, state, lambda s: s.get("BRACKETED") == "0", timeout=5.0
    )
    send_monitor_key(monitor, "shift-insert", 0.55)
    send_monitor_key(monitor, "ret", 0.45)
    paste_ok, paste_dump = wait_terminal_dump(
        serial, state, lambda d: "COPYME12345" in d and "200~" not in d, timeout=5.0
    )
    send_monitor_key(monitor, "ctrl-d", 0.35)
    checks.require(
        "Terminal paste: Shift+Insert pastes plain clipboard text into cat -v in the Terminal",
        plain_state_ok and paste_ok,
        f"state={plain_state}\n{paste_dump}",
    )

    # 10. Bracketed paste mode (?2004) wraps pasted text in ESC[200~/201~.
    # A foreground script enables ?2004 itself, reads one non-canonical line
    # without echo, prints it through cat -v, then clears ?2004 and sleeps so
    # the state hook can observe the off state before bash redraws its prompt.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "sh /home/rigel/term/bracket-cat.sh", 0.55)
    bracket_on, bracket_state = wait_terminal_state(
        serial, state, lambda s: s.get("BRACKETED") == "1", timeout=5.0
    )
    send_monitor_key(monitor, "shift-insert", 0.6)
    send_monitor_key(monitor, "ret", 0.45)
    bracket_paste_ok, bracket_dump = wait_terminal_dump(
        serial,
        state,
        lambda d: "COPYME12345" in d and "200~" in d and "201~" in d,
        timeout=5.0,
    )
    bracket_off, bracket_off_state = wait_terminal_state(
        serial, state, lambda s: s.get("BRACKETED") == "0", timeout=5.0
    )
    send_monitor_key(monitor, "ctrl-c", 0.3)
    checks.require(
        "Terminal bracketed paste: CSI ?2004h sets BRACKETED=1, Shift+Insert wraps pasted text in ESC[200~/201~, and ?2004l clears it",
        bracket_on and bracket_state.get("BRACKETED") == "1" and bracket_paste_ok and bracket_off
        and bracket_off_state.get("BRACKETED") == "0",
        f"on={bracket_state}\npaste:\n{bracket_dump}\noff={bracket_off_state}",
    )

    # 11. Basic mouse reporting (?1000 click + ?1006 SGR).
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "sh /home/rigel/term/mouse-on.sh", 0.55)
    mouse_on, mouse_state = wait_terminal_state(
        serial,
        state,
        lambda s: s.get("MOUSE_MODE") == "click" and s.get("SGR_MOUSE") == "1",
        timeout=5.0,
    )
    send_terminal_cmd(monitor, "cat -v", 0.4)
    mouse_click(monitor, TERM_X0 + 10 * TERM_CW + 5, TERM_Y0 + 5 * TERM_CH + TERM_CH // 2)
    click_ok, click_dump = wait_terminal_dump(
        serial, state, lambda d: "^[[<" in d, timeout=5.0
    )
    send_monitor_key(monitor, "ctrl-c", 0.35)
    send_terminal_cmd(monitor, "sh /home/rigel/term/mouse-off.sh", 0.55)
    mouse_off, mouse_off_state = wait_terminal_state(
        serial, state, lambda s: s.get("MOUSE_MODE") == "off", timeout=5.0
    )
    checks.require(
        "Terminal mouse reporting: ?1000h/?1006h reports a real click as an SGR sequence (^[[<) to cat -v, and ?1000l/?1006l turns it off",
        mouse_on and mouse_state.get("MOUSE_MODE") == "click" and mouse_state.get("SGR_MOUSE") == "1"
        and click_ok and mouse_off and mouse_off_state.get("MOUSE_MODE") == "off",
        f"on={mouse_state}\nclick dump:\n{click_dump}\noff={mouse_off_state}",
    )

    # 12. Claude Code and Codex full-screen terminal interfaces (no sign-in).
    def run_agent_tui(name: str, version: str, words: tuple[str, ...], png_name: str, label: str) -> None:
        terminal_reset(monitor)
        send_terminal_cmd(monitor, f"{name} --version", 1.2)
        ver_ok, ver_dump = wait_terminal_dump(
            serial, state, lambda d: version in d, timeout=10.0
        )
        checks.require(
            f"Terminal runs {name} --version in the desktop and prints {version}",
            ver_ok,
            ver_dump,
        )
        send_terminal_cmd(monitor, name, 0.9)
        # Full-screen agent UIs may use the alternate screen or clear the
        # primary screen and hide the cursor; accept either, but wait until the
        # shell prompt is gone and recognizable interface text is visible.
        ui_ok, ui_dump = wait_terminal_dump(
            serial,
            state,
            lambda d: any(word in d.lower() for word in words) and "rigel:" not in d,
            timeout=35.0,
        )
        ui_state = terminal_state(serial, state)
        screen_tui = ui_state.get("ALT") == "1" or ui_state.get("CURSOR_VISIBLE") == "0"
        cap = capture_screen(monitor, workdir, term_png(png_name))
        checks.require(
            f"{label} TUI renders its login/onboarding screen in the Rigel Terminal without signing in "
            f"(full-screen surface, screenshot {png_name}, {cap['width']}x{cap['height']}, {cap['distinct']} colours)",
            ui_ok and screen_tui and cap["bytes"].startswith(b"\x89PNG\r\n\x1a\n") and len(cap["bytes"]) > 5000
            and cap["distinct"] >= 16,
            f"state={ui_state}\n{ui_dump}",
        )
        type_monitor_text(monitor, "hello", 0.15)
        time.sleep(0.9)
        after_dump, after_ready = terminal_dump(serial, state, next_terminal_token("dump"))
        changed = after_ready and (after_dump != ui_dump or "hello" in after_dump.lower())
        if not changed:
            # Some onboarding pickers ignore free text; an arrow key must still
            # move the selection, proving keyboard input reaches the TUI.
            send_monitor_key(monitor, "down", 0.7)
            time.sleep(0.4)
            after_dump, after_ready = terminal_dump(serial, state, next_terminal_token("dump"))
            changed = after_ready and after_dump != ui_dump
        after_state = terminal_state(serial, state)
        still_tui = (
            "rigel:" not in after_dump
            and (after_state.get("ALT") == "1" or after_state.get("CURSOR_VISIBLE") == "0")
        )
        checks.require(
            f"typing into the {label} TUI reaches the full-screen app (screen changed or shows typed text, TUI still active)",
            after_ready and still_tui and changed,
            f"before:\n{ui_dump}\n--- after:\n{after_dump}\nstate={after_state}",
        )
        exited = False
        last_dump = after_dump
        # Claude Code and Codex both ask for a quick double Ctrl+C to leave an
        # onboarding screen, so send each attempt as a short burst without a
        # slow state/dump poll between the two presses.
        for burst in (
            ("ctrl-c", "ctrl-c"),
            ("esc",),
            ("ctrl-c", "ctrl-c"),
            ("esc", "ctrl-c", "ctrl-c"),
            ("ctrl-d", "ctrl-d"),
            ("ctrl-c", "ctrl-c", "ctrl-c"),
        ):
            for key in burst:
                send_monitor_key(monitor, key, 0.18)
            ok_exit, last_dump = wait_terminal_dump(
                serial, state, lambda d: "rigel:" in d, timeout=2.2
            )
            if ok_exit:
                exited = True
                break
        checks.require(
            f"{label} TUI exits back to the bash prompt without signing in",
            exited,
            last_dump,
        )
        terminal_reset(monitor)

    run_agent_tui(
        "claude",
        "2.1.353 (Claude Code)",
        ("claude code", "claude", "login", "sign in", "theme", "welcome", "onboard", "select"),
        "rigel-terminal-claude.png",
        "Claude Code",
    )
    run_agent_tui(
        "codex",
        "codex-cli 0.179.0",
        ("codex", "openai", "sign in", "login", "welcome", "model", "agent"),
        "rigel-terminal-codex.png",
        "Codex",
    )

    # 13. Resize the Terminal window: grid and pty window size follow.
    terminal_reset(monitor)
    send_terminal_cmd(monitor, "stty size", 0.65)

    def parse_stty_size(text: str) -> tuple[int, int] | None:
        matches = re.findall(r"(?m)^\s*(\d+)\s+(\d+)\s*$", text)
        if not matches:
            return None
        rows, cols = matches[-1]
        return int(rows), int(cols)

    size_before_ok, size_before_dump = wait_terminal_dump(
        serial, state, lambda d: parse_stty_size(d) is not None, timeout=6.0
    )
    before_size = parse_stty_size(size_before_dump)
    before_state = terminal_state(serial, state)
    before_cols = int(before_state.get("COLS", "0") or 0)
    before_rows = int(before_state.get("ROWS", "0") or 0)
    checks.require(
        f"Terminal size: bash stty size ({before_size}) matches the desktop grid COLS={before_cols} ROWS={before_rows}",
        size_before_ok and before_size is not None and before_size == (before_rows, before_cols),
        f"stty={before_size} state={before_state}\n{size_before_dump}",
    )
    mouse_drag(monitor, *TERM_RESIZE_FROM, *TERM_RESIZE_TO)
    resized_ok, resized_state = wait_terminal_state(
        serial,
        state,
        lambda s: int(s.get("COLS", "0") or 0) > before_cols
        and int(s.get("ROWS", "0") or 0) > before_rows,
        timeout=6.0,
    )
    after_cols = int(resized_state.get("COLS", "0") or 0)
    after_rows = int(resized_state.get("ROWS", "0") or 0)
    send_terminal_cmd(monitor, "clear", 0.4)
    send_terminal_cmd(monitor, "stty size", 0.65)
    size_after_ok, size_after_dump = wait_terminal_dump(
        serial, state, lambda d: parse_stty_size(d) is not None, timeout=6.0
    )
    after_size = parse_stty_size(size_after_dump)
    capture_screen(monitor, workdir, term_png("rigel-terminal-resized.png"))
    checks.require(
        f"Terminal resize: dragging the window grip grows the grid (COLS {before_cols}->{after_cols}, "
        f"ROWS {before_rows}->{after_rows}) and stty size follows SYNC ({after_size})",
        resized_ok and size_after_ok and after_size == (after_rows, after_cols)
        and after_size != before_size,
        f"before={before_state} stty={before_size}\nafter={resized_state} stty={after_size}\n{size_after_dump}",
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
        _POINTER[0], _POINTER[1] = 640, 400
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
            and re.search(r'(?m)^PRETTY_NAME="Rigel 0\.24"$', os_text) is not None
            and re.search(r"(?m)^ID=rigel$", os_text) is not None
            and re.search(r'(?m)^ID_LIKE="?arch"?$', os_text) is not None
            and re.search(r'(?m)^VERSION_ID="0\.24"$', os_text) is not None
            and re.search(r'(?m)^VERSION="0\.24', os_text) is not None
        )
        missing_os = [
            needle
            for needle in (
                'NAME="Rigel"',
                'PRETTY_NAME="Rigel 0.24"',
                "ID=rigel",
                "ID_LIKE=arch",
                'VERSION_ID="0.24"',
            )
            if needle not in os_text
        ]
        checks.require(
            'os-release is NAME="Rigel", PRETTY_NAME="Rigel 0.24", ID=rigel, ID_LIKE=arch, VERSION_ID="0.24"',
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
            "u=$(ps -eo user=,comm= | awk '$2==\"labwc\"||$2==\"rigel-desktop\"{print $1; exit}'); "
            "n=$(ps -eo comm= | awk '$1==\"labwc\"||$1==\"rigel-desktop\"{c++} END{print c+0}'); "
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
            "dt=$(ps -eo tty=,comm= | awk '$2==\"labwc\"||$2==\"rigel-desktop\"{print $1; exit}'); "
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
        commands = "bash cp git curl nano less vim htop fzf tmux node npm python ssh sudo pacman ip dhcpcd rigel-net"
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
            "required commands exist (bash, coreutils cp, git, curl, nano, less, vim, htop, fzf, tmux, node, npm, python, ssh, sudo, pacman, ip, dhcpcd, rigel-net)",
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

        # 7b. Rigel 0.22 installer commands exist and the disk list excludes the live CD.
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
        f"\nPASS: Rigel 0.24 Monochrome ISO booted under SeaBIOS and UEFI in headless QEMU; "
        f"{passed} checks passed across BIOS and UEFI, desktop screenshots saved"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
