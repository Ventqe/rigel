//! Rigel top bar, launcher menu and toasts (wlr-layer-shell on labwc).

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use gtk::glib::translate::ToGlibPtr;

use crate::app::{version, Kind};
use crate::common;
use crate::gfx::{
    self, Canvas, Font, Rect, ACCENT, ACCENT_DIM, BG_DARK, BORDER, CLOSE, DIM, EDITOR_BG, GOLD,
    GOLD_BG, PANEL, SELECT, TEXT, TOP, TOP_LINE, WINDOW, text_width,
};
use crate::laptop::{Laptop, OsdKind, TouchpadConfig};

const BAR_H: i32 = 44;
const LAYER_TOP: c_int = 2;
const LAYER_OVERLAY: c_int = 3;
const EDGE_LEFT: c_int = 0;
const EDGE_RIGHT: c_int = 1;
const EDGE_TOP: c_int = 2;
const EDGE_BOTTOM: c_int = 3;
const KEYBOARD_NONE: c_int = 0;
const KEYBOARD_EXCLUSIVE: c_int = 1;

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
    unsafe { gtk_layer_set_anchor(ptr, edge, 1) };
}

fn layer_margin(window: &gtk::Window, edge: c_int, margin: c_int) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe { gtk_layer_set_margin(ptr, edge, margin) };
}

fn layer_keyboard(window: &gtk::Window, mode: c_int) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe { gtk_layer_set_keyboard_mode(ptr, mode) };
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

fn menu_rect() -> Rect {
    Rect::new(196, 7, 72, 30)
}

fn browser_rect() -> Rect {
    Rect::new(776, 7, 92, 30)
}

const APP_BUTTONS: [(&str, &str, i32); 5] = [
    ("Terminal", "terminal", 276),
    ("Files", "files", 376),
    ("Edit", "edit", 476),
    ("Store", "store", 576),
    ("Settings", "settings", 676),
];

fn net_rect(width: i32) -> Rect {
    Rect::new(width - 169, 8, 96, 28)
}

fn bat_rect(width: i32) -> Rect {
    Rect::new(width - 273, 8, 96, 28)
}

fn draw_button(canvas: &mut Canvas, rect: Rect, label: &str, active: bool, clip: Rect) {
    canvas.fill_rect(rect, if active { SELECT } else { PANEL });
    canvas.stroke_rect(rect, if active { ACCENT } else { BORDER });
    canvas.draw_text_center(
        rect.x + rect.w / 2,
        rect.y + 7,
        label,
        if active { ACCENT } else { TEXT },
        Font::Body,
        clip,
    );
}

/// Draws the persistent Rigel top bar at `width` pixels.
pub fn draw_bar(width: i32, net_on: bool, laptop: &Laptop, clock: &str, launcher_open: bool) -> Canvas {
    let mut canvas = Canvas::new(width.max(640) as usize, BAR_H as usize);
    let w = canvas.width as i32;
    let full = Rect::new(0, 0, w, BAR_H);
    canvas.fill_rect(full, TOP);
    canvas.fill_rect(Rect::new(0, BAR_H - 2, w, 2), TOP_LINE);
    canvas.draw_mark(28, 21, 17.0, 255);
    canvas.draw_text_font(54, 7, "RIGEL", TEXT, Font::Brand);
    canvas.draw_text_font(
        54 + text_width("RIGEL", Font::Brand) + 10,
        19,
        version(),
        ACCENT,
        Font::Body,
    );
    draw_button(&mut canvas, menu_rect(), "Menu", launcher_open, full);
    for (label, _app, x) in APP_BUTTONS {
        draw_button(&mut canvas, Rect::new(x, 7, 92, 30), label, false, full);
    }
    draw_button(&mut canvas, browser_rect(), "Browser", false, full);

    let net = net_rect(w);
    let (bg, border, fg, label) = if net_on {
        (GOLD_BG, GOLD, GOLD, "NET ON")
    } else {
        (PANEL, BORDER, DIM, "NET OFF")
    };
    canvas.fill_rect(net, bg);
    canvas.stroke_rect(net, border);
    canvas.draw_text_center(net.x + net.w / 2, net.y + 6, label, fg, Font::Body, full);

    // 0.22 battery badge: battery glyph + percent + charge state; hidden
    // when the machine has no battery and no AC adapter.
    let bat = bat_rect(w);
    canvas.fill_rect(bat, PANEL);
    canvas.stroke_rect(bat, BORDER);
    laptop.draw_battery(&mut canvas, bat, full);

    canvas.draw_text_right(bat.x - 12, 14, clock, TEXT, Font::Body, full);
    canvas
}

