//! Graphical desktop runtime for Aegis OS.
//!
//! Separate from the text shell: the shell parser only produces
//! `Command::Gui`, and `main.rs` calls [`run`]. The scene is drawn with
//! `kernel::gfx` into a heap back buffer when memory allows, and copied to the
//! framebuffer once per change. A software cursor overlay sits on top.
//!
//! Milestone 8 added the focus model, top-bar app buttons, Terminal (runs
//! shell commands with captured output) and Files (read-only AegisFS browser
//! and text viewer). Milestone 9 adds the Edit app, a text editor that saves
//! through AegisFS. Pure app state lives in `kernel::terminal`,
//! `kernel::files_app` and `kernel::editor`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use kernel::desktop::{
    app_button_rect, Desktop, OpenOutcome, Window, WindowHit, WindowKind, APP_BUTTONS,
    APP_BUTTON_STRIDE, APP_BUTTON_W, APP_BUTTON_X, TITLE_BAR_HEIGHT, TOP_BAR_HEIGHT,
};
use kernel::editor::{
    self, EditorBuffer, MAX_EDITOR_BYTES,
};
use kernel::files_app::{self, DirEntry, FilesState, FsSummary, ListItemKind, Source};
use kernel::status::{self, check_sync_admin, check_unsaved_edits, SyncOutcome};
use kernel::gfx::{ARROW_SPRITE, CursorOverlay, PixelFormat, Rect, Surface, TITLE_SCALE};
use kernel::keyboard::{
    KEY_BACKSPACE, KEY_CTRL_F, KEY_CTRL_G, KEY_CTRL_S, KEY_CTRL_SHIFT_S, KEY_CTRL_Z,
    KEY_DELETE, KEY_DOWN, KEY_END, KEY_ENTER, KEY_ESCAPE, KEY_HOME, KEY_LEFT, KEY_PAGEDOWN,
    KEY_PAGEUP, KEY_RIGHT, KEY_TAB, KEY_UP,
};
use kernel::terminal::{self, Terminal};

use crate::ata_driver;
use crate::console;
use crate::drivers;
use crate::interrupts;
use crate::kheap;
use crate::mouse_driver;
use crate::serial;
use crate::tasks;

const VERSION_TEXT: &str = "Aegis 0.15 - Fifteenth Light";

// Desktop palette. Keep these in sync with the QEMU screendump checks.
const BG: u32 = 0x0e141b;
const TOP_BAR: u32 = 0x121b26;
const ACCENT: u32 = 0x5eead4;
const WINDOW_BG: u32 = 0x17212b;
const TITLE_BG: u32 = 0x22303d;
const BORDER: u32 = 0x2f3f4f;
const SHADOW: u32 = 0x070b10;
const TEXT: u32 = 0xe6edf3;
const DIM: u32 = 0x93a4b5;
const CLOSE_BG: u32 = 0xb45454;
const CLOSE_X: u32 = 0x2b0f0f;
const BUTTON_BG: u32 = 0x1b2836;
const BUTTON_ACTIVE_BG: u32 = 0x134e4a;
const ERROR_TEXT: u32 = 0xf3b0a8;
const EDITOR_MODIFIED: u32 = 0xf2c14e;

/// How often (in PIT ticks) the scene is refreshed so live values update.
const CLOCK_REDRAW_TICKS: u64 = 10;

const SYSTEM_LINE_COUNT: i32 = 7;
const SYSTEM_LINE_HEIGHT: i32 = 26;

const ABOUT_LINES: [(&str, u32); 7] = [
    (VERSION_TEXT, ACCENT),
    ("Privacy-first OS in Rust", TEXT),
    ("Mark Sikorski (Ventqe)", TEXT),
    ("MIT licence", DIM),
    ("No telemetry. Networking off at boot.", DIM),
    ("Esc shell  Ctrl+S Save  Ctrl+Z Undo", DIM),
    ("Ctrl+F Find  Ctrl+G Line  Ctrl+Shift+S Save As", DIM),
];

// Terminal grid layout.
const TERM_CELL_H: i32 = 20;
const TERM_PAD: i32 = 12;

// Files layout.
const FILES_ROW_H: i32 = 22;
const FILES_VIEW_LINE_H: i32 = 20;
const FILES_PATH_OFFSET: i32 = 8;
const FILES_SUMMARY_OFFSET: i32 = 34;
const FILES_SEPARATOR_OFFSET: i32 = 56;
const FILES_CONTENT_OFFSET: i32 = 66;
const FILES_BACK_W: i32 = 64;
const FILES_BACK_H: i32 = 24;
const FILES_BUTTON_GAP: i32 = 8;

// Editor layout.
const EDITOR_STATUS_H: i32 = 64;
const EDITOR_LINE_H: i32 = 20;
const EDITOR_GUTTER_CHARS: i32 = 4;

/// Fixed-capacity text buffer for formatting live values without allocating.
struct StackBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if self.len >= N {
                break;
            }
            self.bytes[self.len] = if byte.is_ascii() { byte } else { b'?' };
            self.len += 1;
        }
        Ok(())
    }
}

fn print_error(message: &str) {
    serial::write_str(message);
    serial::write_str("\n");
    console::set_colors(console::ERROR, console::BG);
    console::write_fmt(format_args!("{}\n", message));
    console::set_colors(console::TEXT, console::BG);
}

fn log_line(text: &str) {
    serial::write_str(text);
    serial::write_str("\n");
}

/// Read-only filesystem source for the Files app, backed by the live AegisFS.
struct KernelFs;

impl Source for KernelFs {
    fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        crate::kfs::list_visible(path)
            .map(|(entries, _)| {
                entries
                    .into_iter()
                    .map(|entry| DirEntry {
                        name: entry.name,
                        is_folder: entry.is_folder,
                        size: entry.size,
                    })
                    .collect()
            })
            .map_err(|error| format!("{}", error))
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        crate::kfs::read(path).map_err(|error| format!("{}", error))
    }

    fn stats(&self) -> Result<FsSummary, String> {
        crate::kfs::stats()
            .map(|stats| FsSummary {
                files: stats.files,
                folders: stats.folders,
                bytes: stats.bytes,
                nodes: stats.nodes,
                max_nodes: kernel::fs::MAX_NODES,
            })
            .map_err(|error| format!("{}", error))
    }

    fn hidden(&self, path: &str) -> usize {
        crate::kfs::list_visible(path)
            .map(|(_, hidden)| hidden)
            .unwrap_or(0)
    }

    fn revision(&self) -> u64 {
        crate::kfs::revision()
    }

    fn create_file(&self, path: &str) -> Result<(), String> {
        crate::kfs::write(path, "").map_err(|error| format!("{}", error))
    }

    fn create_folder(&self, path: &str) -> Result<(), String> {
        crate::kfs::mkdir(path).map_err(|error| format!("{}", error))
    }

    fn rename(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        crate::kfs::rename(old_path, new_path).map_err(|error| format!("{}", error))
    }

    fn delete(&self, path: &str, is_folder: bool) -> Result<(), String> {
        if is_folder {
            crate::kfs::rmdir(path).map_err(|error| format!("{}", error))
        } else {
            crate::kfs::remove(path).map_err(|error| format!("{}", error))
        }
    }
}

fn log_files_dir(files: &FilesState) {
    log_line(&format!(
        "Files: open dir {} ({} entries)",
        files.cwd(),
        files.items().len()
    ));
    for item in files.items() {
        match item.kind {
            ListItemKind::Parent => log_line(&format!(
                "Files: item .. parent {}",
                files_app::parent_path(files.cwd())
            )),
            ListItemKind::Folder => {
                log_line(&format!("Files: item {} folder {}", item.path, item.size))
            }
            ListItemKind::File => {
                log_line(&format!("Files: item {} file {}", item.path, item.size))
            }
        }
    }
}

fn log_files_error(files: &FilesState) {
    if let Some(message) = files.message() {
        log_line(&format!("Files: error {}", message));
    }
}

/// Prompt shown inside the Edit window (in addition to the discard prompt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorPrompt {
    None,
    Find,
    GotoLine,
    SaveAs,
}

/// State of the single Edit window.
struct EditorApp {
    buffer: EditorBuffer,
    path: String,
    status: String,
    status_error: bool,
    scroll_row: usize,
    discard_prompt: bool,
    prompt: EditorPrompt,
    prompt_input: String,
    find_query: String,
    read_only: bool,
}

impl EditorApp {
    fn new_untitled() -> Self {
        Self {
            buffer: EditorBuffer::new(),
            path: String::from("/untitled.txt"),
            status: String::from("New file. Ctrl+S saves. Ctrl+F find, Ctrl+G line, Ctrl+Shift+S Save As."),
            status_error: false,
            scroll_row: 0,
            discard_prompt: false,
            prompt: EditorPrompt::None,
            prompt_input: String::new(),
            find_query: String::new(),
            read_only: false,
        }
    }

    fn from_file(path: String, bytes: &[u8]) -> Result<Self, String> {
        let mut buffer = EditorBuffer::from_bytes(bytes).map_err(|error| format!("{}", error))?;
        buffer.cursor_to_end();
        let read_only = !crate::kfs::can_write(&path);
        let status = if read_only {
            format!(
                "Opened {} ({} bytes) - READ-ONLY: saving is refused. Use Save As (Ctrl+Shift+S).",
                path,
                bytes.len()
            )
        } else {
            format!("Opened {} ({} bytes)", path, bytes.len())
        };
        if read_only {
            log_line(&format!("Editor: read-only {}", path));
        }
        Ok(Self {
            status,
            path,
            buffer,
            status_error: read_only,
            scroll_row: 0,
            discard_prompt: false,
            prompt: EditorPrompt::None,
            prompt_input: String::new(),
            find_query: String::new(),
            read_only,
        })
    }
}

/// Prompt/confirm dialog open over the Files list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FilesPrompt {
    NewFile,
    NewFolder,
    Rename { old_path: String },
    ConfirmDelete { path: String, is_folder: bool },
}

struct FilesModal {
    window_id: u32,
    prompt: FilesPrompt,
    input: String,
}

/// Selection state for the Status/Privacy window.
struct StatusState {
    selected: usize,
}

/// Per-window app state for the desktop. State exists while the window is open.
struct Apps {
    terminal: Option<(u32, Terminal)>,
    files: Option<(u32, FilesState)>,
    files_modal: Option<FilesModal>,
    editor: Option<(u32, EditorApp)>,
    status: Option<(u32, StatusState)>,
}

impl Apps {
    fn new() -> Self {
        Self {
            terminal: None,
            files: None,
            files_modal: None,
            editor: None,
            status: None,
        }
    }

    /// True when the Edit app holds unsaved changes.
    fn editor_has_unsaved(&self) -> bool {
        self.editor
            .as_ref()
            .map(|(_, editor)| editor.buffer.is_modified())
            .unwrap_or(false)
    }

    /// Keeps app state matched to the open windows: creates fresh state for a
    /// newly opened window and drops state when its window closes.
    fn sync(&mut self, desktop: &Desktop) {
        let terminal_id = desktop
            .window_for_kind(WindowKind::Terminal)
            .map(|window| window.id);
        if self.terminal.as_ref().map(|(id, _)| *id) != terminal_id {
            self.terminal = terminal_id.map(|id| (id, Terminal::new()));
        }

        let files_id = desktop
            .window_for_kind(WindowKind::Files)
            .map(|window| window.id);
        if self.files.as_ref().map(|(id, _)| *id) != files_id {
            self.files = None;
            if let Some(id) = files_id {
                let state = FilesState::new_with(&KernelFs);
                if state.message().is_none() {
                    log_files_dir(&state);
                } else {
                    log_files_error(&state);
                }
                self.files = Some((id, state));
            }
        }

        let editor_id = desktop
            .window_for_kind(WindowKind::Edit)
            .map(|window| window.id);
        if self.editor.as_ref().map(|(id, _)| *id) != editor_id {
            if let Some((_, old)) = self.editor.take() {
                log_line(&format!("Editor: closed {}", old.path));
            }
            if let Some(id) = editor_id {
                log_line("Editor: new file /untitled.txt");
                self.editor = Some((id, EditorApp::new_untitled()));
            }
        }

        let status_id = desktop
            .window_for_kind(WindowKind::Status)
            .map(|window| window.id);
        if self.status.as_ref().map(|(id, _)| *id) != status_id {
            self.status = status_id.map(|id| (id, StatusState { selected: 0 }));
        }
        if let Some(modal) = self.files_modal.as_ref() {
            if self.files.as_ref().map(|(id, _)| *id) != Some(modal.window_id) {
                self.files_modal = None;
            }
        }
    }
}

