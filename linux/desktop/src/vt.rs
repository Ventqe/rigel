//! Dependency-free VT/xterm-compatible terminal parser and screen model.
//!
//! The Rigel desktop Terminal uses this module to keep a real cell grid for
//! full-screen programs (vim, htop, less, fzf, tmux, Claude Code, Codex).
//! It has no external dependencies and no I/O: `feed` accepts bytes from the
//! pty, and `take_responses` returns bytes that must be written back to the
//! pty (cursor position reports and device attributes).
//!
//! Supported control functions are listed in `docs/ROUND20.md`. In short:
//! cursor addressing and movement, erase/insert/delete, scroll regions,
//! save/restore cursor, tabs, alternate screen, SGR 16/256/24-bit with
//! bold/dim/italic/underline/reverse, OSC 0/2 title, OSC 8 hyperlinks, cursor
//! show/hide and shape, autowrap, wide and basic combining characters,
//! scrollback, bracketed paste, and X10/SGR mouse reporting.
//!
//! Limits (intentional, see `docs/ROUND20.md`): no full Unicode grapheme
//! clusters (one combining mark per cell), no East Asian ambiguous width
//! handling, no reflow of wrapped lines on resize, no sixel/kitty graphics,
//! no mouse modifier keys (only the motion bit is encoded), and no origin
//! mode (?6 is ignored).

pub type Rgb = u32;
/// Default terminal ink and paper come from the active theme.
pub fn default_fg() -> Rgb { crate::theme::TEXT() }
pub fn default_bg() -> Rgb { crate::theme::FIELD() }

