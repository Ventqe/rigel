//! Rigel theme and ricing system: one source for palette, type, radius and
//! window chrome settings.
//!
//! This file is shared by the framebuffer desktop (`linux/desktop`), the
//! Wayland session (`linux/session`) and Rigel Browser (`browser`), included
//! by path. The default preset is "windows11": rounded corners, dark grey
//! surfaces, Windows 11 blue accent and the Inter sans-serif UI font. The old
//! "monochrome" look is kept as a shipped preset.
//!
//! A user's choices live in `~/.config/rigel/theme.conf` (override the folder
//! with `RIGEL_CONFIG_DIR`, or the file with `RIGEL_THEME_FILE`). The file is
//! plain `key = value` text and is safe to edit by hand. Bad values never
//! crash the desktop: each invalid field falls back to the preset/default.

#![allow(non_snake_case)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub type Rgb = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

pub const fn hex(value: u32) -> Rgb {
    value & 0x00ff_ffff
}

/// Mixes `a` over `b` by `amount` (0 = all `a`, 255 = all `b`).
pub const fn blend(over: Rgb, under: Rgb, amount: u8) -> Rgb {
    let inv = 255 - amount as u32;
    let a = amount as u32;
    let r = (((over >> 16) & 0xff) * a + ((under >> 16) & 0xff) * inv) / 255;
    let g = (((over >> 8) & 0xff) * a + ((under >> 8) & 0xff) * inv) / 255;
    let bl = ((over & 0xff) * a + (under & 0xff) * inv) / 255;
    ((r & 0xff) << 16) | ((g & 0xff) << 8) | (bl & 0xff)
}

/// `#rrggbb` text for GTK CSS and HTML templates.
pub fn hex_string(color: Rgb) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
}

