//! Rigel desktop: top bar, Terminal, Files, Edit and Store windows.
//!
//! The version and edition name come from /etc/os-release, so the same
//! binary shows 0.17 "Arch Base" on Rigel 0.17 and still shows 0.16
//! "Linux Light" when rebuilt for the preserved Alpine image.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::gfx::{
    ACCENT, ACCENT_DIM, BLACK, Canvas, DESKTOP, ERROR, FAINT, FIELD, Font, HAIRLINE,
    HAIRLINE_STRONG, HOVER, INK, MUTED, PANEL, ROW_SELECTED, Rect, SHADOW, SURFACE, TEXT,
    TITLE_BAR, WHITE, char_width, line_height, text_width,
};
use crate::input::{Event, Input, key_to_char};
use crate::pty::PtyShell;
use crate::vt::{self, Cell, Color, CursorStyle, MouseAction, MouseMode, Vt};
use crate::install::Installer;
use crate::laptop::{Laptop, TouchpadOut};
use crate::setup::SetupWizard;
use crate::store::Store;

pub const TOP_HEIGHT: i32 = crate::theme::TOP_BAR_H;
pub const BOTTOM_HEIGHT: i32 = crate::theme::BOTTOM_BAR_H;
pub const TASKBAR_H: i32 = crate::theme::TASK_BAR_H;
pub const TITLE_HEIGHT: i32 = crate::theme::WINDOW_TITLE_H;
const TASKBAR_BUTTON: i32 = 40;
const TASKBAR_GAP: i32 = 6;
const FILES_ROW_H: i32 = 28;
struct DistroInfo {
    is_rigel: bool,
    version: String,
    codename: String,
}

fn os_release_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = value.trim();
        let unquoted = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        if !unquoted.is_empty() {
            return Some(unquoted.to_string());
        }
    }
    None
}

fn distro_info() -> &'static DistroInfo {
    static INFO: OnceLock<DistroInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = os_release_value(&text, "NAME").unwrap_or_default();
        let is_rigel = name == "Rigel";
        let version = if is_rigel {
            os_release_value(&text, "VERSION_ID").unwrap_or_else(|| "0.24".to_string())
        } else {
            "0.24".to_string()
        };
        // Never borrow an edition name from a non-Rigel host's os-release
        // (for example Ubuntu's "noble" during --render-test).
        let codename = if is_rigel {
            os_release_value(&text, "VERSION_CODENAME")
        } else {
            None
        }
        .unwrap_or_else(|| {
            match version.as_str() {
                "0.16" => "Linux Light".to_string(),
                "0.17" => "Arch Base".to_string(),
                "0.18" => "Ready to Code".to_string(),
                "0.19" => "Your Own Machine".to_string(),
                "0.20" => "Real Terminal".to_string(),
                "0.21" => "Store and Browser".to_string(),
                "0.22" => "Laptop Hardware Pass".to_string(),
                "0.23" => "Real Display Session".to_string(),
                "0.24" => "Monochrome".to_string(),
                _ => "Monochrome".to_string(),
            }
        });
        DistroInfo { is_rigel, version, codename }
    })
}

/// Running Rigel version, taken from /etc/os-release on a Rigel system.
pub fn version() -> &'static str {
    &distro_info().version
}

/// Edition name ("Arch Base" for 0.17, "Linux Light" for 0.16).
pub fn codename() -> &'static str {
    &distro_info().codename
}

pub fn edition_title() -> String {
    format!("Rigel {} - {}", version(), codename())
}

/// True when /etc/os-release identifies this system as Rigel.
pub fn is_rigel_distro() -> bool {
    distro_info().is_rigel
}

pub fn log_line(text: &str) {
    println!("{text}");
    let _ = std::io::stdout().flush();
}

/// What a solo (Wayland) Rigel window hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoloMode {
    App(Kind),
    Setup,
    Install,
}

/// Region of a solo Rigel window hit by the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoloHit {
    Body,
    Title,
    Close,
    Minimize,
    Copy,
    Paste,
    ResizeGrip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Terminal,
    Files,
    Edit,
    Store,
    Settings,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Terminal => "Terminal",
            Kind::Files => "Files",
            Kind::Edit => "Edit",
            Kind::Store => "Store",
            Kind::Settings => "Settings",
        }
    }

    fn index(self) -> usize {
        match self {
            Kind::Terminal => 0,
            Kind::Files => 1,
            Kind::Edit => 2,
            Kind::Store => 3,
            Kind::Settings => 4,
        }
    }

    pub const ALL: [Kind; 5] = [Kind::Terminal, Kind::Files, Kind::Edit, Kind::Store, Kind::Settings];
}

// ---------------------------------------------------------------------------
// Terminal
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub start: (usize, usize),
    pub end: (usize, usize),
}

pub struct Terminal {
    pub shell: Option<PtyShell>,
    pub vt: Vt,
    pub sample: bool,
    pub cols: i32,
    pub rows: i32,
    pub spawn_error: Option<String>,
    pub selection: Option<Selection>,
    pub clipboard: String,
    pub selecting: bool,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            shell: None,
            vt: Vt::new(80, 24),
            sample: false,
            cols: 80,
            rows: 24,
            spawn_error: None,
            selection: None,
            clipboard: String::new(),
            selecting: false,
        }
    }

    pub fn start_shell(&mut self) -> Option<i32> {
        match PtyShell::spawn(self.cols.max(20) as u16, self.rows.max(4) as u16) {
            Ok(shell) => {
                let pid = shell.child;
                self.shell = Some(shell);
                self.spawn_error = None;
                log_line(&format!("Rigel Terminal: shell started pid {pid}"));
                Some(pid)
            }
            Err(err) => {
                self.spawn_error = Some(format!("Could not start a shell in a pty: {err}"));
                log_line(&format!("Rigel Terminal: shell failed: {err}"));
                None
            }
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.vt.feed(bytes);
        let responses = self.vt.take_responses();
        if !responses.is_empty() {
            if let Some(shell) = self.shell.as_mut() {
                shell.write_bytes(&responses);
            }
        }
        if !self.selecting {
            self.selection = None;
        }
    }

    pub fn pump(&mut self) -> bool {
        let mut all = Vec::new();
        if let Some(shell) = self.shell.as_mut() {
            all = shell.read_available();
        }
        if !all.is_empty() {
            self.feed(&all);
            return true;
        }
        false
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Some(shell) = self.shell.as_mut() {
            shell.write_bytes(bytes);
        }
    }

    pub fn resize(&mut self, cols: i32, rows: i32) {
        let cols = cols.max(20);
        let rows = rows.max(4);
        if cols != self.cols || rows != self.rows {
            self.cols = cols;
            self.rows = rows;
            self.vt.resize(cols as usize, rows as usize);
            self.selection = None;
            if let Some(shell) = self.shell.as_mut() {
                shell.resize(cols as u16, rows as u16);
            }
        }
    }

    pub fn set_sample(&mut self, lines: Vec<String>) {
        self.sample = true;
        self.vt = Vt::new(self.cols.max(20) as usize, self.rows.max(4) as usize);
        let mut data = Vec::new();
        for line in lines {
            data.extend_from_slice(line.as_bytes());
            data.extend_from_slice(b"\r\n");
        }
        self.vt.feed(&data);
    }

    pub fn dump_text(&self) -> String {
        self.vt.dump_text()
    }

    pub fn state_text(&self) -> String {
        let mouse = match self.vt.mouse_mode() {
            MouseMode::Off => "off",
            MouseMode::Click => "click",
            MouseMode::Drag => "drag",
            MouseMode::Any => "any",
        };
        let style = match self.vt.cursor_style() {
            CursorStyle::Block => "block",
            CursorStyle::Underline => "underline",
            CursorStyle::Bar => "bar",
        };
        let title: String = self.vt.title().chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let clip: String = self.clipboard.replace(['\n', '\r'], " ").chars().take(200).collect();
        format!(
            "COLS={}\nROWS={}\nALT={}\nTITLE={}\nBRACKETED={}\nMOUSE_MODE={}\nSGR_MOUSE={}\nCURSOR_VISIBLE={}\nCURSOR_STYLE={}\nSCROLL_OFFSET={}\nSCROLLBACK={}\nCLIPBOARD={}\n",
            self.vt.cols(),
            self.vt.rows(),
            if self.vt.alt_screen() { 1 } else { 0 },
            title,
            if self.vt.bracketed_paste() { 1 } else { 0 },
            mouse,
            if self.vt.sgr_mouse() { 1 } else { 0 },
            if self.vt.cursor_visible() { 1 } else { 0 },
            style,
            self.vt.scroll_offset(),
            self.vt.scrollback_len(),
            clip,
        )
    }

    pub fn copy_selection(&mut self) -> bool {
        let Some(sel) = self.selection else { return false };
        let text = self.vt.copied_text(sel.start.0, sel.start.1, sel.end.0, sel.end.1);
        if text.is_empty() {
            return false;
        }
        self.clipboard = text.clone();
        log_line(&format!("Rigel Terminal: copied {} bytes", text.len()));
        true
    }

    fn selection_contains(&self, row: usize, col: usize) -> bool {
        let Some(sel) = self.selection else { return false };
        let (sr, sc, er, ec) = if sel.start <= sel.end {
            (sel.start.0, sel.start.1, sel.end.0, sel.end.1)
        } else {
            (sel.end.0, sel.end.1, sel.start.0, sel.start.1)
        };
        if (row, col) < (sr, sc) || (row, col) > (er, ec) {
            return false;
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
    pub size: u64,
}

pub struct Files {
    pub cwd: PathBuf,
    pub entries: Vec<FileEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub message: String,
    pub message_error: bool,
}

impl Files {
    pub fn new(cwd: PathBuf) -> Self {
        let mut files = Self {
            cwd: cwd.clone(),
            entries: Vec::new(),
            selected: 0,
            scroll: 0,
            message: String::new(),
            message_error: false,
        };
        files.open_dir(cwd);
        files
    }

    pub fn open_dir(&mut self, path: PathBuf) {
        match fs::read_dir(&path) {
            Ok(read) => {
                let mut dirs = Vec::new();
                let mut files = Vec::new();
                for entry in read.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') {
                        continue;
                    }
                    let full = entry.path();
                    let meta = match entry.metadata() {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
                    let item = FileEntry {
                        name,
                        path: full,
                        is_dir: meta.is_dir(),
                        is_parent: false,
                        size: if meta.is_dir() { 0 } else { meta.len() },
                    };
                    if item.is_dir {
                        dirs.push(item);
                    } else {
                        files.push(item);
                    }
                }
                dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                let mut entries = Vec::new();
                if let Some(parent) = path.parent() {
                    if path != Path::new("/") {
                        entries.push(FileEntry {
                            name: "..".to_string(),
                            path: parent.to_path_buf(),
                            is_dir: true,
                            is_parent: true,
                            size: 0,
                        });
                    }
                }
                entries.extend(dirs);
                entries.extend(files);
                self.cwd = path;
                self.entries = entries;
                self.selected = 0;
                self.scroll = 0;
                self.message.clear();
                self.message_error = false;
            }
            Err(err) => {
                self.message = format!("Cannot open {}: {}", path.display(), err);
                self.message_error = true;
            }
        }
    }

    pub fn refresh(&mut self) {
        let cwd = self.cwd.clone();
        let selected = self.selected;
        self.open_dir(cwd);
        if selected < self.entries.len() {
            self.selected = selected;
        }
    }

    pub fn move_selection(&mut self, delta: i32, visible_rows: usize) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() as i32 - 1;
        let next = (self.selected as i32 + delta).clamp(0, last) as usize;
        self.selected = next;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if visible_rows > 0 && self.selected >= self.scroll + visible_rows {
            self.scroll = self.selected + 1 - visible_rows;
        }
    }

    pub fn set_sample(&mut self) {
        self.cwd = PathBuf::from("/home/rigel");
        self.entries = vec![
            FileEntry { name: "..".into(), path: PathBuf::from("/home"), is_dir: true, is_parent: true, size: 0 },
            FileEntry { name: "projects".into(), path: PathBuf::from("/home/rigel/projects"), is_dir: true, is_parent: false, size: 0 },
            FileEntry { name: "hello.sh".into(), path: PathBuf::from("/home/rigel/hello.sh"), is_dir: false, is_parent: false, size: 62 },
            FileEntry { name: "notes.txt".into(), path: PathBuf::from("/home/rigel/notes.txt"), is_dir: false, is_parent: false, size: 184 },
            FileEntry { name: "README.txt".into(), path: PathBuf::from("/home/rigel/README.txt"), is_dir: false, is_parent: false, size: 310 },
        ];
        self.selected = 0;
        self.scroll = 0;
        self.message = "5 items".into();
        self.message_error = false;
    }
}

// ---------------------------------------------------------------------------
// Edit
// ---------------------------------------------------------------------------

pub struct EditBuffer {
    pub path: PathBuf,
    pub lines: Vec<Vec<char>>,
    pub row: usize,
    pub col: usize,
    pub modified: bool,
    pub scroll: usize,
    pub message: String,
    pub message_error: bool,
}

impl EditBuffer {
    pub fn from_text(path: PathBuf, text: &str) -> Self {
        let mut lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
        if lines.is_empty() {
            lines.push(Vec::new());
        }
        Self {
            path,
            lines,
            row: 0,
            col: 0,
            modified: false,
            scroll: 0,
            message: String::new(),
            message_error: false,
        }
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
        if meta.is_dir() {
            return Err(format!("{} is a folder", path.display()));
        }
        if meta.len() > 512 * 1024 {
            return Err(format!("{} is too large for Edit (limit 512 KiB)", path.display()));
        }
        let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
        if bytes.contains(&0) {
            return Err(format!("{} looks like a binary file", path.display()));
        }
        let text = String::from_utf8_lossy(&bytes).to_string();
        let mut edit = Self::from_text(path.to_path_buf(), &text);
        edit.message = format!("Opened {} ({} bytes)", path.display(), bytes.len());
        Ok(edit)
    }

    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn insert_char(&mut self, ch: char) {
        let row = self.row.min(self.lines.len() - 1);
        let col = self.col.min(self.lines[row].len());
        self.lines[row].insert(col, ch);
        self.col = col + 1;
        self.modified = true;
        self.message.clear();
    }

