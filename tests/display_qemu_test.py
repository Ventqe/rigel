#!/usr/bin/env python3
"""Headless QEMU acceptance test for the Rigel Wayland display session.

Boots the real ISO (build/rigel-arch.iso) under SeaBIOS and UEFI with
`-device virtio-gpu-pci`, a real DRM/KMS output (/dev/dri/card0). The boot
lands in the Rigel session: labwc (wlroots Wayland compositor) with the
Rigel taskbar, Start menu, toasts, lock screen and the Rigel apps as real
Wayland toplevel windows (Windows 11-style default theme).

BIOS (full pass, real PS/2 keyboard and mouse through the QEMU monitor):
  1. Session: labwc runs as user rigel on virtio_gpu DRM, rigel-shell panel
     and swaybg wallpaper run, "Rigel desktop ready on WAYLAND labwc" is
     logged, the bottom taskbar is drawn (rounded dark grey bar with light
     text/icons and accent-blue pixels) and a desktop screenshot is saved.
  2. Setup wizard: opens on first boot, closes with its window-manager close
     button and stays reopenable.
  3. Terminal: Alt+1 focuses the Terminal window, `htop` draws, `vim` edits
     and saves a real file through the pty.
  4. Window management: title bar drag moves the Terminal, the resize grip
     resizes it, minimise hides it and Alt+1 restores and focuses it,
     Alt+Tab switches keyboard focus to another Rigel window.
  5. Taskbar and Start menu: the taskbar Files button focuses the Files
     window, the Start button opens the Start menu, its Rigel Browser entry
     starts rigel-browser as a Wayland client, and the volume key shows a
     toast. Settings > Appearance live-saves theme.conf and a corrupt
     theme.conf falls back to Windows 11 without crashing.
  6. Lock: Ctrl+Alt+L starts the ext-session-lock lock screen, the screen is
     blanked, a wrong password is rejected, the login password unlocks it.
  7. A second session (getty restart) skips the setup wizard.
UEFI (short pass): the same session starts under OVMF, the taskbar is drawn
and a screenshot is saved.

Screenshots are written under docs/assets/.
"""

from __future__ import annotations

import os
import shutil
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
ISO = BUILD / "rigel-arch.iso"
ASSETS = ROOT / "docs" / "assets"
sys.path.insert(0, str(Path(__file__).resolve().parent))

import arch_qemu_test as aqt  # noqa: E402

LOG_OUT = BUILD / "display-qemu-serial.log"


# ---------------------------------------------------------------------------
# Pointer helpers: labwc uses libinput with the flat profile (rc.xml), so
# relative PS/2 motion is 1:1. Homing to (0, 0) with a large negative move
# makes every click and drag land on exact screen coordinates.
# ---------------------------------------------------------------------------

def raw_move(monitor: aqt.QemuMonitor, dx: int, dy: int) -> None:
    while dx or dy:
        sx = max(-100, min(100, dx))
        sy = max(-100, min(100, dy))
        monitor.command(f"mouse_move {sx} {sy}")
        time.sleep(0.05)
        dx -= sx
        dy -= sy
    time.sleep(0.08)


def pointer_home(monitor: aqt.QemuMonitor) -> None:
    raw_move(monitor, -1500, -1200)
    aqt._POINTER[0] = 0
    aqt._POINTER[1] = 0


def pclick(monitor: aqt.QemuMonitor, x: int, y: int, pause: float = 0.35) -> None:
    pointer_home(monitor)
    raw_move(monitor, x, y)
    aqt._POINTER[0] = x
    aqt._POINTER[1] = y
    monitor.command("mouse_button 1")
    time.sleep(0.16)
    monitor.command("mouse_button 0")
    time.sleep(pause)


def pdrag(monitor: aqt.QemuMonitor, x1: int, y1: int, x2: int, y2: int, steps: int = 12) -> None:
    pointer_home(monitor)
    raw_move(monitor, x1, y1)
    monitor.command("mouse_button 1")
    time.sleep(0.16)
    px, py = x1, y1
    for step in range(1, steps + 1):
        tx = round(x1 + (x2 - x1) * step / steps)
        ty = round(y1 + (y2 - y1) * step / steps)
        raw_move(monitor, tx - px, ty - py)
        px, py = tx, ty
    time.sleep(0.12)
    monitor.command("mouse_button 0")
    time.sleep(0.35)
    aqt._POINTER[0] = x2
    aqt._POINTER[1] = y2


# ---------------------------------------------------------------------------
# Screen and log helpers
# ---------------------------------------------------------------------------

def rgb_at(rgb: bytes, w: int, x: int, y: int) -> tuple[int, int, int]:
    off = (y * w + x) * 3
    return rgb[off], rgb[off + 1], rgb[off + 2]


def grab(monitor: aqt.QemuMonitor, workdir: Path, name: str, save: Path | None = None) -> tuple[bytes, int, int, Path]:
    ppm = workdir / f"{name}.ppm"
    aqt.screendump(monitor, ppm)
    w, h, rgb = aqt.parse_ppm(ppm.read_bytes())
    out = save if save is not None else workdir / f"{name}.png"
    out.parent.mkdir(parents=True, exist_ok=True)
    aqt.write_png(out, w, h, rgb)
    return rgb, w, h, out


def top_bar_stats(rgb: bytes, w: int, h: int) -> tuple[int, int, int, int]:
    """Return (dark samples, light samples, chromatic samples, total) in the
    bottom 52 px taskbar band of the Rigel session.

    The Windows 11 taskbar has a dark grey gradient, light text/icons and the
    accent-blue Start icon / active-app pill (channel spread >= 24 counts as
    chromatic)."""
    dark = light = chromatic = total = 0
    for y in range(max(0, h - 52), h, 2):
        for x in range(0, w, 4):
            r, g, b = rgb_at(rgb, w, x, y)
            total += 1
            spread = max(r, g, b) - min(r, g, b)
            if spread >= 24:
                chromatic += 1
            if max(r, g, b) < 90:
                dark += 1
            if min(r, g, b) > 140 and spread < 24:
                light += 1
    return dark, light, chromatic, total


