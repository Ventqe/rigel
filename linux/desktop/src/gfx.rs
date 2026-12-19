//! Small software renderer for the Rigel desktop.
//!
//! It draws into an in-memory XRGB canvas and copies the finished frame to a
//! Linux framebuffer (`/dev/fb0`). No GPU or display server is needed.

use std::io;
use std::os::raw::{c_int, c_ulong, c_void};

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

pub type Rgb = u32;

pub const BG: Rgb = 0x25282d;
pub const BG_DARK: Rgb = 0x1c1f24;
pub const TOP: Rgb = 0x171a1f;
pub const TOP_LINE: Rgb = 0x19e0d0;
pub const PANEL: Rgb = 0x2d3138;
pub const WINDOW: Rgb = 0x20242a;
pub const EDITOR_BG: Rgb = 0x181b20;
pub const TITLE_BG: Rgb = 0x2a2f36;
pub const BORDER: Rgb = 0x3a4048;
pub const ACCENT: Rgb = 0x19e0d0;
pub const ACCENT_DIM: Rgb = 0x0f5c58;
pub const TEXT: Rgb = 0xf2f5f7;
pub const DIM: Rgb = 0x9aa7b2;
pub const FAINT: Rgb = 0x626c77;
pub const GOLD: Rgb = 0xf2c14e;
pub const GOLD_BG: Rgb = 0x3a3417;
pub const CLOSE: Rgb = 0xc05656;
pub const SELECT: Rgb = 0x124a48;
pub const ERROR: Rgb = 0xf3b0a8;
pub const SHADOW: Rgb = 0x101216;

pub fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

impl Canvas {
    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, color: Rgb, alpha: u8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        if alpha == 255 {
            self.pixels[idx] = color;
            return;
        }
        if alpha == 0 {
            return;
        }
        let dst = self.pixels[idx];
        let a = alpha as u32;
        let inv = 255 - a;
        let r = (((color >> 16) & 0xff) * a + ((dst >> 16) & 0xff) * inv) / 255;
        let g = (((color >> 8) & 0xff) * a + ((dst >> 8) & 0xff) * inv) / 255;
        let b = ((color & 0xff) * a + (dst & 0xff) * inv) / 255;
        self.pixels[idx] = (r << 16) | (g << 8) | b;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn inset(&self, dx: i32, dy: i32) -> Self {
        Self::new(self.x + dx, self.y + dy, (self.w - dx * 2).max(0), (self.h - dy * 2).max(0))
    }

