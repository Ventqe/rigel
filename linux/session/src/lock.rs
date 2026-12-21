//! Rigel session lock screen.
//!
//! Uses the ext-session-lock-v1 protocol through gtk-session-lock, so labwc
//! hides every other surface and the screen is blanked to near-black while the
//! password is checked with PAM (pam_unix). Wrong passwords keep the session
//! locked. Also used by the suspend hook through `rigel-lock`.

use std::cell::RefCell;
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::glib::translate::{FromGlibPtrNone, ToGlibPtr};
use gtk::prelude::*;

use crate::common;
use crate::gfx::{
    blend, paint_wallpaper, Canvas, Font, Rect, ACCENT, ACCENT_DIM, BLACK, DIM, ERROR,
    FIELD, HAIRLINE, HAIRLINE_STRONG, INK, MUTED, PANEL, RADIUS, SURFACE, TITLE_BAR, TEXT, WHITE,
};

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
const PAM_CONV_ERR: c_int = 19;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *const c_char,
    resp_retcode: c_int,
}

type ConvFn = unsafe extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut c_void) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
    fn strdup(s: *const c_char) -> *mut c_char;
    fn getuid() -> u32;
}

unsafe extern "C" fn pam_conv_cb(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    let password = appdata as *const c_char;
    let empty = b"\0".as_ptr() as *const c_char;
    if num_msg <= 0 || msg.is_null() || resp.is_null() {
        return PAM_CONV_ERR;
    }
    for i in 0..num_msg {
        let m = &**msg.offset(i as isize);
        let r = Box::new(PamResponse {
            resp: std::ptr::null(),
            resp_retcode: 0,
        });
        let rptr = Box::into_raw(r);
        match m.msg_style {
            PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                (*rptr).resp = strdup(password);
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => {
                (*rptr).resp = strdup(empty);
            }
            _ => {
                drop(Box::from_raw(rptr));
                return PAM_CONV_ERR;
            }
        }
        *resp.offset(i as isize) = rptr;
    }
    PAM_SUCCESS
}

/// Checks a password for the current user with PAM. An empty password is
/// always refused so a live session with no password cannot be unlocked.
fn pam_authenticate_password(user: &str, password: &str) -> bool {
    if password.is_empty() {
        return false;
    }
    let service = common::c_string("rigel-lock");
    let user_c = common::c_string(user);
    let pass_c = common::c_string(password);
    let conv = PamConv {
        conv: Some(pam_conv_cb),
        appdata_ptr: pass_c.as_ptr() as *mut c_void,
    };
    let mut pamh: *mut c_void = std::ptr::null_mut();
    let start = unsafe { pam_start(service.as_ptr(), user_c.as_ptr(), &conv, &mut pamh) };
    if start != PAM_SUCCESS || pamh.is_null() {
        return false;
    }
    let auth = unsafe { pam_authenticate(pamh, 0) };
    let acct = if auth == PAM_SUCCESS {
        unsafe { pam_acct_mgmt(pamh, 0) }
    } else {
        auth
    };
    unsafe {
        pam_end(pamh, auth);
    }
    auth == PAM_SUCCESS && acct == PAM_SUCCESS
}

fn current_user() -> String {
    if let Ok(user) = std::env::var("USER") {
        if !user.is_empty() && user != "root" {
            return user;
        }
    }
    unsafe { getuid() };
    if let Ok(logname) = std::env::var("LOGNAME") {
        if !logname.is_empty() {
            return logname;
        }
    }
    "rigel".to_string()
}

#[link(name = "gtk-session-lock")]
unsafe extern "C" {
    fn gtk_session_lock_is_supported() -> c_int;
    fn gtk_session_lock_prepare_lock() -> *mut c_void;
    fn gtk_session_lock_lock_lock(lock: *mut c_void);
    fn gtk_session_lock_lock_unlock_and_destroy(lock: *mut c_void);
    fn gtk_session_lock_lock_new_surface(lock: *mut c_void, window: *mut c_void, monitor: *mut c_void);
}

fn swaylock_fallback() -> i32 {
    let p = crate::theme::current().palette();
    let hex = |c: u32| format!("{:06x}", c & 0x00ff_ffff);
    let status = Command::new("swaylock")
        .args([
            "-c",
            &hex(p.desktop),
            "--inside-color",
            &hex(p.surface),
            "--ring-color",
            &hex(p.accent),
            "--key-hl-color",
            &hex(p.accent),
            "--text-color",
            &hex(p.text),
            "--line-color",
            &hex(p.accent),
            "--separator-color",
            &hex(p.hairline),
        ])
        .status();
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(err) => {
            eprintln!("rigel-shell lock: neither ext-session-lock nor swaylock is available: {err}");
            1
        }
    }
}

