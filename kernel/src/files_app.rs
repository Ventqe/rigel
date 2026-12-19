//! Pure Files app state: a read-only AegisFS browser with folder navigation
//! and a text viewer. No framebuffer access, so it is host-testable.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Largest number of file bytes shown in the text viewer.
pub const MAX_VIEW_BYTES: usize = 16 * 1024;

/// One directory entry from a filesystem source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_folder: bool,
    pub size: usize,
}

/// Filesystem usage shown in the Files window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsSummary {
    pub files: usize,
    pub folders: usize,
    pub bytes: usize,
    pub nodes: usize,
    pub max_nodes: usize,
}

/// Filesystem access used by the Files app. Listing returns only entries the
/// user may read; `hidden` reports how many were filtered out for permissions.
/// Mutation methods default to an error so read-only fakes stay simple.
pub trait Source {
    fn list(&self, path: &str) -> Result<Vec<DirEntry>, String>;
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
    fn stats(&self) -> Result<FsSummary, String>;
    fn hidden(&self, _path: &str) -> usize {
        0
    }
    /// Changes whenever files change; the Files app auto-refreshes on change.
    fn revision(&self) -> u64 {
        0
    }
    fn create_file(&self, path: &str) -> Result<(), String> {
        let _ = path;
        Err(String::from("Not supported"))
    }
    fn create_folder(&self, path: &str) -> Result<(), String> {
        let _ = path;
        Err(String::from("Not supported"))
    }
    fn rename(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        let _ = (old_path, new_path);
        Err(String::from("Not supported"))
    }
    fn delete(&self, path: &str, is_folder: bool) -> Result<(), String> {
        let _ = (path, is_folder);
        Err(String::from("Not supported"))
    }
}

/// Validates a single new file or folder name.
pub fn validate_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(String::from("Name is empty"));
    }
    if name == "." || name == ".." {
        return Err(String::from("Name cannot be . or .."));
    }
    if name.len() > 64 {
        return Err(String::from("Name is too long"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err(String::from(
            "Name may only use letters, digits, dot, underscore and dash",
        ));
    }
    Ok(())
}

/// Validates a target path for a rename or delete. The root cannot change.
pub fn validate_target(path: &str) -> Result<(), String> {
    let normalized = normalize_path(path);
    if normalized == "/" {
        return Err(String::from("Cannot change the root folder"));
    }
    let name = match normalized.rfind('/') {
        Some(index) => &normalized[index + 1..],
        None => &normalized[..],
    };
    validate_name(name)
}

/// Kind of one row in the Files list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListItemKind {
    Parent,
    Folder,
    File,
}

/// One clickable row in the Files list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub name: String,
    pub path: String,
    pub kind: ListItemKind,
    pub size: usize,
}

impl ListItem {
    pub fn is_folder(&self) -> bool {
        matches!(self.kind, ListItemKind::Parent | ListItemKind::Folder)
    }
}

/// State of the text viewer pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewState {
    pub path: String,
    pub lines: Vec<String>,
    pub truncated: bool,
    pub shown_bytes: usize,
    pub total_bytes: usize,
    pub scroll: usize,
    pub notice: Option<String>,
}

/// State of one Files window.
pub struct FilesState {
    cwd: String,
    items: Vec<ListItem>,
    list_scroll: usize,
    view: Option<ViewState>,
    summary: Option<FsSummary>,
    message: Option<String>,
    seen_revision: u64,
    hidden: usize,
    selected: usize,
}

/// Normalizes a path to an absolute path with no duplicate or trailing slashes.
pub fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
            continue;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for part in parts {
        out.push('/');
        out.push_str(part);
    }
    out
}

/// Parent folder of a normalized path. The parent of `/` stays `/`.
pub fn parent_path(path: &str) -> String {
    let normalized = normalize_path(path);
    if normalized == "/" {
        return String::from("/");
    }
    match normalized.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(index) => String::from(&normalized[..index]),
    }
}

/// Joins a folder and an entry name into a normalized path.
pub fn join_path(dir: &str, name: &str) -> String {
    let dir = normalize_path(dir);
    if dir == "/" {
        normalize_path(&format!("/{}", name))
    } else {
        normalize_path(&format!("{}/{}", dir, name))
    }
}

fn split_text_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        parts.pop();
    }
    parts
        .into_iter()
        .map(|line| String::from(line.strip_suffix('\r').unwrap_or(line)))
        .collect()
}

