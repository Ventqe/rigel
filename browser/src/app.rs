//! GTK3 + WebKitGTK 4.1 browser window for Rigel Browser.
//!
//! Black and white minimalist (Rigel Mono), square corners. The palette and
//! type scale live in one place: `linux/desktop/src/theme.rs`, shared with the
//! desktop. No telemetry, no accounts, no network request until the person
//! opens a page. History and bookmarks live in local plain files (see
//! storage.rs).

#[allow(dead_code)]
#[path = "../../linux/desktop/src/theme.rs"]
mod theme;

use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::gdk;
use gtk::prelude::*;
use gtk::{
    Box as GtkBox, Button, Entry, Label, Orientation, Popover, ScrolledWindow, Stack, Window,
    WindowType,
};
use webkit2gtk::{
    DownloadExt, FindControllerExt, FindOptions, LoadEvent, NavigationPolicyDecision,
    NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType, ResponsePolicyDecision,
    ResponsePolicyDecisionExt, SettingsExt, URIRequestExt, WebContext, WebContextExt, WebView,
    WebViewExt, WebsiteDataManager,
};

use crate::net;
use crate::storage::Store;
use crate::tracker;
use crate::url;

const HOME_HTML: &str = include_str!("home.html");
const OFFLINE_HTML: &str = include_str!("offline.html");

/// Honest, stable user agent: WebKitGTK with a Rigel token at the end.
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15 RigelBrowser/0.1";

fn theme_hex(color: u32) -> String {
    format!("#{color:06x}")
}

/// GTK chrome for Rigel Browser. Every colour, radius and font comes from the
/// shared theme; there are no literal colour values here. Windows 11-like:
/// dark grey surfaces, rounded controls, accent focus and selection.
fn browser_css() -> String {
    let bg = theme_hex(theme::SURFACE());
    let surface = theme_hex(theme::SURFACE());
    let title_bar = theme_hex(theme::TITLE_BAR());
    let panel = theme_hex(theme::PANEL());
    let field = theme_hex(theme::FIELD());
    let hairline = theme_hex(theme::HAIRLINE());
    let hairline_strong = theme_hex(theme::HAIRLINE_STRONG());
    let text = theme_hex(theme::TEXT());
    let muted = theme_hex(theme::MUTED());
    let disabled = theme_hex(theme::DISABLED());
    let ink = theme_hex(theme::INK());
    let accent = theme_hex(theme::ACCENT());
    let hover = theme_hex(theme::HOVER());
    let row_selected = theme_hex(theme::ROW_SELECTED());
    let font = theme::UI_FONT_CSS();
    let radius = theme::RADIUS().clamp(0, 16);
    let br = if radius > 0 { radius.min(8) } else { 0 };
    let tab_r = if radius > 0 { radius.min(10) } else { 0 };
    format!(
        r#"
* {{ text-shadow: none; -gtk-icon-shadow: none; box-shadow: none; outline: none; outline-style: none; outline-width: 0; }}
window, .rb-root {{ background-color: {bg}; color: {text}; font-family: {font}; font-size: 14px; }}
button {{
  background-image: linear-gradient(to bottom, {panel}, {title_bar});
  background-color: {panel};
  color: {text};
  border: 1px solid {hairline};
  border-radius: {br}px;
  padding: 6px 12px;
  min-height: 0;
  min-width: 0;
  box-shadow: none;
  text-shadow: none;
  font-family: {font};
  font-size: 14px;
  font-weight: normal;
}}
button:hover {{ background-image: none; background-color: {hover}; border-color: {hairline_strong}; color: {text}; }}
button:active, button:checked {{ background-image: none; background-color: {accent}; color: {ink}; border-color: {accent}; }}
button:disabled {{ color: {disabled}; border-color: {hairline}; background-image: none; background-color: {surface}; }}
button:focus {{ border-color: {accent}; box-shadow: inset 0 0 0 1px {accent}; outline: none; outline-style: none; outline-width: 0; }}
entry {{
  background-image: none;
  background-color: {field};
  color: {text};
  border: 1px solid {hairline};
  border-radius: {br}px;
  padding: 6px 10px;
  min-height: 0;
  box-shadow: none;
  text-shadow: none;
  caret-color: {text};
  outline: none;
  outline-style: none;
  outline-width: 0;
  font-family: {font};
  font-size: 14px;
}}
entry:focus {{ border-color: {accent}; box-shadow: inset 0 0 0 1px {accent}; outline: none; outline-style: none; outline-width: 0; }}
entry:hover, entry:active {{ border-color: {hairline_strong}; box-shadow: none; outline: none; }}
selection, entry selection {{ background-color: {accent}; color: {ink}; }}

.rb-tabs {{ background-image: linear-gradient(to bottom, {title_bar}, {surface}); background-color: {title_bar}; border-bottom: 1px solid {hairline}; padding: 4px 8px 0 8px; }}
.rb-tab {{
  background-color: transparent;
  border: 1px solid transparent;
  border-bottom: none;
  border-top: 2px solid transparent;
  border-radius: {tab_r}px {tab_r}px 0 0;
  margin: 4px 2px 0 2px;
}}
.rb-tab-active {{ background-color: {surface}; border-color: {hairline}; border-top: 2px solid {accent}; }}
.rb-tab-title {{
  background-color: transparent;
  border: none;
  color: {muted};
  padding: 7px 12px;
  font-weight: normal;
  border-radius: 0;
}}
.rb-tab-title:hover {{ background-color: {hover}; color: {text}; border: none; }}
.rb-tab-title:focus, .rb-tab-close:focus, .rb-tab-new:focus, .rb-menu-item:focus, scrollbar slider:focus {{ border-color: {accent}; box-shadow: inset 0 0 0 1px {accent}; outline: none; outline-style: none; outline-width: 0; }}
.rb-tab-active .rb-tab-title {{ color: {text}; font-weight: bold; }}
.rb-tab-active .rb-tab-title:hover {{ background-color: {hover}; color: {text}; }}
.rb-tab-close {{
  background-color: transparent;
  border: none;
  color: {muted};
  padding: 7px 10px;
  font-weight: normal;
  border-radius: {br}px;
}}
.rb-tab-close:hover {{ color: {ink}; background-color: {accent}; border-color: {accent}; }}
.rb-tab-new {{
  background-image: none;
  background-color: {panel};
  border: 1px solid {hairline};
  color: {text};
  padding: 5px 12px;
  margin: 6px 0 6px 6px;
  font-weight: bold;
  border-radius: {br}px;
}}
.rb-tab-new:hover {{ background-color: {accent}; color: {ink}; border-color: {accent}; }}

.rb-toolbar {{ background-image: linear-gradient(to bottom, {title_bar}, {surface}); background-color: {surface}; padding: 8px 12px; border-bottom: 1px solid {hairline}; }}
.rb-address {{ background-color: {field}; color: {text}; border: 1px solid {hairline}; border-radius: {br}px; padding: 6px 10px; box-shadow: none; caret-color: {text}; outline: none; outline-style: none; outline-width: 0; }}
.rb-address:focus {{ border-color: {accent}; box-shadow: inset 0 0 0 1px {accent}; outline: none; outline-style: none; outline-width: 0; }}
.rb-find {{ background-color: {title_bar}; padding: 8px 12px; border-bottom: 1px solid {hairline}; }}
.rb-status {{ background-color: {field}; color: {muted}; border-top: 1px solid {hairline}; padding: 6px 12px; font-size: 12px; }}

popover, .popover, popover.background {{ background-color: {panel}; border: 1px solid {hairline_strong}; border-radius: {tab_r}px; box-shadow: none; }}
popover > arrow {{ background-color: {panel}; border: 1px solid {hairline_strong}; }}
.rb-menu-item {{
  background-color: transparent;
  border: none;
  border-radius: {br}px;
  margin: 2px 4px;
  padding: 8px 12px;
  color: {text};
  font-weight: normal;
}}
.rb-menu-item:hover {{ background-color: {row_selected}; color: {text}; border-color: {row_selected}; }}
.rb-menu-item:active {{ background-color: {accent}; color: {ink}; }}
.rb-menu-title {{ color: {muted}; padding: 10px 12px; font-size: 12px; }}

scrollbar {{ background-color: {field}; border: none; }}
scrollbar trough {{ background-color: {field}; border: none; }}
scrollbar slider {{
  background-color: {hairline_strong};
  border: none;
  border-radius: {br}px;
  min-width: 8px;
  min-height: 8px;
}}
scrollbar slider:hover {{ background-color: {accent}; }}
tooltip {{ background-color: {panel}; color: {text}; border: 1px solid {hairline_strong}; border-radius: {br}px; }}
"#,
        bg = bg,
        surface = surface,
        title_bar = title_bar,
        panel = panel,
        field = field,
        hairline = hairline,
        hairline_strong = hairline_strong,
        text = text,
        muted = muted,
        disabled = disabled,
        ink = ink,
        accent = accent,
        hover = hover,
        row_selected = row_selected,
        font = font,
        br = br,
        tab_r = tab_r,
    )
}