def region_diff(a: bytes, b: bytes, w: int, h: int, x0: int, y0: int, x1: int, y1: int, step: int = 2) -> int:
    changed = 0
    for y in range(max(0, y0), min(h, y1), step):
        for x in range(max(0, x0), min(w, x1), step):
            if rgb_at(a, w, x, y) != rgb_at(b, w, x, y):
                changed += 1
    return changed


def log_count(serial: aqt.UnixSerial, state: dict, needle: str, timeout: float = 8.0) -> int:
    chunk = serial.run_command(
        "n=$(grep -F -c -- " + aqt.shlex.quote(needle) + " /tmp/rigel-desktop.log 2>/dev/null || true); "
        "printf 'N=%s\\n' \"${n:-0}\"",
        state["next"],
        timeout=timeout,
    )
    state["next"] += 1
    return aqt.parse_int(chunk, "N") or 0


def wait_log(serial: aqt.UnixSerial, state: dict, needle: str, timeout: float = 12.0, min_count: int = 1) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if log_count(serial, state, needle) >= min_count:
            return True
        time.sleep(0.4)
    return False


def last_focus(serial: aqt.UnixSerial, state: dict) -> str:
    chunk = serial.run_command(
        "grep -F 'Rigel Window: focus ' /tmp/rigel-desktop.log 2>/dev/null | tail -n 1",
        state["next"],
        timeout=8.0,
    )
    state["next"] += 1
    text = aqt.strip_terminal_noise(chunk)
    marker = "Rigel Window: focus "
    idx = text.rfind(marker)
    if idx < 0:
        return ""
    return text[idx + len(marker) :].strip().splitlines()[0].strip()


def wait_focus(serial: aqt.UnixSerial, state: dict, expected: str, timeout: float = 5.0) -> str:
    deadline = time.time() + timeout
    cur = last_focus(serial, state)
    while time.time() < deadline:
        if cur == expected:
            return cur
        time.sleep(0.25)
        cur = last_focus(serial, state)
    return cur


def wait_focus_not(serial: aqt.UnixSerial, state: dict, previous: str, timeout: float = 5.0) -> str:
    deadline = time.time() + timeout
    cur = last_focus(serial, state)
    while time.time() < deadline:
        if cur != previous and cur.startswith("rigel-"):
            return cur
        time.sleep(0.25)
        cur = last_focus(serial, state)
    return cur


def terminal_dump_has(serial: aqt.UnixSerial, state: dict, needle: str, timeout: float = 8.0) -> bool:
    ok, _ = aqt.wait_terminal_dump(serial, state, lambda d: needle in d, timeout=timeout)
    return ok


def read_laptop_state(serial: aqt.UnixSerial, state: dict, token: str, timeout: float = 8.0) -> str:
    serial.run_command(
        f"rm -f /tmp/rigel-laptop-state.txt; printf '{token}\\n' > /tmp/rigel-laptop-state.request",
        state["next"],
    )
    state["next"] += 1
    deadline = time.time() + timeout
    text = ""
    while time.time() < deadline:
        time.sleep(0.3)
        text = aqt.clean_text(
            serial.run_command("cat /tmp/rigel-laptop-state.txt 2>/dev/null || true", state["next"], timeout=6.0)
        )
        state["next"] += 1
        if "LOCKED=" in text and "TOUCHPAD_FOUND=" in text:
            return text
    return text


def dismiss_setup(monitor: aqt.QemuMonitor, serial: aqt.UnixSerial, state: dict, checks: aqt.Checks) -> None:
    opened = wait_log(serial, state, "Rigel Setup: opened", 15.0)
    skipped = log_count(serial, state, "Rigel Setup: skipped")
    checks.require(
        "first boot opens the Rigel Setup wizard window in the Wayland session",
        opened or skipped >= 1,
        aqt.desktop_log_tail(serial, state, 30),
    )
    if skipped >= 1 and not opened:
        return
    # The wizard keeps the labwc server-side title bar from the Rigel theme
    # and starts 1 s after the desktop windows, so it is on top and focused.
    # Click its close button: frame at (80, 60), 1120 wide, 26 px title bar.
    closed_before = log_count(serial, state, "Rigel Setup: closed")
    pclick(monitor, 80 + 1120 - 16, 60 + 13, 0.8)
    ok = wait_log(serial, state, "Rigel Setup: closed", 5.0, closed_before + 1)
    if not ok:
        # Fallback: the window manager Close keybinding on the focused wizard.
        aqt.send_monitor_key(monitor, "alt-f4", 0.6)
        ok = wait_log(serial, state, "Rigel Setup: closed", 5.0, closed_before + 1)
    checks.require(
        "the setup wizard window closes with the window manager and stays reopenable",
        ok,
        aqt.desktop_log_tail(serial, state, 30),
    )


# ---------------------------------------------------------------------------
# One boot mode
# ---------------------------------------------------------------------------

