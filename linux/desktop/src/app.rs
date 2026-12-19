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
    ACCENT, ACCENT_DIM, BG, BG_DARK, BORDER, Canvas, CLOSE, DIM, EDITOR_BG, ERROR, FAINT, Font, GOLD,
    GOLD_BG, PANEL, Rect, SELECT, SHADOW, TEXT, TITLE_BG, TOP, TOP_LINE, WINDOW, char_width,
    line_height, text_width,
};
use crate::input::{Event, Input, key_to_char};
use crate::pty::PtyShell;
use crate::setup::SetupWizard;
use crate::store::Store;

pub const TOP_HEIGHT: i32 = 44;
pub const BOTTOM_HEIGHT: i32 = 26;
pub const TITLE_HEIGHT: i32 = 30;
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
            os_release_value(&text, "VERSION_ID").unwrap_or_else(|| "0.18".to_string())
        } else {
            "0.18".to_string()
        };
        // Never borrow an edition name from a non-Rigel host's os-release
        // (for example Ubuntu's "noble" during --render-test).
        let codename = if is_rigel {
            os_release_value(&text, "VERSION_CODENAME")
        } else {
            None
        }
        .unwrap_or_else(|| {
            if version == "0.16" {
                "Linux Light".to_string()
            } else {
                "Ready to Code".to_string()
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Terminal,
    Files,
    Edit,
    Store,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Terminal => "Terminal",
            Kind::Files => "Files",
            Kind::Edit => "Edit",
            Kind::Store => "Store",
        }
    }

    fn index(self) -> usize {
        match self {
            Kind::Terminal => 0,
            Kind::Files => 1,
            Kind::Edit => 2,
            Kind::Store => 3,
        }
    }

    pub const ALL: [Kind; 4] = [Kind::Terminal, Kind::Files, Kind::Edit, Kind::Store];
}

// ---------------------------------------------------------------------------
// Terminal
// ---------------------------------------------------------------------------

pub struct Terminal {
    pub shell: Option<PtyShell>,
    lines: Vec<String>,
    current: String,
    pub sample: bool,
    pub cols: i32,
    pub rows: i32,
    pub scroll: usize,
    escape_kind: u8,
    pub spawn_error: Option<String>,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            shell: None,
            lines: Vec::new(),
            current: String::new(),
            sample: false,
            cols: 80,
            rows: 24,
            scroll: 0,
            escape_kind: 0,
            spawn_error: None,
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
        let text = String::from_utf8_lossy(bytes);
        for ch in text.chars() {
            match self.escape_kind {
                // Saw ESC: choose the control sequence type.
                1 => {
                    self.escape_kind = match ch {
                        '[' => 2, // CSI: ends at a final byte in @..~
                        ']' => 3, // OSC: ends at BEL or ST (ESC backslash)
                        _ => 0,
                    };
                    continue;
                }
                // CSI sequence (cursor movement, bracketed paste, colours).
                2 => {
                    if ('@'..='~').contains(&ch) {
                        self.escape_kind = 0;
                    }
                    continue;
                }
                // OSC payload (window title, shell integration markers).
                3 => {
                    if ch == '\x07' {
                        self.escape_kind = 0;
                    } else if ch == '\x1b' {
                        self.escape_kind = 4;
                    }
                    continue;
                }
                // ESC inside an OSC: a backslash makes ST and ends the OSC.
                4 => {
                    if ch == '\\' || ch == '\x07' {
                        self.escape_kind = 0;
                    } else if ch != '\x1b' {
                        self.escape_kind = 3;
                    }
                    continue;
                }
                _ => {}
            }
            match ch {
                '\x1b' => {
                    self.escape_kind = 1;
                }
                '\r' => {}
                '\n' => {
                    self.lines.push(std::mem::take(&mut self.current));
                    if self.lines.len() > 1500 {
                        let drop = self.lines.len() - 1000;
                        self.lines.drain(0..drop);
                    }
                }
                '\x08' => {
                    self.current.pop();
                }
                '\x07' | '\x0c' => {}
                c if c.is_control() => {}
                c => self.current.push(c),
            }
        }
        self.scroll = 0;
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
            if let Some(shell) = self.shell.as_mut() {
                shell.resize(cols as u16, rows as u16);
            }
        }
    }

    pub fn set_sample(&mut self, lines: Vec<String>) {
        self.sample = true;
        self.lines = lines;
        self.current = "rigel:~$ ".to_string();
    }

    fn visual_lines(&self) -> Vec<String> {
        let cols = self.cols.max(10) as usize;
        let mut out = Vec::new();
        for line in self.lines.iter().chain(std::iter::once(&self.current)) {
            let mut rest = line.as_str();
            if rest.is_empty() {
                out.push(String::new());
                continue;
            }
            while rest.chars().count() > cols {
                let split = rest.char_indices().nth(cols).map(|(i, _)| i).unwrap_or(rest.len());
                out.push(rest[..split].to_string());
                rest = &rest[split..];
            }
            out.push(rest.to_string());
        }
        out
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
    windows: [WindowState; 4],
    z: Vec<Kind>,
    focus: Kind,
    dragging: Option<(Kind, i32, i32)>,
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
    pub store: Store,
    terminal_dump_seen: Option<String>,
}

