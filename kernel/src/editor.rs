//! Pure text editor buffer: lines, cursor, editing, undo and saving.
//!
//! The buffer stores logical lines without newline characters and a cursor as
//! a `(row, col)` pair, where `col` is a character index into the current
//! line. No framebuffer or hardware access is used, so it is host-testable.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::fs::{FileSystem, MAX_FILE_SIZE};

/// Largest file the editor will load or save (the AegisFS file limit).
pub const MAX_EDITOR_BYTES: usize = MAX_FILE_SIZE;
/// Maximum number of undo snapshots kept.
pub const UNDO_LIMIT: usize = 32;
/// Number of spaces inserted by one Tab key press.
pub const TAB_SPACES: usize = 4;

/// Errors from loading bytes into an editor buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The input is larger than [`MAX_EDITOR_BYTES`].
    TooLarge { bytes: usize },
}

impl core::fmt::Display for LoadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            LoadError::TooLarge { bytes } => write!(
                f,
                "File is larger than the 64 KiB editor limit ({} bytes)",
                bytes
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
    modified: bool,
}

/// Editable text buffer with a character cursor and a small undo stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorBuffer {
    lines: Vec<String>,
    row: usize,
    col: usize,
    modified: bool,
    undo: Vec<Snapshot>,
}

impl Default for EditorBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorBuffer {
    /// Creates an empty buffer with one empty line and the cursor at `(0, 0)`.
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            modified: false,
            undo: Vec::new(),
        }
    }

    /// Builds a buffer from text split on `\n`.
    ///
    /// A trailing newline leaves a final empty line, so [`Self::text`] is the
    /// exact inverse. The cursor starts at `(0, 0)` and `modified` is false.
    pub fn from_text(text: &str) -> Self {
        let lines: Vec<String> = text.split('\n').map(String::from).collect();
        Self {
            lines,
            row: 0,
            col: 0,
            modified: false,
            undo: Vec::new(),
        }
    }

    /// Decodes bytes as UTF-8 (lossy) and refuses inputs over the 64 KiB limit.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LoadError> {
        if bytes.len() > MAX_EDITOR_BYTES {
            return Err(LoadError::TooLarge { bytes: bytes.len() });
        }
        let text = String::from_utf8_lossy(bytes);
        Ok(Self::from_text(&text))
    }

    /// Returns the buffer contents with lines joined by `\n`.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Returns the size of [`Self::text`] in bytes.
    pub fn len_bytes(&self) -> usize {
        let newlines = self.lines.len().saturating_sub(1);
        self.lines
            .iter()
            .map(|line| line.len())
            .sum::<usize>()
            .saturating_add(newlines)
    }

    /// Returns the logical lines.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Returns the cursor as `(row, col)`, with `col` in characters.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// True when the buffer has unsaved edits.
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// Clears the modified flag (used after a successful save).
    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    /// Moves the cursor to the end of the last line.
    pub fn cursor_to_end(&mut self) {
        self.row = self.lines.len().saturating_sub(1);
        self.col = self.lines[self.row].chars().count();
    }

    /// Inserts one printable ASCII character at the cursor.
    ///
    /// Returns false and leaves the buffer unchanged for control characters or
    /// when the edit would exceed the 64 KiB limit.
    pub fn insert_char(&mut self, c: char) -> bool {
        if !(' '..='~').contains(&c) {
            return false;
        }
        if self.len_bytes() + c.len_utf8() > MAX_EDITOR_BYTES {
            return false;
        }
        let byte = self.char_to_byte(self.row, self.col);
        self.push_undo();
        self.lines[self.row].insert(byte, c);
        self.col += 1;
        self.modified = true;
        true
    }

    /// Splits the current line at the cursor and moves to the new line.
    pub fn insert_newline(&mut self) -> bool {
        if self.len_bytes() + 1 > MAX_EDITOR_BYTES {
            return false;
        }
        let byte = self.char_to_byte(self.row, self.col);
        self.push_undo();
        let tail = self.lines[self.row].split_off(byte);
        self.lines.insert(self.row + 1, tail);
        self.row += 1;
        self.col = 0;
        self.modified = true;
        true
    }

    /// Inserts [`TAB_SPACES`] spaces at the cursor.
    pub fn insert_tab(&mut self) -> bool {
        if self.len_bytes() + TAB_SPACES > MAX_EDITOR_BYTES {
            return false;
        }
        let byte = self.char_to_byte(self.row, self.col);
        self.push_undo();
        for offset in 0..TAB_SPACES {
            self.lines[self.row].insert(byte + offset, ' ');
        }
        self.col += TAB_SPACES;
        self.modified = true;
        true
    }

    /// Deletes the character before the cursor, or joins with the previous line.
    pub fn backspace(&mut self) -> bool {
        if self.col > 0 {
            let start = self.char_to_byte(self.row, self.col - 1);
            let end = self.char_to_byte(self.row, self.col);
            self.push_undo();
            self.lines[self.row].replace_range(start..end, "");
            self.col -= 1;
            self.modified = true;
            true
        } else if self.row > 0 {
            self.push_undo();
            let current = self.lines.remove(self.row);
            let prev = self.row - 1;
            self.col = self.lines[prev].chars().count();
            self.lines[prev].push_str(&current);
            self.row = prev;
            self.modified = true;
            true
        } else {
            false
        }
    }

    /// Deletes the character at the cursor, or joins the next line into this one.
    pub fn delete(&mut self) -> bool {
        let line_len = self.lines[self.row].chars().count();
        if self.col < line_len {
            let start = self.char_to_byte(self.row, self.col);
            let end = self.char_to_byte(self.row, self.col + 1);
            self.push_undo();
            self.lines[self.row].replace_range(start..end, "");
            self.modified = true;
            true
        } else if self.row + 1 < self.lines.len() {
            self.push_undo();
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
            self.modified = true;
            true
        } else {
            false
        }
    }

    /// Moves the cursor one character left, wrapping to the previous line end.
    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].chars().count();
        }
    }

    /// Moves the cursor one character right, wrapping to the next line start.
    pub fn move_right(&mut self) {
        let line_len = self.lines[self.row].chars().count();
        if self.col < line_len {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    /// Moves the cursor up one line, clamping the column to the line length.
    pub fn move_up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(self.lines[self.row].chars().count());
        }
    }

    /// Moves the cursor down one line, clamping the column to the line length.
    pub fn move_down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(self.lines[self.row].chars().count());
        }
    }

    /// Moves the cursor to the start of the current line.
    pub fn move_home(&mut self) {
        self.col = 0;
    }

    /// Moves the cursor to the end of the current line.
    pub fn move_end(&mut self) {
        self.col = self.lines[self.row].chars().count();
    }

    /// Moves the cursor up by `rows` lines, clamping the column.
    pub fn move_page_up(&mut self, rows: usize) {
        self.row = self.row.saturating_sub(rows);
        self.col = self.col.min(self.lines[self.row].chars().count());
    }

    /// Moves the cursor down by `rows` lines, clamping the column.
    pub fn move_page_down(&mut self, rows: usize) {
        self.row = (self.row + rows).min(self.lines.len() - 1);
        self.col = self.col.min(self.lines[self.row].chars().count());
    }

    /// Restores the last undo snapshot. Returns false when nothing is left.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(snapshot) => {
                self.lines = snapshot.lines;
                self.row = snapshot.row;
                self.col = snapshot.col;
                self.modified = snapshot.modified;
                true
            }
            None => false,
        }
    }

    /// True when an undo snapshot is available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    fn push_undo(&mut self) {
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
            modified: self.modified,
        });
    }

    /// Case-insensitive ASCII find: every non-overlapping match as
    /// `(row, char_column)`, in document order.
    pub fn find_matches(&self, needle: &str) -> Vec<(usize, usize)> {
        find_matches_in(&self.lines, needle)
    }

    /// Moves the cursor to 1-based line `line` (column 0). Returns false when
    /// the line number is 0 or past the last line.
    pub fn goto_line(&mut self, line: usize) -> bool {
        if line == 0 || line > self.lines.len() {
            return false;
        }
        self.row = line - 1;
        self.col = 0;
        true
    }

    /// Converts a character column on `row` to a byte offset in that line.
    fn char_to_byte(&self, row: usize, col: usize) -> usize {
        self.lines[row]
            .char_indices()
            .nth(col)
            .map(|(byte, _)| byte)
            .unwrap_or(self.lines[row].len())
    }
}