/// Replace palette tokens in the local pages from the one shared theme file.
fn themed_page(template: &str) -> String {
    let radius = theme::RADIUS().clamp(0, 24);
    template
        .replace("__BG__", &theme_hex(theme::DESKTOP()))
        .replace("__SURFACE__", &theme_hex(theme::SURFACE()))
        .replace("__TITLE_BAR__", &theme_hex(theme::TITLE_BAR()))
        .replace("__PANEL__", &theme_hex(theme::PANEL()))
        .replace("__FIELD__", &theme_hex(theme::FIELD()))
        .replace("__HAIRLINE_STRONG__", &theme_hex(theme::HAIRLINE_STRONG()))
        .replace("__HAIRLINE__", &theme_hex(theme::HAIRLINE()))
        .replace("__WHITE__", &theme_hex(theme::WHITE()))
        .replace("__TEXT__", &theme_hex(theme::TEXT()))
        .replace("__MUTED__", &theme_hex(theme::MUTED()))
        .replace("__FAINT__", &theme_hex(theme::FAINT()))
        .replace("__DISABLED__", &theme_hex(theme::DISABLED()))
        .replace("__INK__", &theme_hex(theme::INK()))
        .replace("__ACCENT__", &theme_hex(theme::ACCENT()))
        .replace("__ACCENT_DIM__", &theme_hex(theme::ACCENT_DIM()))
        .replace("__HOVER__", &theme_hex(theme::HOVER()))
        .replace("__ROW_SELECTED__", &theme_hex(theme::ROW_SELECTED()))
        .replace("__ERROR__", &theme_hex(theme::ERROR()))
        .replace("__RADIUS__", &radius.to_string())
        .replace("__FONT__", theme::UI_FONT_CSS())
        .replace("__MONO__", theme::MONO_FONT_CSS())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalKind {
    None,
    Home,
    Offline,
    Error,
}

impl LocalKind {
    fn virtual_url(self) -> &'static str {
        match self {
            LocalKind::None => "",
            LocalKind::Home => "rigel://home",
            LocalKind::Offline => "rigel://offline",
            LocalKind::Error => "rigel://error",
        }
    }
}

fn local_title(kind: LocalKind) -> &'static str {
    match kind {
        LocalKind::Home => "Rigel Browser - Start",
        LocalKind::Offline => "Rigel Browser - Network is off",
        LocalKind::Error => "Rigel Browser - Could not load page",
        LocalKind::None => "",
    }
}

struct Tab {
    webview: WebView,
    container: GtkBox,
    title_button: Button,
    name: String,
    title: String,
    /// Real page URL. Empty for local pages (home, offline, error).
    url: String,
    /// Text kept in the address bar for this tab.
    current_display: String,
    local_kind: LocalKind,
}

struct AppState {
    window: Window,
    stack: Stack,
    tabs_box: GtkBox,
    tabs: Vec<Tab>,
    active: usize,
    entry: Entry,
    back: Button,
    forward: Button,
    bookmark_btn: Button,
    find_bar: GtkBox,
    find_entry: Entry,
    find_label: Label,
    status: Label,
    bookmarks_popover: Popover,
    bookmarks_list: GtkBox,
    history_popover: Popover,
    history_list: GtkBox,
    store: Store,
    context: WebContext,
    blocked_total: u64,
    next_tab_id: u64,
}

pub struct Options {
    pub start_url: Option<String>,
    pub data_dir: PathBuf,
    pub software_render: bool,
}

/// WebKitGTK on Wayland uses DMA-BUF and the GPU renderer when a DRM render
/// node exists and the driver supports it. On a machine without /dev/dri, or
/// when the user passes `--software-render` (or sets
/// RIGEL_BROWSER_SOFTWARE_RENDER=1), fall back to the software path so the
/// browser still opens on virtio-gpu without virgl and in Xvfb tests.
/// Acceleration stays enabled otherwise.
fn configure_rendering(mut software_render: bool) {
    if std::env::var_os("RIGEL_BROWSER_SOFTWARE_RENDER").map(|v| !v.is_empty()).unwrap_or(false) {
        software_render = true;
    }
    let has_dri = std::path::Path::new("/dev/dri").exists();
    if software_render || !has_dri {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
        }
        log("RIGEL_BROWSER_RENDER software=1 (no DMA-BUF GPU path)");
    } else {
        log("RIGEL_BROWSER_RENDER software=0 (GPU DMA-BUF when available)");
    }
}

fn log(msg: &str) {
    println!("{msg}");
    let _ = std::io::stdout().flush();
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect()
}