fn store_rect(width: i32, height: i32) -> Rect {
    if width >= 1200 && height <= 760 {
        Rect::new(90, 62, width - 180, height - 110)
    } else if width >= 1000 {
        Rect::new(32, 58, width - 64, height - 104)
    } else {
        Rect::new(10, 52, (width - 20).max(300), (height - 96).max(240))
    }
}

fn layout_for(width: i32, height: i32) -> [Rect; 4] {
    let store = store_rect(width, height);
    if width >= 1200 && height <= 760 {
        [
            Rect::new(36, 76, 610, 366),
            Rect::new(670, 76, 574, 366),
            Rect::new(160, 470, 960, 220),
            store,
        ]
    } else if width >= 1100 {
        [
            Rect::new(32, 72, 590, 370),
            Rect::new(640, 72, 600, 370),
            Rect::new(120, 466, 1000, 240),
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
            ]
        } else {
            [
                Rect::new(24, 66, 560, 336),
                Rect::new(604, 66, width - 628, 336),
                Rect::new(80, 420, width - 160, (height - 470).max(140)),
                store,
            ]
        }
    }
}

fn default_home() -> PathBuf {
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
        let store = Store::new(&home);
        let windows = [
            WindowState { rect: rects[0], open: true },
            WindowState { rect: rects[1], open: true },
            WindowState { rect: rects[2], open: true },
            WindowState { rect: rects[3], open: false },
        ];
        let default_path = PathBuf::from("/home/rigel/notes.txt");
        Self {
            width,
            height,
            windows,
            z: vec![Kind::Terminal],
            focus: Kind::Terminal,
            dragging: None,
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
            store,
            terminal_dump_seen: None,
        }
    }

    /// Open (or deliberately skip) the setup wizard at desktop startup.
    pub fn init_setup(&mut self, force: bool) {
        if self.setup.auto_open(force) {
            self.dirty = true;
        }
    }

    /// Poll setup helper logs, the rigel-setup reopen request, network state
    /// and the documented Terminal dump test hook. Returns true when the
    /// desktop needs a redraw.
    pub fn poll_hooks(&mut self) -> bool {
        let mut changed = self.setup.tick();
        let net = read_network_state();
        if net != self.net_on {
            self.net_on = net;
            self.store.set_network(net);
            changed = true;
        }
        if self.store.take_reopen_request() {
            self.open_kind(Kind::Store);
            changed = true;
        }
        if self.store.tick(self.net_on) {
            changed = true;
        }
        let request = Path::new("/tmp/rigel-terminal-dump.request");
        if request.exists() {
            let content = fs::read_to_string(request).unwrap_or_default();
            let already = self.terminal_dump_seen.as_deref() == Some(content.as_str());
            if !already {
                let mut text = self.terminal.lines.join("\n");
                if !self.terminal.current.is_empty() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&self.terminal.current);
                }
                text.push('\n');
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
        Rect::new(win.rect.right() - 28, win.rect.y + 4, 22, 22)
    }

    fn sync_terminal_size(&mut self) {
        let win = &self.windows[Kind::Terminal.index()];
        if !win.open {
            return;
        }
        let body = Self::body_of(win).inset(10, 10);
        let hint = 22;
        let cw = char_width(Font::Body).max(1);
        let lh = line_height(Font::Body).max(1);
        let cols = ((body.w).max(120) / cw).max(20);
        let rows = ((body.h - hint).max(60) / lh).max(4);
        self.terminal.resize(cols, rows);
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

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    pub fn draw(&mut self) -> Canvas {
        let mut canvas = Canvas::new(self.width.max(320) as usize, self.height.max(240) as usize);
        self.draw_wallpaper(&mut canvas);
        self.draw_top_bar(&mut canvas);
        self.draw_bottom_bar(&mut canvas);
        let z = self.z.clone();
        for kind in z {
            if self.windows[kind.index()].open {
                self.draw_window(&mut canvas, kind);
            }
        }
        self.setup.draw(&mut canvas);
        canvas
    }

    fn draw_wallpaper(&self, canvas: &mut Canvas) {
        canvas.fill(BG);
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        // Soft graphite bands.
        canvas.fill_rect(Rect::new(0, TOP_HEIGHT, w, 10), 0x23262b);
        let star_x = w - 190;
        let star_y = 200;
        canvas.draw_mark(star_x, star_y, 150.0, 22);
        canvas.draw_text_font(star_x - 150, star_y + 178, "RIGEL", 0x343a42, Font::Brand);
        canvas.draw_text_clip(
            28,
            h - BOTTOM_HEIGHT - 34,
            "a private OS for people who code.",
            FAINT,
            Font::Body,
            Rect::new(0, 0, w, h),
        );
    }

    fn top_buttons(&self) -> [(Kind, Rect); 4] {
        let start = 196;
        let bw = 92;
        let gap = 8;
        [
            (Kind::Terminal, Rect::new(start, 7, bw, 30)),
            (Kind::Files, Rect::new(start + bw + gap, 7, bw, 30)),
            (Kind::Edit, Rect::new(start + (bw + gap) * 2, 7, bw, 30)),
            (Kind::Store, Rect::new(start + (bw + gap) * 3, 7, bw, 30)),
        ]
    }

    fn net_badge_rect(&self) -> Rect {
        Rect::new(self.width - 112, 8, 96, 28)
    }

    fn draw_top_bar(&self, canvas: &mut Canvas) {
        let w = canvas.width as i32;
        canvas.fill_rect(Rect::new(0, 0, w, TOP_HEIGHT), TOP);
        canvas.fill_rect(Rect::new(0, TOP_HEIGHT - 2, w, 2), TOP_LINE);
        canvas.draw_mark(28, 21, 17.0, 255);
        canvas.draw_text_font(54, 7, "RIGEL", TEXT, Font::Brand);
        canvas.draw_text_font(54 + text_width("RIGEL", Font::Brand) + 10, 19, version(), ACCENT, Font::Body);
        let full = Rect::new(0, 0, w, TOP_HEIGHT);
        for (kind, rect) in self.top_buttons() {
            let active = self.focus == kind && self.windows[kind.index()].open;
            canvas.fill_rect(rect, if active { SELECT } else { PANEL });
            canvas.stroke_rect(rect, if active { ACCENT } else { BORDER });
            canvas.draw_text_center(
                rect.x + rect.w / 2,
                rect.y + 7,
                kind.title(),
                if active { ACCENT } else { TEXT },
                Font::Body,
                full,
            );
        }
        let badge = self.net_badge_rect();
        let (bg, border, fg, label) = if self.net_on {
            (GOLD_BG, GOLD, GOLD, "NET ON")
        } else {
            (PANEL, BORDER, DIM, "NET OFF")
        };
        canvas.fill_rect(badge, bg);
        canvas.stroke_rect(badge, border);
        canvas.draw_text_center(badge.x + badge.w / 2, badge.y + 6, label, fg, Font::Body, full);
        let clock = self.clock_string();
        canvas.draw_text_right(badge.x - 14, 14, &clock, DIM, Font::Body, full);
    }

    fn draw_bottom_bar(&self, canvas: &mut Canvas) {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        let rect = Rect::new(0, h - BOTTOM_HEIGHT, w, BOTTOM_HEIGHT);
        canvas.fill_rect(rect, BG_DARK);
        canvas.fill_rect(Rect::new(0, rect.y, w, 1), BORDER);
        let clip = Rect::new(0, rect.y, w, BOTTOM_HEIGHT);
        let left_clip = Rect::new(0, rect.y, (w - 270).max(200), BOTTOM_HEIGHT);
        canvas.draw_text_clip(
            14,
            rect.y + 4,
            "Click a top-bar button. Network starts off; use the NET badge.",
            DIM,
            Font::Body,
            left_clip,
        );
        canvas.draw_text_right(
            w - 14,
            rect.y + 4,
            edition_title().as_str(),
            FAINT,
            Font::Body,
            clip,
        );
    }

    fn draw_window(&self, canvas: &mut Canvas, kind: Kind) {
        let win = &self.windows[kind.index()];
        if !win.open {
            return;
        }
        let rect = win.rect;
        let active = self.focus == kind;
        canvas.fill_rect(Rect::new(rect.x + 5, rect.y + 5, rect.w, rect.h), SHADOW);
        canvas.fill_rect(rect, WINDOW);
        canvas.fill_rect(Rect::new(rect.x, rect.y, rect.w, TITLE_HEIGHT), TITLE_BG);
        if active {
            canvas.fill_rect(Rect::new(rect.x, rect.y, rect.w, 2), ACCENT);
        }
        canvas.stroke_rect(rect, if active { ACCENT_DIM } else { BORDER });
        // Title bar.
        canvas.draw_mark(rect.x + 19, rect.y + 16, 9.0, 255);
        canvas.draw_text_font(
            rect.x + 34,
            rect.y + 6,
            kind.title(),
            if active { TEXT } else { DIM },
            Font::Title,
        );
        let close = Self::close_rect(win);
        canvas.fill_rect(close, CLOSE);
        canvas.draw_text_center(close.x + close.w / 2, close.y + 3, "x", TEXT, Font::Body, close);
        // Header subtitle.
        let subtitle = match kind {
            Kind::Terminal => {
                if Path::new("/bin/bash").is_file() {
                    "real bash on a pty"
                } else {
                    "real /bin/sh on a pty"
                }
            }
            Kind::Files => "real files on the Linux disk",
            Kind::Edit => "save real text files",
            Kind::Store => "curated apps, real pacman, no account",
        };
        canvas.draw_text_right(
            close.x - 10,
            rect.y + 8,
            subtitle,
            FAINT,
            Font::Body,
            Rect::new(rect.x, rect.y, rect.w - 40, TITLE_HEIGHT),
        );
        match kind {
            Kind::Terminal => self.draw_terminal(canvas, win, active),
            Kind::Files => self.draw_files(canvas, win, active),
            Kind::Edit => self.draw_edit(canvas, win, active),
            Kind::Store => self.store.draw(canvas, win.rect, active),
        }
    }

    fn draw_terminal(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let body = Self::body_of(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), EDITOR_BG);
        let inner = body.inset(10, 8);
        let hint_h = 22;
        let text_clip = Rect::new(inner.x, inner.y, inner.w, inner.h - hint_h);
        canvas.fill_rect_clip(text_clip, body, 0x15181d);
        canvas.stroke_rect_clip(text_clip, body, BORDER);
        let cw = char_width(Font::Body);
        let lh = line_height(Font::Body);
        let cols = self.terminal.cols.max(10) as usize;
        let visual = self.terminal.visual_lines();
        let rows = ((text_clip.h - 10).max(lh) / lh) as usize;
        let start = visual.len().saturating_sub(rows);
        let clip = text_clip.inset(5, 4);
        let mut y = clip.y;
        for (i, line) in visual.iter().skip(start).enumerate() {
            let is_prompt_line = line.starts_with("rigel:");
            let color = if line.starts_with("Rigel ") || line.starts_with("a private") {
                ACCENT
            } else if is_prompt_line {
                TEXT
            } else {
                DIM
            };
            // Prompt part in teal, rest in text. Prompts end in $ (user) or # (root).
            let prompt_end = if is_prompt_line {
                line.find('#').or_else(|| line.find('$'))
            } else {
                None
            };
            if let Some(pos) = prompt_end {
                let (prompt, rest) = line.split_at(pos + 1);
                canvas.draw_text_clip(clip.x, y, prompt, ACCENT, Font::Body, clip);
                let offset = prompt.chars().count() as i32 * cw;
                canvas.draw_text_clip(clip.x + offset, y, rest, TEXT, Font::Body, clip);
                if i == rows - 1 && active {
                    let cx = clip.x + line.chars().count() as i32 * cw;
                    if cx < clip.right() - 2 {
                        canvas.fill_rect_clip(Rect::new(cx + 1, y + 1, 8, 15), clip, ACCENT);
                    }
                }
                y += lh;
                continue;
            }
            canvas.draw_text_clip(clip.x, y, line, color, Font::Body, clip);
            y += lh;
        }
        if visual.len() == 0 || self.terminal.current.is_empty() && visual.len() <= 1 {
            // Empty state hint.
        }
        // Hint bar at the bottom of the terminal.
        let hint_rect = Rect::new(body.x + 10, body.bottom() - 26, body.w - 20, 20);
        let hint = if let Some(err) = &self.terminal.spawn_error {
            err.as_str()
        } else {
            "Real commands: uname -a, ls, cat /etc/os-release."
        };
        canvas.draw_text_clip(
            hint_rect.x,
            hint_rect.y + 1,
            hint,
            if self.terminal.spawn_error.is_some() { ERROR } else { FAINT },
            Font::Body,
            hint_rect,
        );
    }

    fn files_layout(win: &WindowState) -> (Rect, Rect, Rect, i32) {
        let body = Self::body_of(win);
        let inner = body.inset(8, 8);
        let path_bar = Rect::new(inner.x, inner.y, inner.w, 28);
        let refresh = Rect::new(path_bar.right() - 76, path_bar.y + 3, 72, 22);
        let msg_h = if true { 22 } else { 0 };
        let list = Rect::new(inner.x, path_bar.bottom() + msg_h + 2, inner.w, inner.h - 28 - msg_h - 2);
        (body, path_bar, refresh, list.y)
    }

    fn draw_files(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let body = Self::body_of(win);
        let (body, path_bar, refresh, list_y) = Self::files_layout(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), WINDOW);
        let full = Rect::new(body.x, body.y, body.w, body.h);
        // Path bar.
        canvas.fill_rect(path_bar, PANEL);
        canvas.stroke_rect_clip(path_bar, body, BORDER);
        let path_text = format!("Path: {}", self.files.cwd.display());
        canvas.draw_text_clip(
            path_bar.x + 8,
            path_bar.y + 6,
            &path_text,
            TEXT,
            Font::Body,
            Rect::new(path_bar.x + 1, path_bar.y, path_bar.w - 86, path_bar.h),
        );
        canvas.fill_rect(refresh, PANEL);
        canvas.stroke_rect_clip(refresh, body, BORDER);
        canvas.draw_text_center(refresh.x + refresh.w / 2, refresh.y + 3, "Refresh", ACCENT, Font::Body, refresh);
        // Message line.
        let msg_rect = Rect::new(path_bar.x, path_bar.bottom() + 3, path_bar.w, 18);
        let (msg, color) = if !self.files.message.is_empty() {
            (self.files.message.clone(), if self.files.message_error { ERROR } else { DIM })
        } else {
            (String::new(), DIM)
        };
        if !msg.is_empty() {
            canvas.draw_text_clip(msg_rect.x + 4, msg_rect.y, &msg, color, Font::Body, msg_rect);
        }
        // File rows.
        let row_h = 24;
        let visible = ((body.bottom() - 8 - list_y).max(row_h) / row_h) as usize;
        let scroll = self.files.scroll.min(self.files.entries.len().saturating_sub(1));
        let list_clip = Rect::new(body.x + 6, list_y, body.w - 12, body.bottom() - list_y - 6);
        canvas.fill_rect_clip(list_clip, body, EDITOR_BG);
        canvas.stroke_rect_clip(list_clip, body, BORDER);
        for (row, idx) in (scroll..self.files.entries.len()).take(visible).enumerate() {
            let entry = &self.files.entries[idx];
            let ry = list_y + 4 + row as i32 * row_h;
            let row_rect = Rect::new(list_clip.x + 2, ry - 2, list_clip.w - 4, row_h);
            let selected = idx == self.files.selected;
            if selected {
                canvas.fill_rect_clip(row_rect, list_clip, SELECT);
            }
            let marker = if entry.is_dir { "DIR" } else { "FILE" };
            canvas.draw_text_clip(
                row_rect.x + 8,
                ry + 2,
                marker,
                if entry.is_dir { ACCENT } else { FAINT },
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
                row_rect.x + 54,
                ry + 2,
                &name,
                if entry.is_dir { ACCENT } else { TEXT },
                Font::Body,
                list_clip,
            );
            if !entry.is_dir && !entry.is_parent {
                let size = format!("{} B", entry.size);
                canvas.draw_text_right(
                    row_rect.right() - 8,
                    ry + 2,
                    &size,
                    DIM,
                    Font::Body,
                    list_clip,
                );
            }
        }
        if self.files.entries.is_empty() {
            canvas.draw_text_clip(
                list_clip.x + 12,
                list_y + 12,
                "(empty folder)",
                DIM,
                Font::Body,
                list_clip,
            );
        }
        let hint_rect = Rect::new(body.x + 10, body.bottom() - 24, body.w - 20, 18);
        canvas.draw_text_clip(
            hint_rect.x,
            hint_rect.y,
            if active { "Click/Enter opens. Text files open in Edit. Refresh rereads the folder." } else { "Up/Down select. Enter opens. Text files open in Edit." },
            FAINT,
            Font::Body,
            hint_rect,
        );
    }

    fn edit_text_area(win: &WindowState) -> (Rect, Rect, Rect) {
        let body = Self::body_of(win);
        let inner = body.inset(8, 8);
        let status = Rect::new(inner.x, inner.bottom() - 24, inner.w, 24);
        let text = Rect::new(inner.x, inner.y, inner.w, inner.h - 26);
        (body, status, text)
    }

    fn draw_edit(&self, canvas: &mut Canvas, win: &WindowState, active: bool) {
        let (body, status, text) = Self::edit_text_area(win);
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), WINDOW);
        canvas.fill_rect_clip(text, body, EDITOR_BG);
        canvas.stroke_rect_clip(text, body, BORDER);
        let clip = text.inset(6, 4);
        let cw = char_width(Font::Body);
        let lh = line_height(Font::Body);
        let digits = self.edit.lines.len().max(1).to_string().len() as i32;
        let gutter = digits * cw + 16;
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
            canvas.draw_text_clip(clip.x + 4, y, &num, FAINT, Font::Body, clip);
            let s: String = line.iter().collect();
            let text_clip = Rect::new(clip.x + gutter, clip.y, clip.w - gutter, clip.h);
            canvas.draw_text_clip(clip.x + gutter, y, &s, TEXT, Font::Body, text_clip);
            if active && line_no == cursor_row {
                let col = self.edit.col.min(line.len());
                let cx = clip.x + gutter + col as i32 * cw;
                if cx < clip.right() - 2 {
                    canvas.fill_rect_clip(Rect::new(cx + 1, y + 1, 2, 15), text_clip, ACCENT);
                }
            }
        }
        // Status bar.
        canvas.fill_rect(status, TITLE_BG);
        canvas.fill_rect(Rect::new(status.x, status.y, status.w, 1), BORDER);
        let modified = if self.edit.modified { " [modified]" } else { "" };
        let left = format!("{}{}", self.edit.path.display(), modified);
        canvas.draw_text_clip(status.x + 8, status.y + 4, &left, if self.edit.modified { GOLD } else { TEXT }, Font::Body, status);
        if !self.edit.message.is_empty() {
            let msg_x = status.x + 8 + text_width(&left, Font::Body) + 16;
            let msg_clip = Rect::new(msg_x, status.y, status.right() - msg_x - 110, status.h);
            if msg_clip.w > 20 {
                canvas.draw_text_clip(
                    msg_x,
                    status.y + 4,
                    &self.edit.message,
                    if self.edit.message_error { ERROR } else { ACCENT },
                    Font::Body,
                    msg_clip,
                );
            }
        }
        canvas.draw_text_right(
            status.right() - 8,
            status.y + 4,
            "Ctrl+S save",
            FAINT,
            Font::Body,
            status,
        );
    }

    // -----------------------------------------------------------------------
    // Mouse
    // -----------------------------------------------------------------------

    pub fn handle_pointer_event(&mut self, event: &Event) {
        if self.input.is_none() {
            return;
        }
        if event.kind == 2 || event.kind == 3 {
            if let Some(input) = self.input.as_mut() {
                input.apply_pointer_event(event);
            }
            if let Some((kind, off_x, off_y)) = self.dragging {
                if let Some(input) = self.input.as_ref() {
                    let win = &mut self.windows[kind.index()];
                    win.rect.x = (input.mouse_x - off_x).clamp(0, (self.width - 120).max(0));
                    win.rect.y = (input.mouse_y - off_y).clamp(0, (self.height - 80).max(0));
                    self.dirty = true;
                }
            }
            return;
        }
        if event.kind != 1 || (event.code != 0x110 && event.code != 0x111) {
            return;
        }
        if event.code == 0x111 {
            return;
        }
        let (x, y) = match self.input.as_ref() {
            Some(input) => (input.mouse_x, input.mouse_y),
            None => return,
        };
        if event.value == 1 {
            self.mouse_press(x, y);
        } else if event.value == 0 {
            self.dragging = None;
            if let Some(input) = self.input.as_mut() {
                input.left_down = false;
            }
        }
    }

    fn mouse_press(&mut self, x: i32, y: i32) {
        if self.setup.open {
            self.setup.click(x, y);
            self.net_on = read_network_state();
            self.dirty = true;
            return;
        }
        if y < TOP_HEIGHT {
            for (kind, rect) in self.top_buttons() {
                if rect.contains(x, y) {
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
                self.close_kind(kind);
                return;
            }
            let body = Self::body_of(&win);
            if y < body.y {
                // Title bar drag.
                self.dragging = Some((kind, x - win.rect.x, y - win.rect.y));
                return;
            }
            match kind {
                Kind::Terminal => {}
                Kind::Files => self.files_click(kind, &win, x, y),
                Kind::Edit => self.edit_click(&win, x, y),
                Kind::Store => self.store.handle_click(x, y, win.rect),
            }
            return;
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
        let list_clip = Rect::new(body.x + 6, list_y, body.w - 12, body.bottom() - list_y - 6);
        if !list_clip.contains(x, y) {
            return;
        }
        let row = ((y - list_y - 4) / 24).max(0) as usize;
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
        let clip = text.inset(6, 4);
        if !clip.contains(x, y) {
            return;
        }
        let cw = char_width(Font::Body).max(1);
        let lh = line_height(Font::Body).max(1);
        let digits = self.edit.lines.len().max(1).to_string().len() as i32;
        let gutter = digits * cw + 16;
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
        if self.setup.open {
            self.setup.handle_key(code, self.shift, self.ctrl, self.alt, value);
            self.net_on = read_network_state();
            self.dirty = true;
            return;
        }
        // Global shortcuts.
        if self.alt {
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
        }
    }

    fn terminal_key_bytes(&self, code: u16) -> Option<Vec<u8>> {
        let seq: &[u8] = match code {
            28 => b"\r",
            14 => b"\x7f",
            15 => b"\t",
            103 => b"\x1b[A",
            108 => b"\x1b[B",
            106 => b"\x1b[C",
            105 => b"\x1b[D",
            102 => b"\x1b[H",
            107 => b"\x1b[F",
            104 => b"\x1b[5~",
            109 => b"\x1b[6~",
            111 => b"\x1b[3~",
            59 => b"\x1bOP",
            60 => b"\x1bOQ",
            61 => b"\x1bOR",
            62 => b"\x1bOS",
            _ => &[],
        };
        if !seq.is_empty() {
            return Some(seq.to_vec());
        }
        if let Some(ch) = key_to_char(code, self.shift) {
            if self.ctrl {
                let lower = ch.to_ascii_lowercase();
                if lower.is_ascii_lowercase() {
                    return Some(vec![(lower as u8) & 0x1f]);
                }
                if ch == '[' {
                    return Some(vec![0x1b]);
                }
            }
            let mut buf = [0u8; 4];
            return Some(ch.encode_utf8(&mut buf).as_bytes().to_vec());
        }
        None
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
