//! Pure terminal app state: line editing, scrollback, wrapping and display
//! row layout. No framebuffer or hardware access, so it is host-testable.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Maximum number of logical lines kept in the terminal scrollback.
pub const SCROLLBACK_LINES: usize = 500;
/// Default shell-like prompt shown before the input line.
pub const DEFAULT_PROMPT: &str = "aegis>";

/// Splits one logical line into visual chunks of at most `cols` characters.
///
/// An empty line produces one empty chunk. When `text` is non-empty and its
/// character count is an exact multiple of `cols`, one extra empty chunk is
/// appended so a cursor can sit after the last character.
pub fn wrap_text(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(1);
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let end = (start + cols).min(chars.len());
        out.push(chars[start..end].iter().collect());
        start = end;
    }
    if chars.len() % cols == 0 {
        out.push(String::new());
    }
    out
}

/// Returns a short refusal message for commands that switch display modes.
///
/// `gui` and `clear` are handled by the text shell and the desktop loop, not
/// by the Terminal app.
pub fn refuse_command(line: &str) -> Option<&'static str> {
    let name = line
        .trim_start_matches(|c: char| c == ' ' || c == '\t')
        .split(|c: char| c == ' ' || c == '\t')
        .next()
        .unwrap_or("");
    if name.eq_ignore_ascii_case("gui") {
        Some("'gui' is not available in the Terminal. Press Esc to return to the shell.")
    } else if name.eq_ignore_ascii_case("clear") {
        Some("'clear' is not available in the Terminal.")
    } else {
        None
    }
}

/// State of one Terminal window.
pub struct Terminal {
    lines: Vec<String>,
    input: String,
    scroll: usize,
    prompt: String,
}

impl Terminal {
    pub fn new() -> Self {
        Self::with_prompt(DEFAULT_PROMPT)
    }

