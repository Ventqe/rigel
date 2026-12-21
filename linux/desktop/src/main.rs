//! Rigel desktop entry point. The version string comes from /etc/os-release.
//!
//! Modes:
//!   rigel-desktop                 framebuffer desktop (Terminal, Files, Edit)
//!   rigel-desktop --selftest      non-interactive terminal/Files/Edit checks
//!   rigel-desktop --render-test F render the UI into a PPM file (no fb needed)
//!   rigel-desktop --render-store F render the Store window into a PPM file
//!   rigel-desktop --store-cli ...  run the rigel-store command line

mod app;
mod gfx;
mod sans_font;
mod input;
mod install;
mod laptop;
mod pty;
mod setup;
mod store;
mod theme;
mod vt;

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_ulong};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use app::{App, EditBuffer, Kind, log_line, version};
use gfx::{Canvas, Framebuffer, Rect, find_framebuffer, write_ppm};
use input::DeviceKind;
use pty::PtyShell;

const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;
const O_NONBLOCK: c_int = 0x800;

unsafe extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn signal(sig: c_int, handler: usize) -> usize;
}

fn main() {
    theme::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--store-cli") {
        std::process::exit(store::run_store_cli(&args[1..]));
    }
    let mut selftest = false;
    let mut render_path: Option<PathBuf> = None;
    let mut render_wallpaper_path: Option<PathBuf> = None;
    let mut render_setup_path: Option<PathBuf> = None;
    let mut render_store_path: Option<PathBuf> = None;
    let mut store_query = String::new();
    let mut store_category = String::new();
    let mut store_detail = false;
    let mut setup_preview = "welcome".to_string();
    let mut render_install_path: Option<PathBuf> = None;
    let mut install_preview = "disk".to_string();
    let mut fb_path: Option<String> = None;
    let mut serial_input = false;
    let mut force_setup = false;
    let mut force_install = false;
    let mut size = (1280usize, 720usize);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--selftest" => selftest = true,
            "--render-test" => {
                i += 1;
                if i < args.len() {
                    render_path = Some(PathBuf::from(&args[i]));
                } else {
                    eprintln!("rigel-desktop: --render-test needs an output PPM path");
                    std::process::exit(2);
                }
            }
            "--render-wallpaper" => {
                i += 1;
                if i < args.len() {
                    render_wallpaper_path = Some(PathBuf::from(&args[i]));
                } else {
                    eprintln!("rigel-desktop: --render-wallpaper needs an output PPM path");
                    std::process::exit(2);
                }
            }
            "--render-setup" => {
                i += 1;
                if i < args.len() {
                    render_setup_path = Some(PathBuf::from(&args[i]));
                } else {
                    eprintln!("rigel-desktop: --render-setup needs an output PPM path");
                    std::process::exit(2);
                }
            }
            "--setup-preview" => {
                i += 1;
                if i < args.len() {
                    setup_preview = args[i].clone();
                }
            }
            "--render-store" => {
                i += 1;
                if i < args.len() {
                    render_store_path = Some(PathBuf::from(&args[i]));
                } else {
                    eprintln!("rigel-desktop: --render-store needs an output PPM path");
                    std::process::exit(2);
                }
            }
            "--store-query" => {
                i += 1;
                if i < args.len() {
                    store_query = args[i].clone();
                }
            }
            "--store-category" => {
                i += 1;
                if i < args.len() {
                    store_category = args[i].clone();
                }
            }
            "--store-detail" => store_detail = true,
            "--fb" => {
                i += 1;
                if i < args.len() {
                    fb_path = Some(args[i].clone());
                }
            }
            "--serial-input" => serial_input = true,
            "--setup" => force_setup = true,
            "--install" => force_install = true,
            "--render-install" => {
                i += 1;
                if i < args.len() {
                    render_install_path = Some(PathBuf::from(&args[i]));
                } else {
                    eprintln!("rigel-desktop: --render-install needs an output PPM path");
                    std::process::exit(2);
                }
            }
            "--install-preview" => {
                i += 1;
                if i < args.len() {
                    install_preview = args[i].clone();
                } else {
                    eprintln!("rigel-desktop: --install-preview needs a step name");
                    std::process::exit(2);
                }
            }
            "--size" => {
                i += 1;
                if i < args.len() {
                    if let Some((w, h)) = args[i].split_once('x') {
                        if let (Ok(w), Ok(h)) = (w.parse::<usize>(), h.parse::<usize>()) {
                            size = (w, h);
                        }
                    }
                }
            }
            "--version" => {
                println!("Rigel desktop {}", version());
                return;
            }
            "--help" | "-h" => {
                println!("Rigel desktop {}", version());
                println!("Usage: rigel-desktop [--fb PATH] [--serial-input] [--setup] [--install]");
                println!("       rigel-desktop --selftest");
                println!("       rigel-desktop --render-test OUT.ppm [--size WxH]");
                println!("       rigel-desktop --render-setup OUT.ppm [--setup-preview STEP] [--size WxH]");
                println!("       rigel-desktop --render-install OUT.ppm [--install-preview STEP] [--size WxH]");
                println!("       rigel-desktop --render-store OUT.ppm [--store-query TEXT] [--store-category NAME] [--store-detail] [--size WxH]");
                println!("       rigel-store [list|search|info|installed|install|remove] ...");
                return;
            }
            other => {
                eprintln!("rigel-desktop: unknown option '{other}' (try --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    if selftest {
        let code = run_selftest();
        std::process::exit(code);
    }
    if let Some(path) = render_path {
        let code = run_render_test(&path, size.0, size.1);
        std::process::exit(code);
    }
    if let Some(path) = render_wallpaper_path {
        let canvas = app::wallpaper_backdrop(size.0, size.1);
        let code = match write_ppm(&path, &canvas) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("Rigel desktop render-wallpaper failed: {err}");
                1
            }
        };
        std::process::exit(code);
    }
    if let Some(path) = render_setup_path {
        let code = run_render_setup(&path, size.0, size.1, &setup_preview);
        std::process::exit(code);
    }
    if let Some(path) = render_install_path {
        let code = run_render_install(&path, size.0, size.1, &install_preview);
        std::process::exit(code);
    }
    if let Some(path) = render_store_path {
        let code = run_render_store(
            &path,
            size.0,
            size.1,
            &store_query,
            &store_category,
            store_detail,
        );
        std::process::exit(code);
    }
    let code = run_desktop(
        fb_path.as_deref(),
        serial_input,
        force_setup,
        force_install,
    );
    std::process::exit(code);
}

