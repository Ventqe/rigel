#!/usr/bin/env python3
"""Headless QEMU acceptance test for Aegis milestone 10.

Boots the BIOS disk image with no display, watches the COM1 serial log, types
commands through the QEMU HMP monitor (PS/2 keyboard path), and exits 0 only
if every check passes. Milestone 6 adds a second IDE disk (the Aegis data disk),
checks for the ATA PIO disk (`disk`), saves the filesystem with `sync`, reboots
QEMU with the same data disk and reads the saved file back, checks `format`,
and checks that Aegis also boots with no data disk. Milestone 7 adds a desktop
GUI session: it runs `gui`, takes screendumps, moves the mouse, clicks, drags
a window, checks pixel colours, cursor position and window movement, saves a
desktop PNG under build/desktop.png, then presses Esc and checks the shell
works again. Milestone 8 adds a desktop apps session: it opens Terminal and
Files from the top bar, types shell commands in the Terminal, checks the
serial hooks and that the window pixels changed, browses folders and views a
file in Files, saves a screenshot with both apps open to build/desktop8.png,
then leaves with Esc and checks the shell again. Milestone 9 adds an editor
session: it opens a file from Files with the Edit button, types text in the
editor, saves with Ctrl+S, reopens the file, checks that closing with unsaved
changes shows a prompt and that Esc cancels it while keeping the changes,
saves a screenshot with the editor open to build/desktop9.png, leaves with
Esc and confirms the saved text with `cat` in the text shell. Milestone 10 adds
encryption at rest: it sets a passphrase on the first sync, checks that the raw
data disk does not hold the plaintext, checks that a wrong passphrase is
rejected and the right one restores the file, checks `passwd` re-encryption, a
three-mistake lockout with `format confirm`, and a legacy v1 image load and
encrypt-on-sync migration. Milestone 2 to 9 checks remain.

Usage:
    python3 tests/qemu_serial_test.py [--image PATH] [--qemu PATH]
                                      [--timeout SECONDS] [--keep-serial PATH]
                                      [--data-disk PATH] [--screenshot PATH]
                                      [--screenshot8 PATH] [--screenshot9 PATH]
"""

from __future__ import annotations

import argparse
import os
import re
import select
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"aegis> "
CLEAR_SCREEN = b"\x1b[2J\x1b[H"
BACKSPACE_SEQUENCE = b"\x08 \x08"

# Panic / exception markers that must never appear in the serial log.
FATAL_MARKERS = (
    b"KERNEL PANIC",
    b"panicked at",
    b"CPU EXCEPTION",
    b"EXCEPTION:",
)

KEY_DELAY = 0.14  # seconds; QEMU holds a sendkey press for ~100 ms by default.

# Desktop palette used by the milestone 7 GUI screendump checks.
GUI_BG = bytes((14, 20, 27))
GUI_TOP_BAR = bytes((18, 27, 38))
GUI_ACCENT = bytes((94, 234, 212))
GUI_WINDOW_BG = bytes((23, 33, 43))
GUI_TITLE_BG = bytes((34, 48, 61))
GUI_BORDER = bytes((47, 63, 79))
GUI_SHADOW = bytes((7, 11, 16))
GUI_TEXT = bytes((230, 237, 243))
GUI_CLOSE_BG = bytes((180, 84, 84))
GUI_BUTTON_ACTIVE_BG = bytes((19, 78, 74))
GUI_WHITE = bytes((255, 255, 255))
GUI_ENTER = b"Desktop mode: Aegis 0.15 - Fifteenth Light (Esc returns to shell)"
GUI_EXIT = b"Desktop closed. Returning to shell."

# Passphrase used only by the QEMU fw_cfg test hook (sessions 1 and 2).
# The manual sessions type their own passphrases through the keyboard.
HOOK_PASSPHRASE = os.environ.get("AEGIS_PASSPHRASE") or "aegis-test-passphrase"


class TestFailure(Exception):
    """A failed test expectation or setup problem."""


def build_env() -> dict[str, str]:
    """Return an environment whose PATH includes the usual local tool folders."""
    env = os.environ.copy()
    local_bins = [
        str(Path.home() / ".cargo" / "bin"),
        str(Path.home() / ".local" / "bin"),
    ]
    current = env.get("PATH", "")
    env["PATH"] = os.pathsep.join(local_bins + ([current] if current else []))
    return env


def tail_text(data: bytes, limit: int = 4000) -> str:
    text = data.decode("utf-8", errors="replace")
    if len(text) > limit:
        text = "... (truncated) ...\n" + text[-limit:]
    return text.rstrip()


def find_qemu(explicit: str | None, env: dict[str, str]) -> str:
    """Resolve the qemu-system-x86_64 binary from --qemu, $QEMU, PATH or ~/.local/bin."""
    candidates: list[str] = []
    if explicit:
        candidates.append(explicit)
    if env.get("QEMU"):
        candidates.append(env["QEMU"])

    for candidate in candidates:
        if os.sep in candidate:
            path = Path(candidate).expanduser()
            if path.is_file() and os.access(path, os.X_OK):
                return str(path)
        else:
            found = shutil.which(candidate, path=env.get("PATH"))
            if found:
                return found
        raise TestFailure(f"QEMU binary not found or not executable: {candidate}")

    found = shutil.which("qemu-system-x86_64", path=env.get("PATH"))
    if found:
        return found

    fallback = Path.home() / ".local" / "bin" / "qemu-system-x86_64"
    if fallback.is_file() and os.access(fallback, os.X_OK):
        return str(fallback)

    raise TestFailure(
        "qemu-system-x86_64 not found. Set --qemu / QEMU, put it on PATH, "
        "or install QEMU (see README)."
    )


def locate_image(env: dict[str, str]) -> Path:
    """Build the workspace runner, then ask it for the BIOS disk image path."""
    cargo = shutil.which("cargo", path=env.get("PATH"))
    if not cargo:
        raise TestFailure("cargo not found; install Rust and run rustup (see README)")

    build_cmd = [cargo, "build", "--release"]
    if env.get("AEGIS_OFFLINE") == "1":
        build_cmd.append("--offline")
    print(f"Building: {' '.join(build_cmd)}", flush=True)
    try:
        build = subprocess.run(
            build_cmd,
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=900,
        )
    except subprocess.TimeoutExpired as exc:
        output = exc.output or b""
        raise TestFailure(
            "cargo build --release timed out after 900s\n" + tail_text(output)
        ) from None
    except OSError as exc:
        raise TestFailure(f"could not start cargo: {exc}") from None

    if build.returncode != 0:
        raise TestFailure(
            f"cargo build --release failed (exit {build.returncode})\n"
            + tail_text(build.stdout or b"")
        )

    runner = ROOT / "target" / "release" / "aegis"
    if not runner.is_file():
        raise TestFailure(f"host runner was not produced: {runner}")

    try:
        result = subprocess.run(
            [str(runner), "path", "bios"],
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=60,
        )
    except subprocess.TimeoutExpired:
        raise TestFailure("timed out asking the runner for the BIOS image path") from None
    except OSError as exc:
        raise TestFailure(f"could not run host runner: {exc}") from None

    if result.returncode != 0:
        raise TestFailure(
            f"runner 'path bios' failed (exit {result.returncode}): "
            + result.stderr.decode("utf-8", errors="replace").strip()
        )

    raw = result.stdout.decode("utf-8", errors="replace").strip()
    if not raw:
        raise TestFailure("runner 'path bios' printed an empty path")
    image = Path(raw).expanduser()
    if not image.is_absolute():
        image = (ROOT / image).resolve()
    if not image.is_file():
        raise TestFailure(f"BIOS disk image does not exist: {image}")
    return image


class QemuSession:
    """Owns one headless QEMU process, its serial log and its HMP monitor."""

    def __init__(
        self,
        qemu: str,
        image: Path,
        workdir: Path,
        data_disk: Path | None = None,
        hook_passphrase: bool = False,
        hook_user: str | None = None,
        hook_password: str | None = None,
        nic: bool = False,
        programs: Path | None = None,
    ):
        self.hook_user = hook_user
        self.hook_password = hook_password
        self.qemu = qemu
        self.image = image
        self.workdir = workdir
        self.data_disk = data_disk
        self.hook_passphrase = hook_passphrase
        self.nic = nic
        self.programs = programs
        self.serial_path = workdir / "serial.log"
        self.monitor_path = workdir / "monitor.sock"
        self.qemu_log_path = workdir / "qemu.log"
        self.proc: subprocess.Popen[bytes] | None = None
        self.monitor: socket.socket | None = None
        self._log_file = None

    def start(self) -> None:
        # The boot image is the IDE primary master (index 0). The optional
        # Aegis data disk is the IDE secondary master (index 2), so the
        # filesystem never writes to the drive that holds the bootloader and
        # kernel.
        cmd = [
            self.qemu,
            "-name", "aegis-test",
            "-machine", "pc",
            "-m", "256M",
            "-smp", "1",
            "-display", "none",
            "-drive", f"if=ide,index=0,format=raw,file={self.image}",
        ]
        if self.data_disk is not None:
            cmd += [
                "-drive",
                f"if=ide,index=2,format=raw,file={self.data_disk}",
            ]
        if self.hook_passphrase:
            # Headless-test-only passphrase hook: the kernel reads this fw_cfg
            # item instead of waiting for keyboard input at passphrase prompts.
            cmd += [
                "-fw_cfg",
                f"name=opt/aegis/passphrase,string={HOOK_PASSPHRASE}",
            ]
        if self.hook_user is not None:
            # Milestone 13 opt-in headless login hooks. Manual runs never set
            # these, so the login prompt always reads the keyboard there.
            cmd += ["-fw_cfg", f"name=opt/aegis/user,string={self.hook_user}"]
        if self.hook_password is not None:
            cmd += ["-fw_cfg", f"name=opt/aegis/password,string={self.hook_password}"]
        if self.programs is not None:
            # Milestone 12 test hook: expose each built user ELF as fw_cfg file
            # opt/aegis/prog/<stem>. The kernel only reads it on `put <path>`.
            for elf in sorted(self.programs.glob("*.elf")):
                cmd += [
                    "-fw_cfg",
                    f"name=opt/aegis/prog/{elf.stem},file={elf.resolve()}",
                ]
        cmd += [
            "-serial", f"file:{self.serial_path}",
            "-monitor", f"unix:{self.monitor_path},server,nowait",
            "-boot", "c",
            "-nic", "user,model=e1000" if self.nic else "none",
            "-no-reboot",
            "-no-shutdown",
        ]
        self._log_file = open(self.qemu_log_path, "wb")
        try:
            self.proc = subprocess.Popen(
                cmd,
                cwd=self.workdir,
                stdin=subprocess.DEVNULL,
                stdout=self._log_file,
                stderr=subprocess.STDOUT,
            )
        except OSError as exc:
            raise TestFailure(f"could not start QEMU ({self.qemu}): {exc}") from None

    def serial(self) -> bytes:
        try:
            return self.serial_path.read_bytes()
        except (FileNotFoundError, PermissionError):
            return b""

    def qemu_output(self) -> bytes:
        try:
            return self.qemu_log_path.read_bytes()
        except (FileNotFoundError, PermissionError):
            return b""

    def _check_fatal(self, serial: bytes) -> None:
        for marker in FATAL_MARKERS:
            if marker in serial:
                raise TestFailure(
                    f"kernel reported a fatal error ({marker.decode()!r})"
                )

    def wait_for(
        self,
        needles: list[bytes],
        *,
        start: int = 0,
        timeout: float,
        label: str,
    ) -> bytes:
        """Poll serial until every needle is in the region starting at `start`."""
        deadline = time.monotonic() + timeout
        while True:
            if self.proc is None:
                raise TestFailure("QEMU was not started")
            exit_code = self.proc.poll()
            if exit_code is not None:
                raise TestFailure(f"QEMU exited early with code {exit_code} while waiting for {label}")

            serial = self.serial()
            self._check_fatal(serial)
            region = serial[start:]
            if all(needle in region for needle in needles):
                return serial

            if time.monotonic() >= deadline:
                missing = ", ".join(repr(n.decode("utf-8", errors="replace")) for n in needles if n not in region)
                raise TestFailure(
                    f"timed out after {timeout:.1f}s waiting for {label} "
                    f"(missing: {missing})"
                )
            time.sleep(0.04)

    def _connect_monitor(self, timeout: float) -> None:
        deadline = time.monotonic() + timeout
        last_error = "monitor socket was not created"
        while time.monotonic() < deadline:
            if self.proc is not None and self.proc.poll() is not None:
                raise TestFailure(
                    f"QEMU exited early with code {self.proc.returncode} before the monitor was ready"
                )
            if self.monitor_path.exists():
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.settimeout(1.0)
                try:
                    sock.connect(str(self.monitor_path))
                except OSError as exc:
                    last_error = str(exc)
                    sock.close()
                else:
                    sock.setblocking(False)
                    self.monitor = sock
                    return
            time.sleep(0.05)
        raise TestFailure(f"could not connect to QEMU monitor ({last_error})")

    def _drain_monitor(self) -> None:
        if self.monitor is None:
            return
        while True:
            try:
                readable, _, _ = select.select([self.monitor], [], [], 0)
            except (OSError, ValueError):
                return
            if not readable:
                return
            try:
                chunk = self.monitor.recv(4096)
            except BlockingIOError:
                return
            except OSError:
                return
            if not chunk:
                return

    def send_key(self, key: str) -> None:
        if self.monitor is None:
            raise TestFailure("monitor is not connected; cannot send keys")
        try:
            self.monitor.sendall(f"sendkey {key}\n".encode("ascii"))
        except OSError as exc:
            raise TestFailure(f"failed to send key {key!r} through the monitor: {exc}") from None
        self._drain_monitor()
        time.sleep(KEY_DELAY)

    def send_monitor(self, command: str) -> None:
        """Send a raw HMP monitor command (for example mouse_move or mouse_button)."""
        if self.monitor is None:
            raise TestFailure("monitor is not connected; cannot send a monitor command")
        try:
            self.monitor.sendall(f"{command}\n".encode("ascii"))
        except OSError as exc:
            raise TestFailure(f"failed to send monitor command {command!r}: {exc}") from None
        self._drain_monitor()
        time.sleep(0.5)

    def screendump(self, path: Path, timeout: float = 5.0) -> None:
        """Ask QEMU for a PPM screendump and wait until the file is written."""
        if self.monitor is None:
            raise TestFailure("monitor is not connected; cannot take a screendump")
        try:
            path.unlink()
        except FileNotFoundError:
            pass
        try:
            self.monitor.sendall(f"screendump {path}\n".encode("ascii"))
        except OSError as exc:
            raise TestFailure(f"failed to request screendump: {exc}") from None
        self._drain_monitor()
        deadline = time.monotonic() + timeout
        last_size = -1
        while time.monotonic() < deadline:
            if path.exists():
                size = path.stat().st_size
                if size > 0 and size == last_size:
                    # The PPM file has stopped growing.
                    return
                last_size = size
            time.sleep(0.08)
        raise TestFailure(f"screendump did not produce a complete file at {path}")

    def type_text(self, text: str) -> None:
        for char in text:
            self.send_key(key_name(char))

    def type_command(self, text: str) -> None:
        self.type_text(text)
        self.send_key("ret")

    def close(self) -> None:
        """Ask QEMU to quit through the monitor, then make sure it is gone."""
        sock = self.monitor
        self.monitor = None
        if sock is not None:
            try:
                sock.sendall(b"quit\n")
            except OSError:
                pass
            try:
                sock.close()
            except OSError:
                pass

        proc = self.proc
        if proc is not None and proc.poll() is None:
            try:
                proc.wait(timeout=3.0)
            except subprocess.TimeoutExpired:
                proc.terminate()
                try:
                    proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    try:
                        proc.wait(timeout=3.0)
                    except subprocess.TimeoutExpired:
                        pass

        if self._log_file is not None:
            try:
                self._log_file.close()
            except OSError:
                pass
            self._log_file = None


def key_name(char: str) -> str:
    """Map a character to a QEMU HMP sendkey name."""
    if "a" <= char <= "z" or "0" <= char <= "9":
        return char
    if "A" <= char <= "Z":
        return "shift-" + char.lower()
    if char == " ":
        return "spc"
    if char == "\n":
        return "ret"
    if char == "\t":
        return "tab"
    if char == "-":
        return "minus"
    if char == ".":
        return "dot"
    special = {
        "_": "shift-minus",
        "/": "slash",
        ">": "shift-dot",
        "!": "shift-1",
        ":": "shift-semicolon",
        "?": "shift-slash",
        "=": "equal",
        "&": "shift-7",
        "|": "shift-backslash",
        "<": "shift-comma",
    }
    if char in special:
        return special[char]
    raise TestFailure(f"no QEMU key mapping for character {char!r}")


def line_has_word(region: bytes, word: str) -> bool:
    """True if `word` appears as a line-leading token (help-list style)."""
    for line in region.decode("utf-8", errors="replace").splitlines():
        if line.strip().split(maxsplit=1)[:1] == [word]:
            return True
    return False


def parse_ppm(data: bytes) -> tuple[int, int, bytes]:
    """Parse a binary P6 PPM image and return width, height and RGB bytes."""
    tokens: list[bytes] = []
    index = 0
    length = len(data)
    while len(tokens) < 4:
        while index < length:
            byte = data[index]
            if byte in (9, 10, 13, 32):
                index += 1
            elif byte == 35:  # '#' comment
                while index < length and data[index] not in (10, 13):
                    index += 1
            else:
                break
        if index >= length:
            raise TestFailure("PPM image has a truncated header")
        start = index
        while index < length and data[index] not in (9, 10, 13, 32, 35):
            index += 1
        tokens.append(data[start:index])
    if index < length and data[index] in (9, 10, 13, 32):
        index += 1
    if tokens[0] != b"P6":
        raise TestFailure(f"PPM image is not binary P6: {tokens[0]!r}")
    width = int(tokens[1])
    height = int(tokens[2])
    max_value = int(tokens[3])
    if max_value != 255:
        raise TestFailure(f"PPM image has unexpected max value {max_value}")
    pixels = data[index : index + width * height * 3]
    if len(pixels) < width * height * 3:
        raise TestFailure(
            f"PPM image is truncated: got {len(pixels)} raster bytes, "
            f"expected {width * height * 3}"
        )
    return width, height, pixels


def read_ppm(path: Path) -> tuple[int, int, bytes]:
    try:
        data = path.read_bytes()
    except OSError as exc:
        raise TestFailure(f"could not read PPM screendump {path}: {exc}") from None
    return parse_ppm(data)


def pixel_at(rgb: bytes, width: int, x: int, y: int) -> bytes:
    offset = (y * width + x) * 3
    return rgb[offset : offset + 3]


def check_pixel(
    rgb: bytes, width: int, x: int, y: int, expected: bytes, label: str
) -> None:
    actual = pixel_at(rgb, width, x, y)
    if actual != expected:
        raise TestFailure(
            f"{label}: pixel ({x},{y}) is RGB {tuple(actual)}, "
            f"expected RGB {tuple(expected)}"
        )


def has_color(rgb: bytes, color: bytes) -> bool:
    """True when an aligned RGB pixel equals `color`."""
    position = rgb.find(color)
    while position != -1:
        if position % 3 == 0:
            return True
        position = rgb.find(color, position + 1)
    return False


def distinct_colors(rgb: bytes) -> int:
    return len({rgb[index : index + 3] for index in range(0, len(rgb), 3)})


def cursor_bbox(rgb: bytes, width: int, height: int) -> tuple[int, int, int, int] | None:
    """Return the bounding box of pure-white pixels (the cursor arrow fill)."""
    min_x = width
    min_y = height
    max_x = -1
    max_y = -1
    position = rgb.find(GUI_WHITE)
    while position != -1:
        if position % 3 == 0:
            pixel = position // 3
            x = pixel % width
            y = pixel // width
            if x < min_x:
                min_x = x
            if y < min_y:
                min_y = y
            if x > max_x:
                max_x = x
            if y > max_y:
                max_y = y
        position = rgb.find(GUI_WHITE, position + 1)
    if max_x < 0:
        return None
    return min_x, min_y, max_x, max_y


def check_cursor_near(
    bbox: tuple[int, int, int, int] | None, x: int, y: int, label: str
) -> None:
    """Check that all pure-white cursor pixels fit inside the 12x19 arrow at (x,y)."""
    if bbox is None:
        raise TestFailure(f"{label}: no pure-white cursor pixels found near ({x},{y})")
    min_x, min_y, max_x, max_y = bbox
    if not (
        x <= min_x <= x + 11
        and y <= min_y <= y + 18
        and max_x <= x + 11
        and max_y <= y + 18
    ):
        raise TestFailure(
            f"{label}: cursor pixel box {bbox} is outside the 12x19 arrow at ({x},{y})"
        )


def write_png(path: Path, width: int, height: int, rgb: bytes) -> None:
    """Convert raw RGB pixels to a PNG file with the Python standard library."""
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


def crop_rgb(rgb: bytes, width: int, x0: int, y0: int, x1: int, y1: int) -> bytes:
    """Copy a rectangular RGB region out of a screenshot."""
    out = bytearray()
    for y in range(y0, y1):
        start = (y * width + x0) * 3
        out.extend(rgb[start : start + (x1 - x0) * 3])
    return bytes(out)


def count_changed_pixels(before: bytes, after: bytes) -> int:
    """Count pixels that differ between two same-size RGB regions."""
    if len(before) != len(after):
        raise TestFailure(
            f"region size mismatch: {len(before)} vs {len(after)} bytes"
        )
    changed = 0
    for index in range(0, len(before), 3):
        if before[index : index + 3] != after[index : index + 3]:
            changed += 1
    return changed