    pub fn intersect(&self, other: &Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Body,
    Title,
    Brand,
}

impl Font {
    fn raster_height(self) -> RasterHeight {
        match self {
            Font::Body => RasterHeight::Size16,
            Font::Title => RasterHeight::Size20,
            Font::Brand => RasterHeight::Size32,
        }
    }
}

pub fn char_width(font: Font) -> i32 {
    let h = font.raster_height();
    get_raster('M', FontWeight::Regular, h).map(|c| c.width() as i32 + 1).unwrap_or(9)
}

pub fn text_width(text: &str, font: Font) -> i32 {
    text.chars().count() as i32 * char_width(font)
}

pub fn line_height(font: Font) -> i32 {
    match font {
        Font::Body => 18,
        Font::Title => 24,
        Font::Brand => 38,
    }
}

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Rgb>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![BG; width * height] }
    }

    pub fn fill(&mut self, color: Rgb) {
        self.pixels.fill(color);
    }

    #[inline]
    pub fn pixel(&self, x: i32, y: i32) -> Option<Rgb> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            None
        } else {
            Some(self.pixels[y as usize * self.width + x as usize])
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Rgb) {
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = rect.right().min(self.width as i32);
        let y1 = rect.bottom().min(self.height as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            let row = y as usize * self.width;
            for x in x0..x1 {
                self.pixels[row + x as usize] = color;
            }
        }
    }

    pub fn fill_rect_clip(&mut self, rect: Rect, clip: Rect, color: Rgb) {
        let r = rect.intersect(&clip);
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        self.fill_rect(r, color);
    }

    pub fn fill_rect_alpha(&mut self, rect: Rect, color: Rgb, alpha: u8) {
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = rect.right().min(self.width as i32);
        let y1 = rect.bottom().min(self.height as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend_pixel(x, y, color, alpha);
            }
        }
    }

    pub fn stroke_rect(&mut self, rect: Rect, color: Rgb) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        self.fill_rect(Rect::new(rect.x, rect.y, rect.w, 1), color);
        self.fill_rect(Rect::new(rect.x, rect.bottom() - 1, rect.w, 1), color);
        self.fill_rect(Rect::new(rect.x, rect.y, 1, rect.h), color);
        self.fill_rect(Rect::new(rect.right() - 1, rect.y, 1, rect.h), color);
    }

    pub fn stroke_rect_clip(&mut self, rect: Rect, clip: Rect, color: Rgb) {
        self.fill_rect_clip(Rect::new(rect.x, rect.y, rect.w, 1), clip, color);
        self.fill_rect_clip(Rect::new(rect.x, rect.bottom() - 1, rect.w, 1), clip, color);
        self.fill_rect_clip(Rect::new(rect.x, rect.y, 1, rect.h), clip, color);
        self.fill_rect_clip(Rect::new(rect.right() - 1, rect.y, 1, rect.h), clip, color);
    }

    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgb) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.blend_pixel(x, y, color, 255);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    fn fill_triangle(&mut self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Rgb, alpha: u8) {
        let min_x = a.0.min(b.0).min(c.0).floor().max(0.0) as i32;
        let max_x = a.0.max(b.0).max(c.0).ceil().min(self.width as f32) as i32;
        let min_y = a.1.min(b.1).min(c.1).floor().max(0.0) as i32;
        let max_y = a.1.max(b.1).max(c.1).ceil().min(self.height as f32) as i32;
        let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        if area.abs() < 0.0001 {
            return;
        }
        let sign = if area > 0.0 { 1.0 } else { -1.0 };
        for y in min_y..max_y {
            for x in min_x..max_x {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let w0 = ((b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0)) * sign;
                let w1 = ((c.0 - b.0) * (py - b.1) - (c.1 - b.1) * (px - b.0)) * sign;
                let w2 = ((a.0 - c.0) * (py - c.1) - (a.1 - c.1) * (px - c.0)) * sign;
                if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                    self.blend_pixel(x, y, color, alpha);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: i32, cy: i32, radius: f32, color: Rgb, alpha: u8) {
        let min_x = ((cx as f32) - radius).floor() as i32;
        let max_x = ((cx as f32) + radius).ceil() as i32;
        let min_y = ((cy as f32) - radius).floor() as i32;
        let max_y = ((cy as f32) + radius).ceil() as i32;
        let r2 = radius * radius;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - cx as f32;
                let dy = y as f32 + 0.5 - cy as f32;
                if dx * dx + dy * dy <= r2 {
                    self.blend_pixel(x, y, color, alpha);
                }
            }
        }
    }

    /// Draws the Rigel beacon mark: a four-point star in teal and white with a
    /// dark keyhole in the centre. `radius` is the distance from centre to tip.
    pub fn draw_mark(&mut self, cx: i32, cy: i32, radius: f32, alpha: u8) {
        let r = radius;
        let r_in = r * 0.21;
        let fx = cx as f32;
        let fy = cy as f32;
        let top = (fx, fy - r);
        let right = (fx + r, fy);
        let bottom = (fx, fy + r);
        let left = (fx - r, fy);
        let ne = (fx + r_in, fy - r_in);
        let se = (fx + r_in, fy + r_in);
        let sw = (fx - r_in, fy + r_in);
        let nw = (fx - r_in, fy - r_in);
        let c = (fx, fy);
        let apex = [
            (c, nw, top, ACCENT),
            (c, top, ne, TEXT),
            (c, ne, right, ACCENT),
            (c, right, se, TEXT),
            (c, se, bottom, ACCENT),
            (c, bottom, sw, TEXT),
            (c, sw, left, ACCENT),
            (c, left, nw, TEXT),
        ];
        for (a, b, cc, color) in apex {
            self.fill_triangle(a, b, cc, color, alpha);
        }
        // Keyhole: round head plus a short widening stem.
        let hole = BG_DARK;
        let head_y = fy - r * 0.015;
        self.fill_circle(cx, head_y.round() as i32, r * 0.185, hole, alpha);
        let stem_top = fy + r * 0.09;
        let stem_bottom = fy + r * 0.29;
        let top_half = r * 0.075;
        let bottom_half = r * 0.135;
        self.fill_triangle(
            (fx - top_half, stem_top),
            (fx + top_half, stem_top),
            (fx + bottom_half, stem_bottom),
            hole,
            alpha,
        );
        self.fill_triangle(
            (fx - top_half, stem_top),
            (fx + bottom_half, stem_bottom),
            (fx - bottom_half, stem_bottom),
            hole,
            alpha,
        );
        // Teal collar around the keyhole makes the dark hole read clearly.
        if alpha == 255 {
            // (the circle above already covers the centre; no extra ring needed)
        }
    }

    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, color: Rgb) {
        self.draw_text_font(x, y, text, color, Font::Body);
    }

    pub fn draw_text_font(&mut self, x: i32, y: i32, text: &str, color: Rgb, font: Font) {
        let full = Rect::new(0, 0, self.width as i32, self.height as i32);
        self.draw_text_clip(x, y, text, color, font, full);
    }

    pub fn draw_text_clip(&mut self, x: i32, y: i32, text: &str, color: Rgb, font: Font, clip: Rect) {
        let size = font.raster_height();
        let cw = char_width(font);
        let mut pen_x = x;
        for ch in text.chars() {
            let ch = if ch == '\t' { ' ' } else { ch };
            if let Some(glyph) = get_raster(ch, FontWeight::Regular, size) {
                let raster = glyph.raster();
                for (row, line) in raster.iter().enumerate() {
                    let py = y + row as i32;
                    if py < clip.y || py >= clip.bottom() {
                        continue;
                    }
                    for (col, intensity) in line.iter().enumerate() {
                        let px = pen_x + col as i32;
                        if px < clip.x || px >= clip.right() || *intensity == 0 {
                            continue;
                        }
                        self.blend_pixel(px, py, color, *intensity);
                    }
                }
            }
            pen_x += cw;
        }
    }

    /// Draw one terminal glyph with optional bold weight and a simple italic
    /// slant. The terminal renderer uses this for each cell so the pixel font
    /// stays crisp and colours stay per cell. Returns false when the bitmap
    /// font has no glyph for this character.
    pub fn draw_terminal_glyph(
        &mut self,
        x: i32,
        y: i32,
        ch: char,
        color: Rgb,
        clip: Rect,
        bold: bool,
        italic: bool,
    ) -> bool {
        let size = RasterHeight::Size16;
        let Some(glyph) = get_raster(ch, FontWeight::Regular, size) else {
            return false;
        };
        let raster = glyph.raster();
        let passes = if bold { 2 } else { 1 };
        for pass in 0..passes {
            for (row, line) in raster.iter().enumerate() {
                let py = y + row as i32;
                if py < clip.y || py >= clip.bottom() {
                    continue;
                }
                // Simple italic: shift lower rows right by up to 2 pixels.
                let slant = if italic { ((row as i32) * 2) / (raster.len().max(1) as i32) } else { 0 };
                for (col, intensity) in line.iter().enumerate() {
                    let px = x + col as i32 + slant + pass;
                    if px < clip.x || px >= clip.right() || *intensity == 0 {
                        continue;
                    }
                    self.blend_pixel(px, py, color, *intensity);
                }
            }
        }
        true
    }

    pub fn draw_text_right(&mut self, right_x: i32, y: i32, text: &str, color: Rgb, font: Font, clip: Rect) {
        let w = text_width(text, font);
        self.draw_text_clip(right_x - w, y, text, color, font, clip);
    }

    pub fn draw_text_center(&mut self, center_x: i32, y: i32, text: &str, color: Rgb, font: Font, clip: Rect) {
        let w = text_width(text, font);
        self.draw_text_clip(center_x - w / 2, y, text, color, font, clip);
    }
}