/// Builds viewer state for a file. Empty files get a clear notice. Files
/// larger than [`MAX_VIEW_BYTES`] are truncated to the first bytes, cut back
/// to a valid UTF-8 boundary when possible, with a notice that says so.
pub fn build_view(path: &str, bytes: &[u8]) -> ViewState {
    let total_bytes = bytes.len();
    if total_bytes == 0 {
        return ViewState {
            path: normalize_path(path),
            lines: Vec::new(),
            truncated: false,
            shown_bytes: 0,
            total_bytes: 0,
            scroll: 0,
            notice: Some(String::from("File is empty.")),
        };
    }
    let (slice, truncated) = if total_bytes > MAX_VIEW_BYTES {
        let mut end = MAX_VIEW_BYTES;
        // If the next byte is a UTF-8 continuation byte, the cut would land
        // inside a multi-byte character. Back up to that character's lead byte.
        if (bytes[end] & 0xc0) == 0x80 {
            while end > 0 && (bytes[end] & 0xc0) == 0x80 {
                end -= 1;
            }
        }
        (&bytes[..end], true)
    } else {
        (bytes, false)
    };
    let decoded = String::from_utf8_lossy(slice);
    let lines = split_text_lines(&decoded);
    let notice = if truncated {
        Some(format!(
            "File is large: showing first {} of {} bytes.",
            slice.len(),
            total_bytes
        ))
    } else {
        None
    };
    ViewState {
        path: normalize_path(path),
        lines,
        truncated,
        shown_bytes: slice.len(),
        total_bytes,
        scroll: 0,
        notice,
    }
}

fn build_items(cwd: &str, entries: Vec<DirEntry>) -> Vec<ListItem> {
    let mut items = Vec::new();
    if cwd != "/" {
        items.push(ListItem {
            name: String::from(".."),
            path: parent_path(cwd),
            kind: ListItemKind::Parent,
            size: 0,
        });
    }
    let mut folders: Vec<DirEntry> = entries.iter().filter(|e| e.is_folder).cloned().collect();
    let mut files: Vec<DirEntry> = entries.into_iter().filter(|e| !e.is_folder).collect();
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    files.sort_by(|a, b| a.name.cmp(&b.name));
    for folder in folders {
        items.push(ListItem {
            path: join_path(cwd, &folder.name),
            name: folder.name,
            kind: ListItemKind::Folder,
            size: 0,
        });
    }
    for file in files {
        items.push(ListItem {
            path: join_path(cwd, &file.name),
            name: file.name,
            kind: ListItemKind::File,
            size: file.size,
        });
    }
    items
}

impl FilesState {
    pub fn new() -> Self {
        Self {
            cwd: String::from("/"),
            items: Vec::new(),
            list_scroll: 0,
            view: None,
            summary: None,
            message: None,
            seen_revision: 0,
            hidden: 0,
            selected: 0,
        }
    }

    pub fn selected(&self) -> usize {
        self.selected.min(self.items.len().saturating_sub(1))
    }

    pub fn select_index(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        let changed = self.selected != index;
        self.selected = index;
        changed
    }