fn draw_lock(width: i32, height: i32, error: &str) -> Canvas {
    let mut canvas = Canvas::new(width.max(320) as usize, height.max(240) as usize);
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    let full = Rect::new(0, 0, w, h);
    // Windows 11-like lock screen: the desktop wallpaper dimmed by a dark
    // scrim, a rounded centred card and an accent avatar badge.
    paint_wallpaper(&mut canvas);
    canvas.fill_rect_alpha(full, BLACK(), 96);
    let cx = w / 2;
    let radius = RADIUS().max(8);
    // Avatar badge and account heading.
    let avatar_y = h / 2 - 196;
    canvas.fill_circle(cx, avatar_y, 46.0, ACCENT(), 255);
    canvas.fill_circle(cx, avatar_y, 40.0, blend(ACCENT(), WHITE(), 32), 255);
    canvas.draw_text_center(cx, avatar_y - 17, "R", INK(), Font::Heading, full);
    canvas.draw_text_center(cx, h / 2 - 122, "Rigel", TEXT(), Font::Heading, full);
    canvas.draw_text_center(cx, h / 2 - 86, "Screen locked", MUTED(), Font::Body, full);
    // Password card: the GTK entry sits exactly over this rectangle.
    let card = Rect::new(cx - 190, h / 2 - 4, 380, 56);
    canvas.fill_round_rect_alpha(Rect::new(card.x, card.y + 4, card.w, card.h), radius + 2, BLACK(), 80);
    canvas.fill_round_rect(card, radius, PANEL());
    canvas.fill_round_rect_alpha(Rect::new(card.x, card.y, card.w, card.h / 2), radius, SURFACE(), 110);
    canvas.stroke_round_rect(card, radius, ACCENT_DIM());
    canvas.draw_text_center(
        cx,
        h / 2 + 116,
        "Type your password and press Enter",
        MUTED(),
        Font::Body,
        full,
    );
    if !error.is_empty() {
        canvas.draw_text_center(cx, h / 2 + 142, error, ERROR(), Font::Body, full);
    }
    // Small hint chip fully above the card, clear of the GTK password entry
    // (the entry can be slightly taller than the drawn card and overlaps the
    // card's top edge).
    let chip = Rect::new(cx - 38, card.y - 34, 76, 22);
    canvas.fill_round_rect(chip, 11, TITLE_BAR());
    canvas.stroke_round_rect(chip, 11, HAIRLINE());
    canvas.draw_text_center(cx, chip.y + 3, "LOCKED", MUTED(), Font::Body, chip);
    let clock = common::clock_hhmm();
    canvas.draw_text_center(cx, h - 52, &clock, TEXT(), Font::Title, full);
    let _ = (FIELD(), WHITE(), DIM(), HAIRLINE_STRONG());
    canvas
}