fn draw_launcher(width: i32, height: i32, hover: Option<usize>) -> Canvas {
    let mut canvas = Canvas::new(width.max(200) as usize, height.max(100) as usize);
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    let full = Rect::new(0, 0, w, h);
    canvas.fill_rect(full, WINDOW);
    canvas.stroke_rect(full, ACCENT_DIM);
    canvas.fill_rect(Rect::new(0, 0, w, 36), TOP);
    canvas.fill_rect(Rect::new(0, 36, w, 2), ACCENT);
    canvas.draw_mark(22, 18, 10.0, 255);
    canvas.draw_text_font(40, 6, "RIGEL APPS", ACCENT, Font::Title);
    let row_h = 38;
    for (i, (label, _id)) in LAUNCHER_ITEMS.iter().enumerate() {
        let y = 44 + i as i32 * row_h;
        let row = Rect::new(6, y, w - 12, row_h - 4);
        if hover == Some(i) {
            canvas.fill_rect(row, SELECT);
            canvas.stroke_rect(row, ACCENT);
        }
        canvas.draw_text_clip(20, y + 7, label, if hover == Some(i) { ACCENT } else { TEXT }, Font::Body, full);
    }
    canvas.draw_text_clip(
        16,
        h - 22,
        "Esc closes. The top bar and this menu start real windows.",
        gfx::FAINT,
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
    canvas.fill_rect(full, BG_DARK);
    canvas.fill_rect(Rect::new(0, 0, w, h), PANEL);
    canvas.stroke_rect(full, ACCENT);
    let label = match laptop.osd_kind {
        OsdKind::Brightness => "Brightness",
        OsdKind::Volume => "Volume",
        OsdKind::None => "",
    };
    if label.is_empty() {
        return canvas;
    }
    let title = format!("{} {}%", label, laptop.osd_value.clamp(0, 100));
    canvas.draw_text_center(w / 2, 10, &title, TEXT, Font::Title, full);
    let bar = Rect::new(24, 46, w - 48, 10);
    canvas.fill_rect(bar, EDITOR_BG);
    let fill = ((laptop.osd_value.clamp(0, 100) * bar.w) / 100).max(2);
    canvas.fill_rect(Rect::new(bar.x, bar.y, fill, bar.h), ACCENT);
    canvas.stroke_rect(bar, BORDER);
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
    canvas.fill_rect(full, WINDOW);
    canvas.stroke_rect(full, ACCENT);
    canvas.fill_rect(Rect::new(0, 0, 4, h), ACCENT);
    canvas.draw_mark(28, 28, 14.0, 255);
    canvas.draw_text_clip(52, 19, text, TEXT, Font::Body, full);
    canvas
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
    toast_text: Option<String>,
    toast_until: Option<Instant>,
    last_second: String,
    net_was: bool,
    touchpad_logged: Option<String>,
    last_touchpad_scan: Option<Instant>,
    laptop_state_seen: Option<String>,
    last_wifi_state: String,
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
        toast_text: None,
        toast_until: None,
        last_second: String::new(),
        net_was: common::network_on(),
        touchpad_logged: None,
        last_touchpad_scan: None,
        laptop_state_seen: None,
        last_wifi_state: String::new(),
    }));

    // --- Top bar window -----------------------------------------------------
    let bar = gtk::Window::new(gtk::WindowType::Toplevel);
    bar.set_decorated(false);
    bar.set_resizable(false);
    bar.set_title("Rigel Panel");
    bar.set_default_size(1280, BAR_H);
    bar.set_size_request(1, BAR_H);
    layer_init(&bar, "rigel-panel", LAYER_TOP);
    for edge in [EDGE_LEFT, EDGE_RIGHT, EDGE_TOP] {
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

    // --- Launcher window ----------------------------------------------------
    let launcher_h = 44 + LAUNCHER_ITEMS.len() as i32 * 38 + 34;
    let launcher = gtk::Window::new(gtk::WindowType::Toplevel);
    launcher.set_decorated(false);
    launcher.set_resizable(false);
    launcher.set_title("Rigel Menu");
    launcher.set_default_size(360, launcher_h);
    layer_init(&launcher, "rigel-launcher", LAYER_OVERLAY);
    layer_anchor(&launcher, EDGE_LEFT);
    layer_anchor(&launcher, EDGE_TOP);
    layer_margin(&launcher, EDGE_LEFT, 12);
    layer_margin(&launcher, EDGE_TOP, BAR_H + 6);
    layer_keyboard(&launcher, KEYBOARD_EXCLUSIVE);
    let launcher_area = gtk::DrawingArea::new();
    launcher_area.set_size_request(360, launcher_h);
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
    layer_margin(&toast, EDGE_BOTTOM, 24);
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
    layer_margin(&osd, EDGE_BOTTOM, 56);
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

    // --- Bar drawing --------------------------------------------------------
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
            );
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    // Bar clicks.
    {
        let st = state.clone();
        let launcher_c = launcher.clone();
        let launcher_area_c = launcher_area.clone();
        let bar_area_c = bar_area.clone();
        let launcher_h_c = launcher_h;
        bar_area.add_events(gtk::gdk::EventMask::BUTTON_PRESS_MASK);
        bar_area.connect_button_press_event(move |_area, ev| {
            let (x, y) = ev.position();
            let (x, y) = (x as i32, y as i32);
            let width = st.borrow().width;
            if menu_rect().contains(x, y) {
                let open = !st.borrow().launcher_open;
                st.borrow_mut().launcher_open = open;
                if open {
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
            for (label, app, bx) in APP_BUTTONS {
                if Rect::new(bx, 7, 92, 30).contains(x, y) {
                    let _ = label;
                    launch = Some(app);
                }
            }
            if browser_rect().contains(x, y) {
                launch = Some("browser");
            }
            if let Some(app) = launch {
                if st.borrow().launcher_open {
                    st.borrow_mut().launcher_open = false;
                    launcher_c.hide();
                    let _ = bar_area_c.queue_draw();
                }
                match app {
                    "browser" => common::launch_browser(None),
                    other => common::launch_app(other),
                }
                return glib::Propagation::Proceed;
            }
            if net_rect(width).contains(x, y) {
                toggle_network();
                return glib::Propagation::Proceed;
            }
            let _ = (launcher_h_c, y);
            glib::Propagation::Proceed
        });
    }

    // --- Launcher drawing and input ----------------------------------------
    {
        let st = state.clone();
        launcher_area.connect_draw(move |area, cr| {
            let s = st.borrow();
            let canvas = draw_launcher(
                area.allocated_width().max(200),
                area.allocated_height().max(100),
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
            let y = y as i32;
            let row = if y >= 44 {
                ((y - 44) / 38) as usize
            } else {
                usize::MAX
            };
            let hover = if row < LAUNCHER_ITEMS.len() { Some(row) } else { None };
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
            let y = y as i32;
            let row = if y >= 44 && (y - 44) < LAUNCHER_ITEMS.len() as i32 * 38 {
                Some(((y - 44) / 38) as usize)
            } else {
                None
            };
            if let Some(i) = row {
                let id = LAUNCHER_ITEMS[i].1;
                match id {
                    "browser" => common::launch_browser(None),
                    "firefox" => common::launch_firefox(),
                    "lock" => common::launch_lock(),
                    other => common::launch_app(other),
                }
            }
            let _ = x;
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
            if let Some(until) = s.toast_until {
                let _ = until;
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

    bar.show_all();
    launcher.hide();
    toast.hide();
    osd.hide();
    gtk::main();
    0
}