/// Case-insensitive ASCII search over lines. Returns `(row, char_column)` for
/// each non-overlapping match.
pub fn find_matches_in(lines: &[String], needle: &str) -> Vec<(usize, usize)> {
    let mut matches = Vec::new();
    if needle.is_empty() {
        return matches;
    }
    let lower_needle = needle.to_ascii_lowercase();
    for (row, line) in lines.iter().enumerate() {
        let lower_line = line.to_ascii_lowercase();
        let mut from = 0usize;
        while let Some(offset) = lower_line[from..].find(&lower_needle) {
            let byte = from + offset;
            let col = line[..byte].chars().count();
            matches.push((row, col));
            from = byte + lower_needle.len();
            if from >= lower_line.len() {
                break;
            }
        }
    }
    matches
}

/// Returns the next match after `(row, col)`, wrapping to the first match.
/// With `from_start` it returns the first match at or after the cursor, or the
/// first match overall.
pub fn next_match(
    matches: &[(usize, usize)],
    row: usize,
    col: usize,
    from_start: bool,
) -> Option<(usize, usize)> {
    if matches.is_empty() {
        return None;
    }
    if from_start {
        return matches
            .iter()
            .copied()
            .find(|(r, c)| (*r, *c) >= (row, col))
            .or_else(|| matches.first().copied());
    }
    matches
        .iter()
        .copied()
        .find(|(r, c)| (*r, *c) > (row, col))
        .or_else(|| matches.first().copied())
}