    /// Moves the keyboard selection and scrolls it into view when `visible` > 0.
    pub fn move_selection(&mut self, delta: i32, visible: usize) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let last = self.items.len() - 1;
        let current = self.selected() as i32;
        let next = (current + delta).clamp(0, last as i32) as usize;
        let changed = next != self.selected;
        self.selected = next;
        if visible > 0 {
            if next < self.list_scroll {
                self.list_scroll = next;
            } else if next >= self.list_scroll + visible {
                self.list_scroll = next + 1 - visible;
            }
        }
        changed
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }

    fn note_hidden(&mut self) {
        if self.hidden > 0 && self.message.is_none() {
            self.message = Some(format!(
                "Permission denied: {} item(s) hidden in {}.",
                self.hidden, self.cwd
            ));
        }
    }

    /// Reloads the current folder only when the filesystem revision changed.
    /// Returns true when it refreshed.
    pub fn auto_refresh(&mut self, source: &dyn Source) -> bool {
        let revision = source.revision();
        if revision == self.seen_revision && revision != 0 {
            return false;
        }
        self.refresh(source);
        true
    }

    pub fn new_with(source: &dyn Source) -> Self {
        let mut state = Self::new();
        state.refresh(source);
        state
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    pub fn items(&self) -> &[ListItem] {
        &self.items
    }

    pub fn list_scroll(&self) -> usize {
        self.list_scroll
    }

    pub fn view(&self) -> Option<&ViewState> {
        self.view.as_ref()
    }

    pub fn summary(&self) -> Option<&FsSummary> {
        self.summary.as_ref()
    }

    /// Sets a message shown at the top of the Files content area.
    pub fn set_message(&mut self, message: String) {
        self.message = Some(message);
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn is_viewing(&self) -> bool {
        self.view.is_some()
    }

    fn load_summary(&mut self, source: &dyn Source) {
        match source.stats() {
            Ok(summary) => self.summary = Some(summary),
            Err(error) => {
                if self.message.is_none() {
                    self.message = Some(format!("Cannot read filesystem stats: {}", error));
                }
            }
        }
    }

    /// Reloads the current folder and usage statistics. If the current folder
    /// can no longer be listed, falls back to `/` with a clear message.
    pub fn refresh(&mut self, source: &dyn Source) {
        let cwd = self.cwd.clone();
        match source.list(&cwd) {
            Ok(entries) => {
                self.items = build_items(&cwd, entries);
                self.list_scroll = 0;
                self.message = None;
                self.hidden = source.hidden(&cwd);
                self.seen_revision = source.revision();
                self.load_summary(source);
                self.note_hidden();
            }
            Err(error) => {
                if cwd != "/" {
                    match source.list("/") {
                        Ok(entries) => {
                            self.cwd = String::from("/");
                            self.items = build_items("/", entries);
                            self.list_scroll = 0;
                            self.view = None;
                            self.hidden = source.hidden("/");
                            self.seen_revision = source.revision();
                            self.message = Some(format!(
                                "Cannot open {}: {}. Showing /.",
                                cwd, error
                            ));
                            self.load_summary(source);
                        }
                        Err(root_error) => {
                            self.message = Some(format!(
                                "Cannot open {}: {}. Cannot open /: {}",
                                cwd, error, root_error
                            ));
                        }
                    }
                } else {
                    self.message = Some(format!("Cannot open {}: {}", cwd, error));
                }
            }
        }
    }

    /// Opens a folder. On error the current folder and items stay visible and
    /// a clear message is shown.
    pub fn open_dir(&mut self, source: &dyn Source, path: &str) -> bool {
        let path = normalize_path(path);
        match source.list(&path) {
            Ok(entries) => {
                self.cwd = path.clone();
                self.items = build_items(&path, entries);
                self.list_scroll = 0;
                self.view = None;
                self.message = None;
                self.hidden = source.hidden(&path);
                self.seen_revision = source.revision();
                self.load_summary(source);
                self.note_hidden();
                true
            }
            Err(error) => {
                self.view = None;
                self.message = Some(format!("Cannot open {}: {}", path, error));
                false
            }
        }
    }

    /// Goes to the parent folder. At `/` this does nothing. If the parent
    /// cannot be opened, tries `/` as a recovery step.
    pub fn go_up(&mut self, source: &dyn Source) -> bool {
        if self.cwd == "/" {
            return false;
        }
        let parent = parent_path(&self.cwd);
        match source.list(&parent) {
            Ok(entries) => {
                self.cwd = parent.clone();
                self.items = build_items(&parent, entries);
                self.list_scroll = 0;
                self.view = None;
                self.message = None;
                self.hidden = source.hidden(&parent);
                self.seen_revision = source.revision();
                self.load_summary(source);
                self.note_hidden();
                true
            }
            Err(error) => {
                self.view = None;
                if parent != "/" {
                    match source.list("/") {
                        Ok(entries) => {
                            self.cwd = String::from("/");
                            self.items = build_items("/", entries);
                            self.list_scroll = 0;
                            self.message =
                                Some(format!("Cannot open {}: {}. Showing /.", parent, error));
                            self.load_summary(source);
                        }
                        Err(root_error) => {
                            self.message = Some(format!(
                                "Cannot open {}: {}. Cannot open /: {}",
                                parent, error, root_error
                            ));
                        }
                    }
                } else {
                    self.message = Some(format!("Cannot open {}: {}", parent, error));
                }
                false
            }
        }
    }

    /// Opens a file in the viewer. On error the viewer closes and a clear
    /// message is shown; the list stays usable.
    pub fn open_file(&mut self, source: &dyn Source, path: &str) -> bool {
        let path = normalize_path(path);
        match source.read(&path) {
            Ok(bytes) => {
                let view = build_view(&path, &bytes);
                self.message = None;
                self.view = Some(view);
                true
            }
            Err(error) => {
                self.view = None;
                self.message = Some(format!("Cannot open {}: {}", path, error));
                false
            }
        }
    }

    /// Activates one list row: `..` goes up, a folder opens, a file is viewed.
    pub fn activate(&mut self, source: &dyn Source, index: usize) -> bool {
        let Some(item) = self.items.get(index).cloned() else {
            return false;
        };
        match item.kind {
            ListItemKind::Parent => self.go_up(source),
            ListItemKind::Folder => self.open_dir(source, &item.path),
            ListItemKind::File => self.open_file(source, &item.path),
        }
    }

    /// Creates an empty file in the current folder.
    pub fn create_file(&mut self, source: &dyn Source, name: &str) -> bool {
        let name = name.trim();
        if let Err(error) = validate_name(name) {
            self.message = Some(format!("Cannot create file: {}", error));
            return false;
        }
        let path = join_path(&self.cwd, name);
        match source.create_file(&path) {
            Ok(()) => {
                self.refresh(source);
                self.message = Some(format!("Created file {}", path));
                true
            }
            Err(error) => {
                self.message = Some(format!("Cannot create file {}: {}", path, error));
                false
            }
        }
    }

    /// Creates a new folder in the current folder.
    pub fn create_folder(&mut self, source: &dyn Source, name: &str) -> bool {
        let name = name.trim();
        if let Err(error) = validate_name(name) {
            self.message = Some(format!("Cannot create folder: {}", error));
            return false;
        }
        let path = join_path(&self.cwd, name);
        match source.create_folder(&path) {
            Ok(()) => {
                self.refresh(source);
                self.message = Some(format!("Created folder {}", path));
                true
            }
            Err(error) => {
                self.message = Some(format!("Cannot create folder {}: {}", path, error));
                false
            }
        }
    }

    /// Renames an item in its current folder.
    pub fn rename_item(&mut self, source: &dyn Source, old_path: &str, new_name: &str) -> bool {
        let old_path = normalize_path(old_path);
        let new_name = new_name.trim();
        if let Err(error) = validate_target(&old_path) {
            self.message = Some(format!("Cannot rename: {}", error));
            return false;
        }
        if let Err(error) = validate_name(new_name) {
            self.message = Some(format!("Cannot rename: {}", error));
            return false;
        }
        let new_path = join_path(&parent_path(&old_path), new_name);
        if new_path == old_path {
            self.message = Some(String::from("Name unchanged."));
            return true;
        }
        match source.rename(&old_path, &new_path) {
            Ok(()) => {
                self.refresh(source);
                self.message = Some(format!("Renamed {} to {}", old_path, new_path));
                true
            }
            Err(error) => {
                self.message = Some(format!("Cannot rename {}: {}", old_path, error));
                false
            }
        }
    }

    /// Deletes a file or empty folder. The UI asks for confirmation first.
    pub fn delete_item(&mut self, source: &dyn Source, path: &str, is_folder: bool) -> bool {
        let path = normalize_path(path);
        if let Err(error) = validate_target(&path) {
            self.message = Some(format!("Cannot delete: {}", error));
            return false;
        }
        match source.delete(&path, is_folder) {
            Ok(()) => {
                self.refresh(source);
                self.message = Some(format!("Deleted {}", path));
                true
            }
            Err(error) => {
                self.view = None;
                self.message = Some(format!("Cannot delete {}: {}", path, error));
                false
            }
        }
    }

    /// Closes the text viewer and returns to the folder list.
    pub fn close_view(&mut self) -> bool {
        self.view.take().is_some()
    }

    /// Scrolls the text viewer by `delta` lines, clamped to `0..=max_scroll`.
    pub fn scroll_view(&mut self, delta: i32, max_scroll: usize) -> bool {
        let Some(view) = self.view.as_mut() else {
            return false;
        };
        let current = view.scroll.min(max_scroll);
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            current.saturating_add(delta as usize).min(max_scroll)
        };
        if next == view.scroll {
            false
        } else {
            view.scroll = next;
            true
        }
    }

    /// Scrolls the folder list by `delta` rows, clamped to `0..=max_scroll`.
    pub fn scroll_list(&mut self, delta: i32, max_scroll: usize) -> bool {
        let current = self.list_scroll.min(max_scroll);
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            current.saturating_add(delta as usize).min(max_scroll)
        };
        if next == self.list_scroll {
            false
        } else {
            self.list_scroll = next;
            true
        }
    }
}

