//! Rigel Windows 11-style taskbar, Start menu and toasts (wlr-layer-shell on
//! labwc). The taskbar is centred (or left-aligned), bottom-anchored, and
//! follows the live ricing settings in `theme.conf`.

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use gtk::glib::translate::ToGlibPtr;

use crate::app::version;
use crate::common;
use crate::gfx::{
    Canvas, Font, Rect, ACCENT, BLACK, FAINT, FIELD, HAIRLINE, HAIRLINE_STRONG, HOVER, INK, MUTED,
    PANEL, TEXT, WHITE, text_width,
};
use crate::laptop::{Laptop, OsdKind, TouchpadConfig};
use crate::theme;

const BAR_H: i32 = 52;
const LAYER_TOP: c_int = 2;
const LAYER_OVERLAY: c_int = 3;
const EDGE_LEFT: c_int = 0;
const EDGE_RIGHT: c_int = 1;
const EDGE_TOP: c_int = 2;
const EDGE_BOTTOM: c_int = 3;
const KEYBOARD_NONE: c_int = 0;
const KEYBOARD_EXCLUSIVE: c_int = 1;

/// Start menu panel size and row geometry (local coordinates inside 420x520).
const MENU_W: i32 = 420;
const MENU_H: i32 = 520;
const MENU_BOTTOM_MARGIN: i32 = 8;
const MENU_ROWS_TOP: i32 = 80;
const MENU_ROW_PITCH: i32 = 40;
const MENU_ROW_H: i32 = 36;

/// Taskbar buttons: Start plus the six pinned apps, each 40x40 with 6 px gaps.
const TASK_BUTTONS: [(&str, &str); 7] = [
    ("Start", "start"),
    ("Terminal", "terminal"),
    ("Files", "files"),
    ("Edit", "edit"),
    ("Store", "store"),
    ("Settings", "settings"),
    ("Rigel Browser", "browser"),
];
const TASK_BUTTON: i32 = 40;
const TASK_GAP: i32 = 6;
const TASK_GROUP_W: i32 = 7 * TASK_BUTTON + 6 * TASK_GAP; // 316

#[link(name = "gtk-layer-shell")]
unsafe extern "C" {
    fn gtk_layer_init_for_window(window: *mut gtk::ffi::GtkWindow);
    fn gtk_layer_set_namespace(window: *mut gtk::ffi::GtkWindow, name: *const c_char);
    fn gtk_layer_set_layer(window: *mut gtk::ffi::GtkWindow, layer: c_int);
    fn gtk_layer_set_anchor(window: *mut gtk::ffi::GtkWindow, edge: c_int, anchor: c_int);
    fn gtk_layer_set_margin(window: *mut gtk::ffi::GtkWindow, edge: c_int, margin: c_int);
    fn gtk_layer_set_exclusive_zone(window: *mut gtk::ffi::GtkWindow, zone: c_int);
    fn gtk_layer_set_keyboard_mode(window: *mut gtk::ffi::GtkWindow, mode: c_int);
}

fn layer_init(window: &gtk::Window, namespace: &str, layer: c_int) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    let name = common::c_string(namespace);
    unsafe {
        gtk_layer_init_for_window(ptr);
        gtk_layer_set_namespace(ptr, name.as_ptr());
        gtk_layer_set_layer(ptr, layer);
    }
}

fn layer_anchor(window: &gtk::Window, edge: c_int) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe { gtk_layer_set_anchor(ptr, edge, 1) }
}

fn layer_margin(window: &gtk::Window, edge: c_int, margin: i32) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe { gtk_layer_set_margin(ptr, edge, margin) }
}

fn layer_keyboard(window: &gtk::Window, mode: c_int) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe { gtk_layer_set_keyboard_mode(ptr, mode) }
}

pub const LAUNCHER_ITEMS: [(&str, &str); 10] = [
    ("Terminal", "terminal"),
    ("Files", "files"),
    ("Edit", "edit"),
    ("Store", "store"),
    ("Rigel Browser", "browser"),
    ("Firefox", "firefox"),
    ("Rigel Setup", "setup"),
    ("Rigel Installer", "install"),
    ("Lock Screen", "lock"),
    ("Settings", "settings"),
];

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// Left edge of the taskbar button group in bar-local coordinates.
pub fn task_group_x0(width: i32) -> i32 {
    match theme::current().taskbar_align {
        theme::TaskbarAlign::Left => 12,
        theme::TaskbarAlign::Center => ((width - TASK_GROUP_W) / 2).max(12),
    }
}

fn task_button_rect(width: i32, index: i32) -> Rect {
    let x = task_group_x0(width) + index * (TASK_BUTTON + TASK_GAP);
    Rect::new(x, 6, TASK_BUTTON, TASK_BUTTON)
}

/// Start button rect in bar-local coordinates.
fn start_rect(width: i32) -> Rect {
    task_button_rect(width, 0)
}