/// Validates a path typed into Save As. It must be absolute, contain only
/// simple names (`A-Z a-z 0-9 . _ -`), and have no `.` or `..` parts.
pub fn validate_save_as(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(String::from("Path is empty"));
    }
    if !trimmed.starts_with('/') {
        return Err(String::from("Path must start with /"));
    }
    if trimmed.len() > 200 {
        return Err(String::from("Path is too long"));
    }
    if trimmed.ends_with('/') {
        return Err(String::from("Path is a folder, not a file"));
    }
    let mut count = 0usize;
    for part in trimmed.split('/') {
        if part.is_empty() {
            continue;
        }
        let valid = part != "."
            && part != ".."
            && part.len() <= 64
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
        if !valid {
            return Err(format!("Invalid name in path: {}", part));
        }
        count += 1;
    }
    if count == 0 {
        return Err(String::from("Path is a folder, not a file"));
    }
    Ok(String::from(trimmed))
}

/// Checks whether a save may proceed. Read-only files always refuse.
pub fn check_save(text_len: usize, read_only: bool) -> Result<(), String> {
    if read_only {
        return Err(String::from(
            "File is read-only: saving is refused. Use Save As (Ctrl+Shift+S) to save a copy.",
        ));
    }
    if text_len > MAX_EDITOR_BYTES {
        return Err(format!(
            "File is larger than the 64 KiB limit ({} bytes)",
            text_len
        ));
    }
    Ok(())
}