// ---------------------------------------------------------------------------
// Ricing settings
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontChoice {
    Sans,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarAlign {
    Center,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarStyle {
    Floating,
    Docked,
}

pub const ACCENT_BLUE: Rgb = rgb(0x00, 0x78, 0xd4);
pub const ACCENT_LIGHT_BLUE: Rgb = rgb(0x00, 0x67, 0xc0);

/// One complete set of ricing choices. `Copy` so every draw call can snapshot
/// the active theme cheaply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub preset: &'static str,
    pub mode: Mode,
    pub accent: Rgb,
    pub radius: i32,
    pub font: FontChoice,
    pub wallpaper: &'static str,
    pub taskbar_align: TaskbarAlign,
    pub taskbar_style: TaskbarStyle,
}

pub const DEFAULT_PRESET: &str = "windows11";
pub const PRESET_IDS: [&str; 4] = ["windows11", "windows11-light", "monochrome", "nord"];
pub const PRESET_LABELS: [(&str, &str); 4] = [
    ("windows11", "Windows 11"),
    ("windows11-light", "Windows 11 Light"),
    ("monochrome", "Monochrome (0.24)"),
    ("nord", "Nord"),
];
pub const WALLPAPERS: [(&str, &str); 5] = [
    ("bloom", "Bloom"),
    ("glow", "Glow"),
    ("dusk", "Dusk"),
    ("nord", "Nord"),
    ("mono", "Solid black"),
];
pub const ACCENT_SWATCHES: [(&str, Rgb); 8] = [
    ("Blue", rgb(0x00, 0x78, 0xd4)),
    ("Teal", rgb(0x00, 0x8b, 0x8b)),
    ("Green", rgb(0x10, 0x7c, 0x10)),
    ("Purple", rgb(0x87, 0x64, 0xb8)),
    ("Pink", rgb(0xc2, 0x39, 0xb3)),
    ("Orange", rgb(0xca, 0x50, 0x10)),
    ("Red", rgb(0xc4, 0x2b, 0x1c)),
    ("Graphite", rgb(0x6b, 0x6b, 0x6b)),
];

pub fn preset_theme(id: &str) -> Option<Theme> {
    match id {
        "windows11" => Some(Theme {
            preset: "windows11",
            mode: Mode::Dark,
            accent: ACCENT_BLUE,
            radius: 8,
            font: FontChoice::Sans,
            wallpaper: "bloom",
            taskbar_align: TaskbarAlign::Center,
            taskbar_style: TaskbarStyle::Floating,
        }),
        "windows11-light" => Some(Theme {
            preset: "windows11-light",
            mode: Mode::Light,
            accent: ACCENT_LIGHT_BLUE,
            radius: 8,
            font: FontChoice::Sans,
            wallpaper: "bloom",
            taskbar_align: TaskbarAlign::Center,
            taskbar_style: TaskbarStyle::Floating,
        }),
        "monochrome" => Some(Theme {
            preset: "monochrome",
            mode: Mode::Dark,
            accent: rgb(0xff, 0xff, 0xff),
            radius: 0,
            font: FontChoice::Mono,
            wallpaper: "mono",
            taskbar_align: TaskbarAlign::Left,
            taskbar_style: TaskbarStyle::Docked,
        }),
        "nord" => Some(Theme {
            preset: "nord",
            mode: Mode::Dark,
            accent: rgb(0x88, 0xc0, 0xd0),
            radius: 10,
            font: FontChoice::Sans,
            wallpaper: "nord",
            taskbar_align: TaskbarAlign::Center,
            taskbar_style: TaskbarStyle::Floating,
        }),
        _ => None,
    }
}

impl Default for Theme {
    fn default() -> Self {
        preset_theme(DEFAULT_PRESET).expect("default preset")
    }
}

impl Theme {
    pub fn with_preset(id: &str) -> Theme {
        preset_theme(id).unwrap_or_default()
    }

    /// Resolves the full palette for this theme.
    pub fn palette(self) -> Palette {
        if self.preset == "monochrome" {
            return mono_palette();
        }
        let light = self.mode == Mode::Light;
        let accent = self.accent;
        if light {
            let surface = rub(0xf3, 0xf3, 0xf3);
            Palette {
                black: rub(0, 0, 0),
                desktop: rub(0xdf, 0xe6, 0xf0),
                surface,
                title_bar: rub(0xe9, 0xe9, 0xe9),
                panel: rub(0xff, 0xff, 0xff),
                field: rub(0xff, 0xff, 0xff),
                hairline: rub(0xd4, 0xd4, 0xd4),
                hairline_strong: rub(0x9a, 0x9a, 0x9a),
                white: rub(0xff, 0xff, 0xff),
                text: rub(0x1a, 0x1a, 0x1a),
                muted: rub(0x4b, 0x4b, 0x4b),
                faint: rub(0x6b, 0x6b, 0x6b),
                disabled: rub(0x9a, 0x9a, 0x9a),
                ink: rub(0xff, 0xff, 0xff),
                row_selected: blend(accent, surface, 38),
                hover: rub(0xe6, 0xe6, 0xe6),
                backdrop: rub(0, 0, 0),
                accent,
                accent_dim: blend(accent, surface, 120),
                border: rub(0xd4, 0xd4, 0xd4),
                editor_bg: rub(0xff, 0xff, 0xff),
                title_bg: rub(0xe9, 0xe9, 0xe9),
                select: blend(accent, surface, 38),
                error: rub(0xc4, 0x2b, 0x1c),
                gold: rub(0x1a, 0x1a, 0x1a),
                gold_bg: rub(0xff, 0xff, 0xff),
                close: rub(0xe9, 0xe9, 0xe9),
                shadow: rub(0x00, 0x00, 0x00),
            }
        } else {
            let surface = rub(0x20, 0x20, 0x20);
            Palette {
                black: rub(0x0a, 0x0a, 0x0a),
                desktop: rub(0x1b, 0x1e, 0x24),
                surface,
                title_bar: rub(0x1c, 0x1c, 0x1c),
                panel: rub(0x2b, 0x2b, 0x2b),
                field: rub(0x16, 0x16, 0x16),
                hairline: rub(0x3a, 0x3a, 0x3a),
                hairline_strong: rub(0x5a, 0x5a, 0x5a),
                white: rub(0xff, 0xff, 0xff),
                text: rub(0xf3, 0xf3, 0xf3),
                muted: rub(0xc4, 0xc4, 0xc4),
                faint: rub(0x9a, 0x9a, 0x9a),
                disabled: rub(0x6f, 0x6f, 0x6f),
                ink: rub(0xff, 0xff, 0xff),
                row_selected: blend(accent, surface, 46),
                hover: rub(0x2d, 0x2d, 0x2d),
                backdrop: rub(0x0f, 0x0f, 0x0f),
                accent,
                accent_dim: blend(accent, surface, 110),
                border: rub(0x3a, 0x3a, 0x3a),
                editor_bg: rub(0x11, 0x11, 0x11),
                title_bg: rub(0x1c, 0x1c, 0x1c),
                select: blend(accent, surface, 46),
                error: rub(0xff, 0x99, 0xa4),
                gold: rub(0xf3, 0xf3, 0xf3),
                gold_bg: rub(0x2b, 0x2b, 0x2b),
                close: rub(0x1c, 0x1c, 0x1c),
                shadow: rub(0x00, 0x00, 0x00),
            }
        }
    }

    /// Wallpaper gradient stops: (top-left, bottom-right, glow).
    pub fn wallpaper_colors(self) -> (Rgb, Rgb, Rgb) {
        let light = self.mode == Mode::Light;
        match self.wallpaper {
            "mono" => (rub(10, 10, 10), rub(10, 10, 10), rub(10, 10, 10)),
            "nord" => (
                if light { rub(0xe5, 0xe9, 0xf0) } else { rub(0x2e, 0x34, 0x40) },
                if light { rub(0xcf, 0xd8, 0xe6) } else { rub(0x3b, 0x42, 0x52) },
                if light { rub(0xd8, 0xde, 0xe9) } else { blend(self.accent, rub(0x2e, 0x34, 0x40), 160) },
            ),
            "dusk" => (
                if light { rub(0xf3, 0xe7, 0xf7) } else { rub(0x1a, 0x10, 0x24) },
                if light { rub(0xe4, 0xd5, 0xef) } else { rub(0x24, 0x11, 0x2f) },
                if light { rub(0xec, 0xdf, 0xf5) } else { blend(self.accent, rub(0x24, 0x11, 0x2f), 170) },
            ),
            "glow" => (
                if light { rub(0xd8, 0xe8, 0xff) } else { rub(0x0b, 0x1b, 0x33) },
                if light { rub(0xef, 0xf5, 0xff) } else { rub(0x0d, 0x2a, 0x4d) },
                if light { rub(0xe6, 0xf0, 0xff) } else { blend(self.accent, rub(0x0b, 0x1b, 0x33), 150) },
            ),
            // "bloom" (default Windows 11-style blue backdrop).
            _ => {
                if light {
                    (rub(0xcf, 0xe2, 0xfb), rub(0xf2, 0xf7, 0xff), rub(0xbf, 0xd9, 0xfa))
                } else {
                    (rub(0x0b, 0x16, 0x29), rub(0x10, 0x2c, 0x50), blend(self.accent, rub(0x0b, 0x16, 0x29), 140))
                }
            }
        }
    }
}

const fn rub(r: u8, g: u8, b: u8) -> Rgb {
    rgb(r, g, b)
}

/// Resolved colours for the active theme. All UI code reads these through the
/// role functions below, so a live theme change needs no code changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub black: Rgb,
    pub desktop: Rgb,
    pub surface: Rgb,
    pub title_bar: Rgb,
    pub panel: Rgb,
    pub field: Rgb,
    pub hairline: Rgb,
    pub hairline_strong: Rgb,
    pub white: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub faint: Rgb,
    pub disabled: Rgb,
    pub ink: Rgb,
    pub row_selected: Rgb,
    pub hover: Rgb,
    pub backdrop: Rgb,
    pub accent: Rgb,
    pub accent_dim: Rgb,
    pub border: Rgb,
    pub editor_bg: Rgb,
    pub title_bg: Rgb,
    pub select: Rgb,
    pub error: Rgb,
    pub gold: Rgb,
    pub gold_bg: Rgb,
    pub close: Rgb,
    pub shadow: Rgb,
}