/// URL for log lines: scheme, host and path only (no query, no fragment), so
/// search words and page parameters do not reach stdout.
fn log_url(url: &str) -> String {
    let cut = url.find(['?', '#']).unwrap_or(url.len());
    url[..cut].to_string()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn add_class<W: IsA<gtk::Widget>>(widget: &W, class: &str) {
    widget.style_context().add_class(class);
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in text.chars().enumerate() {
        if i >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn display_title(title: &str, url: &str) -> String {
    if !title.trim().is_empty() {
        title.trim().to_string()
    } else if !url.is_empty() {
        url.to_string()
    } else {
        "New Tab".to_string()
    }
}

fn window_title(title: &str) -> String {
    if title.contains("Rigel Browser") {
        "Rigel Browser".to_string()
    } else {
        format!("{title} - Rigel Browser")
    }
}

fn error_page(message: &str) -> String {
    let escaped = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let template = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Rigel Browser - Could not load page</title>
<style>
  html, body { margin: 0; padding: 0; height: 100%; background: linear-gradient(160deg, __SURFACE__, __BG__); color: __TEXT__; }
  * { box-sizing: border-box; }
  ::selection { background: __ACCENT__; color: __INK__; }
  body { font-family: __FONT__; font-size: 14px; line-height: 1.6; }
  .wrap { max-width: 820px; margin: 0 auto; padding: 72px 40px 48px 40px; }
  .masthead { display: flex; justify-content: space-between; align-items: baseline; border-bottom: 1px solid __HAIRLINE__; padding-bottom: 16px; margin-bottom: 32px; }
  .mark { color: __ACCENT__; font-size: 13px; letter-spacing: 0.18em; font-weight: 700; }
  .meta { color: __FAINT__; font-size: 12px; letter-spacing: 0.08em; }
  h1 { font-size: 32px; line-height: 1.2; font-weight: 700; margin: 0 0 20px 0; color: __TEXT__; letter-spacing: -0.02em; }
  p { color: __MUTED__; font-size: 14px; line-height: 1.65; margin: 0 0 16px 0; max-width: 66ch; }
  code { background: __FIELD__; color: __TEXT__; padding: 2px 7px; border-radius: 5px; font-family: __MONO__; font-size: 0.92em; }
  .foot { color: __FAINT__; font-size: 12px; border-top: 1px solid __HAIRLINE__; padding-top: 16px; margin-top: 32px; }
  @media (max-width: 640px) {
    .wrap { padding: 40px 24px 32px 24px; }
    h1 { font-size: 32px; }
  }
</style>
</head>
<body>
<div class="wrap">
  <div class="masthead"><div class="mark">RIGEL BROWSER</div><div class="meta">LOCAL PAGE</div></div>
  <h1>Could not load the page</h1>
  <p>The page did not load: <code>__MESSAGE__</code></p>
  <p>Check the address, the network state (<code>rigel-net status</code>) and try Reload.</p>
  <p class="foot">No telemetry. No accounts. Nothing is sent while Rigel networking is off.</p>
</div>
</body>
</html>"#;
    themed_page(template).replace("__MESSAGE__", &escaped)
}

thread_local! {
    static CSS_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

fn load_css() {
    let css = browser_css();
    CSS_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let provider = gtk::CssProvider::new();
            if let Some(screen) = gdk::Screen::default() {
                gtk::StyleContext::add_provider_for_screen(
                    &screen,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            *slot = Some(provider);
        }
        if let Some(provider) = slot.as_ref() {
            if let Err(err) = provider.load_from_data(css.as_bytes()) {
                eprintln!("rigel-browser: CSS warning: {err}");
            }
        }
    });
}

pub fn run(opts: Options) -> i32 {
    configure_rendering(opts.software_render);
    // Give the Wayland compositor a stable application id (labwc window rules
    // match app_id="rigel-browser"). GDK 3 Wayland takes it from prgname.
    unsafe {
        extern "C" {
            fn g_set_prgname(prgname: *const std::os::raw::c_char);
        }
        let name = b"rigel-browser\0";
        g_set_prgname(name.as_ptr() as *const std::os::raw::c_char);
    }
    if gtk::init().is_err() {
        eprintln!(
            "rigel-browser: could not start GTK. Check DISPLAY or WAYLAND_DISPLAY."
        );
        return 3;
    }
    theme::init();
    load_css();
    // Live ricing: Settings > Appearance writes theme.conf; reload the chrome
    // CSS when it changes (open pages keep their content).
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(500), || {
        if theme::refresh() {
            load_css();
        }
        gtk::glib::ControlFlow::Continue
    });

    let context = WebContext::with_website_data_manager(&WebsiteDataManager::new_ephemeral());

    let window = Window::new(WindowType::Toplevel);
    window.set_title("Rigel Browser");
    window.set_default_size(1280, 800);
    window.set_size_request(900, 560);

    let root = GtkBox::new(Orientation::Vertical, 0);
    add_class(&root, "rb-root");
    window.add(&root);

    // Tab strip.
    let tabs_row = GtkBox::new(Orientation::Horizontal, 0);
    add_class(&tabs_row, "rb-tabs");
    let tabs_box = GtkBox::new(Orientation::Horizontal, 0);
    let new_tab_btn = Button::with_label("+");
    add_class(&new_tab_btn, "rb-tab-new");
    new_tab_btn.set_tooltip_text(Some("New tab (Ctrl+T)"));
    tabs_row.pack_start(&tabs_box, false, false, 0);
    tabs_row.pack_end(&new_tab_btn, false, false, 0);
    root.pack_start(&tabs_row, false, false, 0);

    // Navigation row.
    let nav = GtkBox::new(Orientation::Horizontal, 8);
    add_class(&nav, "rb-toolbar");
    let back = Button::with_label("Back");
    back.set_tooltip_text(Some("Go back"));
    let forward = Button::with_label("Forward");
    forward.set_tooltip_text(Some("Go forward"));
    let reload = Button::with_label("Reload");
    reload.set_tooltip_text(Some("Reload the page (Ctrl+R)"));
    let home = Button::with_label("Home");
    home.set_tooltip_text(Some("Open the local start page"));
    let entry = Entry::new();
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("Type an address or search words"));
    add_class(&entry, "rb-address");
    let go = Button::with_label("Go");
    let bookmark_btn = Button::with_label("Bookmark");
    bookmark_btn.set_tooltip_text(Some("Save or remove a bookmark for this page"));
    nav.pack_start(&back, false, false, 0);
    nav.pack_start(&forward, false, false, 0);
    nav.pack_start(&reload, false, false, 0);
    nav.pack_start(&home, false, false, 0);
    nav.pack_start(&entry, true, true, 0);
    nav.pack_start(&go, false, false, 0);
    nav.pack_start(&bookmark_btn, false, false, 0);
    root.pack_start(&nav, false, false, 0);

    // Library row: bookmarks, history, clear history, find.
    let library = GtkBox::new(Orientation::Horizontal, 8);
    add_class(&library, "rb-toolbar");
    let bookmarks_btn = Button::with_label("Bookmarks");
    let history_btn = Button::with_label("History");
    let clear_btn = Button::with_label("Clear History");
    clear_btn.set_tooltip_text(Some("Delete all saved history (plain local file)"));
    let find_btn = Button::with_label("Find");
    find_btn.set_tooltip_text(Some("Find text in this page (Ctrl+F)"));
    let privacy_label = Label::new(Some("Ephemeral session - local-only history and bookmarks"));
    privacy_label.style_context().add_class("rb-menu-title");
    privacy_label.set_hexpand(true);
    privacy_label.set_xalign(1.0);
    library.pack_start(&bookmarks_btn, false, false, 0);
    library.pack_start(&history_btn, false, false, 0);
    library.pack_start(&clear_btn, false, false, 0);
    library.pack_start(&privacy_label, true, true, 0);
    library.pack_end(&find_btn, false, false, 0);
    root.pack_start(&library, false, false, 0);

    // Find bar (hidden until Ctrl+F or Find).
    let find_bar = GtkBox::new(Orientation::Horizontal, 8);
    add_class(&find_bar, "rb-find");
    let find_caption = Label::new(Some("Find in page:"));
    let find_entry = Entry::new();
    find_entry.set_placeholder_text(Some("Text to find"));
    find_entry.set_width_chars(28);
    let find_prev = Button::with_label("Previous");
    let find_next = Button::with_label("Next");
    let find_close = Button::with_label("Close");
    let find_label = Label::new(Some(""));
    find_label.set_xalign(0.0);
    find_label.set_hexpand(true);
    find_bar.pack_start(&find_caption, false, false, 0);
    find_bar.pack_start(&find_entry, false, false, 0);
    find_bar.pack_start(&find_prev, false, false, 0);
    find_bar.pack_start(&find_next, false, false, 0);
    find_bar.pack_start(&find_label, true, true, 0);
    find_bar.pack_end(&find_close, false, false, 0);
    find_bar.hide();
    root.pack_start(&find_bar, false, false, 0);

    // Page stack.
    let stack = Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    root.pack_start(&stack, true, true, 0);

    // Status bar.
    let status = Label::new(Some("Rigel Browser ready. Network stays OFF at boot."));
    status.set_xalign(0.0);
    add_class(&status, "rb-status");
    root.pack_end(&status, false, false, 0);

    // Bookmarks popover.
    let bookmarks_popover = Popover::new(None::<&gtk::Widget>);
    bookmarks_popover.set_position(gtk::PositionType::Bottom);
    let bookmarks_list = GtkBox::new(Orientation::Vertical, 0);
    let bookmarks_scroll = ScrolledWindow::builder()
        .min_content_width(460)
        .min_content_height(300)
        .build();
    bookmarks_scroll.add(&bookmarks_list);
    bookmarks_popover.add(&bookmarks_scroll);

    // History popover.
    let history_popover = Popover::new(None::<&gtk::Widget>);
    history_popover.set_position(gtk::PositionType::Bottom);
    let history_list = GtkBox::new(Orientation::Vertical, 0);
    let history_scroll = ScrolledWindow::builder()
        .min_content_width(460)
        .min_content_height(300)
        .build();
    history_scroll.add(&history_list);
    history_popover.add(&history_scroll);

    let store = Store::new(opts.data_dir);

    let st = Rc::new(RefCell::new(AppState {
        window: window.clone(),
        stack: stack.clone(),
        tabs_box: tabs_box.clone(),
        tabs: Vec::new(),
        active: 0,
        entry: entry.clone(),
        back: back.clone(),
        forward: forward.clone(),
        bookmark_btn: bookmark_btn.clone(),
        find_bar: find_bar.clone(),
        find_entry: find_entry.clone(),
        find_label: find_label.clone(),
        status: status.clone(),
        bookmarks_popover: bookmarks_popover.clone(),
        bookmarks_list: bookmarks_list.clone(),
        history_popover: history_popover.clone(),
        history_list: history_list.clone(),
        store,
        context: context.clone(),
        blocked_total: 0,
        next_tab_id: 0,
    }));

    // Downloads: save to ~/Downloads (or RIGEL_BROWSER_DOWNLOAD_DIR) with a
    // unique name; never overwrite an existing file.
    {
        let st_dl = st.clone();
        WebContextExt::connect_download_started(&context, move |_ctx, download| {
            let dir = download_dir();
            let uri = download
                .request()
                .and_then(|request| request.uri())
                .map(|uri| uri.to_string())
                .unwrap_or_default();
            let st_choose = st_dl.clone();
            let dir_choose = dir.clone();
            let uri_choose = uri.clone();
            download.connect_decide_destination(move |download, suggested| {
                let name = if suggested.trim().is_empty() {
                    filename_from_url(&uri_choose)
                } else {
                    filename_from_url(&format!("https://x/{suggested}"))
                };
                let path = unique_path(&dir_choose, &name);
                let Some(path_text) = path.to_str() else {
                    return false;
                };
                download.set_destination(path_text);
                let path_text = path_text.to_string();
                st_choose
                    .borrow()
                    .status
                    .set_text(&format!("Downloading to {path_text} ..."));
                true
            });
            let st_done = st_dl.clone();
            let fallback = format!("{}/{}", dir.display(), filename_from_url(&uri));
            download.connect_finished(move |download| {
                let done = download
                    .destination()
                    .map(|dest| dest.to_string())
                    .unwrap_or_else(|| fallback.clone());
                st_done
                    .borrow()
                    .status
                    .set_text(&format!("Download finished: {done}"));
                log(&format!("RIGEL_BROWSER_DOWNLOADED path={}", sanitize(&done)));
            });
            let st_fail = st_dl.clone();
            download.connect_failed(move |_download, err| {
                st_fail
                    .borrow()
                    .status
                    .set_text(&format!("Download failed: {}", err.message()));
                log(&format!(
                    "RIGEL_BROWSER_DOWNLOAD_FAILED error={}",
                    sanitize(&err.message())
                ));
            });
        });
    }

    // Navigation buttons.
    {
        let st_back = st.clone();
        back.connect_clicked(move |_| {
            let view = active_view(&st_back.borrow());
            if let Some(view) = view {
                view.go_back();
            }
        });
    }
    {
        let st_fwd = st.clone();
        forward.connect_clicked(move |_| {
            let view = active_view(&st_fwd.borrow());
            if let Some(view) = view {
                view.go_forward();
            }
        });
    }
    {
        let st_reload = st.clone();
        reload.connect_clicked(move |_| reload_active(&st_reload));
    }
    {
        let st_home = st.clone();
        home.connect_clicked(move |_| {
            let index = active_index(&st_home.borrow());
            if let Some(index) = index {
                show_home_in_tab(&st_home, index);
            }
        });
    }
    {
        let st_go = st.clone();
        go.connect_clicked(move |_| {
            let text = st_go.borrow().entry.text().to_string();
            navigate(&st_go, &text);
        });
    }
    {
        let st_entry = st.clone();
        entry.connect_activate(move |entry| {
            let text = entry.text().to_string();
            navigate(&st_entry, &text);
        });
    }
    {
        let st_mark = st.clone();
        bookmark_btn.connect_clicked(move |_| toggle_bookmark(&st_mark));
    }
    {
        let st_clear = st.clone();
        clear_btn.connect_clicked(move |_| {
            let result = { st_clear.borrow().store.clear_history() };
            match result {
                Ok(()) => {
                    let s = st_clear.borrow();
                    s.status.set_text("History cleared. The local history file is empty.");
                    log("RIGEL_BROWSER_HISTORY_CLEARED");
                }
                Err(err) => {
                    st_clear
                        .borrow()
                        .status
                        .set_text(&format!("Could not clear history: {err}"));
                }
            }
            rebuild_history(&st_clear);
        });
    }
    {
        let st_bm = st.clone();
        bookmarks_btn.connect_clicked(move |btn| {
            rebuild_bookmarks(&st_bm);
            let popover = st_bm.borrow().bookmarks_popover.clone();
            if popover.is_visible() {
                popover.popdown();
                return;
            }
            popover.set_relative_to(Some(btn));
            popover.show_all();
            popover.popup();
        });
    }
    {
        let st_hist = st.clone();
        history_btn.connect_clicked(move |btn| {
            rebuild_history(&st_hist);
            let popover = st_hist.borrow().history_popover.clone();
            if popover.is_visible() {
                popover.popdown();
                return;
            }
            popover.set_relative_to(Some(btn));
            popover.show_all();
            popover.popup();
        });
    }
    {
        let st_new = st.clone();
        new_tab_btn.connect_clicked(move |_| {
            open_home_tab(&st_new);
        });
    }
    {
        let st_find = st.clone();
        find_btn.connect_clicked(move |_| show_find_bar(&st_find));
    }
    {
        let st_find = st.clone();
        find_entry.connect_activate(move |entry| {
            let text = entry.text().to_string();
            do_find(&st_find, &text);
        });
    }
    {
        let st_next = st.clone();
        find_next.connect_clicked(move |_| find_step(&st_next, true));
    }
    {
        let st_prev = st.clone();
        find_prev.connect_clicked(move |_| find_step(&st_prev, false));
    }
    {
        let st_close = st.clone();
        find_close.connect_clicked(move |_| close_find(&st_close));
    }

    // Window close and keyboard shortcuts.
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        gtk::glib::Propagation::Stop
    });
    {
        let st_key = st.clone();
        window.connect_key_press_event(move |_, event| {
            let ctrl = event.state().contains(gdk::ModifierType::CONTROL_MASK);
            let keyval = event.keyval();
            if ctrl {
                let ch = keyval.to_unicode().map(|c| c.to_ascii_lowercase());
                match ch {
                    Some('l') => {
                        st_key.borrow().entry.grab_focus();
                        return gtk::glib::Propagation::Stop;
                    }
                    Some('f') => {
                        show_find_bar(&st_key);
                        return gtk::glib::Propagation::Stop;
                    }
                    Some('t') => {
                        open_home_tab(&st_key);
                        return gtk::glib::Propagation::Stop;
                    }
                    Some('w') => {
                        let index = st_key.borrow().active;
                        close_tab(&st_key, index);
                        return gtk::glib::Propagation::Stop;
                    }
                    Some('r') => {
                        reload_active(&st_key);
                        return gtk::glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            if keyval == gdk::keys::constants::Escape {
                let find_open = st_key.borrow().find_bar.is_visible();
                if find_open {
                    close_find(&st_key);
                    return gtk::glib::Propagation::Stop;
                }
            }
            if keyval == gdk::keys::constants::F3 {
                find_step(&st_key, true);
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
    }

    rebuild_bookmarks(&st);
    rebuild_history(&st);

    window.show_all();
    find_bar.hide();
    open_home_tab(&st);
    log("RIGEL_BROWSER_READY engine=webkitgtk-4.1");

    if let Some(start) = opts.start_url {
        navigate(&st, &start);
    }

    gtk::main();
    log("RIGEL_BROWSER_EXIT");
    0
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

fn find_tab(s: &AppState, name: &str) -> Option<usize> {
    s.tabs.iter().position(|tab| tab.name == name)
}

fn active_index(s: &AppState) -> Option<usize> {
    if s.active < s.tabs.len() {
        Some(s.active)
    } else {
        None
    }
}

fn active_view(s: &AppState) -> Option<WebView> {
    active_index(s).map(|index| s.tabs[index].webview.clone())
}

fn open_home_tab(st: &Rc<RefCell<AppState>>) {
    let index = new_tab(st);
    activate_tab(st, index);
    show_home_in_tab(st, index);
}

/// Create a tab with a new WebView and wire all of its signals.
fn new_tab(st: &Rc<RefCell<AppState>>) -> usize {
    let (context, id) = {
        let mut s = st.borrow_mut();
        s.next_tab_id += 1;
        (s.context.clone(), s.next_tab_id)
    };
    let name = format!("tab-{id}");

    let webview = WebView::with_context(&context);
    if let Some(settings) = WebViewExt::settings(&webview) {
        settings.set_user_agent(Some(USER_AGENT));
        settings.set_enable_developer_extras(false);
        settings.set_enable_page_cache(false);
    }

    let container = GtkBox::new(Orientation::Horizontal, 0);
    add_class(&container, "rb-tab");
    let title_button = Button::with_label("New Tab");
    title_button.set_relief(gtk::ReliefStyle::None);
    add_class(&title_button, "rb-tab-title");
    let close_button = Button::with_label("x");
    close_button.set_relief(gtk::ReliefStyle::None);
    close_button.set_tooltip_text(Some("Close tab (Ctrl+W)"));
    add_class(&close_button, "rb-tab-close");
    container.pack_start(&title_button, true, true, 0);
    container.pack_start(&close_button, false, false, 0);

    // Tab buttons: look up the tab by name at click time (indices shift).
    {
        let st_click = st.clone();
        let name_click = name.clone();
        title_button.connect_clicked(move |_| {
            let index = find_tab(&st_click.borrow(), &name_click);
            if let Some(index) = index {
                activate_tab(&st_click, index);
            }
        });
    }
    {
        let st_close = st.clone();
        let name_close = name.clone();
        close_button.connect_clicked(move |_| {
            let index = find_tab(&st_close.borrow(), &name_close);
            if let Some(index) = index {
                close_tab(&st_close, index);
            }
        });
    }

    // Policy decisions: block third-party trackers; never hit the network
    // while Rigel networking is off; block non-web link schemes.
    {
        let st_policy = st.clone();
        let name_policy = name.clone();
        webview.connect_decide_policy(move |view, decision, decision_type| match decision_type {
            PolicyDecisionType::Response => {
                if let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>() {
                    if let Some(request) = response.request() {
                        if let Some(uri) = request.uri() {
                            let uri = uri.to_string();
                            let top = view.uri().map(|value| value.to_string()).unwrap_or_default();
                            if tracker::should_block(&uri, &top) {
                                decision.ignore();
                                let mut s = st_policy.borrow_mut();
                                s.blocked_total += 1;
                                s.status.set_text(&format!(
                                    "Blocked {} third-party tracker request(s) this session.",
                                    s.blocked_total
                                ));
                                drop(s);
                                log(&format!("RIGEL_BROWSER_BLOCKED url={}", sanitize(&log_url(&uri))));
                                return true;
                            }
                        }
                    }
                }
                false
            }
            PolicyDecisionType::NavigationAction => {
                let uri = decision
                    .downcast_ref::<NavigationPolicyDecision>()
                    .and_then(|nav| nav.request())
                    .and_then(|request| request.uri())
                    .map(|value| value.to_string())
                    .unwrap_or_default();
                if uri.is_empty() || uri == "about:blank" {
                    return false;
                }
                if url::is_web_url(&uri) {
                    if net::network_is_off() {
                        decision.ignore();
                        let index = find_tab(&st_policy.borrow(), &name_policy);
                        if let Some(index) = index {
                            // Leave the policy handler before loading HTML.
                            let st_offline = st_policy.clone();
                            let attempted = uri.clone();
                            gtk::glib::timeout_add_local_once(
                                std::time::Duration::from_millis(1),
                                move || {
                                    show_offline_in_tab(&st_offline, index, &attempted);
                                },
                            );
                        }
                        return true;
                    }
                    return false;
                }
                let lower = uri.to_ascii_lowercase();
                if url::is_local_url(&uri)
                    || lower.starts_with("data:")
                    || lower.starts_with("blob:")
                {
                    return false;
                }
                decision.ignore();
                st_policy.borrow().status.set_text(&format!(
                    "Blocked a link with an unsupported scheme: {}",
                    truncate(&uri, 80)
                ));
                true
            }
            _ => false,
        });
    }

    // Popup windows (target=_blank) open in a new Rigel Browser tab.
    {
        let st_create = st.clone();
        WebViewExt::connect_create(&webview, move |_view, _action| {
            let index = new_tab(&st_create);
            activate_tab(&st_create, index);
            let view = st_create.borrow().tabs[index].webview.clone();
            Some(view.upcast::<gtk::Widget>())
        });
    }

    // Page load events.
    {
        let st_load = st.clone();
        let name_load = name.clone();
        webview.connect_load_changed(move |view, event| match event {
            LoadEvent::Started => {
                let mut s = st_load.borrow_mut();
                if let Some(index) = find_tab(&s, &name_load) {
                    if index == s.active && s.tabs[index].local_kind == LocalKind::None {
                        let uri = view.uri().map(|value| value.to_string()).unwrap_or_default();
                        let display = if uri.is_empty() {
                            "Loading ...".to_string()
                        } else {
                            format!("Loading {uri} ...")
                        };
                        s.status.set_text(&display);
                    }
                }
            }
            LoadEvent::Committed => {
                let uri = view.uri().map(|value| value.to_string()).unwrap_or_default();
                let mut s = st_load.borrow_mut();
                if let Some(index) = find_tab(&s, &name_load) {
                    if s.tabs[index].local_kind == LocalKind::None && url::is_web_url(&uri) {
                        s.tabs[index].url = uri.clone();
                        s.tabs[index].current_display = uri.clone();
                        let is_active = index == s.active;
                        let entry_focused = s.entry.has_focus();
                        if is_active && !entry_focused {
                            s.entry.set_text(&uri);
                        }
                    }
                }
                update_nav(&s);
            }
            LoadEvent::Finished => {
                let real_uri = view.uri().map(|value| value.to_string()).unwrap_or_default();
                let raw_title = view.title().map(|value| value.to_string()).unwrap_or_default();
                let mut s = st_load.borrow_mut();
                let mut rebuild_history_needed = false;
                let mut log_url_value = String::new();
                let mut log_title = String::new();
                if let Some(index) = find_tab(&s, &name_load) {
                    let kind = s.tabs[index].local_kind;
                    // Local pages are loaded with load_html; WebKit can report the
                    // title a moment after "finished", so use our own page title
                    // until the real <title> arrives (then title_notify updates it).
                    let title = if kind != LocalKind::None && raw_title.trim().is_empty() {
                        local_title(kind).to_string()
                    } else {
                        raw_title.clone()
                    };
                    let is_web = kind == LocalKind::None && url::is_web_url(&real_uri);
                    let tab_title = display_title(&title, if kind == LocalKind::None { &real_uri } else { "" });
                    let short = truncate(&tab_title, 26);
                    s.tabs[index].title = title.clone();
                    let title_button = s.tabs[index].title_button.clone();
                    title_button.set_label(&short);
                    title_button.set_tooltip_text(Some(&tab_title));
                    if is_web {
                        s.tabs[index].url = real_uri.clone();
                    }
                    let is_active = index == s.active;
                    if is_active {
                        if kind == LocalKind::None {
                            s.window.set_title(&window_title(&tab_title));
                        } else {
                            s.window.set_title("Rigel Browser");
                        }
                    }
                    if is_web {
                        let timestamp = now_unix();
                        match s.store.record_visit(&real_uri, &tab_title, timestamp) {
                            Ok(()) => rebuild_history_needed = true,
                            Err(err) => log(&format!("Rigel Browser: history write failed: {err}")),
                        }
                    }
                    log_url_value = if kind == LocalKind::None {
                        real_uri.clone()
                    } else {
                        kind.virtual_url().to_string()
                    };
                    log_title = title.clone();
                    let finish_status = match kind {
                        LocalKind::Home => {
                            if net::network_is_off() {
                                "Ready. Network is OFF by default.".to_string()
                            } else {
                                "Ready.".to_string()
                            }
                        }
                        LocalKind::Offline => {
                            "Network is OFF. No request was sent. Run 'rigel-net on' in Terminal, then reload.".to_string()
                        }
                        LocalKind::Error => "Could not load the page.".to_string(),
                        LocalKind::None => {
                            if s.blocked_total > 0 {
                                format!(
                                    "Done. Blocked {} third-party tracker request(s) this session.",
                                    s.blocked_total
                                )
                            } else {
                                "Done.".to_string()
                            }
                        }
                    };
                    if is_active {
                        s.status.set_text(&finish_status);
                    }
                }
                update_nav(&s);
                drop(s);
                log(&format!(
                    "RIGEL_BROWSER_LOADED url={} title={}",
                    sanitize(&log_url(&log_url_value)),
                    sanitize(&log_title)
                ));
                if rebuild_history_needed {
                    rebuild_history(&st_load);
                }
            }
            _ => {}
        });
    }

    // Live title updates while a page loads.
    {
        let st_title = st.clone();
        let name_title = name.clone();
        webview.connect_title_notify(move |view| {
            let title = view.title().map(|value| value.to_string()).unwrap_or_default();
            let uri = view.uri().map(|value| value.to_string()).unwrap_or_default();
            let mut s = st_title.borrow_mut();
            if let Some(index) = find_tab(&s, &name_title) {
                let kind = s.tabs[index].local_kind;
                s.tabs[index].title = title.clone();
                let shown = display_title(&title, if kind == LocalKind::None { &uri } else { "" });
                let button = s.tabs[index].title_button.clone();
                button.set_label(&truncate(&shown, 26));
                if index == s.active && kind == LocalKind::None {
                    s.window.set_title(&window_title(&shown));
                }
            }
        });
    }

    // Load failures: plain error page, never a hang.
    {
        let st_failed = st.clone();
        let name_failed = name.clone();
        webview.connect_load_failed(move |view, _event, failing_uri, error| {
            if failing_uri.starts_with("about:") || failing_uri.starts_with("rigel:") {
                return false;
            }
            let message = error.message().to_string();
            log(&format!(
                "RIGEL_BROWSER_LOAD_FAILED url={} error={}",
                sanitize(&log_url(failing_uri)),
                sanitize(&message)
            ));
            let index = find_tab(&st_failed.borrow(), &name_failed);
            if let Some(index) = index {
                let html = error_page(&message);
                let already_error = st_failed.borrow().tabs.get(index).map(|tab| tab.local_kind == LocalKind::Error).unwrap_or(false);
                if !already_error {
                    show_html_for_tab(&st_failed, index, LocalKind::Error, &html, Some(failing_uri));
                    let s = st_failed.borrow();
                    if s.active == index {
                        s.status.set_text(&format!("Could not load page: {message}"));
                    }
                    drop(s);
                    let view = view.clone();
                    let html_clone = html.clone();
                    // Load outside the signal handler to avoid re-entrancy.
                    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(20), move || {
                        view.load_html(&html_clone, None);
                    });
                }
            }
            true
        });
    }

    // Find controller signals for this tab.
    if let Some(controller) = webview.find_controller() {
        let st_found = st.clone();
        let name_found = name.clone();
        controller.connect_found_text(move |_controller, count| {
            let s = st_found.borrow();
            if let Some(index) = find_tab(&s, &name_found) {
                if index == s.active {
                    s.find_label.set_text(&format!("Match {count}"));
                }
            }
        });
        let st_none = st.clone();
        let name_none = name.clone();
        controller.connect_failed_to_find_text(move |_controller| {
            let s = st_none.borrow();
            if let Some(index) = find_tab(&s, &name_none) {
                if index == s.active {
                    s.find_label.set_text("No matches");
                }
            }
        });
    }

    let index = {
        let mut s = st.borrow_mut();
        let short = truncate("New Tab", 26);
        title_button.set_label(&short);
        s.stack.add_named(&webview, &name);
        webview.show_all();
        s.stack.show_all();
        s.tabs_box.pack_start(&container, false, false, 0);
        container.show_all();
        s.tabs.push(Tab {
            webview,
            container,
            title_button,
            name,
            title: String::new(),
            url: String::new(),
            current_display: String::new(),
            local_kind: LocalKind::None,
        });
        s.tabs.len() - 1
    };
    index
}

fn activate_tab(st: &Rc<RefCell<AppState>>, index: usize) {
    let mut s = st.borrow_mut();
    if index >= s.tabs.len() {
        return;
    }
    s.active = index;
    let name = s.tabs[index].name.clone();
    s.stack.set_visible_child_name(&name);
    for (i, tab) in s.tabs.iter().enumerate() {
        if i == index {
            tab.container.style_context().add_class("rb-tab-active");
        } else {
            tab.container.style_context().remove_class("rb-tab-active");
        }
    }
    let display = s.tabs[index].current_display.clone();
    let title = s.tabs[index].title.clone();
    let kind = s.tabs[index].local_kind;
    if !s.entry.has_focus() {
        s.entry.set_text(&display);
    }
    if kind == LocalKind::None {
        let shown = display_title(&title, &display);
        s.window.set_title(&window_title(&shown));
    } else {
        s.window.set_title("Rigel Browser");
    }
    update_nav(&s);
}

fn close_tab(st: &Rc<RefCell<AppState>>, index: usize) {
    let (tab, empty, stack, tabs_box) = {
        let mut s = st.borrow_mut();
        if index >= s.tabs.len() {
            return;
        }
        let tab = s.tabs.remove(index);
        (tab, s.tabs.is_empty(), s.stack.clone(), s.tabs_box.clone())
    };
    // Removing a WebView can emit signals; do it with no state borrow held.
    stack.remove(&tab.webview);
    tabs_box.remove(&tab.container);
    drop(tab);
    let tab_count = st.borrow().tabs.len();
    if empty || tab_count == 0 {
        open_home_tab(st);
        return;
    }
    let new_active = {
        let mut s = st.borrow_mut();
        if s.active >= s.tabs.len() {
            s.tabs.len() - 1
        } else if index < s.active {
            s.active - 1
        } else {
            s.active
        }
    };
    activate_tab(st, new_active);
}

fn update_nav(s: &AppState) {
    let Some(tab) = s.tabs.get(s.active) else {
        return;
    };
    s.back.set_sensitive(tab.webview.can_go_back());
    s.forward.set_sensitive(tab.webview.can_go_forward());
    if url::is_web_url(&tab.url) {
        let marked = s.store.is_bookmarked(&tab.url);
        s.bookmark_btn.set_sensitive(true);
        s.bookmark_btn
            .set_label(if marked { "Bookmarked" } else { "Bookmark" });
    } else {
        s.bookmark_btn.set_sensitive(false);
        s.bookmark_btn.set_label("Bookmark");
    }
}

// ---------------------------------------------------------------------------
// Navigation and local pages
// ---------------------------------------------------------------------------

fn navigate(st: &Rc<RefCell<AppState>>, input: &str) {
    match url::resolve_input(input) {
        Some(resolved) => {
            let target = resolved.url().to_string();
            load_target(st, &target);
        }
        None => {
            st.borrow().status.set_text("Type an address or search words.");
        }
    }
}

fn load_target(st: &Rc<RefCell<AppState>>, target: &str) {
    let target = target.trim();
    if target.is_empty() {
        return;
    }
    if url::is_web_url(target) && net::network_is_off() {
        let active = active_index(&st.borrow());
        if let Some(index) = active {
            show_offline_in_tab(st, index, target);
        }
        return;
    }
    let (webview, index) = {
        let mut s = st.borrow_mut();
        let Some(index) = active_index(&s) else {
            return;
        };
        let tab = &mut s.tabs[index];
        tab.local_kind = LocalKind::None;
        tab.url = target.to_string();
        tab.current_display = target.to_string();
        if index == s.active {
            s.entry.set_text(target);
            s.status.set_text(&format!("Loading {target} ..."));
        }
        (s.tabs[index].webview.clone(), index)
    };
    let _ = index;
    webview.load_uri(target);
}

fn show_html_for_tab(
    st: &Rc<RefCell<AppState>>,
    index: usize,
    kind: LocalKind,
    html: &str,
    attempted: Option<&str>,
) {
    let webview = {
        let s = &mut *st.borrow_mut();
        if index >= s.tabs.len() {
            return;
        }
        {
            let tab = &mut s.tabs[index];
            tab.local_kind = kind;
            tab.url.clear();
            match attempted {
                Some(uri) => tab.current_display = uri.to_string(),
                None => tab.current_display.clear(),
            }
        }
        if index == s.active {
            match attempted {
                Some(uri) => s.entry.set_text(uri),
                None => s.entry.set_text(""),
            }
        }
        update_nav(s);
        s.tabs[index].webview.clone()
    };
    webview.load_html(html, None);
}

fn show_home_in_tab(st: &Rc<RefCell<AppState>>, index: usize) {
    let page = themed_page(HOME_HTML);
    show_html_for_tab(st, index, LocalKind::Home, &page, None);
    let s = st.borrow();
    if index == s.active {
        if net::network_is_off() {
            s.status.set_text("Ready. Network is OFF by default.");
        } else {
            s.status.set_text("Ready.");
        }
    }
}

fn show_offline_in_tab(st: &Rc<RefCell<AppState>>, index: usize, attempted: &str) {
    let page = themed_page(OFFLINE_HTML);
    show_html_for_tab(st, index, LocalKind::Offline, &page, Some(attempted));
    let s = st.borrow();
    if index == s.active {
        s.status.set_text(
            "Network is OFF. No request was sent. Run 'rigel-net on' in Terminal, then reload.",
        );
    }
    drop(s);
    log(&format!(
        "RIGEL_BROWSER_OFFLINE url={}",
        sanitize(&log_url(attempted))
    ));
}

fn reload_active(st: &Rc<RefCell<AppState>>) {
    let info = {
        let s = st.borrow();
        active_index(&s).map(|index| {
            let tab = &s.tabs[index];
            (tab.webview.clone(), tab.url.clone(), tab.current_display.clone(), tab.local_kind)
        })
    };
    let Some((webview, url, display, kind)) = info else {
        return;
    };
    match kind {
        LocalKind::None => {
            if url::is_web_url(&url) {
                load_target(st, &url);
            } else {
                webview.reload();
            }
        }
        LocalKind::Offline | LocalKind::Error => {
            if url::is_web_url(&display) {
                load_target(st, &display);
            } else {
                webview.reload();
            }
        }
        LocalKind::Home => webview.reload(),
    }
}

// ---------------------------------------------------------------------------
// Bookmarks and history
// ---------------------------------------------------------------------------

fn toggle_bookmark(st: &Rc<RefCell<AppState>>) {
    let (url, title) = {
        let s = st.borrow();
        match s.tabs.get(s.active) {
            Some(tab) if url::is_web_url(&tab.url) => {
                (tab.url.clone(), display_title(&tab.title, &tab.url))
            }
            _ => {
                s.status.set_text("Open a web page first to bookmark it.");
                return;
            }
        }
    };
    let result = st.borrow().store.toggle_bookmark(&url, &title);
    match result {
        Ok(added) => {
            let message = if added {
                format!("Bookmarked: {title}")
            } else {
                format!("Bookmark removed: {title}")
            };
            st.borrow().status.set_text(&message);
            log(&format!(
                "RIGEL_BROWSER_BOOKMARK {} url={}",
                if added { "added" } else { "removed" },
                sanitize(&url)
            ));
        }
        Err(err) => {
            st.borrow()
                .status
                .set_text(&format!("Could not save bookmark: {err}"));
        }
    }
    rebuild_bookmarks(st);
    update_nav(&st.borrow());
}

fn clear_box(container: &GtkBox) {
    for child in container.children() {
        container.remove(&child);
    }
}

fn rebuild_bookmarks(st: &Rc<RefCell<AppState>>) {
    let (list, popover, store) = {
        let s = st.borrow();
        (
            s.bookmarks_list.clone(),
            s.bookmarks_popover.clone(),
            s.store.clone(),
        )
    };
    clear_box(&list);
    let marks = store.load_bookmarks();
    if marks.is_empty() {
        let label = Label::new(Some("No bookmarks yet. Open a page and click Bookmark."));
        label.set_xalign(0.0);
        label.style_context().add_class("rb-menu-title");
        list.pack_start(&label, false, false, 0);
    } else {
        for mark in marks {
            let text = format!("{}  -  {}", truncate(&mark.title, 44), truncate(&mark.url, 70));
            let button = Button::with_label(&text);
            button.set_relief(gtk::ReliefStyle::None);
            button.style_context().add_class("rb-menu-item");
            button.set_tooltip_text(Some(&mark.url));
            let st_click = st.clone();
            let url = mark.url.clone();
            let pop = popover.clone();
            button.connect_clicked(move |_| {
                pop.popdown();
                load_target(&st_click, &url);
            });
            list.pack_start(&button, false, false, 0);
        }
    }
    list.show_all();
}

fn rebuild_history(st: &Rc<RefCell<AppState>>) {
    let (list, popover, store) = {
        let s = st.borrow();
        (
            s.history_list.clone(),
            s.history_popover.clone(),
            s.store.clone(),
        )
    };
    clear_box(&list);
    let mut entries = store.load_history();
    if entries.is_empty() {
        let label = Label::new(Some("No history. Open a page to start a local history file."));
        label.set_xalign(0.0);
        label.style_context().add_class("rb-menu-title");
        list.pack_start(&label, false, false, 0);
    } else {
        entries.reverse(); // newest first
        for entry in entries {
            let text = format!(
                "{}  -  {}",
                truncate(&display_title(&entry.title, &entry.url), 44),
                truncate(&entry.url, 70)
            );
            let button = Button::with_label(&text);
            button.set_relief(gtk::ReliefStyle::None);
            button.style_context().add_class("rb-menu-item");
            button.set_tooltip_text(Some(&entry.url));
            let st_click = st.clone();
            let url = entry.url.clone();
            let pop = popover.clone();
            button.connect_clicked(move |_| {
                pop.popdown();
                load_target(&st_click, &url);
            });
            list.pack_start(&button, false, false, 0);
        }
    }
    list.show_all();
}

// ---------------------------------------------------------------------------
// Find in page
// ---------------------------------------------------------------------------

fn find_flags() -> u32 {
    (FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND).bits()
}

fn show_find_bar(st: &Rc<RefCell<AppState>>) {
    let s = st.borrow();
    s.find_bar.show_all();
    s.find_entry.grab_focus();
}

fn close_find(st: &Rc<RefCell<AppState>>) {
    let s = st.borrow();
    if let Some(view) = active_view(&s) {
        if let Some(controller) = view.find_controller() {
            controller.search_finish();
        }
    }
    s.find_bar.hide();
    s.find_label.set_text("");
}

fn do_find(st: &Rc<RefCell<AppState>>, text: &str) {
    let s = st.borrow();
    let Some(view) = active_view(&s) else {
        return;
    };
    let Some(controller) = view.find_controller() else {
        return;
    };
    if text.trim().is_empty() {
        controller.search_finish();
        s.find_label.set_text("");
        return;
    }
    s.find_label.set_text("Searching ...");
    controller.search(text, find_flags(), 1000);
}

fn find_step(st: &Rc<RefCell<AppState>>, forward: bool) {
    if !st.borrow().find_bar.is_visible() {
        show_find_bar(st);
        return;
    }
    let query = st.borrow().find_entry.text().to_string();
    if query.trim().is_empty() {
        return;
    }
    let s = st.borrow();
    let Some(view) = active_view(&s) else {
        return;
    };
    let Some(controller) = view.find_controller() else {
        return;
    };
    if controller.search_text().is_none() {
        controller.search(&query, find_flags(), 1000);
        return;
    }
    if forward {
        controller.search_next();
    } else {
        controller.search_previous();
    }
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

fn download_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RIGEL_BROWSER_DOWNLOAD_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Downloads")
}

fn filename_from_url(url: &str) -> String {
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment.split('?').next().unwrap_or(without_fragment);
    let last = without_query.rsplit('/').next().unwrap_or("");
    let decoded = percent_decode(last);
    let cleaned: String = decoded
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn unique_path(dir: &std::path::Path, filename: &str) -> PathBuf {
    let _ = fs::create_dir_all(dir);
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, extension) = match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (filename, None),
    };
    for n in 1..10_000 {
        let name = match extension {
            Some(ext) => format!("{stem}-{n}.{ext}"),
            None => format!("{stem}-{n}"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-download"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_extraction_is_safe() {
        assert_eq!(filename_from_url("https://example.com/files/report.pdf?x=1"), "report.pdf");
        assert_eq!(filename_from_url("https://example.com/a/My%20File.txt#top"), "My_File.txt");
        assert_eq!(filename_from_url("https://example.com/"), "download.bin");
        assert_eq!(filename_from_url("https://example.com/..%2f..%2fetc/passwd"), "passwd");
    }

    #[test]
    fn unique_path_avoids_overwrite() {
        let dir = std::env::temp_dir().join(format!("rigel-browser-dl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = unique_path(&dir, "file.txt");
        assert_eq!(first, dir.join("file.txt"));
        fs::write(&first, "x").unwrap();
        let second = unique_path(&dir, "file.txt");
        assert_eq!(second, dir.join("file-1.txt"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_agent_names_rigel_and_webkit() {
        assert!(USER_AGENT.contains("RigelBrowser/"));
        assert!(USER_AGENT.contains("AppleWebKit/"));
        assert!(USER_AGENT.contains("X11; Linux x86_64"));
    }

    #[test]
    fn titles_are_shortened() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("a very long tab title", 8), "a very l...");
        assert_eq!(display_title("", "https://example.com"), "https://example.com");
        assert_eq!(window_title("Rigel Browser - Start"), "Rigel Browser");
        assert_eq!(window_title("Example Domain"), "Example Domain - Rigel Browser");
    }

    #[test]
    fn error_page_escapes_html() {
        let html = error_page("<script>alert(1)</script>");
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
    }
}
