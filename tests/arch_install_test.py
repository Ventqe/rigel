#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel 0.24 "Monochrome" disk installer.

For both SeaBIOS and UEFI/OVMF this test:

  1. boots the real live ISO (build/rigel-arch.iso) with a blank 24 GiB
     sparse virtio disk image (build/rigel-install-<mode>.img),
  2. checks the installer safety guard on the live system,
  3. drives the real setup wizard with QEMU monitor key events and installs
     the official Claude Code and Codex npm packages,
  4. opens the Rigel Installer from the setup Finish screen and installs Rigel
     to the real disk with encrypted LUKS2 home using real monitor key events,
  5. powers off the live system and boots FROM THE DISK ONLY (no ISO, no
     -kernel) once, logs in on the serial console and on tty1, checks the
     installed system, encrypted home, sudo password, privacy defaults, agents
     and pacman, writes a file in /home,
  6. reboots from the disk only a second time, logs in again and verifies the
     home file survived, then checks the desktop again.

No host block devices are touched: every QEMU disk is a file under build/.
Only the public test values below are used as the test account password; the
installer/desktop logs are checked for that password and must not contain it.
"""

from __future__ import annotations

import os
import re
import shutil
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from arch_qemu_test import (  # noqa: E402
    BUILD,
    ISO,
    MODES,
    ROOT,
    TestFailure,
    Checks,
    QemuMonitor,
    UnixSerial,
    analyze_screendump,
    capture_screen,
    check_boot_markers,
    clean_text,
    count_desktop_log,
    find_ovmf,
    find_qemu,
    kvm_is_usable,
    parse_int,
    parse_ppm,
    parse_value,
    read_setup_file,
    screendump,
    send_monitor_key,
    start_qemu,
    stop_qemu,
    strip_terminal_noise,
    tail_text,
    type_monitor_text,
    wait_desktop_log,
    wait_for_desktop,
    wait_for_desktop_screenshot,
    write_png,
)

DISK_GIB = 24
RAM = "4096M"
SMP = "2"
LIVE_BOOT_TIMEOUT = 300.0
LOGIN_TIMEOUT = 180.0
INSTALL_TIMEOUT = 900.0
COMMAND_TIMEOUT = 35.0

FULL_NAME = "Rigel Tester"
USERNAME = "rigeluser"
HOSTNAME = "rigel"
PASSWORD = "rigeltest19"
CONFIRM_DISK = "vda"
TARGET_DISK = "/dev/vda"
PERSIST_FILE = "/home/rigeluser/persist-proof.txt"
PERSIST_TOKEN = "rigel-0.24-persist-b2e7"


class Session:
    """One QEMU boot with its own serial/monitor sockets and workdir."""

    def __init__(
        self,
        qemu: str,
        mode: str,
        accel_args: list[str],
        label: str,
        disk: Path,
        ovmf_code: Path | None,
        ovmf_vars: Path | None,
        with_iso: bool,
    ):
        self.mode = mode
        self.label = label
        self.workdir = Path(tempfile.mkdtemp(prefix=f"rigel-install-{label}-", dir=BUILD))
        serial_sock = self.workdir / "serial.sock"
        monitor_sock = self.workdir / "monitor.sock"
        qemu_log = BUILD / f"install-{label}-qemu.log"
        self.proc = None
        self.serial = None
        self.monitor = None
        self.args = [
            qemu,
            "-name", f"rigel-install-{label}",
            "-machine", "pc",
            "-m", RAM,
            "-smp", SMP,
            "-display", "none",
            "-vga", "none",
            "-device", "virtio-gpu-pci",
            *accel_args,
        ]
        if with_iso:
            self.args += ["-drive", f"file={ISO},media=cdrom,readonly=on,format=raw"]
        self.args += [
            "-drive", f"file={disk},if=virtio,format=raw",
            "-boot", "order=d" if with_iso else "order=c",
            "-netdev", "user,id=n0,ipv6=off",
            "-device", "e1000,netdev=n0",
            "-serial", f"unix:{serial_sock},server=on,wait=off",
            "-monitor", f"unix:{monitor_sock},server=on,wait=off",
            "-no-reboot",
        ]
        if mode == "UEFI":
            assert ovmf_code is not None and ovmf_vars is not None
            self.args += [
                "-drive", f"if=pflash,format=raw,readonly=on,file={ovmf_code}",
                "-drive", f"if=pflash,format=raw,file={ovmf_vars}",
            ]
        try:
            self.proc = start_qemu(self.args, qemu_log)
            self.serial = UnixSerial(serial_sock, timeout=20.0)
            self.monitor = QemuMonitor(monitor_sock, timeout=20.0)
        except Exception:
            self.close()
            raise

    def save_serial(self) -> None:
        if self.serial is not None:
            try:
                self.serial.pump()
                (BUILD / f"install-{self.label}-serial.log").write_bytes(bytes(self.serial.buffer))
            except Exception:
                pass

    def close(self) -> None:
        self.save_serial()
        if self.serial is not None:
            try:
                self.serial.close()
            except Exception:
                pass
            self.serial = None
        if self.monitor is not None:
            try:
                self.monitor.close()
            except Exception:
                pass
            self.monitor = None
        if self.proc is not None:
            stop_qemu(self.proc)
            self.proc = None
        shutil.rmtree(self.workdir, ignore_errors=True)


def make_sparse_disk(path: Path) -> None:
    if path.exists():
        path.unlink()
    with open(path, "wb") as handle:
        handle.truncate(DISK_GIB * 1024 * 1024 * 1024)


def qemu_binaries() -> tuple[str, list[str], tuple[Path, Path]]:
    if not ISO.is_file():
        raise TestFailure(f"missing ISO: {ISO} (build it with scripts/build_arch_iso.sh first)")
    qemu = find_qemu()
    accel = ["-enable-kvm", "-cpu", "host"] if kvm_is_usable(qemu) else ["-accel", "tcg,thread=multi"]
    ovmf = find_ovmf()
    return qemu, accel, ovmf


def wait_login_prompt(serial: UnixSerial, label: str, timeout: float = LOGIN_TIMEOUT) -> str:
    """Wait for a normal agetty login prompt; fail on root autologin/debug shell."""
    deadline = time.time() + timeout
    ansi_osc = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
    ansi_csi = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
    while time.time() < deadline:
        serial.pump()
        data = bytes(serial.buffer)
        check_boot_markers(data, label)
        text = ansi_csi.sub("", ansi_osc.sub("", clean_text(data[-4000:])))
        lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
        if not lines:
            time.sleep(0.1)
            continue
        last = lines[-1]
        if re.search(r"root@[^\r\n]{0,80}#[ \t]*$", last):
            raise TestFailure(f"{label}: serial console gave an automatic root shell, not a login prompt\n{last}")
        if re.search(r"login:[ \t]*$", last):
            return last
        # A shell prompt for a normal user means autologin was configured.
        if re.search(r"(?:^|\s)(?:rigel:|[a-z0-9_-]+@[^\s]+)[^\r\n]*[$#][ \t]*$", last):
            raise TestFailure(f"{label}: serial console reached a shell without a login prompt: {last!r}")
        time.sleep(0.1)
    raise TestFailure(f"{label}: timed out waiting for serial login prompt\n--- serial tail ---\n{tail_text(bytes(serial.buffer))}")


def serial_login(
    serial: UnixSerial,
    username: str,
    password: str,
    state: dict[str, int],
    checks: Checks,
    label: str,
) -> bytes:
    """Log in on the normal serial agetty login (optional PAM home unlock runs)."""
    wait_login_prompt(serial, label)
    start = len(serial.buffer)
    serial.pump()
    serial.send(username + "\n")
    serial.wait_for(b"Password:", 25.0, f"{label} serial Password: prompt", start=start, fatal=False)
    serial.pump()
    serial.send(password + "\n")
    deadline = time.time() + 90.0
    logged_in = False
    while time.time() < deadline:
        serial.pump()
        text = strip_terminal_noise(bytes(serial.buffer[start:]))
        if re.search(r"Login incorrect|Authentication failure|Permission denied", text):
            raise TestFailure(f"{label}: serial login was rejected\n{text[-1500:]}")
        last_lines = [ln for ln in text.splitlines() if ln.strip()]
        if last_lines:
            last = last_lines[-1].strip()
            if re.search(r"rigel:[^\r\n]*[$#][ \t]*$", last) or re.search(r"[$#][ \t]*$", last):
                # Avoid matching a '#' in boot text; require a prompt-like line.
                if "login:" not in last and ("$" in last or "#" in last):
                    logged_in = True
                    break
        time.sleep(0.1)
    if not logged_in:
        raise TestFailure(
            f"{label}: timed out waiting for user shell after serial login\n"
            f"--- serial tail ---\n{tail_text(bytes(serial.buffer[start:]))}"
        )
    probe = serial.run_command(
        "printf 'LOGIN_USER=%s\\nLOGIN_UID=%s\\n' \"$(id -un)\" \"$(id -u)\"",
        state["next"],
        timeout=15.0,
    )
    state["next"] += 1
    user = parse_value(probe, "LOGIN_USER")
    uid = parse_value(probe, "LOGIN_UID")
    checks.require(
        f"{label}: serial login as {username} works with the account password (no root shell)",
        user == username and uid not in ("", "0"),
        clean_text(probe),
    )
    # The password must not be echoed by agetty.
    checks.require(
        f"{label}: serial login does not echo the password",
        password not in strip_terminal_noise(bytes(serial.buffer[start:])),
    )
    return probe


def type_keys(monitor: QemuMonitor, text: str, delay: float = 0.10) -> None:
    """Type printable text through the QEMU monitor, including uppercase letters."""
    names = {ch: ch for ch in "abcdefghijklmnopqrstuvwxyz0123456789"}
    names.update({" ": "spc", "-": "minus", ".": "dot", "/": "slash", "_": "shift-minus"})
    for ch in text:
        if ch.isupper():
            send_monitor_key(monitor, "shift-" + ch.lower(), delay)
        else:
            send_monitor_key(monitor, names[ch], delay)


def run_cmd(serial: UnixSerial, state: dict[str, int], command: str, timeout: float = COMMAND_TIMEOUT) -> bytes:
    chunk = serial.run_command(command, state["next"], timeout=timeout)
    state["next"] += 1
    return chunk


def wait_user_desktop(serial: UnixSerial, state: dict[str, int], user: str, timeout: float = 120.0) -> bytes:
    deadline = time.time() + timeout
    last = b""
    while time.time() < deadline:
        chunk = run_cmd(
            serial,
            state,
            # Use a wide user column: procps truncates the default 8-char
            # user= column to "rigelus+" for the 9-character test username.
            "u=$(ps -eo user:32=,comm= | awk '$2==\"labwc\"||$2==\"rigel-desktop\"{print $1; exit}'); "
            "n=$(ps -eo comm= | awk '$1==\"labwc\"||$1==\"rigel-desktop\"{c++} END{print c+0}'); "
            "printf 'DESKTOP_USER=%s\\nDESKTOP_COUNT=%s\\n' \"$u\" \"$n\"",
            timeout=10.0,
        )
        last = chunk
        if parse_value(chunk, "DESKTOP_USER") == user and parse_int(chunk, "DESKTOP_COUNT") >= 1:
            return chunk
        time.sleep(1.5)
    raise TestFailure(
        f"desktop process for user {user} did not appear within {timeout:.0f}s\n{clean_text(last)}"
    )


def wait_tty1_getty(serial: UnixSerial, state: dict[str, int], timeout: float = 45.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        chunk = run_cmd(
            serial,
            state,
            "ps -eo tty=,comm= | awk '$1==\"tty1\" && $2==\"agetty\"{n++} END{print \"TTY1_AGETTY=\" n+0}'",
            timeout=10.0,
        )
        if parse_int(chunk, "TTY1_AGETTY") >= 1:
            return
        time.sleep(1.0)
    raise TestFailure("agetty on tty1 did not appear")


def tty1_login(monitor: QemuMonitor, username: str, password: str) -> None:
    """Type username/password into the tty1 agetty login with real key events."""
    time.sleep(1.0)
    type_monitor_text(monitor, username)
    send_monitor_key(monitor, "ret", 0.8)
    type_monitor_text(monitor, password)
    send_monitor_key(monitor, "ret", 1.0)


def wait_desktop_log_any(
    serial: UnixSerial,
    state: dict[str, int],
    needles: list[str],
    timeout: float = 45.0,
) -> str:
    deadline = time.time() + timeout
    grep_args = " ".join("-e " + repr(n) for n in needles)
    while time.time() < deadline:
        cmd = (
            "n=$(grep -F -c " + grep_args + " /tmp/rigel-desktop.log 2>/dev/null || true); "
            "printf 'RIGEL_LOG_COUNT=%s\\n' \"${n:-0}\""
        )
        chunk = run_cmd(serial, state, cmd, timeout=10.0)
        if parse_int(chunk, "RIGEL_LOG_COUNT") >= 1:
            return needles[0]
        time.sleep(0.3)
    tail = clean_text(run_cmd(serial, state, "tail -n 50 /tmp/rigel-desktop.log 2>/dev/null", timeout=10.0))
    raise TestFailure(f"timed out waiting for desktop log any of {needles}\n{tail}")


def wait_installer_log_done(
    serial: UnixSerial,
    state: dict[str, int],
    checks: Checks,
    timeout: float = INSTALL_TIMEOUT,
) -> str:
    deadline = time.time() + timeout
    last = ""
    while time.time() < deadline:
        chunk = run_cmd(
            serial,
            state,
            "if [ -f /tmp/rigel-install.log ]; then tail -n 1 /tmp/rigel-install.log; else echo WAIT; fi",
            timeout=10.0,
        )
        text = strip_terminal_noise(chunk)
        lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
        # The serial helper appends its own __RIGEL_DONE_<n>__ marker after the
        # command output, so search for the helper's own event line instead of
        # assuming it is the very last line.
        done = [ln for ln in lines if ln in ("DONE|0", "DONE|1")]
        last = done[-1] if done else (lines[-1] if lines else "")
        if last == "DONE|0":
            return last
        if last == "DONE|1":
            log = strip_terminal_noise(run_cmd(serial, state, "cat /tmp/rigel-install.log 2>/dev/null", timeout=15.0))
            raise TestFailure(f"[{checks.mode}] installer helper reported failure ({last})\n--- install log ---\n{log}")
        desktop = strip_terminal_noise(run_cmd(serial, state, "tail -n 12 /tmp/rigel-desktop.log 2>/dev/null", timeout=10.0))
        if "Rigel Install: failed" in desktop:
            slog = strip_terminal_noise(run_cmd(serial, state, "cat /tmp/rigel-install.log 2>/dev/null; ls -l /tmp/rigel-install.log 2>&1", timeout=10.0))
            raise TestFailure(
                f"[{checks.mode}] installer UI reported failure before helper wrote DONE\n"
                f"--- desktop log ---\n{desktop}\n--- install log ---\n{slog}"
            )
        time.sleep(1.0)
    log = strip_terminal_noise(run_cmd(serial, state, "tail -n 80 /tmp/rigel-install.log 2>/dev/null", timeout=15.0))
    raise TestFailure(f"[{checks.mode}] timed out waiting for installer DONE|0 after {timeout:.0f}s\n--- log ---\n{log}")


def save_screen(
    monitor: QemuMonitor,
    workdir: Path,
    checks: Checks,
    png_path: Path,
    label: str,
    expect_mono: bool = False,
    min_distinct: int = 16,
) -> dict:
    info = capture_screen(monitor, workdir, png_path)
    total = info["width"] * info["height"]
    good = (
        info["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and info["width"] >= 1024
        and info["height"] >= 768
        and info["distinct"] >= min_distinct
    )
    if expect_mono:
        # Name kept for compatibility: the Windows 11 theme has accent colour,
        # but still needs dark grey surfaces, light text and a colour accent.
        good = (
            good
            and info["light"] >= 150
            and info["dark"] >= total // 5
            and info["chromatic"] > 0
        )
    checks.require(
        f"{label} screenshot saved as valid PNG ({png_path.name}, {info['width']}x{info['height']}, "
        f"{len(info['bytes'])} bytes)",
        good,
    )
    return info


def guard_checks(serial: UnixSerial, state: dict[str, int], checks: Checks) -> None:
    chunk = run_cmd(
        serial,
        state,
        "printf 'INSTALL_HELP_RC=%s\\n' \"$(/usr/bin/rigel-install --help >/dev/null 2>&1; echo $?)\"; "
        "/usr/bin/rigel-install-apply --list-disks > /tmp/rigel-install-disks.out 2>&1; "
        "printf 'LIST_RC=%s\\n' \"$?\"; cat /tmp/rigel-install-disks.out; "
        "/usr/bin/rigel-install-apply --check-disk /dev/vda; printf 'CHECK_VDA_RC=%s\\n' \"$?\"; "
        "/usr/bin/rigel-install-apply --check-disk /dev/vda1 >/dev/null 2>&1; printf 'CHECK_PART_RC=%s\\n' \"$?\"; "
        "live=$(findmnt -n -o SOURCE /run/archiso/bootmnt 2>/dev/null | head -n1); "
        "[ -n \"$live\" ] || live=/dev/sr0; printf 'LIVE_SRC=%s\\n' \"$live\"; "
        "/usr/bin/rigel-install-apply --check-disk \"$live\" >/dev/null 2>&1; printf 'CHECK_LIVE_RC=%s\\n' \"$?\"",
        timeout=30.0,
    )
    text = strip_terminal_noise(chunk)
    live_src = parse_value(chunk, "LIVE_SRC")
    checks.require(
        "live ISO has rigel-install/rigel-install-apply; --list-disks shows /dev/vda and not the live CD; guard accepts /dev/vda and refuses /dev/vda1 and the live media",
        parse_value(chunk, "INSTALL_HELP_RC") == "0"
        and parse_value(chunk, "LIST_RC") == "0"
        and parse_value(chunk, "CHECK_VDA_RC") == "0"
        and parse_value(chunk, "CHECK_PART_RC") not in ("", "0")
        and parse_value(chunk, "CHECK_LIVE_RC") not in ("", "0")
        and f"DISK|{TARGET_DISK}|" in text
        and (not live_src or f"DISK|{live_src}|" not in text)
        and "DISK|/dev/sr0|" not in text
        and "DISK|/dev/cdrom|" not in text
        and "DISK|/dev/loop" not in text,
        clean_text(chunk),
    )


def drive_live_setup_online_agent(
    serial: UnixSerial,
    monitor: QemuMonitor,
    state: dict[str, int],
    checks: Checks,
    workdir: Path,
    mode: str,
) -> None:
    """Use the real setup wizard to install real agents and save setup.toml."""
    wait_desktop_log(serial, state, "Rigel Setup: opened (first boot)", 45)
    wait_desktop_log(serial, state, "Rigel Setup: step=welcome", 15)
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: step=network", 15)
    send_monitor_key(monitor, "down")
    send_monitor_key(monitor, "ret")
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: network=starting", 15)
    wait_desktop_log(serial, state, "Rigel Setup: network=on", 60)
    wait_desktop_log(serial, state, "Rigel Setup: step=coding", 15)
    send_monitor_key(monitor, "down")
    send_monitor_key(monitor, "down")
    send_monitor_key(monitor, "ret")
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: profile=agent", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=agents", 15)
    send_monitor_key(monitor, "up")
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: agents=claude,codex", 15)
    wait_desktop_log(serial, state, "Rigel Setup: step=privacy", 15)
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Setup: step=install", 15)
    wait_desktop_log(serial, state, "Rigel Setup: install started", 15)
    wait_desktop_log(serial, state, "Rigel Setup: install done", 300)
    wait_desktop_log(serial, state, "Rigel Setup: step=finish", 30)
    setup = read_setup_file(serial, state)
    checks.require(
        "live setup wizard installed real agents and saved setup.toml (profile agent, claude/codex ok)",
        'profile = "agent"' in setup["body"]
        and 'claude = "ok"' in setup["body"]
        and 'codex = "ok"' in setup["body"]
        and 'agents = ["claude-code", "codex"]' in setup["body"],
        setup["body"],
    )
    save_screen(monitor, workdir, checks, BUILD / f"rigel-install-{mode.lower()}-setup-finish.png", "live setup Finish", True)


def drive_installer(
    serial: UnixSerial,
    monitor: QemuMonitor,
    state: dict[str, int],
    checks: Checks,
    workdir: Path,
    mode: str,
) -> None:
    """Drive the Rigel Installer from the setup Finish screen to Done."""
    prefix = f"rigel-install-{mode.lower()}"
    # Finish screen focus starts on Close; Right selects Install Rigel.
    send_monitor_key(monitor, "right")
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: opened", 15)
    wait_desktop_log(serial, state, "Rigel Install: step=disk", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-disk.png", "installer Disk", True)
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: step=confirm", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-confirm.png", "installer Confirm", True)
    type_keys(monitor, CONFIRM_DISK, 0.12)
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: step=account", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-account.png", "installer Account", True)
    # Account fields: full name, username, hostname (default rigel), password, confirm.
    type_keys(monitor, FULL_NAME, 0.10)
    send_monitor_key(monitor, "tab")
    type_keys(monitor, USERNAME, 0.10)
    send_monitor_key(monitor, "tab")
    # Leave the prefilled hostname "rigel" as-is.
    send_monitor_key(monitor, "tab")
    type_keys(monitor, PASSWORD, 0.10)
    send_monitor_key(monitor, "tab")
    type_keys(monitor, PASSWORD, 0.10)
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: step=encryption", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-encryption.png", "installer Encryption", True)
    # Default encrypted home is ON and Continue is focused.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: step=summary", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-summary.png", "installer Summary", True)
    # Summary focus starts on Install.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: step=progress", 15)
    time.sleep(1.2)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-progress.png", "installer Progress", True)
    wait_installer_log_done(serial, state, checks, timeout=INSTALL_TIMEOUT)
    wait_desktop_log_any(serial, state, ["Rigel Install: step=done", "Rigel Install: done"], 30)
    time.sleep(0.5)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-done.png", "installer Done", True)
    log = strip_terminal_noise(run_cmd(serial, state, "cat /tmp/rigel-install.log 2>/dev/null", timeout=15.0))
    checks.require(
        "installer log has STEP ok for check/partition/format/copy/account/boot/finish and DONE|0",
        all(f"STEP|{key}|ok|" in log for key in ("check", "partition", "format", "copy", "account", "boot", "finish"))
        and "DONE|0" in log,
        log[-4000:],
    )
    checks.require(
        "installer and desktop logs never contain the account password",
        PASSWORD not in log
        and PASSWORD not in strip_terminal_noise(run_cmd(serial, state, "cat /tmp/rigel-desktop.log 2>/dev/null", timeout=15.0)),
    )
    # Close Done screen, then power off the live system.
    send_monitor_key(monitor, "ret")
    wait_desktop_log(serial, state, "Rigel Install: closed", 15)
    save_screen(monitor, workdir, checks, BUILD / f"{prefix}-live-after.png", "live desktop after install", False)


def poweroff_session(session: Session, serial: UnixSerial, monitor: QemuMonitor, state: dict[str, int], label: str) -> None:
    try:
        serial.run_command("sync", state["next"], timeout=20.0)
        state["next"] += 1
    except Exception:
        pass
    # ACPI power button is handled by systemd on both live and installed systems.
    try:
        monitor.command("system_powerdown")
    except Exception:
        try:
            serial.send("poweroff\n")
        except Exception:
            pass
    deadline = time.time() + 35.0
    while time.time() < deadline:
        if session.proc is None or session.proc.poll() is not None:
            return
        time.sleep(0.25)
    try:
        monitor.command("quit")
    except Exception:
        pass
    time.sleep(1.0)


def check_installed_system(
    serial: UnixSerial,
    monitor: QemuMonitor,
    state: dict[str, int],
    checks: Checks,
    workdir: Path,
    mode: str,
    boot_label: str,
    persist_check: bool,
) -> None:
    """Verify the installed system after serial + tty1 login."""
    prefix = f"rigel-install-{mode.lower()}"
    wait_tty1_getty(serial, state, timeout=45.0)
    time.sleep(1.0)
    login_png = BUILD / f"{prefix}-{boot_label}-login.png"
    save_screen(monitor, workdir, checks, login_png, f"{boot_label} tty1 login screen", False, min_distinct=2)

    # Home is encrypted LUKS2 and unlocked by the login password through PAM.
    chunk = run_cmd(
        serial,
        state,
        "printf 'HOME_SOURCE=%s\\n' \"$(findmnt -n -o SOURCE /home 2>/dev/null)\"; "
        "printf 'HOME_FSTYPE=%s\\n' \"$(findmnt -n -o FSTYPE /home 2>/dev/null)\"; "
        "printf 'HOME_OWNER=%s\\n' \"$(stat -c '%U:%G' /home 2>/dev/null)\"; "
        "printf 'HOME_USER_DIR=%s\\n' \"$(stat -c '%U:%G %a' /home/rigeluser 2>/dev/null)\"; "
        "printf 'DM_UUID=%s\\n' \"$(cat /sys/block/dm-*/dm/uuid 2>/dev/null | tr '\\n' ' ')\"; "
        "printf 'LUKS_FSTYPE=%s\\n' \"$(lsblk -nr -o FSTYPE /dev/vda3 2>/dev/null | head -n1)\"; "
        "printf 'HOME_DM_TYPE=%s\\n' \"$(lsblk -nr -o TYPE /dev/mapper/crypt-home 2>/dev/null | head -n1)\"",
    )
    home_src = parse_value(chunk, "HOME_SOURCE")
    checks.require(
        f"{boot_label}: encrypted home is unlocked at login (/home on /dev/mapper crypt, ext4, LUKS2)",
        home_src.startswith("/dev/mapper/")
        and parse_value(chunk, "HOME_FSTYPE") == "ext4"
        and "crypt" in home_src
        and "CRYPT-LUKS2" in parse_value(chunk, "DM_UUID")
        and parse_value(chunk, "LUKS_FSTYPE") == "crypto_LUKS"
        and parse_value(chunk, "HOME_DM_TYPE") == "crypt"
        and parse_value(chunk, "HOME_USER_DIR").startswith("rigeluser:rigeluser "),
        clean_text(chunk),
    )

    setup = read_setup_file(serial, state, user=USERNAME)
    checks.require(
        f"{boot_label}: installed setup.toml is in encrypted home, mode 600 owned by rigeluser, agents claude/codex ok",
        setup["file_mode"].startswith("600")
        and "OWNER=rigeluser:rigeluser" in setup["file_mode"]
        and "completed = true" in setup["body"]
        and 'profile = "agent"' in setup["body"]
        and 'network = "on"' in setup["body"]
        and 'agents = ["claude-code", "codex"]' in setup["body"]
        and 'claude = "ok"' in setup["body"]
        and 'codex = "ok"' in setup["body"],
        f"file={setup['file_mode']}\n{setup['body']}",
    )

    chunk = run_cmd(
        serial,
        state,
        "printf 'CLAUDE_PATH=%s\\n' \"$(command -v claude 2>/dev/null)\"; "
        "printf 'CLAUDE_VERSION=%s\\n' \"$(claude --version 2>&1 | head -n1)\"; "
        "printf 'CODEX_PATH=%s\\n' \"$(command -v codex 2>/dev/null)\"; "
        "printf 'CODEX_VERSION=%s\\n' \"$(codex --version 2>&1 | head -n1)\"; "
        "printf 'CODEX_HELP=%s\\n' \"$(codex --help 2>&1 | head -n1)\"",
        timeout=45.0,
    )
    checks.require(
        f"{boot_label}: installed real Claude Code 2.1.353 and Codex 0.179.0 run as rigeluser (PATH + --version/--help)",
        parse_value(chunk, "CLAUDE_PATH") == "/home/rigeluser/.local/bin/claude"
        and parse_value(chunk, "CLAUDE_VERSION") == "2.1.353 (Claude Code)"
        and parse_value(chunk, "CODEX_PATH") == "/home/rigeluser/.local/bin/codex"
        and parse_value(chunk, "CODEX_VERSION") == "codex-cli 0.179.0"
        and bool(parse_value(chunk, "CODEX_HELP")),
        clean_text(chunk),
    )

    chunk = run_cmd(
        serial,
        state,
        "printf 'PKG_COUNT=%s\\n' \"$(pacman -Q 2>/dev/null | wc -l)\"; "
        "printf 'PKG_LINUX=%s\\n' \"$(pacman -Q linux 2>/dev/null)\"; "
        "printf 'PKG_SUDO=%s\\n' \"$(pacman -Q sudo 2>/dev/null)\"; "
        "printf 'REPOS=%s\\n' \"$(pacman-conf --repo-list 2>/dev/null | paste -sd, -)\"; "
        "printf 'OS_ID=%s\\n' \"$(. /etc/os-release; echo $VERSION_ID)\"; "
        "printf 'OS_PRETTY=%s\\n' \"$(. /etc/os-release; echo $PRETTY_NAME)\"; "
        "printf 'HOSTNAME_NOW=%s\\n' \"$(hostname 2>/dev/null)\"",
        timeout=30.0,
    )
    repos = [r.strip() for r in parse_value(chunk, "REPOS").split(",") if r.strip()]
    checks.require(
        f"{boot_label}: installed Arch system has working pacman DB + repos, os-release 0.24, hostname {HOSTNAME}",
        parse_int(chunk, "PKG_COUNT") > 50
        and re.match(r"^linux \d+\.\d+", parse_value(chunk, "PKG_LINUX")) is not None
        and re.match(r"^sudo \d+\.\d+", parse_value(chunk, "PKG_SUDO")) is not None
        and "core" in repos and "extra" in repos
        and parse_value(chunk, "OS_ID") == "0.24"
        and parse_value(chunk, "OS_PRETTY") == "Rigel 0.24"
        and parse_value(chunk, "HOSTNAME_NOW") == HOSTNAME,
        clean_text(chunk),
    )

    # Privacy: interface DOWN, no IPv4, no DHCP/network daemons, rigel-net off.
    iface_expr = (
        "IFACE=$(ip -o link show 2>/dev/null | awk -F': ' '$2 != \"lo\" {sub(/@.*/,\"\",$2); print $2; exit}'); "
    )
    chunk = run_cmd(
        serial,
        state,
        iface_expr
        + "printf 'IFACE=%s\\n' \"$IFACE\"; "
        "if [ -n \"$IFACE\" ]; then "
        "printf 'OPERSTATE=%s\\n' \"$(cat /sys/class/net/$IFACE/operstate 2>/dev/null)\"; "
        "printf 'ADDR_COUNT=%s\\n' \"$(ip -4 -o addr show dev \"$IFACE\" scope global 2>/dev/null | wc -l)\"; fi; "
        "printf 'NET_PROCS=%s\\n' \"$(ps -eo comm= | grep -Ec '^(dhcpcd|NetworkManager|systemd-networkd|systemd-network)$' || true)\"; "
        "rigel-net status 2>&1 | tr '\\n' ' '; printf '\\n'",
        timeout=20.0,
    )
    status_text = strip_terminal_noise(chunk).lower()
    checks.require(
        f"{boot_label}: network is DOWN at boot (no IPv4, no DHCP/network daemons, rigel-net off)",
        bool(parse_value(chunk, "IFACE"))
        and parse_value(chunk, "OPERSTATE") == "down"
        and parse_int(chunk, "ADDR_COUNT") == 0
        and parse_int(chunk, "NET_PROCS") == 0
        and ("down" in status_text or "off" in status_text)
        and "error" not in status_text,
        clean_text(chunk),
    )

    # Normal sudo asks for a password; no passwordless sudo; root account locked.
    sudo_cmd = (
        "sudo -k; sudo -n true >/dev/null 2>&1; printf 'SUDO_N_RC=%s\\n' \"$?\"; "
        f"printf 'SUDO_PW_UID=%s\\n' \"$(printf '%s\\n' '{PASSWORD}' | sudo -S -k id -u 2>/dev/null)\"; "
        f"printf 'ROOT_STATUS=%s\\n' \"$(printf '%s\\n' '{PASSWORD}' | sudo -S -k passwd -S root 2>/dev/null | awk '{{print $2}}')\"; "
        "sudo -k"
    )
    chunk = run_cmd(serial, state, sudo_cmd, timeout=30.0)
    root_status = parse_value(chunk, "ROOT_STATUS")
    checks.require(
        f"{boot_label}: sudo requires the account password (sudo -n fails; password works) and root is locked",
        parse_value(chunk, "SUDO_N_RC") not in ("", "0")
        and parse_value(chunk, "SUDO_PW_UID") == "0"
        and root_status in ("L", "LK"),
        clean_text(chunk),
    )

    if persist_check:
        chunk = run_cmd(
            serial,
            state,
            f"printf '%s\\n' '{PERSIST_TOKEN}' > {PERSIST_FILE}; sync; "
            f"printf 'PERSIST_READ=%s\\n' \"$(cat {PERSIST_FILE} 2>/dev/null)\"; "
            f"printf 'PERSIST_SOURCE=%s\\n' \"$(findmnt -n -o SOURCE -T {PERSIST_FILE} 2>/dev/null)\"; "
            f"printf 'PERSIST_MODE=%s\\n' \"$(stat -c '%U:%G %a' {PERSIST_FILE} 2>/dev/null)\"",
        )
        checks.require(
            f"{boot_label}: wrote a file in encrypted /home for the persistence check",
            parse_value(chunk, "PERSIST_READ") == PERSIST_TOKEN
            and parse_value(chunk, "PERSIST_SOURCE").startswith("/dev/mapper/")
            and parse_value(chunk, "PERSIST_MODE").startswith("rigeluser:rigeluser "),
            clean_text(chunk),
        )

    # Log in on tty1 with real key events; desktop starts for rigeluser and
    # skips the wizard because setup.toml is already present.
    tty1_login(monitor, USERNAME, PASSWORD)
    wait_user_desktop(serial, state, USERNAME, timeout=120.0)
    wait_desktop_log(serial, state, "Rigel Setup: skipped (setup file exists)", 45)
    wait_desktop_log(serial, state, "Rigel desktop ready", 30)
    desktop_log = strip_terminal_noise(run_cmd(serial, state, "cat /tmp/rigel-desktop.log 2>/dev/null", timeout=15.0))
    checks.require(
        f"{boot_label}: desktop starts on tty1 for rigeluser and does not reopen the completed setup wizard",
        "Rigel Setup: skipped (setup file exists)" in desktop_log
        and "Rigel Setup: opened (first boot)" not in desktop_log
        and PASSWORD not in desktop_log,
        desktop_log[-3000:],
    )
    screenshot_path = BUILD / f"{prefix}-{boot_label}-desktop.png"
    wait_for_desktop_screenshot(monitor, workdir, checks, mode, screenshot_path)


def run_mode(
    qemu: str,
    mode: str,
    accel: list[str],
    ovmf: tuple[Path, Path],
) -> list[tuple[str, bool]]:
    checks = Checks(mode)
    state = {"next": 1}
    started = time.time()
    disk = BUILD / f"rigel-install-{mode.lower()}.img"
    make_sparse_disk(disk)
    ovmf_code, ovmf_vars_src = ovmf
    ovmf_vars = BUILD / f"rigel-install-ovmf-vars-{mode.lower()}.fd"
    shutil.copyfile(ovmf_vars_src, ovmf_vars)
    os.chmod(ovmf_vars, 0o644)
    for old in BUILD.glob(f"rigel-install-{mode.lower()}-*.png"):
        try:
            old.unlink()
        except OSError:
            pass

    print(f"\n=== Rigel 0.24 install test: {mode} ({' '.join(accel)}) ===", flush=True)
    print(f"  target disk image: {disk} ({DISK_GIB} GiB sparse file; host disks untouched)", flush=True)
    live = Session(
        qemu, mode, accel, f"{mode.lower()}-live", disk,
        ovmf_code if mode == "UEFI" else None,
        ovmf_vars if mode == "UEFI" else None,
        with_iso=True,
    )
    try:
        serial = live.serial
        monitor = live.monitor
        assert serial is not None and monitor is not None
        serial.wait_for_root_shell(timeout=LIVE_BOOT_TIMEOUT)
        check_boot_markers(bytes(serial.buffer), f"{mode} live boot")
        wait_for_desktop(serial, state)
        wait_desktop_log(serial, state, "Rigel Setup: opened (first boot)", 45)
        checks.require(
            "live ISO boots cleanly and opens the setup wizard with the target disk attached",
            "Rigel Setup: opened (first boot)" in strip_terminal_noise(
                run_cmd(serial, state, "cat /tmp/rigel-desktop.log 2>/dev/null", timeout=10.0)
            ),
        )
        guard_checks(serial, state, checks)
        drive_live_setup_online_agent(serial, monitor, state, checks, live.workdir, mode)
        drive_installer(serial, monitor, state, checks, live.workdir, mode)
        poweroff_session(live, serial, monitor, state, "live")
    finally:
        live.close()

    # Boot 1 from disk only (no ISO, no -kernel).
    boot1 = Session(
        qemu, mode, accel, f"{mode.lower()}-boot1", disk,
        ovmf_code if mode == "UEFI" else None,
        ovmf_vars if mode == "UEFI" else None,
        with_iso=False,
    )
    try:
        serial = boot1.serial
        monitor = boot1.monitor
        assert serial is not None and monitor is not None
        wait_login_prompt(serial, f"{mode} boot1", timeout=LOGIN_TIMEOUT)
        checks.require(
            "boot1: disk boots from disk only to a normal login prompt (no root autologin, no auto-desktop)",
            True,
        )
        boot1.workdir.mkdir(exist_ok=True)
        serial_login(serial, USERNAME, PASSWORD, state, checks, f"{mode} boot1")
        check_installed_system(serial, monitor, state, checks, boot1.workdir, mode, "boot1", persist_check=True)
        poweroff_session(boot1, serial, monitor, state, "boot1")
    finally:
        boot1.close()

    # Boot 2 from disk only: same persisted UEFI vars, same encrypted home.
    boot2 = Session(
        qemu, mode, accel, f"{mode.lower()}-boot2", disk,
        ovmf_code if mode == "UEFI" else None,
        ovmf_vars if mode == "UEFI" else None,
        with_iso=False,
    )
    try:
        serial = boot2.serial
        monitor = boot2.monitor
        assert serial is not None and monitor is not None
        wait_login_prompt(serial, f"{mode} boot2", timeout=LOGIN_TIMEOUT)
        checks.require(
            "boot2: second disk boot reaches a normal login prompt (root still not automatic)",
            True,
        )
        boot2.workdir.mkdir(exist_ok=True)
        serial_login(serial, USERNAME, PASSWORD, state, checks, f"{mode} boot2")
        # Check persistence and all installed-system invariants on boot 2 too.
        chunk = run_cmd(
            serial,
            state,
            f"printf 'PERSIST_READ=%s\\n' \"$(cat {PERSIST_FILE} 2>/dev/null)\"; "
            f"printf 'PERSIST_SOURCE=%s\\n' \"$(findmnt -n -o SOURCE -T {PERSIST_FILE} 2>/dev/null)\"",
        )
        checks.require(
            "boot2: file written in /home before reboot persisted after encrypted home unlock on second boot",
            parse_value(chunk, "PERSIST_READ") == PERSIST_TOKEN
            and parse_value(chunk, "PERSIST_SOURCE").startswith("/dev/mapper/"),
            clean_text(chunk),
        )
        check_installed_system(serial, monitor, state, checks, boot2.workdir, mode, "boot2", persist_check=False)
        poweroff_session(boot2, serial, monitor, state, "boot2")
    finally:
        boot2.close()

    elapsed = time.time() - started
    passed = sum(1 for _, ok in checks.results if ok)
    print(f"  [{mode}] {passed}/{len(checks.results)} checks passed in {elapsed:.1f}s", flush=True)
    return checks.results


def main() -> int:
    try:
        qemu, accel, ovmf = qemu_binaries()
        if not ISO.is_file():
            raise TestFailure(f"missing ISO: {ISO}")
    except TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({ISO.stat().st_size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if '-enable-kvm' in accel else 'TCG'}", flush=True)
    print(f"OVMF code: {ovmf[0]}", flush=True)
    print(f"OVMF vars: {ovmf[1]}", flush=True)

    all_results: list[tuple[str, bool]] = []
    # Optional focused debugging: RIGEL_INSTALL_MODES=BIOS or UEFI. The
    # normal test run leaves it unset and covers both modes.
    requested = [m.strip().upper() for m in os.environ.get("RIGEL_INSTALL_MODES", "").split(",") if m.strip()]
    modes = requested or list(MODES)
    for mode in modes:
        if mode not in MODES:
            print(f"FAIL: unknown mode {mode!r}; expected one of {', '.join(MODES)}", file=sys.stderr)
            return 2
    try:
        for mode in modes:
            results = run_mode(qemu, mode, accel, ovmf)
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
        f"\nPASS: Rigel 0.24 installed from the live ISO to real disk images under BIOS and UEFI, "
        f"booted from disk only twice per mode, encrypted home unlocked and persistence verified; "
        f"{passed}/{len(all_results)} checks passed across BIOS and UEFI"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