fn run_render_test(path: &Path, width: usize, height: usize) -> i32 {
    let mut app = App::new_render(width as i32, height as i32);
    let canvas = app.draw();
    if let Err(err) = write_ppm(path, &canvas) {
        eprintln!("Rigel desktop render-test failed: {err}");
        return 1;
    }
    log_line(&format!(
        "Rigel desktop render-test saved {} ({}x{})",
        path.display(),
        canvas.width,
        canvas.height
    ));
    0
}

fn run_render_setup(path: &Path, width: usize, height: usize, step: &str) -> i32 {
    let mut app = App::new_render(width as i32, height as i32);
    app.setup.preview(step);
    let canvas = app.draw();
    if let Err(err) = write_ppm(path, &canvas) {
        eprintln!("Rigel desktop render-setup failed: {err}");
        return 1;
    }
    log_line(&format!(
        "Rigel desktop render-setup saved {} ({}x{}, step {})",
        path.display(),
        canvas.width,
        canvas.height,
        step
    ));
    0
}

fn run_render_install(path: &Path, width: usize, height: usize, step: &str) -> i32 {
    let mut app = App::new_render(width as i32, height as i32);
    app.installer.preview(step);
    let canvas = app.draw();
    if let Err(err) = write_ppm(path, &canvas) {
        eprintln!("Rigel desktop render-install failed: {err}");
        return 1;
    }
    log_line(&format!(
        "Rigel desktop render-install saved {} ({}x{}, step {})",
        path.display(),
        canvas.width,
        canvas.height,
        step
    ));
    0
}

