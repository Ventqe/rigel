//! Shared helpers for the Rigel Wayland session components.

use std::env;
use std::ffi::CString;
use std::fs;
use std::os::raw::{c_char, c_int, c_long, c_void};
use std::path::PathBuf;
use std::process::Command;

use crate::gfx::Canvas;

unsafe extern "C" {
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn time(t: *mut i64) -> i64;
    fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
}

#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

pub fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

/// Runtime directory for the session (sockets, FIFOs, locks).
pub fn runtime_dir() -> PathBuf {
    let dir = if let Ok(v) = env::var("XDG_RUNTIME_DIR") {
        if !v.is_empty() {
            PathBuf::from(v)
        } else {
            PathBuf::from(format!("/tmp/rigel-runtime-{}", unsafe { getuid() }))
        }
    } else {
        PathBuf::from(format!("/tmp/rigel-runtime-{}", unsafe { getuid() }))
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Rigel config directory (same one used by Store, Setup and Installer).
pub fn config_dir() -> PathBuf {
    if let Ok(v) = env::var("RIGEL_CONFIG_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/home/rigel".into());
    PathBuf::from(home).join(".config").join("rigel")
}

pub fn ensure_config_dir() -> PathBuf {
    let dir = config_dir();
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Path of the rigel-shell binary used to launch further Rigel apps.
pub fn shell_bin() -> String {
    if let Ok(v) = env::var("RIGEL_SHELL_BIN") {
        if !v.is_empty() {
            return v;
        }
    }
    "/usr/bin/rigel-shell".to_string()
}

pub fn launch_app(app: &str) {
    let _ = Command::new(shell_bin())
        .args(["app", "--app", app])
        .spawn();
}

pub fn launch_browser(url: Option<&str>) {
    // One browser window: focus the existing one when it is already running.
    if url.is_none() && crate::activate::activate_app("rigel-browser") {
        return;
    }
    let mut cmd = Command::new("rigel-browser");
    if let Some(url) = url {
        cmd.args(["--url", url]);
    }
    let _ = cmd.spawn();
}

pub fn launch_firefox() {
    let _ = Command::new("firefox")
        .env("MOZ_ENABLE_WAYLAND", "1")
        .spawn();
}

pub fn launch_lock() {
    let _ = Command::new(shell_bin()).arg("lock").spawn();
}

/// Writes a one-line toast for the Rigel top bar. Best effort.
pub fn notify(text: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let fifo = runtime_dir().join("rigel").join("toast.fifo");
    // O_NONBLOCK: fail quietly when the panel is not running instead of blocking.
    if let Ok(mut file) = fs::OpenOptions::new().write(true).custom_flags(0x800).open(&fifo) {
        let clean: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let _ = file.write_all(format!("{clean}\n").as_bytes());
    }
}

/// True when any non-loopback network interface is UP (Rigel network ON).
pub fn network_on() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "lo" {
            continue;
        }
        if let Ok(flags) = fs::read_to_string(entry.path().join("flags")) {
            if let Ok(value) = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16) {
                if (value & 1) != 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Battery label for the top bar (for example "BAT 87%" or "BAT --").
pub fn battery_label() -> String {
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return "BAT --".into();
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("BAT") || name.starts_with("bat") {
            if let Ok(cap) = fs::read_to_string(entry.path().join("capacity")) {
                if let Ok(value) = cap.trim().parse::<i32>() {
                    return format!("BAT {}%", value.clamp(0, 100));
                }
            }
        }
    }
    "BAT --".into()
}

/// Local wall clock as HH:MM.
pub fn clock_hhmm() -> String {
    unsafe {
        let now = time(std::ptr::null_mut());
        let mut tm: Tm = std::mem::zeroed();
        if localtime_r(&now, &mut tm).is_null() {
            return "--:--".into();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

/// Turns a Rigel Canvas into a cairo RGB24 surface (for GTK drawing areas).
pub fn canvas_to_surface(canvas: &Canvas) -> cairo::ImageSurface {
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    let stride = w * 4;
    let mut data = vec![0u8; (stride * h) as usize];
    for (i, p) in canvas.pixels.iter().enumerate() {
        let o = i * 4;
        if o + 2 < data.len() {
            data[o] = (*p & 0xff) as u8;
            data[o + 1] = ((*p >> 8) & 0xff) as u8;
            data[o + 2] = ((*p >> 16) & 0xff) as u8;
            data[o + 3] = 255;
        }
    }
    cairo::ImageSurface::create_for_data(data, cairo::Format::Rgb24, w, h, stride)
        .expect("cairo image surface")
}

/// Paints a Rigel Canvas onto the cairo context of a GTK widget.
pub fn paint_canvas(cr: &cairo::Context, canvas: &Canvas) {
    let surface = canvas_to_surface(canvas);
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    let _ = cr.paint();
}

pub fn c_string(text: &str) -> CString {
    CString::new(text).unwrap_or_else(|_| CString::new("").unwrap())
}

#[allow(dead_code)]
pub fn null_mut<T>() -> *mut T {
    std::ptr::null_mut()
}

#[allow(dead_code)]
pub fn c_void_ptr<T>(p: *mut T) -> *mut c_void {
    p as *mut c_void
}
