//! Framebuffer text console with a boot splash, a shell view, colors, a
//! cursor and scrolling.
//!
//! Every character written to the console is also mirrored to COM1 so the
//! headless QEMU test can see exactly what the user sees.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use bootloader_api::info::{FrameBuffer, FrameBufferInfo, PixelFormat};
use kernel::gfx::PixelFormat as GfxFormat;
use noto_sans_mono_bitmap::{
    FontWeight, RasterHeight, RasterizedChar, get_raster, get_raster_width,
};

use crate::serial;
use crate::sync::SpinLock;

pub const BG: u32 = 0x0b0f14;
const BG_HEADER: u32 = 0x111827;
pub const TEXT: u32 = 0xdbe4ee;
pub const DIM: u32 = 0x7c8a9a;
pub const ACCENT: u32 = 0x5eead4;
pub const ACCENT_ALT: u32 = 0x93c5fd;
pub const ERROR: u32 = 0xf87171;
const PANIC_BG: u32 = 0x1a0b0b;

const FONT: FontWeight = FontWeight::Regular;
const BODY_FONT: RasterHeight = RasterHeight::Size16;
const TITLE_FONT: RasterHeight = RasterHeight::Size32;
const HEADER_HEIGHT: usize = 60;

/// One visible shell character cell, kept so the shell can be redrawn after
/// the desktop GUI closes.
#[derive(Clone, Copy)]
struct ShellCell {
    ch: u8,
    fg: u32,
    bg: u32,
}

impl ShellCell {
    const EMPTY: Self = Self {
        ch: 0,
        fg: TEXT,
        bg: BG,
    };
}

struct Console {
    buffer: &'static mut [u8],
    info: FrameBufferInfo,
    cell_w: usize,
    cell_h: usize,
    origin_x: usize,
    origin_y: usize,
    cols: usize,
    rows: usize,
    col: usize,
    row: usize,
    fg: u32,
    bg: u32,
    cursor_drawn: bool,
    shell_mode: bool,
    boot_x: usize,
    boot_y: usize,
    boot_row: usize,
    grid: Vec<ShellCell>,
}

static CONSOLE: SpinLock<Option<Console>> = SpinLock::new(None);

/// When set, console output is captured here instead of drawn or mirrored to
/// serial. The desktop Terminal app uses this to run shell commands and show
/// their output inside its window.
static CAPTURE: SpinLock<Option<String>> = SpinLock::new(None);

/// Starts redirecting console output into a capture buffer.
pub fn begin_capture() {
    *CAPTURE.lock() = Some(String::new());
}

/// Stops capture and returns the captured text. Returns an empty string when
/// no capture was active.
pub fn end_capture() -> String {
    CAPTURE.lock().take().unwrap_or_default()
}

/// Starts a nested capture for one pipeline stage, returning the previous
/// capture buffer (if any) so it can be restored afterwards.
pub fn begin_nested_capture() -> Option<String> {
    let mut guard = CAPTURE.lock();
    let previous = guard.take();
    *guard = Some(String::new());
    previous
}

/// Ends a nested capture and restores the previous capture buffer.
pub fn end_nested_capture(previous: Option<String>) -> String {
    let mut guard = CAPTURE.lock();
    let captured = guard.take().unwrap_or_default();
    *guard = previous;
    captured
}


/// Takes ownership of the bootloader framebuffer and shows a blank boot view.
pub fn init(framebuffer: FrameBuffer) {
    let info = framebuffer.info();
    let buffer = framebuffer.into_buffer();
    let cell_w = get_raster_width(FONT, BODY_FONT).max(1);
    let cell_h = BODY_FONT.val();
    let margin_x = 28.min(info.width / 10);
    let origin_y = (HEADER_HEIGHT + 16).min(info.height / 4);
    let cols = info.width.saturating_sub(margin_x * 2) / cell_w;
    let rows = info.height.saturating_sub(origin_y + 12) / cell_h;

    let console = Console {
        buffer,
        info,
        cell_w,
        cell_h,
        origin_x: margin_x,
        origin_y,
        cols: cols.max(1),
        rows: rows.max(1),
        col: 0,
        row: 0,
        fg: TEXT,
        bg: BG,
        cursor_drawn: false,
        shell_mode: false,
        boot_x: margin_x,
        boot_y: origin_y,
        boot_row: 0,
        grid: Vec::new(),
    };
    *CONSOLE.lock() = Some(console);
}

