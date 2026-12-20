//! Hosts one Rigel app (Terminal, Files, Edit, Store, Setup, Installer) in a
//! real Wayland toplevel window. The app keeps its own graphite/teal Rigel
//! title bar; move, resize, minimise, close, focus and Alt+Tab are handled by
//! the labwc compositor (move/resize via GTK's interactive drag helpers).

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::app::{App, Kind, SoloHit, SoloMode, TITLE_HEIGHT};
use crate::common;

pub struct AppSpec {
    pub mode: SoloMode,
    pub app_id: &'static str,
    pub title: &'static str,
    pub width: i32,
    pub height: i32,
}

pub fn spec_for(name: &str) -> Option<AppSpec> {
    let spec = match name {
        "terminal" => AppSpec {
            mode: SoloMode::App(Kind::Terminal),
            app_id: "rigel-terminal",
            title: "Rigel Terminal",
            width: 590,
            height: 370,
        },
        "files" => AppSpec {
            mode: SoloMode::App(Kind::Files),
            app_id: "rigel-files",
            title: "Rigel Files",
            width: 600,
            height: 370,
        },
        "edit" => AppSpec {
            mode: SoloMode::App(Kind::Edit),
            app_id: "rigel-edit",
            title: "Rigel Edit",
            width: 1000,
            height: 240,
        },
        "store" => AppSpec {
            mode: SoloMode::App(Kind::Store),
            app_id: "rigel-store",
            title: "Rigel Store",
            width: 1216,
            height: 696,
        },
        "settings" => AppSpec {
            mode: SoloMode::App(Kind::Settings),
            app_id: "rigel-settings",
            title: "Rigel Settings",
            width: 1000,
            height: 640,
        },
        "setup" => AppSpec {
            mode: SoloMode::Setup,
            app_id: "rigel-setup",
            title: "Rigel Setup",
            width: 1120,
            height: 720,
        },
        "install" => AppSpec {
            mode: SoloMode::Install,
            app_id: "rigel-install",
            title: "Rigel Installer",
            width: 1120,
            height: 750,
        },
        _ => return None,
    };
    Some(spec)
}