fn app_rect(width: i32, app: &str) -> Option<Rect> {
    TASK_BUTTONS
        .iter()
        .position(|(_, id)| *id == app && *id != "start")
        .map(|i| task_button_rect(width, i as i32))
}

fn net_rect(width: i32) -> Rect {
    Rect::new(width - 12 - 88, 10, 88, 32)
}

/// Screen x position of the Start menu panel for a bar/screen width.
pub fn launcher_margin_x(width: i32) -> i32 {
    match theme::current().taskbar_align {
        theme::TaskbarAlign::Left => 12,
        theme::TaskbarAlign::Center => ((width - MENU_W) / 2).max(12),
    }
}

fn menu_row_rect(index: i32) -> Rect {
    Rect::new(16, MENU_ROWS_TOP + index * MENU_ROW_PITCH, MENU_W - 32, MENU_ROW_H)
}

fn bar_surface_color() -> (u32, u32) {
    let base = PANEL();
    let deep = theme::blend(base, BLACK(), 90);
    let light = theme::blend(base, WHITE(), 14);
    (light, deep)
}

fn wallpaper_corner_color() -> u32 {
    let t = theme::current();
    let (_top, bottom, glow) = t.wallpaper_colors();
    theme::blend(glow, bottom, 40)
}

// ---------------------------------------------------------------------------
// Icons and small decorations
// ---------------------------------------------------------------------------

fn draw_app_icon(canvas: &mut Canvas, id: &str, cx: i32, cy: i32, color: u32, accent: u32) {
    match id {
        "start" => {
            canvas.draw_start_icon(cx, cy, 20, accent);
        }
        "terminal" => {
            canvas.stroke_round_rect(Rect::new(cx - 11, cy - 8, 22, 16), 3, color);
            canvas.draw_text_clip(cx - 7, cy - 9, ">", color, Font::Body, Rect::new(cx - 11, cy - 10, 12, 18));
            canvas.fill_rect(Rect::new(cx + 1, cy + 2, 6, 2), color);
        }
        "files" => {
            canvas.fill_round_rect(Rect::new(cx - 11, cy - 8, 22, 16), 3, color);
            canvas.fill_round_rect(Rect::new(cx - 11, cy - 11, 10, 5), 2, color);
            canvas.fill_rect(Rect::new(cx - 8, cy - 10, 8, 3), color);
        }
        "edit" => {
            canvas.stroke_round_rect(Rect::new(cx - 8, cy - 11, 16, 22), 2, color);
            for row in 0..3 {
                canvas.fill_rect(Rect::new(cx - 4, cy - 5 + row * 4, 8 - row, 2), color);
            }
        }
        "store" => {
            canvas.fill_round_rect(Rect::new(cx - 9, cy - 5, 18, 15), 3, color);
            canvas.stroke_round_rect(Rect::new(cx - 5, cy - 11, 10, 8), 4, color);
        }
        "settings" => {
            canvas.stroke_round_rect(Rect::new(cx - 10, cy - 10, 20, 20), 5, color);
            canvas.fill_circle(cx, cy, 3.6, color, 255);
            canvas.fill_circle(cx, cy, 1.6, wallpaper_corner_color(), 255);
        }
        "browser" => {
            canvas.stroke_round_rect(Rect::new(cx - 10, cy - 10, 20, 20), 10, color);
            canvas.fill_rect(Rect::new(cx - 9, cy - 1, 18, 2), color);
            canvas.stroke_round_rect(Rect::new(cx - 4, cy - 10, 8, 20), 4, color);
        }
        _ => {
            canvas.stroke_round_rect(Rect::new(cx - 9, cy - 9, 18, 18), 4, color);
            canvas.fill_circle(cx, cy, 3.0, color, 255);
        }
    }
}

fn draw_task_button(
    canvas: &mut Canvas,
    width: i32,
    index: i32,
    hover: bool,
    active: bool,
    start_open: bool,
    clip: Rect,
) {
    let (_, id) = TASK_BUTTONS[index as usize];
    let rect = task_button_rect(width, index);
    let radius = (theme::RADIUS() / 2).clamp(3, 8);
    if hover || start_open {
        canvas.fill_round_rect_clip(rect, clip, radius, HOVER());
    }
    let accent = ACCENT();
    let icon_color = if start_open { accent } else { TEXT() };
    let icon_accent = if id == "start" { accent } else { icon_color };
    draw_app_icon(
        canvas,
        id,
        rect.x + rect.w / 2,
        rect.y + rect.h / 2 - 1,
        icon_color,
        icon_accent,
    );
    if active || start_open {
        let pill_w = if id == "start" { 14 } else { 16 };
        canvas.fill_round_rect_clip(
            Rect::new(rect.x + (rect.w - pill_w) / 2, rect.bottom() - 4, pill_w, 3),
            clip,
            1,
            accent,
        );
    }
}

// ---------------------------------------------------------------------------
// Taskbar
// ---------------------------------------------------------------------------