/// Writes formatted text to the console (and therefore to serial), or to the
/// capture buffer while the Terminal app holds a capture.
pub fn write_fmt(args: fmt::Arguments<'_>) {
    if let Some(buffer) = CAPTURE.lock().as_mut() {
        let _ = buffer.write_fmt(args);
        return;
    }
    if let Some(console) = CONSOLE.lock().as_mut() {
        let _ = console.write_fmt(args);
    }
}

/// Writes one raw console byte. Used for typed echo and Backspace.
pub fn put_byte(byte: u8) {
    if let Some(buffer) = CAPTURE.lock().as_mut() {
        buffer.push(byte as char);
        return;
    }
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.put_byte(byte);
    }
}

/// Writes raw bytes to the console (and therefore to serial in shell mode).
pub fn write_bytes(bytes: &[u8]) {
    for byte in bytes {
        put_byte(*byte);
    }
}

/// Tries to write formatted text without waiting for the console lock.
/// Used by user fault handlers, which must not deadlock if the fault happened
/// while the console lock was held.
pub fn try_write_fmt(args: fmt::Arguments<'_>) -> bool {
    if let Some(buffer) = CAPTURE.lock().as_mut() {
        let _ = buffer.write_fmt(args);
        return true;
    }
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(console) = guard.as_mut() {
            let _ = console.write_fmt(args);
            return true;
        }
    }
    false
}

/// Raw view of the framebuffer for the GUI runtime.
pub struct RawFramebuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub width: i32,
    pub height: i32,
    /// Bytes per row, including any pitch padding.
    pub stride: usize,
    pub bytes_per_pixel: usize,
    pub format: GfxFormat,
}

/// Returns the framebuffer pointer and layout so the GUI can draw into it.
pub fn raw_framebuffer() -> Option<RawFramebuffer> {
    let guard = CONSOLE.lock();
    let console = guard.as_ref()?;
    let format = match console.info.pixel_format {
        PixelFormat::Rgb => GfxFormat::Rgb,
        PixelFormat::Bgr => GfxFormat::Bgr,
        PixelFormat::U8 => GfxFormat::Luma,
        // Unknown formats are treated as BGR, which is what QEMU uses.
        _ => GfxFormat::Bgr,
    };
    Some(RawFramebuffer {
        ptr: console.buffer.as_ptr() as *mut u8,
        len: console.buffer.len(),
        width: console.info.width as i32,
        height: console.info.height as i32,
        stride: console.info.stride * console.info.bytes_per_pixel,
        bytes_per_pixel: console.info.bytes_per_pixel,
        format,
    })
}

/// Repaints the shell screen from the saved cell grid, for example after the
/// desktop GUI closes. Does not write to serial.
pub fn redraw() {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.redraw_shell();
    }
}

/// Returns the framebuffer width and height in pixels.
pub fn dimensions() -> Option<(i32, i32)> {
    let guard = CONSOLE.lock();
    guard
        .as_ref()
        .map(|console| (console.info.width as i32, console.info.height as i32))
}

/// Sets the foreground and background colors for following text. Colour
/// changes are ignored while output is captured for the Terminal app.
pub fn set_colors(fg: u32, bg: u32) {
    if CAPTURE.lock().is_some() {
        return;
    }
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.set_colors(fg, bg);
    }
}

/// Draws the centered AEGIS boot splash. Status lines appear below it.
pub fn boot_splash() {
    let mut guard = CONSOLE.lock();
    if let Some(console) = guard.as_mut() {
        console.draw_boot_splash();
    }
}

/// Adds a `[ OK ]` or `[FAIL]` status line to the boot screen and serial log.
pub fn boot_line(ok: bool, text: &str) {
    let mut guard = CONSOLE.lock();
    if let Some(console) = guard.as_mut() {
        console.draw_boot_line(ok, text);
    }
    // Mirror the line to serial. The console lock is still held, which keeps
    // status lines in order with the other mirrored text.
    serial::write_str(if ok { "[ OK ] " } else { "[FAIL] " });
    serial::write_str(text);
    serial::write_byte(b'\n');
}

/// Adds a plain text line to the boot screen and mirrors it to COM1. Used for
/// passphrase prompts and messages during boot.
pub fn boot_output(text: &str) {
    {
        let mut guard = CONSOLE.lock();
        if let Some(console) = guard.as_mut() {
            console.draw_boot_text(text);
        }
    }
    serial::write_str(text);
    serial::write_byte(b'\n');
}