const SCROLLBACK_LIMIT: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Default for Color {
    fn default() -> Self {
        Color::Default
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
    pub link: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub combining: char,
    /// 1 = normal, 2 = wide leading cell, 0 = wide continuation cell.
    pub width: u8,
    pub attr: Attr,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            combining: '\0',
            width: 1,
            attr: Attr::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub x: usize,
    pub y: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Underline,
    Bar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseMode {
    Off,
    Click,
    Drag,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Down(u8),
    Up(u8),
    Motion(u8),
    WheelUp,
    WheelDown,
}

/// Resolve an ANSI 0-15 / xterm 256-colour index to RGB.
/// ANSI 0-15 is the Rigel mono ramp (black to white). The xterm 256-colour
/// cube, greyscale ramp and 24-bit truecolor stay exact, so programs keep
/// real colour output when they ask for it.
pub fn palette_color(index: u8) -> Rgb {
    const ANSI: [Rgb; 16] = [
        0x1c1c1c, 0xc0c0c0, 0x9a9a9a, 0xd0d0d0, 0xa8a8a8, 0xb8b8b8, 0xcccccc, 0xdadada,
        0x666666, 0xffffff, 0xb0b0b0, 0xe0e0e0, 0xc0c0c0, 0xe8e8e8, 0xf0f0f0, 0xffffff,
    ];
    if index < 16 {
        return ANSI[index as usize];
    }
    if index < 232 {
        let i = (index - 16) as usize;
        let levels = [0u8, 95, 135, 175, 215, 255];
        let r = levels[i / 36];
        let g = levels[(i / 6) % 6];
        let b = levels[i % 6];
        return ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
    }
    let v = 8 + 10 * (index as u32 - 232);
    ((v.min(255)) << 16) | ((v.min(255)) << 8) | v.min(255)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SavedCursor {
    cursor: Cursor,
    attr: Attr,
    pending_wrap: bool,
}

#[derive(Clone, Debug)]
struct Grid {
    rows: Vec<Vec<Cell>>,
}

impl Grid {
    fn new(cols: usize, rows: usize) -> Self {
        Grid {
            rows: vec![vec![Cell::default(); cols]; rows],
        }
    }
}

#[derive(Debug)]
enum State {
    Ground,
    Escape,
    EscapeCharsetSkip,
    Csi(Vec<u8>),
    Osc(Vec<u8>),
    OscEsc(Vec<u8>),
    SkipString,
    SkipStringEsc,
}

pub struct Vt {
    cols: usize,
    rows: usize,
    main: Grid,
    alt: Grid,
    alt_active: bool,
    cursor: Cursor,
    attr: Attr,
    pending_wrap: bool,
    saved_main: Option<SavedCursor>,
    saved_alt: Option<SavedCursor>,
    scroll_top: usize,
    scroll_bottom: usize,
    autowrap: bool,
    insert_mode: bool,
    cursor_visible: bool,
    cursor_style: CursorStyle,
    app_cursor_keys: bool,
    bracketed_paste: bool,
    mouse_mode: MouseMode,
    sgr_mouse: bool,
    title: String,
    links: Vec<String>,
    current_link: Option<u16>,
    scrollback: Vec<Vec<Cell>>,
    scroll_offset: usize,
    tab_stops: Vec<bool>,
    responses: Vec<u8>,
    state: State,
    utf8_buf: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
    last_printed: Option<char>,
}

impl Vt {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let mut tab_stops = vec![false; cols];
        let mut i = 0;
        while i < cols {
            tab_stops[i] = true;
            i += 8;
        }
        Vt {
            cols,
            rows,
            main: Grid::new(cols, rows),
            alt: Grid::new(cols, rows),
            alt_active: false,
            cursor: Cursor { x: 0, y: 0 },
            attr: Attr::default(),
            pending_wrap: false,
            saved_main: None,
            saved_alt: None,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            autowrap: true,
            insert_mode: false,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: MouseMode::Off,
            sgr_mouse: false,
            title: String::new(),
            links: Vec::new(),
            current_link: None,
            scrollback: Vec::new(),
            scroll_offset: 0,
            tab_stops,
            responses: Vec::new(),
            state: State::Ground,
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
            last_printed: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let state = std::mem::replace(&mut self.state, State::Ground);
            match state {
                State::Ground => {
                    if self.utf8_need > 0 {
                        // Continue an incremental UTF-8 character.
                        if (b & 0xc0) == 0x80 {
                            self.utf8_buf[self.utf8_len] = b;
                            self.utf8_len += 1;
                            if self.utf8_len == self.utf8_need {
                                let len = self.utf8_need;
                                self.utf8_need = 0;
                                self.utf8_len = 0;
                                if let Ok(text) = std::str::from_utf8(&self.utf8_buf[..len]) {
                                    if let Some(ch) = text.chars().next() {
                                        self.print_char(ch);
                                    }
                                }
                            }
                        } else {
                            // Broken sequence: drop it and process this byte normally.
                            self.utf8_need = 0;
                            self.utf8_len = 0;
                            self.state = State::Ground;
                            self.feed_byte(b);
                        }
                        continue;
                    }
                    self.feed_byte(b);
                }
                State::Escape => match b {
                    b'[' => self.state = State::Csi(Vec::new()),
                    b']' => self.state = State::Osc(Vec::new()),
                    b'P' | b'X' | b'^' | b'_' => self.state = State::SkipString,
                    b'(' | b')' | b'*' | b'+' | b'#' => self.state = State::EscapeCharsetSkip,
                    0x1b => self.state = State::Escape,
                    0x18 | 0x1a => self.state = State::Ground,
                    b'7' => {
                        self.save_cursor();
                        self.state = State::Ground;
                    }
                    b'8' => {
                        self.restore_cursor();
                        self.state = State::Ground;
                    }
                    b'D' => {
                        self.index();
                        self.state = State::Ground;
                    }
                    b'E' => {
                        self.cursor.x = 0;
                        self.index();
                        self.state = State::Ground;
                    }
                    b'M' => {
                        self.reverse_index();
                        self.state = State::Ground;
                    }
                    b'c' => {
                        self.reset();
                        self.state = State::Ground;
                    }
                    _ => self.state = State::Ground,
                },
                State::EscapeCharsetSkip => {
                    // Charset designation ESC ( B etc. consumes one byte.
                    self.state = State::Ground;
                }
                State::Csi(mut buf) => {
                    match b {
                        0x40..=0x7e => {
                            self.exec_csi(&buf, b as char);
                            self.state = State::Ground;
                        }
                        0x1b => {
                            self.state = State::Escape;
                        }
                        0x18 | 0x1a => self.state = State::Ground,
                        _ => {
                            if buf.len() < 1024 {
                                buf.push(b);
                                self.state = State::Csi(buf);
                            } else {
                                self.state = State::Ground;
                            }
                        }
                    }
                }
                State::Osc(mut buf) => match b {
                    0x07 => {
                        self.exec_osc(&buf);
                        self.state = State::Ground;
                    }
                    0x1b => self.state = State::OscEsc(buf),
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => {
                        if buf.len() < 4096 {
                            buf.push(b);
                            self.state = State::Osc(buf);
                        } else {
                            self.state = State::Ground;
                        }
                    }
                },
                State::OscEsc(buf) => {
                    // ESC \ is ST: run the OSC. A lone ESC followed by
                    // anything else cancels the OSC.
                    if b == b'\\' {
                        self.exec_osc(&buf);
                    } else if b == 0x1b {
                        self.state = State::OscEsc(buf);
                    }
                    self.state = State::Ground;
                }
                State::SkipString => {
                    if b == 0x1b {
                        self.state = State::SkipStringEsc;
                    } else {
                        self.state = State::SkipString;
                    }
                }
                State::SkipStringEsc => {
                    if b == b'\\' {
                        self.state = State::Ground;
                    } else if b == 0x1b {
                        self.state = State::SkipStringEsc;
                    } else {
                        self.state = State::SkipString;
                    }
                }
            }
        }
    }

    fn feed_byte(&mut self, b: u8) {
        if b >= 0x80 {
            let need = match b {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            if need > 0 {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = need;
            }
            self.state = State::Ground;
            return;
        }
        self.state = State::Ground;
        match b {
            0x1b => self.state = State::Escape,
            0x00..=0x1f => self.exec_c0(b),
            0x7f => {}
            _ => self.print_char(b as char),
        }
    }

    fn exec_c0(&mut self, b: u8) {
        match b {
            0x07 => {} // BEL
            0x08 => {
                // BS: cancel pending wrap first, then move left.
                if self.pending_wrap {
                    self.pending_wrap = false;
                } else if self.cursor.x > 0 {
                    self.cursor.x -= 1;
                }
            }
            0x09 => self.tab_forward(1),
            0x0a | 0x0b | 0x0c => self.index(),
            0x0d => {
                self.cursor.x = 0;
                self.pending_wrap = false;
            }
            0x0e | 0x0f => {} // SO / SI
            _ => {}
        }
    }

    fn tab_forward(&mut self, count: usize) {
        self.pending_wrap = false;
        for _ in 0..count.max(1) {
            let mut next = self.cols.saturating_sub(1);
            for (i, stop) in self.tab_stops.iter().enumerate() {
                if i > self.cursor.x && *stop {
                    next = i;
                    break;
                }
            }
            self.cursor.x = next;
        }
    }

    fn active(&self) -> &Grid {
        if self.alt_active {
            &self.alt
        } else {
            &self.main
        }
    }

    fn active_mut(&mut self) -> &mut Grid {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.main
        }
    }

    fn blank_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            combining: '\0',
            width: 1,
            attr: Attr {
                bg: self.attr.bg,
                ..Attr::default()
            },
        }
    }

    fn blank_row(&self) -> Vec<Cell> {
        vec![self.blank_cell(); self.cols]
    }

    /// Clear one cell, repairing the other half of a wide character if needed.
    fn clear_cell(&mut self, row: usize, col: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let blank = self.blank_cell();
        let width = self.active().rows[row][col].width;
        if width == 0 && col > 0 {
            self.active_mut().rows[row][col - 1] = blank;
        } else if width == 2 && col + 1 < self.cols {
            self.active_mut().rows[row][col + 1] = blank;
        }
        self.active_mut().rows[row][col] = blank;
    }

    fn save_cursor(&mut self) {
        let saved = SavedCursor {
            cursor: self.cursor,
            attr: self.attr,
            pending_wrap: self.pending_wrap,
        };
        if self.alt_active {
            self.saved_alt = Some(saved);
        } else {
            self.saved_main = Some(saved);
        }
    }

    fn restore_cursor(&mut self) {
        let saved = if self.alt_active {
            self.saved_alt
        } else {
            self.saved_main
        };
        if let Some(saved) = saved {
            self.cursor.x = saved.cursor.x.min(self.cols - 1);
            self.cursor.y = saved.cursor.y.min(self.rows - 1);
            self.attr = saved.attr;
            self.pending_wrap = saved.pending_wrap && self.autowrap;
        } else {
            self.cursor = Cursor { x: 0, y: 0 };
            self.attr = Attr::default();
            self.pending_wrap = false;
        }
    }

    fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        self.main = Grid::new(cols, rows);
        self.alt = Grid::new(cols, rows);
        self.alt_active = false;
        self.cursor = Cursor { x: 0, y: 0 };
        self.attr = Attr::default();
        self.pending_wrap = false;
        self.saved_main = None;
        self.saved_alt = None;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.autowrap = true;
        self.insert_mode = false;
        self.cursor_visible = true;
        self.cursor_style = CursorStyle::Block;
        self.app_cursor_keys = false;
        self.bracketed_paste = false;
        self.mouse_mode = MouseMode::Off;
        self.sgr_mouse = false;
        self.title.clear();
        self.links.clear();
        self.current_link = None;
        self.scrollback.clear();
        self.scroll_offset = 0;
        self.tab_stops = vec![false; cols];
        let mut i = 0;
        while i < cols {
            self.tab_stops[i] = true;
            i += 8;
        }
        self.state = State::Ground;
        self.utf8_len = 0;
        self.utf8_need = 0;
        self.last_printed = None;
    }

    fn push_scrollback(&mut self, row: Vec<Cell>) {
        self.scrollback.push(row);
        let overflow = self.scrollback.len().saturating_sub(SCROLLBACK_LIMIT);
        if overflow > 0 {
            self.scrollback.drain(0..overflow);
            self.scroll_offset = self.scroll_offset.saturating_sub(overflow);
        }
        if self.scroll_offset > 0 {
            self.scroll_offset = (self.scroll_offset + 1).min(self.scrollback.len());
        }
    }

    /// Scroll the region [scroll_top, scroll_bottom] up by `n` lines.
    fn scroll_region_up(&mut self, n: usize) {
        let n = n.max(1).min(self.scroll_bottom - self.scroll_top + 1);
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        let full_screen = top == 0 && bottom == self.rows - 1;
        for _ in 0..n {
            let removed = self.active_mut().rows.remove(top);
            if full_screen && !self.alt_active {
                self.push_scrollback(removed);
            }
            let blank = self.blank_row();
            self.active_mut().rows.insert(bottom, blank);
        }
    }

    /// Scroll the region [scroll_top, scroll_bottom] down by `n` lines.
    fn scroll_region_down(&mut self, n: usize) {
        let n = n.max(1).min(self.scroll_bottom - self.scroll_top + 1);
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        for _ in 0..n {
            self.active_mut().rows.remove(bottom);
            let blank = self.blank_row();
            self.active_mut().rows.insert(top, blank);
        }
    }

    fn index(&mut self) {
        self.pending_wrap = false;
        if self.cursor.y == self.scroll_bottom {
            self.scroll_region_up(1);
        } else if self.cursor.y + 1 < self.rows {
            self.cursor.y += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.pending_wrap = false;
        if self.cursor.y == self.scroll_top {
            self.scroll_region_down(1);
        } else if self.cursor.y > 0 {
            self.cursor.y -= 1;
        }
    }

    fn wrap_to_next_line(&mut self) {
        self.pending_wrap = false;
        self.cursor.x = 0;
        if self.cursor.y == self.scroll_bottom {
            self.scroll_region_up(1);
        } else if self.cursor.y + 1 < self.rows {
            self.cursor.y += 1;
        }
    }

    fn print_char(&mut self, ch: char) {
        let w = char_display_width(ch);
        if w == 0 {
            // Combining mark: attach to the previous base cell without
            // advancing the cursor.
            let cols = self.cols;
            let rows = self.rows;
            if self.cursor.y >= rows || cols == 0 {
                return;
            }
            let mut tx = self.cursor.x;
            if self.pending_wrap {
                if tx > 0 {
                    tx -= 1;
                }
            } else if tx > 0 {
                tx -= 1;
            } else {
                return;
            }
            if self.active().rows[self.cursor.y][tx].width == 0 && tx > 0 {
                tx -= 1;
            }
            let cy = self.cursor.y;
            let cell = &mut self.active_mut().rows[cy][tx];
            if cell.width != 0 && cell.combining == '\0' {
                cell.combining = ch;
            }
            return;
        }
        let width = w.min(2);
        if self.pending_wrap {
            if self.autowrap {
                self.wrap_to_next_line();
            } else {
                self.pending_wrap = false;
            }
        }
        if width == 2 && self.cursor.x + 2 > self.cols {
            if self.autowrap && self.cols >= 2 {
                self.wrap_to_next_line();
            } else {
                // Not enough room for a wide glyph (1-column terminal):
                // draw a single-width fallback instead of corrupting the row.
                self.write_glyph(ch, 1, true);
                return;
            }
        }
        if width == 2 && self.cursor.x + 2 > self.cols {
            return;
        }
        self.write_glyph(ch, width, false);
    }

    fn write_glyph(&mut self, ch: char, width: u8, force_narrow: bool) {
        let cols = self.cols;
        let x = self.cursor.x.min(cols - 1);
        let y = self.cursor.y;
        if self.insert_mode {
            let n = width as usize;
            for _ in 0..n {
                self.clear_cell(y, cols - 1);
                for col in (x + 1..cols).rev() {
                    self.active_mut().rows[y][col] = self.active().rows[y][col - 1];
                }
                self.clear_cell(y, x);
            }
        }
        // Remove the other half of any wide character we are overwriting.
        let old_width = self.active().rows[y][x].width;
        if old_width == 2 && x + 1 < cols {
            self.active_mut().rows[y][x + 1] = self.blank_cell();
        } else if old_width == 0 && x > 0 {
            self.active_mut().rows[y][x - 1] = self.blank_cell();
        }
        if width == 2 && x + 1 < cols {
            let cont_width = self.active().rows[y][x + 1].width;
            if cont_width == 2 && x + 2 < cols {
                self.active_mut().rows[y][x + 2] = self.blank_cell();
            } else if cont_width == 0 && x + 1 > 0 {
                // Already part of a wide glyph to our left; clear its lead cell.
                self.active_mut().rows[y][x] = self.blank_cell();
            }
        }
        let attr = Attr {
            link: self.current_link,
            ..self.attr
        };
        self.active_mut().rows[y][x] = Cell {
            ch,
            combining: '\0',
            width: if force_narrow { 1 } else { width },
            attr,
        };
        if width == 2 && x + 1 < cols {
            self.active_mut().rows[y][x + 1] = Cell {
                ch: ' ',
                combining: '\0',
                width: 0,
                attr,
            };
        }
        self.last_printed = Some(ch);
        let next = x + width as usize;
        if next >= cols {
            self.cursor.x = cols - 1;
            self.pending_wrap = self.autowrap;
        } else {
            self.cursor.x = next;
            self.pending_wrap = false;
        }
    }

    // -----------------------------------------------------------------
    // CSI / OSC execution
    // -----------------------------------------------------------------

    fn exec_osc(&mut self, buf: &[u8]) {
        let head = String::from_utf8_lossy(buf);
        let Some((code, rest)) = head.split_once(';') else {
            return;
        };
        match code.trim() {
            "0" | "2" => {
                self.title = rest.to_string();
            }
            "8" => {
                let Some((_params, uri)) = rest.split_once(';') else {
                    return;
                };
                if uri.is_empty() {
                    self.current_link = None;
                } else {
                    let id = if let Some(pos) = self.links.iter().position(|u| u == uri) {
                        (pos + 1) as u16
                    } else if self.links.len() < u16::MAX as usize {
                        self.links.push(uri.to_string());
                        self.links.len() as u16
                    } else {
                        return;
                    };
                    self.current_link = Some(id);
                }
            }
            _ => {}
        }
    }

    fn exec_csi(&mut self, raw: &[u8], final_byte: char) {
        let mut private: Option<u8> = None;
        let mut intermediate: Vec<u8> = Vec::new();
        let mut param_bytes: Vec<u8> = Vec::new();
        for &b in raw {
            if b == b'?' || b == b'>' || b == b'=' || b == b'<' || b == b'!' {
                if param_bytes.is_empty() && private.is_none() && b == b'?' {
                    private = Some(b);
                } else if param_bytes.is_empty() && private.is_none() {
                    private = Some(b);
                }
                continue;
            }
            if (0x20..=0x2f).contains(&b) {
                intermediate.push(b);
                continue;
            }
            if (0x30..=0x3f).contains(&b) {
                param_bytes.push(b);
                continue;
            }
            if b == b';' || b == b':' {
                param_bytes.push(b);
            }
        }
        let params = parse_params(&param_bytes);
        let p = |i: usize, default: usize| -> usize {
            match params.get(i) {
                Some(Some(v)) if *v > 0 => *v,
                Some(Some(_)) => default_for_zero(final_byte, i, default),
                _ => default,
            }
        };
        let raw_p = |i: usize| -> Option<usize> { params.get(i).copied().flatten() };

        // Cursor style: CSI Ps SP q.
        if final_byte == 'q' && intermediate.first() == Some(&b' ') {
            self.cursor_style = match raw_p(0).unwrap_or(0) {
                0 | 1 | 2 => CursorStyle::Block,
                3 | 4 => CursorStyle::Underline,
                5 | 6 => CursorStyle::Bar,
                _ => CursorStyle::Block,
            };
            self.pending_wrap = false;
            return;
        }

        match final_byte {
            'A' => {
                // CUU
                let n = p(0, 1);
                let top = if self.cursor.y >= self.scroll_top && self.cursor.y <= self.scroll_bottom {
                    self.scroll_top
                } else {
                    0
                };
                self.cursor.y = self.cursor.y.saturating_sub(n).max(top);
                self.pending_wrap = false;
            }
            'B' => {
                // CUD
                let n = p(0, 1);
                let bottom = if self.cursor.y >= self.scroll_top && self.cursor.y <= self.scroll_bottom {
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor.y = (self.cursor.y + n).min(bottom);
                self.pending_wrap = false;
            }
            'C' => {
                // CUF
                let n = p(0, 1);
                self.cursor.x = (self.cursor.x + n).min(self.cols - 1);
                self.pending_wrap = false;
            }
            'D' => {
                // CUB
                let n = p(0, 1);
                self.cursor.x = self.cursor.x.saturating_sub(n);
                self.pending_wrap = false;
            }
            'E' => {
                // CNL
                let n = p(0, 1);
                self.cursor.y = (self.cursor.y + n).min(self.rows - 1);
                self.cursor.x = 0;
                self.pending_wrap = false;
            }
            'F' => {
                // CPL
                let n = p(0, 1);
                self.cursor.y = self.cursor.y.saturating_sub(n);
                self.cursor.x = 0;
                self.pending_wrap = false;
            }
            'G' => {
                // CHA
                self.cursor.x = p(0, 1).saturating_sub(1).min(self.cols - 1);
                self.pending_wrap = false;
            }
            'H' | 'f' => {
                // CUP / HVP
                let row = p(0, 1).saturating_sub(1).min(self.rows - 1);
                let col = p(1, 1).saturating_sub(1).min(self.cols - 1);
                self.cursor = Cursor { x: col, y: row };
                self.pending_wrap = false;
            }
            'I' => {
                // CHT
                self.tab_forward(p(0, 1));
            }
            'J' => {
                // ED
                let mode = raw_p(0).unwrap_or(0);
                match mode {
                    0 => {
                        let y = self.cursor.y;
                        let x = self.cursor.x;
                        for col in x..self.cols {
                            self.clear_cell(y, col);
                        }
                        for row in y + 1..self.rows {
                            self.active_mut().rows[row] = self.blank_row();
                        }
                    }
                    1 => {
                        let y = self.cursor.y;
                        let x = self.cursor.x;
                        for row in 0..y {
                            self.active_mut().rows[row] = self.blank_row();
                        }
                        for col in 0..=x.min(self.cols - 1) {
                            self.clear_cell(y, col);
                        }
                    }
                    2 => {
                        for row in 0..self.rows {
                            self.active_mut().rows[row] = self.blank_row();
                        }
                    }
                    3 => {
                        self.scrollback.clear();
                        self.scroll_offset = 0;
                    }
                    _ => {}
                }
                if matches!(mode, 0 | 1 | 2) {
                    self.pending_wrap = false;
                }
            }
            'K' => {
                // EL
                let mode = raw_p(0).unwrap_or(0);
                let y = self.cursor.y;
                let x = self.cursor.x;
                match mode {
                    0 => {
                        for col in x..self.cols {
                            self.clear_cell(y, col);
                        }
                    }
                    1 => {
                        for col in 0..=x.min(self.cols - 1) {
                            self.clear_cell(y, col);
                        }
                    }
                    2 => {
                        self.active_mut().rows[y] = self.blank_row();
                    }
                    _ => {}
                }
                self.pending_wrap = false;
            }
            'L' => {
                // IL
                let n = p(0, 1);
                if self.cursor.y >= self.scroll_top && self.cursor.y <= self.scroll_bottom {
                    let y = self.cursor.y;
                    let bottom = self.scroll_bottom;
                    let n = n.min(bottom - y + 1);
                    for _ in 0..n {
                        let blank = self.blank_row();
                        self.active_mut().rows.remove(bottom);
                        self.active_mut().rows.insert(y, blank);
                    }
                }
                self.cursor.x = 0;
                self.pending_wrap = false;
            }
            'M' => {
                // DL
                let n = p(0, 1);
                if self.cursor.y >= self.scroll_top && self.cursor.y <= self.scroll_bottom {
                    let y = self.cursor.y;
                    let bottom = self.scroll_bottom;
                    let n = n.min(bottom - y + 1);
                    for _ in 0..n {
                        let blank = self.blank_row();
                        self.active_mut().rows.remove(y);
                        self.active_mut().rows.insert(bottom, blank);
                    }
                }
                self.cursor.x = 0;
                self.pending_wrap = false;
            }
            'P' => {
                // DCH
                let n = p(0, 1).min(self.cols - self.cursor.x);
                let y = self.cursor.y;
                let x = self.cursor.x;
                let cols = self.cols;
                for _ in 0..n {
                    self.clear_cell(y, x);
                    for col in x..cols - 1 {
                        let shifted = self.active().rows[y][col + 1];
                        self.active_mut().rows[y][col] = shifted;
                    }
                    let blank = self.blank_cell();
                    self.active_mut().rows[y][cols - 1] = blank;
                }
                self.fix_row_wide(y);
                self.pending_wrap = false;
            }
            '@' => {
                // ICH
                let n = p(0, 1).min(self.cols - self.cursor.x);
                let y = self.cursor.y;
                let x = self.cursor.x;
                for _ in 0..n {
                    self.clear_cell(y, self.cols - 1);
                    for col in (x + 1..self.cols).rev() {
                        self.active_mut().rows[y][col] = self.active().rows[y][col - 1];
                    }
                    self.clear_cell(y, x);
                }
                self.fix_row_wide(y);
                self.pending_wrap = false;
            }
            'X' => {
                // ECH
                let n = p(0, 1).min(self.cols - self.cursor.x);
                let y = self.cursor.y;
                let x = self.cursor.x;
                for col in x..x + n {
                    self.clear_cell(y, col);
                }
                self.pending_wrap = false;
            }
            'S' => {
                // SU
                self.scroll_region_up(p(0, 1));
            }
            'T' => {
                // SD
                self.scroll_region_down(p(0, 1));
            }
            'd' => {
                // VPA
                self.cursor.y = p(0, 1).saturating_sub(1).min(self.rows - 1);
                self.pending_wrap = false;
            }
            'e' => {
                // VPR
                self.cursor.y = (self.cursor.y + p(0, 1)).min(self.rows - 1);
                self.pending_wrap = false;
            }
            'm' => {
                if private.is_none() {
                    let sgr = parse_sgr_params(&param_bytes);
                    self.exec_sgr(&sgr);
                }
            }
            'r' => {
                // DECSTBM
                if private.is_none() && intermediate.is_empty() {
                    let top = p(0, 1).clamp(1, self.rows);
                    let bottom = match raw_p(1) {
                        Some(v) if v > 0 => v.clamp(1, self.rows),
                        _ => self.rows,
                    };
                    if top < bottom {
                        self.scroll_top = top - 1;
                        self.scroll_bottom = bottom - 1;
                        self.cursor = Cursor { x: 0, y: 0 };
                        self.pending_wrap = false;
                    }
                }
            }
            's' => {
                if private.is_none() {
                    self.save_cursor();
                }
            }
            'u' => {
                if private.is_none() {
                    self.restore_cursor();
                }
            }
            'h' | 'l' => {
                let enable = final_byte == 'h';
                self.set_modes(private, &params, enable);
            }
            'n' => {
                // DSR
                match raw_p(0).unwrap_or(0) {
                    5 => self.responses.extend_from_slice(b"\x1b[0n"),
                    6 => {
                        let row = self.cursor.y + 1;
                        let col = self.cursor.x + 1;
                        self.responses
                            .extend_from_slice(format!("\x1b[{row};{col}R").as_bytes());
                    }
                    _ => {}
                }
            }
            'c' => {
                // Primary / secondary device attributes.
                if private == Some(b'>') {
                    self.responses.extend_from_slice(b"\x1b[>0;0;0c");
                } else if private.is_none() {
                    self.responses.extend_from_slice(b"\x1b[?1;2c");
                }
            }
            'g' => {
                // TBC
                match raw_p(0).unwrap_or(0) {
                    0 => {
                        if self.cursor.x < self.tab_stops.len() {
                            self.tab_stops[self.cursor.x] = false;
                        }
                    }
                    3 => self.tab_stops.iter_mut().for_each(|s| *s = false),
                    _ => {}
                }
            }
            'b' => {
                // REP
                if let Some(ch) = self.last_printed {
                    for _ in 0..p(0, 1) {
                        self.print_char(ch);
                    }
                }
            }
            _ => {}
        }
    }

    fn fix_row_wide(&mut self, row: usize) {
        if row >= self.rows {
            return;
        }
        let cols = self.cols;
        for col in 0..cols {
            let w = self.active().rows[row][col].width;
            if w == 2 && (col + 1 >= cols || self.active().rows[row][col + 1].width != 0) {
                self.active_mut().rows[row][col] = Cell::default();
            } else if w == 0 && (col == 0 || self.active().rows[row][col - 1].width != 2) {
                self.active_mut().rows[row][col] = Cell::default();
            }
        }
    }

    fn set_modes(&mut self, private: Option<u8>, params: &[Option<usize>], enable: bool) {
        let values: Vec<usize> = params.iter().map(|p| p.unwrap_or(0)).collect();
        if private == Some(b'?') {
            for mode in values {
                match mode {
                    1 => self.app_cursor_keys = enable,
                    7 => {
                        self.autowrap = enable;
                        if !enable {
                            self.pending_wrap = false;
                        }
                    }
                    25 => self.cursor_visible = enable,
                    47 => {
                        if enable {
                            self.enter_alt_basic();
                        } else {
                            self.leave_alt(false);
                        }
                    }
                    1047 => {
                        if enable {
                            self.enter_alt_basic();
                        } else {
                            self.leave_alt(true);
                        }
                    }
                    1048 => {
                        if enable {
                            self.save_cursor();
                        } else {
                            self.restore_cursor();
                        }
                    }
                    1049 => {
                        if enable {
                            self.enter_alt_1049();
                        } else {
                            self.leave_alt_1049();
                        }
                    }
                    1000 => {
                        if enable {
                            self.mouse_mode = MouseMode::Click;
                        } else if self.mouse_mode == MouseMode::Click {
                            self.mouse_mode = MouseMode::Off;
                        }
                    }
                    1002 => {
                        if enable {
                            self.mouse_mode = MouseMode::Drag;
                        } else if self.mouse_mode == MouseMode::Drag {
                            self.mouse_mode = MouseMode::Off;
                        }
                    }
                    1003 => {
                        if enable {
                            self.mouse_mode = MouseMode::Any;
                        } else if self.mouse_mode == MouseMode::Any {
                            self.mouse_mode = MouseMode::Off;
                        }
                    }
                    1006 => self.sgr_mouse = enable,
                    2004 => self.bracketed_paste = enable,
                    _ => {}
                }
            }
        } else if private.is_none() {
            for mode in values {
                if mode == 4 {
                    self.insert_mode = enable;
                }
            }
        }
    }

    fn enter_alt_basic(&mut self) {
        if !self.alt_active {
            self.alt_active = true;
            self.cursor = Cursor { x: 0, y: 0 };
            self.pending_wrap = false;
            self.scroll_offset = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
    }

    fn enter_alt_1049(&mut self) {
        if !self.alt_active {
            self.save_cursor();
            self.alt_active = true;
            self.alt = Grid::new(self.cols, self.rows);
            self.cursor = Cursor { x: 0, y: 0 };
            self.pending_wrap = false;
            self.scroll_offset = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
    }

    fn leave_alt(&mut self, clear_alt: bool) {
        if self.alt_active {
            self.alt_active = false;
            self.scroll_offset = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            self.pending_wrap = false;
            if clear_alt {
                self.alt = Grid::new(self.cols, self.rows);
            }
        }
    }

    fn leave_alt_1049(&mut self) {
        if self.alt_active {
            self.alt_active = false;
            self.alt = Grid::new(self.cols, self.rows);
            self.scroll_offset = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            self.restore_cursor();
        }
    }

    fn exec_sgr(&mut self, params: &[Option<usize>]) {
        let values: Vec<usize> = if params.is_empty() {
            vec![0]
        } else {
            params
                .iter()
                .map(|p| p.unwrap_or(0))
                .collect()
        };
        let mut i = 0;
        while i < values.len() {
            let v = values[i];
            match v {
                0 => self.attr = Attr::default(),
                1 => self.attr.bold = true,
                2 => self.attr.dim = true,
                3 => self.attr.italic = true,
                4 => self.attr.underline = true, // includes 4:3 style subparams
                7 => self.attr.reverse = true,
                21 => self.attr.underline = true, // double underline treated as underline
                22 => {
                    self.attr.bold = false;
                    self.attr.dim = false;
                }
                23 => self.attr.italic = false,
                24 => self.attr.underline = false,
                27 => self.attr.reverse = false,
                30..=37 => self.attr.fg = Color::Indexed((v - 30) as u8),
                38 => {
                    if let Some((color, used)) = parse_extended_color(&values[i + 1..]) {
                        self.attr.fg = color;
                        i += used;
                    }
                }
                39 => self.attr.fg = Color::Default,
                40..=47 => self.attr.bg = Color::Indexed((v - 40) as u8),
                48 => {
                    if let Some((color, used)) = parse_extended_color(&values[i + 1..]) {
                        self.attr.bg = color;
                        i += used;
                    }
                }
                49 => self.attr.bg = Color::Default,
                58 => {
                    // Underline colour: consume and ignore.
                    if let Some((_, used)) = parse_extended_color(&values[i + 1..]) {
                        i += used;
                    }
                }
                59 => {}
                90..=97 => self.attr.fg = Color::Indexed((v - 90 + 8) as u8),
                100..=107 => self.attr.bg = Color::Indexed((v - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    // -----------------------------------------------------------------
    // Public queries and actions
    // -----------------------------------------------------------------

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        // No reflow: keep top-left cells, pad or truncate rows/columns.
        resize_grid(&mut self.main, cols, rows);
        resize_grid(&mut self.alt, cols, rows);
        for row in &mut self.scrollback {
            row.resize(cols, Cell::default());
            if let Some(last) = row.get(cols.saturating_sub(2)) {
                if last.width == 2 {
                    row[cols - 1] = Cell::default();
                }
            }
        }
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.cursor.x = self.cursor.x.min(cols - 1);
        self.cursor.y = self.cursor.y.min(rows - 1);
        self.pending_wrap = false;
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
        self.tab_stops = vec![false; cols];
        let mut i = 0;
        while i < cols {
            self.tab_stops[i] = true;
            i += 8;
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn cursor_style(&self) -> CursorStyle {
        self.cursor_style
    }

    pub fn app_cursor_keys(&self) -> bool {
        self.app_cursor_keys
    }

    pub fn alt_screen(&self) -> bool {
        self.alt_active
    }

    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    pub fn mouse_mode(&self) -> MouseMode {
        self.mouse_mode
    }

    pub fn sgr_mouse(&self) -> bool {
        self.sgr_mouse
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn hyperlink(&self, id: u16) -> Option<&str> {
        if id == 0 {
            return None;
        }
        self.links.get(id as usize - 1).map(|s| s.as_str())
    }

    pub fn display_row(&self, row: usize) -> &[Cell] {
        if row >= self.rows {
            return &[];
        }
        if self.alt_active || self.scroll_offset == 0 {
            let grid = self.active();
            return grid.rows.get(row).map(|r| r.as_slice()).unwrap_or(&[]);
        }
        let offset = self.scroll_offset.min(self.scrollback.len());
        if offset == 0 {
            return self.main.rows.get(row).map(|r| r.as_slice()).unwrap_or(&[]);
        }
        let start = self.scrollback.len() - offset;
        let idx = start + row;
        if idx < self.scrollback.len() {
            &self.scrollback[idx]
        } else {
            let main_row = idx - self.scrollback.len();
            self.main.rows.get(main_row).map(|r| r.as_slice()).unwrap_or(&[])
        }
    }

    pub fn dump_text(&self) -> String {
        let mut out = String::new();
        for row in 0..self.rows {
            out.push_str(&row_text(self.display_row(row)));
            out.push('\n');
        }
        out
    }

    pub fn copied_text(&self, r1: usize, c1: usize, r2: usize, c2: usize) -> String {
        if self.rows == 0 || self.cols == 0 {
            return String::new();
        }
        let (sr, sc, er, ec) = if r1 < r2 || (r1 == r2 && c1 <= c2) {
            (r1, c1, r2, c2)
        } else {
            (r2, c2, r1, c1)
        };
        let sr = sr.min(self.rows - 1);
        let er = er.min(self.rows - 1);
        let mut lines: Vec<String> = Vec::new();
        for row in sr..=er {
            let cells = self.display_row(row);
            let start = if row == sr { sc } else { 0 };
            let end = if row == er { ec } else { self.cols.saturating_sub(1) };
            if start > end {
                lines.push(String::new());
                continue;
            }
            let mut text = String::new();
            if start > 0 && start < cells.len() && cells[start].width == 0 {
                let lead = &cells[start - 1];
                text.push(lead.ch);
                if lead.combining != '\0' {
                    text.push(lead.combining);
                }
            }
            for col in start..=end.min(cells.len().saturating_sub(1)) {
                let cell = &cells[col];
                if cell.width == 0 {
                    continue;
                }
                text.push(cell.ch);
                if cell.combining != '\0' {
                    text.push(cell.combining);
                }
            }
            lines.push(text.trim_end().to_string());
        }
        lines.join("\n")
    }

    pub fn scroll_up(&mut self, lines: usize) {
        if self.alt_active {
            self.scroll_offset = 0;
            return;
        }
        self.scroll_offset = (self.scroll_offset + lines).min(self.scrollback.len());
    }

    pub fn scroll_down(&mut self, lines: usize) {
        if self.alt_active {
            self.scroll_offset = 0;
            return;
        }
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        if !self.bracketed_paste {
            return text.as_bytes().to_vec();
        }
        let cleaned = text.replace("\x1b[201~", "");
        let mut out = Vec::with_capacity(cleaned.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(cleaned.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    }

    pub fn mouse_sequence(&self, action: MouseAction, col: usize, row: usize) -> Option<Vec<u8>> {
        if self.mouse_mode == MouseMode::Off {
            return None;
        }
        if let MouseAction::Motion(_) = action {
            if self.mouse_mode == MouseMode::Click {
                return None;
            }
        }
        let col = col.min(self.cols.saturating_sub(1));
        let row = row.min(self.rows.saturating_sub(1));
        let (base, release) = match action {
            MouseAction::Down(b) => (b as u16, false),
            MouseAction::Up(b) => (b as u16, true),
            MouseAction::Motion(b) => ((b as u16) + 32, false),
            MouseAction::WheelUp => (64, false),
            MouseAction::WheelDown => (65, false),
        };
        if self.sgr_mouse {
            let cb = base;
            let final_byte = if release { 'm' } else { 'M' };
            return Some(
                format!(
                    "\x1b[<{cb};{};{}{}",
                    col + 1,
                    row + 1,
                    final_byte
                )
                .into_bytes(),
            );
        }
        let x10_button = if release { 3u16 } else { base };
        let cb = (x10_button + 32).min(255) as u8;
        let cx = (col + 33).min(255) as u8;
        let cy = (row + 33).min(255) as u8;
        Some(vec![0x1b, b'[', b'M', cb, cx, cy])
    }
}

fn resize_grid(grid: &mut Grid, cols: usize, rows: usize) {
    grid.rows.resize(rows, vec![Cell::default(); cols]);
    for row in &mut grid.rows {
        row.resize(cols, Cell::default());
        // Truncating the right edge must not leave half of a wide glyph.
        if cols >= 1 {
            let last_width = row[cols - 1].width;
            if last_width == 2 || last_width == 0 {
                // A continuation cell is only valid after a wide lead cell.
                if last_width == 2 || cols == 1 || row[cols - 2].width != 2 {
                    row[cols - 1] = Cell::default();
                }
            }
        }
    }
}

fn row_text(cells: &[Cell]) -> String {
    let mut out = String::new();
    for cell in cells {
        if cell.width == 0 {
            continue;
        }
        out.push(cell.ch);
        if cell.combining != '\0' {
            out.push(cell.combining);
        }
    }
    out.trim_end().to_string()
}

fn parse_params(bytes: &[u8]) -> Vec<Option<usize>> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut params = Vec::new();
    let mut current: Option<usize> = None;
    for &b in bytes {
        if b == b';' || b == b':' {
            params.push(current.take());
        } else if b.is_ascii_digit() {
            let digit = (b - b'0') as usize;
            current = Some(current.unwrap_or(0).saturating_mul(10).saturating_add(digit));
        }
    }
    params.push(current.take());
    params
}

//// Parse SGR parameters separated by ';'. Colon subparameters (for example
/// `4:3` for curly underline) are reduced to their leading value so style
/// attributes do not turn into unrelated attributes.
fn parse_sgr_params(bytes: &[u8]) -> Vec<Option<usize>> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut params = Vec::new();
    for part in bytes.split(|b| *b == b';') {
        let head = part.split(|b| *b == b':').next().unwrap_or(&[]);
        let mut value = 0usize;
        let mut any = false;
        for &b in head {
            if b.is_ascii_digit() {
                any = true;
                value = value.saturating_mul(10).saturating_add((b - b'0') as usize);
            }
        }
        params.push(if any { Some(value) } else { None });
    }
    params
}

// Cursor/erase commands treat an explicit 0 as their default; others keep 0.
fn default_for_zero(final_byte: char, index: usize, default: usize) -> usize {
    match final_byte {
        'J' | 'K' | 'm' | 'g' | 'n' | 'c' | 'q' => 0,
        'r' if index == 1 => default,
        _ => default,
    }
}

fn parse_extended_color(rest: &[usize]) -> Option<(Color, usize)> {
    let first = *rest.first()?;
    match first {
        5 => {
            let index = *rest.get(1)?;
            Some((Color::Indexed(index.min(255) as u8), 2))
        }
        2 => {
            let r = *rest.get(1)?;
            let g = *rest.get(2)?;
            let b = *rest.get(3)?;
            Some((
                Color::Rgb(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8),
                4,
            ))
        }
        _ => None,
    }
}

/// Rough Unicode display width: 0 for combining/zero-width, 2 for wide
/// East Asian and emoji, 1 otherwise. This is intentionally dependency-free.
pub(crate) fn char_display_width(ch: char) -> u8 {
    let c = ch as u32;
    if c == 0 {
        return 0;
    }
    if (c < 0x20) || (0x7f..0xa0).contains(&c) {
        return 0;
    }
    if c == 0x200b
        || c == 0x200c
        || c == 0x200d
        || c == 0x2060
        || c == 0xfeff
        || (0xfe00..=0xfe0f).contains(&c)
        || (0xe0100..=0xe01ef).contains(&c)
    {
        return 0;
    }
    const ZERO: &[(u32, u32)] = &[
        (0x0300, 0x036f),
        (0x0483, 0x0489),
        (0x0591, 0x05bd),
        (0x05bf, 0x05bf),
        (0x05c1, 0x05c2),
        (0x05c4, 0x05c5),
        (0x05c7, 0x05c7),
        (0x0610, 0x061a),
        (0x064b, 0x065f),
        (0x0670, 0x0670),
        (0x06d6, 0x06dc),
        (0x06df, 0x06e4),
        (0x06e7, 0x06e8),
        (0x06ea, 0x06ed),
        (0x0711, 0x0711),
        (0x0730, 0x074a),
        (0x07a6, 0x07b0),
        (0x07eb, 0x07f3),
        (0x0816, 0x0819),
        (0x081b, 0x0823),
        (0x0825, 0x0827),
        (0x0829, 0x082d),
        (0x0859, 0x085b),
        (0x08d3, 0x0902),
        (0x093a, 0x093a),
        (0x093c, 0x093c),
        (0x0941, 0x0948),
        (0x094d, 0x094d),
        (0x0951, 0x0957),
        (0x0962, 0x0963),
        (0x0981, 0x0981),
        (0x09bc, 0x09bc),
        (0x09c1, 0x09c4),
        (0x09cd, 0x09cd),
        (0x09e2, 0x09e3),
        (0x0a01, 0x0a02),
        (0x0a3c, 0x0a3c),
        (0x0a41, 0x0a42),
        (0x0a47, 0x0a48),
        (0x0a4b, 0x0a4d),
        (0x0a70, 0x0a71),
        (0x0a81, 0x0a82),
        (0x0abc, 0x0abc),
        (0x0ac1, 0x0ac5),
        (0x0ac7, 0x0ac8),
        (0x0acd, 0x0acd),
        (0x0b01, 0x0b01),
        (0x0b3c, 0x0b3c),
        (0x0b3f, 0x0b3f),
        (0x0b41, 0x0b44),
        (0x0b4d, 0x0b4d),
        (0x0b56, 0x0b56),
        (0x0b62, 0x0b63),
        (0x0b82, 0x0b82),
        (0x0bc0, 0x0bc0),
        (0x0bcd, 0x0bcd),
        (0x0c00, 0x0c00),
        (0x0c3e, 0x0c40),
        (0x0c46, 0x0c48),
        (0x0c4a, 0x0c4d),
        (0x0c55, 0x0c56),
        (0x0c62, 0x0c63),
        (0x0c81, 0x0c81),
        (0x0cbc, 0x0cbc),
        (0x0cbf, 0x0cbf),
        (0x0cc6, 0x0cc6),
        (0x0ccc, 0x0ccd),
        (0x0ce2, 0x0ce3),
        (0x0d00, 0x0d01),
        (0x0d3b, 0x0d3c),
        (0x0d41, 0x0d44),
        (0x0d4d, 0x0d4d),
        (0x0d62, 0x0d63),
        (0x0dca, 0x0dca),
        (0x0dd2, 0x0dd4),
        (0x0dd6, 0x0dd6),
        (0x0e31, 0x0e31),
        (0x0e34, 0x0e3a),
        (0x0e47, 0x0e4e),
        (0x0eb1, 0x0eb1),
        (0x0eb4, 0x0eb9),
        (0x0ebb, 0x0ebc),
        (0x0ec8, 0x0ecd),
        (0x0f18, 0x0f19),
        (0x0f35, 0x0f35),
        (0x0f37, 0x0f37),
        (0x0f39, 0x0f39),
        (0x0f71, 0x0f7e),
        (0x0f80, 0x0f84),
        (0x0f86, 0x0f87),
        (0x0f8d, 0x0f97),
        (0x0f99, 0x0fbc),
        (0x0fc6, 0x0fc6),
        (0x102d, 0x1030),
        (0x1032, 0x1037),
        (0x1039, 0x103a),
        (0x103d, 0x103e),
        (0x1058, 0x1059),
        (0x105e, 0x1060),
        (0x1071, 0x1074),
        (0x1082, 0x1082),
        (0x1085, 0x1086),
        (0x108d, 0x108d),
        (0x109d, 0x109d),
        (0x1160, 0x11ff),
        (0x135d, 0x135f),
        (0x1712, 0x1714),
        (0x1732, 0x1734),
        (0x1752, 0x1753),
        (0x1772, 0x1773),
        (0x17b4, 0x17b5),
        (0x17b7, 0x17bd),
        (0x17c6, 0x17c6),
        (0x17c9, 0x17d3),
        (0x17dd, 0x17dd),
        (0x180b, 0x180d),
        (0x1885, 0x1886),
        (0x18a9, 0x18a9),
        (0x1920, 0x1922),
        (0x1927, 0x1928),
        (0x1932, 0x1932),
        (0x1939, 0x193b),
        (0x1a17, 0x1a18),
        (0x1a1b, 0x1a1b),
        (0x1a56, 0x1a56),
        (0x1a58, 0x1a5e),
        (0x1a60, 0x1a60),
        (0x1a62, 0x1a62),
        (0x1a65, 0x1a6c),
        (0x1a73, 0x1a7c),
        (0x1a7f, 0x1a7f),
        (0x1ab0, 0x1aff),
        (0x1b00, 0x1b03),
        (0x1b34, 0x1b34),
        (0x1b36, 0x1b3a),
        (0x1b3c, 0x1b3c),
        (0x1b42, 0x1b42),
        (0x1b6b, 0x1b73),
        (0x1b80, 0x1b81),
        (0x1ba2, 0x1ba5),
        (0x1ba8, 0x1ba9),
        (0x1bab, 0x1bad),
        (0x1be6, 0x1be6),
        (0x1be8, 0x1be9),
        (0x1bed, 0x1bed),
        (0x1bef, 0x1bf1),
        (0x1c2c, 0x1c33),
        (0x1c36, 0x1c37),
        (0x1cd0, 0x1cd2),
        (0x1cd4, 0x1ce0),
        (0x1ce2, 0x1ce8),
        (0x1ced, 0x1ced),
        (0x1cf4, 0x1cf4),
        (0x1cf8, 0x1cf9),
        (0x1dc0, 0x1dff),
        (0x20d0, 0x20ff),
        (0x2cef, 0x2cf1),
        (0x2d7f, 0x2d7f),
        (0x2de0, 0x2dff),
        (0x302a, 0x302f),
        (0x3099, 0x309a),
        (0xa66f, 0xa672),
        (0xa674, 0xa67d),
        (0xa69e, 0xa69f),
        (0xa6f0, 0xa6f1),
        (0xa802, 0xa802),
        (0xa806, 0xa806),
        (0xa80b, 0xa80b),
        (0xa825, 0xa826),
        (0xa8c4, 0xa8c5),
        (0xa8e0, 0xa8f1),
        (0xa926, 0xa92d),
        (0xa947, 0xa951),
        (0xa980, 0xa982),
        (0xa9b3, 0xa9b3),
        (0xa9b6, 0xa9b9),
        (0xa9bc, 0xa9bd),
        (0xa9e5, 0xa9e5),
        (0xaa29, 0xaa2e),
        (0xaa31, 0xaa32),
        (0xaa35, 0xaa36),
        (0xaa43, 0xaa43),
        (0xaa4c, 0xaa4c),
        (0xaa7c, 0xaa7c),
        (0xaab0, 0xaab0),
        (0xaab2, 0xaab4),
        (0xaab7, 0xaab8),
        (0xaabe, 0xaabf),
        (0xaac1, 0xaac1),
        (0xaaec, 0xaaed),
        (0xaaf6, 0xaaf6),
        (0xabe5, 0xabe5),
        (0xabe8, 0xabe8),
        (0xabed, 0xabed),
        (0xfb1e, 0xfb1e),
        (0xfe20, 0xfe2f),
    ];
    if ZERO.iter().any(|&(lo, hi)| c >= lo && c <= hi) {
        return 0;
    }
    const WIDE: &[(u32, u32)] = &[
        (0x1100, 0x115f),
        (0x231a, 0x231b),
        (0x2329, 0x232a),
        (0x23e9, 0x23ec),
        (0x23f0, 0x23f0),
        (0x23f3, 0x23f3),
        (0x25fd, 0x25fe),
        (0x2614, 0x2615),
        (0x2648, 0x2653),
        (0x267f, 0x267f),
        (0x2693, 0x2693),
        (0x26a1, 0x26a1),
        (0x26aa, 0x26ab),
        (0x26bd, 0x26be),
        (0x26c4, 0x26c5),
        (0x26ce, 0x26ce),
        (0x26d4, 0x26d4),
        (0x26ea, 0x26ea),
        (0x26f2, 0x26f3),
        (0x26f5, 0x26f5),
        (0x26fa, 0x26fa),
        (0x26fd, 0x26fd),
        (0x2705, 0x2705),
        (0x270a, 0x270b),
        (0x2728, 0x2728),
        (0x274c, 0x274c),
        (0x274e, 0x274e),
        (0x2753, 0x2755),
        (0x2757, 0x2757),
        (0x2795, 0x2797),
        (0x27b0, 0x27b0),
        (0x27bf, 0x27bf),
        (0x2b1b, 0x2b1c),
        (0x2b50, 0x2b50),
        (0x2b55, 0x2b55),
        (0x2e80, 0x303e),
        (0x3041, 0x33ff),
        (0x3400, 0x4dbf),
        (0x4e00, 0x9fff),
        (0xa000, 0xa4cf),
        (0xac00, 0xd7a3),
        (0xf900, 0xfaff),
        (0xfe30, 0xfe6f),
        (0xff00, 0xff60),
        (0xffe0, 0xffe6),
        (0x1f004, 0x1f004),
        (0x1f0cf, 0x1f0cf),
        (0x1f18e, 0x1f18e),
        (0x1f191, 0x1f19a),
        (0x1f200, 0x1f2ff),
        (0x1f300, 0x1f64f),
        (0x1f680, 0x1f6ff),
        (0x1f900, 0x1f9ff),
        (0x1fa00, 0x1faff),
        (0x20000, 0x3fffd),
    ];
    if WIDE.iter().any(|&(lo, hi)| c >= lo && c <= hi) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vt80() -> Vt {
        Vt::new(80, 24)
    }

    fn row_text_at(vt: &Vt, row: usize) -> String {
        row_text(vt.display_row(row))
    }

    fn cell(vt: &Vt, row: usize, col: usize) -> Cell {
        vt.display_row(row)[col]
    }

    #[test]
    fn cursor_movement_and_cup() {
        let mut vt = vt80();
        vt.feed(b"\x1b[5;10H");
        assert_eq!(vt.cursor(), Cursor { x: 9, y: 4 });
        vt.feed(b"\x1b[2A");
        assert_eq!(vt.cursor().y, 2);
        vt.feed(b"\x1b[3B");
        assert_eq!(vt.cursor().y, 5);
        vt.feed(b"\x1b[4C");
        assert_eq!(vt.cursor().x, 13);
        vt.feed(b"\x1b[6D");
        assert_eq!(vt.cursor().x, 7);
        vt.feed(b"\x1b[0H");
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 0 });
        // Clamping at edges.
        vt.feed(b"\x1b[99;99H");
        assert_eq!(vt.cursor(), Cursor { x: 79, y: 23 });
        vt.feed(b"\x1b[99A\x1b[99B\x1b[99C\x1b[99D");
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 23 });
        // CHA and VPA.
        vt.feed(b"\x1b[10G\x1b[3d");
        assert_eq!(vt.cursor(), Cursor { x: 9, y: 2 });
        // CNL / CPL / CHT.
        vt.feed(b"\x1b[2E");
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 4 });
        vt.feed(b"\x1b[3F");
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 1 });
        vt.feed(b"\x1b[3I");
        assert_eq!(vt.cursor().x, 24);
    }

    #[test]
    fn erase_display_and_line() {
        let mut vt = Vt::new(10, 3);
        vt.feed(b"abcdefghij\r\nklmnopqrst\r\nuvwxyz");
        assert_eq!(row_text_at(&vt, 0), "abcdefghij");
        // EL 0 from column 3 clears the rest of the row.
        vt.feed(b"\x1b[3G\x1b[K");
        assert_eq!(row_text_at(&vt, 2), "uv");
        vt.feed(b"\x1b[2G\x1b[1K");
        assert_eq!(row_text_at(&vt, 2), "");
        // ED 0 from cursor to end.
        vt.feed(b"\x1b[1;4H\x1b[J");
        assert_eq!(row_text_at(&vt, 0), "abc");
        assert_eq!(row_text_at(&vt, 1), "");
        assert_eq!(row_text_at(&vt, 2), "");
        // ED 1 from start to cursor.
        vt.feed(b"xyz\r\nqqq\r\nwww\x1b[2;2H\x1b[1J");
        assert_eq!(row_text_at(&vt, 0), "");
        assert_eq!(row_text_at(&vt, 1), "  q");
        assert_eq!(row_text_at(&vt, 2), "www");
        // ED 2 clears everything.
        vt.feed(b"\x1b[2J");
        assert_eq!(vt.dump_text().trim(), "");
        // EL 2 clears whole line.
        vt.feed(b"\x1b[1;1Hhello\x1b[2K");
        assert_eq!(row_text_at(&vt, 0), "");
    }

    #[test]
    fn insert_delete_chars() {
        let mut vt = Vt::new(10, 2);
        vt.feed(b"abcdef\x1b[1;3H\x1b[2@");
        // Insert two blanks at column 2; all text still fits in 10 columns.
        assert_eq!(row_text_at(&vt, 0), "ab  cdef");
        vt.feed(b"\x1b[1;3H\x1b[2P");
        assert_eq!(row_text_at(&vt, 0), "abcdef");
        vt.feed(b"\x1b[1;1H\x1b[2P");
        assert_eq!(row_text_at(&vt, 0), "cdef");
        vt.feed(b"\x1b[1;2H\x1b[1X");
        assert_eq!(row_text_at(&vt, 0), "c ef");
        // Insert mode on: printing shifts existing text right.
        vt.feed(b"\x1b[2;1Hzz\x1b[2;1H\x1b[4hXY\x1b[4l");
        assert_eq!(row_text_at(&vt, 1), "XYzz");
    }

    #[test]
    fn insert_delete_lines() {
        let mut vt = Vt::new(8, 5);
        vt.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        vt.feed(b"\x1b[2;1H\x1b[L");
        assert_eq!(row_text_at(&vt, 0), "one");
        assert_eq!(row_text_at(&vt, 1), "");
        assert_eq!(row_text_at(&vt, 2), "two");
        assert_eq!(row_text_at(&vt, 3), "three");
        assert_eq!(row_text_at(&vt, 4), "four");
        vt.feed(b"\x1b[2;1H\x1b[2M");
        assert_eq!(row_text_at(&vt, 0), "one");
        assert_eq!(row_text_at(&vt, 1), "three");
        assert_eq!(row_text_at(&vt, 2), "four");
        assert_eq!(row_text_at(&vt, 3), "");
        assert_eq!(row_text_at(&vt, 4), "");
    }

    #[test]
    fn scroll_region_decstbm_and_scrollback() {
        let mut vt = Vt::new(6, 4);
        vt.feed(b"0\r\n1\r\n2\r\n3");
        vt.feed(b"\x1b[2;3r"); // region rows 1..2 (1-based 2..3)
        vt.feed(b"\x1b[3;1H\n");
        assert_eq!(row_text_at(&vt, 0), "0");
        assert_eq!(row_text_at(&vt, 1), "2");
        assert_eq!(row_text_at(&vt, 2), "");
        assert_eq!(row_text_at(&vt, 3), "3");
        // A scroll inside a partial region does not enter scrollback.
        assert_eq!(vt.scrollback_len(), 0);
        // Reset region and scroll the full screen; removed top enters scrollback.
        vt.feed(b"\x1b[r\x1b[4;1H\n");
        assert_eq!(vt.scrollback_len(), 1);
        assert_eq!(row_text_at(&vt, 3), "");
        // SU/SD in region with a deterministic screen.
        vt.feed(b"\x1b[r\x1b[2J\x1b[Hr0\r\nr1\r\nr2\r\nr3");
        vt.feed(b"\x1b[2;3r\x1b[2;1H\x1b[T");
        assert_eq!(row_text_at(&vt, 0), "r0");
        assert_eq!(row_text_at(&vt, 1), "");
        assert_eq!(row_text_at(&vt, 2), "r1");
        assert_eq!(row_text_at(&vt, 3), "r3");
        vt.feed(b"\x1b[2;1H\x1b[S");
        assert_eq!(row_text_at(&vt, 1), "r1");
        assert_eq!(row_text_at(&vt, 2), "");
        // Reverse index at top of region scrolls down.
        vt.feed(b"\x1b[2;1H\x1bM");
        assert_eq!(row_text_at(&vt, 1), "");
        assert_eq!(row_text_at(&vt, 2), "r1");
        // DECSTBM with too-small region is ignored.
        vt.feed(b"\x1b[r\x1b[5;2r");
        vt.feed(b"\x1b[4;1H\n");
        assert_eq!(vt.scrollback_len(), 2);
    }

    #[test]
    fn save_restore_cursor_and_attributes() {
        let mut vt = vt80();
        vt.feed(b"\x1b[5;5H\x1b[31m\x1b7");
        vt.feed(b"\x1b[10;20H\x1b[1;32mX\x1b8");
        assert_eq!(vt.cursor(), Cursor { x: 4, y: 4 });
        vt.feed(b"Y");
        let c = cell(&vt, 4, 4);
        assert_eq!(c.ch, 'Y');
        assert_eq!(c.attr.fg, Color::Indexed(1));
        assert!(!c.attr.bold);
        // CSI s/u behaves the same.
        vt.feed(b"\x1b[2;3H\x1b[s\x1b[9;9H\x1b[uZ");
        assert_eq!(cell(&vt, 1, 2).ch, 'Z');
    }

    #[test]
    fn carriage_return_newline_backspace_tab() {
        let mut vt = vt80();
        vt.feed(b"abc\rX");
        assert_eq!(row_text_at(&vt, 0), "Xbc");
        vt.feed(b"\x08\x08");
        assert_eq!(vt.cursor().x, 0);
        vt.feed(b"\tA");
        assert_eq!(vt.cursor().x, 9);
        assert_eq!(cell(&vt, 0, 8).ch, 'A');
        vt.feed(b"\r\nnext");
        assert_eq!(row_text_at(&vt, 1), "next");
        // Tab stops every 8 columns and TBC clears one.
        vt.feed(b"\x1b[1;1H\x1b[3g\tB");
        assert_eq!(cell(&vt, 0, 79).ch, 'B');
        // VT and FF behave like LF.
        vt.feed(b"\x1b[1;1H\x0bC\r\x0cD");
        assert_eq!(cell(&vt, 1, 0).ch, 'C');
        assert_eq!(cell(&vt, 2, 0).ch, 'D');
    }

    #[test]
    fn sgr_basic_styles_and_colours() {
        let mut vt = vt80();
        vt.feed(b"\x1b[1;2;3;4;7;31;44mX");
        let a = cell(&vt, 0, 0).attr;
        assert!(a.bold && a.dim && a.italic && a.underline && a.reverse);
        assert_eq!(a.fg, Color::Indexed(1));
        assert_eq!(a.bg, Color::Indexed(4));
        vt.feed(b"\x1b[22;23;24;27;39;49mY");
        let a = cell(&vt, 0, 1).attr;
        assert_eq!(a, Attr::default());
        // Bright foreground/background and default reset.
        vt.feed(b"\x1b[92;104mZ");
        let a = cell(&vt, 0, 2).attr;
        assert_eq!(a.fg, Color::Indexed(10));
        assert_eq!(a.bg, Color::Indexed(12));
        vt.feed(b"\x1b[mQ");
        assert_eq!(cell(&vt, 0, 3).attr, Attr::default());
        // Colon subparams for underline (4:3) act as underline only.
        vt.feed(b"\x1b[4:3mU\x1b[24m");
        assert!(cell(&vt, 0, 4).attr.underline);
        assert!(!cell(&vt, 0, 4).attr.italic);
        assert!(!cell(&vt, 0, 5).attr.underline);
    }

    #[test]
    fn sgr_256_and_24bit_colours() {
        let mut vt = vt80();
        vt.feed(b"\x1b[38;5;196mA\x1b[48;5;21mB");
        let a = cell(&vt, 0, 0).attr;
        assert_eq!(a.fg, Color::Indexed(196));
        assert_eq!(a.bg, Color::Default);
        let b = cell(&vt, 0, 1).attr;
        assert_eq!(b.fg, Color::Indexed(196));
        assert_eq!(b.bg, Color::Indexed(21));
        vt.feed(b"\x1b[0;38;2;12;34;56;48;2;200;100;50mC");
        let c = cell(&vt, 0, 2).attr;
        assert_eq!(c.fg, Color::Rgb(12, 34, 56));
        assert_eq!(c.bg, Color::Rgb(200, 100, 50));
        // Underline colour arguments are consumed and ignored.
        vt.feed(b"\x1b[0;58;2;1;2;3;4;38;2;9;8;7mD");
        let d = cell(&vt, 0, 3).attr;
        assert_eq!(d.fg, Color::Rgb(9, 8, 7));
        assert!(d.underline);
        // Palette checks: ANSI 0-15 is the neutral mono ramp, while the
        // xterm cube, grey ramp and truecolor keep real colours.
        for index in 0..16u8 {
            let c = palette_color(index);
            let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
            assert_eq!((r, g, b), (r, r, r), "ANSI {index} must be neutral grey");
        }
        assert_eq!(palette_color(0), 0x1c1c1c);
        assert_eq!(palette_color(6), 0xcccccc);
        assert_eq!(palette_color(15), 0xffffff);
        assert_eq!(palette_color(16), 0x000000);
        assert_eq!(palette_color(196), 0xff0000);
        assert_eq!(palette_color(46), 0x00ff00);
        assert_eq!(palette_color(21), 0x0000ff);
        assert_eq!(palette_color(231), 0xffffff);
        assert_eq!(palette_color(232), 0x080808);
        assert_eq!(palette_color(255), 0xeeeeee);
    }

    #[test]
    fn alternate_screen_1049_restores_main_and_cursor() {
        let mut vt = vt80();
        vt.feed(b"main line\x1b[3;4H");
        let saved_cursor = vt.cursor();
        vt.feed(b"\x1b[?1049h");
        assert!(vt.alt_screen());
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 0 });
        assert_eq!(row_text_at(&vt, 0), "");
        vt.feed(b"alt line\r\nsecond");
        assert_eq!(row_text_at(&vt, 0), "alt line");
        assert!(!vt.dump_text().contains("main line"));
        vt.feed(b"\x1b[?1049l");
        assert!(!vt.alt_screen());
        assert_eq!(row_text_at(&vt, 0), "main line");
        assert_eq!(vt.cursor(), saved_cursor);
        // Basic ?47 and ?1047 alt screen.
        vt.feed(b"\x1b[?47hX");
        assert!(vt.alt_screen());
        vt.feed(b"\x1b[?47l");
        assert!(!vt.alt_screen());
        assert_eq!(row_text_at(&vt, 0), "main line");
        vt.feed(b"\x1b[?1047hY\x1b[?1047l");
        assert!(!vt.alt_screen());
        assert_eq!(row_text_at(&vt, 0), "main line");
    }

    #[test]
    fn alt_screen_never_scrolls_into_scrollback() {
        let mut vt = Vt::new(8, 2);
        vt.feed(b"\x1b[?1049h");
        for _ in 0..10 {
            vt.feed(b"x\r\n");
        }
        assert_eq!(vt.scrollback_len(), 0);
        vt.feed(b"\x1b[?1049l");
        assert_eq!(vt.scrollback_len(), 0);
        // Main screen does collect scrollback.
        for _ in 0..10 {
            vt.feed(b"y\r\n");
        }
        assert!(vt.scrollback_len() >= 8);
    }

    #[test]
    fn wide_characters_and_overwrite() {
        let mut vt = Vt::new(6, 2);
        vt.feed("a中b".as_bytes());
        let c0 = cell(&vt, 0, 0);
        assert_eq!(c0.ch, 'a');
        assert_eq!(c0.width, 1);
        let c1 = cell(&vt, 0, 1);
        assert_eq!(c1.ch, '中');
        assert_eq!(c1.width, 2);
        let c2 = cell(&vt, 0, 2);
        assert_eq!(c2.width, 0);
        let c3 = cell(&vt, 0, 3);
        assert_eq!(c3.ch, 'b');
        assert_eq!(row_text_at(&vt, 0), "a中b");
        // Overwrite the lead cell of the wide glyph with a narrow one.
        vt.feed(b"\r\n\x1b[1;2Hx");
        assert_eq!(row_text_at(&vt, 0), "ax b");
        // Writing at the continuation cell clears the lead cell too.
        let mut vt = Vt::new(6, 2);
        vt.feed("a中b".as_bytes());
        vt.feed(b"\x1b[1;3Hx");
        assert_eq!(row_text_at(&vt, 0), "a xb");
        assert_eq!(cell(&vt, 0, 0).ch, 'a');
        assert_eq!(cell(&vt, 0, 1).ch, ' ');
        // Wide glyph at the last column wraps to the next line.
        let mut vt = Vt::new(4, 2);
        vt.feed("abc中".as_bytes());
        assert_eq!(row_text_at(&vt, 0), "abc");
        assert_eq!(row_text_at(&vt, 1), "中");
        assert_eq!(vt.cursor(), Cursor { x: 2, y: 1 });
        // A wide glyph that does not fit on a one-row screen scrolls it.
        let mut vt = Vt::new(3, 1);
        vt.feed("ab中".as_bytes());
        assert_eq!(vt.scrollback_len(), 1);
        assert_eq!(row_text_at(&vt, 0), "中");
    }

    #[test]
    fn combining_marks_attach_without_advancing() {
        let mut vt = vt80();
        vt.feed("e\u{0301}x".as_bytes());
        assert_eq!(vt.cursor().x, 2);
        let c = cell(&vt, 0, 0);
        assert_eq!(c.ch, 'e');
        assert_eq!(c.combining, '\u{0301}');
        assert_eq!(cell(&vt, 0, 1).ch, 'x');
        assert_eq!(vt.dump_text().lines().next().unwrap(), "e\u{0301}x");
        // ZWJ and variation selectors are zero width and do not advance.
        let x = vt.cursor().x;
        vt.feed("\u{200d}\u{fe0f}".as_bytes());
        assert_eq!(vt.cursor().x, x);
        let mut vt = Vt::new(8, 1);
        vt.feed("e\u{0301}".as_bytes());
        assert_eq!(vt.copied_text(0, 0, 0, 0), "e\u{0301}");
    }

    #[test]
    fn autowrap_and_pending_wrap() {
        let mut vt = Vt::new(5, 3);
        vt.feed(b"abcde");
        assert_eq!(vt.cursor(), Cursor { x: 4, y: 0 });
        assert_eq!(row_text_at(&vt, 0), "abcde");
        vt.feed(b"f");
        assert_eq!(row_text_at(&vt, 0), "abcde");
        assert_eq!(row_text_at(&vt, 1), "f");
        assert_eq!(vt.cursor(), Cursor { x: 1, y: 1 });
        // A CR cancels pending wrap and stays on the same row.
        vt.feed(b"\x1b[1;1H12345\rX");
        assert_eq!(row_text_at(&vt, 0), "X2345");
        // Backspace at a pending wrap clears the flag instead of moving twice.
        vt.feed(b"\x1b[2;1Habcd");
        vt.feed(b"\x1b[5G5\x08Z");
        assert_eq!(vt.cursor().x, 4);
        assert_eq!(row_text_at(&vt, 1), "abcdZ");
        // Autowrap off overwrites at the last column.
        let mut vt = Vt::new(5, 2);
        vt.feed(b"\x1b[?7l1234567");
        assert_eq!(row_text_at(&vt, 0), "12347");
        vt.feed(b"\x1b[?7h\r\nabcdef");
        // "abcde" fills row 1; "f" wraps and scrolls the 2-row screen.
        assert_eq!(row_text_at(&vt, 0), "abcde");
        assert_eq!(row_text_at(&vt, 1), "f");
    }

    #[test]
    fn resize_preserves_content_and_clamps() {
        let mut vt = Vt::new(6, 3);
        vt.feed(b"hello\r\nworld\x1b[3;6H");
        vt.resize(10, 5);
        assert_eq!(vt.cols(), 10);
        assert_eq!(vt.rows(), 5);
        assert_eq!(row_text_at(&vt, 0), "hello");
        assert_eq!(row_text_at(&vt, 1), "world");
        assert_eq!(vt.cursor(), Cursor { x: 5, y: 2 });
        vt.feed(b"X");
        assert_eq!(vt.cursor().x, 6);
        vt.resize(4, 2);
        assert_eq!(row_text_at(&vt, 0), "hell");
        assert_eq!(row_text_at(&vt, 1), "worl");
        assert_eq!(vt.cursor(), Cursor { x: 3, y: 1 });
        // Scroll region is reset to the full new screen.
        vt.feed(b"\x1b[1;1H\n\n");
        assert_eq!(vt.scrollback_len(), 1);
        // Growing again adds blank rows and columns.
        vt.resize(7, 3);
        assert_eq!(row_text_at(&vt, 2), "");
        assert_eq!(vt.display_row(2).len(), 7);
        // Wide glyph cut at the edge becomes a blank.
        let mut vt = Vt::new(4, 1);
        vt.feed("ab中".as_bytes());
        vt.resize(3, 1);
        assert_eq!(row_text_at(&vt, 0), "ab");
        assert_eq!(cell(&vt, 0, 2).width, 1);
    }

    #[test]
    fn osc_title_and_hyperlinks() {
        let mut vt = vt80();
        vt.feed(b"\x1b]0;hello title\x07");
        assert_eq!(vt.title(), "hello title");
        vt.feed(b"\x1b]2;second title\x1b\\");
        assert_eq!(vt.title(), "second title");
        // Other OSC (e.g. colour queries) are ignored.
        vt.feed(b"\x1b]10;rgb:ffff/ffff/ffff\x07");
        assert_eq!(vt.title(), "second title");
        // OSC 8 hyperlink on cells until an empty URI ends it.
        vt.feed(b"\x1b]8;id=foo;https://example.com\x1b\\link\x1b]8;;\x1b\\ plain");
        let l = cell(&vt, 0, 0);
        let id = l.attr.link.expect("link id");
        assert_eq!(vt.hyperlink(id), Some("https://example.com"));
        assert_eq!(l.ch, 'l');
        assert_eq!(cell(&vt, 0, 3).attr.link, Some(id));
        assert_eq!(cell(&vt, 0, 5).attr.link, None);
        assert_eq!(vt.hyperlink(0), None);
        // Same URI reuses the id; a new URI gets a new id.
        vt.feed(b"\x1b]8;;https://example.com\x1b\\A\x1b]8;;https://rigel.example\x1b\\B\x1b]8;;\x1b\\");
        assert_eq!(cell(&vt, 0, 10).attr.link, Some(id));
        let id2 = cell(&vt, 0, 11).attr.link.expect("second link");
        assert_ne!(id, id2);
        assert_eq!(vt.hyperlink(id2), Some("https://rigel.example"));
    }

    #[test]
    fn cursor_visibility_and_style() {
        let mut vt = vt80();
        assert!(vt.cursor_visible());
        assert_eq!(vt.cursor_style(), CursorStyle::Block);
        vt.feed(b"\x1b[?25l");
        assert!(!vt.cursor_visible());
        vt.feed(b"\x1b[?25h");
        assert!(vt.cursor_visible());
        vt.feed(b"\x1b[4 q");
        assert_eq!(vt.cursor_style(), CursorStyle::Underline);
        vt.feed(b"\x1b[5 q");
        assert_eq!(vt.cursor_style(), CursorStyle::Bar);
        vt.feed(b"\x1b[2 q");
        assert_eq!(vt.cursor_style(), CursorStyle::Block);
        vt.feed(b"\x1b[0 q");
        assert_eq!(vt.cursor_style(), CursorStyle::Block);
    }

    #[test]
    fn bracketed_paste_and_payload_cleanup() {
        let mut vt = vt80();
        assert!(!vt.bracketed_paste());
        assert_eq!(vt.paste_bytes("hi\nthere"), b"hi\nthere".to_vec());
        vt.feed(b"\x1b[?2004h");
        assert!(vt.bracketed_paste());
        assert_eq!(vt.paste_bytes("hi"), b"\x1b[200~hi\x1b[201~".to_vec());
        let cleaned = vt.paste_bytes("a\x1b[201~b");
        assert_eq!(cleaned, b"\x1b[200~ab\x1b[201~".to_vec());
        vt.feed(b"\x1b[?2004l");
        assert!(!vt.bracketed_paste());
    }

    #[test]
    fn mouse_modes_x10_and_sgr() {
        let mut vt = vt80();
        assert_eq!(vt.mouse_mode(), MouseMode::Off);
        assert_eq!(vt.mouse_sequence(MouseAction::Down(0), 2, 3), None);
        vt.feed(b"\x1b[?1000h");
        assert_eq!(vt.mouse_mode(), MouseMode::Click);
        // X10: press left at col 2 row 3 => Cb=32, Cx=35, Cy=36.
        assert_eq!(
            vt.mouse_sequence(MouseAction::Down(0), 2, 3),
            Some(vec![0x1b, b'[', b'M', 32, 35, 36])
        );
        // X10 release reports button 3 => 35.
        assert_eq!(
            vt.mouse_sequence(MouseAction::Up(0), 2, 3),
            Some(vec![0x1b, b'[', b'M', 35, 35, 36])
        );
        // Wheel up/down are reported in click mode.
        assert_eq!(
            vt.mouse_sequence(MouseAction::WheelUp, 0, 0),
            Some(vec![0x1b, b'[', b'M', 96, 33, 33])
        );
        assert_eq!(
            vt.mouse_sequence(MouseAction::WheelDown, 0, 0),
            Some(vec![0x1b, b'[', b'M', 97, 33, 33])
        );
        // Click mode does not report motion.
        assert_eq!(vt.mouse_sequence(MouseAction::Motion(0), 1, 1), None);
        vt.feed(b"\x1b[?1002h");
        assert_eq!(vt.mouse_mode(), MouseMode::Drag);
        // Motion adds 32; right button is 2, so 34 -> X10 66.
        assert_eq!(
            vt.mouse_sequence(MouseAction::Motion(2), 1, 1),
            Some(vec![0x1b, b'[', b'M', 66, 34, 34])
        );
        // SGR encoding.
        vt.feed(b"\x1b[?1006h");
        assert!(vt.sgr_mouse());
        assert_eq!(
            vt.mouse_sequence(MouseAction::Down(0), 4, 6),
            Some(b"\x1b[<0;5;7M".to_vec())
        );
        assert_eq!(
            vt.mouse_sequence(MouseAction::Up(0), 4, 6),
            Some(b"\x1b[<0;5;7m".to_vec())
        );
        assert_eq!(
            vt.mouse_sequence(MouseAction::WheelDown, 4, 6),
            Some(b"\x1b[<65;5;7M".to_vec())
        );
        assert_eq!(
            vt.mouse_sequence(MouseAction::Motion(1), 4, 6),
            Some(b"\x1b[<33;5;7M".to_vec())
        );
        vt.feed(b"\x1b[?1003h");
        assert_eq!(vt.mouse_mode(), MouseMode::Any);
        vt.feed(b"\x1b[?1003l\x1b[?1000l\x1b[?1006l");
        assert_eq!(vt.mouse_mode(), MouseMode::Off);
        assert!(!vt.sgr_mouse());
        assert_eq!(vt.mouse_sequence(MouseAction::Down(0), 0, 0), None);
    }

    #[test]
    fn scrollback_view_and_copy_text() {
        let mut vt = Vt::new(8, 2);
        for i in 0..6 {
            vt.feed(format!("line{i}\r\n").as_bytes());
        }
        assert_eq!(vt.scrollback_len(), 5);
        assert_eq!(vt.scroll_offset(), 0);
        assert_eq!(row_text_at(&vt, 0), "line5");
        vt.scroll_up(2);
        assert_eq!(vt.scroll_offset(), 2);
        assert_eq!(row_text_at(&vt, 0), "line3");
        assert_eq!(row_text_at(&vt, 1), "line4");
        vt.scroll_up(99);
        assert_eq!(vt.scroll_offset(), 5);
        assert_eq!(row_text_at(&vt, 0), "line0");
        assert_eq!(row_text_at(&vt, 1), "line1");
        vt.scroll_down(4);
        assert_eq!(vt.scroll_offset(), 1);
        assert_eq!(row_text_at(&vt, 0), "line4");
        assert_eq!(row_text_at(&vt, 1), "line5");
        // Copy across two visible lines with order normalization.
        let copied = vt.copied_text(1, 7, 0, 0);
        assert_eq!(copied, "line4\nline5");
        assert_eq!(vt.copied_text(0, 0, 0, 7), "line4");
        // New scrollback lines keep the scrolled view stable.
        vt.scroll_up(1);
        assert_eq!(row_text_at(&vt, 0), "line3");
        vt.feed(b"new\r\n");
        // One new scrollback line arrived, so the offset grows by one and
        // the scrolled view stays on the same lines.
        assert_eq!(vt.scroll_offset(), 3);
        assert_eq!(row_text_at(&vt, 0), "line3");
        assert_eq!(row_text_at(&vt, 1), "line4");
        // ED 3 clears the scrollback.
        vt.feed(b"\x1b[3J");
        assert_eq!(vt.scrollback_len(), 0);
        assert_eq!(vt.scroll_offset(), 0);
        // Alt screen has no scrollback view.
        vt.feed(b"\x1b[?1049h");
        vt.scroll_up(5);
        assert_eq!(vt.scroll_offset(), 0);
    }

    #[test]
    fn copy_range_skips_wide_continuation_cells() {
        let mut vt = Vt::new(10, 1);
        vt.feed("a中b  ".as_bytes());
        assert_eq!(vt.copied_text(0, 0, 0, 4), "a中b");
        // Copying from the continuation cell still yields the base glyph.
        assert_eq!(vt.copied_text(0, 2, 0, 2), "中");
        assert_eq!(vt.copied_text(0, 1, 0, 2), "中");
    }

    #[test]
    fn dsr_and_device_attributes_replies() {
        let mut vt = vt80();
        vt.feed(b"\x1b[4;6H\x1b[6n");
        assert_eq!(vt.take_responses(), b"\x1b[4;6R".to_vec());
        assert!(vt.take_responses().is_empty());
        vt.feed(b"\x1b[5n");
        assert_eq!(vt.take_responses(), b"\x1b[0n".to_vec());
        vt.feed(b"\x1b[c");
        assert_eq!(vt.take_responses(), b"\x1b[?1;2c".to_vec());
    }

    #[test]
    fn app_cursor_keys_mode() {
        let mut vt = vt80();
        assert!(!vt.app_cursor_keys());
        vt.feed(b"\x1b[?1h");
        assert!(vt.app_cursor_keys());
        vt.feed(b"\x1b[?1l");
        assert!(!vt.app_cursor_keys());
    }

    #[test]
    fn utf8_incremental_and_bel_characters() {
        let mut vt = Vt::new(8, 2);
        let bytes = "héllo €".as_bytes();
        for b in bytes {
            vt.feed(&[*b]);
        }
        assert_eq!(row_text_at(&vt, 0), "héllo €");
        // Invalid UTF-8 bytes do not panic and do not print.
        vt.feed(b"\xff\xfe");
        assert_eq!(row_text_at(&vt, 0), "héllo €");
        // Split escape sequence across feeds.
        vt.feed(b"\x1b[");
        vt.feed(b"2;3H");
        assert_eq!(vt.cursor(), Cursor { x: 2, y: 1 });
    }

    #[test]
    fn ris_reset_and_unknown_sequences() {
        let mut vt = vt80();
        vt.feed(b"\x1b[31mhello\x1b[5;5H\x1b[?25l\x1b]2;title\x07");
        vt.feed(b"\x1b[?9999h\x1b[999z\x1b[>0c");
        vt.feed(b"\x1bPignored payload\x1b\\\x1b[2J");
        assert_eq!(vt.dump_text().trim(), "");
        let secondary = vt.take_responses();
        assert_eq!(secondary, b"\x1b[>0;0;0c".to_vec());
        assert!(!vt.cursor_visible());
        vt.feed(b"\x1b[5;5H\x1b[31mX\x1bc");
        assert_eq!(vt.cursor(), Cursor { x: 0, y: 0 });
        assert!(vt.cursor_visible());
        assert_eq!(vt.title(), "");
        assert_eq!(vt.attr, Attr::default());
        assert!(!vt.alt_screen());
        assert!(vt.take_responses().is_empty());
    }

    #[test]
    fn dcs_and_osc_st_termination() {
        let mut vt = vt80();
        vt.feed(b"\x1b]2;a\x1b\\after");
        assert_eq!(vt.title(), "a");
        assert_eq!(row_text_at(&vt, 0), "after");
        vt.feed(b"\x1b_app\x1b\\ok");
        assert_eq!(row_text_at(&vt, 0), "afterok");
        // ESC inside OSC without backslash cancels the OSC.
        vt.feed(b"\x1b]2;bad\x1bmore");
        assert_eq!(vt.title(), "a");
    }

    #[test]
    fn erase_uses_current_background_and_style_reset() {
        let mut vt = vt80();
        vt.feed(b"\x1b[44m\x1b[2JX");
        let blank = cell(&vt, 5, 5);
        assert_eq!(blank.ch, ' ');
        assert_eq!(blank.attr.bg, Color::Indexed(4));
        let x = cell(&vt, 0, 0);
        assert_eq!(x.attr.bg, Color::Indexed(4));
        vt.feed(b"\x1b[0m");
        assert_eq!(vt.attr, Attr::default());
    }

    #[test]
    fn combination_of_rep_and_ed3() {
        let mut vt = Vt::new(8, 2);
        vt.feed(b"ab\x1b[3b");
        assert_eq!(row_text_at(&vt, 0), "abbbb");
        // Cursor report is 1-based.
        vt.feed(b"\x1b[6n");
        assert_eq!(vt.take_responses(), b"\x1b[1;6R".to_vec());
    }
}