def run_checks(session: QemuSession, timeout: float, data_disk: bool = True) -> None:
    """Boot to the shell and exercise the keyboard-driven command set."""

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    def finish_command(start: int, label: str, extra: list[bytes] | None = None) -> bytes:
        needles = [PROMPT] + (extra or [])
        serial = wait_step(start, needles, f"{label} output and prompt")
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        if prompt_at < 0:
            raise TestFailure(f"{label}: shell prompt did not reappear")
        reply = region[:prompt_at]
        # Make sure expected text is part of the reply, not only part of the typed echo.
        for needle in extra or []:
            if needle not in reply:
                raise TestFailure(f"{label}: expected {needle!r} in the reply, got:\n{tail_text(region)}")
        return serial

    # 1. Boot: boot lines (including the new memory, filesystem, scheduler and
    # user-mode lines), shell-ready line and the first prompt.
    serial = wait_step(
        0,
        [
            b"[ OK ]",
            b"[ OK ] Page tables: own PML4 active (kernel, framebuffer, physical map)",
            b"[ OK ] Guard page test: unmapped page fault caught and recovered",
            b"[ OK ] Kernel heap ready: 8 MiB mapped; Vec/String/Box self-test passed",
            b"[ OK ] Filesystem ready: in-memory tree, self-test passed (heap back to baseline)",
            (
                b"[ OK ] Filesystem: data disk has no valid image (Bad magic), starting empty"
                if data_disk
                else b"[ OK ] Filesystem: no data disk, starting empty"
            ),
            b"[ OK ] Scheduler ready: 3 tasks (shell, ticker, counter), round-robin 100 Hz",
            b"[ OK ] User mode ready: ring 3 hello ran, wrote its message and exited 0",
            b"[ OK ] PS/2 mouse: controller ready, waiting for data (IRQ12)",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "boot banner, memory/filesystem/data-disk/scheduler/user-mode/mouse boot lines and shell prompt",
    )
    print(
        "  ok - boot banner, page-table/heap/filesystem/data-disk/scheduler/user-mode/mouse [ OK ] lines and shell prompt",
        flush=True,
    )

    # 2. help
    start = len(serial)
    session.type_command("help")
    serial = finish_command(start, "help", [b"Commands:"])
    region = serial[start:]
    for word in (
        "help", "clear", "about", "mem", "heap", "vmm", "tasks", "ticks", "echo",
        "ls", "cat", "write", "mkdir", "rmdir", "rm", "tree", "df", "run",
        "devices", "pci", "mouse", "disk", "sync", "format", "gui",
    ):
        if not line_has_word(region, word):
            raise TestFailure(f"help: missing command listing line for {word!r}:\n{tail_text(region)}")
    print(
        "  ok - help lists existing commands plus filesystem, run, devices, pci, mouse, disk, sync, format and gui",
        flush=True,
    )

    # 3. about
    start = len(serial)
    session.type_command("about")
    serial = finish_command(start, "about", [b"Mark Sikorski (Ventqe)", b"privacy-first"])
    print("  ok - about names Mark Sikorski (Ventqe) and privacy-first", flush=True)

    # 4. mem
    start = len(serial)
    session.type_command("mem")
    serial = finish_command(
        start,
        "mem",
        [b"Physical memory map", b"Frame allocator", b"Self-test: passed"],
    )
    print("  ok - mem shows physical memory map, frame allocator, passed self-test", flush=True)

    # 5. heap: allocator stats and a Vec/String/Box self-test that frees memory.
    start = len(serial)
    session.type_command("heap")
    serial = finish_command(
        start,
        "heap",
        [b"Kernel heap", b"Heap self-test: passed", b"Vec", b"String", b"Box"],
    )
    print("  ok - heap shows kernel heap stats and Vec/String/Box self-test passed", flush=True)

    # 6. vmm: the command deliberately reads an unmapped guard page. The page
    # fault handler must print a readable recovered-fault line and resume.
    start = len(serial)
    session.type_command("vmm")
    serial = finish_command(
        start,
        "vmm",
        [b"Virtual memory:", b"Guard page test: passed"],
    )
    region = serial[start:]
    if b"PAGE FAULT (recovered): guard page 0x" not in region:
        raise TestFailure(
            "vmm: serial did not contain the recovered guard-page fault message:\n"
            + tail_text(region)
        )
    if b"is not mapped" not in region:
        raise TestFailure(
            "vmm: recovered fault message did not say the guard page is not mapped:\n"
            + tail_text(region)
        )
    print("  ok - vmm triggers a recovered guard-page page fault and passes the guard test", flush=True)

    # 7. tasks: at least two built-in tasks must have run and been switched
    # out by the preemptive round-robin scheduler.
    start = len(serial)
    session.type_command("tasks")
    serial = finish_command(
        start,
        "tasks",
        [b"Scheduler: round-robin, preemptive at 100 Hz", b"Context switches:"],
    )
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    text = reply.decode("utf-8", errors="replace")

    shell_row = re.search(
        r"^\s*0\s+shell\s+\w+\s+(\d+)\s+(\d+)\s+(\d+)\s+boot stack\s*$",
        text,
        re.MULTILINE,
    )
    ticker_row = re.search(
        r"^\s*1\s+ticker\s+(\w+)\s+(\d+)\s+(\d+)\s+(\d+)\s+0x[0-9a-fA-F]+\s+\(32 KiB\)\s*$",
        text,
        re.MULTILINE,
    )
    counter_row = re.search(
        r"^\s*2\s+counter\s+(\w+)\s+(\d+)\s+(\d+)\s+(\d+)\s+0x[0-9a-fA-F]+\s+\(32 KiB\)\s*$",
        text,
        re.MULTILINE,
    )
    if shell_row is None:
        raise TestFailure("tasks: missing shell task row:\n" + tail_text(region))
    if ticker_row is None:
        raise TestFailure("tasks: missing ticker task row:\n" + tail_text(region))
    if counter_row is None:
        raise TestFailure("tasks: missing counter task row:\n" + tail_text(region))

    if int(shell_row.group(1)) < 1:
        raise TestFailure("tasks: shell task has not run:\n" + tail_text(region))
    ticker_runs, ticker_switches = int(ticker_row.group(2)), int(ticker_row.group(3))
    counter_runs, counter_switches = int(counter_row.group(2)), int(counter_row.group(3))
    if ticker_runs < 2 or ticker_switches < 1:
        raise TestFailure(
            f"tasks: ticker did not run and switch enough (runs={ticker_runs}, switches={ticker_switches}):\n"
            + tail_text(region)
        )
    if counter_runs < 2 or counter_switches < 1:
        raise TestFailure(
            f"tasks: counter did not run and switch enough (runs={counter_runs}, switches={counter_switches}):\n"
            + tail_text(region)
        )

    context_row = re.search(r"^Context switches:\s*(\d+)\s*$", text, re.MULTILINE)
    if context_row is None or int(context_row.group(1)) <= 0:
        raise TestFailure("tasks: missing or zero context-switch count:\n" + tail_text(region))
    if "ticker: beats=" not in text or "counter: value=" not in text:
        raise TestFailure(
            "tasks: missing ticker beats or counter value line:\n" + tail_text(region)
        )
    print(
        "  ok - tasks shows shell, ticker and counter with runs, switches and context switches",
        flush=True,
    )

    # 8. Filesystem: create a folder, write and overwrite a file, append, read,
    # list, tree, df, remove, and check clear errors.
    start = len(serial)
    session.type_command("mkdir /docs")
    serial = finish_command(start, "mkdir /docs", [b"Created folder /docs"])
    print("  ok - mkdir creates /docs", flush=True)

    start = len(serial)
    session.type_command("mkdir /docs")
    serial = finish_command(start, "mkdir /docs clash", [b"Already exists"])
    print("  ok - mkdir reports a name clash for /docs", flush=True)

    start = len(serial)
    session.type_command("write /docs/notes.txt hello")
    serial = finish_command(
        start,
        "write /docs/notes.txt hello",
        [b"Wrote 5 bytes to /docs/notes.txt"],
    )
    print("  ok - write creates /docs/notes.txt with 5 bytes", flush=True)

    start = len(serial)
    session.type_command("write /docs/notes.txt world")
    serial = finish_command(
        start,
        "write /docs/notes.txt world",
        [b"Wrote 5 bytes to /docs/notes.txt"],
    )
    print("  ok - write overwrites /docs/notes.txt with 5 bytes", flush=True)

    start = len(serial)
    session.type_command("cat /docs/notes.txt")
    serial = finish_command(start, "cat overwrite", [b"world"])
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if b"hello" in reply:
        raise TestFailure(
            "cat overwrite: old text 'hello' is still in the file:\n" + tail_text(region)
        )
    print("  ok - cat reads the overwritten text 'world' and not 'hello'", flush=True)

    start = len(serial)
    session.type_command("echo  again >> /docs/notes.txt")
    serial = finish_command(
        start,
        "echo append",
        [b"Appended 5 bytes to /docs/notes.txt"],
    )
    print("  ok - echo text >> path appends 5 bytes", flush=True)

    start = len(serial)
    session.type_command("cat /docs/notes.txt")
    serial = finish_command(start, "cat append", [b"worldagain"])
    print("  ok - cat reads the appended text 'worldagain'", flush=True)

    start = len(serial)
    session.type_command("ls /docs")
    serial = finish_command(start, "ls /docs", [b"notes.txt", b"10 bytes"])
    print("  ok - ls /docs lists notes.txt with 10 bytes", flush=True)

    start = len(serial)
    session.type_command("tree")
    serial = finish_command(
        start,
        "tree",
        [b"Filesystem tree:", b"docs/", b"notes.txt"],
    )
    print("  ok - tree shows docs/ and notes.txt", flush=True)

    start = len(serial)
    session.type_command("df")
    serial = finish_command(
        start,
        "df",
        [b"Filesystem usage:", b"Files: 1", b"Bytes used: 10"],
    )
    print("  ok - df shows 1 file and 10 bytes used", flush=True)

    start = len(serial)
    session.type_command("rm /docs")
    serial = finish_command(start, "rm folder", [b"Not a file"])
    print("  ok - rm refuses to remove a folder", flush=True)

    start = len(serial)
    session.type_command("rmdir /docs")
    serial = finish_command(start, "rmdir non-empty", [b"Folder is not empty"])
    print("  ok - rmdir refuses to remove a non-empty folder", flush=True)

    start = len(serial)
    session.type_command("rm /docs/notes.txt")
    serial = finish_command(
        start,
        "rm /docs/notes.txt",
        [b"Removed file /docs/notes.txt"],
    )
    print("  ok - rm removes /docs/notes.txt", flush=True)

    start = len(serial)
    session.type_command("cat /docs/notes.txt")
    serial = finish_command(start, "cat removed file", [b"Not found"])
    print("  ok - cat reports Not found for the removed file", flush=True)

    start = len(serial)
    session.type_command("rmdir /docs")
    serial = finish_command(start, "rmdir /docs", [b"Removed folder /docs"])
    print("  ok - rmdir removes the empty /docs folder", flush=True)

    start = len(serial)
    session.type_command("ls /docs")
    serial = finish_command(start, "ls removed folder", [b"Not found"])
    print("  ok - ls reports Not found for the removed folder", flush=True)

    start = len(serial)
    session.type_command("cat /missing")
    serial = finish_command(start, "cat /missing", [b"Not found"])
    print("  ok - cat reports Not found for a missing path", flush=True)

    start = len(serial)
    session.type_command("mkdir /bad!name")
    serial = finish_command(start, "mkdir invalid name", [b"Invalid name"])
    print("  ok - mkdir reports Invalid name for /bad!name", flush=True)

    # 9. User mode: run the embedded ring 3 programs through the shell.
    start = len(serial)
    session.type_command("run hello")
    serial = finish_command(
        start,
        "run hello",
        [
            b"Hello from Aegis user mode!",
            b"User program 'hello' exited with code 0",
        ],
    )
    print("  ok - run hello prints the user message and exit code 0", flush=True)

    start = len(serial)
    session.type_command("run badptr")
    serial = finish_command(
        start,
        "run badptr",
        [
            b"USER FAULT",
            b"killed",
            b"page fault",
            b"User program 'badptr' killed (exit code 139)",
        ],
    )
    print("  ok - run badptr is killed on a page fault without killing the kernel", flush=True)

    start = len(serial)
    session.type_command("run badcall")
    serial = finish_command(
        start,
        "run badcall",
        [
            b"Bad syscall and bad pointer returned errors",
            b"User program 'badcall' exited with code 0",
        ],
    )
    print("  ok - run badcall gets errors for a bad syscall and a bad pointer", flush=True)

    start = len(serial)
    session.type_command("run missing")
    serial = finish_command(start, "run missing", [b"unknown program"])
    print("  ok - run reports an unknown program", flush=True)

    start = len(serial)
    session.type_command("run")
    serial = finish_command(start, "run usage", [b"Usage: run"])
    print("  ok - run with no argument prints usage", flush=True)

    start = len(serial)
    session.type_command("echo shell alive")
    serial = finish_command(start, "echo shell alive", [b"shell alive"])
    print("  ok - shell still works after the user fault", flush=True)

    # 10. Drivers, PCI and mouse.
    start = len(serial)
    session.type_command("mouse")
    serial = finish_command(
        start,
        "mouse initial state",
        [
            b"PS/2 mouse:",
            b"Packets decoded: 0",
            b"Cursor: x=640, y=360",
            b"Buttons: left=up right=up middle=up",
        ],
    )
    print("  ok - mouse starts at screen center with no packets", flush=True)

    start = len(serial)
    session.type_command("devices")
    serial = finish_command(
        start,
        "devices",
        [b"Device drivers:", b"disk", b"pci", b"ps2-mouse"],
    )
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    text = reply.decode("utf-8", errors="replace")
    if not re.search(r"^\s*ps2-mouse\s+ready\b", text, re.MULTILINE):
        raise TestFailure(
            "devices: ps2-mouse is not listed as ready:\n" + tail_text(region)
        )
    if not re.search(r"^\s*disk\s+ready\b", text, re.MULTILINE):
        raise TestFailure(
            "devices: disk driver is not listed as ready:\n" + tail_text(region)
        )
    print("  ok - devices lists disk, pci and ps2-mouse as ready", flush=True)

    # 10b. No NIC on this machine: networking stays off and says so.
    start = len(serial)
    session.type_command("net")
    serial = finish_command(
        start,
        "net without a NIC",
        [
            b"Network: off",
            b"Device: no network device was found",
            b"MAC: none",
            b"Link: down",
            b"Packets: sent 0, received 0, dropped 0",
        ],
    )
    print("  ok - without a NIC, net reports no network device was found and networking is off", flush=True)
    start = len(serial)
    session.type_command("net on")
    serial = finish_command(start, "net on without a NIC", [b"net: no network device was found"])
    print("  ok - without a NIC, net on reports no network device was found and does not fail boot", flush=True)

    start = len(serial)
    session.type_command("disk")
    serial = finish_command(
        start,
        "disk",
        [
            b"ATA PIO disks:",
            b"Driver: ready",
            b"Primary master: QEMU HARDDISK",
            b"Data disk (secondary master): QEMU HARDDISK, 4096 sectors, 512 bytes/sector",
            b"AegisFS: persistent image on the data disk",
        ],
    )
    print(
        "  ok - disk shows the ATA PIO model, sector count, sector size and data disk",
        flush=True,
    )

    start = len(serial)
    session.type_command("pci")
    serial = finish_command(
        start,
        "pci",
        [b"PCI devices:", b"Host bridge", b"8086:1237", b"VGA display"],
    )
    print(
        "  ok - pci shows the QEMU host bridge and readable class names",
        flush=True,
    )

    session.send_monitor("mouse_move 40 30")
    session.send_monitor("mouse_move 10 -20")
    start = len(serial)
    session.type_command("mouse")
    serial = finish_command(
        start,
        "mouse after movement",
        [
            b"Packets decoded: 2",
            b"Cursor: x=690, y=370",
            b"Last delta: dx=10, dy=20",
        ],
    )
    print(
        "  ok - mouse decodes injected movement and moves the cursor",
        flush=True,
    )

    session.send_monitor("mouse_button 1")
    start = len(serial)
    session.type_command("mouse")
    serial = finish_command(
        start,
        "mouse left button down",
        [
            b"Packets decoded: 3",
            b"Buttons: left=down right=up middle=up",
        ],
    )
    print("  ok - mouse decodes left button down", flush=True)

    session.send_monitor("mouse_button 0")
    start = len(serial)
    session.type_command("mouse")
    serial = finish_command(
        start,
        "mouse left button up",
        [
            b"Packets decoded: 4",
            b"Buttons: left=up right=up middle=up",
        ],
    )
    print("  ok - mouse decodes left button up", flush=True)

    # 11. Backspace editing: "helx" + BACKSPACE + "p" + Enter must run "help".
    start = len(serial)
    session.type_text("helx")
    session.send_key("backspace")
    session.type_text("p")
    session.send_key("ret")
    serial = finish_command(start, "backspace edit", [b"Commands:"])
    region = serial[start:]
    if BACKSPACE_SEQUENCE not in region:
        raise TestFailure(
            "backspace: serial did not contain the 0x08 0x20 0x08 erase sequence"
        )
    if b"helx" not in region:
        raise TestFailure("backspace: typed text 'helx' was not echoed before editing")
    print("  ok - backspace edits the line and 'helx' + BS + 'p' runs help", flush=True)

    # 12. ticks
    start = len(serial)
    session.type_command("ticks")
    serial = finish_command(start, "ticks", [b"Timer ticks:", b"Uptime:"])
    print("  ok - ticks shows timer ticks and uptime", flush=True)

    # 13. echo
    start = len(serial)
    session.type_command("echo hello aegis")
    serial = finish_command(start, "echo", [])
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if reply.count(b"hello aegis") < 2:
        # One occurrence is the keyboard echo of the command; one is echo's output.
        raise TestFailure(
            "echo: expected the keyboard echo and printed output 'hello aegis' twice:\n"
            + tail_text(region)
        )
    print("  ok - echo prints 'hello aegis'", flush=True)

    # 14. clear
    start = len(serial)
    session.type_command("clear")
    serial = finish_command(start, "clear", [])
    region = serial[start:]
    clear_at = region.find(CLEAR_SCREEN)
    if clear_at < 0:
        raise TestFailure(
            "clear: serial did not contain the ESC[2J ESC[H clear sequence:\n"
            + tail_text(region)
        )
    if region.rfind(PROMPT) <= clear_at:
        raise TestFailure("clear: prompt did not reappear after the screen clear")
    print("  ok - clear emits ESC[2J ESC[H and prints a new prompt", flush=True)

    # 15. unknown command
    start = len(serial)
    session.type_command("nope")
    serial = finish_command(start, "unknown command", [b"Unknown command"])
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if b"nope" not in reply:
        raise TestFailure("unknown command: error reply did not mention 'nope'")
    print("  ok - unknown command is reported", flush=True)

    # 16. Persistence setup: create a file on the data disk and sync it.
    start = len(serial)
    session.type_command("mkdir /persist")
    serial = finish_command(start, "mkdir /persist", [b"Created folder /persist"])
    print("  ok - mkdir creates /persist for the persistence test", flush=True)

    start = len(serial)
    session.type_command("write /persist/note.txt saved across reboot")
    serial = finish_command(
        start,
        "write /persist/note.txt",
        [b"Wrote 19 bytes to /persist/note.txt"],
    )
    print("  ok - write creates /persist/note.txt with 19 bytes", flush=True)

    start = len(serial)
    session.type_command("sync")
    serial = finish_command(
        start,
        "sync",
        [b"Synced filesystem to data disk:"],
    )
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    text = reply.decode("utf-8", errors="replace")
    sync_row = re.search(
        r"Synced filesystem to data disk:\s*(\d+) bytes written \((\d+) sectors, image (\d+) bytes\)",
        text,
    )
    if sync_row is None:
        raise TestFailure(
            "sync: missing byte and sector counts in the reply:\n" + tail_text(region)
        )
    disk_bytes, sectors, image_bytes = (int(value) for value in sync_row.groups())
    if disk_bytes <= 0 or sectors <= 0 or image_bytes <= 0:
        raise TestFailure(
            f"sync: expected positive counts, got bytes={disk_bytes}, sectors={sectors}, image={image_bytes}"
        )
    if disk_bytes != sectors * 512:
        raise TestFailure(
            f"sync: bytes written {disk_bytes} is not sectors {sectors} * 512"
        )
    if b"encrypted format v2" not in reply:
        raise TestFailure(
            "sync: reply is missing 'encrypted format v2':\n" + tail_text(region)
        )
    print(
        f"  ok - sync writes the filesystem to the data disk ({disk_bytes} bytes, {sectors} sectors)",
        flush=True,
    )
    print("  ok - sync writes an encrypted format v2 image", flush=True)

    start = len(serial)
    session.type_command("crypt")
    serial = finish_command(
        start,
        "crypt after sync",
        [
            b"AegisFS encryption:",
            b"Format version: 2",
            b"ChaCha20-Poly1305",
            b"PBKDF2-HMAC-SHA256",
            b"Passphrase: set and unlocked",
        ],
    )
    print(
        "  ok - crypt reports encrypted format v2 with ChaCha20-Poly1305 and PBKDF2-HMAC-SHA256",
        flush=True,
    )


def run_reboot_checks(session: QemuSession, timeout: float) -> None:
    """Reboot with the same data disk and check persistence, format and sync."""

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    def finish_command(start: int, label: str, extra: list[bytes] | None = None) -> bytes:
        needles = [PROMPT] + (extra or [])
        serial = wait_step(start, needles, f"{label} output and prompt")
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        if prompt_at < 0:
            raise TestFailure(f"{label}: shell prompt did not reappear")
        reply = region[:prompt_at]
        for needle in extra or []:
            if needle not in reply:
                raise TestFailure(
                    f"{label}: expected {needle!r} in the reply, got:\n{tail_text(region)}"
                )
        return serial

    serial = wait_step(
        0,
        [
            b"Passphrase accepted.",
            b"[ OK ] Filesystem restored, 1 files from data disk",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "reboot with saved data disk",
    )
    print("  ok - reboot restores 1 file from the data disk", flush=True)
    print(
        "  ok - reboot unlocks the encrypted data disk through the passphrase hook",
        flush=True,
    )

    start = len(serial)
    session.type_command("cat /persist/note.txt")
    serial = finish_command(
        start,
        "cat restored file",
        [b"saved across reboot"],
    )
    print("  ok - cat reads the saved file after reboot", flush=True)

    start = len(serial)
    session.type_command("ls /persist")
    serial = finish_command(
        start,
        "ls restored folder",
        [b"note.txt", b"19 bytes"],
    )
    print("  ok - ls lists the restored file with 19 bytes", flush=True)

    start = len(serial)
    session.type_command("format")
    serial = finish_command(
        start,
        "format warning",
        [
            b"WARNING: format erases all files on the Aegis data disk.",
            b"Type 'format confirm' to continue.",
        ],
    )
    print("  ok - format without confirm prints the warning", flush=True)

    start = len(serial)
    session.type_command("cat /persist/note.txt")
    serial = finish_command(
        start,
        "cat after format warning",
        [b"saved across reboot"],
    )
    print("  ok - format warning does not erase the saved file", flush=True)

    start = len(serial)
    session.type_command("format confirm")
    serial = finish_command(
        start,
        "format confirm",
        [
            b"Formatted data disk:",
            b"in-memory filesystem is empty.",
        ],
    )
    print("  ok - format confirm wipes the image and clears the filesystem", flush=True)

    start = len(serial)
    session.type_command("cat /persist/note.txt")
    serial = finish_command(start, "cat after format", [b"Not found"])
    print("  ok - cat reports Not found after format confirm", flush=True)

    start = len(serial)
    session.type_command("write /after.txt ok")
    serial = finish_command(
        start,
        "write after format",
        [b"Wrote 2 bytes to /after.txt"],
    )
    print("  ok - write works again after format confirm", flush=True)

    start = len(serial)
    session.type_command("sync")
    serial = finish_command(
        start,
        "sync after format",
        [b"Synced filesystem to data disk:", b"encrypted format v2"],
    )
    print("  ok - sync works on the freshly formatted data disk", flush=True)
    print(
        "  ok - sync after format sets a new passphrase and writes format v2",
        flush=True,
    )
    session._check_fatal(session.serial())


def run_no_disk_checks(session: QemuSession, timeout: float) -> None:
    """Boot with no data disk and check clear messages and a working shell."""

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    def finish_command(start: int, label: str, extra: list[bytes] | None = None) -> bytes:
        needles = [PROMPT] + (extra or [])
        serial = wait_step(start, needles, f"{label} output and prompt")
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        if prompt_at < 0:
            raise TestFailure(f"{label}: shell prompt did not reappear")
        reply = region[:prompt_at]
        for needle in extra or []:
            if needle not in reply:
                raise TestFailure(
                    f"{label}: expected {needle!r} in the reply, got:\n{tail_text(region)}"
                )
        return serial

    serial = wait_step(
        0,
        [
            b"[ OK ] Filesystem: no data disk, starting empty",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "boot with no data disk",
    )
    print("  ok - boot with no data disk reports an empty filesystem", flush=True)

    start = len(serial)
    session.type_command("disk")
    serial = finish_command(
        start,
        "disk without data disk",
        [
            b"ATA PIO disks:",
            b"Driver: ready",
            b"Primary master: QEMU HARDDISK",
            b"Data disk (secondary master): not present",
            b"AegisFS: no data disk",
        ],
    )
    print("  ok - disk reports the data disk as not present", flush=True)

    start = len(serial)
    session.type_command("sync")
    serial = finish_command(
        start,
        "sync without data disk",
        [b"sync: no data disk (secondary master not present)"],
    )
    print("  ok - sync without a data disk returns a clear error", flush=True)

    start = len(serial)
    session.type_command("echo no disk shell alive")
    serial = finish_command(start, "echo with no data disk", [])
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if reply.count(b"no disk shell alive") < 2:
        raise TestFailure(
            "no data disk: expected the keyboard echo and printed output twice:\n"
            + tail_text(region)
        )
    print("  ok - keyboard and shell still work with no data disk", flush=True)
    session._check_fatal(session.serial())


def run_gui_checks(session: QemuSession, timeout: float, screenshot_path: Path) -> None:
    """Boot to the shell, enter the desktop GUI and check it with screendumps."""

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    def finish_command(start: int, label: str, extra: list[bytes] | None = None) -> bytes:
        needles = [PROMPT] + (extra or [])
        serial = wait_step(start, needles, f"{label} output and prompt")
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        if prompt_at < 0:
            raise TestFailure(f"{label}: shell prompt did not reappear")
        reply = region[:prompt_at]
        for needle in extra or []:
            if needle not in reply:
                raise TestFailure(
                    f"{label}: expected {needle!r} in the reply, got:\n{tail_text(region)}"
                )
        return serial

    def require_palette(rgb: bytes, width: int, height: int, label: str) -> None:
        required = (
            ("desktop background", GUI_BG),
            ("top bar", GUI_TOP_BAR),
            ("accent", GUI_ACCENT),
            ("window body", GUI_WINDOW_BG),
            ("window title bar", GUI_TITLE_BG),
            ("close button", GUI_CLOSE_BG),
        )
        for name, color in required:
            if not has_color(rgb, color):
                raise TestFailure(
                    f"{label}: screendump has no {name} pixels RGB {tuple(color)}"
                )
        colors = distinct_colors(rgb)
        if colors <= 20:
            raise TestFailure(
                f"{label}: screendump has only {colors} colours; expected a drawn desktop"
            )

    serial = wait_step(
        0,
        [
            b"[ OK ] Filesystem: data disk has no valid image (Bad magic), starting empty",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "boot for the GUI session",
    )
    print("  ok - GUI session boots to the shell with a fresh data disk", flush=True)

    # Enter the desktop and let it render a frame.
    start = len(serial)
    session.type_command("gui")
    serial = wait_step(start, [GUI_ENTER], "desktop mode entry")
    time.sleep(0.9)
    print("  ok - gui command enters desktop mode", flush=True)

    # Initial screendump: palette, window z-order and the cursor at centre.
    initial_path = session.workdir / "gui-initial.ppm"
    session.screendump(initial_path)
    width, height, initial_rgb = read_ppm(initial_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"initial desktop screendump is {width}x{height}, expected 1280x720")
    require_palette(initial_rgb, width, height, "initial desktop")
    check_pixel(initial_rgb, width, 560, 242, GUI_TITLE_BG, "initial z-order (System title over About)")
    check_pixel(initial_rgb, width, 800, 242, GUI_TITLE_BG, "initial System title bar")
    check_pixel(initial_rgb, width, 950, 310, GUI_WINDOW_BG, "initial System body")
    print(
        "  ok - initial desktop screendump shows the dark palette, accent and both windows",
        flush=True,
    )

    initial_bbox = cursor_bbox(initial_rgb, width, height)
    check_cursor_near(initial_bbox, 640, 360, "initial cursor")
    print("  ok - initial cursor arrow is drawn at the screen centre (640,360)", flush=True)

    # Move to the About body and click it to bring About to the front.
    session.send_monitor("mouse_move -340 -110")
    time.sleep(0.2)
    session.send_monitor("mouse_button 1")
    session.send_monitor("mouse_button 0")
    time.sleep(0.8)
    focused_path = session.workdir / "gui-focused.ppm"
    session.screendump(focused_path)
    _, _, focused_rgb = read_ppm(focused_path)
    check_pixel(
        focused_rgb, width, 560, 242, GUI_WINDOW_BG,
        "clicked About body covers the System title bar",
    )
    check_pixel(focused_rgb, width, 300, 150, GUI_TITLE_BG, "About title bar")
    focused_bbox = cursor_bbox(focused_rgb, width, height)
    check_cursor_near(focused_bbox, 300, 250, "cursor after move to About")
    print("  ok - clicking About brings it to the front (z-order)", flush=True)

    # Move to the System title bar, press, drag +100,+70 and release.
    session.send_monitor("mouse_move 400 -8")
    session.send_monitor("mouse_button 1")
    session.send_monitor("mouse_move 100 70")
    time.sleep(0.3)
    session.send_monitor("mouse_button 0")
    time.sleep(0.8)
    dragged_path = session.workdir / "gui-dragged.ppm"
    session.screendump(dragged_path)
    _, _, dragged_rgb = read_ppm(dragged_path)
    check_pixel(dragged_rgb, width, 800, 242, GUI_BG, "old System title bar area after drag")
    check_pixel(dragged_rgb, width, 950, 310, GUI_TITLE_BG, "moved System title bar")
    check_pixel(dragged_rgb, width, 300, 150, GUI_TITLE_BG, "About title bar after drag")
    require_palette(dragged_rgb, width, height, "dragged desktop")
    print("  ok - dragging the System title bar moves the window to its new position", flush=True)

    dragged_bbox = cursor_bbox(dragged_rgb, width, height)
    check_cursor_near(dragged_bbox, 800, 312, "cursor after drag")
    if initial_bbox == dragged_bbox:
        raise TestFailure(
            f"cursor did not move in the screenshots (initial {initial_bbox}, dragged {dragged_bbox})"
        )
    print("  ok - cursor arrow moved with the pointer in the screendump", flush=True)

    # Save the dragged desktop screenshot as a local PNG artifact for review.
    try:
        screenshot_path.unlink()
    except FileNotFoundError:
        pass
    write_png(screenshot_path, width, height, dragged_rgb)
    if not screenshot_path.is_file() or screenshot_path.stat().st_size == 0:
        raise TestFailure(f"desktop screenshot was not written: {screenshot_path}")
    with open(screenshot_path, "rb") as handle:
        signature = handle.read(8)
    if signature != b"\x89PNG\r\n\x1a\n":
        raise TestFailure(f"desktop screenshot is not a PNG file: {screenshot_path}")
    print(f"Desktop screenshot saved to {screenshot_path}", flush=True)
    print(f"  ok - desktop screenshot saved as PNG at {screenshot_path}", flush=True)

    # Close About with its close button: move to (568,152) and click.
    session.send_monitor("mouse_move -232 -160")
    time.sleep(0.2)
    session.send_monitor("mouse_button 1")
    session.send_monitor("mouse_button 0")
    time.sleep(0.8)
    closed_path = session.workdir / "gui-closed.ppm"
    session.screendump(closed_path)
    _, _, closed_rgb = read_ppm(closed_path)
    check_pixel(closed_rgb, width, 300, 150, GUI_BG, "About area after close button")
    check_pixel(closed_rgb, width, 950, 310, GUI_TITLE_BG, "System title bar after closing About")
    closed_bbox = cursor_bbox(closed_rgb, width, height)
    check_cursor_near(closed_bbox, 568, 152, "cursor at About close button")
    print("  ok - clicking the close button removes the About window", flush=True)

    # Esc returns to the text shell; the shell must work again.
    start = len(serial)
    session.send_key("esc")
    serial = wait_step(start, [GUI_EXIT, PROMPT], "return to the text shell")
    print("  ok - Esc leaves the desktop and the shell prompt returns", flush=True)

    start = len(serial)
    session.type_command("echo gui returned")
    serial = finish_command(start, "echo after desktop", [])
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if reply.count(b"gui returned") < 2:
        raise TestFailure(
            "echo after desktop: expected the keyboard echo and printed output twice:\n"
            + tail_text(region)
        )
    session._check_fatal(session.serial())
    print("  ok - echo works in the text shell after leaving the desktop", flush=True)


def run_apps_checks(session: QemuSession, timeout: float, screenshot8_path: Path) -> None:
    """Boot to the shell, use the desktop Terminal and Files apps, and check them."""
    palette = (
        ("desktop background", GUI_BG),
        ("top bar", GUI_TOP_BAR),
        ("accent", GUI_ACCENT),
        ("window body", GUI_WINDOW_BG),
        ("window title bar", GUI_TITLE_BG),
        ("close button", GUI_CLOSE_BG),
    )

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    def require_palette(rgb: bytes, width: int, height: int, label: str) -> None:
        for name, color in palette:
            if not has_color(rgb, color):
                raise TestFailure(
                    f"{label}: screendump has no {name} pixels RGB {tuple(color)}"
                )
        colors = distinct_colors(rgb)
        if colors <= 20:
            raise TestFailure(
                f"{label}: screendump has only {colors} colours; expected a drawn desktop"
            )

    # Track the pointer so relative HMP mouse moves land on the right pixels.
    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        if dx or dy:
            session.send_monitor(f"mouse_move {dx} {dy}")
            pointer[0] += dx
            pointer[1] += dy
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    serial = wait_step(
        0,
        [
            b"[ OK ] Filesystem: data disk has no valid image (Bad magic), starting empty",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "boot for the desktop apps session",
    )
    print("  ok - apps session boots to the shell with a fresh data disk", flush=True)

    start = len(serial)
    session.type_command("gui")
    serial = wait_step(start, [GUI_ENTER], "desktop mode entry for apps")
    time.sleep(1.0)
    print("  ok - gui command enters desktop mode for the apps session", flush=True)

    # Open Terminal from the top-bar button at (346, 30).
    start = len(serial)
    click_at(346, 30)
    serial = wait_step(
        start,
        [b"Desktop: opened Terminal (window 3)"],
        "Terminal window from the top bar",
    )
    time.sleep(0.8)
    print("  ok - top-bar Terminal button opens the Terminal window", flush=True)

    terminal_rect = (70, 100, 650, 430)
    terminal_region = (
        terminal_rect[0] + 12,
        terminal_rect[1] + 56,
        terminal_rect[0] + terminal_rect[2] - 12,
        terminal_rect[1] + terminal_rect[3] - 12,
    )
    baseline_path = session.workdir / "apps-terminal-baseline.ppm"
    session.screendump(baseline_path)
    width, height, baseline_rgb = read_ppm(baseline_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"apps desktop screendump is {width}x{height}, expected 1280x720")
    require_palette(baseline_rgb, width, height, "apps desktop with Terminal")
    baseline_terminal = crop_rgb(baseline_rgb, width, *terminal_region)
    print(
        "  ok - Terminal window opens on the desktop with the dark palette",
        flush=True,
    )

    # Click into the Terminal body at (300, 250) so it has keyboard focus.
    click_at(300, 250)
    time.sleep(0.3)

    def terminal_command(command: str, expected: list[bytes], label: str) -> bytes:
        nonlocal serial
        start_at = len(serial)
        session.type_command(command)
        serial = wait_step(start_at, expected, label)
        return serial

    terminal_command(
        "echo hello terminal",
        [b"Terminal out> hello terminal"],
        "Terminal echo output",
    )
    print("  ok - Terminal runs echo and captures its output", flush=True)

    terminal_command(
        "write /app.txt hello aegis files",
        [b"Terminal out> Wrote", b"/app.txt"],
        "Terminal write output",
    )
    terminal_command(
        "cat /app.txt",
        [b"Terminal out> hello aegis files"],
        "Terminal cat output",
    )
    print("  ok - Terminal runs write and cat on /app.txt", flush=True)

    terminal_command(
        "mkdir /docs",
        [b"Terminal out> Created folder /docs"],
        "Terminal mkdir output",
    )
    terminal_command(
        "write /docs/note.txt file in docs",
        [b"Terminal out> Wrote", b"/docs/note.txt"],
        "Terminal write in /docs",
    )
    print("  ok - Terminal creates /docs and writes /docs/note.txt", flush=True)

    terminal_command(
        "ls",
        [b"Terminal out> Directory: /", b"app.txt", b"docs/"],
        "Terminal ls output",
    )
    print("  ok - Terminal ls shows app.txt and docs/", flush=True)

    terminal_command(
        "clear",
        [b"Terminal refused> clear"],
        "Terminal refuses clear",
    )
    terminal_command(
        "gui",
        [b"Terminal refused> gui"],
        "Terminal refuses gui",
    )
    print("  ok - Terminal refuses clear and gui with messages inside the window", flush=True)

    after_path = session.workdir / "apps-terminal-after.ppm"
    session.screendump(after_path)
    _, _, after_rgb = read_ppm(after_path)
    require_palette(after_rgb, width, height, "desktop after Terminal commands")
    terminal_changed = count_changed_pixels(
        baseline_terminal, crop_rgb(after_rgb, width, *terminal_region)
    )
    if terminal_changed <= 100:
        raise TestFailure(
            f"Terminal screendump region changed by only {terminal_changed} pixels "
            "after running commands"
        )
    print(
        "  ok - screendump shows Terminal window content changed after commands",
        flush=True,
    )

    # Open Files from the top-bar button at (446, 30). It must list the file
    # that was created in the Terminal.
    start = len(serial)
    click_at(446, 30)
    serial = wait_step(
        start,
        [
            b"Desktop: opened Files (window 4)",
            b"Files: open dir / (",
            b"Files: item /docs folder",
            b"Files: item /app.txt file",
        ],
        "Files window and root listing",
    )
    time.sleep(0.8)
    print(
        "  ok - top-bar Files button opens Files and lists the file made in Terminal",
        flush=True,
    )

    files_region = (750, 196, 1200, 584)
    files_root_path = session.workdir / "apps-files-root.ppm"
    session.screendump(files_root_path)
    _, _, files_root_rgb = read_ppm(files_root_path)
    require_palette(files_root_rgb, width, height, "desktop with Terminal and Files")
    if not has_color(crop_rgb(files_root_rgb, width, 764, 250, 1190, 580), GUI_TEXT):
        raise TestFailure("Files window list area has no text-coloured pixels")
    files_root_region = crop_rgb(files_root_rgb, width, *files_region)
    print(
        "  ok - Files window draws readable text in its list on the desktop",
        flush=True,
    )

    # At root, row 0 is the docs folder (center y=261) and row 1 is app.txt.
    start = len(serial)
    click_at(850, 261)
    serial = wait_step(
        start,
        [
            b"Files: open dir /docs (",
            b"Files: item .. parent /",
            b"Files: item /docs/note.txt file 12",
        ],
        "Files opens /docs",
    )
    time.sleep(0.8)
    docs_path = session.workdir / "apps-files-docs.ppm"
    session.screendump(docs_path)
    _, _, docs_rgb = read_ppm(docs_path)
    require_palette(docs_rgb, width, height, "Files in /docs")
    docs_region = crop_rgb(docs_rgb, width, *files_region)
    if count_changed_pixels(files_root_region, docs_region) <= 50:
        raise TestFailure(
            "Files screendump did not change after clicking the docs folder"
        )
    print(
        "  ok - clicking the docs folder enters it and shows .. plus note.txt",
        flush=True,
    )

    # In /docs, row 0 is ".." and row 1 is note.txt (center y=283).
    start = len(serial)
    click_at(850, 283)
    serial = wait_step(
        start,
        [b"Files: open file /docs/note.txt (12 bytes)"],
        "Files opens note.txt",
    )
    time.sleep(0.8)
    view_path = session.workdir / "apps-files-view.ppm"
    session.screendump(view_path)
    _, _, view_rgb = read_ppm(view_path)
    require_palette(view_rgb, width, height, "Files viewer")
    view_region = crop_rgb(view_rgb, width, *files_region)
    if count_changed_pixels(docs_region, view_region) <= 50:
        raise TestFailure(
            "Files screendump did not change after clicking note.txt"
        )
    print(
        "  ok - clicking note.txt opens its text in the files viewer pane",
        flush=True,
    )

    try:
        screenshot8_path.unlink()
    except FileNotFoundError:
        pass
    write_png(screenshot8_path, width, height, view_rgb)
    if not screenshot8_path.is_file() or screenshot8_path.stat().st_size == 0:
        raise TestFailure(f"desktop 8 screenshot was not written: {screenshot8_path}")
    with open(screenshot8_path, "rb") as handle:
        signature = handle.read(8)
    if signature != b"\x89PNG\r\n\x1a\n":
        raise TestFailure(f"desktop 8 screenshot is not a PNG file: {screenshot8_path}")
    print(f"Desktop 8 screenshot saved to {screenshot8_path}", flush=True)
    print(f"  ok - desktop 8 screenshot saved as PNG at {screenshot8_path}", flush=True)

    # Esc returns to the text shell; the shell must work again.
    start = len(serial)
    session.send_key("esc")
    serial = wait_step(start, [GUI_EXIT, PROMPT], "return to the text shell after apps")
    print(
        "  ok - Esc leaves the desktop after using the apps and the shell prompt returns",
        flush=True,
    )

    start = len(serial)
    session.type_command("echo apps returned")
    serial = wait_step(start, [PROMPT], "echo after apps output and prompt")
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if reply.count(b"apps returned") < 2:
        raise TestFailure(
            "echo after apps: expected the keyboard echo and printed output twice:\n"
            + tail_text(region)
        )
    session._check_fatal(session.serial())
    print(
        "  ok - echo works in the text shell after leaving the desktop apps",
        flush=True,
    )


def run_editor_checks(session: QemuSession, timeout: float, screenshot9_path: Path) -> None:
    """Open a file from Files with Edit, edit it, save, and check discard prompts."""

    def wait_step(start: int, needles: list[bytes], label: str) -> bytes:
        return session.wait_for(needles, start=start, timeout=timeout, label=label)

    # Track the pointer so relative HMP mouse moves land on the right pixels.
    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        if dx or dy:
            session.send_monitor(f"mouse_move {dx} {dy}")
            pointer[0] += dx
            pointer[1] += dy
        else:
            # A small move away and back wakes the pointer path before the click.
            session.send_monitor("mouse_move -2 0")
            session.send_monitor("mouse_move 2 0")
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    serial = wait_step(
        0,
        [
            b"[ OK ] Filesystem: data disk has no valid image (Bad magic), starting empty",
            b"Aegis shell ready.",
            PROMPT,
        ],
        "boot for the editor session",
    )
    print("  ok - editor session boots to the shell with a fresh data disk", flush=True)

    start = len(serial)
    session.type_command("mkdir /docs")
    serial = wait_step(start, [b"Created folder /docs", PROMPT], "mkdir /docs for editor")
    start = len(serial)
    session.type_command("write /docs/note.txt start text")
    serial = wait_step(
        start,
        [b"Wrote 10 bytes to /docs/note.txt", PROMPT],
        "write /docs/note.txt for editor",
    )
    print(
        "  ok - shell creates /docs and /docs/note.txt (10 bytes) before the desktop",
        flush=True,
    )

    start = len(serial)
    session.type_command("gui")
    serial = wait_step(start, [GUI_ENTER], "desktop mode entry for editor")
    time.sleep(1.0)
    print("  ok - gui command enters desktop mode for the editor session", flush=True)

    # Open Files from the top-bar button at (446, 30); the root holds one folder.
    start = len(serial)
    click_at(446, 30)
    serial = wait_step(
        start,
        [
            b"Desktop: opened Files (window 3)",
            b"Files: open dir / (1 entries)",
            b"Files: item /docs folder 0",
        ],
        "Files window and root listing for editor",
    )
    time.sleep(0.8)
    print(
        "  ok - Files opens from the top bar and lists the docs folder",
        flush=True,
    )

    # Root row 0 is docs (center y=261).
    start = len(serial)
    click_at(850, 261)
    serial = wait_step(
        start,
        [
            b"Files: open dir /docs (",
            b"Files: item /docs/note.txt file 10",
        ],
        "Files opens /docs for editor",
    )
    time.sleep(0.8)
    print("  ok - clicking docs enters /docs and lists note.txt (10 bytes)", flush=True)

    # /docs row 1 is note.txt (center y=283); open the viewer, then click Edit.
    start = len(serial)
    click_at(850, 283)
    serial = wait_step(
        start,
        [b"Files: open file /docs/note.txt (10 bytes)"],
        "Files opens note.txt for editor",
    )
    time.sleep(0.8)

    start = len(serial)
    click_at(1076, 204)
    serial = wait_step(
        start,
        [
            b"Desktop: opened Edit (window 4)",
            b"Files: edit /docs/note.txt",
            b"Editor: opened /docs/note.txt (10 bytes)",
        ],
        "Edit button opens note.txt in the editor",
    )
    time.sleep(1.0)
    print(
        "  ok - Files Edit button opens /docs/note.txt (10 bytes) in the Edit window",
        flush=True,
    )

    # Edit window rect (100, 80, 640, 500); body starts at y=124.
    editor_region = (110, 134, 730, 570)
    baseline_path = session.workdir / "editor-baseline.ppm"
    session.screendump(baseline_path)
    width, height, baseline_rgb = read_ppm(baseline_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"editor desktop screendump is {width}x{height}, expected 1280x720")
    baseline_editor = crop_rgb(baseline_rgb, width, *editor_region)
    if not has_color(baseline_editor, GUI_TEXT):
        raise TestFailure("Edit window body has no text-coloured pixels")
    print(
        "  ok - Edit window opens beside Files with the file text in its body",
        flush=True,
    )

    # The cursor starts at the end of the opened file. Type two lines and save.
    session.type_text(" edited")
    session.send_key("ret")
    session.type_text("line two")
    start = len(serial)
    session.send_key("ctrl-s")
    serial = wait_step(
        start,
        [b"Editor: saved /docs/note.txt (26 bytes)"],
        "editor saves 26 bytes with Ctrl+S",
    )
    time.sleep(0.8)
    print(
        "  ok - typing two lines and pressing Ctrl+S saves 26 bytes to /docs/note.txt",
        flush=True,
    )

    saved_path = session.workdir / "editor-saved.ppm"
    session.screendump(saved_path)
    _, _, saved_rgb = read_ppm(saved_path)
    saved_region = crop_rgb(saved_rgb, width, *editor_region)
    editor_changed = count_changed_pixels(baseline_editor, saved_region)
    if editor_changed <= 80:
        raise TestFailure(
            f"Edit window body changed by only {editor_changed} pixels after typing and saving"
        )
    print(
        "  ok - screendump shows the Edit window content changed after typing and saving",
        flush=True,
    )

    try:
        screenshot9_path.unlink()
    except FileNotFoundError:
        pass
    write_png(screenshot9_path, width, height, saved_rgb)
    if not screenshot9_path.is_file() or screenshot9_path.stat().st_size == 0:
        raise TestFailure(f"desktop 9 screenshot was not written: {screenshot9_path}")
    with open(screenshot9_path, "rb") as handle:
        signature = handle.read(8)
    if signature != b"\x89PNG\r\n\x1a\n":
        raise TestFailure(f"desktop 9 screenshot is not a PNG file: {screenshot9_path}")
    print(f"Desktop 9 screenshot saved to {screenshot9_path}", flush=True)
    print(f"  ok - desktop 9 screenshot saved as PNG at {screenshot9_path}", flush=True)

    # The editor is saved, so the close button closes it with no prompt.
    start = len(serial)
    click_at(718, 102)
    serial = wait_step(start, [b"Editor: closed /docs/note.txt"], "saved editor closes")
    time.sleep(0.6)
    closed_path = session.workdir / "editor-closed.ppm"
    session.screendump(closed_path)
    _, _, closed_rgb = read_ppm(closed_path)
    closed_region = crop_rgb(closed_rgb, width, *editor_region)
    if count_changed_pixels(saved_region, closed_region) <= 200:
        raise TestFailure("Edit window pixels did not go away after closing the saved editor")
    print(
        "  ok - closing a saved editor closes the window with no prompt",
        flush=True,
    )

    # Files viewer is still open. Open the file again and make an unsaved change.
    start = len(serial)
    click_at(1076, 204)
    serial = wait_step(
        start,
        [
            b"Desktop: opened Edit (window 5)",
            b"Editor: opened /docs/note.txt (26 bytes)",
        ],
        "Edit reopens note.txt from Files",
    )
    time.sleep(0.8)
    session.type_text(" more")
    time.sleep(0.3)
    print("  ok - Files Edit button reopens the saved 26-byte file in a new Edit window", flush=True)

    start = len(serial)
    click_at(718, 102)
    serial = wait_step(
        start,
        [b"Editor: unsaved changes prompt"],
        "unsaved editor close prompts",
    )
    prompt_at = len(serial)
    time.sleep(0.5)
    print(
        "  ok - closing the editor with unsaved changes shows the discard prompt",
        flush=True,
    )

    # Esc cancels the prompt instead of leaving the desktop.
    session.send_key("esc")
    serial = wait_step(
        prompt_at,
        [b"Editor: discard cancelled"],
        "Esc cancels the discard prompt",
    )
    time.sleep(0.5)
    if GUI_EXIT in serial[prompt_at:]:
        raise TestFailure("Esc on the discard prompt left the desktop instead of cancelling")
    kept_path = session.workdir / "editor-kept.ppm"
    session.screendump(kept_path)
    _, _, kept_rgb = read_ppm(kept_path)
    kept_region = crop_rgb(kept_rgb, width, *editor_region)
    if not has_color(kept_region, GUI_TEXT):
        raise TestFailure("Edit window body has no text after cancelling the discard prompt")
    print(
        "  ok - Esc cancels the discard prompt, the desktop stays open and the editor keeps its text",
        flush=True,
    )

    # The unsaved text is still in the buffer, so a save now writes 31 bytes.
    start = len(serial)
    session.send_key("ctrl-s")
    serial = wait_step(
        start,
        [b"Editor: saved /docs/note.txt (31 bytes)"],
        "editor saves 31 bytes after cancel",
    )
    time.sleep(0.6)
    print(
        "  ok - Ctrl+S after Cancel saves 31 bytes, proving the unsaved change was kept",
        flush=True,
    )

    start = len(serial)
    click_at(718, 102)
    serial = wait_step(start, [b"Editor: closed /docs/note.txt"], "saved editor closes again")
    time.sleep(0.5)
    print("  ok - closing the saved editor after Cancel closes it with no prompt", flush=True)

    # Esc (with no prompt open) returns to the text shell; cat shows the edit.
    start = len(serial)
    session.send_key("esc")
    serial = wait_step(start, [GUI_EXIT, PROMPT], "return to the text shell after editor")
    print(
        "  ok - Esc leaves the desktop after the editor and the shell prompt returns",
        flush=True,
    )

    start = len(serial)
    session.type_command("cat /docs/note.txt")
    serial = wait_step(
        start,
        [PROMPT],
        "cat /docs/note.txt after editor",
    )
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    for expected in (b"start text edited", b"line two more"):
        if expected not in reply:
            raise TestFailure(
                f"cat /docs/note.txt after editor is missing {expected.decode()!r}:\n"
                + tail_text(region)
            )
    print(
        "  ok - cat in the text shell shows the saved text 'start text edited' and 'line two more'",
        flush=True,
    )

    start = len(serial)
    session.type_command("echo editor returned")
    serial = wait_step(start, [PROMPT], "echo after editor output and prompt")
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    reply = region[:prompt_at] if prompt_at >= 0 else region
    if reply.count(b"editor returned") < 2:
        raise TestFailure(
            "echo after editor: expected the keyboard echo and printed output twice:\n"
            + tail_text(region)
        )
    session._check_fatal(session.serial())
    print(
        "  ok - echo works in the text shell after leaving the desktop editor",
        flush=True,
    )


def finish_shell_command(
    session: QemuSession,
    start: int,
    timeout: float,
    label: str,
    extra: list[bytes] | None = None,
) -> bytes:
    """Wait for a shell prompt and check that `extra` appears before it."""
    needles = [PROMPT] + (extra or [])
    serial = session.wait_for(
        needles, start=start, timeout=timeout, label=f"{label} output and prompt"
    )
    region = serial[start:]
    prompt_at = region.rfind(PROMPT)
    if prompt_at < 0:
        raise TestFailure(f"{label}: shell prompt did not reappear")
    reply = region[:prompt_at]
    for needle in extra or []:
        if needle not in reply:
            raise TestFailure(
                f"{label}: expected {needle!r} in the reply, got:\n{tail_text(region)}"
            )
    return serial


def run_command(
    session: QemuSession,
    timeout: float,
    command: str,
    needles: list[bytes],
    label: str,
) -> bytes:
    """Type one shell command and wait for its prompt and expected output."""
    start = len(session.serial())
    session.type_command(command)
    return finish_shell_command(session, start, timeout, label, needles)


def enter_hidden(
    session: QemuSession,
    start: int,
    prompt: bytes,
    text: str,
    timeout: float,
    label: str,
) -> tuple[bytes, int]:
    """Wait for a no-echo passphrase prompt, type `text` and press Enter.

    Returns the serial bytes seen before typing and the index of the prompt.
    Typed characters are never echoed, so they do not appear in serial.
    """
    serial = session.wait_for([prompt], start=start, timeout=timeout, label=label)
    at = serial.find(prompt, start)
    if at < 0:
        raise TestFailure(f"{label}: prompt {prompt!r} not found")
    session.type_text(text)
    session.send_key("ret")
    return serial, at


def check_encrypted_raw(
    raw: bytes,
    *,
    label: str,
    hidden_needles: list[bytes],
) -> None:
    """Check the raw on-disk image has the v2 magic/version and no hidden text."""
    if len(raw) < 512:
        raise TestFailure(f"{label}: data disk image is too short ({len(raw)} bytes)")
    if not raw.startswith(b"AEGISFS2"):
        raise TestFailure(
            f"{label}: data disk does not start with AEGISFS2: {raw[:8]!r}"
        )
    version = struct.unpack_from("<I", raw, 8)[0]
    if version != 2:
        raise TestFailure(f"{label}: format version is {version}, expected 2")
    for needle in hidden_needles:
        if needle in raw:
            raise TestFailure(
                f"{label}: raw disk image contains hidden text {needle!r}"
            )


def run_encryption_setup_checks(session: QemuSession, timeout: float) -> None:
    """Fresh disk: crypt reports blank, first sync sets a passphrase, writes v2."""
    crypto_timeout = max(timeout, 30.0)
    session.wait_for(
        [b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="encryption session boot",
    )
    print(
        "  ok - encryption session boots to the shell with a fresh data disk",
        flush=True,
    )

    run_command(
        session,
        timeout,
        "write /secret.txt top secret aegis plaintext marker",
        [b"Wrote 33 bytes to /secret.txt"],
        "write /secret.txt",
    )
    print(
        "  ok - write creates /secret.txt with 33 plaintext bytes before encryption",
        flush=True,
    )

    run_command(
        session,
        timeout,
        "crypt",
        [
            b"AegisFS encryption:",
            b"Format version: none (blank or unformatted data disk)",
            b"Encryption: none",
            b"Passphrase: not set",
        ],
        "crypt before sync",
    )
    print(
        "  ok - crypt reports an unencrypted blank data disk before the first sync",
        flush=True,
    )

    start = len(session.serial())
    session.type_command("sync")
    serial, at = enter_hidden(
        session,
        start,
        b"New data disk passphrase: ",
        "correct horse battery",
        crypto_timeout,
        "new passphrase prompt",
    )
    cursor = at + len(b"New data disk passphrase: ")
    serial, at = enter_hidden(
        session,
        cursor,
        b"Confirm passphrase: ",
        "correct horse battery",
        crypto_timeout,
        "confirm passphrase prompt",
    )
    cursor = at + len(b"Confirm passphrase: ")
    serial = session.wait_for(
        [b"Synced filesystem to data disk:", b"encrypted format v2", PROMPT],
        start=cursor,
        timeout=crypto_timeout,
        label="encrypted sync",
    )
    if b"correct horse battery" in serial[start:]:
        raise TestFailure("sync: the typed passphrase was echoed to the serial log")
    print(
        "  ok - first sync prompts for a new passphrase and its confirmation",
        flush=True,
    )
    print("  ok - sync writes an encrypted format v2 image", flush=True)
    print("  ok - the typed passphrase is not echoed to the serial log", flush=True)

    run_command(
        session,
        timeout,
        "crypt",
        [
            b"Format version: 2",
            b"ChaCha20-Poly1305",
            b"PBKDF2-HMAC-SHA256",
            b"Passphrase: set and unlocked",
        ],
        "crypt after sync",
    )
    print(
        "  ok - crypt reports format v2 with ChaCha20-Poly1305, PBKDF2-HMAC-SHA256 and an unlocked passphrase",
        flush=True,
    )

    run_command(
        session,
        timeout,
        "disk",
        [b"AegisFS encryption:", b"encrypted format v2", b"unlocked"],
        "disk after sync",
    )
    print(
        "  ok - disk reports the encrypted format v2 data disk as unlocked",
        flush=True,
    )


def run_encryption_unlock_checks(session: QemuSession, timeout: float) -> None:
    """Reboot: wrong passphrase rejected, right passphrase restores, passwd re-encrypts."""
    crypto_timeout = max(timeout, 30.0)
    boot = session.wait_for(
        [
            b"Filesystem: encrypted v2 image on data disk, passphrase required",
            b"Data disk passphrase: ",
        ],
        start=0,
        timeout=timeout,
        label="encrypted boot passphrase prompt",
    )
    if b"Aegis shell ready." in boot:
        raise TestFailure("boot: the shell started before the encrypted disk was unlocked")
    print(
        "  ok - boot asks for the data disk passphrase on screen and serial",
        flush=True,
    )

    serial, at = enter_hidden(
        session,
        0,
        b"Data disk passphrase: ",
        "wrong pass phrase",
        crypto_timeout,
        "wrong passphrase",
    )
    cursor = at + len(b"Data disk passphrase: ")
    wrong_message = b"Wrong passphrase or damaged image (attempt 1 of 3)."
    serial = session.wait_for(
        [wrong_message],
        start=cursor,
        timeout=crypto_timeout,
        label="wrong passphrase message",
    )
    cursor = serial.find(wrong_message, cursor) + len(wrong_message)
    print(
        "  ok - a wrong passphrase is rejected with a clear message and a new prompt",
        flush=True,
    )

    serial, at = enter_hidden(
        session,
        cursor,
        b"Data disk passphrase: ",
        "correct horse battery",
        crypto_timeout,
        "correct passphrase",
    )
    cursor = at + len(b"Data disk passphrase: ")
    session.wait_for(
        [
            b"Passphrase accepted.",
            b"[ OK ] Filesystem restored, 1 files from data disk",
            b"Aegis shell ready.",
            PROMPT,
        ],
        start=cursor,
        timeout=crypto_timeout,
        label="encrypted boot unlock",
    )
    print(
        "  ok - the right passphrase unlocks the disk and restores 1 file",
        flush=True,
    )

    serial = run_command(
        session,
        timeout,
        "cat /secret.txt",
        [b"top secret aegis plaintext marker"],
        "cat /secret.txt after unlock",
    )
    print(
        "  ok - cat reads the restored file after unlocking the encrypted disk",
        flush=True,
    )

    start = len(session.serial())
    session.type_command("passwd")
    serial, at = enter_hidden(
        session,
        start,
        b"Current passphrase: ",
        "correct horse battery",
        crypto_timeout,
        "passwd current passphrase",
    )
    cursor = at + len(b"Current passphrase: ")
    serial, at = enter_hidden(
        session,
        cursor,
        b"New passphrase: ",
        "new strong secret",
        crypto_timeout,
        "passwd new passphrase",
    )
    cursor = at + len(b"New passphrase: ")
    serial, at = enter_hidden(
        session,
        cursor,
        b"Confirm new passphrase: ",
        "new strong secret",
        crypto_timeout,
        "passwd confirm passphrase",
    )
    cursor = at + len(b"Confirm new passphrase: ")
    session.wait_for(
        [b"Passphrase changed; disk re-encrypted:", b"encrypted format v2", PROMPT],
        start=cursor,
        timeout=crypto_timeout,
        label="passwd result",
    )
    print(
        "  ok - passwd asks for the old passphrase and the new passphrase twice, then re-encrypts the disk",
        flush=True,
    )


def run_encryption_new_passphrase_checks(session: QemuSession, timeout: float) -> None:
    """Reboot: the old passphrase fails, the new passphrase restores the file."""
    crypto_timeout = max(timeout, 30.0)
    serial, at = enter_hidden(
        session,
        0,
        b"Data disk passphrase: ",
        "correct horse battery",
        crypto_timeout,
        "old passphrase after passwd",
    )
    cursor = at + len(b"Data disk passphrase: ")
    wrong_message = b"Wrong passphrase or damaged image (attempt 1 of 3)."
    serial = session.wait_for(
        [wrong_message],
        start=cursor,
        timeout=crypto_timeout,
        label="old passphrase rejected after passwd",
    )
    cursor = serial.find(wrong_message, cursor) + len(wrong_message)
    print(
        "  ok - after passwd the old passphrase is rejected",
        flush=True,
    )

    serial, at = enter_hidden(
        session,
        cursor,
        b"Data disk passphrase: ",
        "new strong secret",
        crypto_timeout,
        "new passphrase after passwd",
    )
    cursor = at + len(b"Data disk passphrase: ")
    session.wait_for(
        [
            b"Passphrase accepted.",
            b"[ OK ] Filesystem restored, 1 files from data disk",
            b"Aegis shell ready.",
            PROMPT,
        ],
        start=cursor,
        timeout=crypto_timeout,
        label="new passphrase unlock",
    )
    print(
        "  ok - the new passphrase unlocks the disk after passwd",
        flush=True,
    )
    run_command(
        session,
        timeout,
        "cat /secret.txt",
        [b"top secret aegis plaintext marker"],
        "cat after passwd reboot",
    )
    print(
        "  ok - cat reads the saved file after unlocking with the new passphrase",
        flush=True,
    )


def run_encryption_lockout_checks(session: QemuSession, timeout: float) -> None:
    """Three wrong passphrases lock the disk; format confirm and sync recover."""
    crypto_timeout = max(timeout, 30.0)
    cursor = 0
    for attempt, wrong in enumerate(
        ["bad guess one", "bad guess two", "bad guess three"], start=1
    ):
        serial, at = enter_hidden(
            session,
            cursor,
            b"Data disk passphrase: ",
            wrong,
            crypto_timeout,
            f"wrong passphrase attempt {attempt}",
        )
        cursor = at + len(b"Data disk passphrase: ")
        message = f"Wrong passphrase or damaged image (attempt {attempt} of 3).".encode()
        serial = session.wait_for(
            [message],
            start=cursor,
            timeout=crypto_timeout,
            label=f"wrong passphrase attempt {attempt} message",
        )
        cursor = serial.find(message, cursor) + len(message)
    session.wait_for(
        [b"Too many wrong passphrases.", b"Data disk locked", b"Aegis shell ready.", PROMPT],
        start=cursor,
        timeout=crypto_timeout,
        label="boot lockout",
    )
    print(
        "  ok - three wrong passphrases lock the data disk and boot continues with an empty filesystem",
        flush=True,
    )

    run_command(
        session, timeout, "cat /secret.txt", [b"Not found"], "cat after lockout"
    )
    print(
        "  ok - a locked boot starts with an empty in-memory filesystem",
        flush=True,
    )
    run_command(
        session,
        timeout,
        "sync",
        [b"sync: data disk is locked"],
        "sync while locked",
    )
    print("  ok - sync is refused while the data disk is locked", flush=True)
    run_command(
        session,
        timeout,
        "format confirm",
        [
            b"Formatted data disk:",
            b"in-memory filesystem is empty.",
            b"next sync will ask",
        ],
        "format confirm while locked",
    )
    print("  ok - format confirm wipes the locked data disk", flush=True)

    start = len(session.serial())
    session.type_command("sync")
    serial, at = enter_hidden(
        session,
        start,
        b"New data disk passphrase: ",
        "fresh start pass",
        crypto_timeout,
        "new passphrase after format",
    )
    cursor = at + len(b"New data disk passphrase: ")
    serial, at = enter_hidden(
        session,
        cursor,
        b"Confirm passphrase: ",
        "fresh start pass",
        crypto_timeout,
        "confirm passphrase after format",
    )
    cursor = at + len(b"Confirm passphrase: ")
    session.wait_for(
        [b"Synced filesystem to data disk:", b"encrypted format v2", PROMPT],
        start=cursor,
        timeout=crypto_timeout,
        label="sync after format",
    )
    print(
        "  ok - sync after format asks for a new passphrase and writes an encrypted format v2 image",
        flush=True,
    )
    run_command(
        session,
        timeout,
        "crypt",
        [b"Format version: 2", b"Passphrase: set and unlocked"],
        "crypt after format sync",
    )
    print(
        "  ok - crypt reports encrypted format v2 and unlocked after formatting",
        flush=True,
    )


def write_legacy_v1_disk(path: Path) -> None:
    """Create a 2 MiB data disk holding an unencrypted legacy v1 image."""
    create_data_disk(path)
    file_path = b"/legacy.txt"
    data = b"old v1 secret"
    body = bytearray()
    body += bytes((2, 0))  # KIND_FILE, reserved
    body += struct.pack("<H", len(file_path))
    body += struct.pack("<I", len(data))
    body += file_path
    body += data
    header = bytearray(64)
    header[0:8] = b"AEGISFS1"
    struct.pack_into("<I", header, 8, 1)  # version
    struct.pack_into("<I", header, 12, 64)  # header length
    struct.pack_into("<I", header, 16, 1)  # node count
    struct.pack_into("<I", header, 20, 64 + len(body))  # total bytes
    struct.pack_into("<I", header, 24, 0)  # reserved
    struct.pack_into("<I", header, 28, zlib.crc32(bytes(body)) & 0xFFFFFFFF)
    with open(path, "r+b") as handle:
        handle.seek(0)
        handle.write(bytes(header) + bytes(body))
        handle.flush()


def run_legacy_v1_checks(session: QemuSession, timeout: float) -> None:
    """Legacy v1 image loads with a notice and is encrypted on the next sync."""
    crypto_timeout = max(timeout, 30.0)
    session.wait_for(
        [
            b"[ OK ] Filesystem: legacy unencrypted v1 image loaded, 1 files (13 bytes); the next sync will encrypt it",
            b"Aegis shell ready.",
            PROMPT,
        ],
        start=0,
        timeout=timeout,
        label="legacy v1 boot",
    )
    print(
        "  ok - a legacy unencrypted v1 data disk loads with a clear boot notice",
        flush=True,
    )

    run_command(
        session,
        timeout,
        "cat /legacy.txt",
        [b"old v1 secret"],
        "cat legacy file",
    )
    print("  ok - cat reads the file from the legacy v1 image", flush=True)

    run_command(
        session,
        timeout,
        "crypt",
        [
            b"Format version: 1 (legacy, unencrypted)",
            b"Encryption: none (legacy v1 image)",
            b"Passphrase: not set",
        ],
        "crypt legacy",
    )
    print("  ok - crypt reports the legacy v1 image as unencrypted", flush=True)

    start = len(session.serial())
    session.type_command("sync")
    serial, at = enter_hidden(
        session,
        start,
        b"New data disk passphrase: ",
        "legacy pass phrase",
        crypto_timeout,
        "legacy new passphrase",
    )
    cursor = at + len(b"New data disk passphrase: ")
    serial, at = enter_hidden(
        session,
        cursor,
        b"Confirm passphrase: ",
        "legacy pass phrase",
        crypto_timeout,
        "legacy confirm passphrase",
    )
    cursor = at + len(b"Confirm passphrase: ")
    session.wait_for(
        [b"Synced filesystem to data disk:", b"encrypted format v2", PROMPT],
        start=cursor,
        timeout=crypto_timeout,
        label="legacy sync encrypted",
    )
    print(
        "  ok - the first sync after loading v1 asks for a passphrase and encrypts the disk as format v2",
        flush=True,
    )
    run_command(
        session,
        timeout,
        "crypt",
        [b"Format version: 2", b"Passphrase: set and unlocked"],
        "crypt after legacy sync",
    )
    print(
        "  ok - crypt reports encrypted format v2 after migrating the legacy disk",
        flush=True,
    )


def create_data_disk(path: Path, size: int = 2 * 1024 * 1024) -> None:
    """Create a zero-filled data disk image of `size` bytes."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "wb") as handle:
        handle.truncate(size)


class HostNetServers:
    """Local host-side UDP echo, DNS and HTTP servers for the network test.

    QEMU user networking maps guest traffic to 10.0.2.2 to the host loopback,
    so the guest reaches these servers on 127.0.0.1 at ephemeral ports.
    """

    def __init__(self) -> None:
        self.stop_event = threading.Event()
        self.udp_received: list[bytes] = []
        self.dns_names: list[str] = []
        self.http_requests: list[bytes] = []
        self.udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp_socket.bind(("127.0.0.1", 0))
        self.udp_socket.settimeout(0.2)
        self.udp_port = self.udp_socket.getsockname()[1]
        self.dns_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.dns_socket.bind(("127.0.0.1", 0))
        self.dns_socket.settimeout(0.2)
        self.dns_port = self.dns_socket.getsockname()[1]
        self.http_socket = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.http_socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.http_socket.bind(("127.0.0.1", 0))
        self.http_socket.listen(8)
        self.http_socket.settimeout(0.2)
        self.http_port = self.http_socket.getsockname()[1]
        self._threads: list[threading.Thread] = []

    def start(self) -> None:
        for target, name in (
            (self._udp_loop, "aegis-host-udp"),
            (self._dns_loop, "aegis-host-dns"),
            (self._http_loop, "aegis-host-http"),
        ):
            thread = threading.Thread(target=target, name=name, daemon=True)
            thread.start()
            self._threads.append(thread)

    def stop(self) -> None:
        self.stop_event.set()
        for sock in (self.udp_socket, self.dns_socket, self.http_socket):
            try:
                sock.close()
            except OSError:
                pass
        for thread in self._threads:
            thread.join(timeout=1.0)
        self._threads.clear()

    def _udp_loop(self) -> None:
        while not self.stop_event.is_set():
            try:
                data, address = self.udp_socket.recvfrom(2048)
            except socket.timeout:
                continue
            except OSError:
                break
            self.udp_received.append(data)
            try:
                self.udp_socket.sendto(data, address)
            except OSError:
                break

    @staticmethod
    def _decode_qname(data: bytes) -> tuple[str, int]:
        labels: list[str] = []
        position = 12
        while position < len(data) and data[position] != 0:
            length = data[position]
            position += 1
            if length & 0xC0:
                break
            labels.append(data[position : position + length].decode("ascii", errors="replace"))
            position += length
        return ".".join(labels), position + 1 + 4

    def _dns_loop(self) -> None:
        while not self.stop_event.is_set():
            try:
                data, address = self.dns_socket.recvfrom(2048)
            except socket.timeout:
                continue
            except OSError:
                break
            if len(data) < 12:
                continue
            try:
                name, question_end = self._decode_qname(data)
            except (IndexError, ValueError):
                continue
            if question_end > len(data):
                continue
            self.dns_names.append(name)
            question = data[12:question_end]
            answer = b""
            if name.lower() == "aegis.test":
                answer = (
                    b"\xc0\x0c"
                    + struct.pack(">HHIH", 1, 1, 60, 4)
                    + bytes([10, 0, 2, 2])
                )
            header = data[:2] + struct.pack(
                ">HHHHH", 0x8180, 1, 1 if answer else 0, 0, 0
            )
            try:
                self.dns_socket.sendto(header + question + answer, address)
            except OSError:
                break

    def _http_loop(self) -> None:
        while not self.stop_event.is_set():
            try:
                client, _address = self.http_socket.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            try:
                client.settimeout(1.0)
                request = b""
                while b"\r\n\r\n" not in request and len(request) < 8192:
                    chunk = client.recv(2048)
                    if not chunk:
                        break
                    request += chunk
                first_line = request.split(b"\r\n", 1)[0]
                self.http_requests.append(first_line)
                if b"/big" in first_line:
                    body = b"B" * 5000
                else:
                    body = b"AEGIS_HTTP_OK hello from host server\n"
                response = (
                    b"HTTP/1.0 200 OK\r\n"
                    b"Content-Type: text/plain\r\n"
                    + b"Content-Length: "
                    + str(len(body)).encode("ascii")
                    + b"\r\nConnection: close\r\n\r\n"
                    + body
                )
                client.sendall(response)
            except OSError:
                pass
            finally:
                try:
                    client.close()
                except OSError:
                    pass


def run_network_checks(
    session: QemuSession,
    timeout: float,
    screenshot11_path: Path,
    servers: HostNetServers,
) -> None:
    """Milestone 11: privacy defaults, e1000, ping, ARP, DNS, UDP and HTTP."""
    net_timeout = max(timeout, 20.0)
    session.wait_for(
        [
            b"Aegis shell ready.",
            PROMPT,
            b"[ OK ] Network: Intel e1000 (82540EM) at PCI",
        ],
        start=0,
        timeout=timeout,
        label="network session boot",
    )
    print(
        "  ok - network session boots with the Intel e1000 NIC and reaches the shell",
        flush=True,
    )

    start = len(session.serial())
    session.type_command("help")
    serial = finish_shell_command(session, start, timeout, "help (network)", [b"Commands:"])
    region = serial[start:]
    for word in ("net", "ping", "dns", "arp", "udp", "http"):
        if not line_has_word(region, word):
            raise TestFailure(f"help: missing command listing line for {word!r}")
    print("  ok - help lists net, ping, dns, arp, udp and http", flush=True)

    # Networking is OFF at boot: status shows device, MAC, config, link, zero
    # counters, and no host server saw any traffic.
    start = len(session.serial())
    session.type_command("net")
    serial = finish_shell_command(
        session,
        start,
        timeout,
        "net at boot",
        [
            b"Network: off",
            b"Device: Intel e1000 (82540EM), PCI",
            b"MAC: ",
            b"IP: 10.0.2.15/24",
            b"Gateway: 10.0.2.2",
            b"DNS: 10.0.2.3",
            b"Link: up",
            b"Packets: sent 0, received 0, dropped 0",
        ],
    )
    region = serial[start:]
    if not re.search(
        rb"MAC: [0-9a-f]{2}(?::[0-9a-f]{2}){5} \(random, locally administered\)",
        region,
    ):
        raise TestFailure("net at boot: MAC line is missing a random locally administered MAC")
    if servers.udp_received or servers.dns_names or servers.http_requests:
        raise TestFailure("networking sent traffic before net on")
    print(
        "  ok - networking is off at boot with link up, a random local MAC and zero packets sent or received",
        flush=True,
    )

    run_command(
        session, timeout, "ping 10.0.2.2",
        [b"ping: networking is off; run 'net on' first"], "ping while off",
    )
    run_command(
        session, timeout, "dns aegis.test",
        [b"dns: networking is off; run 'net on' first"], "dns while off",
    )
    run_command(
        session, net_timeout, f"udp 10.0.2.2 {servers.udp_port} hello-udp-aegis",
        [b"udp: networking is off; run 'net on' first"], "udp while off",
    )
    run_command(
        session, net_timeout, f"http 10.0.2.2 {servers.http_port} /hello",
        [b"http: networking is off; run 'net on' first"], "http while off",
    )
    if servers.udp_received or servers.dns_names or servers.http_requests:
        raise TestFailure("networking sent traffic while off")
    print(
        "  ok - ping, dns, udp and http refuse to send while networking is off",
        flush=True,
    )

    run_command(session, timeout, "net on", [b"Networking on."], "net on")
    start = len(session.serial())
    session.type_command("net status")
    serial = finish_shell_command(
        session,
        start,
        timeout,
        "net status on",
        [
            b"Network: on",
            b"Device: Intel e1000 (82540EM), PCI",
            b"MAC: ",
            b"Link: up",
            b"Packets: sent 0, received 0, dropped 0",
        ],
    )
    region = serial[start:]
    if not re.search(
        rb"MAC: [0-9a-f]{2}(?::[0-9a-f]{2}){5} \(random, locally administered\)",
        region,
    ):
        raise TestFailure("net status: MAC line is missing a random locally administered MAC")
    if servers.udp_received or servers.dns_names or servers.http_requests:
        raise TestFailure("net on transmitted traffic by itself")
    print(
        "  ok - net on enables the stack with link up and the MAC, and sends nothing by itself",
        flush=True,
    )

    start = len(session.serial())
    session.type_command("ping 10.0.2.2")
    serial = finish_shell_command(
        session,
        start,
        net_timeout,
        "ping 10.0.2.2",
        [b"Reply from 10.0.2.2:", b"Ping statistics: 4 sent, 4 received, 0% loss"],
    )
    region = serial[start:]
    reply = region[: region.rfind(PROMPT)]
    if reply.count(b"Reply from 10.0.2.2:") != 4:
        raise TestFailure("ping: expected 4 replies from 10.0.2.2")
    if b"time=" not in reply or b"TTL=" not in reply:
        raise TestFailure("ping: reply is missing round trip time or TTL")
    print(
        "  ok - ping gets 4 ICMP echo replies from 10.0.2.2 with round trip time and stops",
        flush=True,
    )

    start = len(session.serial())
    session.type_command("arp")
    serial = finish_shell_command(
        session, start, timeout, "arp", [b"ARP table (", b"10.0.2.2"]
    )
    region = serial[start:]
    if not re.search(rb"10\.0\.2\.2\s+[0-9a-f]{2}(?::[0-9a-f]{2}){5}", region):
        raise TestFailure("arp: no MAC entry for 10.0.2.2")
    print("  ok - arp shows the gateway 10.0.2.2 with its MAC address", flush=True)

    dns_port = servers.dns_port
    run_command(
        session,
        timeout,
        f"net config 10.0.2.15 24 10.0.2.2 10.0.2.2:{dns_port}",
        [
            f"Network config set: IP 10.0.2.15/24, gateway 10.0.2.2, DNS 10.0.2.2:{dns_port}".encode()
        ],
        "net config",
    )
    run_command(
        session, net_timeout, "dns aegis.test",
        [b"DNS aegis.test -> 10.0.2.2"], "dns lookup",
    )
    if "aegis.test" not in servers.dns_names:
        raise TestFailure("dns: the host-side DNS responder did not receive the query")
    print(
        "  ok - net config sets IP, prefix, gateway and DNS; dns resolves aegis.test from the host-side responder",
        flush=True,
    )
    run_command(
        session, net_timeout, "dns missing.test",
        [b"dns: no A record for missing.test"], "dns missing",
    )
    print("  ok - dns reports a clear error when the name has no A record", flush=True)

    udp_port = servers.udp_port
    run_command(
        session,
        net_timeout,
        f"udp 10.0.2.2 {udp_port} hello-udp-aegis",
        [f"UDP reply from 10.0.2.2:{udp_port}: hello-udp-aegis".encode()],
        "udp echo",
    )
    if b"hello-udp-aegis" not in servers.udp_received:
        raise TestFailure("udp: the host-side echo server did not receive the datagram")
    print(
        "  ok - udp sends a datagram to 10.0.2.2 and shows the echo reply",
        flush=True,
    )

    http_port = servers.http_port
    start = len(session.serial())
    session.type_command(f"http 10.0.2.2 {http_port} /hello")
    serial = finish_shell_command(
        session,
        start,
        net_timeout,
        "http ip",
        [
            f"HTTP response from 10.0.2.2:{http_port}".encode(),
            b"AEGIS_HTTP_OK hello from host server",
        ],
    )
    if b"GET /hello HTTP/1.0" not in b"\n".join(servers.http_requests):
        raise TestFailure("http: the host-side HTTP server did not receive GET /hello")
    print(
        "  ok - http fetches a page over TCP from the host-side HTTP server and shows the reply text",
        flush=True,
    )

    run_command(session, timeout, "mkdir /net", [b"Created folder /net"], "mkdir /net")
    start = len(session.serial())
    session.type_command(f"http aegis.test {http_port} /hello save /net/hello.txt")
    serial = finish_shell_command(
        session,
        start,
        net_timeout,
        "http host save",
        [
            f"HTTP response from aegis.test:{http_port}".encode(),
            b"saved to /net/hello.txt (in memory until sync).",
        ],
    )
    run_command(
        session, timeout, "cat /net/hello.txt",
        [b"AEGIS_HTTP_OK hello from host server"], "cat saved http",
    )
    print(
        "  ok - http resolves a host name with DNS and saves the response to /net/hello.txt in memory",
        flush=True,
    )

    start = len(session.serial())
    session.type_command(f"http 10.0.2.2 {http_port} /big")
    serial = finish_shell_command(
        session,
        start,
        net_timeout,
        "http cap",
        [b"HTTP response truncated at 4096 bytes (size cap).", b"(4096 bytes)"],
    )
    print(
        "  ok - http stops at the 4096-byte size cap and says the response was truncated",
        flush=True,
    )

    run_command(
        session,
        timeout,
        "net config 10.0.2.15 24 10.0.2.2 10.0.2.3",
        [b"Network config set: IP 10.0.2.15/24, gateway 10.0.2.2, DNS 10.0.2.3"],
        "restore net config",
    )
    run_command(session, timeout, "clear", [], "clear before net status")
    start = len(session.serial())
    session.type_command("net status")
    serial = finish_shell_command(
        session,
        start,
        timeout,
        "net status on with counters",
        [b"Network: on", b"DNS: 10.0.2.3", b"Link: up"],
    )
    region = serial[start:]
    reply = region[: region.rfind(PROMPT)]
    match = re.search(rb"Packets: sent (\d+), received (\d+), dropped (\d+)", reply)
    if not match or int(match.group(1)) == 0 or int(match.group(2)) == 0:
        raise TestFailure("net status: counters did not increase after traffic")
    sent_before = int(match.group(1))
    recv_before = int(match.group(2))
    print(
        f"  ok - net status after traffic shows packets sent {sent_before}, received {recv_before}",
        flush=True,
    )

    # Screenshot of the console with net status while networking is on.
    try:
        screenshot11_path.unlink()
    except FileNotFoundError:
        pass
    ppm_path = screenshot11_path.with_suffix(".ppm")
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    write_png(screenshot11_path, width, height, rgb)
    try:
        ppm_path.unlink()
    except FileNotFoundError:
        pass
    png_data = screenshot11_path.read_bytes() if screenshot11_path.is_file() else b""
    if len(png_data) < 8 or png_data[:8] != b"\x89PNG\r\n\x1a\n":
        raise TestFailure(f"net screenshot was not written as a PNG: {screenshot11_path}")
    print(f"Net screenshot saved to {screenshot11_path}", flush=True)
    print(
        f"  ok - net status while networking is on saved as PNG at {screenshot11_path}",
        flush=True,
    )

    # net off stops all traffic and clears pending state (ARP cache, requests).
    run_command(
        session, timeout, "net off",
        [b"Networking off. Pending state cleared."], "net off",
    )
    udp_count = len(servers.udp_received)
    dns_count = len(servers.dns_names)
    http_count = len(servers.http_requests)
    run_command(
        session, timeout, "ping 10.0.2.2",
        [b"ping: networking is off; run 'net on' first"], "ping after net off",
    )
    run_command(
        session, net_timeout, f"udp 10.0.2.2 {servers.udp_port} hello again",
        [b"udp: networking is off; run 'net on' first"], "udp after net off",
    )
    run_command(session, timeout, "arp", [b"ARP table is empty."], "arp after net off")
    start = len(session.serial())
    session.type_command("net status")
    serial = finish_shell_command(
        session, start, timeout, "net status off", [b"Network: off", b"Link: up"]
    )
    region = serial[start:]
    reply = region[: region.rfind(PROMPT)]
    match = re.search(rb"Packets: sent (\d+), received (\d+), dropped (\d+)", reply)
    if not match:
        raise TestFailure("net status after net off: missing packet counter line")
    if (int(match.group(1)), int(match.group(2))) != (sent_before, recv_before):
        raise TestFailure(
            "net off: packet counters changed while networking was off (traffic was not stopped)"
        )
    if (
        len(servers.udp_received),
        len(servers.dns_names),
        len(servers.http_requests),
    ) != (udp_count, dns_count, http_count):
        raise TestFailure("net off: a host-side server received traffic after net off")
    print(
        "  ok - net off stops all traffic, clears pending state and leaves the packet counters unchanged",
        flush=True,
    )


USER_PROGRAM_NAMES = ("hello", "args", "cat", "wc", "spin", "badptr", "divzero")


def build_user_programs(env: dict[str, str]) -> Path:
    """Build the milestone 12 ELF user programs offline into build/user/."""
    script = ROOT / "scripts" / "build_user.sh"
    if not script.is_file():
        raise TestFailure(f"user program build script is missing: {script}")
    try:
        result = subprocess.run(
            [str(script)],
            cwd=ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=300,
        )
    except subprocess.TimeoutExpired as exc:
        raise TestFailure(
            "scripts/build_user.sh timed out\n" + tail_text(exc.output or b"")
        ) from None
    except OSError as exc:
        raise TestFailure(f"could not run scripts/build_user.sh: {exc}") from None
    if result.returncode != 0:
        raise TestFailure(
            f"scripts/build_user.sh failed (exit {result.returncode})\n"
            + tail_text(result.stdout or b"")
        )
    user_dir = ROOT / "build" / "user"
    for name in USER_PROGRAM_NAMES:
        elf = user_dir / f"{name}.elf"
        if not elf.is_file() or elf.stat().st_size == 0:
            raise TestFailure(f"user program ELF was not built: {elf}")
    print(f"User:   {user_dir} ({len(USER_PROGRAM_NAMES)} ELF programs)", flush=True)
    return user_dir


def run_user_program_checks(session: QemuSession, timeout: float) -> None:
    """Milestone 12: upload ELF programs with `put` and run several at once."""

    def reply_of(start: int, serial: bytes) -> bytes:
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        return region[:prompt_at] if prompt_at >= 0 else region

    def command(text: str, needles: list[bytes], label: str, wait: float | None = None) -> tuple[int, bytes, bytes]:
        start = len(session.serial())
        session.type_command(text)
        serial = finish_shell_command(
            session, start, wait if wait is not None else timeout, label, needles
        )
        return start, serial, reply_of(start, serial)

    serial = session.wait_for(
        [b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="user program session boot",
    )
    print("  ok - user program session boots to the shell with a fresh data disk", flush=True)

    # help lists the new commands.
    help_list = (
        "help", "clear", "about", "mem", "heap", "vmm", "tasks", "ticks", "echo",
        "ls", "cat", "write", "run", "ps", "kill", "put", "privacy", "version",
    )
    start, serial, reply = command("help", [b"Commands:"], "help with user program commands")
    for word in help_list:
        if not line_has_word(reply, word):
            raise TestFailure(f"help: missing command {word!r}:\n" + tail_text(reply))
    print("  ok - help lists ps, kill, put and the previous commands", flush=True)

    # Upload the built ELF programs from fw_cfg into the in-memory filesystem.
    command("mkdir /bin", [b"Created folder /bin"], "mkdir /bin")
    for name in USER_PROGRAM_NAMES:
        path = f"/bin/{name}"
        command(
            f"put {path}",
            [f"Put {path}:".encode(), b"from fw_cfg", b"bytes"],
            f"put {path} from fw_cfg",
        )
    print("  ok - put uploads the built ELF programs from fw_cfg into /bin", flush=True)

    _, _, _ = command(
        "write /elf.txt ELF cat reads this file.",
        [b"Wrote 24 bytes to /elf.txt"],
        "write /elf.txt",
    )
    print("  ok - the test file /elf.txt is created in the in-memory filesystem", flush=True)

    # Memory baseline after uploads: free frames and heap bytes must return here.
    _, _, reply = command("mem", [b"free frames of"], "mem baseline")
    match = re.search(rb"(\d+) free frames of (\d+) tracked", reply)
    if not match:
        raise TestFailure("mem baseline: could not parse free frames:\n" + tail_text(reply))
    baseline_free_frames = int(match.group(1))
    _, _, reply = command("heap", [b"Kernel heap:"], "heap baseline")
    match = re.search(rb"Used: (\d+) bytes, free: (\d+) bytes, total: (\d+) bytes", reply)
    if not match:
        raise TestFailure("heap baseline: could not parse used bytes:\n" + tail_text(reply))
    baseline_heap_used = int(match.group(1))

    # hello
    start, serial, reply = command(
        "run /bin/hello",
        [
            b"Hello from Aegis user program!",
            b"User program 'hello' exited with code 0",
        ],
        "run /bin/hello",
    )
    print("  ok - run /bin/hello loads the ELF from AegisFS, prints and exits 0", flush=True)

    # args
    start, serial, reply = command(
        "run /bin/args one two",
        [
            b"argc = 3",
            b"arg[0] = /bin/args",
            b"arg[1] = one",
            b"arg[2] = two",
            b"User program 'args' exited with code 0",
        ],
        "run /bin/args one two",
    )
    print("  ok - run /bin/args passes argv with the program path and arguments", flush=True)

    # cat through file syscalls
    start, serial, reply = command(
        "run /bin/cat /elf.txt",
        [b"ELF cat reads this file", b"User program 'cat' exited with code 0"],
        "run /bin/cat /elf.txt",
    )
    print("  ok - run /bin/cat reads /elf.txt with open/read/write/close syscalls", flush=True)

    # wc
    start, serial, reply = command(
        "run /bin/wc /elf.txt",
        [b"User program 'wc' exited with code 0"],
        "run /bin/wc /elf.txt",
    )
    if not re.search(rb"^0 5 24 /elf\.txt\s*$", reply, re.MULTILINE):
        raise TestFailure("run /bin/wc: expected '0 5 24 /elf.txt' in:\n" + tail_text(reply))
    print("  ok - run /bin/wc counts lines, 5 words and 24 bytes", flush=True)

    # cat error path
    start, serial, reply = command(
        "run /bin/cat /missing",
        [b"cat: cannot open /missing", b"User program 'cat' exited with code 1"],
        "run /bin/cat /missing",
    )
    print("  ok - run /bin/cat reports a clear error and exit code 1 for a missing file", flush=True)

    # Two background spin programs run at the same time; the shell still answers.
    start, serial, reply = command(
        "run /bin/spin &",
        [b"Started 'spin' in the background (pid"],
        "start first spin in the background",
    )
    match = re.search(rb"Started 'spin' in the background \(pid (\d+)\)", reply)
    if not match:
        raise TestFailure("first spin: missing pid line:\n" + tail_text(reply))
    pid1 = int(match.group(1))

    start, serial, reply = command(
        "run /bin/spin &",
        [b"Started 'spin' in the background (pid"],
        "start second spin in the background",
    )
    match = re.search(rb"Started 'spin' in the background \(pid (\d+)\)", reply)
    if not match:
        raise TestFailure("second spin: missing pid line:\n" + tail_text(reply))
    pid2 = int(match.group(1))
    if pid1 == pid2:
        raise TestFailure(f"two background programs got the same pid {pid1}")
    time.sleep(0.3)

    _, _, reply = command(
        "echo shell alive while spin runs",
        [b"shell alive while spin runs"],
        "echo while spin programs run",
    )
    print("  ok - the shell answers while spin programs are preempted in the background", flush=True)

    _, _, reply = command("ps", [b"PID"], "ps with two user programs")
    for pid in (pid1, pid2):
        if not re.search(
            rb"^\s*%d\s+\d+\s+owner\s+(running|ready)\s+/bin/spin\s*$" % pid,
            reply,
            re.MULTILINE,
        ):
            raise TestFailure(f"ps: missing user row for spin pid {pid}:\n" + tail_text(reply))
    for pid, name in ((0, b"shell"), (1, b"ticker"), (2, b"counter")):
        if not re.search(
            rb"^\s*%d\s+0\s+kernel\s+(running|ready)\s+kernel\s*$" % pid,
            reply,
            re.MULTILINE,
        ):
            raise TestFailure(f"ps: missing kernel row for {name.decode()}:\n" + tail_text(reply))
    print(f"  ok - ps lists two spin user programs with different pids ({pid1}, {pid2}) and the kernel tasks", flush=True)

    # kill the first, then the second.
    start, serial, reply = command(
        f"kill {pid1}",
        [f"Killed user program 'spin' (pid {pid1}).".encode()],
        "kill first spin",
    )
    _, _, reply = command("ps", [b"PID"], "ps after killing first spin")
    if re.search(rb"^\s*%d\s+\d+\s+owner\s+\S+\s+/bin/spin\s*$" % pid1, reply, re.MULTILINE):
        raise TestFailure(f"ps: killed pid {pid1} is still listed:\n" + tail_text(reply))
    if not re.search(rb"^\s*%d\s+\d+\s+owner\s+(running|ready)\s+/bin/spin\s*$" % pid2, reply, re.MULTILINE):
        raise TestFailure(f"ps: second spin pid {pid2} disappeared after killing pid {pid1}:\n" + tail_text(reply))
    print("  ok - kill stops only the chosen background program and leaves the other running", flush=True)

    start, serial, reply = command(
        f"kill {pid2}",
        [f"Killed user program 'spin' (pid {pid2}).".encode()],
        "kill second spin",
    )
    _, _, reply = command("ps", [b"PID"], "ps after killing second spin")
    if re.search(rb"^\s*[3-9]\s+\d+\s+(?!kernel)\S+\s+(running|ready|blocked)\s+", reply, re.MULTILINE):
        raise TestFailure("ps: a user program is still listed after killing both spins:\n" + tail_text(reply))
    print("  ok - kill frees both spin programs and ps shows only the kernel tasks", flush=True)

    # badptr faults alone; shell survives.
    start, serial, reply = command(
        "run /bin/badptr",
        [
            b"USER FAULT",
            b"page fault",
            b"User program 'badptr' killed (exit code 139)",
        ],
        "run /bin/badptr",
    )
    _, _, _ = command(
        "echo shell alive after badptr",
        [b"shell alive after badptr"],
        "echo after badptr",
    )
    print("  ok - run /bin/badptr is killed by a page fault alone and the shell still works", flush=True)

    # divide by zero faults alone; shell survives.
    start, serial, reply = command(
        "run /bin/divzero",
        [
            b"USER FAULT",
            b"divide error",
            b"User program 'divzero' killed (exit code 139)",
        ],
        "run /bin/divzero",
    )
    _, _, _ = command(
        "echo shell alive after divzero",
        [b"shell alive after divzero"],
        "echo after divzero",
    )
    print("  ok - run /bin/divzero is killed by a divide error alone and the shell still works", flush=True)

    # A bad ELF file is rejected with a clear message; the kernel stays alive.
    command(
        "write /bin/bad not an elf",
        [b"Wrote 10 bytes to /bin/bad"],
        "write /bin/bad",
    )
    start, serial, reply = command(
        "run /bin/bad",
        [b"run: cannot load /bin/bad:", b"not an ELF file"],
        "run /bin/bad",
    )
    start, serial, reply = command(
        "run /bin/missing",
        [b"run: cannot load /bin/missing:", b"Not found"],
        "run /bin/missing",
    )
    _, _, _ = command(
        "echo shell alive after bad elf",
        [b"shell alive after bad elf"],
        "echo after bad elf",
    )
    print("  ok - a bad ELF and a missing ELF are rejected with clear errors and the shell still works", flush=True)

    # Remove the bad file again so the heap baseline only reflects the uploads.
    command("rm /bin/bad", [b"Removed file /bin/bad"], "rm /bin/bad")

    # All user programs are reaped: free frames and heap bytes return to baseline.
    _, _, reply = command("ps", [b"PID"], "ps before memory baseline check")
    if re.search(rb"^\s*[3-9]\s+\d+\s+(?!kernel)\S+\s+(running|ready|blocked)\s+", reply, re.MULTILINE):
        raise TestFailure("ps: user program still listed before baseline check:\n" + tail_text(reply))
    time.sleep(0.2)
    _, _, reply = command("mem", [b"free frames of"], "mem after user programs")
    match = re.search(rb"(\d+) free frames of (\d+) tracked", reply)
    if not match:
        raise TestFailure("mem after: could not parse free frames:\n" + tail_text(reply))
    free_after = int(match.group(1))
    if free_after != baseline_free_frames:
        raise TestFailure(
            f"frames leaked: free frames {free_after}, baseline {baseline_free_frames}"
        )
    _, _, reply = command("heap", [b"Kernel heap:"], "heap after user programs")
    match = re.search(rb"Used: (\d+) bytes, free: (\d+) bytes, total: (\d+) bytes", reply)
    if not match:
        raise TestFailure("heap after: could not parse used bytes:\n" + tail_text(reply))
    heap_after = int(match.group(1))
    if heap_after != baseline_heap_used:
        raise TestFailure(
            f"heap leaked: used {heap_after} bytes, baseline {baseline_heap_used}"
        )
    print("  ok - all user pages and heap memory are freed after the programs exit and are killed", flush=True)


def run_gui_user_checks(session: QemuSession, timeout: float, screenshot12_path: Path) -> None:
    """Milestone 12: run a user ELF program inside the GUI Terminal and save a PNG."""
    serial = session.wait_for(
        [b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="GUI user program session boot",
    )
    print("  ok - GUI user program session boots to the shell", flush=True)

    run_command(session, timeout, "mkdir /bin", [b"Created folder /bin"], "mkdir /bin for GUI")
    run_command(
        session,
        timeout,
        "put /bin/hello",
        [b"Put /bin/hello:", b"from fw_cfg"],
        "put /bin/hello for GUI",
    )
    print("  ok - put /bin/hello uploads the ELF program before opening the desktop", flush=True)

    serial = session.serial()
    start = len(serial)
    session.type_command("gui")
    serial = session.wait_for([GUI_ENTER], start=start, timeout=timeout, label="desktop mode entry for user program")
    time.sleep(1.0)
    print("  ok - gui enters desktop mode for the user program session", flush=True)

    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        if dx or dy:
            session.send_monitor(f"mouse_move {dx} {dy}")
            pointer[0] += dx
            pointer[1] += dy
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    start = len(serial)
    click_at(346, 30)
    serial = session.wait_for(
        [b"Desktop: opened Terminal (window 3)"],
        start=start,
        timeout=timeout,
        label="Terminal window from the top bar for user program",
    )
    time.sleep(0.8)
    click_at(300, 250)
    time.sleep(0.3)

    start = len(serial)
    session.type_command("run /bin/hello")
    serial = session.wait_for(
        [
            b"Terminal> run /bin/hello",
            b"Terminal out> Hello from Aegis user program!",
            b"Terminal out> User program 'hello' exited with code 0",
        ],
        start=start,
        timeout=max(timeout, 15.0),
        label="GUI Terminal running /bin/hello",
    )
    time.sleep(0.8)
    print("  ok - the GUI Terminal runs /bin/hello and shows its output and exit code", flush=True)

    try:
        screenshot12_path.unlink()
    except FileNotFoundError:
        pass
    ppm_path = screenshot12_path.with_suffix(".ppm")
    try:
        ppm_path.unlink()
    except FileNotFoundError:
        pass
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"desktop 12 screendump is {width}x{height}, expected 1280x720")
    write_png(screenshot12_path, width, height, rgb)
    png_data = screenshot12_path.read_bytes() if screenshot12_path.is_file() else b""
    if not png_data.startswith(b"\x89PNG\r\n\x1a\n") or len(png_data) <= 5000:
        raise TestFailure(
            f"desktop 12 screenshot was not written as a valid PNG: {screenshot12_path} ({len(png_data)} bytes)"
        )
    print(f"Desktop 12 screenshot saved to {screenshot12_path}", flush=True)
    print(
        f"  ok - GUI Terminal running a user program saved as PNG at {screenshot12_path}",
        flush=True,
    )

    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for(
        [GUI_EXIT, PROMPT], start=start, timeout=timeout, label="return to shell after GUI user program"
    )
    session._check_fatal(session.serial())
    print(
        "  ok - Esc leaves the desktop after running a user program and the shell prompt returns",
        flush=True,
    )


M13_PASSWORDS = (
    "alicepw",
    "bobpw",
    "ownerpw",
    "alicepw2",
    "wrongpw",
    "badpw",
)


def answer_secret(
    session: QemuSession,
    start: int,
    prompt: bytes,
    text: str,
    timeout: float,
    label: str,
) -> None:
    """Wait for a password prompt, type text unseen and press Enter."""
    session.wait_for([prompt], start=start, timeout=timeout, label=label)
    if text:
        session.type_text(text)
    session.send_key("ret")


def run_user_login_permission_checks(
    session: QemuSession, timeout: float, disk_path: Path
) -> None:
    """Milestone 13: accounts, login rules, file permissions and sync."""
    baseline_raw = disk_path.read_bytes()

    def reply_of(start: int, serial: bytes) -> bytes:
        region = serial[start:]
        prompt_at = region.rfind(PROMPT)
        return region[:prompt_at] if prompt_at >= 0 else region

    def command(text: str, needles: list[bytes], label: str) -> tuple[int, bytes, bytes]:
        start = len(session.serial())
        session.type_command(text)
        serial = finish_shell_command(session, start, timeout, label, needles)
        return start, serial, reply_of(start, serial)

    def add_user(name: str, password: str, admin: bool = False) -> bytes:
        cmd = f"useradd {name}" + (" admin" if admin else "")
        start = len(session.serial())
        session.type_command(cmd)
        answer_secret(
            session, start, f"New password for {name}: ".encode(), password, timeout,
            f"useradd {name} first password",
        )
        answer_secret(
            session, start, b"Confirm password: ", password, timeout,
            f"useradd {name} confirm password",
        )
        serial = session.wait_for(
            [f"Created user '{name}'".encode(), PROMPT],
            start=start,
            timeout=timeout,
            label=f"useradd {name} result",
        )
        region = reply_of(start, serial)
        if password.encode() in region or password.encode() in session.serial():
            raise TestFailure(f"useradd {name}: plaintext password appeared in serial")
        return region

    def login_at_shell(name: str, password: str, expect: bytes, label: str) -> bytes:
        start = len(session.serial())
        # A previous failed login can deliver "Login failed..." and the next
        # "login: " prompt in the same serial read; accept a prompt that is
        # already at the end of the buffer instead of waiting for a new one.
        already = session.serial()
        if not already[max(0, len(already) - 16):].endswith(b"login: "):
            session.wait_for([b"login: "], start=start, timeout=timeout, label=f"{label} prompt")
        session.type_text(name)
        session.send_key("ret")
        answer_secret(session, start, b"Password: ", password, timeout, f"{label} password")
        serial = session.wait_for(
            [expect, PROMPT], start=start, timeout=timeout, label=f"{label} result"
        )
        if password and password.encode() in session.serial()[start:]:
            raise TestFailure(f"{label}: plaintext password appeared in serial")
        return serial

    def su_switch(name: str, password: str | None, expect: bytes, label: str) -> bytes:
        start = len(session.serial())
        session.type_command(f"su {name}")
        if password is not None:
            answer_secret(
                session, start, f"Password for {name}: ".encode(), password, timeout,
                f"{label} password prompt",
            )
        serial = session.wait_for(
            [expect, PROMPT], start=start, timeout=timeout, label=f"{label} result"
        )
        if password and password.encode() in session.serial()[start:]:
            raise TestFailure(f"{label}: plaintext password appeared in serial")
        return serial

    # First boot on a fresh disk: built-in admin owner with a notice.
    session.wait_for(
        [
            b"No accounts yet. Logged in as owner (admin).",
            b"Logged in as owner (uid 0, admin).",
            b"Aegis shell ready.",
            PROMPT,
        ],
        start=0,
        timeout=timeout,
        label="fresh disk owner boot",
    )
    print("  ok - a fresh disk starts as the built-in admin owner and says to run useradd", flush=True)

    _, _, reply = command("whoami", [b"owner"], "whoami owner")
    if not line_has_word(reply, "owner"):
        raise TestFailure("whoami as owner did not print owner:\n" + tail_text(reply))
    _, _, reply = command("users", [b"NAME", b"owner"], "users fresh")
    if not re.search(rb"owner\s+0\s+admin", reply):
        raise TestFailure("users: missing owner uid 0 admin:\n" + tail_text(reply))

    # Upload test programs as admin and make /bin traversable for everyone.
    command("mkdir /bin", [b"Created folder /bin"], "mkdir /bin")
    for name in ("cat", "wc", "hello"):
        path = f"/bin/{name}"
        command(
            f"put {path}",
            [f"Put {path}:".encode(), b"from fw_cfg", b"bytes"],
            f"put {path}",
        )
    command(
        "chmod 755 /bin",
        [b"Changed mode of /bin to rwxr-xr-x (0755)"],
        "chmod 755 /bin",
    )

    # Create alice and bob as normal users (alice is uid 1000, bob uid 1001).
    reply = add_user("alice", "alicepw")
    if b"uid 1000, normal user" not in reply or b"/home/alice" not in reply:
        raise TestFailure("useradd alice: unexpected reply:\n" + tail_text(reply))
    reply = add_user("bob", "bobpw")
    if b"uid 1001, normal user" not in reply or b"/home/bob" not in reply:
        raise TestFailure("useradd bob: unexpected reply:\n" + tail_text(reply))
    _, _, reply = command("users", [b"alice", b"bob"], "users after add")
    if not re.search(rb"alice\s+1000\s+user", reply) or not re.search(rb"bob\s+1001\s+user", reply):
        raise TestFailure("users: missing alice/bob rows:\n" + tail_text(reply))
    if re.search(rb"[0-9a-f]{32}", reply):
        raise TestFailure("users: output contains a long hex string (hash or salt)")
    print("  ok - useradd creates alice (uid 1000) and bob (uid 1001) with private homes and hashed passwords", flush=True)

    # Give owner a password so admin can log in after logout and reboot.
    start = len(session.serial())
    session.type_command("passwd owner")
    answer_secret(session, start, b"Current password: ", "", timeout, "owner current empty password")
    answer_secret(session, start, b"New password for owner: ", "ownerpw", timeout, "owner new password")
    answer_secret(session, start, b"Confirm new password: ", "ownerpw", timeout, "owner confirm password")
    session.wait_for([b"Password changed for 'owner'.", PROMPT], start=start, timeout=timeout, label="passwd owner")
    if b"ownerpw" in session.serial():
        raise TestFailure("passwd owner: plaintext password appeared in serial")
    print("  ok - passwd sets a masked, hashed password for owner without logging it", flush=True)

    # ls -l and stat show owner, group and mode.
    command("ls -l /etc", [b"-rw-------", b"owner", b"users"], "ls -l /etc")
    command("stat /etc/users", [b"Owner: owner (uid 0)", b"Mode: -rw------- (0600)"], "stat /etc/users")
    _, _, reply = command("ls -l /home", [b"alice", b"bob"], "ls -l /home")
    if b"drwx------" not in reply or b"alice" not in reply or b"bob" not in reply:
        raise TestFailure("ls -l /home: missing private home details:\n" + tail_text(reply))
    print("  ok - ls -l and stat show owner, group and mode bits for files and folders", flush=True)

    # Shared file: owner only at first, then chmod 640 and chown bob.
    command(
        "write /shared.txt shared text for bob",
        [b"Wrote 19 bytes to /shared.txt"],
        "write /shared.txt",
    )
    command(
        "cat /shared.txt",
        [b"shared text for bob"],
        "owner reads /shared.txt",
    )
    command(
        "chmod 640 /shared.txt",
        [b"Changed mode of /shared.txt to rw-r----- (0640)"],
        "chmod 640 /shared.txt",
    )
    command(
        "chown bob /shared.txt",
        [b"Changed owner of /shared.txt to bob (uid 1001, gid 100)"],
        "chown bob /shared.txt",
    )
    command(
        "stat /shared.txt",
        [b"Owner: bob (uid 1001)", b"Mode: -rw-r----- (0640)"],
        "stat /shared.txt",
    )
    _, _, reply = command("ls -l /", [b"shared.txt"], "ls -l / after chown")
    if not re.search(rb"-rw-r-----\s+bob\s+users\s+\d+\s+shared.txt", reply):
        raise TestFailure("ls -l /: shared.txt row is wrong:\n" + tail_text(reply))
    print("  ok - owner creates /shared.txt, chmod 0640 shares it and chown gives it to bob", flush=True)

    # Bob: admin-only commands are refused; reads his own files and /shared.txt.
    su_switch("bob", None, b"Switched to bob (uid 1001, normal user).", "owner su bob without password")
    _, _, reply = command("whoami", [b"bob"], "whoami bob")
    if not line_has_word(reply, "bob"):
        raise TestFailure("whoami as bob failed:\n" + tail_text(reply))
    command("cat /shared.txt", [b"shared text for bob"], "bob reads shared file after chmod")
    command(
        "write /home/bob/private.txt bob secret text",
        [b"Wrote 15 bytes to /home/bob/private.txt"],
        "bob writes private file",
    )
    command(
        "cat /home/bob/private.txt",
        [b"bob secret text"],
        "bob reads own private file",
    )
    _, _, reply = command("ls -l /home/bob", [b"private.txt"], "ls -l /home/bob")
    if not re.search(rb"-rw-------\s+bob\s+users\s+15\s+private.txt", reply):
        raise TestFailure("ls -l /home/bob: private.txt row is wrong:\n" + tail_text(reply))
    command(
        "useradd eve",
        [b"useradd: only an admin can add users"],
        "normal user cannot useradd",
    )
    command(
        "userdel alice",
        [b"userdel: only an admin can remove users"],
        "normal user cannot userdel",
    )
    # Bob is normal: su asks for the target password; wrong is rejected, right works.
    su_switch("owner", "wrongpw", b"su: authentication failed.", "bob su owner wrong password")
    su_switch("owner", "ownerpw", b"Switched to owner (uid 0, admin).", "bob su owner right password")
    print("  ok - bob reads his own private file and shared file; admin commands and wrong su passwords are refused", flush=True)

    # Alice: normal-user permission checks everywhere (shell and user ELF program).
    su_switch("alice", None, b"Switched to alice (uid 1000, normal user).", "admin su alice without password")
    command("whoami", [b"alice"], "whoami alice")
    command("ls /home/bob", [b"ls: Permission denied"], "alice ls /home/bob denied")
    command("cat /home/bob/private.txt", [b"cat: Permission denied"], "alice cat bob private denied")
    command(
        "write /home/bob/private.txt hacked",
        [b"write: Permission denied"],
        "alice write bob private denied",
    )
    command("cat /etc/users", [b"cat: Permission denied"], "alice cat /etc/users denied")
    command(
        "write /home/alice/note.txt alice own note",
        [b"Wrote 14 bytes to /home/alice/note.txt"],
        "alice writes own note",
    )
    command("cat /home/alice/note.txt", [b"alice own note"], "alice reads own note")
    command("cat /shared.txt", [b"shared text for bob"], "alice reads group-shared file")
    command(
        "run /bin/cat /home/bob/private.txt",
        [b"cat: Permission denied: /home/bob/private.txt", b"User program 'cat' exited with code 1"],
        "alice runs ELF cat on bob private file",
    )
    start, _, reply = command(
        "run /bin/cat /home/alice/note.txt",
        [b"alice own note", b"User program 'cat' exited with code 0"],
        "alice runs ELF cat on own file",
    )
    if b"bob secret text" in session.serial()[start:]:
        raise TestFailure("alice ELF cat leaked bob's private text")
    command(
        "chmod 644 /shared.txt",
        [b"chmod: Permission denied"],
        "alice cannot chmod bob file",
    )
    command(
        "chown alice /shared.txt",
        [b"chown: Permission denied (admin only)"],
        "alice cannot chown",
    )
    command("sync", [b"sync: Permission denied (admin only)"], "alice cannot sync")
    command("disk", [b"disk: Permission denied (admin only)"], "alice cannot disk")
    print("  ok - alice is denied bob's home/file, /etc/users, chmod/chown/sync/disk; ELF cat runs with alice's uid", flush=True)

    # Alice changes own password with the masked prompts.
    start = len(session.serial())
    session.type_command("passwd")
    answer_secret(session, start, b"Current password: ", "alicepw", timeout, "alice current password")
    answer_secret(session, start, b"New password for alice: ", "alicepw2", timeout, "alice new password")
    answer_secret(session, start, b"Confirm new password: ", "alicepw2", timeout, "alice confirm password")
    session.wait_for(
        [b"Password changed for 'alice'.", PROMPT], start=start, timeout=timeout, label="alice passwd"
    )
    for secret in ("alicepw", "alicepw2"):
        if secret.encode() in session.serial()[start:]:
            raise TestFailure("alice passwd: plaintext password appeared in serial")
    print("  ok - alice changes her own password with masked prompts", flush=True)

    # Logout returns to the login prompt; wrong password fails, right succeeds.
    start = len(session.serial())
    session.type_command("logout")
    session.wait_for([b"Logged out.", b"login: "], start=start, timeout=timeout, label="logout to login prompt")
    start = len(session.serial())
    session.type_text("alice")
    session.send_key("ret")
    answer_secret(session, start, b"Password: ", "badpw", timeout, "alice wrong login password")
    session.wait_for(
        [b"Login failed: wrong user name or password."], start=start, timeout=timeout,
        label="wrong login rejected",
    )
    login_at_shell("alice", "alicepw2", b"Logged in as alice (uid 1000, normal user).", "alice relogin")
    _, _, reply = command("whoami", [b"alice"], "whoami after relogin")
    if not line_has_word(reply, "alice"):
        raise TestFailure("whoami after relogin failed:\n" + tail_text(reply))
    print("  ok - logout returns to login; wrong password fails clearly and retry logs in as alice", flush=True)

    # Admin su from alice with owner's password, then sync to the data disk.
    su_switch("owner", "ownerpw", b"Switched to owner (uid 0, admin).", "alice su owner")
    if disk_path.read_bytes() != baseline_raw:
        raise TestFailure("file/account changes touched the data disk before sync")
    command("sync", [b"encrypted format v2", b"sectors"], "admin sync")
    print("  ok - nothing touched the data disk before sync; admin sync writes the encrypted image", flush=True)


def run_user_persistence_checks(session: QemuSession, timeout: float) -> None:
    """Milestone 13: reboot from the encrypted disk, log in by hand, verify state."""
    serial = session.wait_for(
        [b"encrypted v2 image", b"login required", b"login: "],
        start=0,
        timeout=timeout,
        label="reboot to login prompt",
    )

    def login(name: str, password: str, expect: bytes, label: str) -> None:
        start = len(session.serial())
        session.type_text(name)
        session.send_key("ret")
        answer_secret(session, start, b"Password: ", password, timeout, f"{label} password")
        session.wait_for([expect, PROMPT], start=start, timeout=timeout, label=f"{label} result")
        if password and password.encode() in session.serial()[start:]:
            raise TestFailure(f"{label}: plaintext password appeared in serial")

    # alice logs in after reboot; accounts, permissions and contents persisted.
    login("alice", "alicepw2", b"Logged in as alice (uid 1000, normal user).", "alice reboot login")
    run_command(session, timeout, "whoami", [b"alice"], "whoami after reboot")
    run_command(session, timeout, "cat /home/alice/note.txt", [b"alice own note"], "alice own note after reboot")
    run_command(
        session, timeout, "cat /home/bob/private.txt", [b"cat: Permission denied"],
        "alice bob private denied after reboot",
    )
    run_command(session, timeout, "cat /shared.txt", [b"shared text for bob"], "shared file after reboot")
    run_command(
        session, timeout, "stat /shared.txt",
        [b"Owner: bob (uid 1001)", b"Mode: -rw-r----- (0640)"], "stat /shared.txt after reboot",
    )
    run_command(
        session, timeout, "ls -l /home/alice", [b"-rw-------", b"alice", b"note.txt"],
        "ls -l /home/alice after reboot",
    )
    start = len(session.serial())
    session.type_command("logout")
    session.wait_for([b"Logged out.", b"login: "], start=start, timeout=timeout, label="alice logout after reboot")
    print("  ok - after reboot alice's account, password, home, permissions and files persisted", flush=True)

    # bob logs in; then owner admin logs in and can read bob's private file.
    login("bob", "bobpw", b"Logged in as bob (uid 1001, normal user).", "bob reboot login")
    run_command(session, timeout, "cat /home/bob/private.txt", [b"bob secret text"], "bob reads own file after reboot")
    start = len(session.serial())
    session.type_command("logout")
    session.wait_for([b"Logged out.", b"login: "], start=start, timeout=timeout, label="bob logout")
    login("owner", "ownerpw", b"Logged in as owner (uid 0, admin).", "owner reboot login")
    run_command(session, timeout, "whoami", [b"owner"], "whoami owner after reboot")
    run_command(session, timeout, "cat /home/bob/private.txt", [b"bob secret text"], "admin reads bob private file after reboot")
    run_command(
        session, timeout, "userdel owner", [b"userdel:"], "owner cannot be deleted / last admin",
    )
    serial_after = session.serial()
    if b"Deleted user 'owner'" in serial_after:
        raise TestFailure("userdel owner: the owner account was deleted")
    # Demo users of a fresh image are not present here; create+delete works.
    print("  ok - bob and admin owner log in after reboot; admin reads bob's file and cannot delete owner", flush=True)


def run_gui_login_checks(session: QemuSession, timeout: float, screenshot13_path: Path) -> None:
    """Milestone 13: GUI Terminal as alice via fw_cfg login hooks, plus PNG."""
    session.wait_for(
        [b"Logged in as alice (uid 1000, normal user).", b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="auto login alice via fw_cfg hooks",
    )
    print("  ok - opt-in fw_cfg hooks log in as alice without a keyboard prompt", flush=True)

    serial = session.serial()
    start = len(serial)
    session.type_command("gui")
    serial = session.wait_for([GUI_ENTER], start=start, timeout=timeout, label="desktop entry for alice")
    time.sleep(1.0)

    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        if dx or dy:
            session.send_monitor(f"mouse_move {dx} {dy}")
            pointer[0] += dx
            pointer[1] += dy
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    start = len(serial)
    click_at(346, 30)
    serial = session.wait_for(
        [b"Desktop: opened Terminal (window 3)"],
        start=start,
        timeout=timeout,
        label="Terminal from top bar as alice",
    )
    time.sleep(0.8)
    click_at(300, 250)
    time.sleep(0.3)

    start = len(serial)
    session.type_command("whoami")
    serial = session.wait_for(
        [b"Terminal> whoami", b"Terminal out> alice"],
        start=start,
        timeout=timeout,
        label="GUI Terminal whoami",
    )
    start = len(serial)
    session.type_command("ls -l /home/alice")
    serial = session.wait_for(
        [
            b"Terminal> ls -l /home/alice",
            b"Terminal out> Directory: /home/alice",
            b"rw-------",
            b"note.txt",
        ],
        start=start,
        timeout=timeout,
        label="GUI Terminal ls -l /home/alice",
    )
    start = len(serial)
    session.type_command("cat /home/bob/private.txt")
    serial = session.wait_for(
        [b"Terminal> cat /home/bob/private.txt", b"Terminal out> cat: Permission denied"],
        start=start,
        timeout=timeout,
        label="GUI Terminal permission denied",
    )
    time.sleep(0.8)
    print("  ok - GUI Terminal as alice shows whoami, ls -l and a permission denied message", flush=True)

    try:
        screenshot13_path.unlink()
    except FileNotFoundError:
        pass
    ppm_path = screenshot13_path.with_suffix(".ppm")
    try:
        ppm_path.unlink()
    except FileNotFoundError:
        pass
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"desktop 13 screendump is {width}x{height}, expected 1280x720")
    write_png(screenshot13_path, width, height, rgb)
    png_data = screenshot13_path.read_bytes() if screenshot13_path.is_file() else b""
    if not png_data.startswith(b"\x89PNG\r\n\x1a\n") or len(png_data) <= 5000:
        raise TestFailure(
            f"desktop 13 screenshot was not written as a valid PNG: {screenshot13_path} ({len(png_data)} bytes)"
        )
    print(f"Desktop 13 screenshot saved to {screenshot13_path}", flush=True)

    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for(
        [GUI_EXIT, PROMPT], start=start, timeout=timeout, label="return to shell after GUI login"
    )
    session._check_fatal(session.serial())
    print("  ok - Esc leaves the desktop after the alice GUI session and the shell prompt returns", flush=True)



def run_process_controls_checks(session: QemuSession, timeout: float, disk_path: Path) -> None:
    """Milestone 14: fork/exec/waitpid/kill, pipes, redirection, jobs, perms."""
    baseline_raw = disk_path.read_bytes()

    def reply_of(region: bytes) -> bytes:
        prompt_at = region.rfind(PROMPT)
        return region[:prompt_at] if prompt_at >= 0 else region

    def cmd(text: str, needles: list[bytes], label: str) -> tuple[int, bytes, bytes]:
        start = len(session.serial())
        session.type_command(text)
        serial = session.wait_for(list(needles) + [PROMPT], start=start, timeout=timeout, label=label)
        return start, serial, reply_of(serial[start:])

    session.wait_for(
        [b"Logged in as owner (uid 0, admin).", b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="session 18 boot as owner",
    )
    # Upload the milestone 14 ELF helpers into /bin (fw_cfg items from build/user).
    for name in ("echo", "spin", "forktest", "forkexec", "execprog", "sigtest"):
        path = f"/bin/{name}"
        cmd(f"put {path}", [f"Put {path}:".encode(), b"from fw_cfg"], f"put {path}")
        cmd(f"chmod 755 {path}", [b"Changed mode"], f"chmod 755 {path}")
    print("  ok - milestone 14 helper ELF programs uploaded to /bin with mode 755", flush=True)

    # Switch to bob, create a private file and start a bob-owned background spin.
    start = len(session.serial())
    session.type_command("su bob")
    session.wait_for([b"Switched to bob", PROMPT], start=start, timeout=timeout, label="su bob as admin")
    cmd("write /home/bob/only.txt bob secret", [b"Wrote"], "bob writes private file")
    _, _, reply = cmd("run /bin/spin &", [b"Started 'spin' in the background (pid"], "bob starts spin")
    match = re.search(rb"Started 'spin' in the background \(pid (\d+)\)", reply)
    if not match:
        raise TestFailure("bob spin: missing pid line:\n" + tail_text(reply))
    bob_pid = int(match.group(1))
    print(f"  ok - bob started background spin pid {bob_pid}", flush=True)

    # Log out of bob and log in as alice by hand.
    start = len(session.serial())
    session.type_command("logout")
    session.wait_for([b"login: "], start=start, timeout=timeout, label="bob logout")
    start = len(session.serial())
    session.type_text("alice")
    session.send_key("ret")
    answer_secret(session, start, b"Password: ", "alicepw2", timeout, "alice login password")
    session.wait_for(
        [b"Logged in as alice (uid 1000, normal user).", PROMPT],
        start=start, timeout=timeout, label="alice login",
    )

    # fork + waitpid: child prints, parent gets exit status 7.
    _, _, reply = cmd(
        "run /bin/forktest",
        [
            b"forktest: parent pid",
            b"forktest: child pid",
            b"forktest: parent child pid",
            b"forktest: parent wait status exit 7",
            b"User program 'forktest' exited with code 0",
        ],
        "forktest fork and waitpid",
    )
    print("  ok - fork prints from both processes and waitpid gets exit code 7", flush=True)

    # fork then exec a different program, waitpid gets exit 0.
    _, _, reply = cmd(
        "run /bin/forkexec",
        [
            b"forkexec: child exec /bin/echo",
            b"exec-ok",
            b"forkexec: child exit 0",
            b"User program 'forkexec' exited with code 0",
        ],
        "forkexec child exec",
    )
    print("  ok - fork then exec replaces the child image and waitpid gets exit 0", flush=True)

    # exec replaces the current image directly.
    _, _, reply = cmd(
        "run /bin/execprog",
        [b"execprog: replacing image with /bin/hello", b"Hello from Aegis user program!", b"exited with code 0"],
        "execprog replaces image",
    )
    print("  ok - exec replaces the running image with /bin/hello", flush=True)

    # alice cannot exec bob's file or signal bob's process.
    _, _, reply = cmd(
        "run /bin/execprog /home/bob/only.txt",
        [b"execprog: exec failed code 10", b"User program 'execprog' exited with code 1"],
        "alice exec bob file denied",
    )
    _, _, reply = cmd(
        f"run /bin/sigtest {bob_pid}",
        [b"sigtest: kill returned 10", b"User program 'sigtest' exited with code 10"],
        "alice signal bob process denied",
    )
    cmd(f"kill {bob_pid}", [b"kill: Permission denied"], "alice shell kill bob denied")
    print("  ok - alice cannot exec bob's file or signal bob's process", flush=True)

    # Redirection: write, read, append, and permission failure on bob's home.
    cmd("echo hello > /home/alice/f", [], "echo redirect file")
    _, _, reply = cmd("cat /home/alice/f", [b"hello"], "cat redirected file")
    cmd("cat < /home/alice/f", [b"hello"], "cat input redirection")
    cmd("echo more >> /home/alice/f", [], "echo append redirect")
    _, _, reply = cmd("cat < /home/alice/f", [b"hello", b"more"], "cat after append")
    cmd("echo hacked > /home/bob/x", [b"Permission denied"], "alice redirect bob denied")
    print("  ok - echo/cat redirection works and refuses to overwrite bob's file", flush=True)

    # Builtin pipeline counts.
    _, _, reply = cmd("ls | wc", [b"-"], "ls piped to wc")
    if not re.search(rb"^\s*\d+\s+\d+\s+\d+\s+-\s*$", reply, re.MULTILINE):
        raise TestFailure("ls | wc: missing count line:\n" + tail_text(reply))
    _, _, reply = cmd("echo one two three | wc", [b"1 3 14 -"], "echo piped to wc")
    _, _, reply = cmd("echo alpha beta | cat | wc", [b"1 2 11 -"], "three-stage pipeline")
    cmd("run /bin/cat /home/alice/f | wc", [b"1 2 10 -"], "user program piped to wc")
    print("  ok - ls | wc, multi-stage pipelines and user-program pipes report counts", flush=True)

    # User program output redirection and program writing a file via stdout.
    cmd("run /bin/echo hello", [b"hello", b"exited with code 0"], "echo ELF stdout")
    cmd("run /bin/echo hello > /home/alice/e.txt", [b"exited with code 0"], "echo ELF redirect")
    _, _, reply = cmd("cat < /home/alice/e.txt", [b"hello"], "cat ELF redirected output")
    print("  ok - ELF echo writes to stdout and to a redirected file", flush=True)

    # Background jobs, ps columns, kill -15 signal status and wait <pid>.
    _, _, reply = cmd("run /bin/spin &", [b"Started 'spin' in the background (pid"], "alice starts spin")
    match = re.search(rb"Started 'spin' in the background \(pid (\d+)\)", reply)
    if not match:
        raise TestFailure("alice spin: missing pid line:\n" + tail_text(reply))
    alice_pid = int(match.group(1))
    _, _, reply = cmd("jobs", [str(alice_pid).encode(), b"/bin/spin"], "jobs lists background programs")
    if str(bob_pid).encode() not in reply:
        raise TestFailure("jobs: bob's spin is missing:\n" + tail_text(reply))
    _, _, reply = cmd(
        "ps",
        [b"PID", b"PPID", b"USER", b"STATE", b"PATH", b"alice", b"bob", b"/bin/spin"],
        "ps new columns",
    )
    if not re.search(rb"^\s*%d\s+\d+\s+bob\s+(running|ready)\s+/bin/spin\s*$" % bob_pid, reply, re.MULTILINE):
        raise TestFailure("ps: missing bob spin row:\n" + tail_text(reply))
    if not re.search(rb"^\s*%d\s+\d+\s+alice\s+(running|ready)\s+/bin/spin\s*$" % alice_pid, reply, re.MULTILINE):
        raise TestFailure("ps: missing alice spin row:\n" + tail_text(reply))
    cmd(
        f"kill -15 {alice_pid}",
        [f"Killed user program 'spin' (pid {alice_pid}).".encode(), b"terminated by signal 15 (SIGTERM)."],
        "kill -15 alice spin",
    )
    cmd(f"wait {alice_pid}", [b"killed by signal 15 (SIGTERM)"], "wait reaped pid")
    print("  ok - jobs, ps pid/ppid/user/state/path, kill -15 signal status and wait work", flush=True)

    # Ctrl+C interrupts a foreground spinning program.
    start = len(session.serial())
    session.type_command("run /bin/spin")
    session.wait_for([b"spin: started pid"], start=start, timeout=timeout, label="foreground spin started")
    time.sleep(0.3)
    session.send_key("ctrl-c")
    session.wait_for(
        [b"killed (exit code 130)", b"killed by signal 2 (SIGINT)", PROMPT],
        start=start, timeout=timeout, label="ctrl-c stops foreground spin",
    )
    print("  ok - Ctrl+C stops the foreground spinning program with SIGINT status", flush=True)

    # Privacy: the data disk is untouched until sync.
    if disk_path.read_bytes() != baseline_raw:
        raise TestFailure("slot checks changed the data disk before sync")
    # Become admin owner to stop bob's spin and sync.
    start = len(session.serial())
    session.type_command("su owner")
    answer_secret(session, start, b"Password for owner: ", "ownerpw", timeout, "su owner from alice")
    session.wait_for([b"Switched to owner", PROMPT], start=start, timeout=timeout, label="su owner")
    cmd(
        f"kill {bob_pid}",
        [f"Killed user program 'spin' (pid {bob_pid}).".encode(), b"terminated by signal 9 (SIGKILL)."],
        "admin kills bob spin",
    )
    cmd("sync", [b"encrypted format v2"], "session 18 admin sync")
    print("  ok - admin can signal any user program, and nothing touched the disk before sync", flush=True)


def run_gui_pipeline_checks(session: QemuSession, timeout: float, screenshot14_path: Path, disk_path: Path) -> None:
    """Milestone 14: GUI Terminal pipeline/redirection and ps screenshot as alice."""
    baseline_raw = disk_path.read_bytes()
    session.wait_for(
        [b"Logged in as alice (uid 1000, normal user).", b"Aegis shell ready.", PROMPT],
        start=0,
        timeout=timeout,
        label="session 19 auto login as alice",
    )
    serial = session.serial()
    start = len(serial)
    session.type_command("gui")
    serial = session.wait_for([GUI_ENTER], start=start, timeout=timeout, label="desktop entry for alice")
    time.sleep(1.0)
    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        while dx or dy:
            step_x = max(-150, min(150, dx))
            step_y = max(-150, min(150, dy))
            session.send_monitor(f"mouse_move {step_x} {step_y}")
            dx -= step_x
            dy -= step_y
        pointer[0] = x
        pointer[1] = y
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    start = len(serial)
    click_at(346, 30)
    serial = session.wait_for(
        [b"Desktop: opened Terminal (window 3)"], start=start, timeout=timeout,
        label="Terminal from top bar",
    )
    time.sleep(0.8)
    click_at(300, 250)
    time.sleep(0.3)

    start = len(serial)
    session.type_command("echo gui-pipe | wc")
    serial = session.wait_for(
        [b"Terminal> echo gui-pipe | wc", b"Terminal out> 1 1 9 -"],
        start=start, timeout=timeout, label="GUI pipeline echo | wc",
    )
    start = len(serial)
    session.type_command("cat /home/alice/f | wc")
    serial = session.wait_for(
        [b"Terminal out> 1 2 10 -"], start=start, timeout=timeout, label="GUI pipeline cat | wc",
    )
    start = len(serial)
    session.type_command("echo hello > /home/alice/gui.txt")
    serial = session.wait_for(
        [b"Terminal> echo hello > /home/alice/gui.txt"], start=start, timeout=timeout,
        label="GUI redirection echo > file",
    )
    time.sleep(0.4)
    start = len(serial)
    session.type_command("cat < /home/alice/gui.txt")
    serial = session.wait_for(
        [b"Terminal out> hello"], start=start, timeout=timeout, label="GUI input redirection cat < file",
    )
    start = len(serial)
    session.type_command("run /bin/spin &")
    serial = session.wait_for(
        [b"Started 'spin' in the background (pid"], start=start, timeout=timeout, label="GUI background spin",
    )
    match = re.search(rb"Started 'spin' in the background \(pid (\d+)\)", serial[start:])
    if not match:
        raise TestFailure("GUI spin: missing pid line:\n" + tail_text(serial[start:]))
    spin_pid = int(match.group(1))
    time.sleep(0.4)
    start = len(serial)
    session.type_command("ps")
    serial = session.wait_for(
        [b"Terminal> ps", b"Terminal out> PID", b"PPID", b"alice", b"/bin/spin"],
        start=start, timeout=timeout, label="GUI ps with columns",
    )
    time.sleep(0.8)
    print("  ok - GUI Terminal runs pipelines, redirection and ps with the new columns", flush=True)

    try:
        screenshot14_path.unlink()
    except FileNotFoundError:
        pass
    ppm_path = screenshot14_path.with_suffix(".ppm")
    try:
        ppm_path.unlink()
    except FileNotFoundError:
        pass
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"desktop 14 screendump is {width}x{height}, expected 1280x720")
    write_png(screenshot14_path, width, height, rgb)
    png_data = screenshot14_path.read_bytes() if screenshot14_path.is_file() else b""
    if not png_data.startswith(b"\x89PNG\r\n\x1a\n") or len(png_data) <= 5000:
        raise TestFailure(
            f"desktop 14 screenshot was not written as a valid PNG: {screenshot14_path} ({len(png_data)} bytes)"
        )
    print(f"Desktop 14 screenshot saved to {screenshot14_path}", flush=True)

    start = len(serial)
    session.type_command(f"kill {spin_pid}")
    serial = session.wait_for(
        [f"Killed user program 'spin' (pid {spin_pid}).".encode()], start=start, timeout=timeout,
        label="GUI kill background spin",
    )
    time.sleep(0.3)
    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for([GUI_EXIT, PROMPT], start=start, timeout=timeout, label="leave GUI after pipelines")
    session._check_fatal(session.serial())
    if disk_path.read_bytes() != baseline_raw:
        raise TestFailure("GUI pipeline session changed the data disk without sync")
    print("  ok - Esc returns to the shell and the GUI session did not touch the data disk", flush=True)


def run_milestone15_gui_checks(
    session: QemuSession, timeout: float, screenshot15_path: Path, disk_path: Path
) -> None:
    """Milestone 15: Files permissions/actions, Edit find/goto/save-as/read-only,
    Status window and the desktop 15 screenshot as alice."""
    baseline_raw = disk_path.read_bytes()
    session.wait_for(
        [b"Logged in as alice (uid 1000, normal user).", b"Aegis shell ready.", PROMPT],
        start=0, timeout=timeout, label="session 20 auto login as alice",
    )

    def shell_command(text: str, needles: list[bytes], label: str) -> bytes:
        start = len(session.serial())
        session.type_command(text)
        return session.wait_for(
            needles + [PROMPT], start=start, timeout=timeout, label=label
        )

    serial = shell_command(
        "write /home/alice/ro.txt Alpha beta alpha", [b"Wrote"], "write read-only file"
    )
    serial = shell_command(
        "chmod 400 /home/alice/ro.txt", [b"Changed mode"], "chmod read-only file"
    )
    start = len(serial)
    session.type_command("status")
    serial = session.wait_for(
        [
            b"User: alice",
            b"Network: off (NET OFF)",
            b"Vault: encrypted (unlocked)",
            b"Disk:",
            b"RAM:",
            b"Uptime:",
            b"Running programs:",
            PROMPT,
        ],
        start=start, timeout=timeout, label="status as alice shows NET OFF and dashboard facts",
    )
    print("  ok - status shows the user, NET OFF, disk, vault, RAM, uptime and programs", flush=True)

    start = len(serial)
    session.type_command("gui")
    serial = session.wait_for([GUI_ENTER], start=start, timeout=timeout, label="M15 desktop entry")
    time.sleep(1.0)
    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        if dx or dy:
            session.send_monitor(f"mouse_move {dx} {dy}")
            pointer[0] += dx
            pointer[1] += dy
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    def step(needles: list[bytes], label: str, pause: float = 0.7) -> bytes:
        nonlocal serial
        start = len(serial)
        serial = session.wait_for(needles, start=start, timeout=timeout, label=label)
        if pause:
            time.sleep(pause)
        return serial

    start = len(serial)
    click_at(446, 30)
    serial = session.wait_for(
        [b"Desktop: opened Files (window 3)", b"Files: open dir /"],
        start=start, timeout=timeout, label="open Files as alice",
    )
    time.sleep(0.7)
    start = len(serial)
    click_at(850, 305)  # /home is row index 2 (bin, docs, home)
    serial = session.wait_for(
        [b"Files: open dir /home ("], start=start, timeout=timeout, label="open /home in Files",
    )
    time.sleep(0.6)
    start = len(serial)
    click_at(850, 305)  # rows: .., alice, bob
    serial = session.wait_for(
        [b"Files: error Cannot open /home/bob: Permission denied"],
        start=start, timeout=timeout, label="Files permission denial for /home/bob",
    )
    print("  ok - Files shows a clear permission denial for another user's home", flush=True)
    time.sleep(0.5)
    # The error message adds one 22 px line, so row 1 (alice) is now at y=305.
    click_at(850, 305)
    step([b"Files: open dir /home/alice ("], "open /home/alice in Files")

    start = len(serial)
    click_at(896, 574)  # New File
    serial = session.wait_for([b"Files: prompt new file"], start=start, timeout=timeout, label="Files new file prompt")
    session.type_text("m15.txt")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Files: Created file /home/alice/m15.txt"], start=len(serial) - 400, timeout=timeout, label="Files create file",
    )
    time.sleep(0.5)
    start = len(serial)
    click_at(980, 574)  # New Folder
    serial = session.wait_for([b"Files: prompt new folder"], start=start, timeout=timeout, label="Files new folder prompt")
    session.type_text("work")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Files: Created folder /home/alice/work"], start=len(serial) - 400, timeout=timeout, label="Files create folder",
    )
    time.sleep(0.5)

    # Selection: list is .., work, e.txt, f, m15.txt, note.txt, ro.txt.
    # Home resets to row 0; four Downs select m15.txt; rename via prompt.
    session.send_key("home")
    for _ in range(4):
        session.send_key("down")
    time.sleep(0.3)
    start = len(serial)
    click_at(1062, 574)  # Rename
    serial = session.wait_for([b"Files: prompt rename"], start=start, timeout=timeout, label="Files rename prompt")
    for _ in range(len("m15.txt")):
        session.send_key("backspace")
    session.type_text("renamed.txt")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Files: Renamed /home/alice/m15.txt to /home/alice/renamed.txt"],
        start=len(serial) - 500, timeout=timeout, label="Files rename apply",
    )
    time.sleep(0.5)
    # Select work (index 1) and delete it with the confirm step.
    session.send_key("home")
    session.send_key("down")
    time.sleep(0.3)
    start = len(serial)
    click_at(1132, 574)  # Delete
    serial = session.wait_for([b"Files: confirm delete"], start=start, timeout=timeout, label="Files delete confirm")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Files: deleted /home/alice/work"], start=len(serial) - 400, timeout=timeout, label="Files delete apply",
    )
    print("  ok - Files creates, renames and deletes files/folders with confirm and error messages", flush=True)
    time.sleep(0.5)

    # Open the read-only file with the keyboard selection (End -> ro.txt, Enter).
    session.send_key("end")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Files: open file /home/alice/ro.txt (16 bytes)"],
        start=len(serial) - 500, timeout=timeout, label="Files open read-only file",
    )
    time.sleep(0.6)
    start = len(serial)
    click_at(1076, 204)  # Edit button in viewer
    serial = session.wait_for(
        [
            b"Editor: read-only /home/alice/ro.txt",
            b"Editor: opened /home/alice/ro.txt (16 bytes)",
        ],
        start=start, timeout=timeout, label="open read-only file in Edit",
    )
    time.sleep(0.5)
    start = len(serial)
    session.send_key("ctrl-s")
    serial = session.wait_for(
        [b"Editor: save refused /home/alice/ro.txt: File is read-only"],
        start=start, timeout=timeout, label="Edit refuses to save read-only file",
    )
    start = len(serial)
    session.send_key("ctrl-f")
    serial = session.wait_for([b"Editor: prompt find"], start=start, timeout=timeout, label="Edit find prompt")
    session.type_text("alpha")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Editor: find alpha (2 matches)"], start=len(serial) - 300, timeout=timeout, label="Edit find count",
    )
    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for([b"Editor: prompt cancelled"], start=start, timeout=timeout, label="Esc cancels find prompt")
    start = len(serial)
    session.send_key("ctrl-g")
    serial = session.wait_for([b"Editor: prompt goto line"], start=start, timeout=timeout, label="Edit goto prompt")
    session.type_text("1")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Editor: goto line 1"], start=len(serial) - 300, timeout=timeout, label="Edit goto line",
    )
    start = len(serial)
    session.send_key("ctrl-shift-s")
    serial = session.wait_for([b"Editor: prompt save as"], start=start, timeout=timeout, label="Edit Save As prompt")
    for _ in range(len("/home/alice/ro.txt")):
        session.send_key("backspace")
    session.type_text("/home/alice/copy.txt")
    session.send_key("ret")
    serial = session.wait_for(
        [b"Editor: save as /home/alice/copy.txt (16 bytes)"],
        start=len(serial) - 600, timeout=timeout, label="Edit Save As apply",
    )
    print("  ok - Edit finds case-insensitively, goes to a line, refuses read-only save and saves a copy via Save As", flush=True)
    time.sleep(0.5)
    start = len(serial)
    click_at(718, 102)  # close Edit
    serial = session.wait_for(
        [b"Editor: closed /home/alice/copy.txt"], start=start, timeout=timeout, label="close Edit after Save As",
    )
    time.sleep(0.5)
    # Back to the Files list so the screenshot shows the folder list, toolbar
    # and highlighted selection beside the Status window.
    click_at(1158, 204)  # Back button in the Files viewer
    time.sleep(0.6)

    # Open Status/Privacy window and click Sync as a normal user: admin-only.
    start = len(serial)
    click_at(846, 30)  # Status top-bar button (6th)
    serial = session.wait_for(
        [b"Desktop: opened Status (window 5)"], start=start, timeout=timeout, label="open Status window",
    )
    time.sleep(0.8)
    start = len(serial)
    click_at(114, 533)  # Sync button in Status window
    serial = session.wait_for(
        [b"Sync: Permission denied (admin only)"],
        start=start, timeout=timeout, label="desktop Sync is admin-only",
    )
    print("  ok - Status window opens from the top bar and desktop Sync is admin-only for alice", flush=True)
    time.sleep(0.8)

    try:
        screenshot15_path.unlink()
    except FileNotFoundError:
        pass
    ppm_path = screenshot15_path.with_suffix(".ppm")
    try:
        ppm_path.unlink()
    except FileNotFoundError:
        pass
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    if (width, height) != (1280, 720):
        raise TestFailure(f"desktop 15 screendump is {width}x{height}, expected 1280x720")
    write_png(screenshot15_path, width, height, rgb)
    badge_region = crop_rgb(rgb, width, 900, 10, 1030, 46)
    if not has_color(badge_region, bytes((34, 48, 61))):
        raise TestFailure("desktop 15: top-bar NET OFF badge background was not drawn")
    status_region = crop_rgb(rgb, width, 40, 140, 600, 560)
    if not has_color(status_region, GUI_TITLE_BG) or not has_color(status_region, GUI_ACCENT):
        raise TestFailure("desktop 15: Status/Privacy window is not visible on the left")
    files_region = crop_rgb(rgb, width, 740, 140, 1210, 590)
    # Files is behind the active Status window, so its title bar has no ACCENT
    # line; check the window title bar and the highlighted list selection.
    if not has_color(files_region, GUI_TITLE_BG) or not has_color(files_region, GUI_BUTTON_ACTIVE_BG):
        raise TestFailure(
            "desktop 15: Files window with toolbar/selection is not visible on the right "
            f"(title_bar={has_color(files_region, GUI_TITLE_BG)}, "
            f"selection={has_color(files_region, GUI_BUTTON_ACTIVE_BG)})"
        )
    png_data = screenshot15_path.read_bytes() if screenshot15_path.is_file() else b""
    if not png_data.startswith(b"\x89PNG\r\n\x1a\n") or len(png_data) <= 5000:
        raise TestFailure(
            f"desktop 15 screenshot was not written as a valid PNG: {screenshot15_path} ({len(png_data)} bytes)"
        )
    print(f"Desktop 15 screenshot saved to {screenshot15_path}", flush=True)
    print("  ok - desktop 15 screendump shows the Status window, Files app and NET OFF badge", flush=True)

    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for([GUI_EXIT, PROMPT], start=start, timeout=timeout, label="leave M15 GUI")
    start = len(serial)
    session.type_command("cat /home/alice/copy.txt")
    serial = session.wait_for(
        [b"Alpha beta alpha", PROMPT], start=start, timeout=timeout, label="cat Save As copy after GUI",
    )
    session._check_fatal(session.serial())
    if disk_path.read_bytes() != baseline_raw:
        raise TestFailure("M15 GUI session changed the data disk without sync")
    print("  ok - Save As copy exists in memory and nothing touched the data disk without sync", flush=True)


def run_milestone15_admin_checks(
    session: QemuSession, timeout: float, disk_path: Path
) -> None:
    """Milestone 15: status/net text, clickable badge, desktop encrypted sync as owner."""
    session.wait_for(
        [b"Logged in as owner (uid 0, admin).", b"Aegis shell ready.", PROMPT],
        start=0, timeout=timeout, label="session 21 auto login as owner",
    )
    serial = session.serial()

    def command(text: str, needles: list[bytes], label: str) -> bytes:
        nonlocal serial
        start = len(serial)
        session.type_command(text)
        serial = session.wait_for(
            needles + [PROMPT], start=start, timeout=timeout, label=label
        )
        time.sleep(0.2)
        return serial

    command(
        "status",
        [
            b"User: owner (admin)",
            b"Network: off (NET OFF)",
            b"Vault: encrypted (unlocked)",
            b"Disk:",
            b"Last sync: not this session",
        ],
        "owner status shows NET OFF by default",
    )
    command("net on", [b"Networking on."], "net on")
    command(
        "status",
        [b"Network: on (NET ON) IP 10.0.2.15/24 gateway 10.0.2.2 DNS 10.0.2.3"],
        "status updates to NET ON with IP/gateway/DNS",
    )
    print("  ok - status reports NET OFF at boot and updates to NET ON with IP/gateway/DNS after net on", flush=True)
    command("write /sync.txt desktop sync check", [b"Wrote"], "write file before desktop sync")

    start = len(serial)
    session.type_command("gui")
    serial = session.wait_for([GUI_ENTER], start=start, timeout=timeout, label="M15 admin desktop entry")
    time.sleep(1.0)
    pointer = [640, 360]

    def click_at(x: int, y: int) -> None:
        dx = x - pointer[0]
        dy = y - pointer[1]
        while dx or dy:
            step_x = max(-150, min(150, dx))
            step_y = max(-150, min(150, dy))
            session.send_monitor(f"mouse_move {step_x} {step_y}")
            dx -= step_x
            dy -= step_y
        pointer[0] = x
        pointer[1] = y
        session.send_monitor("mouse_button 1")
        session.send_monitor("mouse_button 0")

    # Click the network badge: it must open the Status window.
    start = len(serial)
    click_at(977, 28)
    serial = session.wait_for(
        [b"Desktop: opened Status (window 3)"],
        start=start, timeout=timeout, label="network badge opens Status",
    )
    time.sleep(0.8)
    ppm_path = Path(session.workdir) / "badge-on.ppm"
    session.screendump(ppm_path)
    width, height, rgb = read_ppm(ppm_path)
    badge_region = crop_rgb(rgb, width, 900, 10, 1030, 46)
    if not has_color(badge_region, bytes((122, 90, 18))):
        raise TestFailure("M15 badge: NET ON gold badge was not drawn after net on")
    print("  ok - the top-bar badge is clickable, opens Status and changes to NET ON after net on", flush=True)

    start = len(serial)
    click_at(114, 533)  # Sync button
    serial = session.wait_for(
        [b"Sync: Synced filesystem to data disk:", b"encrypted format v2"],
        start=start, timeout=timeout, label="desktop Sync success as owner",
    )
    print("  ok - desktop Sync writes the encrypted filesystem and reports success", flush=True)
    time.sleep(0.5)
    start = len(serial)
    session.send_key("esc")
    serial = session.wait_for([GUI_EXIT, PROMPT], start=start, timeout=timeout, label="leave M15 admin GUI")
    command(
        "status",
        [b"Last sync: Synced filesystem to data disk:"],
        "status shows the sync notice",
    )
    session._check_fatal(session.serial())
    raw = disk_path.read_bytes()
    if b"desktop sync check" in raw or b"/sync.txt" in raw:
        raise TestFailure("M15 admin sync: raw data disk contains plaintext file text or name")
    if not raw.startswith(b"AEGISFS2"):
        raise TestFailure("M15 admin sync: raw data disk does not start with AEGISFS2")
    print("  ok - Status shows the sync notice and the raw synced disk is encrypted with no plaintext", flush=True)


def run_milestone15_reboot_checks(session: QemuSession, timeout: float) -> None:
    """Milestone 15: reboot after desktop Sync keeps the saved file."""
    session.wait_for(
        [b"Logged in as owner (uid 0, admin).", b"Aegis shell ready.", PROMPT],
        start=0, timeout=timeout, label="session 22 reboot auto login as owner",
    )
    serial = session.serial()
    start = len(serial)
    session.type_command("cat /sync.txt")
    serial = session.wait_for(
        [b"desktop sync check", PROMPT], start=start, timeout=timeout, label="reboot keeps desktop-synced file",
    )
    start = len(serial)
    session.type_command("status")
    serial = session.wait_for(
        [b"Vault: encrypted (unlocked)", b"User: owner (admin)", PROMPT],
        start=start, timeout=timeout, label="reboot status after desktop sync",
    )
    session._check_fatal(session.serial())
    print("  ok - after reboot the file saved by desktop Sync is still present on the encrypted disk", flush=True)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Headless QEMU serial acceptance test for Aegis."
    )
    parser.add_argument(
        "--image",
        help="BIOS disk image to boot. If omitted, build the repo and ask the runner.",
    )
    parser.add_argument(
        "--qemu",
        help="Path to qemu-system-x86_64 (default: $QEMU, PATH, ~/.local/bin).",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=20.0,
        help="Seconds to wait for each boot or command step (default: 20).",
    )
    parser.add_argument(
        "--keep-serial",
        metavar="PATH",
        help="Copy the captured serial logs to PATH, even when the test fails.",
    )
    parser.add_argument(
        "--data-disk",
        metavar="PATH",
        help=(
            "Use this data disk image (create it as a fresh 2 MiB image if it "
            "does not exist) instead of a temporary one."
        ),
    )
    parser.add_argument(
        "--screenshot",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 7 desktop screenshot as PNG at PATH "
            "(default: build/desktop.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot8",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 8 desktop apps screenshot as PNG at PATH "
            "(default: build/desktop8.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot9",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 9 editor screenshot as PNG at PATH "
            "(default: build/desktop9.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot11",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 11 net status console screenshot as PNG at PATH "
            "(default: build/net11.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot12",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 12 GUI Terminal user-program screenshot as PNG at "
            "PATH (default: build/desktop12.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot13",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 13 GUI Terminal user/permission screenshot as PNG at "
            "PATH (default: build/desktop13.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot14",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 14 GUI Terminal pipeline/ps screenshot as PNG at "
            "PATH (default: build/desktop14.png in the repository)."
        ),
    )
    parser.add_argument(
        "--screenshot15",
        metavar="PATH",
        default=None,
        help=(
            "Save the milestone 15 desktop Status/Files/badge screenshot as PNG at "
            "PATH (default: build/desktop15.png in the repository)."
        ),
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.timeout <= 0:
        print("FAIL: --timeout must be greater than zero")
        return 1

    env = build_env()
    if args.screenshot:
        screenshot_path = Path(args.screenshot).expanduser()
        if not screenshot_path.is_absolute():
            screenshot_path = (Path.cwd() / screenshot_path).resolve()
    else:
        screenshot_path = ROOT / "build" / "desktop.png"
    if args.screenshot8:
        screenshot8_path = Path(args.screenshot8).expanduser()
        if not screenshot8_path.is_absolute():
            screenshot8_path = (Path.cwd() / screenshot8_path).resolve()
    else:
        screenshot8_path = ROOT / "build" / "desktop8.png"
    if args.screenshot9:
        screenshot9_path = Path(args.screenshot9).expanduser()
        if not screenshot9_path.is_absolute():
            screenshot9_path = (Path.cwd() / screenshot9_path).resolve()
    else:
        screenshot9_path = ROOT / "build" / "desktop9.png"
    if args.screenshot11:
        screenshot11_path = Path(args.screenshot11).expanduser()
        if not screenshot11_path.is_absolute():
            screenshot11_path = (Path.cwd() / screenshot11_path).resolve()
    else:
        screenshot11_path = ROOT / "build" / "net11.png"
    if args.screenshot12:
        screenshot12_path = Path(args.screenshot12).expanduser()
        if not screenshot12_path.is_absolute():
            screenshot12_path = (Path.cwd() / screenshot12_path).resolve()
    else:
        screenshot12_path = ROOT / "build" / "desktop12.png"
    if args.screenshot13:
        screenshot13_path = Path(args.screenshot13).expanduser()
        if not screenshot13_path.is_absolute():
            screenshot13_path = (Path.cwd() / screenshot13_path).resolve()
    else:
        screenshot13_path = ROOT / "build" / "desktop13.png"
    if args.screenshot14:
        screenshot14_path = Path(args.screenshot14).expanduser()
        if not screenshot14_path.is_absolute():
            screenshot14_path = (Path.cwd() / screenshot14_path).resolve()
    else:
        screenshot14_path = ROOT / "build" / "desktop14.png"
    if args.screenshot15:
        screenshot15_path = Path(args.screenshot15).expanduser()
        if not screenshot15_path.is_absolute():
            screenshot15_path = (Path.cwd() / screenshot15_path).resolve()
    else:
        screenshot15_path = ROOT / "build" / "desktop15.png"
    workdir: Path | None = None
    session: QemuSession | None = None
    host_servers: HostNetServers | None = None
    active_label: str | None = None
    completed_serials: list[tuple[str, bytes]] = []
    serial_data = b""
    qemu_data = b""
    try:
        user_dir = build_user_programs(env)
        if args.image:
            image = Path(args.image).expanduser()
            if not image.is_absolute():
                image = (Path.cwd() / image).resolve()
            if not image.is_file():
                raise TestFailure(f"BIOS disk image does not exist: {image}")
        else:
            image = locate_image(env)

        qemu = find_qemu(args.qemu, env)
        print(f"Image:  {image}", flush=True)
        print(f"QEMU:   {qemu}", flush=True)

        workdir = Path(tempfile.mkdtemp(prefix="aegis-qemu-test-"))
        if args.data_disk:
            data_disk = Path(args.data_disk).expanduser()
            if not data_disk.is_absolute():
                data_disk = (Path.cwd() / data_disk).resolve()
            if not data_disk.is_file():
                create_data_disk(data_disk)
        else:
            data_disk = workdir / "data.img"
            create_data_disk(data_disk)
        print(f"Data:   {data_disk}", flush=True)

        # Session 1: first boot with a fresh zeroed data disk. Run milestone
        # 2 to 5 checks plus disk and sync checks.
        active_label = "first boot with data disk"
        session = QemuSession(
            qemu, image, workdir, data_disk=data_disk, hook_passphrase=True
        )
        session.start()
        # The HMP socket is created asynchronously by QEMU. Connect before the
        # checks start so the first sendkey can go through.
        session._connect_monitor(min(args.timeout, 10.0))
        run_checks(session, args.timeout, data_disk=True)
        serial_data = session.serial()
        qemu_data = session.qemu_output()
        completed_serials.append((active_label, serial_data))
        session.close()
        session = None

        # Session 2: reboot with the same data disk. The saved file must come
        # back, then format warning and confirmation are checked.
        active_label = "reboot with saved data disk"
        reboot_dir = workdir / "reboot"
        reboot_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, reboot_dir, data_disk=data_disk, hook_passphrase=True
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_reboot_checks(session, args.timeout)
        reboot_serial = session.serial()
        session._check_fatal(reboot_serial)
        completed_serials.append((active_label, reboot_serial))
        session.close()
        session = None

        # Session 3: boot with no data disk. Aegis must stay usable and explain
        # why persistence is unavailable.
        active_label = "boot with no data disk"
        nodisk_dir = workdir / "nodisk"
        nodisk_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(qemu, image, nodisk_dir, data_disk=None)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_no_disk_checks(session, args.timeout)
        nodisk_serial = session.serial()
        session._check_fatal(nodisk_serial)
        completed_serials.append((active_label, nodisk_serial))
        session.close()
        session = None

        # Session 4: milestone 7 desktop GUI. A fresh boot starts the mouse at
        # the screen centre. Check screendumps for colours, z-order, drag, close
        # and cursor movement, then leave with Esc and check the shell again.
        active_label = "desktop GUI session"
        gui_dir = workdir / "gui"
        gui_dir.mkdir(parents=True, exist_ok=True)
        gui_data = gui_dir / "data.img"
        create_data_disk(gui_data)
        session = QemuSession(qemu, image, gui_dir, data_disk=gui_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_gui_checks(session, args.timeout, screenshot_path)
        gui_serial = session.serial()
        session._check_fatal(gui_serial)
        completed_serials.append((active_label, gui_serial))
        session.close()
        session = None

        # Session 5: milestone 8 desktop apps. Terminal and Files are opened
        # from the top bar and checked with serial hooks and screendumps.
        active_label = "desktop apps session"
        apps_dir = workdir / "apps"
        apps_dir.mkdir(parents=True, exist_ok=True)
        apps_data = apps_dir / "data.img"
        create_data_disk(apps_data)
        session = QemuSession(qemu, image, apps_dir, data_disk=apps_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_apps_checks(session, args.timeout, screenshot8_path)
        apps_serial = session.serial()
        session._check_fatal(apps_serial)
        completed_serials.append((active_label, apps_serial))
        session.close()
        session = None

        # Session 6: milestone 9 desktop editor. A file is opened from Files
        # with the Edit button, typed into, saved with Ctrl+S and reopened;
        # the discard prompt and Esc cancel are checked, then cat after Esc.
        active_label = "desktop editor session"
        editor_dir = workdir / "editor"
        editor_dir.mkdir(parents=True, exist_ok=True)
        editor_data = editor_dir / "data.img"
        create_data_disk(editor_data)
        session = QemuSession(qemu, image, editor_dir, data_disk=editor_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_editor_checks(session, args.timeout, screenshot9_path)
        editor_serial = session.serial()
        session._check_fatal(editor_serial)
        completed_serials.append((active_label, editor_serial))
        session.close()
        session = None

        # Session 7: milestone 10 encryption setup. A fresh disk starts
        # unencrypted; the first sync prompts for a new passphrase and writes an
        # encrypted format v2 image.
        active_label = "encryption setup session"
        enc_dir = workdir / "encryption"
        enc_dir.mkdir(parents=True, exist_ok=True)
        enc_data = enc_dir / "data.img"
        create_data_disk(enc_data)
        session = QemuSession(qemu, image, enc_dir, data_disk=enc_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_encryption_setup_checks(session, args.timeout)
        enc_serial = session.serial()
        session._check_fatal(enc_serial)
        if b"correct horse battery" in enc_serial:
            raise TestFailure(
                "encryption setup: the passphrase appeared in the serial log"
            )
        completed_serials.append((active_label, enc_serial))
        session.close()
        session = None
        raw_first = enc_data.read_bytes()
        check_encrypted_raw(
            raw_first,
            label="encryption setup",
            hidden_needles=[b"top secret", b"secret.txt", b"correct horse battery"],
        )
        print(
            "  ok - the raw data disk starts with the AEGISFS2 magic and format version 2",
            flush=True,
        )
        print(
            "  ok - the raw data disk does not contain the file text, file name or passphrase",
            flush=True,
        )

        # Session 8: unlock the encrypted disk (wrong passphrase rejected, right
        # passphrase restores the file) and change the passphrase with passwd.
        active_label = "encryption unlock and passwd session"
        enc2_dir = workdir / "encryption-unlock"
        enc2_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(qemu, image, enc2_dir, data_disk=enc_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_encryption_unlock_checks(session, args.timeout)
        enc2_serial = session.serial()
        session._check_fatal(enc2_serial)
        for secret in (
            b"wrong pass phrase",
            b"correct horse battery",
            b"new strong secret",
        ):
            if secret in enc2_serial:
                raise TestFailure(
                    "encryption unlock: a passphrase appeared in the serial log"
                )
        completed_serials.append((active_label, enc2_serial))
        session.close()
        session = None
        raw_second = enc_data.read_bytes()
        check_encrypted_raw(
            raw_second,
            label="passwd",
            hidden_needles=[
                b"top secret",
                b"secret.txt",
                b"correct horse battery",
                b"new strong secret",
            ],
        )
        if raw_second[24:40] == raw_first[24:40]:
            raise TestFailure("passwd: the salt in the header did not change")
        if raw_second[40:52] == raw_first[40:52]:
            raise TestFailure("passwd: the nonce in the header did not change")
        print(
            "  ok - passwd writes an encrypted disk with a new salt and nonce and no plaintext",
            flush=True,
        )

        # Session 9: after passwd, the old passphrase fails and the new one
        # unlocks the disk and restores the file.
        active_label = "encryption new passphrase session"
        enc3_dir = workdir / "encryption-new-passphrase"
        enc3_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(qemu, image, enc3_dir, data_disk=enc_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_encryption_new_passphrase_checks(session, args.timeout)
        enc3_serial = session.serial()
        session._check_fatal(enc3_serial)
        completed_serials.append((active_label, enc3_serial))
        session.close()
        session = None

        # Session 10: three wrong passphrases lock the disk; format confirm and
        # a new sync with a new passphrase recover it.
        active_label = "encryption lockout and format session"
        enc4_dir = workdir / "encryption-lockout"
        enc4_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(qemu, image, enc4_dir, data_disk=enc_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_encryption_lockout_checks(session, args.timeout)
        enc4_serial = session.serial()
        session._check_fatal(enc4_serial)
        completed_serials.append((active_label, enc4_serial))
        session.close()
        session = None
        raw_after_format = enc_data.read_bytes()
        check_encrypted_raw(
            raw_after_format,
            label="lockout and format",
            hidden_needles=[
                b"top secret",
                b"secret.txt",
                b"new strong secret",
                b"fresh start pass",
            ],
        )
        print(
            "  ok - after lockout and format the new encrypted disk holds no old plaintext or passphrases",
            flush=True,
        )

        # Session 11: a legacy unencrypted v1 image loads with a notice and is
        # encrypted on the next sync.
        active_label = "legacy v1 migration session"
        legacy_dir = workdir / "legacy"
        legacy_dir.mkdir(parents=True, exist_ok=True)
        legacy_data = legacy_dir / "data.img"
        write_legacy_v1_disk(legacy_data)
        session = QemuSession(qemu, image, legacy_dir, data_disk=legacy_data)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_legacy_v1_checks(session, args.timeout)
        legacy_serial = session.serial()
        session._check_fatal(legacy_serial)
        completed_serials.append((active_label, legacy_serial))
        session.close()
        session = None
        legacy_raw = legacy_data.read_bytes()
        check_encrypted_raw(
            legacy_raw,
            label="legacy migration",
            hidden_needles=[b"old v1 secret", b"legacy pass phrase"],
        )
        print(
            "  ok - after migration the raw disk is encrypted format v2 without the old plaintext",
            flush=True,
        )

        # Session 12: milestone 11 networking with privacy defaults, with a
        # host-side e1000 NIC (QEMU user networking) and local Python servers.
        active_label = "network stack session"
        net_dir = workdir / "network"
        net_dir.mkdir(parents=True, exist_ok=True)
        net_data = net_dir / "data.img"
        create_data_disk(net_data)
        net_raw_before = net_data.read_bytes()
        host_servers = HostNetServers()
        host_servers.start()
        session = QemuSession(qemu, image, net_dir, data_disk=net_data, nic=True)
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_network_checks(session, args.timeout, screenshot11_path, host_servers)
        net_serial = session.serial()
        session._check_fatal(net_serial)
        completed_serials.append((active_label, net_serial))
        session.close()
        session = None
        host_servers.stop()
        host_servers = None
        net_raw_after = net_data.read_bytes()
        if net_raw_after != net_raw_before:
            raise TestFailure(
                "network session: the data disk changed although no sync was run"
            )
        for marker in (b"AEGIS_HTTP_OK", b"hello-udp-aegis", b"GET /hello", b"aegis.test"):
            if marker in net_raw_after:
                raise TestFailure(
                    f"network session: the raw data disk contains network text {marker!r}"
                )
        print(
            "  ok - network traffic and received data did not touch the data disk (no sync was run)",
            flush=True,
        )

        # Session 13: milestone 12 ELF user programs loaded from AegisFS.
        active_label = "ELF user program session"
        prog_dir = workdir / "user-programs"
        prog_dir.mkdir(parents=True, exist_ok=True)
        prog_data = prog_dir / "data.img"
        create_data_disk(prog_data)
        prog_raw_before = prog_data.read_bytes()
        session = QemuSession(
            qemu, image, prog_dir, data_disk=prog_data, programs=user_dir
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_user_program_checks(session, args.timeout)
        prog_serial = session.serial()
        session._check_fatal(prog_serial)
        completed_serials.append((active_label, prog_serial))
        session.close()
        session = None
        prog_raw_after = prog_data.read_bytes()
        if prog_raw_after != prog_raw_before:
            raise TestFailure(
                "user program session: the data disk changed although no sync was run"
            )
        for marker in (b"Hello from Aegis user program", b"ELF cat reads this file", b"not an elf"):
            if marker in prog_raw_after:
                raise TestFailure(
                    f"user program session: the raw data disk contains text {marker!r}"
                )
        print(
            "  ok - uploaded ELF programs, their output and received data did not touch the data disk (no sync was run)",
            flush=True,
        )

        # Session 14: milestone 12 GUI Terminal running a user ELF program.
        active_label = "GUI user program session"
        gui_user_dir = workdir / "gui-user-program"
        gui_user_dir.mkdir(parents=True, exist_ok=True)
        gui_user_data = gui_user_dir / "data.img"
        create_data_disk(gui_user_data)
        session = QemuSession(
            qemu, image, gui_user_dir, data_disk=gui_user_data, programs=user_dir
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_gui_user_checks(session, args.timeout, screenshot12_path)
        gui_user_serial = session.serial()
        session._check_fatal(gui_user_serial)
        completed_serials.append((active_label, gui_user_serial))
        session.close()
        session = None

        # Session 15: milestone 13 accounts, login, permissions and encrypted sync.
        active_label = "user accounts and permissions session"
        users_dir = workdir / "users"
        users_dir.mkdir(parents=True, exist_ok=True)
        users_data = users_dir / "data.img"
        create_data_disk(users_data)
        session = QemuSession(
            qemu, image, users_dir, data_disk=users_data, hook_passphrase=True,
            programs=user_dir,
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_user_login_permission_checks(session, args.timeout, users_data)
        users_serial = session.serial()
        session._check_fatal(users_serial)
        completed_serials.append((active_label, users_serial))
        session.close()
        session = None
        users_raw = users_data.read_bytes()
        check_encrypted_raw(
            users_raw,
            label="user accounts and permissions",
            hidden_needles=[
                b"alicepw", b"alicepw2", b"bobpw", b"ownerpw", b"wrongpw", b"badpw",
                b"bob secret text", b"alice own note", b"shared text for bob",
                b"private.txt", b"note.txt", b"/home/bob", b"alice", b"bob",
            ],
        )
        for secret in M13_PASSWORDS:
            if secret.encode() in users_serial:
                raise TestFailure(
                    f"user session: plaintext password {secret!r} appeared in serial log"
                )
        print(
            "  ok - raw disk after sync is AEGISFS2 v2 encrypted and contains no passwords, user names or file text",
            flush=True,
        )

        # Session 16: reboot the same encrypted disk; log in with keyboard input.
        active_label = "user accounts reboot session"
        persist_dir = workdir / "users-reboot"
        persist_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, persist_dir, data_disk=users_data, hook_passphrase=True
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_user_persistence_checks(session, args.timeout)
        persist_serial = session.serial()
        session._check_fatal(persist_serial)
        completed_serials.append((active_label, persist_serial))
        session.close()
        session = None
        persist_raw = users_data.read_bytes()
        if persist_raw != users_raw:
            raise TestFailure("user reboot session changed the data disk without sync")
        print(
            "  ok - user reboot session did not change the data disk without sync",
            flush=True,
        )

        # Session 17: milestone 13 GUI screenshot as alice, auto-login via hooks.
        active_label = "GUI user login session"
        gui_login_dir = workdir / "gui-user-login"
        gui_login_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, gui_login_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="alice", hook_password="alicepw2",
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_gui_login_checks(session, args.timeout, screenshot13_path)
        gui_login_serial = session.serial()
        session._check_fatal(gui_login_serial)
        completed_serials.append((active_label, gui_login_serial))
        session.close()
        session = None
        if users_data.read_bytes() != users_raw:
            raise TestFailure("GUI user login session changed the data disk without sync")

        # Session 18: milestone 14 processes, pipes, redirection, jobs and perms.
        active_label = "processes and pipeline session"
        proc_dir = workdir / "processes"
        proc_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, proc_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="owner", hook_password="ownerpw", programs=user_dir,
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_process_controls_checks(session, args.timeout, users_data)
        proc_serial = session.serial()
        session._check_fatal(proc_serial)
        completed_serials.append((active_label, proc_serial))
        session.close()
        session = None
        if any(secret.encode() in proc_serial for secret in M13_PASSWORDS):
            raise TestFailure("process session: plaintext password appeared in serial log")
        proc_raw = users_data.read_bytes()
        check_encrypted_raw(
            proc_raw,
            label="processes and pipeline",
            hidden_needles=[b"bobpw", b"alicepw2", b"ownerpw", b"bob secret", b"bob secret text"],
        )
        print("  ok - synced data disk is still encrypted with no password or file text", flush=True)

        # Session 19: milestone 14 GUI Terminal pipeline/redirection/ps screenshot.
        active_label = "GUI pipeline session"
        gui_pipe_dir = workdir / "gui-pipeline"
        gui_pipe_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, gui_pipe_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="alice", hook_password="alicepw2",
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_gui_pipeline_checks(session, args.timeout, screenshot14_path, users_data)
        gui_pipe_serial = session.serial()
        session._check_fatal(gui_pipe_serial)
        completed_serials.append((active_label, gui_pipe_serial))
        session.close()
        session = None

        # Session 20: milestone 15 Files permissions/actions, Edit find/goto/
        # Save As/read-only, Status window and desktop 15 screenshot as alice.
        active_label = "milestone 15 GUI apps and status session"
        m15_gui_dir = workdir / "m15-gui"
        m15_gui_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, m15_gui_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="alice", hook_password="alicepw2",
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_milestone15_gui_checks(session, args.timeout, screenshot15_path, users_data)
        m15_gui_serial = session.serial()
        session._check_fatal(m15_gui_serial)
        completed_serials.append((active_label, m15_gui_serial))
        session.close()
        session = None

        # Session 21: milestone 15 status/net text, clickable badge and desktop
        # encrypted Sync as owner.
        active_label = "milestone 15 admin status and desktop sync session"
        m15_admin_dir = workdir / "m15-admin"
        m15_admin_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, m15_admin_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="owner", hook_password="ownerpw", nic=True,
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_milestone15_admin_checks(session, args.timeout, users_data)
        m15_admin_serial = session.serial()
        session._check_fatal(m15_admin_serial)
        completed_serials.append((active_label, m15_admin_serial))
        session.close()
        session = None
        m15_raw = users_data.read_bytes()
        check_encrypted_raw(
            m15_raw,
            label="desktop sync",
            hidden_needles=[b"desktop sync check", b"/sync.txt", b"alice own note"],
        )

        # Session 22: reboot after desktop Sync; the saved file must come back.
        active_label = "milestone 15 desktop sync reboot session"
        m15_reboot_dir = workdir / "m15-reboot"
        m15_reboot_dir.mkdir(parents=True, exist_ok=True)
        session = QemuSession(
            qemu, image, m15_reboot_dir, data_disk=users_data, hook_passphrase=True,
            hook_user="owner", hook_password="ownerpw",
        )
        session.start()
        session._connect_monitor(min(args.timeout, 10.0))
        run_milestone15_reboot_checks(session, args.timeout)
        m15_reboot_serial = session.serial()
        session._check_fatal(m15_reboot_serial)
        completed_serials.append((active_label, m15_reboot_serial))
        session.close()
        session = None
        if users_data.read_bytes() != m15_raw:
            raise TestFailure("M15 reboot session changed the data disk without sync")

        return_code = 0
        print(
            "PASS: Aegis booted in headless QEMU and passed all serial shell checks "
            "(including data-disk persistence, encryption at rest, privacy-default networking "
            "with a real e1000 NIC, desktop GUI, desktop apps, editor, ELF user programs "
            "loaded from AegisFS with ps, kill, faults and memory cleanup, and milestone 13 "
            "accounts, login, file permissions and encrypted persistence, plus milestone 14 fork/exec/waitpid/kill, signals, pipes, redirection, jobs and process listing)"
        )
    except TestFailure as exc:
        if session is not None:
            serial_data = session.serial()
            qemu_data = session.qemu_output()
        if active_label:
            print(f"FAIL: [{active_label}] {exc}")
        else:
            print(f"FAIL: {exc}")
        if serial_data:
            print("--- serial output tail ---")
            print(tail_text(serial_data))
        if qemu_data:
            tail = tail_text(qemu_data, 1500)
            if tail:
                print("--- qemu output tail ---")
                print(tail)
        return_code = 1
    except KeyboardInterrupt:
        if session is not None:
            serial_data = session.serial()
        print("FAIL: interrupted by user")
        return_code = 130
    finally:
        if args.keep_serial:
            try:
                destination = Path(args.keep_serial).expanduser()
                logs = list(completed_serials)
                if session is not None:
                    current = session.serial()
                    if current:
                        logs.append((active_label or "current session", current))
                if logs:
                    combined = b""
                    for label, data in logs:
                        combined += f"===== {label} =====\n".encode("utf-8")
                        combined += data
                        if data and not data.endswith(b"\n"):
                            combined += b"\n"
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    destination.write_bytes(combined)
                    print(f"Serial log saved to {destination}", flush=True)
                else:
                    print(f"No serial log was captured; {destination} was not written")
            except OSError as exc:
                print(f"WARNING: could not save serial log: {exc}", file=sys.stderr)
        if session is not None:
            session.close()
        if host_servers is not None:
            host_servers.stop()
        if workdir is not None:
            shutil.rmtree(workdir, ignore_errors=True)
    return return_code


if __name__ == "__main__":
    sys.exit(main())