impl Default for FilesState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        dirs: Vec<(String, Vec<DirEntry>)>,
        files: Vec<(String, Vec<u8>)>,
        stats: FsSummary,
    }

    fn entry(name: &str, is_folder: bool, size: usize) -> DirEntry {
        DirEntry {
            name: String::from(name),
            is_folder,
            size,
        }
    }

    impl FakeSource {
        fn new() -> Self {
            Self {
                dirs: vec![
                    (
                        String::from("/"),
                        vec![
                            entry("zeta.txt", false, 3),
                            entry("docs", true, 0),
                            entry("alpha.txt", false, 1),
                            entry("notes", true, 0),
                        ],
                    ),
                    (
                        String::from("/docs"),
                        vec![entry("note.txt", false, 12), entry("b.txt", false, 1)],
                    ),
                    (String::from("/notes"), vec![]),
                ],
                files: vec![
                    (String::from("/alpha.txt"), b"a".to_vec()),
                    (String::from("/zeta.txt"), b"zzz".to_vec()),
                    (String::from("/docs/note.txt"), b"file in docs".to_vec()),
                    (String::from("/docs/b.txt"), b"b".to_vec()),
                ],
                stats: FsSummary {
                    files: 4,
                    folders: 2,
                    bytes: 17,
                    nodes: 7,
                    max_nodes: 256,
                },
            }
        }
    }

    impl Source for FakeSource {
        fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
            let path = normalize_path(path);
            self.dirs
                .iter()
                .find(|(dir, _)| *dir == path)
                .map(|(_, entries)| entries.clone())
                .ok_or_else(|| String::from("Not found"))
        }

        fn read(&self, path: &str) -> Result<Vec<u8>, String> {
            let path = normalize_path(path);
            self.files
                .iter()
                .find(|(file, _)| *file == path)
                .map(|(_, bytes)| bytes.clone())
                .ok_or_else(|| String::from("Not found"))
        }

        fn stats(&self) -> Result<FsSummary, String> {
            Ok(self.stats)
        }
    }

    #[test]
    fn root_listing_puts_folders_first_then_files_sorted() {
        let source = FakeSource::new();
        let state = FilesState::new_with(&source);
        assert_eq!(state.cwd(), "/");
        assert_eq!(state.message(), None);
        let names: Vec<&str> = state.items().iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["docs", "notes", "alpha.txt", "zeta.txt"]);
        assert_eq!(state.items()[0].kind, ListItemKind::Folder);
        assert_eq!(state.items()[2].kind, ListItemKind::File);
        assert_eq!(state.items()[2].size, 1);
        assert_eq!(state.items()[2].path, "/alpha.txt");
        assert!(state.items()[0].is_folder());
        assert!(!state.items()[2].is_folder());
        // No `..` entry at the root.
        assert!(!state.items().iter().any(|item| item.name == ".."));
        let summary = state.summary().unwrap();
        assert_eq!(summary.files, 4);
        assert_eq!(summary.max_nodes, 256);
    }

    #[test]
    fn subfolder_has_parent_entry_first_and_it_goes_up() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(state.activate(&source, 0));
        assert_eq!(state.cwd(), "/docs");
        let items = state.items();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].name, "..");
        assert_eq!(items[0].kind, ListItemKind::Parent);
        assert_eq!(items[0].path, "/");
        assert!(items[0].is_folder());
        assert_eq!(items[1].name, "b.txt");
        assert_eq!(items[2].name, "note.txt");
        assert_eq!(items[2].path, "/docs/note.txt");
        assert_eq!(items[2].size, 12);

        assert!(state.activate(&source, 0));
        assert_eq!(state.cwd(), "/");
        assert!(!state.items().iter().any(|item| item.name == ".."));
        assert!(!state.go_up(&source));
        assert_eq!(state.cwd(), "/");
    }

    #[test]
    fn clicking_a_file_opens_the_viewer_and_close_returns_to_the_list() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        // Row 0 is docs, row 1 notes, row 2 alpha.txt.
        assert!(state.activate(&source, 2));
        assert!(state.is_viewing());
        let view = state.view().unwrap();
        assert_eq!(view.path, "/alpha.txt");
        assert_eq!(view.lines, vec!["a".to_string()]);
        assert_eq!(view.total_bytes, 1);
        assert_eq!(view.shown_bytes, 1);
        assert!(!view.truncated);
        assert_eq!(view.notice, None);
        assert!(state.close_view());
        assert!(!state.is_viewing());
        assert!(!state.close_view());
        assert_eq!(state.cwd(), "/");
        assert!(!state.activate(&source, 99));
    }

    #[test]
    fn empty_file_shows_a_clear_notice() {
        let source = FakeSource {
            dirs: vec![(String::from("/"), vec![entry("empty.txt", false, 0)])],
            files: vec![(String::from("/empty.txt"), vec![])],
            stats: FsSummary {
                files: 1,
                folders: 0,
                bytes: 0,
                nodes: 2,
                max_nodes: 256,
            },
        };
        let mut state = FilesState::new_with(&source);
        assert!(state.activate(&source, 0));
        let view = state.view().unwrap();
        assert_eq!(view.lines, Vec::<String>::new());
        assert_eq!(view.shown_bytes, 0);
        assert_eq!(view.total_bytes, 0);
        assert!(!view.truncated);
        assert_eq!(view.notice.as_deref(), Some("File is empty."));
    }

    #[test]
    fn very_long_file_is_truncated_with_a_notice() {
        let total = MAX_VIEW_BYTES + 500;
        let bytes = vec![b'x'; total];
        let view = build_view("/big.txt", &bytes);
        assert!(view.truncated);
        assert_eq!(view.total_bytes, total);
        assert_eq!(view.shown_bytes, MAX_VIEW_BYTES);
        assert_eq!(view.lines.len(), 1);
        assert_eq!(view.lines[0].len(), MAX_VIEW_BYTES);
        let notice = view.notice.unwrap();
        assert!(notice.contains("File is large"));
        assert!(notice.contains(&format!("{} of {} bytes", MAX_VIEW_BYTES, total)));
    }

    #[test]
    fn multibyte_truncation_keeps_valid_utf8() {
        // Three bytes per character; MAX_VIEW_BYTES is not a multiple of 3.
        let total_chars = MAX_VIEW_BYTES / 3 + 10;
        let mut bytes = Vec::new();
        for _ in 0..total_chars {
            bytes.extend_from_slice("€".as_bytes());
        }
        let total = bytes.len();
        let view = build_view("/euro.txt", &bytes);
        assert!(view.truncated);
        assert_eq!(view.total_bytes, total);
        assert!(view.shown_bytes <= MAX_VIEW_BYTES);
        assert_eq!(view.shown_bytes % 3, 0);
        assert_eq!(view.shown_bytes, (MAX_VIEW_BYTES / 3) * 3);
        let joined = view.lines.join("\n");
        assert!(std::str::from_utf8(joined.as_bytes()).is_ok());
        assert!(!joined.contains('\u{fffd}'));
        assert!(joined.chars().all(|c| c == '€'));
        assert!(view
            .notice
            .unwrap()
            .contains(&format!("{} of {} bytes", view.shown_bytes, total)));
    }

    #[test]
    fn missing_file_sets_a_message_and_recovers() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(!state.open_file(&source, "/missing.txt"));
        assert!(!state.is_viewing());
        let message = state.message().unwrap().to_string();
        assert!(message.contains("Cannot open /missing.txt"));
        // The list is still usable and the next good action clears the error.
        assert!(state.activate(&source, 2));
        assert_eq!(state.message(), None);
        assert!(state.is_viewing());
    }

    #[test]
    fn bad_folder_keeps_the_old_folder_and_sets_a_message() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(state.open_dir(&source, "/docs"));
        let before: Vec<ListItem> = state.items().to_vec();
        assert!(!state.open_dir(&source, "/nope"));
        assert_eq!(state.cwd(), "/docs");
        assert_eq!(state.items(), &before[..]);
        let message = state.message().unwrap().to_string();
        assert!(message.contains("Cannot open /nope"));
        assert!(state.open_dir(&source, "/"));
        assert_eq!(state.message(), None);
    }

    #[test]
    fn removed_current_folder_falls_back_to_root_on_refresh() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(state.open_dir(&source, "/docs"));
        let mut shrunk = FakeSource::new();
        shrunk.dirs.retain(|(path, _)| path != "/docs");
        for (path, entries) in &mut shrunk.dirs {
            if path == "/" {
                entries.retain(|entry| entry.name != "docs");
            }
        }
        state.refresh(&shrunk);
        assert_eq!(state.cwd(), "/");
        assert!(!state.is_viewing());
        let message = state.message().unwrap().to_string();
        assert!(message.contains("Cannot open /docs"));
        assert!(message.contains("Showing /"));
        let names: Vec<&str> = state.items().iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["notes", "alpha.txt", "zeta.txt"]);
    }

    #[test]
    fn scroll_helpers_clamp_to_bounds() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(state.activate(&source, 0));
        assert!(state.activate(&source, 2));
        assert!(state.is_viewing());
        assert!(!state.scroll_view(1, 0));
        assert!(!state.scroll_view(-1, 0));
        // The caller passes the viewer's maximum scroll: clamp to it.
        assert!(state.scroll_view(2, 10));
        assert_eq!(state.view().unwrap().scroll, 2);
        assert!(state.scroll_view(10, 10));
        assert_eq!(state.view().unwrap().scroll, 10);
        assert!(!state.scroll_view(1, 10));
        assert!(state.scroll_view(-10, 10));
        assert_eq!(state.view().unwrap().scroll, 0);
        assert!(!state.scroll_view(-1, 10));

        assert!(state.scroll_list(2, 5));
        assert_eq!(state.list_scroll(), 2);
        assert!(state.scroll_list(10, 5));
        assert_eq!(state.list_scroll(), 5);
        assert!(!state.scroll_list(1, 5));
        assert!(state.scroll_list(-2, 5));
        assert_eq!(state.list_scroll(), 3);
        assert!(state.scroll_list(-10, 5));
        assert_eq!(state.list_scroll(), 0);
        assert!(!state.scroll_list(-1, 5));
    }

    #[test]
    fn name_validation_rejects_bad_names() {
        assert!(validate_name("notes.txt").is_ok());
        assert!(validate_name("a_b-1").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name(".").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a b").is_err());
        assert!(validate_name(&"x".repeat(65)).is_err());
        assert!(validate_target("/").is_err());
        assert!(validate_target("/docs/a.txt").is_ok());
        assert!(validate_target("/docs/..").is_err());
    }

    #[test]
    fn permission_filtering_hides_entries_and_shows_message() {
        struct HiddenSource {
            inner: FakeSource,
        }
        impl Source for HiddenSource {
            fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
                self.inner.list(path)
            }
            fn read(&self, path: &str) -> Result<Vec<u8>, String> {
                self.inner.read(path)
            }
            fn stats(&self) -> Result<FsSummary, String> {
                self.inner.stats()
            }
            fn hidden(&self, path: &str) -> usize {
                if normalize_path(path) == "/" {
                    2
                } else {
                    0
                }
            }
        }
        let source = HiddenSource { inner: FakeSource::new() };
        let state = FilesState::new_with(&source);
        assert_eq!(state.hidden(), 2);
        let message = state.message().unwrap().to_string();
        assert!(message.contains("Permission denied"));
        assert!(message.contains("2 item(s) hidden"));
        // A denied folder shows a clear message and keeps the current list.
        let mut files = FilesState::new();
        assert!(!files.open_dir(&source, "/home/bob"));
        assert_eq!(files.cwd(), "/");
        let message = files.message().unwrap().to_string();
        assert!(message.contains("Cannot open /home/bob"));
        assert!(message.contains("Not found"));
    }

    #[test]
    fn create_rename_delete_validate_and_report_errors() {
        use std::cell::RefCell;
        use std::rc::Rc;
        #[derive(Default)]
        struct State {
            dirs: Vec<(String, Vec<DirEntry>)>,
            files: Vec<(String, Vec<u8>)>,
            rev: u64,
        }
        struct MutSource(Rc<RefCell<State>>);
        impl Source for MutSource {
            fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
                let path = normalize_path(path);
                let st = self.0.borrow();
                st.dirs
                    .iter()
                    .find(|(dir, _)| *dir == path)
                    .map(|(_, e)| e.clone())
                    .ok_or_else(|| String::from("Not found"))
            }
            fn read(&self, path: &str) -> Result<Vec<u8>, String> {
                let path = normalize_path(path);
                self.0
                    .borrow()
                    .files
                    .iter()
                    .find(|(f, _)| *f == path)
                    .map(|(_, b)| b.clone())
                    .ok_or_else(|| String::from("Not found"))
            }
            fn stats(&self) -> Result<FsSummary, String> {
                Ok(FsSummary { files: 0, folders: 0, bytes: 0, nodes: 1, max_nodes: 64 })
            }
            fn revision(&self) -> u64 {
                self.0.borrow().rev
            }
            fn create_file(&self, path: &str) -> Result<(), String> {
                let path = normalize_path(path);
                let mut st = self.0.borrow_mut();
                let (dir, name) = match path.rfind('/') {
                    Some(i) => (path[..i.max(1)].to_string(), path[i + 1..].to_string()),
                    None => return Err(String::from("Invalid path")),
                };
                for (d, entries) in &mut st.dirs {
                    if *d == dir {
                        if entries.iter().any(|e| e.name == name) {
                            return Err(String::from("Already exists"));
                        }
                        entries.push(entry(&name, false, 0));
                        st.files.push((path.clone(), Vec::new()));
                        st.rev += 1;
                        return Ok(());
                    }
                }
                Err(String::from("Not found"))
            }
            fn create_folder(&self, path: &str) -> Result<(), String> {
                self.create_file(path)?;
                let mut st = self.0.borrow_mut();
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                if let Some((_, entries)) = st.dirs.iter_mut().find(|(d, _)| *d == "/") {
                    for e in entries.iter_mut() {
                        if e.name == name {
                            e.is_folder = true;
                        }
                    }
                }
                st.dirs.push((path.to_string(), Vec::new()));
                Ok(())
            }
            fn rename(&self, old: &str, new: &str) -> Result<(), String> {
                let old = normalize_path(old);
                let new = normalize_path(new);
                let mut st = self.0.borrow_mut();
                if st.files.iter().any(|(f, _)| *f == new) {
                    return Err(String::from("Already exists"));
                }
                let mut found = false;
                for (f, _) in &mut st.files {
                    if *f == old {
                        *f = new.clone();
                        found = true;
                    }
                }
                let old_name = old.rsplit('/').next().unwrap_or("").to_string();
                let new_name = new.rsplit('/').next().unwrap_or("").to_string();
                for (d, entries) in &mut st.dirs {
                    if *d == "/" {
                        for e in entries {
                            if e.name == old_name {
                                e.name = new_name.clone();
                                found = true;
                            }
                        }
                    }
                }
                if found {
                    st.rev += 1;
                    Ok(())
                } else {
                    Err(String::from("Not found"))
                }
            }
            fn delete(&self, path: &str, is_folder: bool) -> Result<(), String> {
                let path = normalize_path(path);
                if path == "/docs" && is_folder {
                    return Err(String::from("Folder is not empty"));
                }
                let mut st = self.0.borrow_mut();
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                let before = st.files.len();
                st.files.retain(|(f, _)| *f != path);
                let mut removed = st.files.len() != before;
                for (_, entries) in &mut st.dirs {
                    let len = entries.len();
                    entries.retain(|e| e.name != name);
                    if entries.len() != len {
                        removed = true;
                    }
                }
                if removed {
                    st.rev += 1;
                    Ok(())
                } else {
                    Err(String::from("Not found"))
                }
            }
        }
        let state = Rc::new(RefCell::new(State::default()));
        {
            let mut st = state.borrow_mut();
            st.dirs.push((String::from("/"), vec![entry("docs", true, 0), entry("old.txt", false, 3)]));
            st.dirs.push((String::from("/docs"), vec![entry("note.txt", false, 1)]));
            st.files.push((String::from("/old.txt"), b"old".to_vec()));
            st.files.push((String::from("/docs/note.txt"), b"n".to_vec()));
        }
        let source = MutSource(state.clone());
        let mut files = FilesState::new_with(&source);
        assert!(files.create_file(&source, "new.txt"));
        assert!(files.message().unwrap().contains("Created file /new.txt"));
        assert!(files.items().iter().any(|i| i.name == "new.txt"));
        assert!(!files.create_file(&source, "bad name"));
        assert!(files.message().unwrap().contains("Cannot create file"));
        assert!(!files.create_file(&source, "new.txt"));
        assert!(files.message().unwrap().contains("Already exists"));
        assert!(files.create_folder(&source, "work"));
        assert!(files.message().unwrap().contains("Created folder /work"));
        assert!(files.rename_item(&source, "/old.txt", "renamed.txt"));
        assert!(files.message().unwrap().contains("Renamed /old.txt to /renamed.txt"));
        assert!(files.items().iter().any(|i| i.name == "renamed.txt"));
        assert!(!files.rename_item(&source, "/renamed.txt", "../x"));
        assert!(files.message().unwrap().contains("Cannot rename"));
        assert!(!files.delete_item(&source, "/docs", true));
        assert!(files.message().unwrap().contains("Folder is not empty"));
        assert!(files.delete_item(&source, "/renamed.txt", false));
        assert!(files.message().unwrap().contains("Deleted /renamed.txt"));
        assert!(!files.delete_item(&source, "/", true));
        assert!(files.message().unwrap().contains("Cannot delete"));
        state.borrow_mut().rev += 1;
        assert!(files.auto_refresh(&source));
        assert!(!files.auto_refresh(&source));
    }

    #[test]
    fn path_helpers_are_stable() {
        assert_eq!(normalize_path(""), "/");
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(normalize_path("//docs//"), "/docs");
        assert_eq!(normalize_path("/a/b/../c"), "/a/c");
        assert_eq!(parent_path("/docs/a"), "/docs");
        assert_eq!(parent_path("/docs"), "/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(join_path("/", "x"), "/x");
        assert_eq!(join_path("/docs", "a"), "/docs/a");
        assert_eq!(join_path("/docs/", "/a"), "/docs/a");
    }

    #[test]
    fn go_up_from_a_missing_parent_falls_back_to_root() {
        let source = FakeSource::new();
        let mut state = FilesState::new_with(&source);
        assert!(state.open_dir(&source, "/docs"));
        // Simulate a source where /docs is open but its parent path can no
        // longer be listed by placing the state in a nested, removed folder.
        let mut deep = FakeSource::new();
        deep.dirs = vec![
            (String::from("/"), vec![entry("keep.txt", false, 1)]),
            (String::from("/a/b"), vec![]),
        ];
        let mut nested = FilesState::new();
        assert!(nested.open_dir(&deep, "/a/b"));
        // Remove /a but keep "/a/b" listable by rewriting cwd manually through
        // a source that lists /a/b yet not /a: use a dedicated wrapper.
        struct NoParent(FakeSource);
        impl Source for NoParent {
            fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
                if normalize_path(path) == "/a" {
                    return Err(String::from("Not found"));
                }
                self.0.list(path)
            }
            fn read(&self, path: &str) -> Result<Vec<u8>, String> {
                self.0.read(path)
            }
            fn stats(&self) -> Result<FsSummary, String> {
                self.0.stats()
            }
        }
        let broken = NoParent(deep);
        assert!(!nested.go_up(&broken));
        assert_eq!(nested.cwd(), "/");
        let message = nested.message().unwrap().to_string();
        assert!(message.contains("Cannot open /a"));
        assert!(message.contains("Showing /"));
        let names: Vec<&str> = nested.items().iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["keep.txt"]);
    }
}