/// Draws the persistent Windows 11-style taskbar at `width` pixels.
pub fn draw_bar(
    width: i32,
    net_on: bool,
    laptop: &Laptop,
    clock: &str,
    launcher_open: bool,
    hover: Option<i32>,
    active_app: Option<&str>,
) -> Canvas {
    let w = width.max(640);
    let mut canvas = Canvas::new(w as usize, BAR_H as usize);
    let full = Rect::new(0, 0, w, BAR_H);
    let style = theme::current().taskbar_style;
    let radius = theme::RADIUS();
    let (surface_top, surface_bottom) = bar_surface_color();
    match style {
        theme::TaskbarStyle::Floating => {
            canvas.fill_rect(full, wallpaper_corner_color());
            let r = (radius + 6).clamp(8, 18);
            // Soft shadow then the rounded, tonal taskbar slab.
            canvas.fill_round_rect_alpha(Rect::new(10, 6, w - 20, 46), r, BLACK(), 70);
            canvas.fill_round_rect_gradient(Rect::new(12, 3, w - 24, 46), r, surface_top, surface_bottom);
            canvas.stroke_round_rect(Rect::new(12, 3, w - 24, 46), r, HAIRLINE());
            canvas.fill_rect(Rect::new(24, 4, w - 48, 1), theme::blend(surface_top, WHITE(), 36));
        }
        theme::TaskbarStyle::Docked => {
            canvas.fill_round_rect_gradient(full, 0, surface_top, surface_bottom);
            canvas.fill_rect(Rect::new(0, 0, w, 1), HAIRLINE());
        }
    }
    for index in 0..TASK_BUTTONS.len() as i32 {
        let (_, id) = TASK_BUTTONS[index as usize];
        let active = id != "start" && active_app == Some(id);
        draw_task_button(
            &mut canvas,
            w,
            index,
            hover == Some(index),
            active,
            id == "start" && launcher_open,
            full,
        );
    }

    // Right tray: network badge, battery, clock.
    let net = net_rect(w);
    let net_radius = (radius / 2).clamp(3, 8);
    if net_on {
        canvas.fill_round_rect(net, net_radius, ACCENT());
        canvas.stroke_round_rect(net, net_radius, theme::blend(ACCENT(), WHITE(), 40));
    } else {
        canvas.fill_round_rect(net, net_radius, theme::blend(PANEL(), BLACK(), 40));
        canvas.stroke_round_rect(net, net_radius, HAIRLINE());
    }
    let label = if net_on { "NET ON" } else { "NET OFF" };
    let fg = if net_on { INK() } else { MUTED() };
    canvas.draw_text_center(net.x + net.w / 2, net.y + 7, label, fg, Font::Body, full);
    let clock_w = text_width(clock, Font::Body);
    let clock_x = net.x - 16;
    let bat = Rect::new((clock_x - clock_w - 14 - 142).max(360), 8, 142, 32);
    laptop.draw_battery(&mut canvas, bat, full);
    canvas.draw_text_right(clock_x, 17, clock, TEXT(), Font::Body, full);
    canvas
}

fn draw_launcher(width: i32, height: i32, hover: Option<usize>) -> Canvas {
    let w = width.max(MENU_W) as i32;
    let h = height.max(MENU_H) as i32;
    let mut canvas = Canvas::new(w as usize, h as usize);
    let full = Rect::new(0, 0, w, h);
    let radius = theme::RADIUS().max(8);
    let (top, bottom) = bar_surface_color();
    canvas.fill_rect(full, wallpaper_corner_color());
    canvas.fill_round_rect_alpha(Rect::new(2, 4, w - 4, h - 6), radius + 2, BLACK(), 80);
    canvas.fill_round_rect_gradient(Rect::new(0, 0, w, h - 2), radius, top, bottom);
    canvas.stroke_round_rect(Rect::new(0, 0, w, h - 2), radius, HAIRLINE_STRONG());
    canvas.fill_rect(Rect::new(radius, 1, w - radius * 2, 1), theme::blend(top, WHITE(), 40));

    // Header: product wordmark and version.
    canvas.draw_start_icon(28, 26, 18, ACCENT());
    canvas.draw_text_font(44, 14, "Start", WHITE(), Font::Title);
    let v = format!("Rigel {}", version());
    canvas.draw_text_right(w - 24, 17, &v, MUTED(), Font::Body, full);
    // Rounded search-like field (decorative, matches the Windows 11 Start look).
    let search = Rect::new(20, 48, w - 40, 24);
    canvas.fill_round_rect(search, 6, theme::blend(FIELD(), BLACK(), 120));
    canvas.stroke_round_rect(search, 6, HAIRLINE());
    canvas.draw_text_clip(search.x + 12, search.y + 2, "Type to search apps", FAINT(), Font::Body, search);

    for (i, (label, id)) in LAUNCHER_ITEMS.iter().enumerate() {
        let row = menu_row_rect(i as i32);
        let selected = hover == Some(i);
        if selected {
            let radius = (theme::RADIUS() / 2).clamp(4, 8);
            canvas.fill_round_rect_clip(row, full, radius, ACCENT());
            canvas.fill_round_rect_clip(Rect::new(row.x, row.y + 8, 3, row.h - 16), full, 1, WHITE());
        }
        let fg = if selected { INK() } else { TEXT() };
        draw_app_icon(&mut canvas, id, row.x + 22, row.y + row.h / 2, fg, fg);
        canvas.draw_text_clip(row.x + 46, row.y + 10, label, fg, Font::Body, row);
    }
    canvas.draw_text_clip(
        20,
        h - 30,
        "Esc closes. Click an app to open it.",
        FAINT(),
        Font::Body,
        full,
    );
    canvas
}