/// The 0.24 "Monochrome" palette, kept byte-for-byte for the old preset.
pub fn mono_palette() -> Palette {
    let white = rub(0xff, 0xff, 0xff);
    let hairline = rub(0x2b, 0x2b, 0x2b);
    let title = rub(0x13, 0x13, 0x13);
    let desktop = rub(10, 10, 10);
    let panel = rub(21, 21, 21);
    let selected = rub(36, 36, 36);
    let field = rub(7, 7, 7);
    let text = rub(242, 242, 242);
    Palette {
        black: rub(5, 5, 5),
        desktop,
        surface: rub(15, 15, 15),
        title_bar: title,
        panel,
        field,
        hairline,
        hairline_strong: rub(74, 74, 74),
        white,
        text,
        muted: rub(163, 163, 163),
        faint: rub(107, 107, 107),
        disabled: rub(85, 85, 85),
        ink: desktop,
        row_selected: selected,
        hover: rub(30, 30, 30),
        backdrop: rub(0, 0, 0),
        accent: white,
        accent_dim: rub(74, 74, 74),
        border: hairline,
        editor_bg: field,
        title_bg: title,
        select: selected,
        error: text,
        gold: text,
        gold_bg: panel,
        close: title,
        shadow: rub(5, 5, 5),
    }
}