    pub fn with_prompt(prompt: &str) -> Self {
        Self {
            lines: Vec::new(),
            input: String::new(),
            scroll: 0,
            prompt: String::from(prompt),
        }
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// Completed logical lines: submitted prompt lines and command output.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Current, not yet submitted input line (without the prompt).
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Rows scrolled up from the bottom; 0 means following the input line.
    pub fn scroll_offset(&self) -> usize {
        self.scroll
    }

    /// Adds one printable ASCII character to the input line.
    pub fn push_char(&mut self, c: char) {
        if c.is_ascii() && (0x20..=0x7e).contains(&(c as u32)) {
            self.input.push(c);
            self.scroll = 0;
        }
    }

    /// Removes the last input character. Returns true when one was removed.
    pub fn backspace(&mut self) -> bool {
        if self.input.pop().is_some() {
            self.scroll = 0;
            true
        } else {
            false
        }
    }

    /// Submits the input line: echoes `prompt input` into the scrollback,
    /// clears the input and returns the typed command.
    pub fn submit(&mut self) -> String {
        let echo = format!("{} {}", self.prompt, self.input);
        self.push_line(&echo);
        let command = core::mem::take(&mut self.input);
        self.scroll = 0;
        command
    }

    fn push_capped(&mut self, line: String) {
        self.lines.push(line);
        if self.lines.len() > SCROLLBACK_LINES {
            let excess = self.lines.len() - SCROLLBACK_LINES;
            self.lines.drain(0..excess);
        }
    }

    /// Adds one logical line to the scrollback, dropping the oldest lines when
    /// the scrollback is full, and resets scrolling to the bottom.
    pub fn push_line(&mut self, line: &str) {
        self.push_capped(String::from(line));
        self.scroll = 0;
    }

    /// Appends command output. Text is split on newlines, a trailing carriage
    /// return is stripped from each line, and a trailing newline does not add
    /// an extra empty line. Empty text does nothing.
    pub fn append_output(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut parts: Vec<&str> = text.split('\n').collect();
        if text.ends_with('\n') {
            parts.pop();
        }
        for part in parts {
            let line = part.strip_suffix('\r').unwrap_or(part);
            self.push_capped(String::from(line));
        }
        self.scroll = 0;
    }

    fn content_visual(&self, cols: usize) -> Vec<String> {
        let cols = cols.max(1);
        let mut content = Vec::new();
        for line in &self.lines {
            content.extend(wrap_text(line, cols));
        }
        let input_display = format!("{} {}", self.prompt, self.input);
        content.extend(wrap_text(&input_display, cols));
        content
    }

    /// Largest useful scroll offset for the given grid size.
    pub fn max_scroll(&self, cols: usize, rows: usize) -> usize {
        let total = self.content_visual(cols).len();
        total.saturating_sub(rows)
    }

    /// Scrolls the view up by one visual row. Returns true when it changed.
    pub fn scroll_up(&mut self, cols: usize, rows: usize) -> bool {
        let max = self.max_scroll(cols, rows);
        if self.scroll < max {
            self.scroll += 1;
            true
        } else {
            false
        }
    }

    /// Scrolls the view down by one visual row. Returns true when it changed.
    pub fn scroll_down(&mut self, cols: usize, rows: usize) -> bool {
        if self.scroll > 0 {
            self.scroll = (self.scroll - 1).min(self.max_scroll(cols, rows));
            true
        } else {
            false
        }
    }

    /// Scrolls up by one page (one screen height). Returns true on change.
    pub fn scroll_page_up(&mut self, cols: usize, rows: usize) -> bool {
        let page = rows.max(1);
        let max = self.max_scroll(cols, rows);
        let next = self.scroll.saturating_add(page).min(max);
        if next != self.scroll {
            self.scroll = next;
            true
        } else {
            false
        }
    }

    /// Scrolls down by one page. Returns true on change.
    pub fn scroll_page_down(&mut self, cols: usize, rows: usize) -> bool {
        let page = rows.max(1);
        let next = self.scroll.saturating_sub(page).min(self.max_scroll(cols, rows));
        if next != self.scroll {
            self.scroll = next;
            true
        } else {
            false
        }
    }

    /// Returns exactly `rows` visual rows of at most `cols` characters.
    ///
    /// Content is bottom-aligned when it fits (leading empty rows), and
    /// scrolled up by the clamped scroll offset otherwise.
    pub fn visible_rows(&self, cols: usize, rows: usize) -> Vec<String> {
        if rows == 0 {
            return Vec::new();
        }
        let cols = cols.max(1);
        let content = self.content_visual(cols);
        let total = content.len();
        let scroll = self.scroll.min(total.saturating_sub(rows));
        let top_pad = rows.saturating_sub(total);
        let start = total.saturating_sub(rows.saturating_add(scroll));
        let mut out = Vec::with_capacity(rows);
        for row in 0..rows {
            let index = start as isize + row as isize - top_pad as isize;
            if index >= 0 && (index as usize) < total {
                out.push(content[index as usize].clone());
            } else {
                out.push(String::new());
            }
        }
        out
    }

    /// Screen position `(row, col)` of the input cursor for the current grid
    /// size, or `None` when the input line is scrolled out of view.
    pub fn cursor_position(&self, cols: usize, rows: usize) -> Option<(usize, usize)> {
        if rows == 0 {
            return None;
        }
        let cols = cols.max(1);
        let content = self.content_visual(cols);
        let total = content.len();
        if total == 0 {
            return None;
        }
        let scroll = self.scroll.min(total.saturating_sub(rows));
        let top_pad = rows.saturating_sub(total);
        let start = total.saturating_sub(rows.saturating_add(scroll));
        let input_display = format!("{} {}", self.prompt, self.input);
        let input_chunks = wrap_text(&input_display, cols);
        let last_chunk = input_chunks.last()?;
        let input_index = total - 1;
        let row_signed = input_index as isize + top_pad as isize - start as isize;
        if row_signed < 0 || row_signed as usize >= rows {
            return None;
        }
        Some((row_signed as usize, last_chunk.chars().count()))
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_editing_push_backspace_and_submit() {
        let mut term = Terminal::new();
        assert_eq!(term.prompt(), "aegis>");
        for c in "heXlo".chars() {
            term.push_char(c);
        }
        assert_eq!(term.input(), "heXlo");
        assert!(term.backspace());
        assert_eq!(term.input(), "heXl");
        term.push_char('o');
        assert_eq!(term.input(), "heXlo");
        // Non-printable characters are ignored.
        term.push_char('\n');
        term.push_char('\t');
        term.push_char('\u{00e9}');
        assert_eq!(term.input(), "heXlo");

        let command = term.submit();
        assert_eq!(command, "heXlo");
        assert_eq!(term.input(), "");
        assert_eq!(term.lines(), &["aegis> heXlo".to_string()]);
        assert!(!term.backspace());
    }

    #[test]
    fn submit_of_empty_line_keeps_the_prompt_line() {
        let mut term = Terminal::with_prompt("aegis /docs>");
        let command = term.submit();
        assert_eq!(command, "");
        assert_eq!(term.lines(), &["aegis /docs> ".to_string()]);
    }

    #[test]
    fn scrollback_keeps_the_newest_lines_and_is_at_least_two_hundred() {
        assert!(SCROLLBACK_LINES >= 200);
        let mut term = Terminal::new();
        for index in 0..(SCROLLBACK_LINES + 120) {
            term.push_line(&format!("line {}", index));
        }
        assert_eq!(term.lines().len(), SCROLLBACK_LINES);
        assert_eq!(
            term.lines().first().map(String::as_str),
            Some("line 120")
        );
        assert_eq!(
            term.lines().last().map(String::as_str),
            Some(&format!("line {}", SCROLLBACK_LINES + 119)[..])
        );
    }

    #[test]
    fn append_output_handles_newlines_and_carriage_returns() {
        let mut term = Terminal::new();
        term.append_output("");
        assert!(term.lines().is_empty());
        term.append_output("first\nsecond\n");
        assert_eq!(term.lines(), &["first".to_string(), "second".to_string()]);
        term.append_output("third\r\nfourth");
        assert_eq!(
            term.lines(),
            &[
                "first".to_string(),
                "second".to_string(),
                "third".to_string(),
                "fourth".to_string()
            ]
        );
        term.append_output("\n");
        assert_eq!(term.lines().last().map(String::as_str), Some(""));
    }

    #[test]
    fn scrolling_clamps_and_pages() {
        let mut term = Terminal::new();
        for index in 0..30 {
            term.push_line(&format!("line {}", index));
        }
        // 30 lines + 1 input line = 31 visual rows, 10 visible -> max 21.
        assert_eq!(term.max_scroll(20, 10), 21);
        assert!(!term.scroll_down(20, 10));
        for _ in 0..21 {
            assert!(term.scroll_up(20, 10));
        }
        assert_eq!(term.scroll_offset(), 21);
        assert!(!term.scroll_up(20, 10));
        let rows = term.visible_rows(20, 10);
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], "line 0");
        assert_eq!(rows[9], "line 9");

        assert!(term.scroll_page_down(20, 10));
        assert_eq!(term.scroll_offset(), 11);
        assert!(term.scroll_page_down(20, 10));
        assert_eq!(term.scroll_offset(), 1);
        assert!(term.scroll_down(20, 10));
        assert_eq!(term.scroll_offset(), 0);
        // Typing jumps back to the bottom.
        term.scroll_up(20, 10);
        term.push_char('a');
        assert_eq!(term.scroll_offset(), 0);
        let bottom = term.visible_rows(20, 10);
        assert_eq!(bottom[9], "aegis> a");
    }

