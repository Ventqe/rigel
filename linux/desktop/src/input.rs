//! Linux evdev keyboard, mouse, touchpad and lid-switch input for Rigel.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_ulong, c_void};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

const O_NONBLOCK: i32 = 0x800;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const EV_SW: u16 = 5;
const KEY_MAX_BYTES: usize = 96; // (KEY_MAX 0x2ff + 8) / 8
const SMALL_BITS_BYTES: usize = 8;

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Keyboard,
    Mouse,
    Touchpad,
    Switch,
}

pub struct InputDevice {
    file: File,
    pub path: String,
    pub kind: DeviceKind,
    pub name: String,
}

pub struct Input {
    pub devices: Vec<InputDevice>,
    pub has_keyboard: bool,
    pub has_mouse: bool,
    pub touchpad_found: bool,
    pub touchpad_name: Option<String>,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub screen_w: i32,
    pub screen_h: i32,
    pub left_down: bool,
    pub dragging: bool,
    pub drag_start: (i32, i32),
    last_rescan: Instant,
}

/// EVIOCGBIT(ev, len): _IOC(_IOC_READ, 'E', 0x20 + ev, len)
fn eviocgbit(ev: u16, len: usize) -> c_ulong {
    ((2u64 << 30) | ((len as u64) << 16) | ((b'E' as u64) << 8) | (0x20 + ev as u64)) as c_ulong
}

fn evdev_bits(file: &File, ev: u16, len: usize) -> Vec<u8> {
    let mut bits = vec![0u8; len];
    let ok = unsafe { ioctl(file.as_raw_fd(), eviocgbit(ev, len), bits.as_mut_ptr() as *mut c_void) >= 0 };
    if ok { bits } else { Vec::new() }
}

fn any_bit(bits: &[u8]) -> bool {
    bits.iter().any(|b| *b != 0)
}

fn input_name(path: &Path) -> String {
    let sys = format!(
        "/sys/class/input/{}/device/name",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("")
    );
    std::fs::read_to_string(sys)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn is_touchpad_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["touchpad", "trackpad", "synaptics", "elan", "alps", "cypress", "goodix"]
        .iter()
        .any(|needle| lower.contains(needle))
}

impl Input {
    pub fn open(screen_w: i32, screen_h: i32) -> Self {
        let mut input = Self {
            devices: Vec::new(),
            has_keyboard: false,
            has_mouse: false,
            touchpad_found: false,
            touchpad_name: None,
            mouse_x: screen_w / 2,
            mouse_y: screen_h / 2,
            screen_w,
            screen_h,
            left_down: false,
            dragging: false,
            drag_start: (0, 0),
            last_rescan: Instant::now() - Duration::from_secs(5),
        };
        input.rescan();
        input
    }

    /// Open new /dev/input/event* devices and drop ones that disappeared.
    /// Real laptops enumerate devices at boot; QEMU tests hotplug uinput
    /// touchpads/keyboards/lid switches after the desktop starts.
    pub fn rescan(&mut self) {
        self.last_rescan = Instant::now();
        self.devices.retain(|d| Path::new(&d.path).exists());
        let existing: HashSet<String> = self.devices.iter().map(|d| d.path.clone()).collect();
        let mut paths: Vec<_> = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/dev/input") {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_event = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("event"))
                    .unwrap_or(false);
                if is_event {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        for path in paths {
            let path_str = path.display().to_string();
            if existing.contains(&path_str) {
                continue;
            }
            let file = match OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(&path) {
                Ok(f) => f,
                Err(_) => continue,
            };
            let key_bits = evdev_bits(&file, EV_KEY, KEY_MAX_BYTES);
            let rel_bits = evdev_bits(&file, EV_REL, SMALL_BITS_BYTES);
            let abs_bits = evdev_bits(&file, EV_ABS, SMALL_BITS_BYTES);
            let sw_bits = evdev_bits(&file, EV_SW, SMALL_BITS_BYTES);
            let has_key = any_bit(&key_bits);
            let has_rel = any_bit(&rel_bits);
            let has_abs = any_bit(&abs_bits);
            let has_sw = any_bit(&sw_bits);
            let name = input_name(&path);
            let touchpad = has_abs && is_touchpad_name(&name);
            let kind = if touchpad {
                DeviceKind::Touchpad
            } else if has_rel || has_abs {
                DeviceKind::Mouse
            } else if has_sw && !has_key && !has_rel && !has_abs {
                DeviceKind::Switch
            } else if has_key {
                DeviceKind::Keyboard
            } else {
                continue;
            };
            if kind == DeviceKind::Touchpad {
                self.touchpad_found = true;
                self.touchpad_name = Some(if name.is_empty() { "Touchpad".to_string() } else { name.clone() });
            }
            self.devices.push(InputDevice { file, path: path_str, kind, name });
        }
        self.has_keyboard = self.devices.iter().any(|d| d.kind == DeviceKind::Keyboard);
        self.has_mouse = self.devices.iter().any(|d| matches!(d.kind, DeviceKind::Mouse | DeviceKind::Touchpad));
    }

    /// Reads all pending evdev events. Returns events tagged with device kind.
    pub fn poll_events(&mut self) -> Vec<(DeviceKind, Event)> {
        if self.last_rescan.elapsed() >= Duration::from_millis(300) {
            self.rescan();
        }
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
                            out.push((device.kind, Event { kind, code, value }));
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