    pub fn insert_newline(&mut self) {
        let row = self.row.min(self.lines.len() - 1);
        let col = self.col.min(self.lines[row].len());
        let rest = self.lines[row].split_off(col);
        self.lines.insert(row + 1, rest);
        self.row = row + 1;
        self.col = 0;
        self.modified = true;
        self.message.clear();
    }

    pub fn backspace(&mut self) {
        if self.col > 0 {
            let row = self.row.min(self.lines.len() - 1);
            self.col -= 1;
            self.lines[row].remove(self.col);
            self.modified = true;
            self.message.clear();
        } else if self.row > 0 {
            let row = self.row.min(self.lines.len() - 1);
            let current = self.lines.remove(row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(current);
            self.modified = true;
            self.message.clear();
        }
    }

    pub fn delete(&mut self) {
        let row = self.row.min(self.lines.len() - 1);
        if self.col < self.lines[row].len() {
            self.lines[row].remove(self.col);
            self.modified = true;
            self.message.clear();
        } else if row + 1 < self.lines.len() {
            let next = self.lines.remove(row + 1);
            self.lines[row].extend(next);
            self.modified = true;
            self.message.clear();
        }
    }

    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].len();
        }
    }

    pub fn move_right(&mut self) {
        let row = self.row.min(self.lines.len() - 1);
        if self.col < self.lines[row].len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(self.lines[self.row].len());
        }
    }

    pub fn move_down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(self.lines[self.row].len());
        }
    }

    pub fn home(&mut self) {
        self.col = 0;
    }

    pub fn end(&mut self) {
        let row = self.row.min(self.lines.len() - 1);
        self.col = self.lines[row].len();
    }

    pub fn save(&mut self) -> Result<usize, String> {
        let text = self.text();
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {}", parent.display(), e))?;
            }
        }
        fs::write(&self.path, text.as_bytes()).map_err(|e| format!("Cannot save {}: {}", self.path.display(), e))?;
        self.modified = false;
        let bytes = text.len();
        self.message = format!("Saved {} ({} bytes)", self.path.display(), bytes);
        self.message_error = false;
        log_line(&format!("Rigel Edit: saved {} ({} bytes)", self.path.display(), bytes));
        Ok(bytes)
    }

    pub fn set_sample(&mut self, text: &str) {
        let mut edit = Self::from_text(PathBuf::from("/home/rigel/notes.txt"), text);
        edit.message = "Ready. Ctrl+S saves to /home/rigel/notes.txt".into();
        *self = edit;
    }
}

// ---------------------------------------------------------------------------
// Desktop application
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct WindowState {
    rect: Rect,
    open: bool,
}

pub struct App {
    pub width: i32,
    pub height: i32,
    windows: [WindowState; 5],
    z: Vec<Kind>,
    focus: Kind,
    dragging: Option<(Kind, i32, i32)>,
    resizing: Option<(Kind, i32, i32)>,
    terminal_mouse_down: bool,
    pub terminal: Terminal,
    pub files: Files,
    pub edit: EditBuffer,
    pub input: Option<Input>,
    shift: bool,
    ctrl: bool,
    alt: bool,
    started: Instant,
    last_clock: u64,
    pub net_on: bool,
    pub net_message: String,
    pub net_message_error: bool,
    pub dirty: bool,
    files_click: Option<(usize, Instant)>,
    pub quit: bool,
    default_path: PathBuf,
    pub setup: SetupWizard,
    pub installer: Installer,
    pub store: Store,
    pub laptop: Laptop,
    lid_closed: bool,
    terminal_dump_seen: Option<String>,
    terminal_state_seen: Option<String>,
    laptop_state_seen: Option<String>,
    solo: Option<SoloMode>,
    ptr_x: i32,
    ptr_y: i32,
    pub minimize_request: bool,
    pub launch_install: bool,
    pub focus_request: bool,
    start_menu: bool,
}

/// Store window sits on the same 32 px outer grid as the desktop windows.
fn store_rect(width: i32, height: i32) -> Rect {
    if width >= 1000 {
        let margin = 32;
        let top = 64;
        let bottom = height - crate::theme::BOTTOM_BAR_H - 16;
        Rect::new(margin, top, width - margin * 2, (bottom - top).max(360))
    } else {
        Rect::new(12, 56, (width - 24).max(320), (height - 96).max(300))
    }
}

fn layout_for(width: i32, height: i32) -> [Rect; 5] {
    let store = store_rect(width, height);
    let top = 64;
    let bottom = height - crate::theme::BOTTOM_BAR_H - 16;
    if width >= 1200 && height <= 760 {
        let gap = 16;
        let margin = 32;
        let half = (width - margin * 2 - gap) / 2;
        let upper_h = 360;
        let lower_y = top + upper_h + gap;
        let lower_w = (width - 320).min(960);
        [
            Rect::new(margin, top, half, upper_h),
            Rect::new(margin + half + gap, top, half, upper_h),
            Rect::new((width - lower_w) / 2, lower_y, lower_w, (bottom - lower_y).max(160)),
            store,
            store,
        ]
    } else if width >= 900 {
        let gap = 16;
        let margin = 24;
        let half = (width - margin * 2 - gap) / 2;
        let upper_h = 356;
        let lower_y = top + upper_h + gap;
        let lower_w = (width - 128).max(480);
        [
            Rect::new(margin, top, half, upper_h),
            Rect::new(margin + half + gap, top, half, upper_h),
            Rect::new((width - lower_w) / 2, lower_y, lower_w, (bottom - lower_y).max(140)),
            store,
            store,
        ]
    } else {
        // Typical 1024x768 / 800x600 fallback.
        let small = width < 900;
        if small {
            [
                Rect::new(12, 62, (width - 24).max(320), 220),
                Rect::new(12, 296, (width - 24).max(320), 200),
                Rect::new(12, 510, (width - 24).max(320), (height - 548).max(120)),
                store,
                store,
            ]
        } else {
            [
                Rect::new(24, 66, 560, 336),
                Rect::new(604, 66, width - 628, 336),
                Rect::new(80, 420, width - 160, (height - 470).max(140)),
                store,
                store,
            ]
        }
    }
}

/// Paints the active theme wallpaper (used by the framebuffer desktop, the
/// Wayland wallpaper PNG and the `--render-wallpaper` mode). The gradient and
/// soft accent glow are cached per theme generation.
fn paint_wallpaper(canvas: &mut Canvas) {
    crate::gfx::paint_wallpaper(canvas);
}

/// Returns a full mono Rigel wallpaper canvas.
pub fn wallpaper_backdrop(width: usize, height: usize) -> Canvas {
    let mut canvas = Canvas::new(width.max(320), height.max(240));
    paint_wallpaper(&mut canvas);
    canvas
}

fn default_home() -> PathBuf {
    // Prefer the logged-in user's HOME. On the live ISO this is /home/rigel;
    // on an installed system it is the chosen user's home (for example
    // /home/rigeluser), so the wizard skip check, Files and Edit all use it.
    if let Ok(home) = std::env::var("HOME") {
        let home = home.trim();
        if !home.is_empty() && Path::new(home).is_dir() {
            return PathBuf::from(home);
        }
    }
    if Path::new("/home/rigel").is_dir() {
        return PathBuf::from("/home/rigel");
    }
    // Running as root (the normal guest boot): prepare a friendly home folder.
    if let Ok(meta) = fs::metadata("/root") {
        if meta.is_dir() && unsafe { libc_geteuid() } == 0 {
            let home = PathBuf::from("/home/rigel");
            if fs::create_dir_all(&home).is_ok() {
                let notes = home.join("notes.txt");
                if !notes.exists() {
                    let _ = fs::write(
                        &notes,
                        format!(
                            "Welcome to Rigel {}!\n\nThis is the Edit app. Type here, then press Ctrl+S to save.\nThe Terminal runs real Linux commands in a shell.\n",
                            version()
                        ),
                    );
                }
                let hello = home.join("hello.sh");
                if !hello.exists() {
                    let _ = fs::write(
                        &hello,
                        format!("#!/bin/sh\necho \"Hello from Rigel {}!\"\n", version()),
                    );
                    let _ = fs::set_permissions(&hello, fs::Permissions::from_mode(0o755));
                }
                let readme = home.join("README.txt");
                if !readme.exists() {
                    let _ = fs::write(
                        &readme,
                        format!(
                            "{}\n\nDesktop: Terminal, Files and Edit in the top bar.\nNetwork is OFF by default. Use the NET OFF badge or /usr/sbin/rigel-net on.\n",
                            edition_title()
                        ),
                    );
                }
                return home;
            }
        }
    }
    if Path::new("/root").is_dir() {
        return PathBuf::from("/root");
    }
    PathBuf::from("/")
}

unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}

fn read_network_state() -> bool {
    // Any non-loopback interface with IFF_UP set means the user turned the
    // network on. This covers eth0 and predictable names such as ens3/enp0s3.
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "lo" {
            continue;
        }
        let flags_path = entry.path().join("flags");
        if let Ok(flags) = fs::read_to_string(flags_path) {
            if let Ok(value) = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16) {
                if (value & 1) != 0 {
                    return true;
                }
            }
        }
    }
    false
}

impl App {
    pub fn new_live(width: i32, height: i32, open_windows: bool) -> Self {
        let home = default_home();
        let notes = home.join("notes.txt");
        let edit = EditBuffer::open(&notes).unwrap_or_else(|msg| {
            let mut e = EditBuffer::from_text(notes.clone(), "");
            e.message = msg;
            e.message_error = true;
            e
        });
        let input = Input::open(width, height);
        let mut app = Self::base(width, height, home.clone(), Terminal::new(), Files::new(home.clone()), edit);
        app.input = Some(input);
        app.net_on = read_network_state();
        app.net_message = if app.net_on {
            "Network: on (turned on by the user)".into()
        } else {
            "Network: off (no DHCP, no traffic)".into()
        };
        if open_windows {
            app.open_kind(Kind::Terminal);
            app.open_kind(Kind::Files);
            app.open_kind(Kind::Edit);
            app.focus = Kind::Terminal;
            app.z = vec![Kind::Files, Kind::Edit, Kind::Terminal];
        }
        app.store.set_network(app.net_on);
        app
    }

    pub fn new_render(width: i32, height: i32) -> Self {
        let mut terminal = Terminal::new();
        terminal.set_sample(vec![
            edition_title(),
            "a private OS for people who code.".into(),
            String::new(),
            "rigel:~$ uname -a".into(),
            "Linux rigel 7.x x86_64 GNU/Linux".into(),
            "rigel:~$ cat /etc/os-release".into(),
            "NAME=\"Rigel\"".into(),
            format!("PRETTY_NAME=\"Rigel {}\"", version()),
            "ID=rigel".into(),
            "ID_LIKE=arch".into(),
            "rigel:~$ echo hello | tr a-z A-Z".into(),
            "HELLO".into(),
        ]);
        let mut files = Files::new(PathBuf::from("/"));
        files.set_sample();
        let mut edit = EditBuffer::from_text(PathBuf::from("/home/rigel/notes.txt"), "");
        edit.set_sample(&format!(
            "Welcome to Rigel {}!\n\nThis is the Edit app. Type here, then press Ctrl+S to save.\nThe Terminal runs real Linux commands in a shell.\n",
            version()
        ));
        let mut app = Self::base(
            width,
            height,
            PathBuf::from("/home/rigel"),
            terminal,
            files,
            edit,
        );
        app.net_on = false;
        app.net_message = "Network: off (no DHCP, no traffic)".into();
        app.open_kind(Kind::Terminal);
        app.open_kind(Kind::Files);
        app.open_kind(Kind::Edit);
        app.focus = Kind::Terminal;
        app.z = vec![Kind::Files, Kind::Edit, Kind::Terminal];
        app
    }

    fn base(width: i32, height: i32, home: PathBuf, terminal: Terminal, files: Files, edit: EditBuffer) -> Self {
        let rects = layout_for(width, height);
        let setup = SetupWizard::new(&home);
        let installer = Installer::new(&home);
        let store = Store::new(&home);
        let laptop = Laptop::new(&home);
        let windows = [
            WindowState { rect: rects[0], open: true },
            WindowState { rect: rects[1], open: true },
            WindowState { rect: rects[2], open: true },
            WindowState { rect: rects[3], open: false },
            WindowState { rect: rects[4], open: false },
        ];
        let default_path = home.join("notes.txt");
        Self {
            width,
            height,
            windows,
            z: vec![Kind::Terminal],
            focus: Kind::Terminal,
            dragging: None,
            resizing: None,
            terminal_mouse_down: false,
            terminal,
            files,
            edit,
            input: None,
            shift: false,
            ctrl: false,
            alt: false,
            started: Instant::now(),
            last_clock: 0,
            net_on: false,
            net_message: String::new(),
            net_message_error: false,
            dirty: true,
            files_click: None,
            quit: false,
            default_path,
            setup,
            installer,
            store,
            laptop,
            lid_closed: false,
            terminal_dump_seen: None,
            terminal_state_seen: None,
            laptop_state_seen: None,
            solo: None,
            ptr_x: 0,
            ptr_y: 0,
            minimize_request: false,
            launch_install: false,
            focus_request: false,
            start_menu: false,
        }
    }

