//! PS/2 mouse driver on the 8042 controller (auxiliary port, IRQ12).
//!
//! The keyboard uses the same controller on IRQ1. This driver only reads a
//! byte when the controller status says the byte came from the auxiliary port,
//! so keyboard bytes are left for the keyboard handler. Initialization uses
//! bounded waits, so a machine without a mouse still boots.

use kernel::mouse::{MouseButtons, MouseDecoder, MousePacket, MouseRing};

use crate::console;
use crate::drivers::DriverStatus;
use crate::sync::SpinLock;

const DATA_PORT: u16 = 0x60;
const STATUS_PORT: u16 = 0x64;
const COMMAND_PORT: u16 = 0x64;

const WAIT_LIMIT: usize = 100_000;

struct MouseState {
    decoder: MouseDecoder,
    ring: MouseRing,
    cursor_x: i32,
    cursor_y: i32,
    screen_width: i32,
    screen_height: i32,
    buttons: MouseButtons,
    left_presses: u64,
    left_releases: u64,
    press_x: i32,
    press_y: i32,
    release_x: i32,
    release_y: i32,
    last_dx: i16,
    last_dy: i16,
    overflow_x: bool,
    overflow_y: bool,
}

impl MouseState {
    fn new(width: i32, height: i32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            decoder: MouseDecoder::new(),
            ring: MouseRing::new(),
            cursor_x: width / 2,
            cursor_y: height / 2,
            screen_width: width,
            screen_height: height,
            buttons: MouseButtons::none(),
            left_presses: 0,
            left_releases: 0,
            press_x: width / 2,
            press_y: height / 2,
            release_x: width / 2,
            release_y: height / 2,
            last_dx: 0,
            last_dy: 0,
            overflow_x: false,
            overflow_y: false,
        }
    }
}

/// A copy of the mouse state for the `mouse` shell command.
#[derive(Clone, Copy)]
pub struct MouseSnapshot {
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub screen_width: i32,
    pub screen_height: i32,
    pub buttons: MouseButtons,
    pub last_dx: i16,
    pub last_dy: i16,
    pub overflow_x: bool,
    pub overflow_y: bool,
    pub packets: u64,
    pub dropped: u64,
    pub pending_events: usize,
    /// Number of left-button presses and releases seen so far, plus the cursor
    /// position at the most recent press and release. The GUI uses these to
    /// catch clicks that arrive between two of its polls.
    pub left_presses: u64,
    pub left_releases: u64,
    pub press_x: i32,
    pub press_y: i32,
    pub release_x: i32,
    pub release_y: i32,
}

static MOUSE: SpinLock<Option<MouseState>> = SpinLock::new(None);

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            out("al") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

fn read_status() -> u8 {
    unsafe { inb(STATUS_PORT) }
}