fn build_lock_window(monitor_index: i32, lock_ptr: *mut c_void, unlocked: Rc<RefCell<bool>>) {
    let display = match gtk::gdk::Display::default() {
        Some(d) => d,
        None => return,
    };
    let monitor = match display.monitor(monitor_index) {
        Some(m) => m,
        None => return,
    };
    let user = current_user();
    let error_text = Rc::new(RefCell::new(String::new()));

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Rigel Lock");
    window.set_decorated(false);
    window.set_can_focus(true);

    let overlay = gtk::Overlay::new();
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    overlay.add(&area);

    let entry = gtk::Entry::new();
    entry.set_visibility(false);
    entry.set_placeholder_text(Some("Password"));
    entry.set_width_chars(26);
    entry.set_halign(gtk::Align::Center);
    entry.set_valign(gtk::Align::Center);
    // Centre the GTK entry inside the 380x56 card drawn at h/2 - 4
    // (the card centre is 24 px below the overlay centre).
    entry.set_margin_top(48);
    let provider = gtk::CssProvider::new();
    // Spell out every entry state, including :focus/:hover/:active and the
    // caret and selection. Without these, GTK's default theme paints its blue
    // focus ring (#3584e4) on the focused password field.
    let css = format!(
        "* {{ outline: none; outline-style: none; outline-width: 0; }}\n\
         window {{ background-color: transparent; }}\n\
         entry {{ background-image: none; background-color: #{field:06x}; color: #{text:06x}; border: 1px solid #{hairline:06x}; border-radius: {radius}px; padding: 10px 14px; font-family: {font}; font-size: 16px; caret-color: #{text:06x}; box-shadow: none; text-shadow: none; -gtk-icon-shadow: none; outline: none; outline-style: none; outline-width: 0; }}\n\
         entry:focus, entry:focus-within {{ border-color: #{accent:06x}; box-shadow: inset 0 0 0 1px #{accent:06x}; outline: none; outline-style: none; outline-width: 0; }}\n\
         entry:hover, entry:active {{ border-color: #{accent:06x}; box-shadow: none; outline: none; }}\n\
         entry selection {{ background-color: #{accent:06x}; color: #{ink:06x}; }}\n\
         entry:selected {{ background-color: #{accent:06x}; color: #{ink:06x}; }}\n\
         entry placeholder {{ color: #{muted:06x}; }}",
        field = FIELD(),
        text = TEXT(),
        hairline = HAIRLINE(),
        accent = ACCENT(),
        ink = INK(),
        muted = MUTED(),
        font = crate::theme::UI_FONT_CSS(),
        radius = RADIUS().max(6).min(18),
    );
    let _ = provider.load_from_data(css.as_bytes());
    entry
        .style_context()
        .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    overlay.add_overlay(&entry);
    window.add(&overlay);

    {
        let err_c = error_text.clone();
        area.connect_draw(move |area, cr| {
            let canvas = draw_lock(
                area.allocated_width(),
                area.allocated_height(),
                &err_c.borrow(),
            );
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }
    {
        let unlocked_c = unlocked.clone();
        let err_c = error_text.clone();
        let area_c = area.clone();
        let lock_addr = lock_ptr as usize;
        let user_c = user.clone();
        entry.connect_activate(move |entry| {
            if *unlocked_c.borrow() {
                return;
            }
            let password = entry.text().to_string();
            if pam_authenticate_password(&user_c, &password) {
                *unlocked_c.borrow_mut() = true;
                if let Ok(home) = std::env::var("HOME") {
                    let _ = std::fs::remove_file(
                        std::path::PathBuf::from(home).join(".config/rigel/locked"),
                    );
                }
                println!("Rigel lock: unlocked");
                unsafe {
                    gtk_session_lock_lock_unlock_and_destroy(lock_addr as *mut c_void);
                }
                gtk::main_quit();
            } else {
                println!("Rigel lock: authentication failed");
                println!("Rigel lock: wrong password");
                *err_c.borrow_mut() = "Wrong password. Try again.".to_string();
                entry.set_text("");
                let _ = area_c.queue_draw();
            }
        });
    }
    area.connect_map(move |_area| {
        // keep the entry ready for typing
    });

    let wptr_gtk: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    let wptr: *mut c_void = wptr_gtk as *mut c_void;
    let mptr_gtk: *mut gtk::gdk::ffi::GdkMonitor = monitor.to_glib_none().0;
    let mptr: *mut c_void = mptr_gtk as *mut c_void;
    unsafe {
        gtk_session_lock_lock_new_surface(lock_ptr, wptr, mptr);
    }
    window.show_all();
    window.present();
    entry.grab_focus();
}

pub fn run_lock() -> i32 {
    crate::theme::init();
    if gtk::init().is_err() {
        eprintln!("rigel-shell lock: cannot start GTK (no display)");
        return 1;
    }
    let _ = gtk::glib::set_prgname(Some("rigel-lock"));
    let supported = unsafe { gtk_session_lock_is_supported() != 0 };
    if !supported {
        println!("Rigel lock: ext-session-lock is not supported here; using swaylock");
        return swaylock_fallback();
    }
    let lock_ptr = unsafe { gtk_session_lock_prepare_lock() };
    if lock_ptr.is_null() {
        return swaylock_fallback();
    }
    let cfg = common::ensure_config_dir();
    let lock_marker = cfg.join("locked");
    let _ = std::fs::write(&lock_marker, "1\n");
    let unlocked = Rc::new(RefCell::new(false));
    // The "finished" signal fires when the compositor refuses or ends the lock
    // (for example, another locker is already active).
    {
        let lock_obj = unsafe {
            glib::Object::from_glib_none(lock_ptr as *mut glib::gobject_ffi::GObject)
        };
        lock_obj.connect_local("finished", false, move |_| {
            println!("Rigel lock: finished by compositor");
            gtk::main_quit();
            None
        });
    }
    unsafe {
        gtk_session_lock_lock_lock(lock_ptr);
    }
    println!("Rigel lock: locked");
    let display = gtk::gdk::Display::default();
    let monitors = display.map(|d| d.n_monitors()).unwrap_or(0);
    if monitors == 0 {
        let _ = std::fs::remove_file(&lock_marker);
        unsafe {
            gtk_session_lock_lock_unlock_and_destroy(lock_ptr);
        }
        return 1;
    }
    for i in 0..monitors {
        build_lock_window(i, lock_ptr, unlocked.clone());
    }
    // While locked, answer the laptop state hook with LOCKED=1 so suspend and
    // lock checks see the lock state even if the panel is frozen by the
    // ext-session-lock protocol.
    {
        let base_path = cfg.join("laptop-state.base");
        let home = std::env::var("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("/home/rigel"));
        let mut seen: Option<String> = None;
        gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
            let request = std::path::Path::new("/tmp/rigel-laptop-state.request");
            if !request.exists() {
                return gtk::glib::ControlFlow::Continue;
            }
            let content = std::fs::read_to_string(request).unwrap_or_default();
            if seen.as_deref() != Some(content.as_str()) {
                let base = std::fs::read_to_string(&base_path).unwrap_or_else(|_| {
                    let mut laptop = crate::laptop::Laptop::new(&home);
                    laptop.locked = true;
                    laptop.state_text()
                });
                let mut text = String::new();
                for line in base.lines() {
                    if line.starts_with("LOCKED=") {
                        text.push_str("LOCKED=1\n");
                    } else {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
                if std::fs::write("/tmp/rigel-laptop-state.txt", &text).is_ok() {
                    println!("Rigel laptop: state written");
                }
            }
            if std::fs::remove_file(request).is_ok() {
                seen = None;
            } else {
                seen = Some(content);
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    gtk::main();
    let _ = std::fs::remove_file(&lock_marker);
    if *unlocked.borrow() {
        0
    } else {
        1
    }
}