/// Writes an uncompressed binary PPM (P6) image, used by `--render-test` and
/// for tests that run without a framebuffer.
pub fn write_ppm(path: &std::path::Path, canvas: &Canvas) -> io::Result<()> {
    use std::io::Write;
    let mut out = io::BufWriter::new(std::fs::File::create(path)?);
    write!(out, "P6\n{} {}\n255\n", canvas.width, canvas.height)?;
    let mut row = Vec::with_capacity(canvas.width * 3);
    for y in 0..canvas.height {
        row.clear();
        for x in 0..canvas.width {
            let p = canvas.pixels[y * canvas.width + x];
            row.push(((p >> 16) & 0xff) as u8);
            row.push(((p >> 8) & 0xff) as u8);
            row.push((p & 0xff) as u8);
        }
        out.write_all(&row)?;
    }
    out.flush()
}

// ---------------------------------------------------------------------------
// Linux framebuffer (fbdev) bindings
// ---------------------------------------------------------------------------

const FBIOGET_VSCREENINFO: c_ulong = 0x4600;
const FBIOGET_FSCREENINFO: c_ulong = 0x4602;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const O_RDWR: c_int = 2;

unsafe extern "C" {
    fn open(path: *const std::os::raw::c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn __errno_location() -> *mut c_int;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FbBitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FbVarScreeninfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: FbBitfield,
    green: FbBitfield,
    blue: FbBitfield,
    transp: FbBitfield,
    nonstd: u32,
    activate: u32,
    height: u32,
    width: u32,
    accel_flags: u32,
    pixclock: u32,
    left_margin: u32,
    right_margin: u32,
    upper_margin: u32,
    lower_margin: u32,
    hsync_len: u32,
    vsync_len: u32,
    sync: u32,
    vmode: u32,
    rotate: u32,
    colorspace: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FbFixScreeninfo {
    id: [u8; 16],
    smem_start: u64,
    smem_len: u32,
    type_: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: u64,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

impl Default for FbFixScreeninfo {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub struct Framebuffer {
    ptr: *mut u8,
    mmap_len: usize,
    pub width: usize,
    pub height: usize,
    bpp: u32,
    line_length: usize,
    red: FbBitfield,
    green: FbBitfield,
    blue: FbBitfield,
    pub path: String,
}

impl Framebuffer {
    pub fn open(path: &str) -> io::Result<Self> {
        let c_path = std::ffi::CString::new(path)?;
        let fd = unsafe { open(c_path.as_ptr(), O_RDWR) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut var = FbVarScreeninfo::default();
        let mut fix = FbFixScreeninfo::default();
        let r1 = unsafe { ioctl(fd, FBIOGET_VSCREENINFO, &mut var as *mut FbVarScreeninfo) };
        let r2 = unsafe { ioctl(fd, FBIOGET_FSCREENINFO, &mut fix as *mut FbFixScreeninfo) };
        if r1 < 0 || r2 < 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(err);
        }
        let width = var.xres as usize;
        let height = var.yres as usize;
        let bpp = var.bits_per_pixel;
        if width == 0 || height == 0 || !(bpp == 16 || bpp == 24 || bpp == 32) {
            unsafe { close(fd) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported framebuffer mode {width}x{height} {bpp}bpp"),
            ));
        }
        let line_length = if fix.line_length > 0 {
            fix.line_length as usize
        } else {
            width * (bpp as usize / 8)
        };
        let mmap_len = (fix.smem_len as usize)
            .max(line_length * var.yres_virtual.max(var.yres) as usize);
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                mmap_len,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd,
                0,
            )
        };
        unsafe { close(fd) };
        if ptr == usize::MAX as *mut c_void || ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            ptr: ptr as *mut u8,
            mmap_len,
            width,
            height,
            bpp,
            line_length,
            red: var.red,
            green: var.green,
            blue: var.blue,
            path: path.to_string(),
        })
    }

    pub fn copy_from(&mut self, canvas: &Canvas) {
        let w = self.width.min(canvas.width);
        let h = self.height.min(canvas.height);
        let bytes_per_pixel = (self.bpp / 8) as usize;
        unsafe {
            for y in 0..h {
                let row = self.ptr.add(y * self.line_length);
                for x in 0..w {
                    let p = canvas.pixels[y * canvas.width + x];
                    let (r, g, b) = (((p >> 16) & 0xff) as u32, ((p >> 8) & 0xff) as u32, (p & 0xff) as u32);
                    match self.bpp {
                        32 => {
                            let value = (r << self.red.offset)
                                | (g << self.green.offset)
                                | (b << self.blue.offset);
                            let dst = row.add(x * bytes_per_pixel) as *mut u32;
                            dst.write_unaligned(value);
                        }
                        24 => {
                            let value = (r << self.red.offset) | (g << self.green.offset) | (b << self.blue.offset);
                            let dst = row.add(x * bytes_per_pixel);
                            dst.write(value as u8);
                            dst.add(1).write((value >> 8) as u8);
                            dst.add(2).write((value >> 16) as u8);
                        }
                        16 => {
                            let rl = self.red.length.clamp(1, 8);
                            let gl = self.green.length.clamp(1, 8);
                            let bl = self.blue.length.clamp(1, 8);
                            let r5 = ((r * ((1 << rl) - 1)) / 255) << self.red.offset;
                            let g6 = ((g * ((1 << gl) - 1)) / 255) << self.green.offset;
                            let b5 = ((b * ((1 << bl) - 1)) / 255) << self.blue.offset;
                            let value = (r5 | g6 | b5) as u16;
                            let dst = row.add(x * bytes_per_pixel) as *mut u16;
                            dst.write_unaligned(value);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        unsafe {
            munmap(self.ptr as *mut c_void, self.mmap_len);
        }
    }
}

fn framebuffer_openable(path: &str) -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .is_ok()
}

/// Finds a usable framebuffer. KMS drivers such as bochs-drm and simpledrm,
/// and the firmware efifb, all expose /dev/fbN through fbdev emulation.
/// Prefer bochs-drm and simpledrm over efifb when more than one exists.
pub fn find_framebuffer(explicit: Option<&str>) -> Option<String> {
    if let Some(value) = explicit {
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    if let Ok(value) = std::env::var("RIGEL_FB") {
        if !value.is_empty() {
            return Some(value);
        }
    }
    let mut found: Vec<(u8, u32, String)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/graphics") {
        for entry in entries.flatten() {
            let sys_name = entry.file_name().to_string_lossy().to_string();
            let Some(index_text) = sys_name.strip_prefix("fb") else {
                continue;
            };
            let Ok(index) = index_text.parse::<u32>() else {
                continue;
            };
            let driver = std::fs::read_to_string(entry.path().join("name"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let rank = if driver.contains("bochs") {
                0
            } else if driver.contains("simpledrm") {
                1
            } else if driver.contains("efifb") {
                2
            } else {
                3
            };
            let dev = format!("/dev/{sys_name}");
            if framebuffer_openable(&dev) {
                found.push((rank, index, dev));
            }
        }
    }
    found.sort();
    if let Some((_, _, path)) = found.into_iter().next() {
        return Some(path);
    }
    // No sysfs entry (or unreadable): try the usual device nodes in order.
    for index in 0..8 {
        for pattern in ["/dev/fb{}", "/dev/graphics/fb{}"] {
            let candidate = pattern.replace("{}", &index.to_string());
            if framebuffer_openable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}
