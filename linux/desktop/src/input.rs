//! Linux evdev keyboard and mouse input for the Rigel desktop.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_ulong, c_void};
use std::os::unix::fs::OpenOptionsExt;

const O_NONBLOCK: i32 = 0x800;
const EVIOCGBIT_EV: c_ulong = 0x8008_4520; // _IOC(_IOC_READ, 'E', 0x20, 8)
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

pub struct InputDevice {
    file: File,
    pub is_keyboard: bool,
    pub is_mouse: bool,
    pub name: String,
}

pub struct Input {
    pub devices: Vec<InputDevice>,
    pub has_keyboard: bool,
    pub has_mouse: bool,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub screen_w: i32,
    pub screen_h: i32,
    pub left_down: bool,
    pub dragging: bool,
    pub drag_start: (i32, i32),
}

impl Input {
    pub fn open(screen_w: i32, screen_h: i32) -> Self {
        let mut devices = Vec::new();
        let mut has_keyboard = false;
        let mut has_mouse = false;
        if let Ok(entries) = std::fs::read_dir("/dev/input") {
            let mut paths: Vec<_> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("event"))
                        .unwrap_or(false)
                })
                .collect();
            paths.sort();
            for path in paths {
                let file = match OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(&path) {
                    Ok(f) => f,
                    Err(_) => continue,
                };
                let mut bits = [0u8; 8];
                let ok = unsafe {
                    ioctl(file.as_raw_fd(), EVIOCGBIT_EV, bits.as_mut_ptr() as *mut c_void) >= 0
                };
                let has_key = ok && (bits[0] & (1 << EV_KEY)) != 0;
                let has_rel = ok && (bits[0] & (1 << EV_REL)) != 0;
                let has_abs = ok && (bits[0] & (1 << EV_ABS)) != 0;
                let is_mouse = has_rel || has_abs;
                let is_keyboard = has_key && !has_rel && !has_abs;
                if !is_keyboard && !is_mouse {
                    continue;
                }
                has_keyboard |= is_keyboard;
                has_mouse |= is_mouse;
                devices.push(InputDevice {
                    file,
                    is_keyboard,
                    is_mouse,
                    name: path.display().to_string(),
                });
            }
        }
        Self {
            devices,
            has_keyboard,
            has_mouse,
            mouse_x: screen_w / 2,
            mouse_y: screen_h / 2,
            screen_w,
            screen_h,
            left_down: false,
            dragging: false,
            drag_start: (0, 0),
        }
    }

    /// Reads all pending evdev events. Returns events tagged with device type.
    pub fn poll_events(&mut self) -> Vec<(bool, bool, Event)> {
        let mut out = Vec::new();
        let mut buf = [0u8; 24 * 64];
        for device in &mut self.devices {
            loop {
                match device.file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut offset = 0;
                        while offset + 24 <= n {
                            let chunk = &buf[offset..offset + 24];
                            let kind = u16::from_ne_bytes([chunk[16], chunk[17]]);
                            let code = u16::from_ne_bytes([chunk[18], chunk[19]]);
                            let value = i32::from_ne_bytes([
                                chunk[20], chunk[21], chunk[22], chunk[23],
                            ]);
                            out.push((device.is_keyboard, device.is_mouse, Event { kind, code, value }));
                            offset += 24;
                        }
                        if n < buf.len() {
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
        }
        out
    }

    pub fn apply_pointer_event(&mut self, event: &Event) {
        if event.kind == EV_REL {
            if event.code == 0 {
                self.mouse_x = (self.mouse_x + event.value).clamp(0, self.screen_w - 1);
            } else if event.code == 1 {
                self.mouse_y = (self.mouse_y + event.value).clamp(0, self.screen_h - 1);
            }
        } else if event.kind == EV_ABS {
            if event.code == 0 {
                self.mouse_x = (self.mouse_x + event.value).clamp(0, self.screen_w - 1);
            } else if event.code == 1 {
                self.mouse_y = (self.mouse_y + event.value).clamp(0, self.screen_h - 1);
            }
        }
    }
}

/// Maps a Linux evdev key code (the US layout) to a character.
pub fn key_to_char(code: u16, shift: bool) -> Option<char> {
    let normal = match code {
        2 => '1', 3 => '2', 4 => '3', 5 => '4', 6 => '5', 7 => '6', 8 => '7', 9 => '8', 10 => '9', 11 => '0',
        12 => '-', 13 => '=',
        16 => 'q', 17 => 'w', 18 => 'e', 19 => 'r', 20 => 't', 21 => 'y', 22 => 'u', 23 => 'i', 24 => 'o', 25 => 'p',
        26 => '[', 27 => ']',
        30 => 'a', 31 => 's', 32 => 'd', 33 => 'f', 34 => 'g', 35 => 'h', 36 => 'j', 37 => 'k', 38 => 'l',
        39 => ';', 40 => '\'',
        41 => '`', 43 => '\\',
        44 => 'z', 45 => 'x', 46 => 'c', 47 => 'v', 48 => 'b', 49 => 'n', 50 => 'm',
        51 => ',', 52 => '.', 53 => '/',
        57 => ' ',
        _ => return None,
    };
    if !shift {
        return Some(normal);
    }
    let shifted = match code {
        2 => '!', 3 => '@', 4 => '#', 5 => '$', 6 => '%', 7 => '^', 8 => '&', 9 => '*', 10 => '(', 11 => ')',
        12 => '_', 13 => '+',
        26 => '{', 27 => '}',
        39 => ':', 40 => '"',
        41 => '~', 43 => '|',
        51 => '<', 52 => '>', 53 => '?',
        _ => return Some(normal.to_ascii_uppercase()),
    };
    Some(shifted)
}