fn wait_input_empty() -> bool {
    for _ in 0..WAIT_LIMIT {
        if read_status() & 0x02 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_output_full() -> bool {
    for _ in 0..WAIT_LIMIT {
        if read_status() & 0x01 != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn flush_output() {
    for _ in 0..32 {
        if read_status() & 0x01 == 0 {
            return;
        }
        let _ = unsafe { inb(DATA_PORT) };
    }
}

fn write_command(command: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(COMMAND_PORT, command) };
    true
}

fn write_data(data: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(DATA_PORT, data) };
    true
}

fn read_data() -> Option<u8> {
    if wait_output_full() {
        Some(unsafe { inb(DATA_PORT) })
    } else {
        None
    }
}

fn wait_ack() -> bool {
    for _ in 0..8 {
        match read_data() {
            Some(0xFA) => return true,
            Some(_) => continue,
            None => return false,
        }
    }
    false
}

fn send_mouse(command: u8) -> bool {
    write_command(0xD4) && write_data(command)
}

/// Initializes the 8042 auxiliary port and enables mouse reporting.
///
/// Returns `Ready` when the controller accepted the commands and ACKs. It does
/// not claim that a physical mouse is moving; the boot line says the controller
/// is ready and waiting for data.
pub fn init() -> DriverStatus {
    // Poll the 8042 with interrupts disabled so a spurious IRQ1/IRQ12 cannot
    // consume a command response byte while we are waiting for it.
    crate::interrupts::disable();
    let status = init_inner();
    crate::interrupts::enable();
    status
}

fn init_inner() -> DriverStatus {
    flush_output();

    // Enable the auxiliary (mouse) port.
    if !write_command(0xA8) {
        return DriverStatus::NotPresent;
    }

    // Read the controller configuration byte, enable IRQ12 and clear the
    // auxiliary clock-disable bit. Keep the keyboard IRQ1 and translation bits
    // as they are so the existing keyboard path keeps working.
    if !write_command(0x20) {
        return DriverStatus::NotPresent;
    }
    let Some(mut config) = read_data() else {
        return DriverStatus::NotPresent;
    };
    config |= 0x02;
    config &= !0x20;
    if !write_command(0x60) || !write_data(config) {
        return DriverStatus::Failed;
    }

    // Set defaults (3-byte packets, reporting disabled), then enable reporting.
    if !send_mouse(0xF6) {
        return DriverStatus::NotPresent;
    }
    if !wait_ack() {
        return DriverStatus::NotPresent;
    }
    if !send_mouse(0xF4) {
        return DriverStatus::NotPresent;
    }
    if !wait_ack() {
        return DriverStatus::Failed;
    }

    let (width, height) = console::dimensions().unwrap_or((640, 480));
    *MOUSE.lock() = Some(MouseState::new(width, height));
    DriverStatus::Ready
}

/// Called from the IRQ12 handler. Reads one auxiliary byte if it is ready.
pub fn on_irq() {
    let status = read_status();
    if status & 0x01 == 0 || status & 0x20 == 0 {
        // No data, or the byte belongs to the keyboard on IRQ1. Leave it alone.
        return;
    }
    let byte = unsafe { inb(DATA_PORT) };
    let mut guard = MOUSE.lock();
    let Some(state) = guard.as_mut() else {
        return;
    };
    let Some(packet) = state.decoder.feed(byte) else {
        return;
    };
    let was_left = state.buttons.left;
    let is_left = packet.buttons.left;
    state.buttons = packet.buttons;
    state.last_dx = packet.dx;
    state.last_dy = packet.dy;
    state.overflow_x = packet.overflow_x;
    state.overflow_y = packet.overflow_y;
    // PS/2 X positive is right. PS/2 Y positive is up, so screen Y decreases.
    state.cursor_x = (state.cursor_x + packet.dx as i32).clamp(0, state.screen_width - 1);
    state.cursor_y = (state.cursor_y - packet.dy as i32).clamp(0, state.screen_height - 1);
    if is_left && !was_left {
        state.left_presses = state.left_presses.wrapping_add(1);
        state.press_x = state.cursor_x;
        state.press_y = state.cursor_y;
    } else if !is_left && was_left {
        state.left_releases = state.left_releases.wrapping_add(1);
        state.release_x = state.cursor_x;
        state.release_y = state.cursor_y;
    }
    state.ring.push(packet);
}

/// Removes and returns the oldest mouse event, for other kernel code.
#[allow(dead_code)]
pub fn pop_event() -> Option<MousePacket> {
    let mut guard = MOUSE.lock();
    guard.as_mut().and_then(|state| state.ring.pop())
}

/// Returns a copy of the current mouse state for the `mouse` command.
pub fn snapshot() -> Option<MouseSnapshot> {
    let guard = MOUSE.lock();
    let state = guard.as_ref()?;
    Some(MouseSnapshot {
        cursor_x: state.cursor_x,
        cursor_y: state.cursor_y,
        screen_width: state.screen_width,
        screen_height: state.screen_height,
        buttons: state.buttons,
        last_dx: state.last_dx,
        last_dy: state.last_dy,
        overflow_x: state.overflow_x,
        overflow_y: state.overflow_y,
        packets: state.decoder.packets(),
        dropped: state.decoder.dropped(),
        pending_events: state.ring.len(),
        left_presses: state.left_presses,
        left_releases: state.left_releases,
        press_x: state.press_x,
        press_y: state.press_y,
        release_x: state.release_x,
        release_y: state.release_y,
    })
}