    /// Build an App that hosts exactly one Rigel app in its own window.
    /// The window fills the whole canvas; the Rigel title bar and body are
    /// drawn by the same code as the framebuffer desktop.
    pub fn new_solo(mode: SoloMode, width: i32, height: i32) -> Self {
        let home = default_home();
        let notes = home.join("notes.txt");
        let edit = EditBuffer::open(&notes).unwrap_or_else(|msg| {
            let mut e = EditBuffer::from_text(notes.clone(), "");
            e.message = msg;
            e.message_error = true;
            e
        });
        let mut app = Self::base(
            width,
            height,
            home.clone(),
            Terminal::new(),
            Files::new(home),
            edit,
        );
        app.net_on = read_network_state();
        app.net_message = if app.net_on {
            "Network: on (turned on by the user)".into()
        } else {
            "Network: off (no DHCP, no traffic)".into()
        };
        app.solo = Some(mode);
        for k in Kind::ALL {
            app.windows[k.index()].open = false;
        }
        if let SoloMode::App(kind) = mode {
            app.windows[kind.index()] = WindowState {
                rect: Rect::new(0, 0, width.max(320), height.max(240)),
                open: true,
            };
            app.z = vec![kind];
            app.focus = kind;
        }
        app.store.set_network(app.net_on);
        app
    }

    pub fn solo_kind(&self) -> Option<Kind> {
        match self.solo {
            Some(SoloMode::App(kind)) => Some(kind),
            _ => None,
        }
    }

    /// Load a file into the Edit app (solo window mode).
    pub fn load_edit_file(&mut self, path: &Path) -> Result<(), String> {
        self.edit = EditBuffer::open(path)?;
        self.dirty = true;
        Ok(())
    }

    /// Draw the single hosted app for a solo window.
    pub fn draw_solo(&mut self) -> Canvas {
        let mode = self.solo.unwrap_or(SoloMode::App(self.focus));
        let mut canvas = Canvas::new(self.width.max(320) as usize, self.height.max(240) as usize);
        match mode {
            SoloMode::Setup => {
                canvas.fill(DESKTOP());
                self.setup.draw(&mut canvas);
            }
            SoloMode::Install => {
                canvas.fill(DESKTOP());
                self.installer.draw(&mut canvas);
            }
            SoloMode::App(kind) => {
                // Size the app window to the canvas the host gave us: the
                // Wayland host resizes it when the toplevel is resized.
                let w = self.width.max(320);
                let h = self.height.max(240);
                self.windows[kind.index()].rect = Rect::new(0, 0, w, h);
                if kind == Kind::Terminal {
                    self.sync_terminal_size();
                }
                canvas.fill(DESKTOP());
                self.draw_window(&mut canvas, kind, None);
            }
        }
        canvas
    }

    /// Open (or deliberately skip) the setup wizard at desktop startup.
    pub fn init_setup(&mut self, force: bool) {
        if self.setup.auto_open(force) {
            self.dirty = true;
        }
    }

    /// Open the Install Rigel wizard and hide the setup wizard behind it.
    pub fn open_installer(&mut self) {
        if self.setup.open {
            self.setup.open = false;
            log_line("Rigel Setup: closed (installer opened)");
        }
        self.installer.open_fresh();
        self.dirty = true;
    }

    /// Poll setup/install helper logs, reopen requests, network state and the
    /// documented Terminal dump test hook. Returns true on a redraw.
    pub fn poll_hooks(&mut self) -> bool {
        let mut changed = false;
        // Live ricing: reload ~/.config/rigel/theme.conf when Settings saves it.
        if crate::theme::refresh() {
            changed = true;
        }
        // Each Rigel app runs in its own process in the Wayland session. A
        // helper file such as ~/.config/rigel/reopen or store-reopen must be
        // answered only by the app it belongs to; otherwise another app
        // consumes the request and focuses the wrong window.
        let single = self.solo.is_none();
        let owns_setup = single || matches!(self.solo, Some(SoloMode::Setup));
        let owns_install = single || matches!(self.solo, Some(SoloMode::Install));
        let owns_store = single || matches!(self.solo, Some(SoloMode::App(Kind::Store)));
        if owns_setup {
            if self.setup.tick() {
                changed = true;
            }
            if self.setup.just_reopened {
                self.setup.just_reopened = false;
                self.focus_request = true;
                changed = true;
            }
            if self.setup.install_requested {
                self.setup.install_requested = false;
                if matches!(self.solo, Some(SoloMode::Setup)) {
                    // In the Wayland session the installer is its own window.
                    self.launch_install = true;
                    if self.setup.open {
                        self.setup.open = false;
                        log_line("Rigel Setup: closed (installer opened)");
                    }
                } else {
                    self.open_installer();
                }
                changed = true;
            }
        }
        if owns_install {
            let installer_was_open = self.installer.open;
            if self.installer.tick() {
                changed = true;
            }
            if self.installer.just_reopened {
                self.installer.just_reopened = false;
                self.focus_request = true;
                changed = true;
            }
            if single && !installer_was_open && self.installer.open && self.setup.open {
                self.setup.open = false;
                log_line("Rigel Setup: closed (installer opened)");
                changed = true;
            }
        }
        if self.laptop.tick() {
            changed = true;
        }
        let net = read_network_state();
        if net != self.net_on {
            self.net_on = net;
            self.store.set_network(net);
            changed = true;
        }
        if owns_store {
            if self.store.take_reopen_request() {
                self.open_kind(Kind::Store);
                self.focus_request = true;
                changed = true;
            }
            if self.store.tick(self.net_on) {
                changed = true;
            }
        }
        // Only the Terminal app (or the single-process framebuffer desktop)
        // owns the Terminal grid; the other Rigel app processes must not
        // answer the Terminal test hooks with their empty grids.
        let terminal_hooks =
            self.solo.is_none() || matches!(self.solo, Some(SoloMode::App(Kind::Terminal)));
        if terminal_hooks {
        let request = Path::new("/tmp/rigel-terminal-dump.request");
        if request.exists() {
            let content = fs::read_to_string(request).unwrap_or_default();
            let already = self.terminal_dump_seen.as_deref() == Some(content.as_str());
            if !already {
                let text = self.terminal.dump_text();
                if fs::write("/tmp/rigel-terminal-dump.txt", text).is_ok() {
                    log_line("Rigel Terminal: dump written");
                }
                changed = true;
            }
            // The live user can remove its own request. If root created it in
            // sticky /tmp, remember its content so it is handled only once.
            if fs::remove_file(request).is_ok() {
                self.terminal_dump_seen = None;
            } else {
                self.terminal_dump_seen = Some(content);
            }
        }
        let state_request = Path::new("/tmp/rigel-terminal-state.request");
        if state_request.exists() {
            let content = fs::read_to_string(state_request).unwrap_or_default();
            let already = self.terminal_state_seen.as_deref() == Some(content.as_str());
            if !already {
                let text = self.terminal.state_text();
                if fs::write("/tmp/rigel-terminal-state.txt", text).is_ok() {
                    log_line("Rigel Terminal: state written");
                }
                changed = true;
            }
            if fs::remove_file(state_request).is_ok() {
                self.terminal_state_seen = None;
            } else {
                self.terminal_state_seen = Some(content);
            }
        }
        }
        // In the framebuffer desktop the single App answers the laptop state
        // hook; in the Wayland session the panel process does it (see panel.rs).
        if self.solo.is_none() {
            let laptop_request = Path::new("/tmp/rigel-laptop-state.request");
            if laptop_request.exists() {
                let content = fs::read_to_string(laptop_request).unwrap_or_default();
                let already = self.laptop_state_seen.as_deref() == Some(content.as_str());
                if !already {
                    let text = self.laptop.state_text();
                    if fs::write("/tmp/rigel-laptop-state.txt", text).is_ok() {
                        log_line("Rigel laptop: state written");
                    }
                    changed = true;
                }
                if fs::remove_file(laptop_request).is_ok() {
                    self.laptop_state_seen = None;
                } else {
                    self.laptop_state_seen = Some(content);
                }
            }
        }
        changed
    }

    pub fn start_terminal(&mut self) {
        if self.terminal.shell.is_none() && !self.terminal.sample {
            let pid = self.terminal.start_shell();
            if let Some(pid) = pid {
                self.net_message = format!("Terminal shell pid {pid}");
            }
        }
        self.sync_terminal_size();
    }

    pub fn open_kind(&mut self, kind: Kind) {
        let idx = kind.index();
        if !self.windows[idx].open {
            self.windows[idx].open = true;
            let rect = layout_for(self.width, self.height)[idx];
            self.windows[idx].rect = rect;
        }
        self.z.retain(|k| *k != kind);
        self.z.push(kind);
        self.focus = kind;
        if kind == Kind::Terminal {
            self.start_terminal();
        }
        if kind == Kind::Store {
            self.store.set_network(self.net_on);
            self.store.on_open();
        }
        if kind == Kind::Settings {
            self.laptop.open_settings();
            self.net_on = read_network_state();
            self.store.set_network(self.net_on);
        }
        self.dirty = true;
    }

    fn focus_kind(&mut self, kind: Kind) {
        if self.windows[kind.index()].open {
            self.focus = kind;
            self.z.retain(|k| *k != kind);
            self.z.push(kind);
            self.dirty = true;
        }
    }

    fn close_kind(&mut self, kind: Kind) {
        self.windows[kind.index()].open = false;
        self.z.retain(|k| *k != kind);
        if self.focus == kind {
            if let Some(last) = self.z.last() {
                self.focus = *last;
            }
        }
        self.dirty = true;
    }

    fn window(&self, kind: Kind) -> &WindowState {
        &self.windows[kind.index()]
    }

    fn window_mut(&mut self, kind: Kind) -> &mut WindowState {
        &mut self.windows[kind.index()]
    }

    fn body_of(win: &WindowState) -> Rect {
        Rect::new(win.rect.x, win.rect.y + TITLE_HEIGHT, win.rect.w, win.rect.h - TITLE_HEIGHT)
    }

    fn close_rect(win: &WindowState) -> Rect {
        Rect::new(win.rect.right() - 34, win.rect.y + 5, 24, 24)
    }

    fn min_rect(win: &WindowState) -> Rect {
        Rect::new(win.rect.right() - 56, win.rect.y + 4, 22, 22)
    }

    fn sync_terminal_size(&mut self) {
        let win = &self.windows[Kind::Terminal.index()];
        if !win.open {
            return;
        }
        let inner = Self::body_of(win).inset(12, 12);
        let cw = char_width(Font::Body).max(1);
        let lh = line_height(Font::Body).max(1);
        let cols = (inner.w.max(200) / cw).max(20);
        let rows = (inner.h.max(72) / lh).max(4);
        self.terminal.resize(cols, rows);
    }

    fn copy_button_rect(win: &WindowState) -> Rect {
        let close = Self::close_rect(win);
        Rect::new(close.x - 90, win.rect.y + 5, 46, 20)
    }

    fn paste_button_rect(win: &WindowState) -> Rect {
        let close = Self::close_rect(win);
        Rect::new(close.x - 142, win.rect.y + 5, 48, 20)
    }

    /// Hit test used by the Wayland window host on the Rigel-drawn title bar.
    pub fn solo_hit(&self, x: i32, y: i32) -> SoloHit {
        let Some(SoloMode::App(kind)) = self.solo else {
            return SoloHit::Body;
        };
        let win = self.windows[kind.index()].clone();
        if Self::close_rect(&win).contains(x, y) {
            return SoloHit::Close;
        }
        if Self::min_rect(&win).contains(x, y) {
            return SoloHit::Minimize;
        }
        if Self::resize_grip_rect(&win).contains(x, y) {
            return SoloHit::ResizeGrip;
        }
        if kind == Kind::Terminal {
            if Self::copy_button_rect(&win).contains(x, y) {
                return SoloHit::Copy;
            }
            if Self::paste_button_rect(&win).contains(x, y) {
                return SoloHit::Paste;
            }
        }
        if y < win.rect.y + TITLE_HEIGHT {
            return SoloHit::Title;
        }
        SoloHit::Body
    }

    /// Pointer press from the Wayland window host, relative to the window.
    pub fn gtk_pointer_down(&mut self, x: i32, y: i32) {
        self.ptr_x = x;
        self.ptr_y = y;
        self.mouse_press(x, y);
    }

    fn focus_for_pointer(&self) -> Kind {
        match self.solo {
            Some(SoloMode::App(kind)) => kind,
            _ => self.focus,
        }
    }