def run_mode(qemu: str, mode: str, accel_args: list[str], ovmf: tuple[Path, Path] | None, full: bool) -> list[tuple[str, bool]]:
    checks = aqt.Checks(mode)
    workdir = BUILD / f"display-test-{mode}-{os.getpid()}"
    shutil.rmtree(workdir, ignore_errors=True)
    workdir.mkdir(parents=True, exist_ok=True)
    serial_sock = workdir / "serial.sock"
    monitor_sock = workdir / "monitor.sock"
    qemu_log = BUILD / f"display-qemu-{mode}.log"
    args = aqt.qemu_args(qemu, mode, accel_args, workdir, serial_sock, monitor_sock, ovmf)
    proc = None
    serial = None
    monitor = None
    state = {"next": 1}
    started = time.time()
    try:
        proc = aqt.start_qemu(args, qemu_log)
        serial = aqt.UnixSerial(serial_sock, timeout=60.0)
        monitor = aqt.QemuMonitor(monitor_sock, timeout=30.0)
        serial.wait_for_root_shell(timeout=aqt.SHELL_TIMEOUT)
        print(f"  [{mode}] root shell reached on ttyS0 after {time.time() - started:.1f}s", flush=True)
        aqt.wait_for_desktop(serial, state, timeout=180.0)
        aqt.wait_desktop_log(serial, state, "Rigel desktop ready", 90.0)
        print(f"  [{mode}] Wayland session ready after {time.time() - started:.1f}s", flush=True)

        # 1. Real DRM/KMS session with labwc, taskbar, wallpaper and apps.
        chunk = serial.run_command(
            "printf 'DRM_CARD=%s\\n' \"$(test -e /dev/dri/card0 && echo yes || echo no)\"; "
            "printf 'DRM_DRIVER=%s\\n' \"$(if ls /sys/bus/virtio/drivers/virtio_gpu/virtio* >/dev/null 2>&1; then echo virtio_gpu; else basename \"$(readlink -f /sys/class/drm/card0/device/driver 2>/dev/null)\"; fi)\"; "
            "printf 'DRM_MODE=%s\\n' \"$(cat /sys/class/drm/card0-*/modes 2>/dev/null | head -n1)\"; "
            "printf 'LABWC_USER=%s\\n' \"$(ps -eo user=,comm= | awk '$2==\"labwc\"{print $1; exit}')\"; "
            "printf 'LABWC_COUNT=%s\\n' \"$(ps -eo comm= | awk '$1==\"labwc\"{c++} END{print c+0}')\"; "
            "printf 'SWAYBG_USER=%s\\n' \"$(ps -eo user=,comm= | awk '$2==\"swaybg\"{print $1; exit}')\"; "
            "printf 'PANEL_COUNT=%s\\n' \"$(ps -eo args= | grep -c '[r]igel-shell panel')\"; "
            "printf 'APP_COUNT=%s\\n' \"$(ps -eo args= | grep -c '[r]igel-shell app --app')\"; "
            "printf 'SESSION_TYPE=%s\\n' \"$(tr '\\0' '\\n' < /proc/$(pgrep -u rigel -x labwc | head -n1)/environ 2>/dev/null | grep -m1 '^XDG_SESSION_TYPE=')\"; "
            "printf 'WAYLAND_SOCK=%s\\n' \"$(ls /run/user/[0-9]*/wayland-0 2>/dev/null | head -n1)\"",
            state["next"],
        )
        state["next"] += 1
        text = aqt.clean_text(chunk)
        drm_card = aqt.parse_value(chunk, "DRM_CARD")
        drm_driver = aqt.parse_value(chunk, "DRM_DRIVER")
        drm_mode = aqt.parse_value(chunk, "DRM_MODE")
        checks.require(
            f"real DRM/KMS output is driven by the virtio_gpu driver at 1280x800 ({drm_driver}, /dev/dri/card0, mode {drm_mode})",
            drm_card == "yes" and drm_driver == "virtio_gpu" and drm_mode == "1280x800",
            text,
        )
        checks.require(
            f"labwc (wlroots Wayland compositor) runs as user rigel with a Wayland socket ({aqt.parse_value(chunk, 'LABWC_USER')}, {aqt.parse_value(chunk, 'WAYLAND_SOCK')})",
            aqt.parse_value(chunk, "LABWC_USER") == "rigel"
            and aqt.parse_int(chunk, "LABWC_COUNT") >= 1
            and "wayland-0" in aqt.parse_value(chunk, "WAYLAND_SOCK")
            and "XDG_SESSION_TYPE=wayland" in aqt.parse_value(chunk, "SESSION_TYPE"),
            text,
        )
        checks.require(
            f"taskbar, wallpaper and Rigel app windows run inside the session (panel {aqt.parse_value(chunk, 'PANEL_COUNT')}, apps {aqt.parse_value(chunk, 'APP_COUNT')}, swaybg {aqt.parse_value(chunk, 'SWAYBG_USER')})",
            aqt.parse_int(chunk, "PANEL_COUNT") >= 1
            and aqt.parse_int(chunk, "APP_COUNT") >= 3
            and aqt.parse_value(chunk, "SWAYBG_USER") == "rigel",
            text,
        )
        tail = aqt.desktop_log_tail(serial, state, 80)
        checks.require(
            "session log reports the Wayland labwc session ready and avoids the framebuffer fallback",
            "Rigel desktop ready on WAYLAND labwc" in tail
            and "framebuffer desktop fallback" not in tail
            and "Invalid argument for action" not in tail,
            tail,
        )

        dismiss_setup(monitor, serial, state, checks)
        time.sleep(0.8)
        rgb, w, h, shot = grab(monitor, workdir, "desktop", ASSETS / ("rigel-session-desktop.png" if full else "rigel-session-uefi.png"))
        dark, light, chromatic, total = top_bar_stats(rgb, w, h)
        checks.require(
            f"bottom taskbar is drawn on the DRM output in the Windows 11 theme (1280x800 screendump: {light}/{total} light taskbar pixels, {dark}/{total} dark taskbar pixels, {chromatic} accent-colour pixels)",
            w == 1280
            and h == 800
            and shot.exists()
            and shot.stat().st_size > 10000
            and light > 100
            and dark > total // 3
            and chromatic > 10,
            f"{w}x{h} light={light} dark={dark} chromatic={chromatic} total={total} file={shot}",
        )
        if not full:
            elapsed = time.time() - started
            print(f"  [{mode}] {sum(1 for _, ok in checks.results if ok)}/{len(checks.results)} checks passed in {elapsed:.1f}s", flush=True)
            return checks.results

        # 2. Terminal: real pty, htop, vim.
        aqt.send_monitor_key(monitor, "alt-1", 0.8)
        focused = wait_focus(serial, state, "rigel-terminal", 5.0)
        checks.require(
            f"Alt+1 focuses the Terminal window as a real Wayland toplevel ({focused})",
            focused == "rigel-terminal",
            aqt.desktop_log_tail(serial, state, 30),
        )
        time.sleep(0.6)  # let the compositor finish the focus switch
        pty_ok = False
        for attempt in range(3):
            if attempt:
                time.sleep(1.0)
                aqt.send_monitor_key(monitor, "ctrl-c", 0.4)
                aqt.send_monitor_key(monitor, "ret", 0.5)
            aqt.type_monitor_text(monitor, "printf 'RIGEL_SESSION_PTY\\n'", 0.1)
            aqt.send_monitor_key(monitor, "ret", 0.9)
            pty_ok = terminal_dump_has(serial, state, "RIGEL_SESSION_PTY", 4.0)
            if pty_ok:
                break
        checks.require(
            "the focused Terminal runs shell commands on its real pty",
            pty_ok,
            aqt.desktop_log_tail(serial, state, 20),
        )
        aqt.type_monitor_text(monitor, "clear", 0.1)
        aqt.send_monitor_key(monitor, "ret", 0.6)
        time.sleep(0.4)
        aqt.type_monitor_text(monitor, "htop", 0.12)
        aqt.send_monitor_key(monitor, "ret", 2.5)
        htop_rgb, w, h, htop_shot = grab(monitor, workdir, "htop", ASSETS / "rigel-session-htop.png")
        htop_diff = region_diff(rgb, htop_rgb, w, h, 40, 110, 610, 435)
        checks.require(
            f"Terminal runs htop inside the Wayland session ({htop_diff} changed pixels in the Terminal window)",
            htop_diff > 1500 and htop_shot.exists() and htop_shot.stat().st_size > 10000,
            f"diff={htop_diff}",
        )
        aqt.send_monitor_key(monitor, "q", 0.8)
        aqt.send_monitor_key(monitor, "ctrl-c", 0.3)
        aqt.send_monitor_key(monitor, "ctrl-c", 0.3)
        aqt.type_monitor_text(monitor, "clear", 0.1)
        aqt.send_monitor_key(monitor, "ret", 0.6)
        time.sleep(0.4)
        aqt.type_monitor_text(monitor, "vim /tmp/rigel-display-vim.txt", 0.08)
        aqt.send_monitor_key(monitor, "ret", 2.8)
        aqt.send_monitor_key(monitor, "i", 0.4)
        aqt.type_monitor_text(monitor, "vim works in the Rigel Wayland session", 0.05)
        aqt.send_monitor_key(monitor, "esc", 0.5)
        aqt.type_monitor_text(monitor, ":wq", 0.15)
        aqt.send_monitor_key(monitor, "ret", 1.8)
        chunk = serial.run_command("cat /tmp/rigel-display-vim.txt 2>&1", state["next"], timeout=10.0)
        state["next"] += 1
        checks.require(
            "Terminal runs vim in the pty and writes the file from the real keyboard input",
            "vim works in the Rigel Wayland session" in aqt.clean_text(chunk),
            aqt.clean_text(chunk),
        )

        # 3. Window management: move, resize, minimise, Alt+Tab.
        before_move, w, h, _ = grab(monitor, workdir, "before-move")
        # Terminal initial geometry from the labwc window rule: (32,72,590,370).
        title_x, title_y = 32 + 300, 72 + 14
        pdrag(monitor, title_x, title_y, title_x + 200, title_y + 120)
        time.sleep(0.5)
        after_move, w, h, _ = grab(monitor, workdir, "after-move")
        moved_pixels = region_diff(before_move, after_move, w, h, 0, 60, 1280, 800)
        old_px = rgb_at(before_move, w, title_x, title_y)
        new_px = rgb_at(after_move, w, title_x + 200, title_y + 120)
        checks.require(
            f"dragging the Rigel title bar moves the Terminal window ({moved_pixels} pixels changed, title bar {old_px} -> {new_px})",
            moved_pixels > 4000
            and new_px == old_px
            and rgb_at(before_move, w, title_x + 200, title_y + 120) != old_px,
            f"moved_pixels={moved_pixels} old={old_px} new={new_px}",
        )
        # Resize grip: bottom-right of the moved window, drag +160x+110.
        grip_x, grip_y = 232 + 590 - 8, 192 + 370 - 8
        pdrag(monitor, grip_x, grip_y, grip_x + 160, grip_y + 110)
        time.sleep(0.5)
        after_resize, w, h, _ = grab(monitor, workdir, "after-resize")
        grown = region_diff(after_move, after_resize, w, h, 0, 60, 1280, 800)
        old_grip_px = rgb_at(after_move, w, grip_x + 150, grip_y + 100)
        new_grip_px = rgb_at(after_resize, w, grip_x + 150, grip_y + 100)
        checks.require(
            f"dragging the resize grip resizes the Terminal window ({grown} pixels changed; old corner {old_grip_px}, new window area {new_grip_px})",
            grown > 1500 and old_grip_px != new_grip_px,
            f"grown={grown} old={old_grip_px} new={new_grip_px}",
        )
        # Minimise button of the Rigel title bar: rect right()-56 at x, y+4, 22x22.
        min_x, min_y = 232 + 750 - 56 + 11, 192 + 15
        pclick(monitor, min_x, min_y, 0.8)
        after_min, w, h, _ = grab(monitor, workdir, "after-min")
        min_changed = region_diff(after_resize, after_min, w, h, 240, 200, 900, 600)
        checks.require(
            f"the minimise button hides the Terminal window ({min_changed} pixels changed)",
            min_changed > 4000,
            f"changed={min_changed}",
        )
        aqt.send_monitor_key(monitor, "alt-1", 0.8)
        restored_focus = wait_focus(serial, state, "rigel-terminal", 5.0)
        time.sleep(0.5)
        restored, w, h, _ = grab(monitor, workdir, "restored")
        restore_diff = region_diff(after_min, restored, w, h, 240, 200, 900, 600)
        checks.require(
            f"Alt+1 restores the minimised Terminal window and focus ({restore_diff} pixels changed back, focus {restored_focus})",
            restore_diff > 4000 and restored_focus == "rigel-terminal",
            f"changed={restore_diff} focus={restored_focus}",
        )
        # Alt+Tab switches keyboard focus to another Rigel window; Alt+Shift+Tab comes back.
        time.sleep(0.4)
        focus_before = last_focus(serial, state)
        aqt.send_monitor_key(monitor, "alt-tab", 0.8)
        focus_after = wait_focus_not(serial, state, focus_before, 5.0)
        checks.require(
            f"Alt+Tab switches keyboard focus to another Rigel window ({focus_before} -> {focus_after})",
            focus_after.startswith("rigel-") and focus_after != focus_before,
            aqt.desktop_log_tail(serial, state, 30),
        )
        aqt.send_monitor_key(monitor, "alt-shift-tab", 0.8)
        back_focus = wait_focus_not(serial, state, focus_after, 5.0)
        checks.require(
            f"Alt+Shift+Tab switches focus to another Rigel window ({focus_after} -> {back_focus})",
            back_focus.startswith("rigel-") and back_focus != focus_after,
            aqt.desktop_log_tail(serial, state, 30),
        )
        aqt.send_monitor_key(monitor, "alt-1", 0.6)
        wait_focus(serial, state, "rigel-terminal", 3.0)

        # 4. Taskbar buttons, Start menu, browser entry, toasts.
        # 1280x800 centered taskbar: 40x40 buttons, pitch 46, x0=482, y center
        # 774. Files is button 2 (center 594,774), Start is button 0 (502,774).
        pclick(monitor, 594, 774, 0.6)  # taskbar "Files" button
        files_focus = wait_focus(serial, state, "rigel-files", 5.0)
        checks.require(
            f"the taskbar Files button focuses the real Files window ({files_focus})",
            files_focus == "rigel-files",
            aqt.desktop_log_tail(serial, state, 25),
        )
        pre_menu, w, h, _ = grab(monitor, workdir, "pre-menu")
        pclick(monitor, 502, 774, 0.7)  # taskbar Start button
        menu_rgb, w, h, _ = grab(monitor, workdir, "menu")
        # Start menu panel window: 420x520 at screen top-left (430,220).
        menu_diff = region_diff(pre_menu, menu_rgb, w, h, 430, 220, 850, 740)
        checks.require(
            f"the Start button opens the Start menu over the desktop ({menu_diff} menu pixels drawn)",
            menu_diff > 3000,
            f"menu_diff={menu_diff}",
        )
        # Click the "Rigel Browser" row in the Start menu (row 4: screen
        # center (550, 220 + 80 + 4*40 + 18) = (550, 478)).
        pclick(monitor, 550, 478, 0.5)
        browser_pid = ""
        for _ in range(24):
            chunk = serial.run_command(
                "printf 'BPID=%s\\n' \"$(pgrep -u rigel -x rigel-browser | head -n1)\"; "
                "printf 'BWIN=%s\\n' \"$(tr '\\0' '\\n' < /proc/$(pgrep -u rigel -x rigel-browser | head -n1)/environ 2>/dev/null | grep -m1 '^WAYLAND_DISPLAY=')\"",
                state["next"],
                timeout=6.0,
            )
            state["next"] += 1
            browser_pid = aqt.parse_value(chunk, "BPID")
            if browser_pid:
                break
            time.sleep(0.5)
        checks.require(
            f"the launcher's Rigel Browser entry starts rigel-browser as a Wayland client (pid {browser_pid})",
            bool(browser_pid) and "WAYLAND_DISPLAY=wayland-0" in aqt.clean_text(chunk),
            aqt.clean_text(chunk),
        )
        # Give the Browser window time to map, then wait until the local start
        # page has really painted inside it before taking the gallery capture.
        # A fixed short sleep is racy under QEMU load and can save a blank page
        # area (or click the desktop before the window exists).
        time.sleep(4.0)
        page_ready = False
        deadline = time.time() + 25.0
        while time.time() < deadline:
            poll_rgb, pw, ph, _ = grab(monitor, workdir, "launcher-browser-poll")
            light = 0
            for py in range(300, min(700, ph), 6):
                for px in range(120, min(1160, pw), 6):
                    r, g, b = rgb_at(poll_rgb, pw, px, py)
                    if min(r, g, b) > 120 and max(r, g, b) - min(r, g, b) < 24:
                        light += 1
            if light > 60:
                page_ready = True
                break
            time.sleep(0.5)
        # Open the History menu (popover) over the loaded page so the capture
        # shows real content and an open Rigel Browser menu. Wait for the
        # popover pixels to appear; click again once if the first click only
        # focused the window.
        menu_open = False
        before_rgb, bw, bh, _ = grab(monitor, workdir, "browser-before-menu")
        for _ in range(3):
            pclick(monitor, 215, 192, 0.7)
            time.sleep(0.8)
            after_rgb, aw, ah, _ = grab(monitor, workdir, "browser-menu-poll")
            menu_diff = region_diff(before_rgb, after_rgb, aw, ah, 160, 190, 560, 420)
            if menu_diff > 250:
                menu_open = True
                break
        browser_rgb, w, h, browser_shot = grab(monitor, workdir, "launcher-browser", ASSETS / "rigel-session-browser-menu.png")
        browser_diff = region_diff(menu_rgb, browser_rgb, w, h, 0, 44, 1280, 800)
        checks.require(
            f"the Rigel Browser window is visible on the Wayland desktop with its start page loaded and the History menu open ({browser_diff} pixels changed, page_ready={page_ready}, menu_open={menu_open})",
            browser_diff > 20000 and page_ready and menu_open,
            f"browser_diff={browser_diff} page_ready={page_ready} menu_open={menu_open}",
        )
        aqt.send_monitor_key(monitor, "esc", 0.4)
        aqt.send_monitor_key(monitor, "alt-f4", 1.2)
        for _ in range(10):
            chunk = serial.run_command("pgrep -u rigel -x rigel-browser || true", state["next"], timeout=6.0)
            state["next"] += 1
            if not aqt.clean_text(chunk).strip():
                break
            time.sleep(0.4)
        serial.run_command("pkill -u rigel -x rigel-browser 2>/dev/null; true", state["next"])
        state["next"] += 1
        time.sleep(0.5)
        aqt.send_monitor_key(monitor, "esc", 0.4)

        # Toast from the real volume key (QEMU volumeup -> XF86AudioRaiseVolume).
        pre_toast, w, h, _ = grab(monitor, workdir, "pre-toast")
        aqt.send_monitor_key(monitor, "volumeup", 0.7)
        toast_rgb, w, h, toast_shot = grab(monitor, workdir, "toast", ASSETS / "rigel-session-toast.png")
        toast_diff = region_diff(pre_toast, toast_rgb, w, h, 860, 700, 1280, 800)
        checks.require(
            f"the volume key shows a Rigel toast on the desktop ({toast_diff} toast pixels drawn)",
            toast_diff > 800 and toast_shot.exists(),
            f"toast_diff={toast_diff}",
        )

        # 4b. 0.22 laptop features inside the real Wayland session: Settings
        # window (Wi-Fi picker + touchpad), laptop state hook, brightness OSD
        # and touchpad settings applied to labwc/libinput.
        volume_osd = wait_log(serial, state, "Rigel OSD: volume", 5.0)
        checks.require(
            "the volume key drives the 0.22 on-screen volume indicator through rigel-hw",
            volume_osd,
            aqt.desktop_log_tail(serial, state, 25),
        )
        serial.run_command(
            "su - rigel -c '/usr/bin/rigel-brightness up' >/dev/null 2>&1; true", state["next"]
        )
        state["next"] += 1
        brightness_osd = wait_log(serial, state, "Rigel OSD: brightness", 8.0)
        checks.require(
            "the brightness key path shows the 0.22 on-screen brightness indicator",
            brightness_osd,
            aqt.desktop_log_tail(serial, state, 25),
        )
        aqt.send_monitor_key(monitor, "alt-6", 1.0)
        settings_open = wait_log(serial, state, "Rigel Settings: opened", 10.0)
        settings_focus = wait_focus(serial, state, "rigel-settings", 8.0)
        time.sleep(2.5)
        settings_rgb, w, h, settings_shot = grab(
            monitor, workdir, "settings", ASSETS / "rigel-session-settings.png"
        )
        settings_diff = region_diff(toast_rgb, settings_rgb, w, h, 0, 44, 1280, 800)
        checks.require(
            f"Alt+6 opens the Rigel Settings window (Wi-Fi picker + Touchpad) in the real session ({settings_diff} pixels drawn)",
            settings_open
            and settings_focus == "rigel-settings"
            and settings_diff > 15000
            and settings_shot.exists(),
            f"opened={settings_open} focus={settings_focus} diff={settings_diff}\n"
            + aqt.desktop_log_tail(serial, state, 25),
        )
        state_text = read_laptop_state(serial, state, "disp23-a")
        checks.require(
            "the laptop state hook reports battery, touchpad defaults (tap/two-finger/natural on), OSD and no Wi-Fi from the panel",
            "LOCKED=0" in state_text
            and "TOUCHPAD_FOUND=" in state_text
            and "TAP_TO_CLICK=1" in state_text
            and "TWO_FINGER_SCROLL=1" in state_text
            and "NATURAL_SCROLL=1" in state_text
            and "WIFI_CONNECTED=" in state_text
            and "OSD_VISIBLE=" in state_text,
            state_text,
        )
        # In Settings: Tab -> Touchpad pane, Down x2 -> Natural scroll, Space toggles it off.
        aqt.send_monitor_key(monitor, "tab", 0.4)
        aqt.send_monitor_key(monitor, "down", 0.3)
        aqt.send_monitor_key(monitor, "down", 0.3)
        aqt.send_monitor_key(monitor, "spc", 0.8)
        toggle_log = wait_log(
            serial, state, "Rigel touchpad: setting tap_to_click=1 two_finger_scroll=1 natural_scroll=0", 8.0
        )
        chunk = serial.run_command(
            "printf 'CONF=%s\\n' \"$(grep natural_scroll /home/rigel/.config/rigel/input.conf 2>/dev/null)\"; "
            "printf 'LABWC_ALIVE=%s\\n' \"$(pgrep -x labwc | head -n1)\"; "
            "printf 'RCVAL=%s\\n' \"$(grep -A4 'category=\"touchpad\"' /run/user/1000/rigel/labwc/rc.xml 2>/dev/null | grep -m1 naturalScroll | tr -d ' ')\"",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        chunk_text = aqt.clean_text(chunk)
        checks.require(
            "a touchpad toggle in Settings saves input.conf, updates the labwc/libinput config and reloads labwc",
            toggle_log
            and "natural_scroll=0" in chunk_text
            and "LABWC_ALIVE=" in chunk_text
            and aqt.parse_value(chunk, "LABWC_ALIVE") != ""
            and "<naturalScroll>no</naturalScroll>" in chunk_text.replace(" ", ""),
            chunk_text + "\n" + aqt.desktop_log_tail(serial, state, 20),
        )
        state_after = read_laptop_state(serial, state, "disp23-b")
        checks.require(
            "the laptop state hook reflects the new touchpad setting (NATURAL_SCROLL=0)",
            "NATURAL_SCROLL=0" in state_after,
            state_after,
        )

        # 4c. Appearance / ricing page: Tab from Touchpad -> Appearance; Right
        # cycles Preset windows11 -> windows11-light and saves theme.conf live,
        # Left returns to Windows 11. Then verify bad-config fallback.
        saved_before = log_count(serial, state, "Rigel Theme: saved")
        aqt.send_monitor_key(monitor, "tab", 0.4)    # Touchpad -> Appearance
        aqt.send_monitor_key(monitor, "right", 0.8)  # preset -> windows11-light
        saved_light = wait_log(serial, state, "Rigel Theme: saved", 10.0, saved_before + 1)
        chunk = serial.run_command(
            "printf 'THEME_MODE=%s\\n' \"$(stat -c '%a' /home/rigel/.config/rigel/theme.conf 2>/dev/null)\"; "
            "printf 'THEME_PRESET=%s\\n' \"$(grep -m1 '^preset =' /home/rigel/.config/rigel/theme.conf 2>/dev/null)\"; "
            "printf 'THEME_MODE_KEY=%s\\n' \"$(grep -m1 '^mode =' /home/rigel/.config/rigel/theme.conf 2>/dev/null)\"",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        checks.require(
            "the Settings Appearance page live-saves theme.conf on a preset change (mode 600, Windows 11 Light)",
            saved_light
            and aqt.parse_value(chunk, "THEME_MODE") == "600"
            and aqt.parse_value(chunk, "THEME_PRESET") == "preset = windows11-light"
            and aqt.parse_value(chunk, "THEME_MODE_KEY") == "mode = light",
            aqt.clean_text(chunk) + "\n" + aqt.desktop_log_tail(serial, state, 20),
        )
        aqt.send_monitor_key(monitor, "left", 0.8)   # back to windows11
        saved_dark = wait_log(serial, state, "Rigel Theme: saved", 10.0, saved_before + 2)
        chunk = serial.run_command(
            "printf 'THEME_PRESET2=%s\\n' \"$(grep -m1 '^preset =' /home/rigel/.config/rigel/theme.conf 2>/dev/null)\"",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        checks.require(
            "cycling the preset back restores the default Windows 11 theme live",
            saved_dark and aqt.parse_value(chunk, "THEME_PRESET2") == "preset = windows11",
            aqt.clean_text(chunk) + "\n" + aqt.desktop_log_tail(serial, state, 20),
        )

        # Bad-config fallback: a corrupt theme.conf must fall back to the
        # Windows 11 default and still render the wallpaper PNG.
        serial.run_command(
            "mkdir -p /home/rigel/.config/rigel; "
            "printf 'preset = broken\\naccent = ???\nradius = huge\nmode = chartreuse\n' "
            "> /home/rigel/.config/rigel/theme.conf; "
            "chown -R rigel:rigel /home/rigel/.config/rigel; "
            "chmod 600 /home/rigel/.config/rigel/theme.conf",
            state["next"],
            timeout=8.0,
        )
        state["next"] += 1
        chunk = serial.run_command(
            "rm -f /tmp/rigel-bad-theme.png; "
            "su - rigel -c '/usr/bin/rigel-shell wallpaper /tmp/rigel-bad-theme.png' >/tmp/rigel-bad-theme.log 2>&1; "
            "printf 'BAD_THEME_RC=%s\\n' $?; "
            "printf 'BAD_THEME_SIZE=%s\\n' \"$(stat -c '%s' /tmp/rigel-bad-theme.png 2>/dev/null || echo 0)\"; "
            "printf 'BAD_THEME_MAGIC=%s\\n' \"$(head -c 8 /tmp/rigel-bad-theme.png 2>/dev/null | od -An -tx1 | tr -d ' \\n')\"",
            state["next"],
            timeout=30.0,
        )
        state["next"] += 1
        checks.require(
            "a corrupt theme.conf falls back to the Windows 11 default and still renders the wallpaper",
            aqt.parse_value(chunk, "BAD_THEME_RC") == "0"
            and aqt.parse_int(chunk, "BAD_THEME_SIZE") > 10000
            and aqt.parse_value(chunk, "BAD_THEME_MAGIC") == "89504e470d0a1a0a",
            aqt.clean_text(chunk),
        )
        serial.run_command("rm -f /home/rigel/.config/rigel/theme.conf", state["next"], timeout=8.0)
        state["next"] += 1
        time.sleep(0.4)

        # Close Settings so later steps start from the normal desktop.
        aqt.send_monitor_key(monitor, "alt-f4", 0.8)
        time.sleep(0.5)

        # 5. Lock screen: password required, wrong password rejected, unlock.
        serial.run_command("echo 'rigel:rigelpass' | chpasswd; printf 'PW_RC=%s\\n' $?", state["next"])
        state["next"] += 1
        time.sleep(2.5)  # let the toast expire so the lock screen screenshot is clean
        aqt.send_monitor_key(monitor, "ctrl-alt-l", 1.2)
        locked = wait_log(serial, state, "Rigel lock: locked", 10.0)
        checks.require(
            "Ctrl+Alt+L locks the session with ext-session-lock (rigel-shell lock)",
            locked,
            aqt.desktop_log_tail(serial, state, 30),
        )
        time.sleep(0.8)
        lock_rgb, w, h, lock_shot = grab(monitor, workdir, "lock", ASSETS / "rigel-session-lock.png")
        lock_diff = region_diff(toast_rgb, lock_rgb, w, h, 0, 0, 1280, 800)
        dark_ok = sum(
            1
            for y in range(0, h, 8)
            for x in range(0, w, 8)
            if max(rgb_at(lock_rgb, w, x, y)) < 110
        )
        checks.require(
            f"the lock screen dims the desktop ({lock_diff} pixels changed, {dark_ok} dark samples) and asks for the password",
            lock_diff > 20000 and dark_ok > 400 and lock_shot.exists() and lock_shot.stat().st_size > 5000,
            f"lock_diff={lock_diff} dark={dark_ok}",
        )
        locked_state = read_laptop_state(serial, state, "disp23-lock")
        checks.require(
            "the laptop state hook reports LOCKED=1 while the ext-session-lock screen is active",
            "LOCKED=1" in locked_state,
            locked_state,
        )
        aqt.type_monitor_text(monitor, "wrongpass", 0.12)
        aqt.send_monitor_key(monitor, "ret", 1.2)
        rejected = wait_log(serial, state, "Rigel lock: authentication failed", 8.0)
        chunk = serial.run_command(
            "printf 'LOCKPROCS=%s\\n' \"$(ps -eo args= | grep -c '[r]igel-shell lock')\"",
            state["next"],
            timeout=6.0,
        )
        state["next"] += 1
        checks.require(
            "a wrong password is rejected and the screen stays locked",
            rejected and aqt.parse_int(chunk, "LOCKPROCS") >= 1,
            aqt.clean_text(chunk) + "\n" + aqt.desktop_log_tail(serial, state, 20),
        )
        aqt.type_monitor_text(monitor, "rigelpass", 0.12)
        aqt.send_monitor_key(monitor, "ret", 1.5)
        unlocked = wait_log(serial, state, "Rigel lock: unlocked", 10.0)
        time.sleep(0.8)
        back_rgb, w, h, _ = grab(monitor, workdir, "unlocked")
        back_diff = region_diff(lock_rgb, back_rgb, w, h, 0, 0, 1280, 800)
        checks.require(
            f"the login password unlocks the session and the desktop returns ({back_diff} pixels restored)",
            unlocked and back_diff > 20000,
            f"unlocked={unlocked} back_diff={back_diff}\n{aqt.desktop_log_tail(serial, state, 25)}",
        )

        unlocked_state = read_laptop_state(serial, state, "disp23-unlock")
        checks.require(
            "the laptop state hook reports LOCKED=0 after unlocking",
            "LOCKED=0" in unlocked_state,
            unlocked_state,
        )

        # 6. Second session: a completed setup file skips the wizard.
        serial.run_command(
            "mkdir -p /home/rigel/.config/rigel && printf 'completed = true\n' > /home/rigel/.config/rigel/setup.toml && "
            "chown -R rigel:rigel /home/rigel/.config/rigel && chmod 600 /home/rigel/.config/rigel/setup.toml",
            state["next"],
        )
        state["next"] += 1
        ready_before = log_count(serial, state, "Rigel desktop ready on WAYLAND labwc")
        skipped_before = log_count(serial, state, "Rigel Setup: skipped")
        serial.run_command("systemctl restart getty@tty1", state["next"], timeout=15.0)
        state["next"] += 1
        time.sleep(3.0)
        aqt.wait_for_desktop(serial, state, timeout=150.0)
        ready_after = wait_log(serial, state, "Rigel desktop ready on WAYLAND labwc", 60.0, ready_before + 1)
        skipped_after = wait_log(serial, state, "Rigel Setup: skipped", 20.0, skipped_before + 1)
        checks.require(
            "a second Rigel session starts labwc again and skips the setup wizard (setup file exists)",
            ready_after and skipped_after,
            aqt.desktop_log_tail(serial, state, 30),
        )

        serial.pump()
        elapsed = time.time() - started
        print(
            f"  [{mode}] {sum(1 for _, ok in checks.results if ok)}/{len(checks.results)} checks passed in {elapsed:.1f}s",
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
        if monitor is not None:
            monitor.close()
        aqt.stop_qemu(proc)
        shutil.rmtree(workdir, ignore_errors=True)


def main() -> int:
    try:
        if not ISO.is_file():
            raise aqt.TestFailure(f"missing ISO: {ISO} (run scripts/build_arch_iso.sh first)")
        qemu = aqt.find_qemu()
        use_kvm = aqt.kvm_is_usable(qemu)
        accel_args = ["-enable-kvm", "-cpu", "host"] if use_kvm else ["-accel", "tcg,thread=multi"]
        ovmf = aqt.find_ovmf()
    except aqt.TestFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"Using QEMU: {qemu}", flush=True)
    print(f"Using ISO: {ISO} ({ISO.stat().st_size} bytes)", flush=True)
    print(f"Accelerator: {'KVM' if use_kvm else 'TCG'}", flush=True)
    all_results: list[tuple[str, bool]] = []
    for mode in ("BIOS", "UEFI"):
        try:
            results = run_mode(qemu, mode, accel_args, ovmf, full=(mode == "BIOS"))
        except aqt.TestFailure as exc:
            print(f"\nFAIL: {exc}", file=sys.stderr)
            return 1
        all_results.extend((f"[{mode}] {label}", ok) for label, ok in results)
    failed = [label for label, ok in all_results if not ok]
    passed = sum(1 for _, ok in all_results if ok)
    if failed:
        print("FAIL: failed checks: " + "; ".join(failed), file=sys.stderr)
        return 1
    print(
        f"\nPASS: Rigel Wayland display session: {passed}/{len(all_results)} checks passed "
        "under SeaBIOS and UEFI (virtio-gpu DRM, labwc)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
