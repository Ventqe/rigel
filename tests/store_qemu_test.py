#!/usr/bin/env python3
"""Headless QEMU acceptance test for Rigel Store on the real Arch live ISO.

This test boots `build/rigel-arch.iso` under SeaBIOS with the same QEMU
devices as the main Arch test (bochs-display, e1000 user networking, serial
and monitor sockets), finishes the first-boot Rigel Setup wizard through real
monitor key events, turns the network on, and then exercises the Store:

  * `/usr/bin/rigel-store` CLI help, catalogue list, search and app info
  * a real `pacman` install of ripgrep through `rigel-store install ripgrep`
  * the installed binary really runs as the live user `rigel`
  * the Store window opens in the running desktop (command and Alt+5) and a
    real QEMU screendump is saved as `build/rigel-store-qemu.png`
  * a real `pacman -Rns` removal through `rigel-store remove ripgrep`
  * the offline install path gives the plain "network is off" note

The test uses only the Python standard library and reuses the QEMU/serial/
monitor helpers from tests/arch_qemu_test.py. It never fakes an install.
"""

from __future__ import annotations

import shlex
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import arch_qemu_test as base  # noqa: E402

ROOT = base.ROOT
BUILD = base.BUILD
ISO = BUILD / "rigel-arch.iso"
STORE_PNG = BUILD / "rigel-store-qemu.png"
SERIAL_LOG = BUILD / "store-qemu-serial.log"
QEMU_LOG = BUILD / "store-qemu-qemu.log"
INSTALL_LOG = BUILD / "store-qemu-install.log"
REMOVE_LOG = BUILD / "store-qemu-remove.log"

SHELL_TIMEOUT = 420.0
DESKTOP_TIMEOUT = 360.0
WIZARD_TIMEOUT = 150.0
NET_TIMEOUT = 90.0
INSTALL_TIMEOUT = 480.0
REMOVE_TIMEOUT = 240.0
LOG_TIMEOUT = 90.0


class TestFailure(Exception):
    pass


def as_rigel(command: str) -> str:
    """Run a shell command as the live user rigel with its own HOME."""
    return "su - rigel -c " + shlex.quote(command)


def run(serial: base.UnixSerial, state: dict[str, int], command: str, timeout: float = 30.0) -> bytes:
    chunk = serial.run_command(command, state["next"], timeout=timeout)
    state["next"] += 1
    return chunk


def wait_for_desktop_log_any(
    serial: base.UnixSerial,
    state: dict[str, int],
    needles: list[str],
    timeout: float,
) -> int:
    """Wait until any of `needles` appears in /tmp/rigel-desktop.log.

    Returns the index of the first matching needle. Counts all needles in one
    serial command per poll so the slow TCG serial console is not flooded.
    """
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
        time.sleep(1.0)
    raise TestFailure(
        f"timed out after {timeout:.0f}s waiting for any desktop log line {needles!r}; "
        f"last counts {counts}\n--- desktop log tail ---\n"
        + base.desktop_log_tail(serial, state, 40)
    )