    /// Pointer motion while a button is held (terminal selection / mouse report).
    pub fn gtk_pointer_move(&mut self, x: i32, y: i32) {
        self.ptr_x = x;
        self.ptr_y = y;
        let kind = self.focus_for_pointer();
        if kind != Kind::Terminal {
            return;
        }
        let win = self.windows[Kind::Terminal.index()].clone();
        if !win.open {
            return;
        }
        if self.terminal.selecting {
            if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                if let Some(sel) = self.terminal.selection.as_mut() {
                    sel.end = (row, col);
                }
                self.dirty = true;
            }
            return;
        }
        if self.terminal_mouse_down
            && matches!(self.terminal.vt.mouse_mode(), MouseMode::Drag | MouseMode::Any)
        {
            if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                if let Some(seq) = self.terminal.vt.mouse_sequence(MouseAction::Motion(0), col, row)
                {
                    self.terminal.write(&seq);
                    self.dirty = true;
                }
            }
        }
    }

    /// Pointer button release from the Wayland window host.
    pub fn gtk_pointer_up(&mut self, x: i32, y: i32) {
        self.ptr_x = x;
        self.ptr_y = y;
        if self.terminal.selecting {
            self.terminal.selecting = false;
        }
        if self.terminal_mouse_down {
            self.terminal_mouse_down = false;
            let win = self.windows[Kind::Terminal.index()].clone();
            if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                if let Some(seq) = self.terminal.vt.mouse_sequence(MouseAction::Up(0), col, row) {
                    self.terminal.write(&seq);
                }
            }
        }
        self.dragging = None;
        self.resizing = None;
        if let Some(input) = self.input.as_mut() {
            input.left_down = false;
        }
        self.dirty = true;
    }

    /// Keyboard event from the Wayland window host. `code` is a Linux evdev
    /// key code; modifier state comes from the toolkit.
    pub fn gtk_key(&mut self, code: u16, shift: bool, ctrl: bool, alt: bool, value: i32) {
        // Modifier keys themselves: state is taken from the toolkit on the
        // next non-modifier key, and the legacy handlers only need the state.
        if matches!(code, 42 | 54 | 29 | 97 | 56 | 100 | 58) {
            return;
        }
        self.shift = shift;
        self.ctrl = ctrl;
        self.alt = alt;
        self.handle_key_event(code, value);
    }

    fn resize_grip_rect(win: &WindowState) -> Rect {
        Rect::new(win.rect.right() - 20, win.rect.bottom() - 20, 20, 20)
    }

    fn terminal_grid_layout(win: &WindowState) -> (Rect, i32, i32) {
        let inner = Self::body_of(win).inset(12, 12);
        let cw = char_width(Font::Body).max(1);
        let lh = line_height(Font::Body).max(1);
        (inner, cw, lh)
    }

    fn terminal_cell_at(&self, win: &WindowState, x: i32, y: i32) -> Option<(usize, usize)> {
        let (inner, cw, lh) = Self::terminal_grid_layout(win);
        if x < inner.x || y < inner.y {
            return None;
        }
        let col = ((x - inner.x) / cw).max(0) as usize;
        let row = ((y - inner.y) / lh).max(0) as usize;
        let cols = self.terminal.vt.cols();
        let rows = self.terminal.vt.rows();
        if col >= cols || row >= rows {
            return None;
        }
        Some((col, row))
    }

    fn terminal_copy(&mut self) {
        self.terminal.copy_selection();
        self.dirty = true;
    }

    fn terminal_paste(&mut self) {
        if self.terminal.clipboard.is_empty() {
            return;
        }
        let bytes = self.terminal.vt.paste_bytes(&self.terminal.clipboard);
        self.terminal.write(&bytes);
        self.dirty = true;
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub fn clock_string(&self) -> String {
        let secs = self.uptime_secs();
        format!("up {:02}:{:02}", secs / 60, secs % 60)
    }

    pub fn toggle_network(&mut self) {
        let target = if self.net_on { "off" } else { "on" };
        let program = "/usr/sbin/rigel-net";
        let result = if unsafe { libc_geteuid() } == 0 {
            Command::new(program).arg(target).output()
        } else {
            Command::new("sudo").args(["-n", program, target]).output()
        };
        match result {
            Ok(output) => {
                let status = output.status.success();
                self.net_on = read_network_state();
                if status && target == "on" {
                    self.net_on = true;
                }
                if status && target == "off" {
                    self.net_on = false;
                }
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if status {
                    self.net_message_error = false;
                    self.net_message = if stdout.is_empty() {
                        format!("Network turned {target}")
                    } else {
                        stdout
                    };
                } else {
                    self.net_message_error = true;
                    self.net_message = if stderr.is_empty() {
                        format!("rigel-net {target} failed")
                    } else {
                        stderr
                    };
                }
            }
            Err(err) => {
                self.net_message_error = true;
                self.net_message = format!("Network helper {program} is not available: {err}");
            }
        }
        if self.net_message_error {
            log_line(&format!("Rigel network: error: {}", self.net_message));
        } else {
            log_line(&format!("Rigel network: {}", if self.net_on { "NET ON" } else { "NET OFF" }));
        }
        self.dirty = true;
    }

    /// Notice a touchpad discovered by input hotplug and log it once.
    pub fn sync_input_state(&mut self) {
        let found = self.input.as_ref().and_then(|input| {
            if input.touchpad_found {
                Some(input.touchpad_name.clone().unwrap_or_else(|| "Touchpad".to_string()))
            } else {
                None
            }
        });
        if let Some(name) = found {
            if !self.laptop.touchpad_found || self.laptop.touchpad_name.as_deref() != Some(name.as_str()) {
                self.laptop.touchpad_found = true;
                self.laptop.touchpad_name = Some(name.clone());
                log_line(&format!("Rigel touchpad: detected {name}"));
                self.dirty = true;
            }
        }
    }

    pub fn handle_touchpad_event(&mut self, event: &Event) {
        if self.laptop.locked {
            return;
        }
        if event.kind == 1 && (event.code == 0x110 || event.code == 0x111 || event.code == 0x112) {
            self.handle_pointer_event(event);
            return;
        }
        let cfg = self.laptop.touchpad.clone();
        let outs = if let Some(input) = self.input.as_mut() {
            self.laptop.gestures.handle(
                event,
                &cfg,
                &mut input.mouse_x,
                &mut input.mouse_y,
                self.width,
                self.height,
            )
        } else {
            Vec::new()
        };
        let (mx, my) = self
            .input
            .as_ref()
            .map(|input| (input.mouse_x, input.mouse_y))
            .unwrap_or((0, 0));
        for out in outs {
            match out {
                TouchpadOut::Tap(x, y) => {
                    log_line(&format!("Rigel touchpad: tap click at {x},{y}"));
                    let down = Event { kind: 1, code: 0x110, value: 1 };
                    self.handle_pointer_event(&down);
                    let up = Event { kind: 1, code: 0x110, value: 0 };
                    self.handle_pointer_event(&up);
                }
                TouchpadOut::Scroll(delta) => {
                    log_line(&format!(
                        "Rigel touchpad: two-finger scroll delta={delta} natural={}",
                        if cfg.natural_scroll { 1 } else { 0 }
                    ));
                    self.terminal_wheel(mx, my, delta);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn handle_switch_event(&mut self, code: u16, value: i32) {
        // EV_SW code 0 = SW_LID. 1 means the lid is closed.
        if code != 0 {
            return;
        }
        if value == 1 {
            if self.lid_closed {
                return;
            }
            self.lid_closed = true;
            log_line("Rigel power: lid closed");
            self.laptop.suspend();
            log_line("Rigel power: resumed; screen locked");
            self.net_on = read_network_state();
            self.dirty = true;
        } else if value == 0 {
            self.lid_closed = false;
        }
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    pub fn draw(&mut self) -> Canvas {
        if self.solo.is_some() {
            return self.draw_solo();
        }
        self.sync_terminal_size();
        let mut canvas = Canvas::new(self.width.max(320) as usize, self.height.max(240) as usize);
        self.draw_wallpaper(&mut canvas);
        // Backdrop copy used to restore rounded window corners after content.
        let mut wallpaper = Canvas::new(canvas.width, canvas.height);
        paint_wallpaper(&mut wallpaper);
        self.draw_taskbar(&mut canvas);
        let z = self.z.clone();
        for kind in z {
            if self.windows[kind.index()].open {
                self.draw_window(&mut canvas, kind, Some(&wallpaper));
            }
        }
        if self.start_menu {
            self.draw_start_menu(&mut canvas);
        }
        self.setup.draw(&mut canvas);
        self.installer.draw(&mut canvas);
        self.laptop.draw_osd(&mut canvas);
        if self.laptop.locked {
            self.laptop.draw_lock(&mut canvas);
        }
        canvas
    }

    fn draw_wallpaper(&self, canvas: &mut Canvas) {
        paint_wallpaper(canvas);
    }

    /// Taskbar buttons: index 0 is Start, then Terminal, Files, Edit, Store
    /// and Settings. Layout follows the active theme (centred or left).
    fn taskbar_buttons(&self) -> [Rect; 6] {
        let theme = crate::theme::current();
        let w = self.width.max(320);
        let h = self.height.max(240);
        let group_w = TASKBAR_BUTTON * 6 + TASKBAR_GAP * 5;
        let x0 = match theme.taskbar_align {
            crate::theme::TaskbarAlign::Center => (w - group_w) / 2,
            crate::theme::TaskbarAlign::Left => 12,
        }
        .max(8);
        let y0 = h - TASKBAR_H + (TASKBAR_H - TASKBAR_BUTTON) / 2;
        let pitch = TASKBAR_BUTTON + TASKBAR_GAP;
        [
            Rect::new(x0, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
            Rect::new(x0 + pitch, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
            Rect::new(x0 + pitch * 2, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
            Rect::new(x0 + pitch * 3, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
            Rect::new(x0 + pitch * 4, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
            Rect::new(x0 + pitch * 5, y0, TASKBAR_BUTTON, TASKBAR_BUTTON),
        ]
    }

    fn top_buttons(&self) -> [(Kind, Rect); 5] {
        let b = self.taskbar_buttons();
        [
            (Kind::Terminal, b[1]),
            (Kind::Files, b[2]),
            (Kind::Edit, b[3]),
            (Kind::Store, b[4]),
            (Kind::Settings, b[5]),
        ]
    }

    fn net_badge_rect(&self) -> Rect {
        let y = self.height - TASKBAR_H + 10;
        Rect::new(self.width - 12 - 88, y, 88, 32)
    }

    fn start_menu_rect(&self) -> Rect {
        let w = 420.min(self.width.max(240) - 16);
        let h = 336.min((self.height - TASKBAR_H - 16).max(200));
        let theme = crate::theme::current();
        let x = match theme.taskbar_align {
            crate::theme::TaskbarAlign::Center => (self.width - w) / 2,
            crate::theme::TaskbarAlign::Left => 12,
        }
        .max(8);
        let y = (self.height - TASKBAR_H - 8 - h).max(8);
        Rect::new(x, y, w, h)
    }

    fn start_menu_rows(&self) -> [Rect; 5] {
        let menu = self.start_menu_rect();
        let mut rows = [Rect::new(0, 0, 0, 0); 5];
        for (i, _kind) in Kind::ALL.iter().enumerate() {
            rows[i] = Rect::new(menu.x + 10, menu.y + 76 + i as i32 * 44, menu.w - 20, 40);
        }
        rows
    }

    /// Simple line/shape taskbar pictograms (no image assets, cheap to draw).
    fn draw_taskbar_icon(canvas: &mut Canvas, kind: Kind, rect: Rect, fg: u32) {
        let cx = rect.x + rect.w / 2;
        let cy = rect.y + rect.h / 2 - 2;
        match kind {
            Kind::Terminal => {
                canvas.stroke_round_rect(Rect::new(cx - 9, cy - 7, 18, 14), 3, fg);
                canvas.line(cx - 5, cy - 4, cx - 1, cy, fg);
                canvas.line(cx - 1, cy, cx - 5, cy + 4, fg);
                canvas.fill_rect(Rect::new(cx + 1, cy + 3, 5, 2), fg);
            }
            Kind::Files => {
                canvas.fill_round_rect(Rect::new(cx - 9, cy - 5, 18, 12), 3, fg);
                canvas.fill_rect(Rect::new(cx - 9, cy - 7, 7, 4), fg);
                canvas.fill_rect(Rect::new(cx - 5, cy - 1, 10, 2), PANEL());
            }
            Kind::Edit => {
                canvas.stroke_round_rect(Rect::new(cx - 7, cy - 8, 14, 17), 2, fg);
                for dy in [-3, 0, 3] {
                    canvas.fill_rect(Rect::new(cx - 4, cy + dy, 8, 1), fg);
                }
            }
            Kind::Store => {
                canvas.stroke_round_rect(Rect::new(cx - 4, cy - 9, 8, 9), 4, fg);
                canvas.fill_round_rect(Rect::new(cx - 8, cy - 4, 16, 13), 3, fg);
                canvas.fill_rect(Rect::new(cx - 2, cy + 1, 4, 2), PANEL());
            }
            Kind::Settings => {
                canvas.fill_circle(cx, cy, 7.5, fg, 255);
                canvas.fill_circle(cx, cy, 4.5, PANEL(), 255);
                canvas.fill_circle(cx, cy, 2.2, fg, 255);
            }
        }
    }

    fn draw_taskbar(&self, canvas: &mut Canvas) {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        let theme = crate::theme::current();
        let radius = crate::theme::RADIUS();
        let top = crate::theme::blend(PANEL(), WHITE(), 14);
        let bottom = crate::theme::blend(PANEL(), BLACK(), 80);
        match theme.taskbar_style {
            crate::theme::TaskbarStyle::Floating => {
                let bar = Rect::new(10, h - TASKBAR_H + 3, (w - 20).max(120), TASKBAR_H - 6);
                let r = if radius > 0 { (radius + 4).min(bar.h / 2) } else { 0 };
                canvas.fill_round_rect_alpha(
                    Rect::new(bar.x + 1, bar.y + 3, bar.w, bar.h),
                    r,
                    SHADOW(),
                    70,
                );
                canvas.fill_round_rect_gradient(bar, r, top, bottom);
                canvas.stroke_round_rect(bar, r, HAIRLINE());
            }
            crate::theme::TaskbarStyle::Docked => {
                let bar = Rect::new(0, h - TASKBAR_H, w, TASKBAR_H);
                canvas.fill_round_rect_gradient(bar, 0, top, bottom);
                canvas.fill_rect(Rect::new(0, bar.y, w, 1), HAIRLINE());
            }
        }
        let buttons = self.taskbar_buttons();
        let start = buttons[0];
        if self.start_menu {
            canvas.fill_round_rect(start.inset(1, 1), 8, HOVER());
        }
        canvas.draw_start_icon(start.x + start.w / 2, start.y + start.h / 2, 18, ACCENT());
        for (kind, rect) in self.top_buttons() {
            let open = self.windows[kind.index()].open;
            let focused = self.focus == kind && open;
            if open {
                let tile = if focused {
                    crate::theme::blend(HOVER(), ACCENT(), 45)
                } else {
                    HOVER()
                };
                canvas.fill_round_rect(rect.inset(1, 1), 8, tile);
            }
            Self::draw_taskbar_icon(canvas, kind, rect, if open { WHITE() } else { MUTED() });
            if open {
                let pill_w = if focused { 14 } else { 6 };
                let pill = Rect::new(rect.x + (rect.w - pill_w) / 2, rect.bottom() - 2, pill_w, 3);
                canvas.fill_round_rect(pill, 1, ACCENT());
            }
        }
        // System tray: clickable network badge, battery and clock.
        let badge = self.net_badge_rect();
        let (bg, border, fg, label) = if self.net_on {
            (ACCENT(), ACCENT(), INK(), "NET ON")
        } else {
            (crate::theme::blend(PANEL(), BLACK(), 40), HAIRLINE(), MUTED(), "NET OFF")
        };
        canvas.fill_round_rect(badge, 8, bg);
        canvas.stroke_round_rect(badge, 8, border);
        canvas.draw_text_center(badge.x + badge.w / 2, badge.y + 7, label, fg, Font::Body, badge);
        let clock = self.clock_string();
        canvas.draw_text_right(
            badge.x - 12,
            badge.y + 7,
            &clock,
            TEXT(),
            Font::Body,
            Rect::new(0, badge.y, badge.x, badge.h),
        );
        let battery_rect = Rect::new((badge.x - 12 - 152).max(260), badge.y + 2, 142, 28);
        let full = Rect::new(0, h - TASKBAR_H, w, TASKBAR_H);
        self.laptop.draw_battery(canvas, battery_rect, full);
    }

    fn draw_start_menu(&self, canvas: &mut Canvas) {
        let menu = self.start_menu_rect();
        let radius = crate::theme::RADIUS().clamp(0, 18).max(6);
        canvas.fill_round_rect_alpha(
            Rect::new(menu.x + 2, menu.y + 5, menu.w, menu.h),
            (radius + 2).min(20),
            SHADOW(),
            80,
        );
        canvas.fill_round_rect_gradient(
            menu,
            radius,
            crate::theme::blend(SURFACE(), PANEL(), 90),
            crate::theme::blend(SURFACE(), BLACK(), 60),
        );
        canvas.stroke_round_rect(menu, radius, HAIRLINE());
        canvas.draw_text_clip(menu.x + 18, menu.y + 14, "Start", TEXT(), Font::Title, menu);
        canvas.draw_text_right(
            menu.right() - 18,
            menu.y + 18,
            &format!("Rigel {}", version()),
            MUTED(),
            Font::Body,
            menu,
        );
        canvas.fill_rect(Rect::new(menu.x + 14, menu.y + 64, menu.w - 28, 1), HAIRLINE());
        let rows = self.start_menu_rows();
        for (i, kind) in Kind::ALL.iter().enumerate() {
            let row = rows[i];
            let focused = self.focus == *kind && self.windows[kind.index()].open;
            if focused {
                canvas.fill_round_rect(row, 8, crate::theme::blend(ROW_SELECTED(), ACCENT(), 90));
                canvas.stroke_round_rect(row, 8, ACCENT_DIM());
            }
            let fg = if focused { INK() } else { TEXT() };
            let icon_rect = Rect::new(row.x + 6, row.y + 4, 32, 32);
            canvas.fill_round_rect(icon_rect, 7, if focused { ACCENT() } else { HOVER() });
            Self::draw_taskbar_icon(
                canvas,
                *kind,
                Rect::new(icon_rect.x, icon_rect.y - 1, 32, 32),
                if focused { INK() } else { TEXT() },
            );
            canvas.draw_text_clip(row.x + 52, row.y + 10, kind.title(), fg, Font::Body, row);
            canvas.draw_text_right(
                row.right() - 14,
                row.y + 10,
                &format!("Alt+{}", i + 1),
                if focused { INK() } else { FAINT() },
                Font::Body,
                row,
            );
        }
        canvas.draw_text_clip(
            menu.x + 18,
            menu.bottom() - 28,
            "Esc closes. The taskbar starts real windows.",
            FAINT(),
            Font::Body,
            menu,
        );
    }

    fn draw_window(&self, canvas: &mut Canvas, kind: Kind, backdrop: Option<&Canvas>) {
        let win = &self.windows[kind.index()];
        if !win.open {
            return;
        }
        let rect = win.rect;
        let active = self.focus == kind;
        let radius = crate::theme::RADIUS();
        // Rounded body, soft shadow and a slightly tonal title bar.
        if radius > 0 {
            canvas.fill_round_rect_alpha(
                Rect::new(rect.x + 3, rect.y + 5, rect.w, rect.h),
                (radius + 2).min(16),
                SHADOW(),
                70,
            );
        }
        canvas.fill_round_rect(rect, radius, SURFACE());
        let title_rect = Rect::new(rect.x, rect.y, rect.w, TITLE_HEIGHT);
        canvas.fill_round_rect_top(title_rect, radius, crate::theme::blend(TITLE_BAR(), PANEL(), 28));
        canvas.fill_rect(Rect::new(rect.x, rect.y + TITLE_HEIGHT - 1, rect.w, 1), HAIRLINE());
        canvas.stroke_round_rect(rect, radius, if active { ACCENT() } else { HAIRLINE() });
        // Title bar.
        canvas.draw_mark(rect.x + 22, rect.y + 17, 9.0, 255);
        let close = Self::close_rect(win);
        let min = Self::min_rect(win);
        let title_text = if kind == Kind::Terminal && !self.terminal.vt.title().trim().is_empty() {
            format!("Terminal - {}", self.terminal.vt.title().trim())
        } else {
            kind.title().to_string()
        };
        let title_clip = if kind == Kind::Terminal {
            Rect::new(rect.x + 40, rect.y, (close.x - rect.x - 186).max(40), TITLE_HEIGHT)
        } else {
            Rect::new(rect.x + 40, rect.y, (close.x - rect.x - 88).max(40), TITLE_HEIGHT)
        };
        canvas.draw_text_clip(
            rect.x + 40,
            rect.y + 5,
            &title_text,
            if active { TEXT() } else { MUTED() },
            Font::Title,
            title_clip,
        );
        let ctrl_radius = 6.min(radius.max(4));
        // Minimise button: rounded tile with a clean minus bar.
        canvas.fill_round_rect(min, ctrl_radius, TITLE_BAR());
        canvas.stroke_round_rect(min, ctrl_radius, HAIRLINE());
        let mcx = min.x + min.w / 2;
        let mcy = min.y + min.h / 2;
        canvas.fill_rect(Rect::new(mcx - 4, mcy, 8, 1), if active { TEXT() } else { MUTED() });
        // Close button: rounded tile with a drawn cross.
        canvas.fill_round_rect(close, ctrl_radius, TITLE_BAR());
        canvas.stroke_round_rect(close, ctrl_radius, HAIRLINE());
        let ccx = close.x + close.w / 2;
        let ccy = close.y + close.h / 2;
        let close_fg = if active { TEXT() } else { MUTED() };
        canvas.line(ccx - 4, ccy - 4, ccx + 4, ccy + 4, close_fg);
        canvas.line(ccx + 4, ccy - 4, ccx - 4, ccy + 4, close_fg);
        if kind == Kind::Terminal {
            // Copy/Paste: rounded title-bar buttons. The resize grip is three
            // quiet diagonal marks.
            for (button, label) in [
                (Self::paste_button_rect(win), "Paste"),
                (Self::copy_button_rect(win), "Copy"),
            ] {
                canvas.fill_round_rect(button, 5, PANEL());
                canvas.stroke_round_rect(button, 5, HAIRLINE());
                canvas.draw_text_center(
                    button.x + button.w / 2,
                    button.y + 3,
                    label,
                    if active { TEXT() } else { MUTED() },
                    Font::Body,
                    button,
                );
            }
            let r = win.rect;
            let grip_color = if active { MUTED() } else { HAIRLINE_STRONG() };
            for i in 0..3 {
                let off = i * 4;
                canvas.fill_rect(Rect::new(r.right() - 6 - off, r.bottom() - 3, 4, 1), grip_color);
                canvas.fill_rect(Rect::new(r.right() - 3, r.bottom() - 6 - off, 1, 4), grip_color);
            }
        } else {
            let subtitle = match kind {
                Kind::Terminal => "",
                Kind::Files => "real files on disk",
                Kind::Edit => "plain text",
                Kind::Store => "curated apps, real pacman, no account",
                Kind::Settings => "Appearance, Wi-Fi and touchpad",
            };
            canvas.draw_text_right(
                close.x - 12,
                rect.y + 8,
                subtitle,
                FAINT(),
                Font::Body,
                Rect::new(rect.x + 160, rect.y, (close.x - rect.x - 176).max(20), TITLE_HEIGHT),
            );
        }
        match kind {
            Kind::Terminal => self.draw_terminal(canvas, win, active),
            Kind::Files => self.draw_files(canvas, win, active),
            Kind::Edit => self.draw_edit(canvas, win, active),
            Kind::Store => self.store.draw(canvas, win.rect, active),
            Kind::Settings => self.laptop.draw_settings(canvas, win.rect, active),
        }
        // Restore rounded corners over the wallpaper and redraw the outline.
        if let Some(bg) = backdrop {
            canvas.round_corners_over(rect, radius, bg);
            canvas.stroke_round_rect(rect, radius, if active { ACCENT() } else { HAIRLINE() });
        }
    }

    fn draw_terminal(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let body = Self::body_of(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), SURFACE());
        let (inner, cw, lh) = Self::terminal_grid_layout(win);
        let vt = &self.terminal.vt;
        let cols = vt.cols();
        let rows = vt.rows();
        let grid_clip = Rect::new(
            inner.x,
            inner.y,
            (cols as i32 * cw).min(body.w - 2),
            (rows as i32 * lh).min(body.h - 2),
        );
        canvas.fill_round_rect_clip(
            Rect::new(grid_clip.x - 2, grid_clip.y - 2, grid_clip.w + 4, grid_clip.h + 4),
            body,
            crate::theme::RADIUS().min(8),
            FIELD(),
        );
        canvas.stroke_round_rect(
            Rect::new(grid_clip.x - 2, grid_clip.y - 2, grid_clip.w + 4, grid_clip.h + 4),
            crate::theme::RADIUS().min(8),
            HAIRLINE(),
        );

        let cursor = vt.cursor();
        let show_cursor = active && vt.cursor_visible() && vt.scroll_offset() == 0;
        for row in 0..rows {
            let cells = vt.display_row(row);
            let y = inner.y + row as i32 * lh;
            for col in 0..cols {
                let cell = cells.get(col).copied().unwrap_or_default();
                if cell.width == 0 {
                    continue; // right half of a wide glyph
                }
                let cell_w = cw * cell.width.max(1) as i32;
                let x = inner.x + col as i32 * cw;
                let rect = Rect::new(x, y, cell_w, lh);
                if rect.x >= grid_clip.right() {
                    continue;
                }
                let mut fg = resolve_terminal_color(cell.attr.fg, true, cell.attr.bold);
                let mut bg = resolve_terminal_color(cell.attr.bg, false, false);
                if cell.attr.dim {
                    fg = dim_rgb(fg);
                }
                if cell.attr.reverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mut cursor_here = show_cursor
                    && row == cursor.y
                    && col == cursor.x
                    && cursor.x < cols
                    && cursor.y < rows;
                let selected = self.terminal.selection_contains(row, col);
                if selected && !cursor_here {
                    // Selection uses the theme accent with readable ink.
                    bg = ROW_SELECTED();
                    fg = TEXT();
                }
                if cursor_here {
                    match vt.cursor_style() {
                        CursorStyle::Block => {
                            bg = ACCENT();
                            fg = INK();
                        }
                        CursorStyle::Underline | CursorStyle::Bar => {
                            cursor_here = true;
                        }
                    }
                }
                canvas.fill_rect_clip(rect, grid_clip, bg);
                let text_clip = rect.intersect(&grid_clip);
                if cell.ch != ' ' && cell.width != 0 && cell.ch != '\0' {
                    let drawn = draw_box_or_block(canvas, x, y, cell, fg, grid_clip, cw, lh);
                    if !drawn {
                        let ch = if cell.width == 2 && !is_printable_glyph(cell.ch) { '?' } else { cell.ch };
                        if !canvas.draw_terminal_glyph(x, y, ch, fg, text_clip, cell.attr.bold, cell.attr.italic)
                            && ch != ' '
                        {
                            canvas.draw_terminal_glyph(x, y, '?', fg, text_clip, cell.attr.bold, false);
                        }
                    }
                    if cell.combining != '\0' {
                        let _ = canvas.draw_terminal_glyph(
                            x,
                            y,
                            cell.combining,
                            fg,
                            text_clip,
                            false,
                            false,
                        );
                    }
                }
                if cell.attr.underline || cell.attr.link.is_some() {
                    canvas.fill_rect_clip(Rect::new(x, y + lh - 2, cell_w, 1), grid_clip, fg);
                }
                if cursor_here && active {
                    match vt.cursor_style() {
                        CursorStyle::Underline => {
                            canvas.fill_rect_clip(Rect::new(x, y + lh - 2, cell_w, 2), grid_clip, ACCENT());
                        }
                        CursorStyle::Bar => {
                            canvas.fill_rect_clip(Rect::new(x, y, 2, lh), grid_clip, ACCENT());
                        }
                        CursorStyle::Block => {}
                    }
                }
            }
        }
        if let Some(err) = &self.terminal.spawn_error {
            canvas.draw_text_clip(inner.x + 4, inner.y + 4, err, TEXT(), Font::Body, grid_clip);
        }
        if vt.scroll_offset() > 0 {
            let badge = Rect::new(grid_clip.right() - 108, grid_clip.y + 3, 104, 20);
            canvas.fill_round_rect(badge, 6, PANEL());
            canvas.stroke_round_rect(badge, 6, HAIRLINE());
            let label = format!("SCROLL -{}", vt.scroll_offset());
            canvas.draw_text_clip(badge.x + 6, badge.y + 1, &label, TEXT(), Font::Body, badge);
        }
    }

    fn files_layout(win: &WindowState) -> (Rect, Rect, Rect, i32) {
        let body = Self::body_of(win);
        let inner = body.inset(12, 12);
        let path_bar = Rect::new(inner.x, inner.y, inner.w, 34);
        let refresh = Rect::new(path_bar.right() - 86, path_bar.y + 3, 82, 28);
        let list_y = path_bar.bottom() + 26;
        (body, path_bar, refresh, list_y)
    }

    fn files_list_clip(body: Rect, list_y: i32) -> Rect {
        Rect::new(body.x + 12, list_y, body.w - 24, (body.bottom() - 30 - list_y).max(0))
    }

    fn draw_files(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let body = Self::body_of(win);
        let (body, path_bar, refresh, list_y) = Self::files_layout(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), SURFACE());
        let field_radius = crate::theme::RADIUS().min(10);
        // Path bar: rounded field and a rounded button.
        canvas.fill_round_rect(path_bar, field_radius, FIELD());
        canvas.stroke_round_rect(path_bar, field_radius, HAIRLINE());
        let path_text = format!("Path: {}", self.files.cwd.display());
        canvas.draw_text_clip(
            path_bar.x + 12,
            path_bar.y + 8,
            &path_text,
            TEXT(),
            Font::Body,
            Rect::new(path_bar.x + 1, path_bar.y, path_bar.w - 104, path_bar.h),
        );
        canvas.fill_round_rect(refresh, 6, PANEL());
        canvas.stroke_round_rect(refresh, 6, HAIRLINE());
        canvas.draw_text_center(
            refresh.x + refresh.w / 2,
            refresh.y + 5,
            "Refresh",
            TEXT(),
            Font::Body,
            refresh,
        );
        // Message line.
        let msg_rect = Rect::new(path_bar.x + 2, path_bar.bottom() + 5, path_bar.w - 4, 18);
        if !self.files.message.is_empty() {
            let color = if self.files.message_error { ERROR() } else { MUTED() };
            canvas.draw_text_clip(msg_rect.x, msg_rect.y, &self.files.message, color, Font::Body, msg_rect);
        }
        // File rows: 28 px rows, a white fill with black text for selection.
        let visible = ((Self::files_list_clip(body, list_y).h - 8).max(FILES_ROW_H) / FILES_ROW_H) as usize;
        let scroll = self.files.scroll.min(self.files.entries.len().saturating_sub(1));
        let list_clip = Self::files_list_clip(body, list_y);
        canvas.fill_round_rect_clip(list_clip, body, field_radius, FIELD());
        canvas.stroke_round_rect(list_clip, field_radius, HAIRLINE());
        for (row, idx) in (scroll..self.files.entries.len()).take(visible).enumerate() {
            let entry = &self.files.entries[idx];
            let ry = list_y + 4 + row as i32 * FILES_ROW_H;
            let row_rect = Rect::new(list_clip.x + 2, ry, list_clip.w - 4, FILES_ROW_H - 2);
            let selected = idx == self.files.selected;
            if selected {
                canvas.fill_round_rect_clip(row_rect, list_clip, 6, ACCENT());
            }
            let marker = if entry.is_dir { "DIR" } else { "FILE" };
            let (marker_color, name_color, size_color) = if selected {
                (INK(), INK(), INK())
            } else if entry.is_dir {
                (MUTED(), ACCENT(), MUTED())
            } else {
                (FAINT(), TEXT(), MUTED())
            };
            canvas.draw_text_clip(
                row_rect.x + 10,
                ry + 5,
                marker,
                marker_color,
                Font::Body,
                list_clip,
            );
            let name = if entry.is_parent {
                "..".to_string()
            } else if entry.is_dir {
                format!("{}/", entry.name)
            } else {
                entry.name.clone()
            };
            canvas.draw_text_clip(
                row_rect.x + 58,
                ry + 5,
                &name,
                name_color,
                Font::Body,
                list_clip,
            );
            if !entry.is_dir && !entry.is_parent {
                let size = format!("{} B", entry.size);
                canvas.draw_text_right(
                    row_rect.right() - 10,
                    ry + 5,
                    &size,
                    size_color,
                    Font::Body,
                    list_clip,
                );
            }
        }
        if self.files.entries.is_empty() {
            canvas.draw_text_clip(
                list_clip.x + 14,
                list_y + 14,
                "(empty folder)",
                MUTED(),
                Font::Body,
                list_clip,
            );
        }
        let hint_rect = Rect::new(body.x + 14, body.bottom() - 24, body.w - 28, 18);
        canvas.draw_text_clip(
            hint_rect.x,
            hint_rect.y,
            if active { "Click or Enter opens. Refresh rereads." } else { "Up/Down select. Enter opens." },
            FAINT(),
            Font::Body,
            hint_rect,
        );
    }

    fn edit_text_area(win: &WindowState) -> (Rect, Rect, Rect) {
        let body = Self::body_of(win);
        let inner = body.inset(12, 12);
        let status = Rect::new(inner.x, inner.bottom() - 24, inner.w, 24);
        let text = Rect::new(inner.x, inner.y, inner.w, inner.h - 32);
        (body, status, text)
    }

    fn edit_clip(text: Rect) -> Rect {
        text.inset(10, 8)
    }

    fn edit_gutter(digits: i32) -> i32 {
        digits * char_width(Font::Body) + 22
    }

    fn draw_edit(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let (body, status, text) = Self::edit_text_area(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), SURFACE());
        let edit_radius = crate::theme::RADIUS().min(10);
        canvas.fill_round_rect_clip(text, body, edit_radius, FIELD());
        canvas.stroke_round_rect(text, edit_radius, HAIRLINE());
        let clip = Self::edit_clip(text);
        let cw = char_width(Font::Body);
        let lh = line_height(Font::Body);
        let digits = self.edit.lines.len().max(1).to_string().len() as i32;
        let gutter = Self::edit_gutter(digits);
        let rows = (clip.h / lh).max(1) as usize;
        let cursor_row = self.edit.row.min(self.edit.lines.len() - 1);
        let mut scroll = self.edit.scroll;
        if cursor_row < scroll {
            scroll = cursor_row;
        } else if cursor_row >= scroll + rows {
            scroll = cursor_row + 1 - rows;
        }
        for (line_no, line) in self.edit.lines.iter().enumerate().skip(scroll).take(rows) {
            let y = clip.y + (line_no - scroll) as i32 * lh;
            let num = format!("{:>width$}", line_no + 1, width = digits as usize);
            canvas.draw_text_clip(clip.x, y, &num, FAINT(), Font::Body, clip);
            let s: String = line.iter().collect();
            let text_clip = Rect::new(clip.x + gutter, clip.y, clip.w - gutter, clip.h);
            canvas.draw_text_clip(clip.x + gutter, y, &s, TEXT(), Font::Body, text_clip);
            if active && line_no == cursor_row {
                let col = self.edit.col.min(line.len());
                let cx = clip.x + gutter + col as i32 * cw;
                if cx < clip.right() - 2 {
                    canvas.fill_rect_clip(Rect::new(cx, y + 1, 2, 16), text_clip, ACCENT());
                }
            }
        }
        // Open status row: one hairline, no filled accent bar.
        canvas.fill_rect(Rect::new(status.x, status.y, status.w, 1), HAIRLINE());
        let modified = if self.edit.modified { " [modified]" } else { "" };
        let left = format!("{}{}", self.edit.path.display(), modified);
        canvas.draw_text_clip(
            status.x + 2,
            status.y + 5,
            &left,
            if self.edit.modified { ACCENT() } else { TEXT() },
            Font::Body,
            status,
        );
        if !self.edit.message.is_empty() {
            let msg_x = status.x + 2 + text_width(&left, Font::Body) + 20;
            let msg_clip = Rect::new(msg_x, status.y, status.right() - msg_x - 120, status.h);
            if msg_clip.w > 20 {
                canvas.draw_text_clip(
                    msg_x,
                    status.y + 5,
                    &self.edit.message,
                    if self.edit.message_error { ERROR() } else { MUTED() },
                    Font::Body,
                    msg_clip,
                );
            }
        }
        canvas.draw_text_right(
            status.right() - 2,
            status.y + 5,
            "Ctrl+S save",
            FAINT(),
            Font::Body,
            status,
        );
    }

    // -----------------------------------------------------------------------
    // Mouse
    // -----------------------------------------------------------------------

    pub fn handle_pointer_event(&mut self, event: &Event) {
        if self.input.is_none() || self.laptop.locked {
            return;
        }
        // Mouse wheel: REL_WHEEL (evdev EV_REL code 8).
        if event.kind == 2 && event.code == 8 {
            let (x, y) = match self.input.as_ref() {
                Some(input) => (input.mouse_x, input.mouse_y),
                None => return,
            };
            self.terminal_wheel(x, y, event.value);
            return;
        }
        if event.kind == 2 || event.kind == 3 {
            if let Some(input) = self.input.as_mut() {
                input.apply_pointer_event(event);
            }
            if let Some((kind, left, top)) = self.resizing {
                if let Some(input) = self.input.as_ref() {
                    let max_w = (self.width - left).max(320);
                    let max_h = (self.height - top).max(160);
                    let win = &mut self.windows[kind.index()];
                    win.rect.w = (input.mouse_x - left + 1).clamp(300, max_w);
                    win.rect.h = (input.mouse_y - top + 1).clamp(160, max_h);
                    self.dirty = true;
                }
                if kind == Kind::Terminal {
                    self.sync_terminal_size();
                }
                return;
            }
            if let Some((kind, off_x, off_y)) = self.dragging {
                if let Some(input) = self.input.as_ref() {
                    let win = &mut self.windows[kind.index()];
                    win.rect.x = (input.mouse_x - off_x).clamp(0, (self.width - 120).max(0));
                    win.rect.y = (input.mouse_y - off_y).clamp(0, (self.height - 80).max(0));
                    self.dirty = true;
                }
                return;
            }
            if self.terminal.selecting {
                if let Some(input) = self.input.as_ref() {
                    let (x, y) = (input.mouse_x, input.mouse_y);
                    let win = self.windows[Kind::Terminal.index()].clone();
                    if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                        if let Some(sel) = self.terminal.selection.as_mut() {
                            sel.end = (row, col);
                        }
                        self.dirty = true;
                    }
                }
                return;
            }
            if self.terminal_mouse_down
                && matches!(self.terminal.vt.mouse_mode(), MouseMode::Drag | MouseMode::Any)
            {
                if let Some(input) = self.input.as_ref() {
                    let (x, y) = (input.mouse_x, input.mouse_y);
                    let win = self.windows[Kind::Terminal.index()].clone();
                    if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                        if let Some(seq) = self.terminal.vt.mouse_sequence(MouseAction::Motion(0), col, row) {
                            self.terminal.write(&seq);
                        }
                    }
                }
                return;
            }
            return;
        }
        if event.kind != 1 {
            return;
        }
        // Mouse buttons: 0x110 left, 0x111 right, 0x112 middle.
        if event.code != 0x110 && event.code != 0x111 && event.code != 0x112 {
            return;
        }
        let (x, y) = match self.input.as_ref() {
            Some(input) => (input.mouse_x, input.mouse_y),
            None => return,
        };
        if event.code != 0x110 {
            // Right/middle buttons are reported to terminal programs that ask
            // for mouse reporting; otherwise they do nothing in the desktop.
            let button = if event.code == 0x111 { 2 } else { 1 };
            let win = self.windows[Kind::Terminal.index()].clone();
            let in_terminal = win.open && self.focus == Kind::Terminal
                && Self::body_of(&win).contains(x, y);
            if in_terminal && self.terminal.vt.mouse_mode() != MouseMode::Off {
                if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                    let action = if event.value == 1 {
                        MouseAction::Down(button)
                    } else if event.value == 0 {
                        MouseAction::Up(button)
                    } else {
                        return;
                    };
                    if let Some(seq) = self.terminal.vt.mouse_sequence(action, col, row) {
                        self.terminal.write(&seq);
                    }
                }
            }
            return;
        }
        if event.value == 1 {
            self.mouse_press(x, y);
        } else if event.value == 0 {
            if self.terminal.selecting {
                self.terminal.selecting = false;
            }
            if self.terminal_mouse_down {
                self.terminal_mouse_down = false;
                let win = self.windows[Kind::Terminal.index()].clone();
                if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                    if let Some(seq) = self.terminal.vt.mouse_sequence(MouseAction::Up(0), col, row) {
                        self.terminal.write(&seq);
                    }
                }
            }
            self.dragging = None;
            self.resizing = None;
            if let Some(input) = self.input.as_mut() {
                input.left_down = false;
            }
            self.dirty = true;
        }
    }

    /// Public wheel helper for the Wayland window host.
    pub fn terminal_wheel_pub(&mut self, x: i32, y: i32, delta: i32) {
        self.terminal_wheel(x, y, delta);
    }

    fn terminal_wheel(&mut self, x: i32, y: i32, delta: i32) {
        let win = self.windows[Kind::Terminal.index()].clone();
        if !win.open || !Self::body_of(&win).contains(x, y) || self.focus != Kind::Terminal {
            return;
        }
        if delta == 0 {
            return;
        }
        if self.terminal.vt.mouse_mode() != MouseMode::Off {
            if let Some((col, row)) = self.terminal_cell_at(&win, x, y) {
                let action = if delta > 0 { MouseAction::WheelUp } else { MouseAction::WheelDown };
                if let Some(seq) = self.terminal.vt.mouse_sequence(action, col, row) {
                    self.terminal.write(&seq);
                }
            }
            return;
        }
        let page = (self.terminal.rows.max(4) as usize).saturating_sub(2).max(1);
        if delta > 0 {
            self.terminal.vt.scroll_up(page);
        } else {
            self.terminal.vt.scroll_down(page);
        }
        self.dirty = true;
    }

    fn mouse_press(&mut self, x: i32, y: i32) {
        if self.installer.open {
            self.installer.click(x, y);
            self.dirty = true;
            return;
        }
        if self.setup.open {
            self.setup.click(x, y);
            self.net_on = read_network_state();
            self.dirty = true;
            return;
        }
        if self.solo.is_none() && self.start_menu {
            let rows = self.start_menu_rows();
            for (i, kind) in Kind::ALL.iter().enumerate() {
                if rows[i].contains(x, y) {
                    self.start_menu = false;
                    self.open_kind(*kind);
                    return;
                }
            }
            if !self.start_menu_rect().contains(x, y) && !self.taskbar_buttons()[0].contains(x, y) {
                self.start_menu = false;
                self.dirty = true;
            }
        }
        if self.solo.is_none() && y >= self.height - TASKBAR_H {
            let buttons = self.taskbar_buttons();
            if buttons[0].contains(x, y) {
                self.start_menu = !self.start_menu;
                self.dirty = true;
                return;
            }
            for (kind, rect) in self.top_buttons() {
                if rect.contains(x, y) {
                    self.start_menu = false;
                    self.open_kind(kind);
                    return;
                }
            }
            if self.net_badge_rect().contains(x, y) {
                self.toggle_network();
            }
            return;
        }
        let z = self.z.clone();
        for kind in z.into_iter().rev() {
            let win = self.windows[kind.index()].clone();
            if !win.open || !win.rect.contains(x, y) {
                continue;
            }
            self.focus_kind(kind);
            if Self::close_rect(&win).contains(x, y) {
                if self.solo.is_some() {
                    self.quit = true;
                }
                self.close_kind(kind);
                return;
            }
            if Self::min_rect(&win).contains(x, y) {
                if self.solo.is_some() {
                    self.minimize_request = true;
                }
                return;
            }
            if Self::resize_grip_rect(&win).contains(x, y) {
                self.resizing = Some((kind, win.rect.x, win.rect.y));
                return;
            }
            if kind == Kind::Terminal {
                if Self::copy_button_rect(&win).contains(x, y) {
                    self.terminal_copy();
                    return;
                }
                if Self::paste_button_rect(&win).contains(x, y) {
                    self.terminal_paste();
                    return;
                }
            }
            let body = Self::body_of(&win);
            if y < body.y {
                // Title bar drag.
                self.dragging = Some((kind, x - win.rect.x, y - win.rect.y));
                return;
            }
            match kind {
                Kind::Terminal => self.terminal_click(&win, x, y),
                Kind::Files => self.files_click(kind, &win, x, y),
                Kind::Edit => self.edit_click(&win, x, y),
                Kind::Store => self.store.handle_click(x, y, win.rect),
                Kind::Settings => {
                    if self.laptop.settings_click(x, y, win.rect, true) {
                        self.net_on = read_network_state();
                    }
                }
            }
            return;
        }
    }

    fn terminal_click(&mut self, win: &WindowState, x: i32, y: i32) {
        let Some((col, row)) = self.terminal_cell_at(win, x, y) else { return };
        if self.terminal.vt.mouse_mode() != MouseMode::Off {
            if let Some(seq) = self.terminal.vt.mouse_sequence(MouseAction::Down(0), col, row) {
                self.terminal.write(&seq);
                self.terminal_mouse_down = true;
            }
        } else {
            self.terminal.selection = Some(Selection { start: (row, col), end: (row, col) });
            self.terminal.selecting = true;
            self.dirty = true;
        }
    }

    fn files_click(&mut self, kind: Kind, win: &WindowState, x: i32, y: i32) {
        let (_body, _path_bar, refresh, list_y) = Self::files_layout(win);
        if refresh.contains(x, y) {
            self.files.refresh();
            self.files.message = "Refreshed".into();
            self.files.message_error = false;
            self.dirty = true;
            return;
        }
        let body = Self::body_of(win);
        let list_clip = Self::files_list_clip(body, list_y);
        if !list_clip.contains(x, y) {
            return;
        }
        let row = ((y - list_y - 4).max(0) / FILES_ROW_H) as usize;
        let idx = self.files.scroll + row;
        if idx >= self.files.entries.len() {
            return;
        }
        let now = Instant::now();
        let double = self
            .files_click
            .map(|(last_idx, last_time)| last_idx == idx && now.duration_since(last_time) < Duration::from_millis(450))
            .unwrap_or(false);
        self.files_click = Some((idx, now));
        let already = self.files.selected == idx;
        self.files.selected = idx;
        if double || already {
            self.activate_file(idx, kind);
        }
        self.dirty = true;
    }

    fn activate_file(&mut self, idx: usize, _files_kind: Kind) {
        let Some(entry) = self.files.entries.get(idx).cloned() else { return };
        if entry.is_dir {
            self.files.open_dir(entry.path);
            self.dirty = true;
            return;
        }
        if self.solo.is_some() {
            // Files and Edit are separate Wayland windows: ask the Edit app
            // window to open the file (it is launched if it is not running).
            let bin = std::env::var("RIGEL_SHELL_BIN").unwrap_or_else(|_| "/usr/bin/rigel-shell".into());
            let ok = Command::new(&bin)
                .args(["app", "--app", "edit", "--file"])
                .arg(&entry.path)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                log_line(&format!("Rigel Files: opened {} in Edit", entry.path.display()));
            } else {
                self.files.message = format!("Could not open {} in Edit", entry.path.display());
                self.files.message_error = true;
            }
            self.dirty = true;
            return;
        }
        match EditBuffer::open(&entry.path) {
            Ok(edit) => {
                self.edit = edit;
                self.open_kind(Kind::Edit);
                log_line(&format!("Rigel Files: opened {} in Edit", entry.path.display()));
            }
            Err(msg) => {
                self.files.message = msg;
                self.files.message_error = true;
            }
        }
        self.dirty = true;
    }

    fn edit_click(&mut self, win: &WindowState, x: i32, y: i32) {
        let (_body, _status, text) = Self::edit_text_area(win);
        let clip = Self::edit_clip(text);
        if !clip.contains(x, y) {
            return;
        }
        let cw = char_width(Font::Body).max(1);
        let lh = line_height(Font::Body).max(1);
        let digits = self.edit.lines.len().max(1).to_string().len() as i32;
        let gutter = Self::edit_gutter(digits);
        let rows = (clip.h / lh).max(1) as usize;
        let cursor_row = self.edit.row.min(self.edit.lines.len() - 1);
        let mut scroll = self.edit.scroll;
        if cursor_row < scroll {
            scroll = cursor_row;
        } else if cursor_row >= scroll + rows {
            scroll = cursor_row + 1 - rows;
        }
        let row = scroll + ((y - clip.y) / lh).max(0) as usize;
        if row < self.edit.lines.len() {
            self.edit.row = row;
            let col = ((x - clip.x - gutter) / cw).max(0) as usize;
            self.edit.col = col.min(self.edit.lines[row].len());
            self.dirty = true;
        }
    }

    // -----------------------------------------------------------------------
    // Keyboard
    // -----------------------------------------------------------------------

    pub fn handle_key_event(&mut self, code: u16, value: i32) {
        let pressed = value == 1 || value == 2;
        match code {
            42 | 54 => {
                if value != 2 {
                    self.shift = value == 1;
                }
                return;
            }
            29 | 97 => {
                if value != 2 {
                    self.ctrl = value == 1;
                }
                return;
            }
            56 | 100 => {
                if value != 2 {
                    self.alt = value == 1;
                }
                return;
            }
            58 => {
                if value == 1 {
                    self.shift = !self.shift;
                }
                return;
            }
            _ => {}
        }
        if !pressed {
            return;
        }
        if self.laptop.locked {
            self.laptop.handle_lock_key(code, self.shift);
            self.dirty = true;
            return;
        }
        if matches!(code, 224 | 225 | 113 | 114 | 115) && self.laptop.handle_hotkey(code) {
            self.dirty = true;
            return;
        }
        if self.installer.open {
            self.installer.handle_key(code, self.shift, value);
            self.dirty = true;
            return;
        }
        if self.setup.open {
            self.setup.handle_key(code, self.shift, self.ctrl, self.alt, value);
            self.net_on = read_network_state();
            self.dirty = true;
            return;
        }
        if code == 1 && self.start_menu {
            self.start_menu = false;
            self.dirty = true;
            return;
        }
        // Global shortcuts (framebuffer desktop only; the Wayland session
        // handles Alt+N, Alt+Tab and Alt+F4 in the compositor).
        if self.alt && self.solo.is_none() {
            self.start_menu = false;
            match code {
                2 => {
                    self.open_kind(Kind::Terminal);
                    return;
                }
                3 => {
                    self.open_kind(Kind::Files);
                    return;
                }
                4 => {
                    self.open_kind(Kind::Edit);
                    return;
                }
                // Alt+4 (key 5) and Alt+5 (key 6) both open Store. Alt+5 is
                // the shortcut shown in the docs; Alt+4 is the next free slot.
                5 | 6 => {
                    self.open_kind(Kind::Store);
                    return;
                }
                // Alt+6 opens Settings (Wi-Fi picker + touchpad toggles).
                7 => {
                    self.open_kind(Kind::Settings);
                    return;
                }
                _ => {}
            }
        }
        if self.ctrl && self.alt && code == 16 {
            // Ctrl+Alt+Q quits the desktop loop cleanly.
            self.quit = true;
            return;
        }
        match self.focus {
            Kind::Terminal => {
                // Desktop Terminal shortcuts: Ctrl+Shift+C/V, Shift+Insert and
                // scrollback PgUp/PgDn on the main screen.
                if self.ctrl && self.shift && code == 46 {
                    self.terminal_copy();
                    return;
                }
                if (self.ctrl && self.shift && code == 47) || (self.shift && !self.ctrl && code == 110) {
                    self.terminal_paste();
                    return;
                }
                if code == 104 || code == 109 {
                    let mouse = self.terminal.vt.mouse_mode() != MouseMode::Off;
                    let program_wants_page = self.terminal.vt.alt_screen() || mouse;
                    if self.shift || !program_wants_page {
                        let page = (self.terminal.rows.max(4) as usize).saturating_sub(2).max(1);
                        if code == 104 {
                            self.terminal.vt.scroll_up(page);
                        } else {
                            self.terminal.vt.scroll_down(page);
                        }
                        self.dirty = true;
                        return;
                    }
                }
                if let Some(bytes) = self.terminal_key_bytes(code) {
                    if !bytes.is_empty() {
                        self.terminal.write(&bytes);
                        self.dirty = true;
                    }
                }
            }
            Kind::Files => {
                let win = self.windows[Kind::Files.index()].clone();
                let body = Self::body_of(&win);
                let rows = ((body.h - 68).max(24) / 24) as usize;
                match code {
                    103 => self.files.move_selection(-1, rows),
                    108 => self.files.move_selection(1, rows),
                    102 => self.files.move_selection(-100000, rows),
                    107 => self.files.move_selection(100000, rows),
                    104 => self.files.move_selection(-(rows as i32), rows),
                    109 => self.files.move_selection(rows as i32, rows),
                    28 => {
                        if let Some(idx) = Some(self.files.selected) {
                            self.activate_file(idx, Kind::Files);
                        }
                    }
                    20 if self.ctrl => self.files.refresh(),
                    _ => {}
                }
                self.dirty = true;
            }
            Kind::Edit => {
                self.edit_key(code);
                self.dirty = true;
            }
            Kind::Store => {
                let rect = self.windows[Kind::Store.index()].rect;
                if self.store.handle_key(code, self.shift, self.ctrl, rect) {
                    self.dirty = true;
                }
            }
            Kind::Settings => {
                self.laptop.settings_key(code, self.shift);
                self.net_on = read_network_state();
                self.store.set_network(self.net_on);
                self.dirty = true;
            }
        }
    }

    fn terminal_key_bytes(&self, code: u16) -> Option<Vec<u8>> {
        let app_cursor = self.terminal.vt.app_cursor_keys();
        let seq: &[u8] = match code {
            1 => b"\x1b",
            28 => b"\r",
            14 => b"\x7f",
            15 => {
                if self.shift {
                    b"\x1b[Z"
                } else {
                    b"\t"
                }
            }
            103 => if app_cursor { b"\x1bOA" } else { b"\x1b[A" },
            108 => if app_cursor { b"\x1bOB" } else { b"\x1b[B" },
            106 => if app_cursor { b"\x1bOC" } else { b"\x1b[C" },
            105 => if app_cursor { b"\x1bOD" } else { b"\x1b[D" },
            102 => if app_cursor { b"\x1bOH" } else { b"\x1b[H" },
            107 => if app_cursor { b"\x1bOF" } else { b"\x1b[F" },
            104 => b"\x1b[5~",
            109 => b"\x1b[6~",
            110 => b"\x1b[2~",
            111 => b"\x1b[3~",
            59 => b"\x1bOP",
            60 => b"\x1bOQ",
            61 => b"\x1bOR",
            62 => b"\x1bOS",
            63 => b"\x1b[15~",
            64 => b"\x1b[17~",
            65 => b"\x1b[18~",
            66 => b"\x1b[19~",
            67 => b"\x1b[20~",
            68 => b"\x1b[21~",
            87 => b"\x1b[23~",
            88 => b"\x1b[24~",
            _ => &[],
        };
        if !seq.is_empty() {
            return Some(seq.to_vec());
        }
        let ch = key_to_char(code, self.shift)?;
        if self.ctrl {
            let lower = ch.to_ascii_lowercase();
            let ctrl_byte = match lower {
                'a'..='z' => Some((lower as u8) & 0x1f),
                ' ' | '@' | '2' => Some(0x00),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '6' => Some(0x1e),
                '_' | '-' | '7' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                _ => None,
            };
            if let Some(byte) = ctrl_byte {
                return Some(vec![byte]);
            }
        }
        let mut buf = [0u8; 4];
        let bytes = ch.encode_utf8(&mut buf).as_bytes();
        if self.alt {
            let mut out = vec![0x1b];
            out.extend_from_slice(bytes);
            return Some(out);
        }
        Some(bytes.to_vec())
    }

    fn edit_key(&mut self, code: u16) {
        if self.ctrl {
            match code {
                31 => {
                    // Ctrl+S
                    if let Err(msg) = self.edit.save() {
                        self.edit.message = msg;
                        self.edit.message_error = true;
                    }
                }
                30 | 32 => {} // Ctrl+A / Ctrl+D ignored
                _ => {}
            }
            return;
        }
        let shift = self.shift;
        match code {
            28 => self.edit.insert_newline(),
            14 => self.edit.backspace(),
            111 => self.edit.delete(),
            103 => self.edit.move_up(),
            108 => self.edit.move_down(),
            105 => self.edit.move_left(),
            106 => self.edit.move_right(),
            102 => self.edit.home(),
            107 => self.edit.end(),
            15 => {
                self.edit.insert_char(' ');
                self.edit.insert_char(' ');
            }
            _ => {
                if let Some(ch) = key_to_char(code, shift) {
                    self.edit.insert_char(ch);
                }
            }
        }
    }

    pub fn handle_loose_keycode(&mut self, code: u16, shift: bool, ctrl: bool, alt: bool, value: i32) {
        self.shift = shift;
        self.ctrl = ctrl;
        self.alt = alt;
        self.handle_key_event(code, value);
    }

    /// Public helper for serial-console fallback input.
    pub fn handle_serial_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match b {
                b'\r' | b'\n' => self.handle_loose_keycode(28, false, false, false, 1),
                0x7f | 0x08 => self.handle_loose_keycode(14, false, false, false, 1),
                0x03 => {
                    let saved = self.focus;
                    self.focus = Kind::Terminal;
                    let _ = self.handle_loose_keycode(46, false, true, false, 1);
                    self.focus = saved;
                }
                b'\t' => self.handle_loose_keycode(15, false, false, false, 1),
                b if b >= 0x20 && b < 0x7f => {
                    let ch = b as char;
                    let code = char_to_key(ch);
                    let shift = ch.is_ascii_uppercase() || "!@#$%^&*()_+{}|:\"~<>?".contains(ch);
                    self.handle_loose_keycode(code, shift, false, false, 1);
                }
                _ => {}
            }
        }
    }
}