fn draw_osd_panel(laptop: &Laptop) -> Canvas {
    let w = 300i32;
    let h = 72i32;
    let mut canvas = Canvas::new(w as usize, h as usize);
    let full = Rect::new(0, 0, w, h);
    let radius = theme::RADIUS().max(6);
    let (top, bottom) = bar_surface_color();
    canvas.fill_round_rect_gradient(full, radius, top, bottom);
    canvas.stroke_round_rect(full, radius, HAIRLINE_STRONG());
    let label = match laptop.osd_kind {
        OsdKind::Brightness => "Brightness",
        OsdKind::Volume => "Volume",
        OsdKind::None => "",
    };
    if label.is_empty() {
        return canvas;
    }
    let title = format!("{} {}%", label, laptop.osd_value.clamp(0, 100));
    canvas.draw_text_center(w / 2, 10, &title, TEXT(), Font::Title, full);
    let bar = Rect::new(24, 46, w - 48, 10);
    canvas.fill_round_rect(bar, 5, FIELD());
    let fill = ((laptop.osd_value.clamp(0, 100) * bar.w) / 100).max(6);
    canvas.fill_round_rect(Rect::new(bar.x, bar.y, fill, bar.h), 5, ACCENT());
    canvas.stroke_round_rect(bar, 5, HAIRLINE());
    canvas
}

fn detect_touchpad() -> Option<String> {
    let Ok(entries) = fs::read_dir("/sys/class/input") else {
        return None;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("input") {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path().join("name")) else {
            continue;
        };
        let lower = text.to_lowercase();
        if lower.contains("touchpad")
            || lower.contains("trackpad")
            || lower.contains("synaptics")
            || lower.contains("glidepoint")
            || lower.contains("alps")
            || lower.contains("elan")
        {
            return Some(text.trim().to_string());
        }
    }
    None
}

fn draw_toast(text: &str) -> Canvas {
    let w = 380i32;
    let h = 56i32;
    let mut canvas = Canvas::new(w as usize, h as usize);
    let full = Rect::new(0, 0, w, h);
    let radius = theme::RADIUS().max(6);
    let (top, bottom) = bar_surface_color();
    canvas.fill_round_rect_gradient(full, radius, top, bottom);
    canvas.stroke_round_rect(full, radius, HAIRLINE_STRONG());
    canvas.fill_round_rect(Rect::new(8, 12, 4, h - 24), 2, ACCENT());
    draw_app_icon(&mut canvas, "start", 34, 28, WHITE(), ACCENT());
    canvas.draw_text_clip(58, 19, text, TEXT(), Font::Body, full);
    canvas
}

/// Renders the current theme wallpaper to the session runtime path and asks
/// swaybg to display it. Called at startup and on a live theme change.
fn apply_wallpaper(live: bool) {
    let path = common::runtime_dir().join("rigel-wallpaper.png");
    let canvas = crate::app::wallpaper_backdrop(1280, 800);
    if crate::gfx::write_png(&path, &canvas).is_err() {
        return;
    }
    if live {
        // Replace any swaybg already started by autostart so there is exactly one.
        let _ = Command::new("pkill").args(["-x", "swaybg"]).status();
        std::thread::sleep(Duration::from_millis(120));
        if non_blocking_spawn(&path).is_ok() {
            println!("Rigel Theme: wallpaper updated");
        }
    } else {
        // At panel startup autostart already launched swaybg with this same
        // runtime PNG. Only start one when none is running (no restart race).
        let running = Command::new("pgrep")
            .args(["-x", "swaybg"])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !running {
            let _ = non_blocking_spawn(&path);
        }
    }
}

