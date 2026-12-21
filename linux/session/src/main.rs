//! Rigel display session components.
//!
//!   rigel-shell app --app terminal|files|edit|store|settings|setup|install [--file PATH] [--force]
//!   rigel-shell panel          persistent Windows 11-style taskbar, Start menu, toasts
//!   rigel-shell lock           lock screen (ext-session-lock + PAM)
//!   rigel-shell menu           ask the running panel to toggle the Start menu
//!   rigel-shell notify TEXT    show a toast in the panel
//!   rigel-shell wallpaper OUT.png|OUT.ppm   render the themed wallpaper
//!
//! The Rigel apps themselves reuse the desktop drawing, VT, Store, Setup and
//! Installer code from ../../desktop/src through #[path] modules.

#[path = "../../desktop/src/theme.rs"]
mod theme;
#[path = "../../desktop/src/gfx.rs"]
mod gfx;
#[path = "../../desktop/src/sans_font.rs"]
mod sans_font;
#[path = "../../desktop/src/vt.rs"]
mod vt;
#[path = "../../desktop/src/input.rs"]
mod input;
#[path = "../../desktop/src/pty.rs"]
mod pty;
#[path = "../../desktop/src/store.rs"]
mod store;
#[path = "../../desktop/src/setup.rs"]
mod setup;
#[path = "../../desktop/src/install.rs"]
mod install;
#[path = "../../desktop/src/app.rs"]
mod app;
#[path = "../../desktop/src/laptop.rs"]
mod laptop;

mod activate;
mod appwindow;
mod common;
mod lock;
mod panel;

use std::fs;
use std::os::fd::AsRawFd;
use std::os::raw::c_int;
use std::path::PathBuf;

unsafe extern "C" {
    fn flock(fd: c_int, operation: c_int) -> c_int;
}

const LOCK_EX: c_int = 2;
const LOCK_NB: c_int = 4;

fn usage() {
    println!("Rigel session shell");
    println!("Usage:");
    println!("  rigel-shell panel");
    println!("  rigel-shell activate APP_ID");
    println!("  rigel-shell app --app terminal|files|edit|store|settings|setup|install [--file PATH] [--force]");
    println!("  rigel-shell lock");
    println!("  rigel-shell menu");
    println!("  rigel-shell notify TEXT");
    println!("  rigel-shell wallpaper OUT.png|OUT.ppm");
}

fn main() {
    theme::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("panel") => panel::run_panel(),
        Some("lock") => lock::run_lock(),
        Some("menu") => {
            let cfg = common::ensure_config_dir();
            let path = cfg.join("menu-request");
            let _ = fs::write(&path, "toggle\n");
            0
        }
        Some("notify") => {
            let text = args[1..].join(" ");
            if text.trim().is_empty() {
                eprintln!("rigel-shell notify: needs a message");
                2
            } else {
                common::notify(&text);
                0
            }
        }
        Some("wallpaper") => {
            let Some(out) = args.get(1) else {
                eprintln!("rigel-shell wallpaper: needs an output .png or .ppm path");
                std::process::exit(2);
            };
            let canvas = app::wallpaper_backdrop(1280, 800);
            let path = std::path::Path::new(out);
            let result = if out.to_ascii_lowercase().ends_with(".ppm") {
                gfx::write_ppm(path, &canvas)
            } else {
                gfx::write_png(path, &canvas)
            };
            match result {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("rigel-shell wallpaper: {err}");
                    1
                }
            }
        }
        Some("app") => run_app_command(&args[1..]),
        Some("activate") => {
            let Some(id) = args.get(1) else {
                eprintln!("rigel-shell activate: needs a Wayland app_id");
                std::process::exit(2);
            };
            if activate::activate_app(id) { 0 } else { 1 }
        }
        Some("--help") | Some("-h") | None => {
            usage();
            0
        }
        Some(other) => {
            eprintln!("rigel-shell: unknown command '{other}' (try --help)");
            2
        }
    };
    std::process::exit(code);
}

fn run_app_command(args: &[String]) -> i32 {
    let mut app_name: Option<String> = None;
    let mut file: Option<PathBuf> = None;
    let mut force = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--app" => {
                i += 1;
                if i < args.len() {
                    app_name = Some(args[i].clone());
                }
            }
            "--file" => {
                i += 1;
                if i < args.len() {
                    file = Some(PathBuf::from(&args[i]));
                }
            }
            "--force" => force = true,
            other => {
                eprintln!("rigel-shell app: unknown option '{other}'");
                return 2;
            }
        }
        i += 1;
    }
    let Some(name) = app_name else {
        eprintln!("rigel-shell app: --app NAME is required");
        return 2;
    };
    let Some(spec) = appwindow::spec_for(&name) else {
        eprintln!("rigel-shell app: unknown app '{name}'");
        return 2;
    };

    // One real window per app: a second launch asks the running window to
    // show and focus instead of opening a duplicate.
    let runtime = common::runtime_dir();
    let lock_path = runtime.join(format!("rigel-app-{name}.lock"));
    let lock_file = match fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
    {
        Ok(f) => f,
        Err(err) => {
            eprintln!("rigel-shell app: cannot open lock {}: {err}", lock_path.display());
            return 1;
        }
    };
    let got_lock = unsafe { flock(lock_file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0;
    if !got_lock {
        let cfg = common::ensure_config_dir();
        match name.as_str() {
            "store" => {
                let _ = fs::write(cfg.join("store-reopen"), "open\n");
            }
            "setup" => {
                let _ = fs::write(cfg.join("reopen"), "open\n");
            }
            "install" => {
                let _ = fs::write(cfg.join("install-open"), "open\n");
            }
            "edit" => {
                if let Some(path) = file.as_ref() {
                    let _ = fs::write(cfg.join("edit-open"), path.to_string_lossy().as_bytes());
                } else {
                    let _ = fs::write(cfg.join("edit-reopen"), "open\n");
                }
            }
            _ => {
                let _ = fs::write(cfg.join(format!("{name}-reopen")), "open\n");
            }
        }
        // Focus and raise the running window through wlr-foreign-toplevel
        // (present() from a background process has no activation serial).
        let app_id = spec.app_id.to_string();
        let _ = activate::activate_app(&app_id);
        return 0;
    }
    let code = appwindow::run_app(spec, file, force);
    drop(lock_file);
    code
}
