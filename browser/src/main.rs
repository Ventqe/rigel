//! Rigel Browser entry point.
//!
//! Rigel Browser is a small private browser for Rigel. The working engine is
//! WebKitGTK 4.1 behind GTK 3. The Servo backend is kept behind the
//! `servo-backend` feature flag and is blocked for now (see docs/ROUND-BROWSER.md).
//!
//! Usage:
//!   rigel-browser [URL]            open the start page, or URL/search when given
//!   rigel-browser --url URL        open URL (or search words)
//!   rigel-browser --home           open the local start page
//!   rigel-browser --data-dir DIR   use DIR for history.tsv and bookmarks.tsv
//!   rigel-browser --net-status     print NET ON / NET IDLE / NET OFF and exit
//!   rigel-browser --version
//!   rigel-browser --help

mod net;
mod storage;
mod tracker;
mod url;

#[cfg(feature = "webkit-backend")]
mod app;

#[cfg(not(feature = "webkit-backend"))]
compile_error!("Rigel Browser needs the default `webkit-backend` feature (see docs/ROUND-BROWSER.md).");

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn version_line() -> String {
    format!("Rigel Browser {VERSION} (WebKitGTK 4.1 engine; Servo backend planned)")
}

fn help_text() -> String {
    format!(
        "{}\n\
         \n\
         Usage:\n  \
           rigel-browser [URL]            open the start page, or URL/search when given\n  \
           rigel-browser --url URL        open URL (or search words)\n  \
           rigel-browser --home           open the local start page\n  \
           rigel-browser --data-dir DIR   use DIR for history.tsv and bookmarks.tsv\n  \
           rigel-browser --net-status     print NET ON / NET IDLE / NET OFF and exit\n  \
           rigel-browser --software-render  force software WebKit rendering (no DMA-BUF)\n  \
           rigel-browser --version\n  \
           rigel-browser --help\n\
         \n\
         Privacy: no telemetry, no accounts, no network request until you open a page.\n\
         Network stays off in Rigel until you run `rigel-net on`.\n",
        version_line()
    )
}

fn no_display_message() -> &'static str {
    "rigel-browser: no display server found (DISPLAY and WAYLAND_DISPLAY are not set).\n\
     Rigel Browser opens a GTK window, so it needs a Wayland or X11 session.\n\
     The Rigel desktop session provides one (start it with `rigel-session` or log in\n\
     on tty1); launch `rigel-browser` from the menu, the top bar or the Terminal there.\n\
     Headless fallback for tests:\n\
       xvfb-run -s \"-screen 0 1280x800x24\" rigel-browser --url https://example.com\n\
     Firefox is the fallback browser for sites that Rigel Browser cannot render.\n"
}

fn has_display() -> bool {
    let non_empty = |key: &str| std::env::var_os(key).map(|value| !value.is_empty()).unwrap_or(false);
    non_empty("DISPLAY") || non_empty("WAYLAND_DISPLAY")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut start_url: Option<String> = None;
    let mut data_dir: Option<std::path::PathBuf> = None;
    let mut net_status = false;
    let mut software_render = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-V" => {
                println!("{}", version_line());
                return;
            }
            "--help" | "-h" => {
                print!("{}", help_text());
                return;
            }
            "--net-status" => net_status = true,
            "--software-render" => software_render = true,
            "--home" => start_url = None,
            "--url" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("rigel-browser: --url needs an address or search words");
                    std::process::exit(2);
                }
                start_url = Some(args[i].clone());
            }
            "--data-dir" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("rigel-browser: --data-dir needs a directory");
                    std::process::exit(2);
                }
                data_dir = Some(std::path::PathBuf::from(&args[i]));
            }
            other if other.starts_with('-') => {
                eprintln!("rigel-browser: unknown option '{other}' (try --help)");
                std::process::exit(2);
            }
            positional => {
                if start_url.is_none() {
                    start_url = Some(positional.to_string());
                }
            }
        }
        i += 1;
    }

    if net_status {
        println!("{}", net::network_state().label());
        return;
    }

    if !has_display() {
        eprint!("{}", no_display_message());
        std::process::exit(3);
    }

    let options = app::Options {
        start_url,
        data_dir: data_dir.unwrap_or_else(storage::Store::default_dir),
        software_render,
    };
    std::process::exit(app::run(options));
}