/// Enters the desktop and runs the event loop until `Esc` is pressed.
pub fn run() {
    let Some(raw) = console::raw_framebuffer() else {
        print_error("Desktop unavailable: no framebuffer.");
        return;
    };
    if raw.width <= 0 || raw.height <= 0 || raw.bytes_per_pixel < 3 || raw.len == 0 {
        print_error("Desktop unavailable: framebuffer is not a colour display.");
        return;
    }

    let width = raw.width;
    let height = raw.height;
    let bytes_per_pixel = raw.bytes_per_pixel;
    let format = raw.format;
    let stride = raw.stride;

    // SAFETY: the framebuffer belongs to the console for the whole kernel run,
    // and the GUI holds the screen until it returns to the shell. The console
    // does not draw while the desktop loop is running.
    let front_slice: &'static mut [u8] =
        unsafe { core::slice::from_raw_parts_mut(raw.ptr, raw.len) };
    let Some(mut front) = Surface::new(
        front_slice,
        width as usize,
        height as usize,
        stride,
        bytes_per_pixel,
        format,
    ) else {
        print_error("Desktop unavailable: framebuffer layout is invalid.");
        return;
    };

    serial::write_str("Desktop mode: Aegis 0.15 - Fifteenth Light (Esc returns to shell)\n");

    let mut desktop = Desktop::new(width, height);
    let mut apps = Apps::new();
    apps.sync(&desktop);

    // Back buffer when the heap allows it; otherwise draw directly.
    let back_stride = (width as usize).saturating_mul(bytes_per_pixel);
    let back_len = back_stride.saturating_mul(height as usize);
    let mut back: Vec<u8> = Vec::new();
    let has_back = back_len > 0 && back.try_reserve_exact(back_len).is_ok();
    if has_back {
        back.resize(back_len, 0);
    } else {
        back = Vec::new();
    }

    let mut overlay = CursorOverlay::new();
    let snapshot = mouse_driver::snapshot();
    let mut cursor_x = snapshot
        .map(|state| state.cursor_x)
        .unwrap_or(width / 2)
        .clamp(0, width - 1);
    let mut cursor_y = snapshot
        .map(|state| state.cursor_y)
        .unwrap_or(height / 2)
        .clamp(0, height - 1);
    // Button edges are latched by the mouse driver, so a quick click that
    // arrives between two loop passes is still handled.
    let mut seen_presses = snapshot.map(|state| state.left_presses).unwrap_or(0);
    let mut seen_releases = snapshot.map(|state| state.left_releases).unwrap_or(0);

    let ticks = interrupts::ticks();
    let mut last_bucket = ticks / CLOCK_REDRAW_TICKS;
    render_frame(
        &mut front,
        &mut back,
        has_back,
        back_stride,
        bytes_per_pixel,
        format,
        &desktop,
        &apps,
        &mut overlay,
        ticks,
        (cursor_x, cursor_y),
    );

    loop {
        // 1. Keyboard input goes to the focused window. Esc cancels the editor
        // discard prompt when it is open; otherwise it leaves the desktop.
        let mut exit = false;
        let mut app_dirty: Option<u32> = None;
        while let Some(key) = interrupts::pop_key() {
            if key == KEY_ESCAPE {
                if let Some((eid, editor)) = apps.editor.as_mut() {
                    if editor.discard_prompt {
                        editor.discard_prompt = false;
                        let id = *eid;
                        log_line("Editor: discard cancelled");
                        app_dirty = Some(id);
                        continue;
                    }
                    if editor.prompt != EditorPrompt::None {
                        editor.prompt = EditorPrompt::None;
                        editor.status = String::from("Cancelled.");
                        editor.status_error = false;
                        let id = *eid;
                        log_line("Editor: prompt cancelled");
                        app_dirty = Some(id);
                        continue;
                    }
                }
                if let Some(modal) = apps.files_modal.take() {
                    let id = modal.window_id;
                    log_line("Files: prompt cancelled");
                    app_dirty = Some(id);
                    continue;
                }
                exit = true;
                break;
            }
            let Some(kind) = desktop.focused_kind() else {
                continue;
            };
            match kind {
                WindowKind::Terminal => {
                    let Some(id) = desktop.active_id() else {
                        continue;
                    };
                    let Some(window) = desktop.window(id).copied() else {
                        continue;
                    };
                    if let Some((tid, terminal)) = apps.terminal.as_mut() {
                        if *tid == id && handle_terminal_key(terminal, &window, key) {
                            app_dirty = Some(id);
                        }
                    }
                }
                WindowKind::Files => {
                    let Some(id) = desktop.active_id() else {
                        continue;
                    };
                    let Some(window) = desktop.window(id).copied() else {
                        continue;
                    };
                    if handle_files_app_key(&mut apps, id, &window, key) {
                        app_dirty = Some(id);
                    }
                }
                WindowKind::Status => {
                    if let Some((sid, state)) = apps.status.as_mut() {
                        let total = 9i32;
                        match key {
                            KEY_DOWN | KEY_TAB => {
                                let next = (state.selected as i32 + 1).min(total - 1) as usize;
                                if next != state.selected {
                                    state.selected = next;
                                    app_dirty = Some(*sid);
                                }
                            }
                            KEY_UP => {
                                let prev = (state.selected as i32 - 1).max(0) as usize;
                                if prev != state.selected {
                                    state.selected = prev;
                                    app_dirty = Some(*sid);
                                }
                            }
                            KEY_HOME => {
                                if state.selected != 0 {
                                    state.selected = 0;
                                    app_dirty = Some(*sid);
                                }
                            }
                            KEY_END => {
                                let last = (total - 1) as usize;
                                if state.selected != last {
                                    state.selected = last;
                                    app_dirty = Some(*sid);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                WindowKind::Edit => {
                    let Some(id) = desktop.active_id() else {
                        continue;
                    };
                    let Some(window) = desktop.window(id).copied() else {
                        continue;
                    };
                    if let Some((eid, editor)) = apps.editor.as_mut() {
                        if *eid != id || editor.discard_prompt {
                            continue;
                        }
                        let dirty = match key {
                            KEY_CTRL_S => save_editor(editor),
                            KEY_CTRL_F => open_editor_prompt(editor, EditorPrompt::Find),
                            KEY_CTRL_G => open_editor_prompt(editor, EditorPrompt::GotoLine),
                            KEY_CTRL_SHIFT_S => open_editor_prompt(editor, EditorPrompt::SaveAs),
                            _ => handle_editor_key(editor, &window, key),
                        };
                        if dirty {
                            app_dirty = Some(id);
                        }
                    }
                }
                _ => {}
            }
        }
        if exit {
            break;
        }

        // 2. Mouse snapshot, including latched press and release edges.
        let snapshot = mouse_driver::snapshot();
        let (cx, cy, left, presses, releases, press_pos, release_pos) = match snapshot {
            Some(state) => (
                state.cursor_x.clamp(0, width - 1),
                state.cursor_y.clamp(0, height - 1),
                state.buttons.left,
                state.left_presses,
                state.left_releases,
                (
                    state.press_x.clamp(0, width - 1),
                    state.press_y.clamp(0, height - 1),
                ),
                (
                    state.release_x.clamp(0, width - 1),
                    state.release_y.clamp(0, height - 1),
                ),
            ),
            None => (
                cursor_x,
                cursor_y,
                false,
                seen_presses,
                seen_releases,
                (cursor_x, cursor_y),
                (cursor_x, cursor_y),
            ),
        };

        let mut scene_dirty = false;
        if presses != seen_presses {
            seen_presses = presses;
            let (px, py) = press_pos;
            let mut click_consumed = false;

            // An open discard prompt takes every click: Discard closes the
            // editor, any other click cancels the prompt and is consumed.
            if let Some((eid, editor)) = apps.editor.as_ref() {
                if editor.discard_prompt {
                    let id = *eid;
                    let discard = desktop
                        .window(id)
                        .map(|window| editor_discard_rect(window).contains(px, py))
                        .unwrap_or(false);
                    if discard {
                        let path = editor.path.clone();
                        if let Some((_, editor)) = apps.editor.as_mut() {
                            editor.discard_prompt = false;
                        }
                        log_line(&format!("Editor: discarded {}", path));
                        desktop.close(id);
                        apps.sync(&desktop);
                        scene_dirty = true;
                    } else {
                        if let Some((_, editor)) = apps.editor.as_mut() {
                            editor.discard_prompt = false;
                        }
                        log_line("Editor: discard cancelled");
                        app_dirty = Some(id);
                    }
                    click_consumed = true;
                }
            }

            // A Files prompt (New/Rename/Delete confirm) takes every click:
            // Confirm applies, any other click cancels the prompt.
            if !click_consumed {
                if let Some(modal) = apps.files_modal.as_ref() {
                    let wid = modal.window_id;
                    if let Some(window) = desktop.window(wid).copied() {
                        files_modal_click(&mut apps, &window, px, py);
                        app_dirty = Some(wid);
                        click_consumed = true;
                    }
                }
            }

            if !click_consumed {
                let aux_status = top_bar_aux_status_click(desktop.screen_width(), px, py);
                let top_button = desktop
                    .app_button_at(px, py)
                    .or(if aux_status { Some(WindowKind::Status) } else { None });
                let existed =
                    top_button.and_then(|kind| desktop.window_for_kind(kind).map(|w| w.id));
                let hit = desktop.hit_test(px, py);

                // Closing an editor with unsaved changes asks first.
                let mut close_blocked = false;
                if top_button.is_none() {
                    if let Some(WindowHit::Close(id)) = hit {
                        if let Some((eid, editor)) = apps.editor.as_mut() {
                            if *eid == id && editor.buffer.is_modified() {
                                editor.discard_prompt = true;
                                log_line("Editor: unsaved changes prompt");
                                app_dirty = Some(id);
                                close_blocked = true;
                            }
                        }
                    }
                }

                if !close_blocked {
                    let changed = if aux_status {
                        desktop.open_or_focus(WindowKind::Status);
                        true
                    } else {
                        desktop.pointer_down(px, py)
                    };
                    scene_dirty |= changed;

                    if let Some(kind) = top_button {
                        if changed {
                            if let Some(window) = desktop.window_for_kind(kind) {
                                if existed == Some(window.id) {
                                    log_line(&format!(
                                        "Desktop: focused {} (window {})",
                                        kind.name(),
                                        window.id
                                    ));
                                } else {
                                    log_line(&format!(
                                        "Desktop: opened {} (window {})",
                                        kind.name(),
                                        window.id
                                    ));
                                }
                            }
                        }
                    }
                    apps.sync(&desktop);

                    // Files, Status, Edit prompts and Status sync handle
                    // clicks inside their body after focus is updated.
                    if top_button.is_none() {
                        if let Some(WindowHit::Body(id)) = hit {
                            if let Some(window) = desktop.window(id).copied() {
                                match window.kind {
                                    WindowKind::Files => {
                                        if apps.files.as_ref().is_some_and(|(fid, files)| {
                                            *fid == id
                                                && files.is_viewing()
                                                && files_edit_rect(&window).contains(px, py)
                                        }) {
                                            let path = apps
                                                .files
                                                .as_ref()
                                                .and_then(|(_, files)| {
                                                    files.view().map(|v| v.path.clone())
                                                })
                                                .unwrap_or_default();
                                            if open_editor_for_file(&mut desktop, &mut apps, &path) {
                                                scene_dirty = true;
                                            }
                                        } else if let Some(act) =
                                            files_toolbar_hit(&window, px, py)
                                        {
                                            handle_files_action(&mut apps, id, &window, act);
                                            app_dirty = Some(id);
                                        } else {
                                            let mut handled = false;
                                            if let Some((fid, files)) = apps.files.as_mut() {
                                                if *fid == id {
                                                    handled = files_click(files, &window, px, py);
                                                }
                                            }
                                            if handled {
                                                app_dirty = Some(id);
                                            }
                                        }
                                    }
                                    WindowKind::Status => {
                                        if status_sync_rect(&window).contains(px, py) {
                                            desktop_sync(&mut apps);
                                            app_dirty = Some(id);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }
        if desktop.is_dragging() {
            // Follow the pointer while held; on release use the release point.
            let (mx, my) = if left { (cx, cy) } else { release_pos };
            scene_dirty |= desktop.pointer_move(mx, my);
        }
        if releases != seen_releases {
            seen_releases = releases;
            desktop.pointer_up();
        }
        apps.sync(&desktop);

        // 3. Live clock tick and automatic Files refresh when the filesystem
        // changed from the Terminal, Editor or another app.
        let ticks = interrupts::ticks();
        let bucket = ticks / CLOCK_REDRAW_TICKS;
        let clock_dirty = bucket != last_bucket;
        if clock_dirty {
            last_bucket = bucket;
        }
        if apps.files_modal.is_none() {
            if let Some((fid, files)) = apps.files.as_mut() {
                if files.auto_refresh(&KernelFs) {
                    let id = *fid;
                    log_line(&format!(
                        "Files: auto-refresh {} ({} entries)",
                        files.cwd(),
                        files.items().len()
                    ));
                    scene_dirty = true;
                    app_dirty = None;
                    let _ = id;
                }
            }
        }

        // 4. Redraw what changed.
        if scene_dirty {
            render_frame(
                &mut front,
                &mut back,
                has_back,
                back_stride,
                bytes_per_pixel,
                format,
                &desktop,
                &apps,
                &mut overlay,
                ticks,
                (cx, cy),
            );
        } else if app_dirty.is_some() || clock_dirty {
            patch_frame(
                &mut front,
                &mut back,
                has_back,
                back_stride,
                bytes_per_pixel,
                format,
                &desktop,
                &apps,
                &mut overlay,
                ticks,
                (cx, cy),
                app_dirty,
                clock_dirty,
            );
        } else if cx != cursor_x || cy != cursor_y {
            // Only the pointer moved: restore the old arrow area and draw the
            // arrow at the new position without repainting the scene.
            overlay.draw(&mut front, cx, cy, &ARROW_SPRITE);
        }
        cursor_x = cx;
        cursor_y = cy;

        // Halt until the next PIT interrupt (100 Hz). The timer interrupt also
        // runs the scheduler, so the ticker and counter tasks keep running.
        interrupts::wait_ticks(1);
    }

    overlay.restore(&mut front);
    drop(front);
    drop(overlay);
    drop(back);
    drop(apps);
    drop(desktop);

    serial::write_str("Desktop closed. Returning to shell.\n");
    console::redraw();
}

// ---------------------------------------------------------------------------
// Terminal app input and commands
// ---------------------------------------------------------------------------

fn run_terminal_command(terminal: &mut Terminal, line: String) {
    log_line(&format!("Terminal> {}", line));
    if let Some(message) = terminal::refuse_command(&line) {
        log_line(&format!("Terminal refused> {}", line));
        let mut output = String::from(message);
        output.push('\n');
        terminal.append_output(&output);
        return;
    }
    // Reuse the shell command handling, but capture its output instead of
    // drawing on the text console.
    console::begin_capture();
    crate::execute_line(&line);
    let output = console::end_capture();
    for output_line in output.lines() {
        log_line(&format!("Terminal out> {}", output_line));
    }
    terminal.append_output(&output);
}

fn terminal_grid(window: &Window) -> (usize, usize, i32, i32) {
    let body = window.body_rect();
    let cell_w = kernel::gfx::char_width().max(1);
    let cols = (((body.w - 2 * TERM_PAD) / cell_w).max(1)) as usize;
    let rows = (((body.h - 2 * TERM_PAD) / TERM_CELL_H).max(1)) as usize;
    (cols, rows, body.x + TERM_PAD, body.y + TERM_PAD)
}

fn handle_terminal_key(terminal: &mut Terminal, window: &Window, key: u8) -> bool {
    let (cols, rows, _, _) = terminal_grid(window);
    match key {
        KEY_ENTER => {
            let line = terminal.submit();
            run_terminal_command(terminal, line);
            true
        }
        KEY_BACKSPACE => terminal.backspace(),
        0x20..=0x7e => {
            terminal.push_char(key as char);
            true
        }
        KEY_UP => terminal.scroll_up(cols, rows),
        KEY_DOWN => terminal.scroll_down(cols, rows),
        KEY_PAGEUP => terminal.scroll_page_up(cols, rows),
        KEY_PAGEDOWN => terminal.scroll_page_down(cols, rows),
        _ => false,
    }
}

fn draw_terminal_body(surface: &mut Surface, terminal: &Terminal, window: &Window) {
    let body = window.body_rect();
    if body.w <= 4 || body.h <= 4 {
        return;
    }
    let (cols, rows, origin_x, origin_y) = terminal_grid(window);
    let cell_w = kernel::gfx::char_width().max(1);
    let clip = Rect::new(
        origin_x,
        origin_y,
        cols as i32 * cell_w,
        rows as i32 * TERM_CELL_H,
    )
    .intersect(body);
    if clip.is_empty() {
        return;
    }

    let visible = terminal.visible_rows(cols, rows);
    let cursor = terminal.cursor_position(cols, rows);
    let prompt = terminal.prompt();
    for (row_index, text) in visible.iter().enumerate() {
        let y = origin_y + row_index as i32 * TERM_CELL_H;
        if y + 16 <= clip.y || y >= clip.bottom() {
            continue;
        }
        let is_input_row = cursor.map(|(row, _)| row == row_index).unwrap_or(false);
        if is_input_row && !prompt.is_empty() && text.starts_with(prompt) {
            let split = prompt.len().min(text.len());
            if text.is_char_boundary(split) {
                surface.draw_text_clipped(origin_x, y, &text[..split], ACCENT, 1, clip);
                let prompt_w = Surface::text_width(&text[..split], 1);
                surface.draw_text_clipped(origin_x + prompt_w, y, &text[split..], TEXT, 1, clip);
                continue;
            }
        }
        surface.draw_text_clipped(origin_x, y, text, TEXT, 1, clip);
    }

    if let Some((row, col)) = cursor {
        let x = origin_x + col as i32 * cell_w;
        let y = origin_y + row as i32 * TERM_CELL_H + 17;
        let cursor_rect = Rect::new(x, y, cell_w - 1, 2).intersect(clip);
        if !cursor_rect.is_empty() {
            surface.fill_rect(cursor_rect, ACCENT);
        }
    }
}

// ---------------------------------------------------------------------------
// Files app input and drawing
// ---------------------------------------------------------------------------

fn files_columns(window: &Window) -> usize {
    let body = window.body_rect();
    let cell_w = kernel::gfx::char_width().max(1);
    ((((body.w - 48).max(cell_w)) / cell_w).max(1)) as usize
}

fn files_back_rect(window: &Window) -> Rect {
    let body = window.body_rect();
    Rect::new(
        body.right() - FILES_BACK_W - 20,
        body.y + 8,
        FILES_BACK_W,
        FILES_BACK_H,
    )
}

/// The Edit action button in the Files viewer header, left of Back.
fn files_edit_rect(window: &Window) -> Rect {
    let back = files_back_rect(window);
    Rect::new(
        back.x - FILES_BUTTON_GAP - FILES_BACK_W,
        back.y,
        FILES_BACK_W,
        FILES_BACK_H,
    )
}

fn files_base_y(window: &Window) -> i32 {
    window.body_rect().y + FILES_CONTENT_OFFSET
}

fn files_list_y(window: &Window, files: &FilesState) -> i32 {
    let extra = if files.message().is_some() && !files.is_viewing() {
        22
    } else {
        0
    };
    files_base_y(window) + extra
}

const FILES_TOOLBAR_H: i32 = 30;

/// Bottom action toolbar buttons: Refresh, New File, New Folder, Rename, Delete.
fn files_toolbar_buttons(window: &Window) -> [(Rect, &'static str); 5] {
    let body = window.body_rect();
    let labels = ["Refresh", "New File", "New Folder", "Rename", "Delete"];
    let widths = [68, 70, 86, 66, 62];
    let gap = 6;
    let total: i32 = widths.iter().sum::<i32>() + gap * 4;
    let mut x = body.x + ((body.w - total).max(0)) / 2;
    let y = body.bottom() - FILES_TOOLBAR_H + 2;
    let mut out = [(Rect::new(0, 0, 0, 0), ""); 5];
    for index in 0..5 {
        out[index] = (Rect::new(x, y, widths[index], 24), labels[index]);
        x += widths[index] + gap;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilesAction {
    Refresh,
    NewFile,
    NewFolder,
    Rename,
    Delete,
}

fn files_toolbar_hit(window: &Window, px: i32, py: i32) -> Option<FilesAction> {
    let buttons = files_toolbar_buttons(window);
    let actions = [
        FilesAction::Refresh,
        FilesAction::NewFile,
        FilesAction::NewFolder,
        FilesAction::Rename,
        FilesAction::Delete,
    ];
    for (index, (rect, _)) in buttons.iter().enumerate() {
        if rect.contains(px, py) {
            return Some(actions[index]);
        }
    }
    None
}

fn files_visible_list_rows(window: &Window, files: &FilesState) -> usize {
    let body = window.body_rect();
    let start = files_list_y(window, files);
    let available = body.bottom() - FILES_TOOLBAR_H - 4 - start;
    if available < FILES_ROW_H {
        return 0;
    }
    (available / FILES_ROW_H) as usize
}

fn viewer_notice_lines(window: &Window, files: &FilesState) -> Vec<String> {
    let Some(view) = files.view() else {
        return Vec::new();
    };
    let Some(notice) = view.notice.as_ref() else {
        return Vec::new();
    };
    let cols = files_columns(window);
    terminal::wrap_text(notice, cols).into_iter().take(2).collect()
}

fn viewer_text_start(window: &Window, files: &FilesState) -> i32 {
    let base = files_base_y(window);
    let notice = viewer_notice_lines(window, files);
    if notice.is_empty() {
        base
    } else {
        base + notice.len() as i32 * FILES_VIEW_LINE_H + 4
    }
}

fn viewer_visible_rows(window: &Window, files: &FilesState) -> usize {
    let body = window.body_rect();
    let start = viewer_text_start(window, files);
    let available = (body.bottom() - 10 - start).max(0);
    (available / FILES_VIEW_LINE_H) as usize
}

fn viewer_max_scroll(window: &Window, files: &FilesState) -> usize {
    let Some(view) = files.view() else {
        return 0;
    };
    let cols = files_columns(window);
    let mut total = 0usize;
    for line in &view.lines {
        total += terminal::wrap_text(line, cols).len();
    }
    total.saturating_sub(viewer_visible_rows(window, files))
}

fn list_max_scroll(window: &Window, files: &FilesState) -> usize {
    files
        .items()
        .len()
        .saturating_sub(files_visible_list_rows(window, files))
}

/// Keyboard handling for the Files window, including open prompts. Tab and
/// arrow keys move the selection; Enter activates it; Page keys scroll.
fn handle_files_app_key(apps: &mut Apps, id: u32, window: &Window, key: u8) -> bool {
    if let Some(modal) = apps.files_modal.as_mut() {
        if modal.window_id != id {
            return false;
        }
        match &modal.prompt {
            FilesPrompt::ConfirmDelete { .. } => {
                if key == KEY_ENTER {
                    let prompt = modal.prompt.clone();
                    apps.files_modal = None;
                    if let FilesPrompt::ConfirmDelete { path, is_folder } = prompt {
                        if let Some((_, files)) = apps.files.as_mut() {
                            let ok = files.delete_item(&KernelFs, &path, is_folder);
                            let msg = String::from(files.message().unwrap_or(""));
                            if ok {
                                log_line(&format!("Files: deleted {} ({})", path, msg));
                            } else {
                                log_line(&format!("Files: error {}", msg));
                            }
                        }
                    }
                    return true;
                }
                false
            }
            _ => match key {
                KEY_ENTER => {
                    let prompt = modal.prompt.clone();
                    let input = String::from(modal.input.trim());
                    apps.files_modal = None;
                    if let Some((_, files)) = apps.files.as_mut() {
                        let ok = match prompt {
                            FilesPrompt::NewFile => files.create_file(&KernelFs, &input),
                            FilesPrompt::NewFolder => files.create_folder(&KernelFs, &input),
                            FilesPrompt::Rename { old_path } => {
                                files.rename_item(&KernelFs, &old_path, &input)
                            }
                            FilesPrompt::ConfirmDelete { .. } => false,
                        };
                        let msg = String::from(files.message().unwrap_or(""));
                        if ok {
                            log_line(&format!("Files: {}", msg));
                        } else {
                            log_line(&format!("Files: error {}", msg));
                        }
                    }
                    true
                }
                KEY_BACKSPACE => modal.input.pop().is_some(),
                0x20..=0x7e => {
                    if modal.input.len() < 120 {
                        modal.input.push(key as char);
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
        }
    } else {
        let Some((fid, files)) = apps.files.as_mut() else {
            return false;
        };
        if *fid != id {
            return false;
        }
        if files.is_viewing() {
            let max = viewer_max_scroll(window, files);
            let page = viewer_visible_rows(window, files).max(1) as i32;
            match key {
                KEY_UP => files.scroll_view(-1, max),
                KEY_DOWN => files.scroll_view(1, max),
                KEY_TAB => files.scroll_view(page, max),
                KEY_PAGEUP => files.scroll_view(-page, max),
                KEY_PAGEDOWN => files.scroll_view(page, max),
                _ => false,
            }
        } else {
            let visible = files_visible_list_rows(window, files);
            let page = visible.max(1) as i32;
            let max = list_max_scroll(window, files);
            match key {
                KEY_UP => files.move_selection(-1, visible),
                KEY_DOWN => files.move_selection(1, visible),
                KEY_TAB => files.move_selection(1, visible),
                KEY_HOME => files.move_selection(-(files.items().len() as i32), visible),
                KEY_END => files.move_selection(files.items().len() as i32, visible),
                KEY_PAGEUP => files.scroll_list(-page, max),
                KEY_PAGEDOWN => files.scroll_list(page, max),
                KEY_ENTER => {
                    let index = files.selected();
                    let ok = files.activate(&KernelFs, index);
                    if files.is_viewing() {
                        let path = files.view().map(|v| v.path.clone()).unwrap_or_default();
                        let bytes = files.view().map(|v| v.total_bytes).unwrap_or(0);
                        log_line(&format!("Files: open file {} ({} bytes)", path, bytes));
                    } else {
                        log_files_dir(files);
                    }
                    ok || true
                }
                _ => false,
            }
        }
    }
}

/// Applies a Files toolbar button action.
fn handle_files_action(apps: &mut Apps, id: u32, window: &Window, action: FilesAction) {
    let _ = window;
    let Some((fid, files)) = apps.files.as_mut() else {
        return;
    };
    if *fid != id {
        return;
    }
    match action {
        FilesAction::Refresh => {
            files.refresh(&KernelFs);
            if files.message().is_none() {
                log_files_dir(files);
            } else {
                log_files_error(files);
            }
        }
        FilesAction::NewFile => {
            apps.files_modal = Some(FilesModal {
                window_id: id,
                prompt: FilesPrompt::NewFile,
                input: String::new(),
            });
            log_line("Files: prompt new file");
        }
        FilesAction::NewFolder => {
            apps.files_modal = Some(FilesModal {
                window_id: id,
                prompt: FilesPrompt::NewFolder,
                input: String::new(),
            });
            log_line("Files: prompt new folder");
        }
        FilesAction::Rename => {
            let index = files.list_scroll() + files.selected();
            let Some(item) = files.items().get(index).cloned() else {
                files.set_message(String::from("Select a file or folder to rename."));
                log_files_error(files);
                return;
            };
            if item.kind == ListItemKind::Parent {
                files.set_message(String::from("Cannot rename .."));
                log_files_error(files);
                return;
            }
            apps.files_modal = Some(FilesModal {
                window_id: id,
                prompt: FilesPrompt::Rename { old_path: item.path },
                input: item.name,
            });
            log_line("Files: prompt rename");
        }
        FilesAction::Delete => {
            let index = files.list_scroll() + files.selected();
            let Some(item) = files.items().get(index).cloned() else {
                files.set_message(String::from("Select a file or folder to delete."));
                log_files_error(files);
                return;
            };
            if item.kind == ListItemKind::Parent {
                files.set_message(String::from("Cannot delete .."));
                log_files_error(files);
                return;
            }
            let is_folder = item.is_folder();
            apps.files_modal = Some(FilesModal {
                window_id: id,
                prompt: FilesPrompt::ConfirmDelete {
                    path: item.path,
                    is_folder,
                },
                input: String::new(),
            });
            log_line("Files: confirm delete");
        }
    }
}

fn files_modal_rect(window: &Window) -> Rect {
    let body = window.body_rect();
    let w = 360.min((body.w - 24).max(1));
    let h = 116.min((body.h - 24).max(1));
    Rect::new(
        body.x + (body.w - w) / 2,
        body.y + ((body.h - h) / 2).max(8),
        w,
        h,
    )
}

fn files_modal_confirm_rect(window: &Window) -> Rect {
    let panel = files_modal_rect(window);
    Rect::new(panel.x + panel.w - 104, panel.y + panel.h - 38, 88, 26)
}

/// Click inside an open Files prompt: Confirm applies, any other click cancels.
fn files_modal_click(apps: &mut Apps, window: &Window, px: i32, py: i32) {
    if files_modal_confirm_rect(window).contains(px, py) {
        let _ = handle_files_app_key(apps, window.id, window, KEY_ENTER);
        return;
    }
    apps.files_modal = None;
    log_line("Files: prompt cancelled");
}

/// Handles a left click inside a Files window. Returns true when the app
/// state changed and the window content must be repainted.
fn files_click(files: &mut FilesState, window: &Window, px: i32, py: i32) -> bool {
    let body = window.body_rect();
    if !body.contains(px, py) {
        return false;
    }
    if files.is_viewing() {
        if files_back_rect(window).contains(px, py) {
            return files.close_view();
        }
        return false;
    }
    let start_y = files_list_y(window, files);
    if py < start_y {
        return false;
    }
    let row = ((py - start_y) / FILES_ROW_H) as usize;
    if row >= files_visible_list_rows(window, files) {
        return false;
    }
    let index = files.list_scroll() + row;
    if index >= files.items().len() {
        return false;
    }
    let item = files.items()[index].clone();
    files.select_index(index);
    match item.kind {
        ListItemKind::Parent => {
            let ok = files.go_up(&KernelFs);
            if ok {
                log_files_dir(files);
            } else {
                log_files_error(files);
            }
        }
        ListItemKind::Folder => {
            let ok = files.open_dir(&KernelFs, &item.path);
            if ok {
                log_files_dir(files);
            } else {
                log_files_error(files);
            }
        }
        ListItemKind::File => {
            let ok = files.open_file(&KernelFs, &item.path);
            if ok {
                let bytes = files.view().map(|view| view.total_bytes).unwrap_or(0);
                log_line(&format!(
                    "Files: open file {} ({} bytes)",
                    item.path, bytes
                ));
            } else {
                log_files_error(files);
            }
        }
    }
    // Repaint even when an error message is the only change.
    true
}

fn draw_files_body(surface: &mut Surface, files: &FilesState, window: &Window) {
    let body = window.body_rect();
    if body.w < 100 || body.h < 80 {
        return;
    }
    let clip = Rect::new(body.x + 1, body.y + 1, body.w - 2, body.h - 2);
    let cell_w = kernel::gfx::char_width().max(1);
    let pad = 24;
    let text_x = body.x + pad;
    let cols = files_columns(window);

    // Header: current folder or current file.
    let header = if let Some(view) = files.view() {
        format!("File: {}", view.path)
    } else {
        format!("Path: {}", files.cwd())
    };
    surface.draw_text_clipped(text_x, body.y + FILES_PATH_OFFSET, &header, TEXT, 1, clip);

    if files.is_viewing() {
        let edit = files_edit_rect(window);
        surface.fill_rect(edit, BUTTON_BG);
        surface.stroke_rect(edit, BORDER);
        let edit_label = "Edit";
        let edit_w = Surface::text_width(edit_label, 1);
        surface.draw_text_clipped(
            edit.x + (edit.w - edit_w).max(0) / 2,
            edit.y + (edit.h - 16).max(0) / 2,
            edit_label,
            TEXT,
            1,
            clip,
        );
        let back = files_back_rect(window);
        surface.fill_rect(back, BUTTON_BG);
        surface.stroke_rect(back, BORDER);
        let label = "Back";
        let label_w = Surface::text_width(label, 1);
        surface.draw_text_clipped(
            back.x + (back.w - label_w).max(0) / 2,
            back.y + (back.h - 16).max(0) / 2,
            label,
            TEXT,
            1,
            clip,
        );
    }

    // Filesystem stats: files, bytes used and free nodes.
    let summary = match files.summary() {
        Some(stats) => {
            let free_nodes = stats.max_nodes.saturating_sub(stats.nodes);
            format!(
                "Files: {}  Used: {} B  Free: {}/{} nodes",
                stats.files, stats.bytes, free_nodes, stats.max_nodes
            )
        }
        None => String::from("Filesystem stats unavailable"),
    };
    surface.draw_text_clipped(
        text_x,
        body.y + FILES_SUMMARY_OFFSET,
        &summary,
        DIM,
        1,
        clip,
    );
    surface.fill_rect(
        Rect::new(
            body.x + 20,
            body.y + FILES_SEPARATOR_OFFSET,
            (body.w - 40).max(0),
            1,
        )
        .intersect(clip),
        BORDER,
    );

    // Error message (if any) at the top of the content area.
    if let Some(message) = files.message() {
        let wrapped = terminal::wrap_text(message, cols);
        let mut y = files_base_y(window);
        for line in wrapped.iter().take(2) {
            surface.draw_text_clipped(text_x, y, line, ERROR_TEXT, 1, clip);
            y += FILES_VIEW_LINE_H;
        }
    }

    if let Some(view) = files.view() {
        // Viewer pane: notice lines, then wrapped file text from view.scroll.
        let base = files_base_y(window);
        let notice = viewer_notice_lines(window, files);
        let mut y = base;
        for line in &notice {
            surface.draw_text_clipped(text_x, y, line, DIM, 1, clip);
            y += FILES_VIEW_LINE_H;
        }
        let text_start = viewer_text_start(window, files);
        let visible_rows = viewer_visible_rows(window, files);
        let mut visual: Vec<String> = Vec::new();
        for line in &view.lines {
            visual.extend(terminal::wrap_text(line, cols));
        }
        for (row, line) in visual
            .iter()
            .skip(view.scroll)
            .take(visible_rows)
            .enumerate()
        {
            let ly = text_start + row as i32 * FILES_VIEW_LINE_H;
            surface.draw_text_clipped(text_x, ly, line, TEXT, 1, clip);
        }
        return;
    }

    // Folder listing: folders first, then files with sizes.
    let start_y = files_list_y(window, files);
    let visible_rows = files_visible_list_rows(window, files);
    let items = files.items();
    let scroll = files.list_scroll();
    let selected = files.selected();
    for row in 0..visible_rows {
        let index = scroll + row;
        if index >= items.len() {
            break;
        }
        let item = &items[index];
        let row_y = start_y + row as i32 * FILES_ROW_H + 3;
        if index == selected {
            surface.fill_rect(
                Rect::new(body.x + 16, start_y + row as i32 * FILES_ROW_H, body.w - 32, FILES_ROW_H)
                    .intersect(clip),
                BUTTON_ACTIVE_BG,
            );
        }
        match item.kind {
            ListItemKind::Parent => {
                surface.draw_text_clipped(text_x, row_y, "..", ACCENT, 1, clip);
            }
            ListItemKind::Folder => {
                let label = format!("{}/", item.name);
                surface.draw_text_clipped(text_x, row_y, &label, TEXT, 1, clip);
            }
            ListItemKind::File => {
                surface.draw_text_clipped(text_x, row_y, &item.name, TEXT, 1, clip);
                let size = format!("{} B", item.size);
                let size_w = Surface::text_width(&size, 1);
                let size_x = body.right() - 24 - size_w;
                if size_x > text_x + cell_w * 2 {
                    surface.draw_text_clipped(size_x, row_y, &size, DIM, 1, clip);
                }
            }
        }
    }

    // Bottom action toolbar.
    for (rect, label) in files_toolbar_buttons(window) {
        let hover = rect;
        surface.fill_rect(hover, BUTTON_BG);
        surface.stroke_rect(hover, BORDER);
        let label_w = Surface::text_width(label, 1);
        surface.draw_text_clipped(
            rect.x + (rect.w - label_w).max(0) / 2,
            rect.y + (rect.h - 16).max(0) / 2,
            label,
            TEXT,
            1,
            clip,
        );
    }
    surface.draw_text_clipped(
        text_x,
        body.bottom() - FILES_TOOLBAR_H - 18,
        "Tab/Arrows select  Enter open",
        DIM,
        1,
        clip,
    );
}

/// Draws an open Files prompt modal over the window body.
fn draw_files_modal(surface: &mut Surface, modal: &FilesModal, window: &Window) {
    let panel = files_modal_rect(window);
    surface.fill_rect(panel, TITLE_BG);
    surface.stroke_rect(panel, ACCENT);
    let (title, detail): (String, String) = match &modal.prompt {
        FilesPrompt::NewFile => (String::from("New file name:"), modal.input.clone()),
        FilesPrompt::NewFolder => (String::from("New folder name:"), modal.input.clone()),
        FilesPrompt::Rename { old_path } => (
            format!("Rename {} to:", old_path),
            modal.input.clone(),
        ),
        FilesPrompt::ConfirmDelete { path, .. } => (
            String::from("Delete this item?"),
            format!("{}   (Enter confirms, Esc cancels)", path),
        ),
    };
    surface.draw_text_clipped(panel.x + 16, panel.y + 14, &title, TEXT, 1, panel);
    surface.draw_text_clipped(panel.x + 16, panel.y + 40, &detail, ACCENT, 1, panel);
    if !matches!(modal.prompt, FilesPrompt::ConfirmDelete { .. }) {
        surface.fill_rect(
            Rect::new(panel.x + 16, panel.y + 62, panel.w - 32, 1),
            BORDER,
        );
        surface.draw_text_clipped(
            panel.x + 16,
            panel.y + 68,
            "Enter confirms, Esc cancels",
            DIM,
            1,
            panel,
        );
    }
    let confirm = files_modal_confirm_rect(window);
    surface.fill_rect(confirm, BUTTON_ACTIVE_BG);
    surface.stroke_rect(confirm, ACCENT);
    let label = "Confirm";
    let label_w = Surface::text_width(label, 1);
    surface.draw_text_clipped(
        confirm.x + (confirm.w - label_w).max(0) / 2,
        confirm.y + (confirm.h - 16).max(0) / 2,
        label,
        TEXT,
        1,
        confirm,
    );
}

// ---------------------------------------------------------------------------
// Editor app input, saving and drawing
// ---------------------------------------------------------------------------

fn editor_gutter_width() -> i32 {
    EDITOR_GUTTER_CHARS * kernel::gfx::char_width().max(1) + 12
}

fn editor_text_x(window: &Window) -> i32 {
    window.body_rect().x + editor_gutter_width() + 12
}

fn editor_text_top(window: &Window) -> i32 {
    window.body_rect().y
}

fn editor_text_bottom(window: &Window) -> i32 {
    (window.body_rect().bottom() - EDITOR_STATUS_H).max(window.body_rect().y)
}

fn editor_text_cols(window: &Window) -> usize {
    let body = window.body_rect();
    let cell_w = kernel::gfx::char_width().max(1);
    let available = (body.right() - 12 - editor_text_x(window)).max(cell_w);
    (available / cell_w).max(1) as usize
}

fn editor_visible_rows(window: &Window) -> usize {
    let available = (editor_text_bottom(window) - editor_text_top(window)).max(0);
    ((available / EDITOR_LINE_H).max(1)) as usize
}

/// Wraps every logical line into visual rows on the character grid and returns
/// `(logical_line, chunk_index, text)`, the cursor's visual row and its visual
/// column.
fn editor_wrap(buffer: &EditorBuffer, cols: usize) -> (Vec<(usize, usize, String)>, usize, usize) {
    let cols = cols.max(1);
    let lines = buffer.lines();
    let (cursor_row, cursor_col) = buffer.cursor();
    let mut rows: Vec<(usize, usize, String)> = Vec::new();
    let mut cursor_visual_row = 0usize;
    for (line_index, line) in lines.iter().enumerate() {
        if line_index == cursor_row {
            cursor_visual_row = rows.len() + cursor_col / cols;
        }
        for (chunk_index, chunk) in terminal::wrap_text(line, cols).into_iter().enumerate() {
            rows.push((line_index, chunk_index, chunk));
        }
    }
    let cursor_visual_col = cursor_col % cols;
    (rows, cursor_visual_row, cursor_visual_col)
}

/// Scrolls the editor so the cursor row stays inside the visible text area.
fn editor_ensure_visible(editor: &mut EditorApp, window: &Window) {
    let cols = editor_text_cols(window);
    let visible = editor_visible_rows(window);
    let (rows, cursor_visual_row, _) = editor_wrap(&editor.buffer, cols);
    let max_scroll = rows.len().saturating_sub(visible);
    if cursor_visual_row < editor.scroll_row {
        editor.scroll_row = cursor_visual_row;
    } else if cursor_visual_row >= editor.scroll_row + visible {
        editor.scroll_row = cursor_visual_row + 1 - visible;
    }
    editor.scroll_row = editor.scroll_row.min(max_scroll);
}

fn editor_limit_message(editor: &mut EditorApp) {
    editor.status = format!(
        "Not changed: file limit of {} bytes reached.",
        MAX_EDITOR_BYTES
    );
    editor.status_error = true;
    log_line("Editor: limit reached");
}

/// Opens a find/go-to-line/Save As prompt in the Edit window.
fn open_editor_prompt(editor: &mut EditorApp, prompt: EditorPrompt) -> bool {
    if editor.discard_prompt {
        return false;
    }
    editor.prompt = prompt;
    editor.prompt_input = match prompt {
        EditorPrompt::Find => editor.find_query.clone(),
        EditorPrompt::GotoLine => String::new(),
        EditorPrompt::SaveAs => editor.path.clone(),
        EditorPrompt::None => String::new(),
    };
    editor.status = match prompt {
        EditorPrompt::Find => String::from("Find (case-insensitive): type, Enter next, Esc cancel"),
        EditorPrompt::GotoLine => String::from("Go to line: type a line number, Enter, Esc cancel"),
        EditorPrompt::SaveAs => String::from("Save As: type a full path, Enter, Esc cancel"),
        EditorPrompt::None => editor.status.clone(),
    };
    editor.status_error = false;
    match prompt {
        EditorPrompt::Find => log_line("Editor: prompt find"),
        EditorPrompt::GotoLine => log_line("Editor: prompt goto line"),
        EditorPrompt::SaveAs => log_line("Editor: prompt save as"),
        EditorPrompt::None => {}
    }
    true
}

/// Handles one key while a find/goto/save-as prompt is open.
fn handle_editor_prompt_key(editor: &mut EditorApp, window: &Window, key: u8) -> bool {
    match key {
        KEY_ENTER => {
            let input = editor.prompt_input.clone();
            match editor.prompt {
                EditorPrompt::Find => {
                    if input.is_empty() {
                        editor.status = String::from("Find: type a search text.");
                        editor.status_error = true;
                        return true;
                    }
                    editor.find_query = input.clone();
                    let matches = editor.buffer.find_matches(&input);
                    let count = matches.len();
                    if count == 0 {
                        editor.status = format!("Find: 0 matches for '{}'", input);
                        editor.status_error = true;
                        log_line(&format!("Editor: find {} (0 matches)", input));
                    } else {
                        let (row, col) = editor.buffer.cursor();
                        let target = editor::next_match(&matches, row, col, true)
                            .unwrap_or(matches[0]);
                        let _ = editor.buffer.goto_line(target.0 + 1);
                        for _ in 0..target.1 {
                            editor.buffer.move_right();
                        }
                        editor.status = format!(
                            "Find: {} matches for '{}'. Enter next match, Esc close.",
                            count, input
                        );
                        editor.status_error = false;
                        log_line(&format!("Editor: find {} ({} matches)", input, count));
                        editor_ensure_visible(editor, window);
                    }
                }
                EditorPrompt::GotoLine => match input.trim().parse::<usize>() {
                    Ok(line) if editor.buffer.goto_line(line) => {
                        editor.status = format!("Moved to line {}", line);
                        editor.status_error = false;
                        editor.prompt = EditorPrompt::None;
                        log_line(&format!("Editor: goto line {}", line));
                        editor_ensure_visible(editor, window);
                    }
                    _ => {
                        editor.status = format!(
                            "Go to line: invalid line '{}' (1..{})",
                            input.trim(),
                            editor.buffer.lines().len()
                        );
                        editor.status_error = true;
                    }
                },
                EditorPrompt::SaveAs => {
                    let target = match editor::validate_save_as(&input) {
                        Ok(path) => path,
                        Err(error) => {
                            editor.status = format!("Save As failed: {}", error);
                            editor.status_error = true;
                            log_line(&format!("Editor: save failed {}: {}", input, error));
                            return true;
                        }
                    };
                    let text = editor.buffer.text();
                    if let Err(error) = editor::check_save(text.len(), false) {
                        editor.status = format!("Save As failed: {}", error);
                        editor.status_error = true;
                        log_line(&format!("Editor: save failed {}: {}", target, error));
                        return true;
                    }
                    match crate::kfs::write(&target, &text) {
                        Ok(()) => {
                            editor.path = target.clone();
                            editor.buffer.mark_saved();
                            editor.read_only = !crate::kfs::can_write(&target);
                            editor.status = format!("Saved {} bytes to {}", text.len(), target);
                            editor.status_error = false;
                            editor.prompt = EditorPrompt::None;
                            log_line(&format!(
                                "Editor: save as {} ({} bytes)",
                                target,
                                text.len()
                            ));
                        }
                        Err(error) => {
                            let message = format!("{}", error);
                            editor.status = format!("Save As failed {}: {}", target, message);
                            editor.status_error = true;
                            log_line(&format!(
                                "Editor: save failed {}: {}",
                                target, message
                            ));
                        }
                    }
                }
                EditorPrompt::None => {}
            }
            true
        }
        KEY_BACKSPACE => {
            editor.prompt_input.pop().is_some()
        }
        0x20..=0x7e => {
            if editor.prompt_input.len() < 160 {
                editor.prompt_input.push(key as char);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Handles one non-Esc, non-Ctrl+S key inside the Edit window. Returns true
/// when the window content changed.
fn handle_editor_key(editor: &mut EditorApp, window: &Window, key: u8) -> bool {
    if editor.discard_prompt {
        return false;
    }
    if editor.prompt != EditorPrompt::None {
        return handle_editor_prompt_key(editor, window, key);
    }
    let page = editor_visible_rows(window).max(1);
    let changed = match key {
        KEY_ENTER => {
            if !editor.buffer.insert_newline() {
                editor_limit_message(editor);
            }
            true
        }
        KEY_TAB => {
            if !editor.buffer.insert_tab() {
                editor_limit_message(editor);
            }
            true
        }
        KEY_BACKSPACE => editor.buffer.backspace(),
        KEY_DELETE => editor.buffer.delete(),
        KEY_LEFT => {
            editor.buffer.move_left();
            true
        }
        KEY_RIGHT => {
            editor.buffer.move_right();
            true
        }
        KEY_UP => {
            editor.buffer.move_up();
            true
        }
        KEY_DOWN => {
            editor.buffer.move_down();
            true
        }
        KEY_HOME => {
            editor.buffer.move_home();
            true
        }
        KEY_END => {
            editor.buffer.move_end();
            true
        }
        KEY_PAGEUP => {
            editor.buffer.move_page_up(page);
            true
        }
        KEY_PAGEDOWN => {
            editor.buffer.move_page_down(page);
            true
        }
        KEY_CTRL_Z => {
            if editor.buffer.undo() {
                editor.status = String::from("Undo");
                editor.status_error = false;
                true
            } else {
                false
            }
        }
        0x20..=0x7e => {
            if !editor.buffer.insert_char(key as char) {
                editor_limit_message(editor);
            }
            true
        }
        _ => false,
    };
    if changed {
        editor_ensure_visible(editor, window);
    }
    changed
}

/// Saves the editor buffer through the AegisFS write path. Returns true when
/// the status message changed and the window must repaint.
fn save_editor(editor: &mut EditorApp) -> bool {
    let text = editor.buffer.text();
    if let Err(error) = editor::check_save(text.len(), editor.read_only) {
        editor.status = format!("Could not save {}: {}", editor.path, error);
        editor.status_error = true;
        log_line(&format!(
            "Editor: save refused {}: {}",
            editor.path, error
        ));
        return true;
    }
    if text.len() > MAX_EDITOR_BYTES {
        editor.status = format!(
            "Could not save {}: file is larger than the 64 KiB limit.",
            editor.path
        );
        editor.status_error = true;
        log_line(&format!(
            "Editor: save failed {}: file is larger than the 64 KiB limit",
            editor.path
        ));
        return true;
    }
    match crate::kfs::write(&editor.path, &text) {
        Ok(()) => {
            let bytes = text.len();
            editor.buffer.mark_saved();
            editor.status = format!("Saved {} bytes to {}", bytes, editor.path);
            editor.status_error = false;
            log_line(&format!("Editor: saved {} ({} bytes)", editor.path, bytes));
        }
        Err(error) => {
            let message = format!("{}", error);
            editor.status = format!("Could not save {}: {}", editor.path, message);
            editor.status_error = true;
            log_line(&format!(
                "Editor: save failed {}: {}",
                editor.path, message
            ));
        }
    }
    true
}

/// Panel and Discard button rectangles for the unsaved-changes prompt.
fn editor_prompt_rect(window: &Window) -> Rect {
    let body = window.body_rect();
    let area_top = editor_text_top(window);
    let area_bottom = editor_text_bottom(window);
    let w = 360.min((body.w - 24).max(1));
    let h = 116.min((body.h - 16).max(1));
    let x = body.x + (body.w - w) / 2;
    let y = area_top + ((area_bottom - area_top) - h).max(0) / 2;
    Rect::new(x, y, w, h)
}

fn editor_discard_rect(window: &Window) -> Rect {
    let panel = editor_prompt_rect(window);
    Rect::new(
        panel.x + (panel.w - 96) / 2,
        panel.y + panel.h - 38,
        96,
        28,
    )
}

/// Opens (or reloads) `path` in the Edit window from the Files Edit action.
/// Returns true when the scene or Files message changed.
fn open_editor_for_file(desktop: &mut Desktop, apps: &mut Apps, path: &str) -> bool {
    // An editor with unsaved changes keeps its buffer until it is saved or
    // discarded.
    if let Some((_, editor)) = apps.editor.as_ref() {
        if editor.buffer.is_modified() {
            if editor.path == path {
                let outcome = desktop.open_or_focus(WindowKind::Edit);
                let id = outcome.id();
                match outcome {
                    OpenOutcome::Opened(_) => {
                        log_line(&format!("Desktop: opened Edit (window {})", id))
                    }
                    OpenOutcome::Focused(_) => {
                        log_line(&format!("Desktop: focused Edit (window {})", id))
                    }
                }
                return true;
            }
            let message = format!(
                "Cannot edit {}: the editor has unsaved changes for {}",
                path, editor.path
            );
            if let Some((_, files)) = apps.files.as_mut() {
                files.set_message(message.clone());
            }
            log_line(&format!("Files: error {}", message));
            return true;
        }
    }

    let bytes = match crate::kfs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let message = format!("Cannot edit {}: {}", path, error);
            if let Some((_, files)) = apps.files.as_mut() {
                files.set_message(message.clone());
            }
            log_line(&format!("Files: error {}", message));
            return true;
        }
    };
    if bytes.len() > MAX_EDITOR_BYTES {
        let message = format!(
            "Cannot edit {}: file is larger than the 64 KiB limit ({} bytes)",
            path,
            bytes.len()
        );
        if let Some((_, files)) = apps.files.as_mut() {
            files.set_message(message.clone());
        }
        log_line(&format!("Files: error {}", message));
        return true;
    }
    let state = match EditorApp::from_file(String::from(path), &bytes) {
        Ok(state) => state,
        Err(message) => {
            if let Some((_, files)) = apps.files.as_mut() {
                files.set_message(message.clone());
            }
            log_line(&format!("Files: error {}", message));
            return true;
        }
    };

    log_line(&format!("Files: edit {}", path));
    let outcome = desktop.open_or_focus(WindowKind::Edit);
    let id = outcome.id();
    match outcome {
        OpenOutcome::Opened(_) => log_line(&format!("Desktop: opened Edit (window {})", id)),
        OpenOutcome::Focused(_) => log_line(&format!("Desktop: focused Edit (window {})", id)),
    }
    apps.sync(desktop);
    let mut state = state;
    if let Some(window) = desktop.window(id).copied() {
        editor_ensure_visible(&mut state, &window);
    }
    apps.editor = Some((id, state));
    log_line(&format!("Editor: opened {} ({} bytes)", path, bytes.len()));
    true
}

fn draw_editor_body(surface: &mut Surface, editor: &EditorApp, window: &Window) {
    let body = window.body_rect();
    if body.w < 120 || body.h < 140 {
        return;
    }
    let clip = Rect::new(body.x + 1, body.y + 1, body.w - 2, body.h - 2);
    let cell_w = kernel::gfx::char_width().max(1);
    let cols = editor_text_cols(window);
    let visible = editor_visible_rows(window);
    let text_x = editor_text_x(window);
    let top = editor_text_top(window);
    let area_bottom = editor_text_bottom(window);
    let gutter_w = editor_gutter_width();
    let sep_x = body.x + gutter_w;
    let (wrapped, cursor_vis_row, cursor_vis_col) = editor_wrap(&editor.buffer, cols);
    let max_scroll = wrapped.len().saturating_sub(visible);
    let scroll = editor.scroll_row.min(max_scroll);
    let (cursor_row, _) = editor.buffer.cursor();
    let text_clip = Rect::new(
        body.x + 2,
        top,
        (body.w - 4).max(0),
        (area_bottom - top).max(0),
    );

    for (view_row, (line_index, chunk, text)) in wrapped
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible)
    {
        let y = top + (view_row - scroll) as i32 * EDITOR_LINE_H;
        if y + 16 > area_bottom {
            break;
        }
        if *chunk == 0 {
            let number = format!("{:>width$}", line_index + 1, width = EDITOR_GUTTER_CHARS as usize);
            let number_w = Surface::text_width(&number, 1);
            let number_x = sep_x - 8 - number_w;
            let color = if *line_index == cursor_row { ACCENT } else { DIM };
            surface.draw_text_clipped(number_x, y, &number, color, 1, text_clip);
        }
        surface.draw_text_clipped(text_x, y, text, TEXT, 1, text_clip);
    }

    // Cursor: a 2 px accent caret at the character cell, kept inside the
    // visible text area by editor_ensure_visible.
    if cursor_vis_row >= scroll && cursor_vis_row < scroll + visible {
        let cy = top + (cursor_vis_row - scroll) as i32 * EDITOR_LINE_H;
        if cy + 16 <= area_bottom {
            let cx = text_x + cursor_vis_col as i32 * cell_w;
            surface.fill_rect(Rect::new(cx, cy, 2, 16), ACCENT);
        }
    }

    // Gutter separator.
    surface.fill_rect(
        Rect::new(sep_x, top + 2, 1, (area_bottom - top - 4).max(0)),
        BORDER,
    );

    // Status bar: path and modified marker, save status, line/column/bytes.
    let status_top = (body.bottom() - EDITOR_STATUS_H).max(top);
    surface.fill_rect(
        Rect::new(body.x + 1, status_top, body.w - 2, EDITOR_STATUS_H),
        TITLE_BG,
    );
    surface.fill_rect(Rect::new(body.x + 1, status_top, body.w - 2, 1), BORDER);
    let line1_y = status_top + 8;
    let path_text = format!(" {}", editor.path);
    surface.draw_text_clipped(body.x + 10, line1_y, &path_text, TEXT, 1, clip);
    let path_w = Surface::text_width(&path_text, 1);
    if editor.buffer.is_modified() {
        surface.draw_text_clipped(
            body.x + 10 + path_w,
            line1_y,
            " [modified]",
            EDITOR_MODIFIED,
            1,
            clip,
        );
    }
    if editor.read_only {
        let marker = if editor.buffer.is_modified() {
            " [modified] [read-only]"
        } else {
            " [read-only]"
        };
        let marker_x = if editor.buffer.is_modified() {
            body.x + 10 + path_w + Surface::text_width(" [modified]", 1)
        } else {
            body.x + 10 + path_w
        };
        surface.draw_text_clipped(marker_x, line1_y, marker, EDITOR_MODIFIED, 1, clip);
    }
    let line2_y = status_top + 26;
    let status_text = format!(" {}", editor.status);
    let status_color = if editor.status_error { ERROR_TEXT } else { DIM };
    surface.draw_text_clipped(body.x + 10, line2_y, &status_text, status_color, 1, clip);
    let line3_y = status_top + 44;
    let position = format!(
        " Ln {}, Col {}   {} bytes",
        cursor_row + 1,
        editor.buffer.cursor().1 + 1,
        editor.buffer.len_bytes()
    );
    surface.draw_text_clipped(body.x + 10, line3_y, &position, DIM, 1, clip);
    let hints = "Ctrl+S Save  Ctrl+Shift+S Save As  Ctrl+F Find  Ctrl+G Line";
    let hints_x = body.right() - 14 - Surface::text_width(hints, 1);
    if hints_x > body.x + 10 + Surface::text_width(&position, 1) + 8 {
        surface.draw_text_clipped(hints_x, line3_y, hints, DIM, 1, clip);
    }

    // Find, Go to line and Save As prompt bar near the bottom of the text area.
    if editor.prompt != EditorPrompt::None {
        let label = match editor.prompt {
            EditorPrompt::Find => "Find:",
            EditorPrompt::GotoLine => "Line:",
            EditorPrompt::SaveAs => "Save As:",
            EditorPrompt::None => "",
        };
        let panel_w = (body.w - 48).max(120);
        let panel = Rect::new(body.x + 24, area_bottom - 34, panel_w, 28);
        surface.fill_rect(panel, TITLE_BG);
        surface.stroke_rect(panel, ACCENT);
        let label_w = Surface::text_width(label, 1) + 8;
        surface.draw_text_clipped(panel.x + 8, panel.y + 6, label, ACCENT, 1, panel);
        let field = Rect::new(panel.x + 8 + label_w, panel.y + 4, panel.w - label_w - 16, 20);
        surface.fill_rect(field, WINDOW_BG);
        let max_chars = ((field.w / cell_w).max(1)) as usize;
        let shown: String = editor.prompt_input.chars().rev().take(max_chars).collect::<Vec<char>>().into_iter().rev().collect();
        surface.draw_text_clipped(field.x + 4, field.y + 2, &shown, TEXT, 1, field);
    }

    // Unsaved-changes prompt overlay.
    if editor.discard_prompt {
        let panel = editor_prompt_rect(window);
        surface.fill_rect(panel, TITLE_BG);
        surface.stroke_rect(panel, ACCENT);
        let title = "Discard unsaved changes?";
        let title_w = Surface::text_width(title, 1);
        surface.draw_text_clipped(
            panel.x + (panel.w - title_w).max(0) / 2,
            panel.y + 14,
            title,
            TEXT,
            1,
            panel,
        );
        let hint = "Esc or click elsewhere cancels";
        let hint_w = Surface::text_width(hint, 1);
        surface.draw_text_clipped(
            panel.x + (panel.w - hint_w).max(0) / 2,
            panel.y + 38,
            hint,
            DIM,
            1,
            panel,
        );
        let discard = editor_discard_rect(window);
        surface.fill_rect(discard, CLOSE_BG);
        surface.stroke_rect(discard, BORDER);
        let label = "Discard";
        let label_w = Surface::text_width(label, 1);
        surface.draw_text_clipped(
            discard.x + (discard.w - label_w).max(0) / 2,
            discard.y + (discard.h - 16).max(0) / 2,
            label,
            TEXT,
            1,
            discard,
        );
    }
}

// ---------------------------------------------------------------------------
// Status / Privacy window, top-bar badge and desktop sync
// ---------------------------------------------------------------------------

fn status_sync_rect(window: &Window) -> Rect {
    let body = window.body_rect();
    Rect::new(body.x + 24, body.bottom() - 40, 100, 26)
}

fn draw_status_body(surface: &mut Surface, state: &StatusState, window: &Window, ticks: u64) {
    let body = window.body_rect();
    if body.w < 120 || body.h < 120 {
        return;
    }
    let clip = Rect::new(body.x + 1, body.y + 1, body.w - 2, body.h - 2);
    let facts = crate::collect_status();
    let _ = ticks;
    let lines = facts.window_lines();
    let x = body.x + 24;
    let row_h = 26i32;
    let list_bottom = status_sync_rect(window).y - 12;
    let mut y = body.y + 14;
    for (index, line) in lines.iter().enumerate() {
        if y + 16 > list_bottom {
            break;
        }
        if index == state.selected {
            surface.fill_rect(
                Rect::new(body.x + 14, y - 4, body.w - 28, row_h - 2).intersect(clip),
                BUTTON_ACTIVE_BG,
            );
        }
        let color = if line.starts_with("Network:") {
            if facts.net_enabled { ACCENT } else { EDITOR_MODIFIED }
        } else {
            TEXT
        };
        surface.draw_text_clipped(x, y, line, color, 1, clip);
        y += row_h;
    }
    let sync = status_sync_rect(window);
    surface.fill_rect(sync, BUTTON_ACTIVE_BG);
    surface.stroke_rect(sync, ACCENT);
    let label = "Sync";
    let lw = Surface::text_width(label, 1);
    surface.draw_text_clipped(
        sync.x + (sync.w - lw).max(0) / 2,
        sync.y + (sync.h - 16).max(0) / 2,
        label,
        TEXT,
        1,
        sync,
    );
    let hint = if crate::auth::is_admin() {
        "Sync saves encrypted FS to disk  |  Tab/Arrows move  Esc returns to shell"
    } else {
        "Sync is admin-only  |  Tab/Arrows move  Esc returns to shell"
    };
    surface.draw_text_clipped(
        sync.right() + 14,
        sync.y + 6,
        hint,
        DIM,
        1,
        clip,
    );
}

fn desktop_sync(apps: &mut Apps) {
    let outcome = if let Err(blocked) = check_unsaved_edits(apps.editor_has_unsaved()) {
        blocked
    } else if let Err(denied) = check_sync_admin(crate::auth::is_admin()) {
        denied
    } else if crate::kfs::needs_passphrase_for_sync() {
        SyncOutcome::RefusedPassphrase(
            "data disk needs a passphrase; run sync in Terminal",
        )
    } else {
        match crate::kfs::sync_to_disk() {
            Ok(report) => SyncOutcome::Saved {
                disk_bytes: report.disk_bytes as u64,
                sectors: report.sectors as u64,
                encrypted: report.encrypted || crate::kfs::disk_mode() == crate::kfs::DiskMode::Encrypted,
            },
            Err(error) => SyncOutcome::Failed(String::from(error)),
        }
    };
    let message = outcome.message();
    let shown = message.strip_prefix("sync: ").unwrap_or(&message);
    crate::kfs::record_sync_note(shown);
    log_line(&format!("Sync: {}", shown));
}

fn top_bar_clock_rect(width: i32) -> Option<Rect> {
    let (right, max_width) = clock_geometry(width)?;
    Some(Rect::new(
        right - max_width,
        top_bar_text_y() - 6,
        max_width,
        24,
    ))
}

fn top_bar_badge_rect(width: i32) -> Option<Rect> {
    let clock = top_bar_clock_rect(width)?;
    let buttons_end = APP_BUTTON_X + (APP_BUTTONS.len() as i32 - 1) * APP_BUTTON_STRIDE + APP_BUTTON_W;
    let w = 78;
    let x = clock.x - 12 - w;
    if x < buttons_end + 8 {
        return None;
    }
    Some(Rect::new(x, clock.y, w, 24))
}

/// True when a top-bar click is on the network badge or the clock; both open
/// the Status/Privacy window.
fn top_bar_aux_status_click(width: i32, px: i32, py: i32) -> bool {
    if let Some(clock) = top_bar_clock_rect(width) {
        if clock.contains(px, py) {
            return true;
        }
    }
    if let Some(badge) = top_bar_badge_rect(width) {
        if badge.contains(px, py) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Scene drawing
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_frame(
    front: &mut Surface,
    back: &mut Vec<u8>,
    has_back: bool,
    back_stride: usize,
    bytes_per_pixel: usize,
    format: PixelFormat,
    desktop: &Desktop,
    apps: &Apps,
    overlay: &mut CursorOverlay,
    ticks: u64,
    cursor: (i32, i32),
) {
    if has_back {
        let width = front.width();
        let height = front.height();
        if let Some(mut back_surface) =
            Surface::new(back, width, height, back_stride, bytes_per_pixel, format)
        {
            render_scene(&mut back_surface, desktop, apps, ticks);
            front.copy_from(&back_surface);
            overlay.forget();
            overlay.draw(front, cursor.0, cursor.1, &ARROW_SPRITE);
            return;
        }
    }
    // Fallback: draw the scene straight into the framebuffer.
    render_scene(front, desktop, apps, ticks);
    overlay.forget();
    overlay.draw(front, cursor.0, cursor.1, &ARROW_SPRITE);
}

/// Patches only the changed parts of the back buffer: the dirty app window,
/// the top-bar clock and the visible System window lines. Then copies the back
/// buffer to the screen once and redraws the cursor on top.
#[allow(clippy::too_many_arguments)]
fn patch_frame(
    front: &mut Surface,
    back: &mut Vec<u8>,
    has_back: bool,
    back_stride: usize,
    bytes_per_pixel: usize,
    format: PixelFormat,
    desktop: &Desktop,
    apps: &Apps,
    overlay: &mut CursorOverlay,
    ticks: u64,
    cursor: (i32, i32),
    app_dirty: Option<u32>,
    clock_dirty: bool,
) {
    if !has_back {
        render_frame(
            front,
            back,
            has_back,
            back_stride,
            bytes_per_pixel,
            format,
            desktop,
            apps,
            overlay,
            ticks,
            cursor,
        );
        return;
    }
    let width = front.width();
    let height = front.height();
    let Some(mut back_surface) =
        Surface::new(back, width, height, back_stride, bytes_per_pixel, format)
    else {
        render_frame(
            front,
            back,
            has_back,
            back_stride,
            bytes_per_pixel,
            format,
            desktop,
            apps,
            overlay,
            ticks,
            cursor,
        );
        return;
    };

    if let Some(id) = app_dirty {
        patch_app_window(&mut back_surface, desktop, apps, id);
    }

    if clock_dirty {
        draw_top_bar_clock(&mut back_surface, desktop.screen_width(), ticks);
        draw_top_bar_badge_refresh(&mut back_surface, desktop.screen_width());
        for window in desktop.windows() {
            if window.kind == WindowKind::Status
                && window_unobscured(desktop, window.id, window.body_rect())
            {
                draw_window(&mut back_surface, desktop, apps, window, ticks);
                continue;
            }
            if window.kind != WindowKind::System {
                continue;
            }
            for index in 0..SYSTEM_LINE_COUNT {
                let Some((x, y, line_w)) = system_line_bounds(window, index) else {
                    continue;
                };
                let line_rect = Rect::new(x, y, line_w, Surface::text_height(1));
                if window_unobscured(desktop, window.id, line_rect) {
                    draw_system_line(&mut back_surface, window, index, ticks, true);
                }
            }
        }
    }

    front.copy_from(&back_surface);
    overlay.forget();
    overlay.draw(front, cursor.0, cursor.1, &ARROW_SPRITE);
}

/// True when no window above `id` in z-order overlaps `rect`.
fn window_unobscured(desktop: &Desktop, id: u32, rect: Rect) -> bool {
    let mut found = false;
    for window in desktop.windows() {
        if window.id == id {
            found = true;
            continue;
        }
        if found && !window.rect.intersect(rect).is_empty() {
            return false;
        }
    }
    found
}

/// Repaints one app window's body in place. The window is focused when this
/// runs, so it is on top and safe to patch.
fn patch_app_window(surface: &mut Surface, desktop: &Desktop, apps: &Apps, id: u32) {
    let Some(window) = desktop.window(id).copied() else {
        return;
    };
    let rect = window.rect;
    let body = window.body_rect();
    if rect.w <= 2 || body.h <= 2 {
        return;
    }
    surface.fill_rect(
        Rect::new(rect.x + 1, body.y, rect.w - 2, (body.h - 1).max(0)),
        WINDOW_BG,
    );
    surface.stroke_rect(rect, BORDER);
    if desktop.active_id() == Some(id) {
        surface.fill_rect(Rect::new(rect.x, rect.y, rect.w, 2), ACCENT);
    }
    match window.kind {
        WindowKind::Terminal => {
            if let Some((tid, terminal)) = apps.terminal.as_ref() {
                if *tid == id {
                    draw_terminal_body(surface, terminal, &window);
                }
            }
        }
        WindowKind::Files => {
            if let Some((fid, files)) = apps.files.as_ref() {
                if *fid == id {
                    draw_files_body(surface, files, &window);
                }
            }
        }
        WindowKind::Edit => {
            if let Some((eid, editor)) = apps.editor.as_ref() {
                if *eid == id {
                    draw_editor_body(surface, editor, &window);
                }
            }
        }
        WindowKind::Status => {
            if let Some((sid, state)) = apps.status.as_ref() {
                if *sid == id {
                    draw_status_body(surface, state, &window, 0);
                }
            }
        }
        _ => {}
    }
    if let Some(modal) = apps.files_modal.as_ref() {
        if modal.window_id == id && window.kind == WindowKind::Files {
            draw_files_modal(surface, modal, &window);
        }
    }
}

fn render_scene(surface: &mut Surface, desktop: &Desktop, apps: &Apps, ticks: u64) {
    surface.clear(BG);
    draw_top_bar(surface, desktop, desktop.screen_width(), ticks);
    for window in desktop.windows() {
        draw_window(surface, desktop, apps, window, ticks);
    }
}

fn top_bar_text_y() -> i32 {
    (TOP_BAR_HEIGHT - Surface::text_height(1)) / 2
}

fn version_text_x() -> i32 {
    24 + Surface::text_width("AEGIS", TITLE_SCALE) + 16
}

/// Right edge and maximum width of the top-bar clock text, or `None` when the
/// bar is too narrow to show it next to the app buttons.
fn clock_geometry(width: i32) -> Option<(i32, i32)> {
    let esc_w = Surface::text_width("Esc", 1);
    let hint_w = esc_w + Surface::text_width("  Shell", 1);
    let hint_x = width - 24 - hint_w;
    let buttons_end = APP_BUTTON_X + (APP_BUTTONS.len() as i32 - 1) * APP_BUTTON_STRIDE + APP_BUTTON_W;
    if hint_x <= buttons_end + 220 {
        return None;
    }
    Some((hint_x - 28, Surface::text_width("Uptime 00:00:00", 1)))
}

fn draw_top_bar(surface: &mut Surface, desktop: &Desktop, width: i32, ticks: u64) {
    surface.fill_rect(Rect::new(0, 0, width, TOP_BAR_HEIGHT), TOP_BAR);
    surface.fill_rect(Rect::new(0, TOP_BAR_HEIGHT, width, 2), ACCENT);

    let wordmark = "AEGIS";
    let wordmark_y = (TOP_BAR_HEIGHT - Surface::text_height(TITLE_SCALE)) / 2;
    surface.draw_text(24, wordmark_y, wordmark, ACCENT, TITLE_SCALE);
    let version_x = version_text_x();
    let version_y = top_bar_text_y();
    // Short version on the bar so it never overlaps the app buttons; the
    // full banner is in About, the boot log and the desktop-mode serial marker.
    surface.draw_text(version_x, version_y, "0.15", TEXT, 1);

    // App buttons: open or focus an app's window.
    let active_id = desktop.active_id();
    for kind in APP_BUTTONS {
        let rect = app_button_rect(kind);
        let active = desktop
            .window_for_kind(kind)
            .map(|window| Some(window.id) == active_id)
            .unwrap_or(false);
        surface.fill_rect(rect, if active { BUTTON_ACTIVE_BG } else { BUTTON_BG });
        surface.stroke_rect(rect, if active { ACCENT } else { BORDER });
        let label = kind.name();
        let label_w = Surface::text_width(label, 1);
        let label_x = rect.x + (rect.w - label_w).max(0) / 2;
        let label_y = rect.y + (rect.h - Surface::text_height(1)).max(0) / 2;
        surface.draw_text_clipped(
            label_x,
            label_y,
            label,
            if active { ACCENT } else { TEXT },
            1,
            rect,
        );
    }

    // Right side: exit hint and uptime clock.
    let esc = "Esc";
    let shell = "  Shell";
    let esc_w = Surface::text_width(esc, 1);
    let hint_w = esc_w + Surface::text_width(shell, 1);
    let hint_x = width - 24 - hint_w;
    if clock_geometry(width).is_some() {
        surface.draw_text(hint_x, version_y, esc, ACCENT, 1);
        surface.draw_text(hint_x + esc_w, version_y, shell, DIM, 1);
        draw_top_bar_clock(surface, width, ticks);
        draw_top_bar_badge(surface, width);
    }
}

fn draw_top_bar_badge(surface: &mut Surface, width: i32) {
    let Some(rect) = top_bar_badge_rect(width) else {
        return;
    };
    let (enabled, _, _, _, _, _) = crate::netstack::info();
    let label = status::network_badge(enabled);
    let bg = if enabled { 0x7a5a12 } else { 0x22303d };
    let fg = if enabled { 0xf2c14e } else { ACCENT };
    surface.fill_rect(rect, bg);
    surface.stroke_rect(rect, if enabled { fg } else { BORDER });
    let text_w = Surface::text_width(label, 1);
    surface.draw_text_clipped(
        rect.x + (rect.w - text_w).max(0) / 2,
        rect.y + (rect.h - 16).max(0) / 2,
        label,
        fg,
        1,
        rect,
    );
}

/// Redraws the top-bar badge along with the clock on clock ticks.
fn draw_top_bar_badge_refresh(surface: &mut Surface, width: i32) {
    if let Some(rect) = top_bar_badge_rect(width) {
        surface.fill_rect(rect, TOP_BAR);
    }
    draw_top_bar_badge(surface, width);
}

fn draw_top_bar_clock(surface: &mut Surface, width: i32, ticks: u64) {
    let Some((right, max_width)) = clock_geometry(width) else {
        return;
    };
    let y = top_bar_text_y();
    let mut clock = StackBuf::<32>::new();
    let _ = write_uptime(&mut clock, ticks);
    let clock_w = Surface::text_width(clock.as_str(), 1);
    let clock_x = right - clock_w;
    let height = Surface::text_height(1);
    surface.fill_rect(Rect::new(right - max_width, y, max_width, height), TOP_BAR);
    surface.draw_text(clock_x, y, clock.as_str(), TEXT, 1);
}

fn write_uptime<const N: usize>(buffer: &mut StackBuf<N>, ticks: u64) -> fmt::Result {
    let hz = interrupts::TIMER_HZ as u64;
    let total_seconds = ticks / hz;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    write!(buffer, "Uptime {:02}:{:02}:{:02}", hours, minutes, seconds)
}

fn draw_window(surface: &mut Surface, desktop: &Desktop, apps: &Apps, window: &Window, ticks: u64) {
    let rect = window.rect;
    let active = desktop.active_id() == Some(window.id);

    // Shadow, body and title bar.
    surface.fill_rect(Rect::new(rect.x + 6, rect.y + 8, rect.w, rect.h), SHADOW);
    surface.fill_rect(rect, WINDOW_BG);
    surface.fill_rect(window.title_rect(), TITLE_BG);

    // Border and focus accent line.
    surface.stroke_rect(rect, BORDER);
    if active {
        surface.fill_rect(Rect::new(rect.x, rect.y, rect.w, 2), ACCENT);
    }

    // Title text, left aligned. Kept away from the right side and close button.
    let title = window.title();
    let title_y = rect.y + (TITLE_BAR_HEIGHT - Surface::text_height(TITLE_SCALE)).max(0) / 2;
    let title_color = if active { TEXT } else { DIM };
    surface.draw_text(rect.x + 24, title_y, title, title_color, TITLE_SCALE);

    // Close button with a dark X.
    let close = window.close_rect();
    surface.fill_rect(close, CLOSE_BG);
    let inset = close.inset(8);
    surface.line(inset.x, inset.y, inset.right() - 1, inset.bottom() - 1, CLOSE_X);
    surface.line(inset.right() - 1, inset.y, inset.x, inset.bottom() - 1, CLOSE_X);

    // App body content.
    match window.kind {
        WindowKind::About => {
            let body = window.body_rect();
            if body.h >= 24 && body.w >= 80 {
                let x = body.x + 24;
                let mut y = body.y + 20;
                let bottom = body.bottom() - 8;
                for (text, color) in ABOUT_LINES {
                    if y + Surface::text_height(1) <= bottom {
                        surface.draw_text_clipped(x, y, text, color, 1, body);
                    }
                    y += 26;
                }
            }
        }
        WindowKind::System => {
            for index in 0..SYSTEM_LINE_COUNT {
                draw_system_line(surface, window, index, ticks, false);
            }
        }
        WindowKind::Terminal => {
            if let Some((id, terminal)) = apps.terminal.as_ref() {
                if *id == window.id {
                    draw_terminal_body(surface, terminal, window);
                }
            }
        }
        WindowKind::Files => {
            if let Some((id, files)) = apps.files.as_ref() {
                if *id == window.id {
                    draw_files_body(surface, files, window);
                }
            }
            if let Some(modal) = apps.files_modal.as_ref() {
                if modal.window_id == window.id {
                    draw_files_modal(surface, modal, window);
                }
            }
        }
        WindowKind::Edit => {
            if let Some((id, editor)) = apps.editor.as_ref() {
                if *id == window.id {
                    draw_editor_body(surface, editor, window);
                }
            }
        }
        WindowKind::Status => {
            if let Some((id, state)) = apps.status.as_ref() {
                if *id == window.id {
                    draw_status_body(surface, state, window, ticks);
                }
            }
        }
    }
}

/// Position and clear width of one System window body line, or `None` when it
/// would not fit inside the body.
fn system_line_bounds(window: &Window, index: i32) -> Option<(i32, i32, i32)> {
    let body = window.body_rect();
    if body.h < 24 || body.w < 80 {
        return None;
    }
    let y = body.y + 20 + index * SYSTEM_LINE_HEIGHT;
    if y + Surface::text_height(1) > body.bottom() - 8 {
        return None;
    }
    let width = (body.w - 48).min(360);
    if width <= 0 {
        return None;
    }
    Some((body.x + 24, y, width))
}

/// Draws one live System window line. When `clear` is true the line area is
/// filled with the window body colour first, for partial refreshes.
fn draw_system_line(
    surface: &mut Surface,
    window: &Window,
    index: i32,
    ticks: u64,
    clear: bool,
) {
    let Some((x, y, width)) = system_line_bounds(window, index) else {
        return;
    };
    if clear {
        surface.fill_rect(
            Rect::new(x, y, width, Surface::text_height(1)),
            WINDOW_BG,
        );
    }
    let mut buf = StackBuf::<96>::new();
    match index {
        0 => {
            let _ = write!(buf, "Ticks:   {}", ticks);
        }
        1 => {
            let _ = write_uptime(&mut buf, ticks);
        }
        2 => {
            let _ = write!(buf, "Tasks:   {}", tasks::snapshot().count);
        }
        3 => {
            let _ = write!(buf, "Heap:    {} bytes", kheap::stats().used_bytes);
        }
        4 => {
            let disk_status = drivers::status_of("disk")
                .map(|status| status.as_str())
                .unwrap_or("not registered");
            let _ = write!(buf, "Disk:    {}", disk_status);
        }
        5 => match ata_driver::data_info() {
            Some(info) => {
                let _ = write!(buf, "Data:    present ({} sectors)", info.total_sectors);
            }
            None => {
                let _ = write!(buf, "Data:    absent");
            }
        },
        6 => {
            let role = if crate::auth::is_admin() { "admin" } else { "user" };
            let _ = write!(
                buf,
                "User:    {} (uid {}, {})",
                crate::auth::current_name(),
                crate::auth::current_uid(),
                role
            );
        }
        _ => return,
    }
    surface.draw_text_clipped(
        x,
        y,
        buf.as_str(),
        TEXT,
        1,
        Rect::new(x, y, width, Surface::text_height(1)),
    );
}