// ---------------------------------------------------------------------------
// Active theme (process-wide, live reloadable)
// ---------------------------------------------------------------------------

struct Active {
    theme: Theme,
    palette: Palette,
    stamp: Option<(u128, u64)>,
}

static ACTIVE: OnceLock<Mutex<Active>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn active_cell() -> &'static Mutex<Active> {
    ACTIVE.get_or_init(|| {
        Mutex::new(Active {
            theme: Theme::default(),
            palette: Theme::default().palette(),
            stamp: None,
        })
    })
}

fn lock_active() -> std::sync::MutexGuard<'static, Active> {
    active_cell().lock().unwrap_or_else(|e| e.into_inner())
}

fn file_stamp(path: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((modified, meta.len()))
}

/// Path of the theme config file.
pub fn config_path() -> PathBuf {
    if let Ok(value) = std::env::var("RIGEL_THEME_FILE") {
        if !value.trim().is_empty() {
            return PathBuf::from(value.trim());
        }
    }
    let dir = if let Ok(value) = std::env::var("RIGEL_CONFIG_DIR") {
        if !value.trim().is_empty() {
            PathBuf::from(value.trim())
        } else {
            default_config_dir()
        }
    } else {
        default_config_dir()
    };
    dir.join("theme.conf")
}

fn default_config_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/rigel".into());
    PathBuf::from(home).join(".config").join("rigel")
}

/// Current theme. Auto-loads from disk on first use.
pub fn current() -> Theme {
    lock_active().theme
}

/// Current resolved palette.
pub fn palette() -> Palette {
    lock_active().palette
}