/// True when the console has switched from the boot splash to the shell view.
pub fn shell_active() -> bool {
    CONSOLE
        .lock()
        .as_ref()
        .map(|console| console.shell_mode)
        .unwrap_or(false)
}

/// Like [`boot_line`], but formats the text into a fixed stack buffer first.
pub fn boot_line_fmt(ok: bool, args: fmt::Arguments<'_>) {
    let mut line = StackLine::<160>::new();
    let _ = line.write_fmt(args);
    boot_line(ok, line.as_str());
}

/// Switches from the boot splash to the shell view.
pub fn enter_shell() {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.enter_shell();
    }
}

/// Clears the terminal area and writes the standard clear sequence to serial.
pub fn clear() {
    if CAPTURE.lock().is_some() {
        return;
    }
    let mut guard = CONSOLE.lock();
    if let Some(console) = guard.as_mut() {
        console.clear_terminal();
    }
    serial::write_str("\x1b[2J\x1b[H");
}

/// Shows a panic banner on the framebuffer if the console lock is free.
///
/// The panic path must never wait for a lock, so this uses `try_lock` and is
/// skipped if the panicking code already holds the console.
pub fn show_panic_banner() {
    if let Some(mut guard) = CONSOLE.try_lock() {
        if let Some(console) = guard.as_mut() {
            console.draw_panic_banner();
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            self.put_byte(byte);
        }
        Ok(())
    }
}

fn red(color: u32) -> u8 {
    ((color >> 16) & 0xff) as u8
}

fn green(color: u32) -> u8 {
    ((color >> 8) & 0xff) as u8
}

fn blue(color: u32) -> u8 {
    (color & 0xff) as u8
}