pub fn run_app(spec: AppSpec, file: Option<PathBuf>, force: bool) -> i32 {
    let _ = gtk::glib::set_prgname(Some(spec.app_id));
    if gtk::init().is_err() {
        eprintln!("rigel-shell: cannot start GTK for {} (no display)", spec.app_id);
        return 1;
    }
    let mode = spec.mode;
    let kind = match mode {
        SoloMode::App(k) => Some(k),
        _ => None,
    };
    let app = Rc::new(RefCell::new(App::new_solo(mode, spec.width, spec.height)));
    {
        let mut a = app.borrow_mut();
        if kind == Some(Kind::Settings) {
            // Keep the Settings window responsive while rigel-wifi scans.
            a.laptop.async_wifi = true;
        }
        match kind {
            Some(Kind::Terminal) => a.start_terminal(),
            Some(Kind::Store) => {
                let net = a.net_on;
                a.store.set_network(net);
                a.store.on_open();
            }
            Some(Kind::Edit) => {
                if let Some(path) = file.as_ref() {
                    let _ = a.load_edit_file(path);
                }
            }
            Some(Kind::Files) => {}
            Some(Kind::Settings) => {}
            None => match mode {
                SoloMode::Setup => a.init_setup(force),
                SoloMode::Install => a.open_installer(),
                _ => {}
            },
        }
    }

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(spec.title);
    window.set_default_size(spec.width, spec.height);
    window.set_decorated(false);
    window.set_can_focus(true);
    // Plain focus log for support and tests (window manager focus / Alt+Tab).
    let active = Rc::new(Cell::new(false));
    {
        let id = spec.app_id;
        let active_in = active.clone();
        window.connect_focus_in_event(move |_win, _ev| {
            active_in.set(true);
            println!("Rigel Window: focus {id}");
            glib::Propagation::Proceed
        });
        let id_out = spec.app_id;
        let active_out = active.clone();
        window.connect_focus_out_event(move |_win, _ev| {
            active_out.set(false);
            println!("Rigel Window: blur {id_out}");
            glib::Propagation::Proceed
        });
    }

    let area = gtk::DrawingArea::new();
    area.set_can_focus(true);
    area.add_events(
        gtk::gdk::EventMask::BUTTON_PRESS_MASK
            | gtk::gdk::EventMask::BUTTON_RELEASE_MASK
            | gtk::gdk::EventMask::POINTER_MOTION_MASK
            | gtk::gdk::EventMask::SCROLL_MASK
            | gtk::gdk::EventMask::KEY_PRESS_MASK
            | gtk::gdk::EventMask::KEY_RELEASE_MASK,
    );
    window.add(&area);

    // Draw: the Rigel Canvas is rendered with the same pixel font as the
    // framebuffer desktop and blitted into the GTK drawing area.
    {
        let app_c = app.clone();
        area.connect_draw(move |area, cr| {
            // Follow the size the window manager gave the toplevel so a
            // resize redraws and reflows the Rigel UI at the new size.
            let aw = area.allocated_width().max(320);
            let ah = area.allocated_height().max(240);
            let canvas = {
                let mut a = app_c.borrow_mut();
                if a.width != aw || a.height != ah {
                    a.width = aw;
                    a.height = ah;
                }
                a.draw_solo()
            };
            common::paint_canvas(cr, &canvas);
            glib::Propagation::Proceed
        });
    }

    // Pointer input.
    {
        let app_c = app.clone();
        let window_c = window.clone();
        let area_c = area.clone();
        let own_id = spec.app_id;
        area.connect_button_press_event(move |_area, ev| {
            let (fx, fy) = ev.position();
            let (x, y) = (fx as i32, fy as i32);
            let hit = app_c.borrow().solo_hit(x, y);
            match hit {
                SoloHit::Close => {
                    window_c.close();
                    gtk::main_quit();
                    return glib::Propagation::Stop;
                }
                SoloHit::Minimize => {
                    // Minimise through wlr-foreign-toplevel; Alt+1 / the top bar
                    // button activates the window again.
                    if !crate::activate::minimize_app(own_id) {
                        window_c.iconify();
                    }
                    return glib::Propagation::Proceed;
                }
                SoloHit::Title => {
                    window_c.begin_move_drag(ev.button() as i32, x, y, ev.time());
                    return glib::Propagation::Proceed;
                }
                SoloHit::ResizeGrip => {
                    window_c.begin_resize_drag(
                        gtk::gdk::WindowEdge::SouthEast,
                        ev.button() as i32,
                        x,
                        y,
                        ev.time(),
                    );
                    return glib::Propagation::Proceed;
                }
                SoloHit::Copy | SoloHit::Paste | SoloHit::Body => {
                    let mut a = app_c.borrow_mut();
                    a.gtk_pointer_down(x, y);
                    drop(a);
                    let _ = area_c.queue_draw();
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let app_c = app.clone();
        let area_c = area.clone();
        area.connect_button_release_event(move |_area, ev| {
            let (fx, fy) = ev.position();
            let mut a = app_c.borrow_mut();
            a.gtk_pointer_up(fx as i32, fy as i32);
            drop(a);
            let _ = area_c.queue_draw();
            glib::Propagation::Proceed
        });
    }
    {
        let app_c = app.clone();
        area.connect_motion_notify_event(move |area, ev| {
            if ev.button() == Some(1) || ev.state().contains(gtk::gdk::ModifierType::BUTTON1_MASK) {
                let (fx, fy) = ev.position();
                let mut a = app_c.borrow_mut();
                a.gtk_pointer_move(fx as i32, fy as i32);
                drop(a);
                let _ = area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let app_c = app.clone();
        let area_c = area.clone();
        area.connect_scroll_event(move |_area, ev| {
            let (fx, fy) = ev.position();
            let delta = match ev.direction() {
                gtk::gdk::ScrollDirection::Up => 1,
                gtk::gdk::ScrollDirection::Down => -1,
                _ => 0,
            };
            if delta != 0 {
                let mut a = app_c.borrow_mut();
                a.gtk_pointer_move(fx as i32, fy as i32);
                a.terminal_wheel_pub(fx as i32, fy as i32, delta);
                drop(a);
                let _ = area_c.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }

    // Keyboard input (window-level so any focus state delivers to the app).
    {
        let app_c = app.clone();
        let area_c = area.clone();
        window.connect_key_press_event(move |_win, ev| {
            let hw = ev.hardware_keycode();
            let code = if hw >= 8 { hw - 8 } else { hw };
            let state = ev.state();
            let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let alt = state.contains(gtk::gdk::ModifierType::MOD1_MASK);
            let mut a = app_c.borrow_mut();
            a.gtk_key(code, shift, ctrl, alt, 1);
            drop(a);
            let _ = area_c.queue_draw();
            glib::Propagation::Proceed
        });
    }
    {
        let app_c = app.clone();
        window.connect_key_release_event(move |_win, ev| {
            let hw = ev.hardware_keycode();
            let code = if hw >= 8 { hw - 8 } else { hw };
            let state = ev.state();
            let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let alt = state.contains(gtk::gdk::ModifierType::MOD1_MASK);
            let mut a = app_c.borrow_mut();
            a.gtk_key(code, shift, ctrl, alt, 0);
            glib::Propagation::Proceed
        });
    }
    {
        // Closing the window with the window manager: Setup and Installer stay
        // alive hidden so rigel-setup / rigel-install can reopen them.
        let app_c = app.clone();
        let close_id = spec.app_id;
        window.connect_delete_event(move |win, _| {
            match mode {
                SoloMode::Setup => {
                    app_c.borrow_mut().setup.dismiss();
                    // Keep the toplevel mapped and minimise it through
                    // wlr-foreign-toplevel so reopening can focus it again.
                    if !crate::activate::minimize_app(close_id) {
                        win.hide();
                    }
                }
                SoloMode::Install => {
                    let mut a = app_c.borrow_mut();
                    a.installer.close();
                    drop(a);
                    if !crate::activate::minimize_app(close_id) {
                        win.hide();
                    }
                }
                SoloMode::App(_) => {
                    app_c.borrow_mut().quit = true;
                    gtk::main_quit();
                }
            }
            // The close was handled here (minimised/hidden or quit): stop the
            // signal so GTK does not destroy the Setup/Installer window.
            glib::Propagation::Stop
        });
    }

    let visible = Rc::new(Cell::new(false));
    {
        let mut a = app.borrow_mut();
        let should_show = match mode {
            SoloMode::Setup => a.setup.open,
            SoloMode::Install => a.installer.open,
            _ => true,
        };
        if should_show {
            window.show_all();
            area.grab_focus();
            visible.set(true);
        }
    }
    {
        let st = app.clone();
        let a = st.borrow();
        visible.set(match mode {
            SoloMode::Setup => a.setup.open,
            SoloMode::Install => a.installer.open,
            _ => true,
        });
    }

    // Settings starts its Wi-Fi scan only after the window is mapped, so a
    // slow scan never delays the window appearing. This explicit open is the
    // action that starts Wi-Fi scanning; the session still boots NET OFF.
    if kind == Some(Kind::Settings) {
        let app_c = app.clone();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            app_c.borrow_mut().open_kind(Kind::Settings);
            glib::ControlFlow::Break
        });
    }

    let cfg = common::ensure_config_dir();
    let req_reopen = match kind {
        Some(Kind::Terminal) => Some(cfg.join("terminal-reopen")),
        Some(Kind::Files) => Some(cfg.join("files-reopen")),
        Some(Kind::Edit) => Some(cfg.join("edit-reopen")),
        Some(Kind::Settings) => Some(cfg.join("settings-reopen")),
        _ => None,
    };
    let confirm_file = match kind {
        Some(Kind::Terminal) => Some(cfg.join("terminal-confirm")),
        Some(Kind::Files) => Some(cfg.join("files-confirm")),
        Some(Kind::Edit) => Some(cfg.join("edit-confirm")),
        Some(Kind::Settings) => Some(cfg.join("settings-confirm")),
        _ => None,
    };
    let edit_open = cfg.join("edit-open");

    // Periodic tick: shell output, helper logs, network/store, window state.
    {
        let app_c = app.clone();
        let window_c = window.clone();
        let area_c = area.clone();
        let visible_c = visible.clone();
        let req_reopen_c = req_reopen.clone();
        let confirm_c = confirm_file;
        let edit_open_c = edit_open.clone();
        let self_id = spec.app_id;
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let mut advanced = false;
            let mut show = false;
            let mut hide = false;
            let mut focus = false;
            let mut quit = false;
            let mut iconify = false;
            let mut launch_install = false;
            let mut load_file: Option<PathBuf> = None;
            {
                let mut a = app_c.borrow_mut();
                if a.terminal.pump() {
                    advanced = true;
                }
                if a.poll_hooks() {
                    advanced = true;
                }
                if a.quit {
                    a.quit = false;
                    quit = true;
                }
                if a.minimize_request {
                    a.minimize_request = false;
                    iconify = true;
                }
                if a.focus_request {
                    a.focus_request = false;
                    focus = true;
                }
                if a.launch_install {
                    a.launch_install = false;
                    launch_install = true;
                }
                match mode {
                    SoloMode::Setup => {
                        let open = a.setup.open;
                        if open && !visible_c.get() {
                            show = true;
                        } else if !open && visible_c.get() {
                            hide = true; // minimise the mapped wizard window
                        }
                        if open && focus {
                            show = true;
                        }
                    }
                    SoloMode::Install => {
                        let open = a.installer.open;
                        if open && !visible_c.get() {
                            show = true;
                        } else if !open && visible_c.get() {
                            hide = true; // minimise the mapped installer window
                        }
                        if open && focus {
                            show = true;
                        }
                    }
                    _ => {}
                }
                if let Some(req) = req_reopen_c.as_ref() {
                    if req.exists() {
                        let _ = fs::remove_file(req);
                        if let Some(cfm) = confirm_c.as_ref() {
                            let _ = fs::write(cfm, "focused\n");
                        }
                        if kind == Some(Kind::Settings) {
                            a.open_kind(Kind::Settings);
                        }
                        focus = true;
                        advanced = true;
                    }
                }
                if kind == Some(Kind::Edit) && edit_open_c.exists() {
                    if let Ok(path) = fs::read_to_string(&edit_open_c) {
                        let path = path.trim().to_string();
                        let _ = fs::remove_file(&edit_open_c);
                        if !path.is_empty() {
                            load_file = Some(PathBuf::from(path));
                        }
                        focus = true;
                        advanced = true;
                    }
                }
            }
            if let Some(path) = load_file {
                let mut a = app_c.borrow_mut();
                match a.load_edit_file(&path) {
                    Ok(()) => println!("Rigel Edit: opened {}", path.display()),
                    Err(msg) => println!("Rigel Edit: open failed: {msg}"),
                }
                advanced = true;
            }
            if iconify {
                if !crate::activate::minimize_app(self_id) {
                    window_c.iconify();
                }
            }
            if focus {
                // Bring the window back if it was minimised, then raise and
                // focus through wlr-foreign-toplevel (present() from this
                // background process has no activation token).
                window_c.deiconify();
                window_c.present();
                crate::activate::focus_later(self_id);
            }
            if hide {
                match mode {
                    SoloMode::Setup | SoloMode::Install => {
                        if !crate::activate::minimize_app(self_id) {
                            window_c.hide();
                        }
                    }
                    _ => window_c.hide(),
                }
                visible_c.set(false);
            }
            if show {
                window_c.show_all();
                window_c.present();
                area_c.grab_focus();
                visible_c.set(true);
                // The window is mapped on a later loop iteration; ask the
                // compositor to focus it once the toplevel exists.
                crate::activate::focus_later(self_id);
            }
            if launch_install {
                common::launch_app("install");
            }
            if quit {
                gtk::main_quit();
            }
            if advanced {
                let _ = area_c.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    gtk::main();
    0
}

#[allow(dead_code)]
fn _keep_title_height() -> i32 {
    TITLE_HEIGHT
}