/// Monotonic counter that changes whenever the active theme changes; used by
/// draw caches such as the wallpaper buffer.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Sets the active theme in memory (no file write).
pub fn set(theme: Theme) {
    let mut guard = lock_active();
    if guard.theme != theme {
        guard.theme = theme;
        guard.palette = theme.palette();
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Loads the theme file (or defaults) and makes it active.
pub fn init() {
    let path = config_path();
    let stamp = file_stamp(&path);
    let theme = load_from_path(&path);
    let mut guard = lock_active();
    guard.theme = theme;
    guard.palette = theme.palette();
    guard.stamp = stamp;
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Checks the theme file for changes. Returns true when the active theme
/// changed (callers redraw). Cheap enough to call from event-loop ticks: one
/// `stat` call, and only a changed mtime/size causes a reload.
pub fn refresh() -> bool {
    let path = config_path();
    let stamp = file_stamp(&path);
    let mut guard = lock_active();
    if guard.stamp == stamp && guard.stamp.is_some() {
        return false;
    }
    // First check with no prior stamp: load once, but only report a change if
    // the file actually exists and differs from the in-memory defaults.
    let previous = guard.theme;
    let theme = load_from_path(&path);
    guard.stamp = stamp;
    if theme != previous {
        guard.theme = theme;
        guard.palette = theme.palette();
        GENERATION.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// Saves a theme to the user's config file (mode 0600) and makes it active.
pub fn save(theme: Theme) -> io::Result<()> {
    let path = config_path();
    save_to_path(&path, theme)?;
    let stamp = file_stamp(&path);
    let mut guard = lock_active();
    if guard.theme != theme {
        guard.theme = theme;
        guard.palette = theme.palette();
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    guard.stamp = stamp;
    Ok(())
}

/// Serializes a theme as the on-disk `theme.conf` text.
pub fn to_config_text(theme: Theme) -> String {
    let mode = match theme.mode {
        Mode::Dark => "dark",
        Mode::Light => "light",
    };
    let font = match theme.font {
        FontChoice::Sans => "sans",
        FontChoice::Mono => "mono",
    };
    let align = match theme.taskbar_align {
        TaskbarAlign::Center => "center",
        TaskbarAlign::Left => "left",
    };
    let style = match theme.taskbar_style {
        TaskbarStyle::Floating => "floating",
        TaskbarStyle::Docked => "docked",
    };
    format!(
        "# Rigel theme / ricing settings.\n\
         # Edit this file by hand or use Settings > Appearance.\n\
         # presets: windows11, windows11-light, monochrome, nord\n\
         preset = {}\n\
         mode = {}\n\
         accent = {}\n\
         radius = {}\n\
         font = {}\n\
         wallpaper = {}\n\
         taskbar_align = {}\n\
         taskbar_style = {}\n",
        theme.preset,
        mode,
        hex_string(theme.accent),
        theme.radius,
        font,
        theme.wallpaper,
        align,
        style
    )
}

/// Parses a theme config text. A bad or missing field falls back to the
/// selected preset's value; an unknown preset falls back to Windows 11.
pub fn load_from_str(text: &str) -> Theme {
    let mut preset_id: Option<String> = None;
    let mut pairs: Vec<(String, String)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase().replace('-', "_");
        let value = value.trim().to_string();
        if key == "preset" {
            preset_id = Some(value.to_ascii_lowercase().replace('_', "-"));
        } else if !key.is_empty() && !value.is_empty() {
            pairs.push((key, value));
        }
    }
    let mut theme = preset_id
        .as_deref()
        .and_then(preset_theme)
        .unwrap_or_default();
    for (key, value) in pairs {
        let lower = value.to_ascii_lowercase();
        match key.as_str() {
            "mode" => match lower.as_str() {
                "dark" => theme.mode = Mode::Dark,
                "light" => theme.mode = Mode::Light,
                _ => {}
            },
            "accent" => {
                if let Some(color) = parse_color(&value) {
                    theme.accent = color;
                }
            }
            "radius" => {
                if let Ok(radius) = value.trim().parse::<i32>() {
                    if (0..=28).contains(&radius) {
                        theme.radius = radius;
                    }
                }
            }
            "font" => match lower.as_str() {
                "sans" | "inter" | "sans-serif" => theme.font = FontChoice::Sans,
                "mono" | "monospace" => theme.font = FontChoice::Mono,
                _ => {}
            },
            "wallpaper" => {
                if let Some((id, _)) = WALLPAPERS.iter().find(|(id, _)| *id == lower.as_str()) {
                    theme.wallpaper = id;
                }
            }
            "taskbar_align" | "taskbar_alignment" | "panel_align" => match lower.as_str() {
                "center" | "centre" | "centered" => theme.taskbar_align = TaskbarAlign::Center,
                "left" => theme.taskbar_align = TaskbarAlign::Left,
                _ => {}
            },
            "taskbar_style" | "panel_style" => match lower.as_str() {
                "floating" | "glass" | "rounded" => theme.taskbar_style = TaskbarStyle::Floating,
                "docked" | "solid" | "flat" => theme.taskbar_style = TaskbarStyle::Docked,
                _ => {}
            },
            _ => {}
        }
    }
    theme
}

/// Parses `#rrggbb`, `rrggbb` or a named accent. Returns None for bad input.
pub fn parse_color(value: &str) -> Option<Rgb> {
    let text = value.trim();
    let lower = text.to_ascii_lowercase();
    if let Some(hexpart) = lower.strip_prefix('#') {
        if hexpart.len() == 6 && hexpart.chars().all(|c| c.is_ascii_hexdigit()) {
            return u32::from_str_radix(hexpart, 16).ok().map(hex);
        }
        if hexpart.len() == 3 && hexpart.chars().all(|c| c.is_ascii_hexdigit()) {
            let mut expanded = String::new();
            for ch in hexpart.chars() {
                expanded.push(ch);
                expanded.push(ch);
            }
            return u32::from_str_radix(&expanded, 16).ok().map(hex);
        }
        return None;
    }
    if lower.len() == 6 && lower.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(&lower, 16).ok().map(hex);
    }
    match lower.as_str() {
        "blue" | "windows" => Some(ACCENT_BLUE),
        "teal" => Some(rgb(0x00, 0x8b, 0x8b)),
        "green" => Some(rgb(0x10, 0x7c, 0x10)),
        "purple" => Some(rgb(0x87, 0x64, 0xb8)),
        "pink" => Some(rgb(0xc2, 0x39, 0xb3)),
        "orange" => Some(rgb(0xca, 0x50, 0x10)),
        "red" => Some(rgb(0xc4, 0x2b, 0x1c)),
        "graphite" | "grey" | "gray" => Some(rgb(0x6b, 0x6b, 0x6b)),
        "white" => Some(rgb(0xff, 0xff, 0xff)),
        _ => None,
    }
}

/// Reads a theme from a file; missing or unreadable files give the default
/// Windows 11 theme. Bad lines and values fall back per field.
pub fn load_from_path(path: &Path) -> Theme {
    match fs::read(path) {
        Ok(bytes) => load_from_str(&String::from_utf8_lossy(&bytes)),
        Err(_) => Theme::default(),
    }
}

/// Saves a theme to an explicit path (creates the folder, mode 0600 on Unix).
pub fn save_to_path(path: &Path, theme: Theme) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, to_config_text(theme))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Palette role accessors used by the UI
// ---------------------------------------------------------------------------

pub fn BLACK() -> Rgb { palette().black }
pub fn DESKTOP() -> Rgb { palette().desktop }
pub fn SURFACE() -> Rgb { palette().surface }
pub fn TITLE_BAR() -> Rgb { palette().title_bar }
pub fn PANEL() -> Rgb { palette().panel }
pub fn FIELD() -> Rgb { palette().field }
pub fn HAIRLINE() -> Rgb { palette().hairline }
pub fn HAIRLINE_STRONG() -> Rgb { palette().hairline_strong }
pub fn WHITE() -> Rgb { palette().white }
pub fn TEXT() -> Rgb { palette().text }
pub fn MUTED() -> Rgb { palette().muted }
pub fn FAINT() -> Rgb { palette().faint }
pub fn DISABLED() -> Rgb { palette().disabled }
pub fn INK() -> Rgb { palette().ink }
pub fn ROW_SELECTED() -> Rgb { palette().row_selected }
pub fn HOVER() -> Rgb { palette().hover }
pub fn BACKDROP() -> Rgb { palette().backdrop }
pub fn ACCENT() -> Rgb { palette().accent }
pub fn ACCENT_DIM() -> Rgb { palette().accent_dim }
pub fn ERROR() -> Rgb { palette().error }

/// Quiet selected-row fill.
pub fn SELECT() -> Rgb { palette().select }
/// Dim secondary text (0.22 laptop UI compatibility name).
pub fn DIM() -> Rgb { palette().muted }
/// Emphasis text (monochrome compatibility name).
pub fn GOLD() -> Rgb { palette().gold }
pub fn GOLD_BG() -> Rgb { palette().gold_bg }
/// Close-button background.
pub fn CLOSE() -> Rgb { palette().close }
/// Alias role names kept so old imports keep working.
pub fn BG() -> Rgb { palette().desktop }
pub fn BG_DARK() -> Rgb { palette().black }
pub fn TOP() -> Rgb { palette().desktop }
pub fn TOP_LINE() -> Rgb { palette().hairline }
pub fn WINDOW() -> Rgb { palette().surface }
pub fn EDITOR_BG() -> Rgb { palette().editor_bg }
pub fn TITLE_BG() -> Rgb { palette().title_bar }
pub fn BORDER() -> Rgb { palette().border }
pub fn SHADOW() -> Rgb { palette().shadow }

/// Corner radius in pixels for the active theme.
pub fn RADIUS() -> i32 {
    lock_active().theme.radius.max(0)
}

/// True when the active theme uses the sans-serif UI font.
pub fn FONT_SANS() -> bool {
    lock_active().theme.font == FontChoice::Sans
}

/// True when the active theme is light.
pub fn IS_LIGHT() -> bool {
    lock_active().theme.mode == Mode::Light
}

/// GTK/Pango font family for CSS.
pub fn UI_FONT_CSS() -> &'static str {
    if FONT_SANS() {
        "Inter, \"Liberation Sans\", sans-serif"
    } else {
        "\"Liberation Mono\", \"DejaVu Sans Mono\", monospace"
    }
}

/// GTK/Pango font family for monospace code areas.
pub fn MONO_FONT_CSS() -> &'static str {
    "\"Liberation Mono\", \"DejaVu Sans Mono\", monospace"
}

// ---------------------------------------------------------------------------
// Layout constants (stable grid; radius and colours are runtime values)
// ---------------------------------------------------------------------------

/// Body text size: 16 px.
pub const TYPE_BODY: u32 = 16;
/// Section and window titles: 20 px.
pub const TYPE_TITLE: u32 = 20;
/// Page and wizard titles: 24 px.
pub const TYPE_HEADING: u32 = 24;
/// Brand and welcome display: 32 px.
pub const TYPE_DISPLAY: u32 = 32;

pub const LINE_BODY: i32 = 18;
pub const LINE_TITLE: i32 = 24;
pub const LINE_HEADING: i32 = 28;
pub const LINE_DISPLAY: i32 = 38;

pub const TYPE_SCALE: [u32; 4] = [TYPE_BODY, TYPE_TITLE, TYPE_HEADING, TYPE_DISPLAY];

pub const SPACE_1: i32 = 4;
pub const SPACE_2: i32 = 8;
pub const SPACE_3: i32 = 12;
pub const SPACE_4: i32 = 16;
pub const SPACE_5: i32 = 20;
pub const SPACE_6: i32 = 24;
pub const SPACE_8: i32 = 32;
pub const SPACE_10: i32 = 40;

pub const MARGIN: i32 = 32;
pub const HAIRLINE_W: i32 = 1;

pub const TOP_BAR_H: i32 = 48;
pub const BOTTOM_BAR_H: i32 = 28;
pub const TASK_BAR_H: i32 = 52;
pub const WINDOW_TITLE_H: i32 = 34;
pub const BUTTON_H: i32 = 32;
pub const ROW_H: i32 = 28;
pub const LIST_ROW_H: i32 = 44;
pub const FIELD_H: i32 = 34;

// ---------------------------------------------------------------------------
// Unit tests: config load/save, presets, fallback on bad config
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rigel-theme-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("theme.conf")
    }

    #[test]
    fn default_theme_is_windows11() {
        let t = Theme::default();
        assert_eq!(t.preset, "windows11");
        assert_eq!(t.mode, Mode::Dark);
        assert_eq!(t.accent, ACCENT_BLUE);
        assert_eq!(t.radius, 8);
        assert_eq!(t.font, FontChoice::Sans);
        assert_eq!(t.wallpaper, "bloom");
        assert_eq!(t.taskbar_align, TaskbarAlign::Center);
        assert_eq!(t.taskbar_style, TaskbarStyle::Floating);
        let p = t.palette();
        assert_eq!(p.accent, rgb(0, 120, 212));
        assert!(p.accent != p.surface);
    }

    #[test]
    fn presets_include_windows11_and_old_monochrome() {
        for id in PRESET_IDS {
            let t = preset_theme(id).unwrap_or_else(|| panic!("missing preset {id}"));
            assert_eq!(t.preset, id);
        }
        let mono = preset_theme("monochrome").unwrap();
        assert_eq!(mono.radius, 0);
        assert_eq!(mono.font, FontChoice::Mono);
        assert_eq!(mono.accent, rgb(255, 255, 255));
        assert_eq!(mono.taskbar_align, TaskbarAlign::Left);
        let p = mono.palette();
        assert_eq!(p.black, rgb(5, 5, 5));
        assert_eq!(p.surface, rgb(15, 15, 15));
        assert_eq!(p.title_bar, rgb(19, 19, 19));
        assert_eq!(p.hairline, rgb(43, 43, 43));
        assert_eq!(p.text, rgb(242, 242, 242));
        assert_eq!(p.muted, rgb(163, 163, 163));
        assert_eq!(p.accent, rgb(255, 255, 255));
        // The old theme is strictly neutral: every palette colour has R=G=B.
        for color in [
            p.black, p.desktop, p.surface, p.title_bar, p.panel, p.field, p.hairline,
            p.hairline_strong, p.white, p.text, p.muted, p.faint, p.disabled, p.ink,
            p.row_selected, p.hover, p.backdrop, p.accent, p.accent_dim, p.border,
            p.editor_bg, p.title_bg, p.select, p.error, p.gold, p.gold_bg, p.close, p.shadow,
        ] {
            let r = (color >> 16) & 0xff;
            let g = (color >> 8) & 0xff;
            let b = color & 0xff;
            assert_eq!((r, g, b), (r, r, r), "non-neutral monochrome colour {color:06x}");
        }
    }

    #[test]
    fn config_save_and_load_roundtrip() {
        let path = temp_path("roundtrip");
        let mut theme = Theme::with_preset("nord");
        theme.accent = rgb(0x12, 0x34, 0x56);
        theme.radius = 14;
        theme.mode = Mode::Light;
        theme.font = FontChoice::Sans;
        theme.wallpaper = "glow";
        theme.taskbar_align = TaskbarAlign::Left;
        theme.taskbar_style = TaskbarStyle::Docked;
        save_to_path(&path, theme).unwrap();
        let loaded = load_from_path(&path);
        assert_eq!(loaded, theme);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("accent = #123456"));
        assert!(text.contains("radius = 14"));
    }

    #[test]
    fn parser_accepts_sparse_and_override_config() {
        let text = "preset = monochrome\naccent = #00ff00\nradius = 4\n";
        let t = load_from_str(text);
        assert_eq!(t.preset, "monochrome");
        assert_eq!(t.accent, rgb(0, 255, 0));
        assert_eq!(t.radius, 4);
        // Unspecified values stay at the preset's values.
        assert_eq!(t.font, FontChoice::Mono);
        assert_eq!(t.taskbar_align, TaskbarAlign::Left);
        assert_eq!(t.wallpaper, "mono");

        let named = load_from_str("accent = teal\nmode = light\n");
        assert_eq!(named.accent, rgb(0x00, 0x8b, 0x8b));
        assert_eq!(named.mode, Mode::Light);
        assert_eq!(named.preset, "windows11");
    }

    #[test]
    fn bad_config_falls_back_without_crashing() {
        let text = "\
this is not a config line
preset = definitely-not-a-preset
mode = chartreuse
accent = #zzzzzz
radius = huge
font = comic-sans
wallpaper = nonexistent
taskbar_align = diagonal
taskbar_style = invisible
unknown_key = whatever
= no key
empty_value =
";
        let t = load_from_str(text);
        assert_eq!(t, Theme::default());
        // Valid fields next to invalid ones still apply.
        let mixed = "preset = windows11\naccent = not-a-colour\nradius = -5\nmode = light\naccent = #abc\n";
        let t = load_from_str(mixed);
        assert_eq!(t.preset, "windows11");
        assert_eq!(t.accent, rgb(0xaa, 0xbb, 0xcc));
        assert_eq!(t.radius, 8); // invalid radius falls back to the preset value
        assert_eq!(t.mode, Mode::Light);
        // Radius outside 0..=28 is rejected and falls back to the preset value.
        assert_eq!(load_from_str("radius = 999").radius, 8);
        assert_eq!(load_from_str("preset = nord\nradius = 28").radius, 28);
    }

    #[test]
    fn missing_file_gives_default_theme() {
        let path = std::env::temp_dir().join("rigel-theme-test-does-not-exist/theme.conf");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        assert_eq!(load_from_path(&path), Theme::default());
    }

    #[test]
    fn named_presets_resolve_distinct_looks() {
        let dark = Theme::with_preset("windows11");
        let light = Theme::with_preset("windows11-light");
        assert_eq!(dark.mode, Mode::Dark);
        assert_eq!(light.mode, Mode::Light);
        let dp = dark.palette();
        let lp = light.palette();
        assert!(dp.surface != lp.surface);
        let (d0, d1, _) = dark.wallpaper_colors();
        let (l0, l1, _) = light.wallpaper_colors();
        assert!(d0 != l0 && d1 != l1);
        // Unknown preset name falls back to the default preset.
        assert_eq!(Theme::with_preset("no-such-preset"), Theme::default());
    }

    #[test]
    fn color_parser_handles_hex_and_names() {
        assert_eq!(parse_color("#0078d4"), Some(ACCENT_BLUE));
        assert_eq!(parse_color("0078D4"), Some(ACCENT_BLUE));
        assert_eq!(parse_color("#0f0"), Some(rgb(0, 0xff, 0x00)));
        assert_eq!(parse_color("blue"), Some(ACCENT_BLUE));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#gggggg"), None);
        assert_eq!(parse_color("not-a-colour"), None);
    }

    #[test]
    fn global_theme_reloads_from_file_and_handles_bad_file() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_path("global");
        let old = std::env::var("RIGEL_THEME_FILE").ok();
        // SAFETY: serialized by ENV_LOCK for this test.
        unsafe {
            std::env::set_var("RIGEL_THEME_FILE", &path);
        }
        let mut custom = Theme::with_preset("nord");
        custom.radius = 3;
        save_to_path(&path, custom).unwrap();
        init();
        assert_eq!(current().preset, "nord");
        assert_eq!(current().radius, 3);
        assert_eq!(RADIUS(), 3);
        // Change the file and refresh.
        let mut next = Theme::with_preset("monochrome");
        next.radius = 0;
        save_to_path(&path, next).unwrap();
        // Make sure the mtime differs even on coarse filesystems.
        std::thread::sleep(std::time::Duration::from_millis(15));
        save_to_path(&path, next).unwrap();
        let changed = refresh();
        assert!(changed);
        assert_eq!(current().preset, "monochrome");
        assert_eq!(ACCENT(), rgb(255, 255, 255));
        // A corrupt file must fall back to the default, never crash.
        fs::write(&path, "preset = broken\naccent = ???\nradius = -99\n").unwrap();
        let mut changed = refresh();
        if !changed {
            // Same length/time stamp edge: rewrite with a different size.
            fs::write(&path, "preset = broken\naccent = ???\nradius = -99\n\n").unwrap();
            changed = refresh();
        }
        assert!(changed);
        assert_eq!(current(), Theme::default());
        set(Theme::default());
        // SAFETY: serialized by ENV_LOCK for this test.
        unsafe {
            match old {
                Some(value) => std::env::set_var("RIGEL_THEME_FILE", value),
                None => std::env::remove_var("RIGEL_THEME_FILE"),
            }
        }
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