    #[test]
    fn wrap_text_and_visible_rows_align_to_the_grid() {
        assert_eq!(wrap_text("", 5), vec![String::new()]);
        assert_eq!(
            wrap_text("abcdef", 4),
            vec!["abcd".to_string(), "ef".to_string()]
        );
        // Exact multiple gets an empty trailing chunk for the cursor.
        assert_eq!(
            wrap_text("abcd", 4),
            vec!["abcd".to_string(), String::new()]
        );

        let mut term = Terminal::new();
        term.push_char('h');
        term.push_char('i');
        // 2 visible rows, content = input line only -> bottom aligned.
        let rows = term.visible_rows(20, 3);
        assert_eq!(rows, vec![String::new(), String::new(), "aegis> hi".to_string()]);
        for row in rows {
            assert!(row.chars().count() <= 20);
        }

        let mut long = Terminal::new();
        long.push_line("0123456789abcdefghij");
        let rows = long.visible_rows(8, 5);
        // "0123456789abcdefghij" -> 3 chunks (8,8,4) + input chunk = 4 rows,
        // padded with one leading empty row.
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0], "");
        assert_eq!(rows[1], "01234567");
        assert_eq!(rows[2], "89abcdef");
        assert_eq!(rows[3], "ghij");
        assert_eq!(rows[4], "aegis> ");
        for row in &rows {
            assert!(row.chars().count() <= 8);
        }
    }

    #[test]
    fn cursor_position_is_visible_at_the_bottom_and_hidden_when_scrolled() {
        let mut term = Terminal::new();
        term.push_char('a');
        term.push_char('b');
        // "aegis> " is 7 characters, plus "ab" = column 9.
        assert_eq!(term.cursor_position(20, 5), Some((4, 9)));

        for index in 0..20 {
            term.push_line(&format!("line {}", index));
        }
        // Content: 20 lines + 1 input row = 21; 5 visible, cursor on bottom row.
        assert_eq!(term.cursor_position(20, 5), Some((4, 9)));
        // Scrolling up one row moves the input line out of view.
        assert!(term.scroll_up(20, 5));
        assert_eq!(term.cursor_position(20, 5), None);
        for _ in 0..20 {
            term.scroll_up(20, 5);
        }
        assert_eq!(term.cursor_position(20, 5), None);
    }

    #[test]
    fn cursor_moves_to_a_new_row_when_input_wraps() {
        let mut term = Terminal::with_prompt("p>");
        for _ in 0..10 {
            term.push_char('x');
        }
        // "p> " is 3 chars + 10 = 13 chars; cols 6 -> chunks: 6, 6, 1.
        assert_eq!(term.cursor_position(6, 4), Some((3, 1)));
        for _ in 0..2 {
            term.push_char('y');
        }
        // 15 chars -> 6,6,3; still the third input row.
        assert_eq!(term.cursor_position(6, 4), Some((3, 3)));
        for _ in 0..3 {
            term.push_char('z');
        }
        // 18 chars -> 6,6,6 plus an empty trailing chunk for the cursor.
        assert_eq!(term.cursor_position(6, 4), Some((3, 0)));
    }

    #[test]
    fn refuses_display_mode_commands() {
        assert!(refuse_command("gui").unwrap().contains("'gui'"));
        assert!(refuse_command("GUI").unwrap().contains("'gui'"));
        assert!(refuse_command("  clear  ").unwrap().contains("'clear'"));
        assert!(refuse_command("clear now").unwrap().contains("'clear'"));
        assert_eq!(refuse_command(""), None);
        assert_eq!(refuse_command("echo clear"), None);
        assert_eq!(refuse_command("clearer"), None);
        assert_eq!(refuse_command("cls"), None);
        assert_eq!(refuse_command("ls"), None);
    }
}