/// Saves `text` to `path` through the in-memory AegisFS.
///
/// Refuses text over the 64 KiB limit before touching the filesystem, so an
/// existing file is never corrupted by an oversized buffer.
pub fn save_text(fs: &mut FileSystem, path: &str, text: &str) -> Result<usize, String> {
    if text.len() > MAX_EDITOR_BYTES {
        return Err(format!(
            "File is larger than the 64 KiB limit ({} bytes)",
            text.len()
        ));
    }
    fs.write_file(path, text.as_bytes())
        .map(|_| text.len())
        .map_err(|e| format!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_buffer_is_empty_and_unmodified() {
        let mut buf = EditorBuffer::new();
        assert_eq!(buf.lines(), &[String::new()]);
        assert_eq!(buf.text(), "");
        assert_eq!(buf.len_bytes(), 0);
        assert_eq!(buf.cursor(), (0, 0));
        assert!(!buf.is_modified());
        assert!(!buf.can_undo());
        assert_eq!(buf.undo(), false);
    }

    #[test]
    fn from_text_and_text_round_trip() {
        for text in ["", "hello", "hello\nworld", "a\n\nb", "trailing\n"] {
            let buf = EditorBuffer::from_text(text);
            assert_eq!(buf.text(), text);
            assert_eq!(buf.len_bytes(), text.len());
            assert!(!buf.is_modified());
        }
        assert_eq!(EditorBuffer::from_text("").lines().len(), 1);
        assert_eq!(EditorBuffer::from_text("trailing\n").lines().len(), 2);
        assert_eq!(EditorBuffer::from_text("trailing\n").lines()[1], "");
    }

    #[test]
    fn from_bytes_accepts_valid_and_lossy_input() {
        let buf = EditorBuffer::from_bytes(b"hi\xffthere").unwrap();
        assert_eq!(buf.text(), "hi\u{fffd}there");
        let empty = EditorBuffer::from_bytes(b"").unwrap();
        assert_eq!(empty.lines(), &[String::new()]);
    }

    #[test]
    fn insert_chars_and_newline() {
        let mut buf = EditorBuffer::new();
        for c in "hello".chars() {
            assert!(buf.insert_char(c));
        }
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.cursor(), (0, 5));
        assert!(buf.insert_newline());
        assert_eq!(buf.cursor(), (1, 0));
        for c in "world".chars() {
            assert!(buf.insert_char(c));
        }
        assert_eq!(buf.text(), "hello\nworld");
        assert_eq!(buf.cursor(), (1, 5));
        assert!(buf.is_modified());
        // Inserting at the cursor in the middle of a line.
        buf.move_home();
        assert!(buf.insert_char('>'));
        assert_eq!(buf.lines()[1], ">world");
        assert_eq!(buf.cursor(), (1, 1));
        // Non-printable characters are refused.
        assert!(!buf.insert_char('\n'));
        assert!(!buf.insert_char('\u{7f}'));
        assert!(!buf.insert_char('é'));
    }

    #[test]
    fn newline_splits_current_line_at_cursor() {
        let mut buf = EditorBuffer::from_text("abcdef");
        buf.move_right();
        buf.move_right();
        assert!(buf.insert_newline());
        assert_eq!(buf.text(), "ab\ncdef");
        assert_eq!(buf.cursor(), (1, 0));
    }

    #[test]
    fn backspace_removes_chars_and_joins_lines() {
        let mut buf = EditorBuffer::from_text("ab\ncd");
        buf.move_down();
        buf.move_end();
        assert!(buf.backspace());
        assert_eq!(buf.text(), "ab\nc");
        assert_eq!(buf.cursor(), (1, 1));
        assert!(buf.backspace());
        assert_eq!(buf.text(), "ab\n");
        assert_eq!(buf.cursor(), (1, 0));
        assert!(buf.backspace());
        assert_eq!(buf.text(), "ab");
        assert_eq!(buf.cursor(), (0, 2));
        assert!(buf.backspace());
        assert!(buf.backspace());
        assert_eq!(buf.text(), "");
        assert_eq!(buf.cursor(), (0, 0));
        assert!(!buf.backspace());
        assert!(buf.is_modified());
    }

    #[test]
    fn delete_removes_forward_and_joins_next_line() {
        let mut buf = EditorBuffer::from_text("abc\ndef");
        assert!(buf.delete());
        assert_eq!(buf.text(), "bc\ndef");
        assert_eq!(buf.cursor(), (0, 0));
        buf.move_right();
        buf.move_right();
        assert_eq!(buf.cursor(), (0, 2));
        assert!(buf.delete());
        assert_eq!(buf.text(), "bcdef");
        assert_eq!(buf.cursor(), (0, 2));
        buf.move_end();
        assert!(!buf.delete());
        assert_eq!(buf.text(), "bcdef");
    }

    #[test]
    fn cursor_moves_across_lines_and_clamps_columns() {
        let mut buf = EditorBuffer::from_text("long line\nx\n\nyz");
        buf.move_right();
        buf.move_right();
        buf.move_right();
        assert_eq!(buf.cursor(), (0, 3));
        // Down clamps the column to the short line.
        buf.move_down();
        assert_eq!(buf.cursor(), (1, 1));
        buf.move_down();
        assert_eq!(buf.cursor(), (2, 0));
        buf.move_up();
        assert_eq!(buf.cursor(), (1, 0));
        buf.move_up();
        assert_eq!(buf.cursor(), (0, 0));
        // Left at column 0 wraps to the previous line end.
        buf.move_down();
        buf.move_left();
        assert_eq!(buf.cursor(), (0, 9));
        // Right at line end wraps to the next line start.
        buf.move_right();
        assert_eq!(buf.cursor(), (1, 0));
        buf.move_end();
        assert_eq!(buf.cursor(), (1, 1));
        buf.move_right();
        assert_eq!(buf.cursor(), (2, 0));
        assert_eq!(buf.text(), "long line\nx\n\nyz");
    }

    #[test]
    fn home_end_and_pages() {
        let mut lines = Vec::new();
        for i in 0..12 {
            lines.push(format!("line {i}"));
        }
        let text = lines.join("\n");
        let mut buf = EditorBuffer::from_text(&text);
        buf.move_end();
        buf.move_home();
        assert_eq!(buf.cursor(), (0, 0));
        buf.move_end();
        assert_eq!(buf.cursor(), (0, 6));
        buf.move_page_down(5);
        assert_eq!(buf.cursor(), (5, 6));
        buf.move_page_down(100);
        assert_eq!(buf.cursor(), (11, 6));
        buf.move_page_up(3);
        assert_eq!(buf.cursor(), (8, 6));
        buf.move_page_up(100);
        assert_eq!(buf.cursor(), (0, 6));
        buf.move_down();
        buf.move_down();
        buf.move_end();
        // Moving up from a short line clamps the column.
        let mut short = EditorBuffer::from_text("abcdef\nx");
        short.move_down();
        short.move_end();
        short.move_up();
        assert_eq!(short.cursor(), (0, 1));
        short.cursor_to_end();
        assert_eq!(short.cursor(), (1, 1));
    }

    #[test]
    fn tab_inserts_spaces() {
        let mut buf = EditorBuffer::from_text("ab");
        buf.move_end();
        assert!(buf.insert_tab());
        assert_eq!(buf.text(), "ab    ");
        assert_eq!(buf.cursor(), (0, 6));
        assert_eq!(TAB_SPACES, 4);
        buf.move_home();
        assert!(buf.insert_tab());
        assert_eq!(buf.text(), "    ab    ");
        assert_eq!(buf.cursor(), (0, 4));
    }

    #[test]
    fn undo_steps_back_and_restores_modified_flag() {
        let mut buf = EditorBuffer::new();
        for c in "abc".chars() {
            assert!(buf.insert_char(c));
        }
        assert!(buf.is_modified());
        buf.mark_saved();
        assert!(!buf.is_modified());
        assert!(buf.insert_newline());
        for c in "de".chars() {
            assert!(buf.insert_char(c));
        }
        assert_eq!(buf.text(), "abc\nde");
        assert!(buf.backspace());
        assert!(buf.insert_tab());
        assert_eq!(buf.text(), "abc\nd    ");
        // Undo at least five steps.
        assert!(buf.undo());
        assert_eq!(buf.text(), "abc\nd");
        assert!(buf.undo());
        assert_eq!(buf.text(), "abc\nde");
        assert!(buf.undo());
        assert_eq!(buf.text(), "abc\nd");
        assert!(buf.undo());
        assert_eq!(buf.text(), "abc\n");
        assert!(buf.undo());
        assert_eq!(buf.text(), "abc");
        assert_eq!(buf.cursor(), (0, 3));
        // Back at the saved text: modified is false again.
        assert!(!buf.is_modified());
        assert!(buf.can_undo());
        // Earlier steps still undo back to the empty buffer.
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab");
        assert!(buf.undo());
        assert_eq!(buf.text(), "a");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(!buf.can_undo());
        assert!(!buf.undo());
    }

    #[test]
    fn undo_stack_is_capped() {
        let mut buf = EditorBuffer::new();
        for _ in 0..(UNDO_LIMIT + 10) {
            assert!(buf.insert_char('x'));
        }
        let mut steps = 0;
        while buf.undo() {
            steps += 1;
        }
        assert_eq!(steps, UNDO_LIMIT);
        assert_eq!(buf.text(), "xxxxxxxxxx");
    }

    #[test]
    fn failed_edits_do_not_change_buffer_or_undo() {
        let mut buf = EditorBuffer::from_text("abc");
        buf.move_end();
        // A control character is refused without a snapshot.
        assert!(!buf.insert_char('\t'));
        assert!(!buf.can_undo());
        assert_eq!(buf.text(), "abc");
    }

    #[test]
    fn find_is_case_insensitive_and_counts_matches() {
        let buf = EditorBuffer::from_text("Rust rust RUST\nno match\nTrust rust");
        let matches = buf.find_matches("rust");
        assert_eq!(matches, vec![(0, 0), (0, 5), (0, 10), (2, 1), (2, 6)]);
        assert_eq!(next_match(&matches, 0, 0, true), Some((0, 0)));
        assert_eq!(next_match(&matches, 0, 2, true), Some((0, 5)));
        assert_eq!(next_match(&matches, 0, 10, false), Some((2, 1)));
        assert_eq!(next_match(&matches, 2, 6, false), Some((0, 0)));
        assert!(buf.find_matches("").is_empty());
        assert!(buf.find_matches("zzz").is_empty());
        assert_eq!(next_match(&[], 0, 0, true), None);
        let unicode = EditorBuffer::from_text("\u{20ac}abc ABC");
        assert_eq!(unicode.find_matches("abc"), vec![(0, 1), (0, 5)]);
    }

    #[test]
    fn goto_line_moves_or_refuses() {
        let mut buf = EditorBuffer::from_text("one\ntwo\nthree");
        assert!(buf.goto_line(3));
        assert_eq!(buf.cursor(), (2, 0));
        assert!(buf.goto_line(2));
        assert_eq!(buf.cursor(), (1, 0));
        assert!(!buf.goto_line(0));
        assert!(!buf.goto_line(4));
        assert_eq!(buf.cursor(), (1, 0));
    }

    #[test]
    fn save_as_path_validation() {
        assert_eq!(validate_save_as(" /docs/new.txt ").unwrap(), "/docs/new.txt");
        assert_eq!(validate_save_as("/a_b-c.1").unwrap(), "/a_b-c.1");
        assert!(validate_save_as("").unwrap_err().contains("empty"));
        assert!(validate_save_as("a.txt").unwrap_err().contains("start with /"));
        assert!(validate_save_as("/").unwrap_err().contains("folder"));
        assert!(validate_save_as("/docs/").unwrap_err().contains("folder"));
        assert!(validate_save_as("/a/../b").unwrap_err().contains("Invalid name"));
        assert!(validate_save_as("/bad!name").unwrap_err().contains("Invalid name"));
        assert!(validate_save_as("/a b").unwrap_err().contains("Invalid name"));
        assert!(validate_save_as(&format!("/{}", "x".repeat(65))).is_err());
    }

    #[test]
    fn read_only_and_oversized_saves_are_refused() {
        assert!(check_save(5, false).is_ok());
        let err = check_save(5, true).unwrap_err();
        assert!(err.contains("read-only"));
        assert!(err.contains("refused"));
        let big = check_save(MAX_EDITOR_BYTES + 1, false).unwrap_err();
        assert!(big.contains("64 KiB"));
        assert!(check_save(MAX_EDITOR_BYTES, false).is_ok());
    }

    #[test]
    fn save_through_aegisfs() {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        let bytes = save_text(&mut fs, "/docs/a.txt", "hello\nworld").unwrap();
        assert_eq!(bytes, 11);
        assert_eq!(fs.read_file("/docs/a.txt").unwrap(), b"hello\nworld");
        // Overwrite an existing file.
        assert_eq!(save_text(&mut fs, "/docs/a.txt", "new").unwrap(), 3);
        assert_eq!(fs.read_file("/docs/a.txt").unwrap(), b"new");
        // Empty file.
        assert_eq!(save_text(&mut fs, "/empty.txt", "").unwrap(), 0);
        assert_eq!(fs.read_file("/empty.txt").unwrap(), b"");
        // Bad name and missing folder give clear errors.
        let err = save_text(&mut fs, "/bad!name", "x").unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(err, "Invalid name");
        let missing = save_text(&mut fs, "/nope/x.txt", "x").unwrap_err();
        assert_eq!(missing, "Not found");
        let no_slash = save_text(&mut fs, "x.txt", "x").unwrap_err();
        assert!(!no_slash.is_empty());
    }

    #[test]
    fn from_bytes_refuses_files_over_the_limit() {
        let exactly = vec![b'a'; MAX_EDITOR_BYTES];
        let buf = EditorBuffer::from_bytes(&exactly).unwrap();
        assert_eq!(buf.len_bytes(), MAX_EDITOR_BYTES);
        assert_eq!(buf.lines().len(), 1);

        let too_big = vec![b'a'; MAX_EDITOR_BYTES + 1];
        assert_eq!(
            EditorBuffer::from_bytes(&too_big),
            Err(LoadError::TooLarge {
                bytes: MAX_EDITOR_BYTES + 1
            })
        );
        let msg = format!("{}", LoadError::TooLarge { bytes: 70000 });
        assert!(msg.contains("64 KiB"));
        assert!(msg.contains("70000"));
    }

    #[test]
    fn edits_over_the_limit_are_refused_without_change() {
        // A buffer at exactly the limit refuses every edit that adds bytes.
        let mut buf = EditorBuffer::from_bytes(&vec![b'a'; MAX_EDITOR_BYTES]).unwrap();
        buf.cursor_to_end();
        assert_eq!(buf.len_bytes(), MAX_EDITOR_BYTES);
        assert!(!buf.insert_char('x'));
        assert!(!buf.insert_newline());
        assert!(!buf.insert_tab());
        assert_eq!(buf.len_bytes(), MAX_EDITOR_BYTES);
        assert_eq!(buf.lines().len(), 1);
        assert!(!buf.is_modified());
        // Refused edits push no undo snapshot.
        assert!(!buf.can_undo());
        // Backspace still works at the limit and makes room for one char.
        assert!(buf.backspace());
        assert_eq!(buf.len_bytes(), MAX_EDITOR_BYTES - 1);
        assert!(buf.insert_char('b'));
        assert_eq!(buf.len_bytes(), MAX_EDITOR_BYTES);
        // A buffer one byte below the limit accepts one char, then refuses.
        let mut one_below = EditorBuffer::from_bytes(&vec![b'a'; MAX_EDITOR_BYTES - 1]).unwrap();
        one_below.cursor_to_end();
        assert!(one_below.insert_char('b'));
        assert_eq!(one_below.len_bytes(), MAX_EDITOR_BYTES);
        assert!(!one_below.insert_char('c'));
        assert!(!one_below.insert_newline());
        assert!(!one_below.insert_tab());
        // A newline fits when one byte is free, even in the middle of a line.
        let mut room = EditorBuffer::from_bytes(&vec![b'a'; MAX_EDITOR_BYTES - 1]).unwrap();
        assert!(room.insert_newline());
        assert_eq!(room.len_bytes(), MAX_EDITOR_BYTES);
        assert_eq!(room.lines().len(), 2);
    }

    #[test]
    fn save_refuses_oversized_text_and_keeps_the_file() {
        let mut fs = FileSystem::new();
        save_text(&mut fs, "/keep.txt", "safe").unwrap();
        let big = "a".repeat(MAX_EDITOR_BYTES + 1);
        let err = save_text(&mut fs, "/keep.txt", &big).unwrap_err();
        assert!(err.contains("64 KiB"));
        assert_eq!(fs.read_file("/keep.txt").unwrap(), b"safe");
        // Exactly the limit is accepted.
        let exact = "b".repeat(MAX_EDITOR_BYTES);
        assert_eq!(save_text(&mut fs, "/exact.txt", &exact).unwrap(), MAX_EDITOR_BYTES);
        assert_eq!(fs.read_file("/exact.txt").unwrap().len(), MAX_EDITOR_BYTES);
    }

    #[test]
    fn modified_flag_tracks_edits_and_saves() {
        let mut buf = EditorBuffer::from_text("hello");
        assert!(!buf.is_modified());
        buf.move_end();
        assert!(buf.insert_char('!'));
        assert!(buf.is_modified());
        buf.mark_saved();
        assert!(!buf.is_modified());
        assert!(buf.insert_newline());
        assert!(buf.is_modified());
        // Movement never modifies.
        buf.move_up();
        buf.move_home();
        assert!(buf.is_modified());
        // Undo all the way back to the saved text clears modified.
        assert!(buf.undo());
        assert!(!buf.is_modified());
        assert_eq!(buf.text(), "hello!");
    }
}