def finish_first_boot_wizard(
    serial: base.UnixSerial,
    monitor: base.QemuMonitor,
    state: dict[str, int],
    checks: base.Checks,
) -> bool:
    """Complete the default offline Basics wizard if it opened on first boot.

    Returns True when the wizard was driven and closed, False when a saved
    setup file made the desktop skip it.
    """
    which = wait_for_desktop_log_any(
        serial,
        state,
        ["Rigel Setup: opened (first boot)", "Rigel Setup: skipped (setup file exists)"],
        WIZARD_TIMEOUT,
    )
    if which == 1:
        checks.record("first-boot wizard skipped (setup file already present)", True)
        return False

    base.wait_desktop_log(serial, state, "Rigel Setup: step=welcome", 30)
    # Default offline path, driven with real PS/2 key events. Delays are long
    # enough for TCG; each phase waits for the matching desktop log line.
    base.send_monitor_key(monitor, "ret", 0.8)  # Welcome -> Network
    base.wait_desktop_log(serial, state, "Rigel Setup: step=network", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # keep "Keep it offline"
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=coding", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # keep "Just the basics"
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=agents", 45)
    base.send_monitor_key(monitor, "up", 0.8)   # wrap from Claude Code to Continue
    base.send_monitor_key(monitor, "ret", 0.8)  # Continue
    base.wait_desktop_log(serial, state, "Rigel Setup: step=privacy", 45)
    base.send_monitor_key(monitor, "ret", 0.8)  # Install (basics are already present)
    base.wait_desktop_log(serial, state, "Rigel Setup: step=finish", 90)
    base.send_monitor_key(monitor, "ret", 0.8)  # Close Finish
    base.wait_desktop_log(serial, state, "Rigel Setup: finished", 45)
    checks.record("first-boot wizard completed offline (default Basics) and closed", True)
    checks.require(
        "network is still off after the offline wizard path",
        base.parse_int(
            run(
                serial,
                state,
                "printf 'GLOBAL_ADDR=%s\\n' "
                "\"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"",
            ),
            "GLOBAL_ADDR",
        )
        == 0,
    )
    return True


def run_store_checks(
    serial: base.UnixSerial,
    monitor: base.QemuMonitor,
    state: dict[str, int],
    checks: base.Checks,
    workdir: Path,
) -> None:
    # 2. Network on with a real DHCP lease and working outbound HTTP.
    net_chunk = run(serial, state, "rigel-net on 2>&1; printf 'RIGEL_NET_RC=%s\\n' $?", NET_TIMEOUT)
    net_text = base.strip_terminal_noise(net_chunk)
    addr_chunk = run(
        serial,
        state,
        "printf 'GLOBAL_ADDR=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"; "
        "ip -4 -o addr show scope global 2>/dev/null | head -n 1",
    )
    http_chunk = run(
        serial,
        state,
        "curl -fsSI --max-time 25 https://geo.mirror.pkgbuild.com/ >/dev/null 2>&1; "
        "printf 'NET_HTTP_RC=%s\\n' $?",
        timeout=45.0,
    )
    checks.require(
        "network is on (rigel-net on succeeded, global IPv4 lease, mirror HTTP reachable)",
        base.parse_value(net_chunk, "RIGEL_NET_RC") == "0"
        and base.parse_int(addr_chunk, "GLOBAL_ADDR") >= 1
        and base.parse_value(http_chunk, "NET_HTTP_RC") == "0",
        f"--- rigel-net on ---\n{net_text}\n--- ip ---\n{base.clean_text(addr_chunk)}\n"
        f"--- curl ---\n{base.clean_text(http_chunk)}",
    )

    # 3. Command, help and catalogue list.
    help_chunk = run(serial, state, as_rigel("/usr/bin/rigel-store --help 2>&1; printf 'STORE_HELP_RC=%s\\n' $?"))
    list_chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store list 2>&1; printf 'STORE_LIST_RC=%s\\n' $?"),
        timeout=45.0,
    )
    help_text = base.strip_terminal_noise(help_chunk)
    list_text = base.strip_terminal_noise(list_chunk)
    list_lower = list_text.lower()
    checks.require(
        "/usr/bin/rigel-store exists and --help exits 0",
        base.parse_value(help_chunk, "STORE_HELP_RC") == "0" and "usage" in help_text.lower(),
        help_text[-4000:],
    )
    checks.require(
        "rigel-store list shows the curated catalogue (ripgrep, Firefox, Rigel Browser coming soon)",
        base.parse_value(list_chunk, "STORE_LIST_RC") == "0"
        and "ripgrep" in list_lower
        and "firefox" in list_lower
        and "rigel browser" in list_lower
        and "coming soon" in list_lower,
        list_text[-8000:],
    )

    # 4. Keyboard-style search and detail info.
    search_chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store search ripgrep 2>&1; printf 'STORE_SEARCH_RC=%s\\n' $?"),
    )
    info_chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store info ripgrep 2>&1; printf 'STORE_INFO_RC=%s\\n' $?"),
    )
    search_lower = base.strip_terminal_noise(search_chunk).lower()
    info_lower = base.strip_terminal_noise(info_chunk).lower()
    checks.require(
        "rigel-store search ripgrep returns the ripgrep entry",
        base.parse_value(search_chunk, "STORE_SEARCH_RC") == "0" and "ripgrep" in search_lower,
        search_lower[-4000:],
    )
    checks.require(
        "rigel-store info ripgrep shows 'Written in Rust' and an official Arch repo source",
        base.parse_value(info_chunk, "STORE_INFO_RC") == "0"
        and "written in rust" in info_lower
        and "official" in info_lower
        and "arch" in info_lower
        and "ripgrep" in info_lower,
        info_lower[-4000:],
    )

    # Privacy wording check on catalogue output (not on help prose).
    catalogue_text = list_lower + "\n" + search_lower + "\n" + info_lower
    forbidden = [word for word in ("sign in", "sign-in", "login", "telemetry", "rating", "review") if word in catalogue_text]
    checks.require(
        "catalogue/search/info output has no account, login, telemetry, rating or review wording",
        not forbidden,
        f"forbidden words found: {forbidden}",
    )

    # 5. Precondition: ripgrep is really not installed yet.
    pre_chunk = run(
        serial,
        state,
        "pacman -Q ripgrep >/dev/null 2>&1; printf 'PRE_PACMAN_RC=%s\\n' $?; "
        "command -v rg >/dev/null 2>&1; printf 'PRE_RG_RC=%s\\n' $?; "
        + as_rigel("command -v rg >/dev/null 2>&1; printf 'PRE_RIGEL_RG_RC=%s\\n' $?"),
    )
    checks.require(
        "ripgrep is not installed before the Store install (pacman -Q and rg both absent)",
        base.parse_value(pre_chunk, "PRE_PACMAN_RC") == "1"
        and base.parse_value(pre_chunk, "PRE_RG_RC") == "1"
        and base.parse_value(pre_chunk, "PRE_RIGEL_RG_RC") == "1",
        base.clean_text(pre_chunk),
    )

    # 6. Store window in the desktop: `rigel-store` opens it.
    baseline = base.capture_screen(monitor, workdir, workdir / "store-baseline.png")
    before_count = base.count_desktop_log(serial, state, "Rigel Store: opened")
    open_chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store 2>&1; printf 'STORE_OPEN_RC=%s\\n' $?"),
    )
    open_text = base.strip_terminal_noise(open_chunk)
    checks.require(
        "`rigel-store` (no arguments) asks the running desktop to open Store and exits 0",
        base.parse_value(open_chunk, "STORE_OPEN_RC") == "0" and "store" in open_text.lower(),
        open_text[-4000:],
    )
    try:
        cli_count = base.wait_desktop_log(
            serial, state, "Rigel Store: opened", LOG_TIMEOUT, min_count=before_count + 1
        )
    except base.TestFailure as exc:
        raise TestFailure(f"Store window did not open from `rigel-store`: {exc}") from None
    checks.record(
        f"`rigel-store` opens the Store window in the desktop (desktop log count {before_count} -> {cli_count})",
        True,
    )
    time.sleep(1.5)

    # 7. Real GUI install through the Store window using real PS/2 key events:
    #    type "ripgrep" in Search, Down -> List, Enter -> Detail, Enter -> Install.
    base.type_monitor_text(monitor, "ripgrep")
    time.sleep(0.8)
    base.send_monitor_key(monitor, "down", 0.7)  # Search -> List (first match)
    base.send_monitor_key(monitor, "ret", 0.7)   # List -> Detail
    base.send_monitor_key(monitor, "ret", 0.9)   # Detail -> Install button
    base.wait_desktop_log(serial, state, "Rigel Store: install ripgrep started", LOG_TIMEOUT, min_count=1)
    base.wait_desktop_log(serial, state, "Rigel Store: install ripgrep ok", INSTALL_TIMEOUT, min_count=1)
    time.sleep(1.5)
    pacman_chunk = run(
        serial,
        state,
        "pacman -Q ripgrep 2>&1; printf 'POST_PACMAN_RC=%s\\n' $?; "
        + as_rigel("rg --version >/tmp/rigel-store-rg.ver 2>&1; rc=$?; head -n 1 /tmp/rigel-store-rg.ver; printf 'RG_VERSION_RC=%s\\n' \"$rc\""),
    )
    rg_lower = base.strip_terminal_noise(pacman_chunk).lower()
    INSTALL_LOG.write_text(rg_lower)
    checks.require(
        "GUI Install: pacman -Q ripgrep succeeds and `rg --version` runs as user rigel and prints 'ripgrep'",
        base.parse_value(pacman_chunk, "POST_PACMAN_RC") == "0"
        and "ripgrep" in rg_lower
        and base.parse_value(pacman_chunk, "RG_VERSION_RC") == "0",
        base.clean_text(pacman_chunk),
    )

    # 8. Screenshot the Store window after the real GUI install (installed state).
    shot = base.capture_screen(monitor, workdir, STORE_PNG)
    total = shot["width"] * shot["height"]
    diff = base.image_diff_fraction(baseline["rgb"], shot["rgb"])
    checks.require(
        f"Store window screendump saved as build/{STORE_PNG.name} "
        f"({shot['width']}x{shot['height']}, {shot['distinct']} colours, "
        f"{shot['light']} light pixels, {shot['dark']} dark pixels, "
        f"{shot['chromatic']} accent/colour pixels, diff {diff:.3f})",
        shot["bytes"].startswith(b"\x89PNG\r\n\x1a\n")
        and len(shot["bytes"]) > 5000
        and shot["width"] >= 1024
        and shot["height"] >= 768
        and shot["distinct"] >= 32
        and shot["light"] >= 300
        and shot["dark"] >= total // 4
        and shot["chromatic"] > 0
        and diff >= 0.05,
        f"diff={diff:.3f} distinct={shot['distinct']} light={shot['light']} "
        f"dark={shot['dark']}/{total} chromatic={shot['chromatic']}",
    )

    # 9. Installed state visible in the CLI.
    installed_chunk = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store installed 2>&1; printf 'STORE_INSTALLED_RC=%s\\n' $?"),
    )
    installed_lower = base.strip_terminal_noise(installed_chunk).lower()
    checks.require(
        "rigel-store installed lists ripgrep after the GUI install",
        base.parse_value(installed_chunk, "STORE_INSTALLED_RC") == "0" and "ripgrep" in installed_lower,
        installed_lower[-4000:],
    )

    # 10. Real Alt+5 keyboard shortcut through PS/2 -> evdev -> desktop.
    base.send_monitor_key(monitor, "alt-5", 0.8)
    try:
        alt_count = base.wait_desktop_log(
            serial, state, "Rigel Store: opened", LOG_TIMEOUT, min_count=cli_count + 1
        )
    except base.TestFailure as exc:
        raise TestFailure(
            "Alt+5 did not open/focus the Store window (expected a new 'Rigel Store: opened' log line): "
            + str(exc)
        ) from None
    checks.record(
        f"Alt+5 opens/focuses the Store window in the desktop (desktop log count {cli_count} -> {alt_count})",
        True,
    )
    time.sleep(1.0)

    # 11. Real GUI removal through the Store window: Enter -> confirm, Enter -> remove.
    base.send_monitor_key(monitor, "ret", 0.8)  # first Enter asks to confirm
    base.send_monitor_key(monitor, "ret", 0.9)  # second Enter runs pacman -Rns
    base.wait_desktop_log(serial, state, "Rigel Store: remove ripgrep started", LOG_TIMEOUT, min_count=1)
    base.wait_desktop_log(serial, state, "Rigel Store: remove ripgrep ok", REMOVE_TIMEOUT, min_count=1)
    time.sleep(1.0)
    gone_chunk = run(
        serial,
        state,
        "pacman -Q ripgrep >/dev/null 2>&1; printf 'GONE_PACMAN_RC=%s\\n' $?; "
        "command -v rg >/dev/null 2>&1; printf 'GONE_ROOT_RG_RC=%s\\n' $?; "
        + as_rigel("command -v rg >/dev/null 2>&1; printf 'GONE_RIGEL_RG_RC=%s\\n' $?"),
    )
    REMOVE_LOG.write_text(base.strip_terminal_noise(gone_chunk))
    checks.require(
        "GUI Remove: ripgrep is gone (pacman -Q fails, rg not found for root or rigel)",
        base.parse_value(gone_chunk, "GONE_PACMAN_RC") != "0"
        and base.parse_value(gone_chunk, "GONE_ROOT_RG_RC") != "0"
        and base.parse_value(gone_chunk, "GONE_RIGEL_RG_RC") != "0",
        base.clean_text(gone_chunk),
    )
    installed_after = run(
        serial,
        state,
        as_rigel("/usr/bin/rigel-store installed 2>&1; printf 'STORE_INSTALLED_RC=%s\\n' $?"),
    )
    installed_after_text = base.strip_terminal_noise(installed_after)
    checks.require(
        "rigel-store installed no longer lists ripgrep after the GUI removal",
        base.parse_value(installed_after, "STORE_INSTALLED_RC") == "0"
        and "ripgrep" not in installed_after_text.lower(),
        installed_after_text[-4000:],
    )

    # 12. Real CLI install/remove of a second small Rust app: bat.
    bat_install_cmd = (
        as_rigel("/usr/bin/rigel-store install bat 2>&1")
        + "; printf 'STORE_BAT_INSTALL_RC=%s\\n' $?"
    )
    bat_install_chunk = run(serial, state, bat_install_cmd, INSTALL_TIMEOUT)
    bat_install_text = base.strip_terminal_noise(bat_install_chunk)
    bat_chunk = run(
        serial,
        state,
        "pacman -Q bat 2>&1; printf 'BAT_PACMAN_RC=%s\\n' $?; "
        + as_rigel("bat --version >/tmp/rigel-store-bat.ver 2>&1; rc=$?; head -n 1 /tmp/rigel-store-bat.ver; printf 'BAT_VERSION_RC=%s\\n' \"$rc\""),
    )
    bat_lower = base.strip_terminal_noise(bat_chunk).lower()
    checks.require(
        "CLI install bat exits 0, pacman -Q bat succeeds and `bat --version` runs as rigel",
        base.parse_value(bat_install_chunk, "STORE_BAT_INSTALL_RC") == "0"
        and base.parse_value(bat_chunk, "BAT_PACMAN_RC") == "0"
        and "bat" in bat_lower
        and base.parse_value(bat_chunk, "BAT_VERSION_RC") == "0",
        bat_install_text[-4000:] + "\n" + base.clean_text(bat_chunk),
    )
    bat_remove_cmd = (
        as_rigel("/usr/bin/rigel-store remove bat 2>&1")
        + "; printf 'STORE_BAT_REMOVE_RC=%s\\n' $?"
    )
    bat_remove_chunk = run(serial, state, bat_remove_cmd, REMOVE_TIMEOUT)
    bat_remove_text = base.strip_terminal_noise(bat_remove_chunk)
    bat_gone = run(
        serial,
        state,
        "pacman -Q bat >/dev/null 2>&1; printf 'BAT_GONE_RC=%s\\n' $?; "
        + as_rigel("command -v bat >/dev/null 2>&1; printf 'BAT_BIN_GONE_RC=%s\\n' $?"),
    )
    checks.require(
        "CLI remove bat exits 0 and bat is gone (pacman -Q fails, bat not found as rigel)",
        base.parse_value(bat_remove_chunk, "STORE_BAT_REMOVE_RC") == "0"
        and base.parse_value(bat_gone, "BAT_GONE_RC") != "0"
        and base.parse_value(bat_gone, "BAT_BIN_GONE_RC") != "0",
        bat_remove_text[-4000:] + "\n" + base.clean_text(bat_gone),
    )

    # 10. Network off: install refuses with the plain note, nothing installed.
    off_chunk = run(serial, state, "rigel-net off 2>&1; printf 'RIGEL_NET_OFF_RC=%s\\n' $?", NET_TIMEOUT)
    off_addr = run(
        serial,
        state,
        "printf 'GLOBAL_ADDR=%s\\n' \"$(ip -4 -o addr show scope global 2>/dev/null | wc -l)\"",
    )
    checks.require(
        "rigel-net off stops networking before the offline install check",
        base.parse_value(off_chunk, "RIGEL_NET_OFF_RC") == "0"
        and base.parse_int(off_addr, "GLOBAL_ADDR") == 0,
        base.clean_text(off_chunk) + "\n" + base.clean_text(off_addr),
    )
    offline_cmd = (
        as_rigel("/usr/bin/rigel-store install bat 2>&1")
        + "; printf 'STORE_OFFLINE_RC=%s\\n' $?"
    )
    offline_chunk = run(serial, state, offline_cmd, timeout=90.0)
    offline_text = base.strip_terminal_noise(offline_chunk)
    offline_lower = offline_text.lower()
    bat_chunk = run(serial, state, "pacman -Q bat >/dev/null 2>&1; printf 'BAT_INSTALLED_RC=%s\\n' $?")
    checks.require(
        "offline install fails with a plain note containing 'network is off' and 'rigel-net on', and installs nothing",
        base.parse_value(offline_chunk, "STORE_OFFLINE_RC") != "0"
        and "network is off" in offline_lower
        and "rigel-net on" in offline_lower
        and base.parse_value(bat_chunk, "BAT_INSTALLED_RC") != "0",
        offline_text[-5000:] + "\n" + base.clean_text(bat_chunk),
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

    BUILD.mkdir(parents=True, exist_ok=True)
    for old in (SERIAL_LOG, QEMU_LOG, INSTALL_LOG, REMOVE_LOG, STORE_PNG):
        try:
            old.unlink()
        except FileNotFoundError:
            pass

    workdir = Path(tempfile.mkdtemp(prefix="rigel-store-qemu-", dir=BUILD))
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    args = [
        qemu,
        "-name", "rigel-store-test",
        "-machine", "pc",
        "-m", base.RAM,
        "-smp", base.SMP,
        "-display", "none",
        "-vga", "none",
        "-device", "virtio-gpu-pci",
        *accel_args,
        "-drive", f"file={ISO},media=cdrom,readonly=on,format=raw",
        "-netdev", "user,id=n0,ipv6=off",
        "-device", "e1000,netdev=n0",
        "-serial", f"unix:{serial_sock},server=on,wait=off",
        "-monitor", f"unix:{monitor_sock},server=on,wait=off",
        "-no-reboot",
    ]
    proc = None
    serial: base.UnixSerial | None = None
    monitor: base.QemuMonitor | None = None
    checks = base.Checks("STORE")
    state = {"next": 1}
    started = time.time()
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if use_kvm else 'TCG (slow; generous timeouts)'}", flush=True)
    print("\nBooting Rigel Arch ISO (SeaBIOS) for the Rigel Store test...", flush=True)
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
        base.wait_for_desktop(serial, state, timeout=DESKTOP_TIMEOUT)
        print(f"  rigel-desktop running as rigel after {time.time() - started:.1f}s", flush=True)
        checks.record("rigel-desktop is running as the non-root live user rigel", True)

        finish_first_boot_wizard(serial, monitor, state, checks)
        run_store_checks(serial, monitor, state, checks, workdir)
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
    print(f"\nRigel Store QEMU test finished in {elapsed:.1f}s: {passed}/{len(checks.results)} checks passed")
    print(f"Logs: {SERIAL_LOG.name}, {QEMU_LOG.name}, {INSTALL_LOG.name}, {REMOVE_LOG.name}")
    if STORE_PNG.exists():
        print(f"Screenshot: {STORE_PNG} ({STORE_PNG.stat().st_size} bytes)")
    if failure or failed:
        if failed:
            print("FAIL: failed checks: " + "; ".join(failed), file=sys.stderr)
        return 1
    print(
        "PASS: Rigel Store installed ripgrep from the official Arch repos through real pacman, "
        "ran it as rigel, opened the Store window in the desktop, removed ripgrep, and refused "
        "the offline install with the plain network note"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