fn non_blocking_spawn(path: &std::path::Path) -> std::io::Result<std::process::Child> {
    Command::new("swaybg")
        .args(["-m", "fill", "-i", &path.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn toggle_network() {
    let target = if common::network_on() { "off" } else { "on" };
    std::thread::spawn(move || {
        let program = "/usr/sbin/rigel-net";
        let output = if common::is_root() {
            Command::new(program).arg(target).output()
        } else {
            Command::new("sudo").args(["-n", program, target]).output()
        };
        let message = match output {
            Ok(out) if out.status.success() => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let on = common::network_on() || target == "on";
                println!(
                    "Rigel network: {}",
                    if on { "NET ON" } else { "NET OFF" }
                );
                if stdout.is_empty() {
                    format!("Network: {}", if on { "ON" } else { "OFF" })
                } else {
                    stdout
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let line = if stderr.is_empty() {
                    format!("rigel-net {target} failed")
                } else {
                    stderr
                };
                println!("Rigel network: error: {line}");
                line
            }
            Err(err) => {
                let line = format!("Network helper is not available: {err}");
                println!("Rigel network: error: {line}");
                line
            }
        };
        common::notify(&message);
    });
}

struct PanelState {
    width: i32,
    net_on: bool,
    laptop: Laptop,
    clock: String,
    launcher_open: bool,
    hover: Option<usize>,
    bar_hover: Option<i32>,
    active_app: Option<&'static str>,
    toast_text: Option<String>,
    toast_until: Option<Instant>,
    last_second: String,
    net_was: bool,
    touchpad_logged: Option<String>,
    last_touchpad_scan: Option<Instant>,
    laptop_state_seen: Option<String>,
    last_wifi_state: String,
    theme_gen: u64,
}

fn launch_task(id: &str) {
    match id {
        "browser" => common::launch_browser(None),
        "firefox" => common::launch_firefox(),
        "lock" => common::launch_lock(),
        other => common::launch_app(other),
    }
}

pub fn run_panel() -> i32 {
    if gtk::init().is_err() {
        eprintln!("rigel-shell panel: cannot start GTK (no display)");
        return 1;
    }
    let _ = gtk::glib::set_prgname(Some("rigel-panel"));
    let runtime = common::runtime_dir();
    let _ = fs::create_dir_all(runtime.join("rigel"));
    let cfg = common::ensure_config_dir();
    let menu_request = cfg.join("menu-request");
    let _ = fs::remove_file(&menu_request);

    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/rigel"));
    let mut laptop = Laptop::new(&home);
    laptop.touchpad = TouchpadConfig::load(&home);
    if let Some(name) = detect_touchpad() {
        laptop.touchpad_found = true;
        laptop.touchpad_name = Some(name);
    }
    let state = Rc::new(RefCell::new(PanelState {
        width: 1280,
        net_on: common::network_on(),
        laptop,
        clock: common::clock_hhmm(),
        launcher_open: false,
        hover: None,
        bar_hover: None,
        active_app: Some("terminal"),
        toast_text: None,
        toast_until: None,
        last_second: String::new(),
        net_was: common::network_on(),
        touchpad_logged: None,
        last_touchpad_scan: None,
        laptop_state_seen: None,
        last_wifi_state: String::new(),
        theme_gen: theme::generation(),
    }));

    // --- Taskbar (bottom layer-shell window) --------------------------------
    let bar = gtk::Window::new(gtk::WindowType::Toplevel);
    bar.set_decorated(false);
    bar.set_resizable(false);
    bar.set_title("Rigel Panel");
    bar.set_default_size(1280, BAR_H);
    bar.set_size_request(1, BAR_H);
    layer_init(&bar, "rigel-panel", LAYER_TOP);
    for edge in [EDGE_LEFT, EDGE_RIGHT, EDGE_BOTTOM] {
        layer_anchor(&bar, edge);
    }
    let bar_ptr: *mut gtk::ffi::GtkWindow = bar.to_glib_none().0;
    unsafe {
        gtk_layer_set_exclusive_zone(bar_ptr, BAR_H);
        gtk_layer_set_keyboard_mode(bar_ptr, KEYBOARD_NONE);
    }

    let bar_area = gtk::DrawingArea::new();
    bar_area.set_size_request(1, BAR_H);
    bar.add(&bar_area);

    // --- Start menu window (floats above the taskbar) -----------------------
    let launcher = gtk::Window::new(gtk::WindowType::Toplevel);
    launcher.set_decorated(false);
    launcher.set_resizable(false);
    launcher.set_title("Rigel Menu");
    launcher.set_default_size(MENU_W, MENU_H);
    layer_init(&launcher, "rigel-launcher", LAYER_OVERLAY);
    layer_anchor(&launcher, EDGE_LEFT);
    layer_anchor(&launcher, EDGE_BOTTOM);
    layer_margin(&launcher, EDGE_LEFT, launcher_margin_x(1280));
    layer_margin(&launcher, EDGE_BOTTOM, MENU_BOTTOM_MARGIN);
    layer_keyboard(&launcher, KEYBOARD_EXCLUSIVE);
    let launcher_area = gtk::DrawingArea::new();
    launcher_area.set_size_request(MENU_W, MENU_H);
    launcher.add(&launcher_area);

    // --- Toast window -------------------------------------------------------
    let toast = gtk::Window::new(gtk::WindowType::Toplevel);
    toast.set_decorated(false);
    toast.set_resizable(false);
    toast.set_title("Rigel Notification");
    toast.set_default_size(380, 56);
    layer_init(&toast, "rigel-toast", LAYER_OVERLAY);
    layer_anchor(&toast, EDGE_RIGHT);
    layer_anchor(&toast, EDGE_BOTTOM);
    layer_margin(&toast, EDGE_RIGHT, 24);
    layer_margin(&toast, EDGE_BOTTOM, 8);
    layer_keyboard(&toast, KEYBOARD_NONE);
    let toast_area = gtk::DrawingArea::new();
    toast_area.set_size_request(380, 56);
    toast.add(&toast_area);

    // --- Brightness/volume OSD window --------------------------------------
    let osd = gtk::Window::new(gtk::WindowType::Toplevel);
    osd.set_decorated(false);
    osd.set_resizable(false);
    osd.set_title("Rigel OSD");
    osd.set_default_size(300, 72);
    layer_init(&osd, "rigel-osd", LAYER_OVERLAY);
    layer_anchor(&osd, EDGE_BOTTOM);
    layer_margin(&osd, EDGE_BOTTOM, 44);
    layer_keyboard(&osd, KEYBOARD_NONE);
    let osd_area = gtk::DrawingArea::new();
    osd_area.set_size_request(300, 72);
    osd.add(&osd_area);
    {
        let st = state.clone();
        osd_area.connect_draw(move |_area, cr| {
            let canvas = draw_osd_panel(&st.borrow().laptop);
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    let osd_visible = Rc::new(RefCell::new(false));

    // --- Taskbar drawing ----------------------------------------------------
    {
        let st = state.clone();
        bar_area.connect_draw(move |area, cr| {
            let mut s = st.borrow_mut();
            let w = area.allocated_width().max(640);
            s.width = w;
            let canvas = draw_bar(
                w,
                s.net_on,
                &s.laptop,
                &s.clock,
                s.launcher_open,
                s.bar_hover,
                s.active_app,
            );
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    // Taskbar hover + clicks.
    {
        let st = state.clone();
        let launcher_c = launcher.clone();
        let launcher_area_c = launcher_area.clone();
        let bar_area_c = bar_area.clone();
        bar_area.add_events(
            gtk::gdk::EventMask::BUTTON_PRESS_MASK | gtk::gdk::EventMask::POINTER_MOTION_MASK,
        );
        let st_motion = state.clone();
        let bar_area_motion = bar_area_c.clone();
        bar_area.connect_motion_notify_event(move |_area, ev| {
            let (x, y) = ev.position();
            let (x, y) = (x as i32, y as i32);
            let width = st_motion.borrow().width;
            let mut hover = None;
            for index in 0..TASK_BUTTONS.len() as i32 {
                if task_button_rect(width, index).contains(x, y) {
                    hover = Some(index);
                }
            }
            let mut s = st_motion.borrow_mut();
            if s.bar_hover != hover {
                s.bar_hover = hover;
                let _ = bar_area_motion.queue_draw();
            }
            glib::Propagation::Proceed
        });
        bar_area.connect_button_press_event(move |_area, ev| {
            let (x, y) = ev.position();
            let (x, y) = (x as i32, y as i32);
            let width = st.borrow().width;
            if start_rect(width).contains(x, y) {
                let open = !st.borrow().launcher_open;
                st.borrow_mut().launcher_open = open;
                if open {
                    layer_margin(&launcher_c, EDGE_LEFT, launcher_margin_x(width));
                    launcher_c.show_all();
                    launcher_c.present();
                    launcher_area_c.grab_focus();
                    let _ = launcher_area_c.queue_draw();
                } else {
                    launcher_c.hide();
                }
                let _ = bar_area_c.queue_draw();
                return glib::Propagation::Proceed;
            }
            let mut launch: Option<&'static str> = None;
            for index in 1..TASK_BUTTONS.len() as i32 {
                if task_button_rect(width, index).contains(x, y) {
                    launch = Some(TASK_BUTTONS[index as usize].1);
                }
            }
            if let Some(app) = launch {
                st.borrow_mut().active_app = Some(app);
                if st.borrow().launcher_open {
                    st.borrow_mut().launcher_open = false;
                    launcher_c.hide();
                }
                launch_task(app);
                let _ = bar_area_c.queue_draw();
                return glib::Propagation::Proceed;
            }
            if net_rect(width).contains(x, y) {
                toggle_network();
                return glib::Propagation::Proceed;
            }
            let _ = y;
            glib::Propagation::Proceed
        });
    }

    // --- Start menu drawing and input --------------------------------------
    {
        let st = state.clone();
        launcher_area.connect_draw(move |area, cr| {
            let s = st.borrow();
            let canvas = draw_launcher(
                area.allocated_width().max(MENU_W),
                area.allocated_height().max(MENU_H),
                s.hover,
            );
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    {
        let st = state.clone();
        let area_c = launcher_area.clone();
        launcher_area.add_events(
            gtk::gdk::EventMask::POINTER_MOTION_MASK | gtk::gdk::EventMask::BUTTON_PRESS_MASK,
        );
        launcher_area.connect_motion_notify_event(move |_area, ev| {
            let (x, y) = ev.position();
            let (x, y) = (x as i32, y as i32);
            let mut hover = None;
            if x >= 16 && x < MENU_W - 16 && y >= MENU_ROWS_TOP {
                let row = (y - MENU_ROWS_TOP) / MENU_ROW_PITCH;
                let within = (y - MENU_ROWS_TOP) % MENU_ROW_PITCH < MENU_ROW_H;
                if within && row >= 0 && (row as usize) < LAUNCHER_ITEMS.len() {
                    hover = Some(row as usize);
                }
            }
            let mut s = st.borrow_mut();
            if s.hover != hover {
                s.hover = hover;
                let _ = area_c.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let st = state.clone();
        let launcher_c = launcher.clone();
        let launcher_area_c = launcher_area.clone();
        let bar_area_c = bar_area.clone();
        launcher_area.connect_button_press_event(move |_area, ev| {
            let (x, y) = ev.position();
            let (x, y) = (x as i32, y as i32);
            let mut row = None;
            if x >= 16 && x < MENU_W - 16 && y >= MENU_ROWS_TOP {
                let index = (y - MENU_ROWS_TOP) / MENU_ROW_PITCH;
                let within = (y - MENU_ROWS_TOP) % MENU_ROW_PITCH < MENU_ROW_H;
                if within && index >= 0 && (index as usize) < LAUNCHER_ITEMS.len() {
                    row = Some(index as usize);
                }
            }
            if let Some(i) = row {
                let id = LAUNCHER_ITEMS[i].1;
                let mapped = match id {
                    "browser" | "firefox" | "lock" => id,
                    "setup" | "install" | "settings" => id,
                    other => other,
                };
                if mapped != "firefox" && mapped != "lock" {
                    st.borrow_mut().active_app = Some(match mapped {
                        "terminal" | "files" | "edit" | "store" | "settings" | "browser" => mapped,
                        _ => "settings",
                    });
                }
                launch_task(mapped);
            }
            st.borrow_mut().launcher_open = false;
            st.borrow_mut().hover = None;
            launcher_c.hide();
            let _ = launcher_area_c.queue_draw();
            let _ = bar_area_c.queue_draw();
            glib::Propagation::Proceed
        });
    }
    {
        let st = state.clone();
        let launcher_c = launcher.clone();
        let bar_area_c = bar_area.clone();
        launcher.connect_key_press_event(move |_win, ev| {
            if ev.keyval() == gtk::gdk::keys::constants::Escape {
                st.borrow_mut().launcher_open = false;
                launcher_c.hide();
                let _ = bar_area_c.queue_draw();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // --- Toast drawing ------------------------------------------------------
    {
        let st = state.clone();
        toast_area.connect_draw(move |_area, cr| {
            let text = st
                .borrow()
                .toast_text
                .clone()
                .unwrap_or_else(|| "Rigel".into());
            let canvas = draw_toast(&text);
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    let toast_visible = Rc::new(RefCell::new(false));

    // --- Periodic tick: FIFOs, menu requests, clock, network, battery -------
    {
        let st = state.clone();
        let bar_area_c = bar_area.clone();
        let launcher_c = launcher.clone();
        let launcher_area_c = launcher_area.clone();
        let toast_c = toast.clone();
        let toast_area_c = toast_area.clone();
        let toast_visible_c = toast_visible.clone();
        let osd_c = osd.clone();
        let osd_area_c = osd_area.clone();
        let osd_visible_c = osd_visible.clone();
        let osd_request = cfg.join("osd-request");
        let wifi_state_path = cfg.join("wifi-state");
        let lock_marker = cfg.join("locked");
        let laptop_base_path = cfg.join("laptop-state.base");
        let home_c = home.clone();
        let fifo_path = runtime.join("rigel").join("toast.fifo");
        let mut fifo_file: Option<fs::File> = None;
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let mut redraw_bar = false;
            let mut redraw_osd = false;
            let mut s = st.borrow_mut();
            // Live theme change from Settings > Appearance.
            if theme::refresh() {
                s.theme_gen = theme::generation();
                redraw_bar = true;
                redraw_osd = true;
                layer_margin(&launcher_c, EDGE_LEFT, launcher_margin_x(s.width));
                let _ = launcher_area_c.queue_draw();
                let _ = toast_area_c.queue_draw();
                apply_wallpaper(true);
            }
            // Brightness / volume OSD request from the key helpers.
            if osd_request.exists() {
                if let Ok(text) = fs::read_to_string(&osd_request) {
                    let _ = fs::remove_file(&osd_request);
                    if let Ok(code) = text.trim().parse::<u16>() {
                        if s.laptop.handle_hotkey(code) {
                            redraw_osd = true;
                        }
                    }
                }
            }
            if s.laptop.tick() {
                redraw_bar = true;
                redraw_osd = true;
            }
            // Touchpad settings saved by the Settings window apply to labwc
            // through rigel-input-apply; pick up changes for the state hook.
            let tp = TouchpadConfig::load(&home_c);
            if tp != s.laptop.touchpad {
                s.laptop.touchpad = tp;
            }
            let scan_due = s
                .last_touchpad_scan
                .map(|t| t.elapsed() >= Duration::from_millis(600))
                .unwrap_or(true);
            if scan_due {
                s.last_touchpad_scan = Some(Instant::now());
                if let Some(name) = detect_touchpad() {
                    if !s.laptop.touchpad_found || s.laptop.touchpad_name.as_deref() != Some(name.as_str()) {
                        s.laptop.touchpad_found = true;
                        s.laptop.touchpad_name = Some(name.clone());
                        if s.touchpad_logged.as_deref() != Some(name.as_str()) {
                            s.touchpad_logged = Some(name.clone());
                            println!("Rigel touchpad: detected {name}");
                        }
                    }
                }
            }
            // Wi-Fi connection state written by the Settings process.
            if let Ok(w) = fs::read_to_string(&wifi_state_path) {
                if w != s.last_wifi_state {
                    s.last_wifi_state = w.clone();
                    let mut parts = w.trim().splitn(3, '\t');
                    s.laptop.wifi.connected_ssid = parts.next().unwrap_or("").to_string();
                    s.laptop.wifi.connected_ip = parts.next().unwrap_or("").to_string();
                }
            }
            // Lock marker written by rigel-shell lock.
            s.laptop.locked = lock_marker.exists();
            // 0.22 laptop state hook (settings, Wi-Fi, OSD, battery, lock).
            let laptop_request = std::path::Path::new("/tmp/rigel-laptop-state.request");
            if laptop_request.exists() {
                let content = fs::read_to_string(laptop_request).unwrap_or_default();
                let already = s.laptop_state_seen.as_deref() == Some(content.as_str());
                if !already {
                    let text = s.laptop.state_text();
                    let _ = fs::write(&laptop_base_path, &text);
                    if fs::write("/tmp/rigel-laptop-state.txt", &text).is_ok() {
                        println!("Rigel laptop: state written");
                    }
                }
                if fs::remove_file(laptop_request).is_ok() {
                    s.laptop_state_seen = None;
                } else {
                    s.laptop_state_seen = Some(content);
                }
            }
            let show_osd = s.laptop.osd_visible();
            if show_osd != *osd_visible_c.borrow() {
                if show_osd {
                    osd_c.show_all();
                    osd_c.present();
                } else {
                    osd_c.hide();
                }
                *osd_visible_c.borrow_mut() = show_osd;
            }
            if show_osd || redraw_osd {
                let _ = osd_area_c.queue_draw();
            }
            // Menu request file from `rigel-shell menu` or labwc keybind.
            if menu_request.exists() {
                let _ = fs::remove_file(&menu_request);
                let open = !s.launcher_open;
                s.launcher_open = open;
                if open {
                    layer_margin(&launcher_c, EDGE_LEFT, launcher_margin_x(s.width));
                    launcher_c.show_all();
                    launcher_c.present();
                    launcher_area_c.grab_focus();
                } else {
                    launcher_c.hide();
                }
                redraw_bar = true;
            }
            // Toast FIFO.
            if fifo_file.is_none() {
                // O_NONBLOCK: the panel also holds the write end, so a blocking
                // read would never see EOF and would freeze the main loop.
                use std::os::unix::fs::OpenOptionsExt;
                fifo_file = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(0x800)
                    .open(&fifo_path)
                    .ok();
            }
            if let Some(file) = fifo_file.as_mut() {
                let mut buf = [0u8; 512];
                let n = unsafe {
                    let fd = file.as_raw_fd();
                    let _ = fd;
                    file.read(&mut buf).unwrap_or(0)
                };
                if n > 0 {
                    let text = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                    if !text.is_empty() {
                        let last = text.lines().last().unwrap_or(&text).to_string();
                        s.toast_text = Some(last);
                        s.toast_until = Some(Instant::now() + Duration::from_millis(3200));
                        toast_c.show_all();
                        *toast_visible_c.borrow_mut() = true;
                        let _ = toast_area_c.queue_draw();
                    }
                }
            }
            if let Some(until) = s.toast_until {
                if Instant::now() >= until {
                    s.toast_until = None;
                    if *toast_visible_c.borrow() {
                        toast_c.hide();
                        *toast_visible_c.borrow_mut() = false;
                    }
                }
            }
            // Clock / battery / network state.
            let clock = common::clock_hhmm();
            if clock != s.clock {
                s.clock = clock;
                redraw_bar = true;
            }
            let net = common::network_on();
            if net != s.net_on {
                s.net_on = net;
                redraw_bar = true;
            }
            if redraw_bar {
                let _ = bar_area_c.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    // Paint the theme wallpaper before the taskbar appears over it.
    apply_wallpaper(false);

    bar.show_all();
    launcher.hide();
    toast.hide();
    osd.hide();
    gtk::main();
    0
}