fn resolve_terminal_color(color: Color, is_fg: bool, bold: bool) -> u32 {
    match color {
        Color::Default => {
            if is_fg {
                vt::default_fg()
            } else {
                vt::default_bg()
            }
        }
        Color::Indexed(index) => {
            let index = if bold && is_fg && index < 8 { index + 8 } else { index };
            vt::palette_color(index)
        }
        Color::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
    }
}

fn dim_rgb(color: u32) -> u32 {
    let r = ((color >> 16) & 0xff) * 55 / 100;
    let g = ((color >> 8) & 0xff) * 55 / 100;
    let b = (color & 0xff) * 55 / 100;
    (r << 16) | (g << 8) | b
}

/// Characters the bitmap font does not cover but the terminal draws itself.
fn is_printable_glyph(ch: char) -> bool {
    !matches!(ch, '\u{2500}'..='\u{259f}')
}

fn draw_box_or_block(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    cell: Cell,
    fg: u32,
    clip: Rect,
    cw: i32,
    lh: i32,
) -> bool {
    let w = cw * cell.width.max(1) as i32;
    let ch = cell.ch;
    // Block elements: exact rectangles help colour tests and htop bars.
    match ch {
        '█' => {
            canvas.fill_rect_clip(Rect::new(x, y, w, lh), clip, fg);
            return true;
        }
        '▀' => {
            canvas.fill_rect_clip(Rect::new(x, y, w, lh / 2), clip, fg);
            return true;
        }
        '▄' => {
            canvas.fill_rect_clip(Rect::new(x, y + lh / 2, w, lh - lh / 2), clip, fg);
            return true;
        }
        '▌' => {
            canvas.fill_rect_clip(Rect::new(x, y, w / 2, lh), clip, fg);
            return true;
        }
        '▐' => {
            canvas.fill_rect_clip(Rect::new(x + w / 2, y, w - w / 2, lh), clip, fg);
            return true;
        }
        '░' | '▒' | '▓' => {
            let step = if ch == '░' { 4 } else if ch == '▒' { 3 } else { 2 };
            for py in (y..y + lh).step_by(step) {
                for px in (x..x + w).step_by(step) {
                    canvas.fill_rect_clip(Rect::new(px, py, 1, 1), clip, fg);
                }
            }
            return true;
        }
        _ => {}
    }
    // Common TUI symbols the bitmap font does not cover: arrows, selection
    // chevrons, check marks, small triangles and circles.
    let cx = x + w / 2;
    let cy = y + lh / 2;
    match ch {
        '↑' | '↓' => {
            canvas.fill_rect_clip(Rect::new(cx - 1, y + 4, 2, lh - 8), clip, fg);
            for i in 0..4 {
                let yy = if ch == '↑' { y + 4 - i as i32 } else { y + lh - 5 + i as i32 };
                let span = 1 + i as i32;
                canvas.fill_rect_clip(Rect::new(cx - span, yy, span * 2, 2), clip, fg);
            }
            return true;
        }
        '←' | '→' => {
            canvas.fill_rect_clip(Rect::new(x + 2, cy - 1, w - 4, 2), clip, fg);
            for i in 0..3 {
                let xx = if ch == '←' { x + 2 + i as i32 } else { x + w - 3 - i as i32 };
                canvas.fill_rect_clip(Rect::new(xx, cy - 3 - i as i32, 2, 7 + i as i32 * 2), clip, fg);
            }
            return true;
        }
        '↔' => {
            canvas.fill_rect_clip(Rect::new(x + 2, cy - 1, w - 4, 2), clip, fg);
            for i in 0..3 {
                canvas.fill_rect_clip(Rect::new(x + 2 + i as i32, cy - 3 - i as i32, 2, 7 + i as i32 * 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(x + w - 3 - i as i32, cy - 3 - i as i32, 2, 7 + i as i32 * 2), clip, fg);
            }
            return true;
        }
        '↕' => {
            canvas.fill_rect_clip(Rect::new(cx - 1, y + 4, 2, lh - 8), clip, fg);
            for i in 0..3 {
                let span = 1 + i as i32;
                canvas.fill_rect_clip(Rect::new(cx - span, y + 3 - i as i32, span * 2, 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(cx - span, y + lh - 5 + i as i32, span * 2, 2), clip, fg);
            }
            return true;
        }
        '❯' | '›' => {
            for i in 0..5 {
                let d = i as i32;
                canvas.fill_rect_clip(Rect::new(x + 3 + d, y + 4 + d, 2, 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(x + 3 + d, y + lh - 5 - d, 2, 2), clip, fg);
            }
            return true;
        }
        '❮' | '‹' => {
            for i in 0..5 {
                let d = i as i32;
                canvas.fill_rect_clip(Rect::new(x + w - 5 - d, y + 4 + d, 2, 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(x + w - 5 - d, y + lh - 5 - d, 2, 2), clip, fg);
            }
            return true;
        }
        '✔' | '✓' => {
            for i in 0..4 {
                let d = i as i32;
                canvas.fill_rect_clip(Rect::new(x + 2 + d, y + 9 + d, 2, 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(x + 5 + d, y + 12 - d, 2, 2), clip, fg);
            }
            return true;
        }
        '✗' | '✕' | '×' => {
            for i in 0..7 {
                let d = i as i32;
                canvas.fill_rect_clip(Rect::new(x + 2 + d, y + 5 + d, 2, 2), clip, fg);
                canvas.fill_rect_clip(Rect::new(x + w - 3 - d, y + 5 + d, 2, 2), clip, fg);
            }
            return true;
        }
        '•' => {
            canvas.fill_rect_clip(Rect::new(cx - 2, cy - 2, 4, 4), clip, fg);
            return true;
        }
        '●' => {
            canvas.fill_rect_clip(Rect::new(cx - 3, cy - 3, 6, 6), clip, fg);
            canvas.fill_rect_clip(Rect::new(cx - 2, cy - 4, 4, 8), clip, fg);
            canvas.fill_rect_clip(Rect::new(cx - 4, cy - 2, 8, 4), clip, fg);
            return true;
        }
        '○' => {
            canvas.fill_rect_clip(Rect::new(cx - 3, cy - 3, 6, 1), clip, fg);
            canvas.fill_rect_clip(Rect::new(cx - 3, cy + 2, 6, 1), clip, fg);
            canvas.fill_rect_clip(Rect::new(cx - 3, cy - 3, 1, 6), clip, fg);
            canvas.fill_rect_clip(Rect::new(cx + 2, cy - 3, 1, 6), clip, fg);
            return true;
        }
        '▶' | '▸' | '►' => {
            for row in 0..9 {
                let dist = (row as i32 - 4).abs();
                let width = (9 - dist * 2).max(1) / 2 + 1;
                canvas.fill_rect_clip(Rect::new(x + 3, y + 5 + row as i32, width, 1), clip, fg);
            }
            return true;
        }
        '◀' | '◂' | '◄' => {
            for row in 0..9 {
                let dist = (row as i32 - 4).abs();
                let width = (9 - dist * 2).max(1) / 2 + 1;
                canvas.fill_rect_clip(Rect::new(x + w - 3 - width, y + 5 + row as i32, width, 1), clip, fg);
            }
            return true;
        }
        '▾' | '▼' => {
            for row in 0..5 {
                canvas.fill_rect_clip(Rect::new(x + 2 + row as i32, y + 7 + row as i32 * 2, w - 4 - row as i32 * 2, 2), clip, fg);
            }
            return true;
        }
        '▴' | '▲' => {
            for row in 0..5 {
                canvas.fill_rect_clip(Rect::new(x + 2 + (4 - row as i32), y + 5 + row as i32 * 2, w - 4 - (4 - row as i32) * 2, 2), clip, fg);
            }
            return true;
        }
        _ => {}
    }
    // Dashed horizontal and vertical box drawing: draw short dashes.
    let dash: Option<(bool, u8)> = match ch {
        '╌' | '╍' => Some((true, 2)),
        '┄' | '┅' => Some((true, 3)),
        '┈' | '┉' => Some((true, 4)),
        '╎' | '╏' => Some((false, 2)),
        '┆' | '┇' => Some((false, 3)),
        '┊' | '┋' => Some((false, 4)),
        _ => None,
    };
    if let Some((horizontal, dashes)) = dash {
        let count = dashes as i32;
        let t = if ('\u{2550}'..='\u{256c}').contains(&ch) || ch == '╍' || ch == '┅' || ch == '┉' || ch == '╏' || ch == '┇' || ch == '┋' { 2 } else { 1 };
        if horizontal {
            let gap = if count >= 3 { 1 } else { 2 };
            let total = w - 2;
            let seg = ((total - (count - 1) * gap) / count).max(1);
            for idx in 0..count {
                let sx = x + 1 + idx * (seg + gap);
                canvas.fill_rect_clip(Rect::new(sx, cy - t / 2, seg, t), clip, fg);
            }
        } else {
            let gap = if count >= 3 { 1 } else { 2 };
            let total = lh - 4;
            let seg = ((total - (count - 1) * gap) / count).max(1);
            for idx in 0..count {
                let sy = y + 2 + idx * (seg + gap);
                canvas.fill_rect_clip(Rect::new(cx - t / 2, sy, t, seg), clip, fg);
            }
        }
        return true;
    }
    // Box-drawing characters: choose arms (left, right, up, down).
    let arms: Option<(bool, bool, bool, bool)> = match ch {
        '─' | '━' | '═' | '╴' | '╶' | '╸' | '╺' => Some((true, true, false, false)),
        '│' | '┃' | '║' | '╵' | '╷' | '╹' | '╻' => Some((false, false, true, true)),
        '┌' | '┏' | '╔' | '╭' => Some((false, true, false, true)),
        '┐' | '┓' | '╗' | '╮' => Some((true, false, false, true)),
        '└' | '┗' | '╚' | '╰' => Some((false, true, true, false)),
        '┘' | '┛' | '╝' | '╯' => Some((true, false, true, false)),
        '├' | '┣' | '╠' | '╟' => Some((false, true, true, true)),
        '┤' | '┫' | '╣' | '╢' => Some((true, false, true, true)),
        '┬' | '┳' | '╦' | '╤' => Some((true, true, false, true)),
        '┴' | '┻' | '╩' | '╧' => Some((true, true, true, false)),
        '┼' | '╋' | '╬' | '╪' | '╫' => Some((true, true, true, true)),
        _ => None,
    };
    let Some((left, right, up, down)) = arms else { return false };
    let t = if ('\u{2550}'..='\u{256c}').contains(&ch)
        || matches!(ch, '━' | '┃' | '┏' | '┓' | '┗' | '┛' | '┣' | '┫' | '┳' | '┻' | '╋')
    {
        2
    } else {
        1
    };
    let cx = x + w / 2;
    let cy = y + lh / 2;
    if left {
        canvas.fill_rect_clip(Rect::new(x, cy - t / 2, w / 2 + 1, t), clip, fg);
    }
    if right {
        canvas.fill_rect_clip(Rect::new(cx, cy - t / 2, w - w / 2, t), clip, fg);
    }
    if up {
        canvas.fill_rect_clip(Rect::new(cx - t / 2, y, t, lh / 2 + 1), clip, fg);
    }
    if down {
        canvas.fill_rect_clip(Rect::new(cx - t / 2, cy, t, lh - lh / 2), clip, fg);
    }
    true
}

fn char_to_key(ch: char) -> u16 {
    let lower = ch.to_ascii_lowercase();
    match lower {
        '1' | '!' => 2, '2' | '@' => 3, '3' | '#' => 4, '4' | '$' => 5, '5' | '%' => 6,
        '6' | '^' => 7, '7' | '&' => 8, '8' | '*' => 9, '9' | '(' => 10, '0' | ')' => 11,
        '-' | '_' => 12, '=' | '+' => 13,
        'q' => 16, 'w' => 17, 'e' => 18, 'r' => 19, 't' => 20, 'y' => 21, 'u' => 22,
        'i' => 23, 'o' => 24, 'p' => 25, '{' | '[' => 26, '}' | ']' => 27,
        'a' => 30, 's' => 31, 'd' => 32, 'f' => 33, 'g' => 34, 'h' => 35, 'j' => 36,
        'k' => 37, 'l' => 38, ':' | ';' => 39, '"' | '\'' => 40, '~' | '`' => 41,
        '|' | '\\' => 43, 'z' => 44, 'x' => 45, 'c' => 46, 'v' => 47, 'b' => 48,
        'n' => 49, 'm' => 50, '<' | ',' => 51, '>' | '.' => 52, '?' | '/' => 53,
        ' ' => 57,
        _ => 0,
    }
}