fn run_render_store(
    path: &Path,
    width: usize,
    height: usize,
    query: &str,
    category: &str,
    detail: bool,
) -> i32 {
    let mut app = App::new_render(width as i32, height as i32);
    app.store.preview(query, category, detail);
    app.open_kind(Kind::Store);
    let canvas = app.draw();
    if let Err(err) = write_ppm(path, &canvas) {
        eprintln!("Rigel desktop render-store failed: {err}");
        return 1;
    }
    log_line(&format!(
        "Rigel desktop render-store saved {} ({}x{})",
        path.display(),
        canvas.width,
        canvas.height
    ));
    0
}

fn run_desktop(fb_arg: Option<&str>, serial_input: bool, force_setup: bool, force_install: bool) -> i32 {
    // The desktop is the foreground program on tty1, and Linux also delivers
    // tty job-control signals from the keyboard. Ignore them so Ctrl+C,
    // Ctrl+\ and Ctrl+Z typed in Rigel Terminal reach the pty program instead
    // of stopping or killing the desktop itself. SIGHUP is not ignored, so
    // restarting getty@tty1 still closes the old desktop cleanly.
    unsafe {
        const SIG_IGN: usize = 1;
        signal(2, SIG_IGN); // SIGINT
        signal(3, SIG_IGN); // SIGQUIT
        signal(20, SIG_IGN); // SIGTSTP
        signal(21, SIG_IGN); // SIGTTIN
        signal(22, SIG_IGN); // SIGTTOU
    }
    let Some(fb_path) = find_framebuffer(fb_arg) else {
        log_line("Rigel desktop: no framebuffer found (/dev/fb0). Starting serial shell fallback.");
        return run_serial_shell_fallback();
    };
    let mut fb = match Framebuffer::open(&fb_path) {
        Ok(fb) => fb,
        Err(err) => {
            log_line(&format!("Rigel desktop: cannot open framebuffer {fb_path}: {err}. Starting serial shell fallback."));
            return run_serial_shell_fallback();
        }
    };
    let width = fb.width as i32;
    let height = fb.height as i32;
    let mut app = App::new_live(width, height, true);
    app.init_setup(force_setup);
    if force_install {
        app.open_installer();
    }
    app.start_terminal();
    let has_kb = app.input.as_ref().map(|i| i.has_keyboard).unwrap_or(false);
    let has_mouse = app.input.as_ref().map(|i| i.has_mouse).unwrap_or(false);
    log_line(&format!(
        "Rigel desktop: input keyboard={} mouse={}",
        if has_kb { "evdev" } else { "none" },
        if has_mouse { "evdev" } else { "none" }
    ));
    if serial_input || !has_kb {
        // Serial console fallback keyboard: non-blocking reads from stdin.
        unsafe {
            let flags = fcntl(0, F_GETFL, 0);
            if flags >= 0 {
                fcntl(0, F_SETFL, flags | O_NONBLOCK);
            }
        }
    }
    let use_serial = serial_input || !has_kb;
    let mut canvas = app.draw();
    fb.copy_from(&canvas);
    log_line(&format!(
        "Rigel desktop ready on {fb_path} {width}x{height}"
    ));
    let mut last_clock = app.uptime_secs();
    let mut stdin = std::io::stdin();
    let mut stdin_buf = [0u8; 64];
    loop {
        if app.quit {
            log_line("Rigel desktop: exit requested");
            return 0;
        }
        // Keyboard, mouse, touchpad and lid-switch evdev events.
        let events = app.input.as_mut().map(|i| i.poll_events()).unwrap_or_default();
        app.sync_input_state();
        for (kind, event) in events {
            match kind {
                DeviceKind::Mouse => app.handle_pointer_event(&event),
                DeviceKind::Touchpad => app.handle_touchpad_event(&event),
                DeviceKind::Keyboard => {
                    if event.kind == 1 {
                        app.handle_key_event(event.code, event.value);
                    }
                }
                DeviceKind::Switch => {
                    if event.kind == 5 {
                        app.handle_switch_event(event.code, event.value);
                    }
                }
            }
        }
        // Serial fallback input.
        if use_serial {
            match stdin.read(&mut stdin_buf) {
                Ok(n) if n > 0 => {
                    let bytes = stdin_buf[..n].to_vec();
                    app.handle_serial_bytes(&bytes);
                }
                _ => {}
            }
        }
        // Shell output.
        if app.terminal.pump() {
            app.dirty = true;
        }
        // Setup wizard logs/reopen, network badge refresh, Terminal test dump.
        if app.poll_hooks() {
            app.dirty = true;
        }
        // Clock tick.
        let secs = app.uptime_secs();
        if secs != last_clock {
            last_clock = secs;
            app.dirty = true;
        }
        if app.dirty {
            canvas = app.draw();
            fb.copy_from(&canvas);
            app.dirty = false;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn run_serial_shell_fallback() -> i32 {
    // If there is no framebuffer, a logged-in serial or console shell is the
    // fallback. If stdin is not a terminal, print a clear message and fail.
    let program = pty::shell_program();
    let status = std::process::Command::new(program).arg("-l").status();
    match status {
        Ok(s) => s.code().unwrap_or(0),
        Err(err) => {
            log_line(&format!("Rigel desktop: could not start {program} fallback: {err}"));
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Self-test mode
// ---------------------------------------------------------------------------

fn strip_ansi(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if let Some('[') = chars.peek() {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() || c == '~' {
                        break;
                    }
                }
            } else {
                let _ = chars.next();
            }
        } else if ch == '\r' {
        } else {
            out.push(ch);
        }
    }
    out
}

fn read_until_marker(shell: &mut PtyShell, marker: &str, timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let mut collected: Vec<u8> = Vec::new();
    loop {
        let chunk = shell.read_available();
        if !chunk.is_empty() {
            collected.extend_from_slice(&chunk);
            let cleaned = strip_ansi(&collected);
            if let Some(pos) = cleaned.find(marker) {
                return Ok(cleaned[..pos].to_string());
            }
        }
        if Instant::now() > deadline {
            return Err(format!(
                "timed out waiting for {marker}; output so far: {}",
                strip_ansi(&collected)
            ));
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn shell_command(shell: &mut PtyShell, command: &str, timeout: Duration) -> Result<String, String> {
    let marker = "__RIGEL_DONE_9f3a__";
    let line = format!("{}\nprintf '__RIGEL_%s__\\n' DONE_9f3a\n", command);
    shell.write_bytes(line.as_bytes());
    read_until_marker(shell, marker, timeout)
}

fn run_selftest() -> i32 {
    use app::Files;

    let verbose = |text: &str| {
        log_line(text);
    };
    verbose(&format!("Rigel desktop {} selftest: start", version()));

    // System facts (host or guest).
    let uname = std::process::Command::new("uname").arg("-a").output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    log_line(&format!("Rigel selftest: uname: {uname}"));
    log_line(&format!("Rigel selftest: hostname: {}", hostname.trim()));
    log_line(&format!("Rigel selftest: cmdline: {}", cmdline.trim()));
    if uname.is_empty() {
        log_line("RIGEL_LINUX_SELFTEST_FAIL: uname returned nothing");
        return 1;
    }

    // Real pty shell checks.
    let mut shell = match PtyShell::spawn(120, 30) {
        Ok(s) => s,
        Err(err) => {
            log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: cannot spawn pty shell: {err}"));
            return 1;
        }
    };
    // Turn off terminal echo so command output is easy to inspect, and wait
    // for the shell prompt/ready marker.
    shell.write_bytes(b"stty -echo 2>/dev/null; printf '__RIGEL_%s__\\n' READY\n");
    if let Err(err) = read_until_marker(&mut shell, "__RIGEL_READY__", Duration::from_secs(10)) {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: pty shell did not start: {err}"));
        return 1;
    }
    verbose("Rigel selftest: pty shell started");

    let checks: [(&str, &str, &str); 5] = [
        ("uname", "uname -a", "Linux"),
        ("os-release", "cat /etc/os-release", ""),
        ("printf", "printf 'rigel-pty-ok\\n'", "rigel-pty-ok"),
        ("pipe", "echo pipe-test | tr a-z A-Z", "PIPE-TEST"),
        (
            "redirect",
            "echo redirect > /tmp/rigel-selftest.txt && cat /tmp/rigel-selftest.txt",
            "redirect",
        ),
    ];
    let require_rigel = Path::new("/etc/rigel-release").exists()
        || std::env::var("RIGEL_REQUIRE_DISTRO").ok().as_deref() == Some("1")
        || hostname.trim() == "rigel"
        || app::is_rigel_distro();
    for (name, command, expected) in checks {
        match shell_command(&mut shell, command, Duration::from_secs(10)) {
            Ok(output) => {
                let cleaned = output.trim();
                let one_line: Vec<&str> = cleaned.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
                log_line(&format!("Rigel selftest: {name}: {}", one_line.join(" | ")));
                if name == "uname" && !cleaned.contains("Linux") {
                    log_line("RIGEL_LINUX_SELFTEST_FAIL: uname output has no Linux");
                    return 1;
                }
                if name == "os-release" {
                    if require_rigel {
                        let value_of = |key: &str| {
                            cleaned
                                .lines()
                                .filter_map(|line| line.trim().split_once('='))
                                .find(|(k, _)| k.trim() == key)
                                .map(|(_, v)| v.trim().trim_matches('"').to_string())
                                .unwrap_or_default()
                        };
                        let os_name = value_of("NAME");
                        let os_version = value_of("VERSION_ID");
                        let os_pretty = value_of("PRETTY_NAME");
                        if os_name != "Rigel"
                            || os_version != version()
                            || !os_pretty.starts_with("Rigel ")
                        {
                            log_line(&format!(
                                "RIGEL_LINUX_SELFTEST_FAIL: /etc/os-release is not Rigel {} (NAME={os_name:?}, VERSION_ID={os_version:?}, PRETTY_NAME={os_pretty:?})",
                                version()
                            ));
                            return 1;
                        }
                    } else {
                        log_line("Rigel selftest: os-release is not Rigel on this host; skipped Rigel branding check");
                    }
                }
                if !expected.is_empty() && !cleaned.contains(expected) {
                    log_line(&format!(
                        "RIGEL_LINUX_SELFTEST_FAIL: {name} output did not contain {expected:?}"
                    ));
                    return 1;
                }
            }
            Err(err) => {
                log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: {name}: {err}"));
                return 1;
            }
        }
    }
    drop(shell);
    verbose("Rigel selftest: pty shell commands ok");

    // Files and Edit real-file round trip.
    let dir = PathBuf::from("/tmp/rigel-selftest-dir");
    let _ = fs::remove_dir_all(&dir);
    if let Err(err) = fs::create_dir_all(&dir) {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: cannot create {}: {err}", dir.display()));
        return 1;
    }
    let path = dir.join("note.txt");
    let mut edit = EditBuffer::from_text(path.clone(), "");
    for ch in "hello rigel".chars() {
        edit.insert_char(ch);
    }
    edit.insert_newline();
    for ch in "second line".chars() {
        edit.insert_char(ch);
    }
    if let Err(err) = edit.save() {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: Edit save: {err}"));
        return 1;
    }
    let saved = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(err) => {
            log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: cannot read saved file: {err}"));
            return 1;
        }
    };
    if saved != "hello rigel\nsecond line" {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: saved text mismatch: {saved:?}"));
        return 1;
    }
    let mut reopened = match EditBuffer::open(&path) {
        Ok(e) => e,
        Err(err) => {
            log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: Edit open: {err}"));
            return 1;
        }
    };
    reopened.move_down();
    reopened.end();
    reopened.insert_char('!');
    if let Err(err) = reopened.save() {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: Edit second save: {err}"));
        return 1;
    }
    let saved2 = fs::read_to_string(&path).unwrap_or_default();
    if saved2 != "hello rigel\nsecond line!" {
        log_line(&format!("RIGEL_LINUX_SELFTEST_FAIL: edited text mismatch: {saved2:?}"));
        return 1;
    }
    let mut files = Files::new(dir.clone());
    if files.entries.iter().all(|e| e.name != "note.txt") {
        log_line("RIGEL_LINUX_SELFTEST_FAIL: Files did not list note.txt");
        return 1;
    }
    log_line("Rigel selftest: Files and Edit save/read round trip ok");

    // Renderer sanity: draw the full UI at 1280x720 into memory with the
    // default Windows 11 theme, then with the old Monochrome preset.
    crate::theme::set(crate::theme::Theme::default());
    let mut app = App::new_render(1280, 720);
    let canvas = app.draw();
    let distinct = canvas.pixels.iter().collect::<std::collections::HashSet<_>>().len();
    if distinct < 32 {
        log_line("RIGEL_LINUX_SELFTEST_FAIL: renderer produced too few colours");
        return 1;
    }
    let count_kind = |canvas: &Canvas| -> (usize, usize, usize, usize) {
        // (bright text pixels, dark surface pixels, accent-blue pixels, chromatic pixels)
        let mut bright = 0;
        let mut dark = 0;
        let mut accent = 0;
        let mut chromatic = 0;
        for p in &canvas.pixels {
            let r = (*p >> 16) & 0xff;
            let g = (*p >> 8) & 0xff;
            let b = *p & 0xff;
            let spread = r.max(g).max(b) - r.min(g).min(b);
            if r >= 200 && g >= 200 && b >= 200 {
                bright += 1;
            }
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            if max <= 100 && max - min <= 14 {
                dark += 1;
            }
            if b > r + 40 && b >= g {
                accent += 1;
            }
            if spread >= 24 {
                chromatic += 1;
            }
        }
        (bright, dark, accent, chromatic)
    };
    let (bright, dark, accent, chromatic) = count_kind(&canvas);
    if bright < 1000 || dark < 50_000 {
        log_line(&format!(
            "RIGEL_LINUX_SELFTEST_FAIL: default desktop is missing light text or dark grey surfaces (bright={bright}, dark={dark})"
        ));
        return 1;
    }
    if accent < 500 || chromatic == 0 {
        log_line(&format!(
            "RIGEL_LINUX_SELFTEST_FAIL: default Windows 11 desktop has no blue accent pixels (accent={accent}, chromatic={chromatic})"
        ));
        return 1;
    }
    log_line(&format!(
        "Rigel selftest: renderer drew {}x{} with {} colours, {bright} light pixels, {dark} dark pixels, {accent} accent pixels (windows11 preset)",
        canvas.width, canvas.height, distinct
    ));

    crate::theme::set(crate::theme::Theme::with_preset("monochrome"));
    let mut mono_app = App::new_render(1280, 720);
    let mono_canvas = mono_app.draw();
    let (_mb, _md, _ma, mono_chromatic) = count_kind(&mono_canvas);
    if mono_chromatic != 0 {
        log_line(&format!(
            "RIGEL_LINUX_SELFTEST_FAIL: monochrome preset drew {mono_chromatic} non-grey pixels"
        ));
        return 1;
    }
    log_line(&format!(
        "Rigel selftest: monochrome preset renderer drew {}x{} with 0 chromatic pixels",
        mono_canvas.width, mono_canvas.height
    ));
    crate::theme::set(crate::theme::Theme::default());

    log_line("RIGEL_LINUX_SELFTEST_PASS");
    0
}

// Keep Canvas and Rect imports used for the renderer sanity check above.
#[allow(dead_code)]
fn _unused(_: Canvas, _: Rect, _: Kind) {}