fn pack(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn blend(bg: u32, fg: u32, intensity: u8) -> u32 {
    let t = intensity as u32;
    let inv = 255 - t;
    let r = (red(bg) as u32 * inv + red(fg) as u32 * t) / 255;
    let g = (green(bg) as u32 * inv + green(fg) as u32 * t) / 255;
    let b = (blue(bg) as u32 * inv + blue(fg) as u32 * t) / 255;
    pack(r as u8, g as u8, b as u8)
}

fn text_width(text: &str, size: RasterHeight, scale: usize, spacing: usize) -> usize {
    let count = text.chars().count();
    if count == 0 {
        return 0;
    }
    count * get_raster_width(FONT, size) * scale + (count - 1) * spacing
}

fn glyph_for(c: char, size: RasterHeight) -> Option<RasterizedChar> {
    get_raster(c, FONT, size)
        .or_else(|| get_raster('?', FONT, size))
        .or_else(|| get_raster(' ', FONT, size))
}

impl Console {
    fn stride_bytes(&self) -> usize {
        self.info.stride * self.info.bytes_per_pixel
    }

    fn byte_offset(&self, x: usize, y: usize) -> Option<usize> {
        if x >= self.info.width || y >= self.info.height {
            return None;
        }
        let offset = (y * self.info.stride + x) * self.info.bytes_per_pixel;
        if offset + self.info.bytes_per_pixel > self.buffer.len() {
            None
        } else {
            Some(offset)
        }
    }

    fn write_pixel(&mut self, x: usize, y: usize, color: u32) {
        let Some(offset) = self.byte_offset(x, y) else {
            return;
        };
        let r = red(color);
        let g = green(color);
        let b = blue(color);
        let bytes = match self.info.pixel_format {
            PixelFormat::Rgb => [r, g, b, 0],
            PixelFormat::Bgr => [b, g, r, 0],
            PixelFormat::U8 => {
                let luma = ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8;
                [luma, 0, 0, 0]
            }
            // Unknown formats are treated as BGR, which is what QEMU uses.
            _ => [b, g, r, 0],
        };
        let count = self.info.bytes_per_pixel.min(bytes.len());
        self.buffer[offset..offset + count].copy_from_slice(&bytes[..count]);
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        let x_end = x.saturating_add(w).min(self.info.width);
        let y_end = y.saturating_add(h).min(self.info.height);
        for py in y..y_end {
            for px in x..x_end {
                self.write_pixel(px, py, color);
            }
        }
    }

    fn draw_raster(
        &mut self,
        raster: &RasterizedChar,
        x: usize,
        y: usize,
        fg: u32,
        bg: u32,
        scale: usize,
    ) {
        let scale = scale.max(1);
        for (dy, row) in raster.raster().iter().enumerate() {
            for (dx, intensity) in row.iter().enumerate() {
                if *intensity == 0 {
                    continue;
                }
                let color = blend(bg, fg, *intensity);
                let px = x + dx * scale;
                let py = y + dy * scale;
                if scale == 1 {
                    self.write_pixel(px, py, color);
                } else {
                    self.fill_rect(px, py, scale, scale, color);
                }
            }
        }
    }

    fn draw_glyph(
        &mut self,
        c: char,
        x: usize,
        y: usize,
        fg: u32,
        bg: u32,
        size: RasterHeight,
        scale: usize,
    ) {
        if let Some(raster) = glyph_for(c, size) {
            self.draw_raster(&raster, x, y, fg, bg, scale);
        }
    }

    /// Draws text at pixel coordinates and returns the x coordinate after it.
    fn draw_text(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        fg: u32,
        bg: u32,
        size: RasterHeight,
        scale: usize,
        spacing: usize,
    ) -> usize {
        let advance = get_raster_width(FONT, size) * scale + spacing;
        let mut cursor_x = x;
        for c in text.chars() {
            self.draw_glyph(c, cursor_x, y, fg, bg, size, scale);
            cursor_x += advance;
        }
        cursor_x
    }

    fn draw_centered(
        &mut self,
        y: usize,
        text: &str,
        fg: u32,
        bg: u32,
        size: RasterHeight,
        scale: usize,
        spacing: usize,
    ) {
        let width = text_width(text, size, scale, spacing);
        let x = self.info.width.saturating_sub(width) / 2;
        self.draw_text(x, y, text, fg, bg, size, scale, spacing);
    }

    fn draw_boot_splash(&mut self) {
        self.shell_mode = false;
        self.cursor_drawn = false;
        let width = self.info.width;
        let height = self.info.height;
        self.fill_rect(0, 0, width, height, BG);

        // Thin color bars top and bottom.
        self.fill_rect(0, 0, width, 4, ACCENT);
        self.fill_rect(0, height.saturating_sub(4), width, 4, 0x134e4a);

        let title = "AEGIS";
        let title_scale = if width >= 900 { 3 } else { 2 };
        let title_spacing = 10;
        let title_w = text_width(title, TITLE_FONT, title_scale, title_spacing);
        let title_y = (height / 4).max(20);
        let title_x = width.saturating_sub(title_w) / 2;
        self.draw_text(
            title_x,
            title_y,
            title,
            ACCENT,
            BG,
            TITLE_FONT,
            title_scale,
            title_spacing,
        );

        let bar_y = title_y + TITLE_FONT.val() * title_scale + 14;
        self.fill_rect(title_x, bar_y, title_w, 3, ACCENT);
        self.draw_centered(
            bar_y + 22,
            "PRIVATE BY DEFAULT. BUILT TO CODE.",
            TEXT,
            BG,
            BODY_FONT,
            1,
            0,
        );
        self.draw_centered(
            bar_y + 48,
            "Aegis 0.15 - Fifteenth Light   |   Mark Sikorski (Ventqe)",
            DIM,
            BG,
            BODY_FONT,
            1,
            0,
        );

        self.boot_x = width.saturating_sub(680) / 2;
        self.boot_x = self.boot_x.max(20);
        let max_boot_y = height.saturating_sub(17 * 20 + 16);
        self.boot_y = (bar_y + 100).min(max_boot_y);
        self.boot_row = 0;
    }

    fn draw_boot_line(&mut self, ok: bool, text: &str) {
        let y = self.boot_y + self.boot_row * 20;
        self.boot_row += 1;
        if y + self.cell_h >= self.info.height {
            return;
        }
        let (status, color) = if ok { ("[ OK ]", ACCENT) } else { ("[FAIL]", ERROR) };
        let x = self.boot_x;
        self.draw_text(x, y, status, color, BG, BODY_FONT, 1, 0);
        self.draw_text(
            x + 7 * self.cell_w,
            y,
            text,
            TEXT,
            BG,
            BODY_FONT,
            1,
            0,
        );
    }

    fn draw_boot_text(&mut self, text: &str) {
        if self.shell_mode {
            return;
        }
        let y = self.boot_y + self.boot_row * 20;
        self.boot_row += 1;
        if y + self.cell_h >= self.info.height {
            return;
        }
        self.draw_text(self.boot_x, y, text, TEXT, BG, BODY_FONT, 1, 0);
    }

    fn draw_header(&mut self) {
        let width = self.info.width;
        self.fill_rect(0, 0, width, HEADER_HEIGHT, BG_HEADER);
        self.fill_rect(0, HEADER_HEIGHT, width, 2, ACCENT);

        let y = 20;
        let x = self.origin_x;
        let after_title = self.draw_text(x, y, "AEGIS", ACCENT, BG_HEADER, BODY_FONT, 1, 0);
        self.draw_text(
            after_title + 10,
            y,
            "// SHELL",
            TEXT,
            BG_HEADER,
            BODY_FONT,
            1,
            0,
        );

        let right = "privacy-first | local only";
        let right_w = text_width(right, BODY_FONT, 1, 0);
        let right_x = width.saturating_sub(self.origin_x + right_w);
        if right_x > after_title + 100 {
            self.draw_text(right_x, y, right, DIM, BG_HEADER, BODY_FONT, 1, 0);
        }
    }

    fn reset_grid(&mut self) {
        let total = self.cols.saturating_mul(self.rows);
        self.grid.clear();
        self.grid.resize(total, ShellCell::EMPTY);
    }

    fn scroll_grid(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        if cols == 0 || rows == 0 || self.grid.len() != cols.saturating_mul(rows) {
            return;
        }
        for row in 0..rows.saturating_sub(1) {
            for col in 0..cols {
                self.grid[row * cols + col] = self.grid[(row + 1) * cols + col];
            }
        }
        for col in 0..cols {
            self.grid[(rows - 1) * cols + col] = ShellCell::EMPTY;
        }
    }

    fn redraw_shell(&mut self) {
        if !self.shell_mode {
            return;
        }
        self.cursor_drawn = false;
        self.fill_rect(0, 0, self.info.width, self.info.height, BG);
        self.draw_header();
        if self.grid.len() == self.cols.saturating_mul(self.rows) {
            for row in 0..self.rows {
                for col in 0..self.cols {
                    let cell = self.grid[row * self.cols + col];
                    if cell.ch == 0 {
                        continue;
                    }
                    let (x, y) = self.cell_origin(col, row);
                    if cell.bg != BG {
                        self.fill_rect(x, y, self.cell_w, self.cell_h, cell.bg);
                    }
                    self.draw_glyph(cell.ch as char, x, y, cell.fg, cell.bg, BODY_FONT, 1);
                }
            }
        }
        self.draw_cursor();
    }

    fn enter_shell(&mut self) {
        self.shell_mode = true;
        self.cursor_drawn = false;
        self.fill_rect(0, 0, self.info.width, self.info.height, BG);
        self.draw_header();
        self.col = 0;
        self.row = 0;
        self.fg = TEXT;
        self.bg = BG;
        self.reset_grid();
        self.draw_cursor();
    }

    fn clear_terminal(&mut self) {
        self.cursor_drawn = false;
        let top = HEADER_HEIGHT + 2;
        let height = self.info.height.saturating_sub(top);
        self.fill_rect(0, top, self.info.width, height, BG);
        self.col = 0;
        self.row = 0;
        self.fg = TEXT;
        self.bg = BG;
        self.reset_grid();
        self.draw_cursor();
    }

    fn cell_origin(&self, col: usize, row: usize) -> (usize, usize) {
        (
            self.origin_x + col * self.cell_w,
            self.origin_y + row * self.cell_h,
        )
    }

    fn erase_cursor(&mut self) {
        if !self.cursor_drawn {
            return;
        }
        let (x, y) = self.cell_origin(self.col, self.row);
        let bg = self.bg;
        self.fill_rect(x, y, self.cell_w, self.cell_h, bg);
        self.cursor_drawn = false;
    }

    fn draw_cursor(&mut self) {
        if !self.shell_mode {
            return;
        }
        let (x, y) = self.cell_origin(self.col, self.row);
        self.fill_rect(
            x + 1,
            y + self.cell_h - 3,
            self.cell_w.saturating_sub(2),
            2,
            ACCENT,
        );
        self.cursor_drawn = true;
    }

    fn set_colors(&mut self, fg: u32, bg: u32) {
        self.erase_cursor();
        self.fg = fg;
        self.bg = bg;
        self.draw_cursor();
    }

    fn advance_line(&mut self) {
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.scroll();
            self.row = self.rows.saturating_sub(1);
        }
    }

    /// Moves the terminal text up by one row and clears the bottom row.
    fn scroll(&mut self) {
        let top = self.origin_y;
        let bottom = self.origin_y + self.rows * self.cell_h;
        let last_band = bottom.saturating_sub(self.cell_h);
        let row_bytes = self.stride_bytes();
        let needed = row_bytes.saturating_mul(self.info.height);
        let can_copy_rows = bottom <= self.info.height
            && self.cell_h <= self.rows * self.cell_h
            && needed <= self.buffer.len();

        if can_copy_rows {
            for y in top..last_band {
                let source = (y + self.cell_h) * row_bytes;
                let destination = y * row_bytes;
                self.buffer
                    .copy_within(source..source + row_bytes, destination);
            }
        } else {
            // Conservative fallback for unusual framebuffer layouts.
            for y in top..last_band {
                for x in 0..self.info.width {
                    if let Some(source) = self.byte_offset(x, y + self.cell_h) {
                        let mut bytes = [0u8; 4];
                        let count = self.info.bytes_per_pixel.min(4);
                        bytes[..count]
                            .copy_from_slice(&self.buffer[source..source + count]);
                        if let Some(destination) = self.byte_offset(x, y) {
                            self.buffer[destination..destination + count]
                                .copy_from_slice(&bytes[..count]);
                        }
                    }
                }
            }
        }
        self.fill_rect(0, last_band, self.info.width, self.cell_h, BG);
        self.scroll_grid();
        self.cursor_drawn = false;
    }

    fn put_byte(&mut self, byte: u8) {
        if !self.shell_mode {
            return;
        }
        match byte {
            b'\n' => {
                serial::write_byte(b'\n');
                self.erase_cursor();
                self.col = 0;
                self.advance_line();
                self.draw_cursor();
            }
            b'\r' => {
                serial::write_byte(b'\r');
                self.erase_cursor();
                self.col = 0;
                self.draw_cursor();
            }
            0x08 => {
                // Serial gets the classic erasing Backspace sequence.
                serial::write_byte(0x08);
                serial::write_byte(b' ');
                serial::write_byte(0x08);
                self.erase_cursor();
                if self.col > 0 {
                    self.col -= 1;
                    let (x, y) = self.cell_origin(self.col, self.row);
                    let bg = self.bg;
                    self.fill_rect(x, y, self.cell_w, self.cell_h, bg);
                    if let Some(cell) = self.grid.get_mut(self.row * self.cols + self.col) {
                        *cell = ShellCell::EMPTY;
                    }
                }
                self.draw_cursor();
            }
            b'\t' => {
                for _ in 0..4 {
                    self.put_byte(b' ');
                }
            }
            0x20..=0x7e => {
                serial::write_byte(byte);
                self.erase_cursor();
                let (x, y) = self.cell_origin(self.col, self.row);
                let (fg, bg) = (self.fg, self.bg);
                self.fill_rect(x, y, self.cell_w, self.cell_h, bg);
                self.draw_glyph(byte as char, x, y, fg, bg, BODY_FONT, 1);
                if let Some(cell) = self.grid.get_mut(self.row * self.cols + self.col) {
                    *cell = ShellCell { ch: byte, fg, bg };
                }
                self.col += 1;
                if self.col >= self.cols {
                    self.col = 0;
                    self.advance_line();
                }
                self.draw_cursor();
            }
            _ => {}
        }
    }

    fn draw_panic_banner(&mut self) {
        self.shell_mode = false;
        self.cursor_drawn = false;
        let width = self.info.width;
        let height = self.info.height;
        self.fill_rect(0, 0, width, height, PANIC_BG);
        self.fill_rect(0, 0, width, 6, ERROR);

        let title = "KERNEL PANIC";
        let scale = if width >= 900 { 3 } else { 2 };
        let width_px = text_width(title, TITLE_FONT, scale, 8);
        let x = width.saturating_sub(width_px) / 2;
        let y = (height / 3).max(20);
        self.draw_text(x, y, title, ERROR, PANIC_BG, TITLE_FONT, scale, 8);
        self.draw_centered(
            y + TITLE_FONT.val() * scale + 28,
            "Aegis stopped. Read the serial log (COM1) for details.",
            TEXT,
            PANIC_BG,
            BODY_FONT,
            1,
            0,
        );
    }
}

/// Fixed-capacity ASCII line buffer for formatting boot log lines without a
/// heap. Longer lines are clipped.
struct StackLine<const N: usize> {
    buffer: [u8; N],
    len: usize,
}

impl<const N: usize> StackLine<N> {
    const fn new() -> Self {
        Self {
            buffer: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buffer[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for StackLine<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if self.len >= N {
                break;
            }
            // Non-ASCII bytes are replaced so the line is always valid UTF-8.
            self.buffer[self.len] = if byte.is_ascii() { byte } else { b'?' };
            self.len += 1;
        }
        Ok(())
    }
}
