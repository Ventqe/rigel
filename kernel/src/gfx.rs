//! A small framebuffer drawing library shared by the kernel and host tests.
//!
//! Everything here draws into a byte buffer with an explicit pitch (stride),
//! so the same code works for the boot framebuffer and for a heap back buffer.
//! All drawing is clipped to the surface bounds. Colours are passed as
//! `0xRRGGBB` and converted to the surface pixel format on write.

use noto_sans_mono_bitmap::{
    FontWeight, RasterHeight, get_raster, get_raster_width,
};

/// Height of the body font in pixels.
pub const FONT_SIZE: usize = 16;

/// Width in pixels of one body-font character cell (monospace advance).
pub fn char_width() -> i32 {
    get_raster_width(FONT, BODY_FONT) as i32
}
/// Normal text scale.
pub const NORMAL_SCALE: usize = 1;
/// Larger text scale used for titles.
pub const TITLE_SCALE: usize = 2;

const FONT: FontWeight = FontWeight::Regular;
const BODY_FONT: RasterHeight = RasterHeight::Size16;

/// Pixel byte order of a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb,
    Bgr,
    Luma,
}

/// An axis-aligned rectangle in pixels. The right and bottom edges are
/// exclusive: a pixel at `x == right()` is outside the rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// True when the pixel `(x, y)` is inside the rectangle.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        if self.is_empty() {
            return false;
        }
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// Shrinks all four sides by `amount` pixels.
    pub fn inset(&self, amount: i32) -> Rect {
        let double = amount.saturating_mul(2);
        Rect {
            x: self.x.saturating_add(amount),
            y: self.y.saturating_add(amount),
            w: self.w.saturating_sub(double),
            h: self.h.saturating_sub(double),
        }
    }

    /// Intersection with another rectangle. The result is empty when the
    /// rectangles do not overlap.
    pub fn intersect(&self, other: Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            return Rect::new(x0, y0, 0, 0);
        }
        let w = (x1 as i64 - x0 as i64).min(i32::MAX as i64) as i32;
        let h = (y1 as i64 - y0 as i64).min(i32::MAX as i64) as i32;
        Rect::new(x0, y0, w, h)
    }
}

/// A mutable view of a pixel buffer with an explicit pitch (stride in bytes).
pub struct Surface<'a> {
    buffer: &'a mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    bytes_per_pixel: usize,
    format: PixelFormat,
}

impl<'a> Surface<'a> {
    /// Creates a surface, or returns `None` for an invalid layout.
    pub fn new(
        buffer: &'a mut [u8],
        width: usize,
        height: usize,
        stride: usize,
        bytes_per_pixel: usize,
        format: PixelFormat,
    ) -> Option<Self> {
        if width == 0 || height == 0 || stride == 0 {
            return None;
        }
        match format {
            PixelFormat::Luma => {
                if !(1..=4).contains(&bytes_per_pixel) {
                    return None;
                }
            }
            PixelFormat::Rgb | PixelFormat::Bgr => {
                if bytes_per_pixel < 3 {
                    return None;
                }
            }
        }
        let row_bytes = width.checked_mul(bytes_per_pixel)?;
        if stride < row_bytes {
            return None;
        }
        let needed = stride.checked_mul(height)?;
        if buffer.len() < needed {
            return None;
        }
        Some(Self {
            buffer,
            width,
            height,
            stride,
            bytes_per_pixel,
            format,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0
            && y >= 0
            && (x as usize) < self.width
            && (y as usize) < self.height
    }

    fn offset(&self, x: i32, y: i32) -> Option<usize> {
        if !self.in_bounds(x, y) {
            return None;
        }
        let base = (y as usize)
            .checked_mul(self.stride)?
            .checked_add((x as usize).checked_mul(self.bytes_per_pixel)?)?;
        if base + self.bytes_per_pixel <= self.buffer.len() {
            Some(base)
        } else {
            None
        }
    }

    /// Fills the whole surface with one colour.
    pub fn clear(&mut self, color: u32) {
        let width = self.width as i32;
        let height = self.height as i32;
        self.fill_rect(Rect::new(0, 0, width, height), color);
    }

    /// Reads one pixel as `0xRRGGBB`. Returns `None` outside the surface.
    pub fn get_pixel(&self, x: i32, y: i32) -> Option<u32> {
        let offset = self.offset(x, y)?;
        let b: &[u8] = &self.buffer;
        Some(match self.format {
            PixelFormat::Luma => {
                let luma = b[offset] as u32;
                (luma << 16) | (luma << 8) | luma
            }
            PixelFormat::Rgb => pack(b[offset], b[offset + 1], b[offset + 2]),
            PixelFormat::Bgr => pack(b[offset + 2], b[offset + 1], b[offset]),
        })
    }

    /// Writes one pixel. Pixels outside the surface are ignored.
    pub fn put_pixel(&mut self, x: i32, y: i32, color: u32) {
        let Some(offset) = self.offset(x, y) else {
            return;
        };
        let r = ((color >> 16) & 0xff) as u8;
        let g = ((color >> 8) & 0xff) as u8;
        let b = (color & 0xff) as u8;
        let bpp = self.bytes_per_pixel;
        match self.format {
            PixelFormat::Luma => {
                let luma = ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8;
                self.buffer[offset] = luma;
                for index in 1..bpp {
                    self.buffer[offset + index] = 0;
                }
            }
            PixelFormat::Rgb => {
                self.buffer[offset] = r;
                self.buffer[offset + 1] = g;
                self.buffer[offset + 2] = b;
                for index in 3..bpp {
                    self.buffer[offset + index] = 0;
                }
            }
            PixelFormat::Bgr => {
                self.buffer[offset] = b;
                self.buffer[offset + 1] = g;
                self.buffer[offset + 2] = r;
                for index in 3..bpp {
                    self.buffer[offset + index] = 0;
                }
            }
        }
    }

    /// Fills a rectangle, clipped to the surface bounds.
    pub fn fill_rect(&mut self, rect: Rect, color: u32) {
        if rect.is_empty() {
            return;
        }
        let x0 = rect.x.max(0) as i64;
        let y0 = rect.y.max(0) as i64;
        let x1 = (rect.right() as i64).min(self.width as i64);
        let y1 = (rect.bottom() as i64).min(self.height as i64);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let x0 = x0 as usize;
        let x1 = x1 as usize;
        let r = ((color >> 16) & 0xff) as u8;
        let g = ((color >> 8) & 0xff) as u8;
        let b = (color & 0xff) as u8;
        let bpp = self.bytes_per_pixel;
        let stride = self.stride;
        match self.format {
            PixelFormat::Luma => {
                let luma = ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8;
                for y in y0..y1 {
                    let row = y as usize * stride;
                    let mut offset = row + x0 * bpp;
                    for _ in x0..x1 {
                        self.buffer[offset] = luma;
                        for index in 1..bpp {
                            self.buffer[offset + index] = 0;
                        }
                        offset += bpp;
                    }
                }
            }
            PixelFormat::Rgb | PixelFormat::Bgr => {
                let swap = self.format == PixelFormat::Bgr;
                let (c0, c1, c2) = if swap { (b, g, r) } else { (r, g, b) };
                let base = self.buffer.as_mut_ptr();
                let count = x1 - x0;
                if bpp == 3 {
                    // Four pixels (12 bytes) at a time with unaligned 32-bit
                    // stores; this is the common desktop framebuffer layout.
                    let chunk = [c0, c1, c2, c0, c1, c2, c0, c1, c2, c0, c1, c2];
                    let w0 = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    let w1 = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                    let w2 = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
                    let quads = count / 4;
                    let tail = count % 4;
                    for y in y0..y1 {
                        let row = y as usize * stride;
                        let mut offset = row + x0 * 3;
                        for _ in 0..quads {
                            // SAFETY: the rectangle is clipped to the surface,
                            // so all 12 bytes are inside the buffer.
                            unsafe {
                                let ptr = base.add(offset);
                                core::ptr::write_unaligned(ptr as *mut u32, w0);
                                core::ptr::write_unaligned(ptr.add(4) as *mut u32, w1);
                                core::ptr::write_unaligned(ptr.add(8) as *mut u32, w2);
                            }
                            offset += 12;
                        }
                        for _ in 0..tail {
                            unsafe {
                                let ptr = base.add(offset);
                                *ptr = c0;
                                *ptr.add(1) = c1;
                                *ptr.add(2) = c2;
                            }
                            offset += 3;
                        }
                    }
                } else if bpp == 4 {
                    let pixel = u32::from_le_bytes([c0, c1, c2, 0]);
                    for y in y0..y1 {
                        let row = y as usize * stride;
                        let mut offset = row + x0 * 4;
                        for _ in x0..x1 {
                            // SAFETY: clipped to the surface; 4 bytes per pixel.
                            unsafe {
                                core::ptr::write_unaligned(base.add(offset) as *mut u32, pixel);
                            }
                            offset += 4;
                        }
                    }
                } else {
                    for y in y0..y1 {
                        let row = y as usize * stride;
                        let mut offset = row + x0 * bpp;
                        for _ in x0..x1 {
                            self.buffer[offset] = c0;
                            self.buffer[offset + 1] = c1;
                            self.buffer[offset + 2] = c2;
                            for index in 3..bpp {
                                self.buffer[offset + index] = 0;
                            }
                            offset += bpp;
                        }
                    }
                }
            }
        }
    }

    /// Draws a one-pixel outline inside the rectangle bounds, clipped.
    pub fn stroke_rect(&mut self, rect: Rect, color: u32) {
        if rect.is_empty() {
            return;
        }
        let right = rect.right().saturating_sub(1);
        let bottom = rect.bottom().saturating_sub(1);
        self.fill_rect(Rect::new(rect.x, rect.y, rect.w, 1), color);
        if rect.h > 1 {
            self.fill_rect(Rect::new(rect.x, bottom, rect.w, 1), color);
        }
        if rect.h > 2 {
            self.fill_rect(Rect::new(rect.x, rect.y + 1, 1, rect.h - 2), color);
            if rect.w > 1 {
                self.fill_rect(Rect::new(right, rect.y + 1, 1, rect.h - 2), color);
            }
        }
    }

    /// Draws a line with Bresenham's algorithm. The segment is clipped to the
    /// surface before the loop so very large off-screen coordinates are safe.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let xmin = 0.0f64;
        let ymin = 0.0f64;
        let xmax = (self.width - 1) as f64;
        let ymax = (self.height - 1) as f64;
        let ax = x0 as f64;
        let ay = y0 as f64;
        let bx = x1 as f64;
        let by = y1 as f64;
        let dx = bx - ax;
        let dy = by - ay;

        // Liang-Barsky clipping.
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        let p = [-dx, dx, -dy, dy];
        let q = [ax - xmin, xmax - ax, ay - ymin, ymax - ay];
        let mut visible = true;
        for index in 0..4 {
            if p[index] == 0.0 {
                if q[index] < 0.0 {
                    visible = false;
                    break;
                }
            } else {
                let r = q[index] / p[index];
                if p[index] < 0.0 {
                    if r > t1 {
                        visible = false;
                        break;
                    }
                    if r > t0 {
                        t0 = r;
                    }
                } else {
                    if r < t0 {
                        visible = false;
                        break;
                    }
                    if r < t1 {
                        t1 = r;
                    }
                }
            }
        }
        if !visible || t0 > t1 {
            return;
        }
        // Convert back to integer coordinates inside the surface.
        let start_x = ax + t0 * dx;
        let start_y = ay + t0 * dy;
        let end_x = ax + t1 * dx;
        let end_y = ay + t1 * dy;
        let mut xa = (start_x + 0.5) as i32;
        let mut ya = (start_y + 0.5) as i32;
        let mut xb = (end_x + 0.5) as i32;
        let mut yb = (end_y + 0.5) as i32;
        let max_x = (self.width - 1) as i32;
        let max_y = (self.height - 1) as i32;
        xa = xa.clamp(0, max_x);
        ya = ya.clamp(0, max_y);
        xb = xb.clamp(0, max_x);
        yb = yb.clamp(0, max_y);

        let dx_int = (xb - xa).abs();
        let step_x = if xa < xb { 1 } else { -1 };
        let dy_int = -(yb - ya).abs();
        let step_y = if ya < yb { 1 } else { -1 };
        let mut err = dx_int + dy_int;
        let mut x = xa;
        let mut y = ya;
        loop {
            self.put_pixel(x, y, color);
            if x == xb && y == yb {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy_int {
                err += dy_int;
                x += step_x;
            }
            if e2 <= dx_int {
                err += dx_int;
                y += step_y;
            }
        }
    }

    /// Width in pixels of `text` at the given scale.
    pub fn text_width(text: &str, scale: usize) -> i32 {
        let scale = scale.max(1) as i64;
        let advance = get_raster_width(FONT, BODY_FONT) as i64 * scale;
        let total = (text.chars().count() as i64).saturating_mul(advance);
        total.min(i32::MAX as i64) as i32
    }

    /// Height in pixels of a glyph at the given scale.
    pub fn text_height(scale: usize) -> i32 {
        let scale = scale.max(1) as i64;
        ((BODY_FONT.val() as i64).saturating_mul(scale)).min(i32::MAX as i64) as i32
    }

    /// Draws text over the existing pixels, clipped to the surface.
    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, color: u32, scale: usize) {
        let clip = Rect::new(0, 0, self.width as i32, self.height as i32);
        self.draw_text_clipped(x, y, text, color, scale, clip);
    }

    /// Draws text clipped to both `clip` and the surface.
    pub fn draw_text_clipped(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        color: u32,
        scale: usize,
        clip: Rect,
    ) {
        let scale = scale.max(1);
        let clip = clip.intersect(Rect::new(0, 0, self.width as i32, self.height as i32));
        if clip.is_empty() {
            return;
        }
        let glyph_advance = get_raster_width(FONT, BODY_FONT) as i64 * scale as i64;
        let mut cursor_x = x as i64;
        for character in text.chars() {
            let raster = get_raster(character, FONT, BODY_FONT)
                .or_else(|| get_raster('?', FONT, BODY_FONT))
                .or_else(|| get_raster(' ', FONT, BODY_FONT));
            let Some(raster) = raster else {
                cursor_x = cursor_x.saturating_add(glyph_advance);
                continue;
            };
            let fast_rgb = scale == 1
                && matches!(self.format, PixelFormat::Rgb | PixelFormat::Bgr)
                && self.bytes_per_pixel >= 3;
            if fast_rgb {
                // Direct byte writes for body text: no per-pixel bounds checks
                // beyond the pre-clipped coordinates.
                let bpp = self.bytes_per_pixel;
                let stride = self.stride;
                let swap = self.format == PixelFormat::Bgr;
                let clip_x0 = clip.x as i64;
                let clip_x1 = clip.right() as i64;
                let clip_y0 = clip.y as i64;
                let clip_y1 = clip.bottom() as i64;
                let fg_r = ((color >> 16) & 0xff) as u32;
                let fg_g = ((color >> 8) & 0xff) as u32;
                let fg_b = (color & 0xff) as u32;
                for (dy, row) in raster.raster().iter().enumerate() {
                    let py = y as i64 + dy as i64;
                    if py < clip_y0 || py >= clip_y1 {
                        continue;
                    }
                    let row_base = py as usize * stride;
                    for (dx, intensity) in row.iter().enumerate() {
                        let intensity = *intensity;
                        if intensity == 0 {
                            continue;
                        }
                        let px = cursor_x.saturating_add(dx as i64);
                        if px < clip_x0 || px >= clip_x1 {
                            continue;
                        }
                        let offset = row_base + px as usize * bpp;
                        let (bg_r, bg_g, bg_b) = if swap {
                            (
                                self.buffer[offset + 2] as u32,
                                self.buffer[offset + 1] as u32,
                                self.buffer[offset] as u32,
                            )
                        } else {
                            (
                                self.buffer[offset] as u32,
                                self.buffer[offset + 1] as u32,
                                self.buffer[offset + 2] as u32,
                            )
                        };
                        let t = intensity as u32;
                        let inv = 255 - t;
                        let out_r = ((bg_r * inv + fg_r * t) / 255) as u8;
                        let out_g = ((bg_g * inv + fg_g * t) / 255) as u8;
                        let out_b = ((bg_b * inv + fg_b * t) / 255) as u8;
                        if swap {
                            self.buffer[offset] = out_b;
                            self.buffer[offset + 1] = out_g;
                            self.buffer[offset + 2] = out_r;
                        } else {
                            self.buffer[offset] = out_r;
                            self.buffer[offset + 1] = out_g;
                            self.buffer[offset + 2] = out_b;
                        }
                        for index in 3..bpp {
                            self.buffer[offset + index] = 0;
                        }
                    }
                }
            } else {
                for (dy, row) in raster.raster().iter().enumerate() {
                    for (dx, intensity) in row.iter().enumerate() {
                        let intensity = *intensity;
                        if intensity == 0 {
                            continue;
                        }
                        let px_start = cursor_x.saturating_add(dx as i64 * scale as i64);
                        let py_start = y as i64 + dy as i64 * scale as i64;
                        for sub_y in 0..scale as i64 {
                            let py = py_start + sub_y;
                            if py < clip.y as i64 || py >= clip.bottom() as i64 {
                                continue;
                            }
                            for sub_x in 0..scale as i64 {
                                let px = px_start + sub_x;
                                if px < clip.x as i64 || px >= clip.right() as i64 {
                                    continue;
                                }
                                // px/py are inside both the clip and the surface.
                                let px = px as i32;
                                let py = py as i32;
                                let blended = if intensity == 255 {
                                    color
                                } else {
                                    let background = self.get_pixel(px, py).unwrap_or(0);
                                    blend(background, color, intensity)
                                };
                                self.put_pixel(px, py, blended);
                            }
                        }
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(glyph_advance);
        }
    }

    /// Copies pixels from `src` into this surface, row by row, respecting
    /// both surfaces' pitches. Rows and columns outside either surface are
    /// skipped.
    pub fn copy_from(&mut self, src: &Surface) {
        let rows = self.height.min(src.height);
        let pixels = self.width.min(src.width);
        if pixels == 0 || rows == 0 {
            return;
        }
        if self.format == src.format && self.bytes_per_pixel == src.bytes_per_pixel {
            let row_bytes = pixels * self.bytes_per_pixel;
            for y in 0..rows {
                let dst_start = y * self.stride;
                let src_start = y * src.stride;
                self.buffer[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&src.buffer[src_start..src_start + row_bytes]);
            }
        } else {
            for y in 0..rows {
                for x in 0..pixels {
                    if let Some(color) = src.get_pixel(x as i32, y as i32) {
                        self.put_pixel(x as i32, y as i32, color);
                    }
                }
            }
        }
    }
}

fn pack(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

fn blend(bg: u32, fg: u32, intensity: u8) -> u32 {
    let t = intensity as u32;
    let inv = 255 - t;
    let r = (((bg >> 16) & 0xff) * inv + ((fg >> 16) & 0xff) * t) / 255;
    let g = (((bg >> 8) & 0xff) * inv + ((fg >> 8) & 0xff) * t) / 255;
    let b = ((bg & 0xff) * inv + (fg & 0xff) * t) / 255;
    pack(r as u8, g as u8, b as u8)
}

/// Cursor arrow colours. The pure white fill is used by the QEMU screenshot
/// test to locate the cursor.
pub const CURSOR_FILL: u32 = 0xffffff;
pub const CURSOR_OUTLINE: u32 = 0x0b0f14;

/// A monochrome cursor bitmap. Each byte is 0 (transparent), 1 (fill) or
/// 2 (outline), in row-major order.
#[derive(Debug, Clone, Copy)]
pub struct CursorSprite {
    pub width: i32,
    pub height: i32,
    pub pixels: &'static [u8],
    pub fill: u32,
    pub outline: u32,
}

const ARROW_ROWS: [&str; 19] = [
    "X...........",
    "XX..........",
    "XWX.........",
    "XWWX........",
    "XWWWX.......",
    "XWWWWX......",
    "XWWWWWX.....",
    "XWWWWWWX....",
    "XWWWWWWWX...",
    "XWWWWWWWWX..",
    "XWWWWWWWWWX.",
    "XWWWWWWWWWWX",
    "XWWWWWWWXXXX",
    "XWWWXWWWX...",
    "XWWX.XWWX...",
    "XWX..XWWX...",
    "XX...XWWX...",
    ".....XWWX...",
    "......XX....",
];

const fn build_arrow() -> [u8; 12 * 19] {
    let mut out = [0u8; 12 * 19];
    let mut row = 0usize;
    while row < 19 {
        let bytes = ARROW_ROWS[row].as_bytes();
        let mut col = 0usize;
        while col < 12 {
            out[row * 12 + col] = match bytes[col] {
                b'X' => 2,
                b'W' => 1,
                _ => 0,
            };
            col += 1;
        }
        row += 1;
    }
    out
}

/// Pixels of the classic arrow cursor (12 by 19).
pub const ARROW_PIXELS: [u8; 12 * 19] = build_arrow();

/// The default arrow cursor sprite.
pub const ARROW_SPRITE: CursorSprite = CursorSprite {
    width: 12,
    height: 19,
    pixels: &ARROW_PIXELS,
    fill: CURSOR_FILL,
    outline: CURSOR_OUTLINE,
};

const MAX_SAVED_PIXELS: usize = 256;

/// A software cursor that saves the pixels under itself and restores them
/// before it moves. It sits on top of whatever was drawn first.
pub struct CursorOverlay {
    saved: [u32; MAX_SAVED_PIXELS],
    saved_x: i32,
    saved_y: i32,
    saved_w: i32,
    saved_h: i32,
    valid: bool,
}

impl CursorOverlay {
    pub fn new() -> Self {
        Self {
            saved: [0; MAX_SAVED_PIXELS],
            saved_x: 0,
            saved_y: 0,
            saved_w: 0,
            saved_h: 0,
            valid: false,
        }
    }

    /// Puts back the pixels that were under the cursor and clears the saved
    /// state.
    pub fn restore(&mut self, surface: &mut Surface) {
        if !self.valid {
            return;
        }
        for row in 0..self.saved_h {
            for col in 0..self.saved_w {
                let index = (row * self.saved_w + col) as usize;
                if let Some(color) = self.saved.get(index).copied() {
                    surface.put_pixel(self.saved_x + col, self.saved_y + row, color);
                }
            }
        }
        self.valid = false;
    }

    /// Forgets the saved pixels without writing. Use this after the screen
    /// was repainted from a back buffer, because the old pixels are gone.
    pub fn forget(&mut self) {
        self.valid = false;
    }

    /// Draws the sprite at `(x, y)`. Any previous cursor is restored first.
    /// The pixels under the clipped sprite are saved so `restore` can put
    /// them back later. Sprites with more than 256 clipped pixels are drawn
    /// without saving, so they do not panic.
    pub fn draw(&mut self, surface: &mut Surface, x: i32, y: i32, sprite: &CursorSprite) {
        if self.valid {
            self.restore(surface);
        }
        if sprite.width <= 0 || sprite.height <= 0 {
            return;
        }
        let screen = Rect::new(0, 0, surface.width() as i32, surface.height() as i32);
        let clipped = Rect::new(x, y, sprite.width, sprite.height).intersect(screen);
        if clipped.is_empty() {
            return;
        }
        let clipped_pixels = clipped.w as usize * clipped.h as usize;
        let save = clipped_pixels <= MAX_SAVED_PIXELS;
        if save {
            for row in 0..clipped.h {
                for col in 0..clipped.w {
                    let color = surface
                        .get_pixel(clipped.x + col, clipped.y + row)
                        .unwrap_or(0);
                    self.saved[(row * clipped.w + col) as usize] = color;
                }
            }
            self.saved_x = clipped.x;
            self.saved_y = clipped.y;
            self.saved_w = clipped.w;
            self.saved_h = clipped.h;
            self.valid = true;
        } else {
            self.valid = false;
        }

        for row in 0..sprite.height {
            for col in 0..sprite.width {
                let index = (row * sprite.width + col) as usize;
                let pixel = sprite.pixels.get(index).copied().unwrap_or(0);
                match pixel {
                    1 => surface.put_pixel(x + col, y + row, sprite.fill),
                    2 => surface.put_pixel(x + col, y + row, sprite.outline),
                    _ => {}
                }
            }
        }
    }

    /// The clipped rectangle currently covered by the cursor.
    pub fn drawn_rect(&self) -> Option<Rect> {
        if self.valid {
            Some(Rect::new(
                self.saved_x,
                self.saved_y,
                self.saved_w,
                self.saved_h,
            ))
        } else {
            None
        }
    }

    pub fn is_valid(&self) -> bool {
        self.valid
    }
}

impl Default for CursorOverlay {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BG: u32 = 0x0e141b;

    fn bgr_surface(width: usize, height: usize, extra_stride: usize) -> (Vec<u8>, usize) {
        let stride = width * 4 + extra_stride;
        (vec![0u8; stride * height], stride)
    }

    #[test]
    fn pixel_formats_and_clipping_work() {
        // BGR 4 bpp with pitch padding.
        let (mut buffer, stride) = bgr_surface(4, 3, 8);
        {
            let mut surface =
                Surface::new(&mut buffer, 4, 3, stride, 4, PixelFormat::Bgr).unwrap();
            surface.put_pixel(0, 0, 0x112233);
            assert_eq!(surface.get_pixel(0, 0), Some(0x112233));
        }
        assert_eq!(&buffer[0..4], &[0x33, 0x22, 0x11, 0x00]);
        assert!(buffer[4..stride].iter().all(|byte| *byte == 0));

        // Outside writes are ignored and padding bytes stay untouched.
        let before = buffer.clone();
        {
            let mut surface =
                Surface::new(&mut buffer, 4, 3, stride, 4, PixelFormat::Bgr).unwrap();
            surface.put_pixel(-1, 0, 0xffffff);
            surface.put_pixel(0, -1, 0xffffff);
            surface.put_pixel(4, 0, 0xffffff);
            surface.put_pixel(0, 3, 0xffffff);
        }
        assert_eq!(buffer, before);

        // Row 1 starts at the pitch, not at width * 4.
        {
            let mut surface =
                Surface::new(&mut buffer, 4, 3, stride, 4, PixelFormat::Bgr).unwrap();
            surface.put_pixel(0, 1, 0x445566);
        }
        assert_eq!(&buffer[stride..stride + 4], &[0x66, 0x55, 0x44, 0x00]);
        assert!(buffer[4..stride].iter().all(|byte| *byte == 0));

        // RGB 3 bpp.
        let mut rgb_buffer = vec![0u8; 2 * 3 * 2];
        {
            let mut surface =
                Surface::new(&mut rgb_buffer, 2, 2, 6, 3, PixelFormat::Rgb).unwrap();
            surface.put_pixel(1, 1, 0xaabbcc);
            assert_eq!(surface.get_pixel(1, 1), Some(0xaabbcc));
        }
        assert_eq!(&rgb_buffer[6 + 3..6 + 6], &[0xaa, 0xbb, 0xcc]);

        // Luma 1 bpp.
        let mut luma_buffer = vec![0u8; 4];
        {
            let mut surface =
                Surface::new(&mut luma_buffer, 2, 2, 2, 1, PixelFormat::Luma).unwrap();
            surface.put_pixel(0, 0, 0xffffff);
            assert_eq!(surface.get_pixel(0, 0), Some(0xffffff));
            surface.put_pixel(1, 0, 0x000000);
            assert_eq!(surface.get_pixel(1, 0), Some(0x000000));
        }

        // Invalid layouts return None.
        let mut small = vec![0u8; 8];
        assert!(Surface::new(&mut small, 0, 2, 4, 4, PixelFormat::Bgr).is_none());
        assert!(Surface::new(&mut small, 2, 2, 4, 4, PixelFormat::Bgr).is_none());
        assert!(Surface::new(&mut small, 1, 2, 8, 4, PixelFormat::Bgr).is_none());
        assert!(Surface::new(&mut small, 2, 2, 8, 4, PixelFormat::Bgr).is_none());
    }

    #[test]
    fn fills_clip_to_the_surface_and_respect_pitch() {
        let (mut buffer, stride) = bgr_surface(8, 5, 12);
        {
            let mut surface =
                Surface::new(&mut buffer, 8, 5, stride, 4, PixelFormat::Bgr).unwrap();
            surface.clear(BG);
            // Negative origin, partially off-screen.
            surface.fill_rect(Rect::new(-2, -1, 4, 3), 0xff0000);
            for y in 0..5 {
                for x in 0..8 {
                    let expected = if x < 2 && y < 2 { 0xff0000 } else { BG };
                    assert_eq!(surface.get_pixel(x, y), Some(expected));
                }
            }
            // Oversized rectangle and off-screen rectangle.
            surface.fill_rect(Rect::new(6, 3, 100, 100), 0x00ff00);
            assert_eq!(surface.get_pixel(6, 3), Some(0x00ff00));
            assert_eq!(surface.get_pixel(7, 4), Some(0x00ff00));
            surface.fill_rect(Rect::new(-100, -100, 50, 50), 0x0000ff);
            surface.fill_rect(Rect::new(20, 20, 10, 10), 0x0000ff);
            assert_eq!(surface.get_pixel(0, 0), Some(0xff0000));
        }
        // The pitch padding bytes must never change.
        for y in 0..5 {
            assert!(buffer[y * stride + 8 * 4..(y + 1) * stride]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn stroke_rect_draws_inside_outline_and_clips() {
        let (mut buffer, stride) = bgr_surface(6, 5, 4);
        {
            let mut surface =
                Surface::new(&mut buffer, 6, 5, stride, 4, PixelFormat::Bgr).unwrap();
            surface.clear(BG);
            surface.fill_rect(Rect::new(1, 1, 4, 3), 0x222222);
            surface.stroke_rect(Rect::new(1, 1, 4, 3), 0xffffff);
            // Outline pixels.
            assert_eq!(surface.get_pixel(1, 1), Some(0xffffff));
            assert_eq!(surface.get_pixel(4, 1), Some(0xffffff));
            assert_eq!(surface.get_pixel(1, 3), Some(0xffffff));
            assert_eq!(surface.get_pixel(4, 3), Some(0xffffff));
            // Interior untouched.
            assert_eq!(surface.get_pixel(2, 2), Some(0x222222));
            assert_eq!(surface.get_pixel(3, 2), Some(0x222222));
            // Outside untouched.
            assert_eq!(surface.get_pixel(0, 0), Some(BG));
            // A rectangle at the edge must not write outside the screen.
            surface.stroke_rect(Rect::new(-2, -2, 5, 5), 0x00ffff);
            // Only the visible right side (x=2) and bottom side (y=2) draw.
            assert_eq!(surface.get_pixel(0, 0), Some(BG));
            assert_eq!(surface.get_pixel(1, 0), Some(BG));
            assert_eq!(surface.get_pixel(2, 0), Some(0x00ffff));
            assert_eq!(surface.get_pixel(0, 2), Some(0x00ffff));
            assert_eq!(surface.get_pixel(1, 2), Some(0x00ffff));
        }
        for y in 0..5 {
            assert!(buffer[y * stride + 6 * 4..(y + 1) * stride]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn lines_clip_and_handle_huge_coordinates() {
        let (mut buffer, stride) = bgr_surface(16, 12, 8);
        {
            let mut surface =
                Surface::new(&mut buffer, 16, 12, stride, 4, PixelFormat::Bgr).unwrap();
            surface.clear(BG);
            // Horizontal and vertical lines clipped at both ends.
            surface.line(-1000, 3, 1000, 3, 0xffffff);
            for x in 0..16 {
                assert_eq!(surface.get_pixel(x, 3), Some(0xffffff));
            }
            surface.line(5, -500, 5, 500, 0xff0000);
            for y in 0..12 {
                assert_eq!(surface.get_pixel(5, y), Some(0xff0000));
            }
            // Diagonal line.
            surface.line(0, 0, 10, 10, 0x00ff00);
            assert_eq!(surface.get_pixel(0, 0), Some(0x00ff00));
            assert_eq!(surface.get_pixel(5, 5), Some(0x00ff00));
            assert_eq!(surface.get_pixel(10, 10), Some(0x00ff00));
            // Completely off-screen lines do nothing and return quickly.
            surface.line(-100, -100, -50, -50, 0x0000ff);
            surface.line(1000, 1000, 2000, 500, 0x0000ff);
            assert_eq!(surface.get_pixel(15, 11), Some(BG));
            // Huge coordinates must not hang or panic.
            surface.line(i32::MIN, i32::MAX, i32::MAX, i32::MIN, 0x123456);
            surface.line(-2_000_000_000, 6, 2_000_000_000, 6, 0xabcdef);
            assert_eq!(surface.get_pixel(0, 6), Some(0xabcdef));
        }
        for y in 0..12 {
            assert!(buffer[y * stride + 16 * 4..(y + 1) * stride]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn text_draws_scales_and_clips() {
        let (mut buffer, stride) = bgr_surface(80, 48, 16);
        {
            let mut surface =
                Surface::new(&mut buffer, 80, 48, stride, 4, PixelFormat::Bgr).unwrap();
            surface.clear(BG);
            assert_eq!(Surface::text_width("", 2), 0);
            assert!(Surface::text_height(2) > Surface::text_height(1));
            assert_eq!(Surface::text_width("AB", 2), Surface::text_width("AB", 1) * 2);

            let width_before = Surface::text_width("Hello", 1);
            surface.draw_text(2, 2, "Hello", 0xffffff, NORMAL_SCALE);
            assert_eq!(Surface::text_width("Hello", 1), width_before);
            // Some pixels inside the text area changed.
            let mut changed = 0;
            for y in 2..2 + Surface::text_height(1) {
                for x in 2..2 + width_before {
                    if surface.get_pixel(x, y) != Some(BG) {
                        changed += 1;
                    }
                }
            }
            assert!(changed > 10);

            // Clipped text must not draw outside the clip rectangle.
            surface.clear(BG);
            let clip = Rect::new(20, 20, 20, 16);
            surface.draw_text_clipped(0, 20, "WWWWWWWW", 0x00ff00, 1, clip);
            for y in 0..48 {
                for x in 0..80 {
                    let inside = clip.contains(x, y);
                    if !inside {
                        assert_eq!(surface.get_pixel(x, y), Some(BG), "wrote at {x},{y}");
                    }
                }
            }
            let mut clipped_changed = 0;
            for y in clip.y..clip.bottom() {
                for x in clip.x..clip.right() {
                    if surface.get_pixel(x, y) != Some(BG) {
                        clipped_changed += 1;
                    }
                }
            }
            assert!(clipped_changed > 0);

            // Scale 2 draws a taller glyph and stays clipped to the screen.
            surface.clear(BG);
            surface.draw_text(0, 20, "T", 0xff0000, TITLE_SCALE);
            let mut min_y = 48;
            let mut max_y = 0;
            let mut drawn = 0;
            for y in 0..48 {
                for x in 0..80 {
                    if surface.get_pixel(x, y) != Some(BG) {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        drawn += 1;
                    }
                }
            }
            assert!(drawn > 10);
            assert!(max_y >= min_y);
            assert!(max_y - min_y + 1 > 10);
            // Drawing off-screen text must not panic or wrap.
            surface.draw_text(-100, -100, "off screen", 0xffffff, 2);
            surface.draw_text(200, 200, "outside", 0xffffff, 1);
        }
        for y in 0..48 {
            assert!(buffer[y * stride + 80 * 4..(y + 1) * stride]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn copy_from_respects_both_strides() {
        let (mut back_buffer, back_stride) = bgr_surface(10, 6, 0);
        let (mut front_buffer, front_stride) = bgr_surface(14, 8, 20);
        // Fill the front with a sentinel colour, including its pitch padding.
        for byte in front_buffer.iter_mut() {
            *byte = 0x5a;
        }
        {
            let mut back =
                Surface::new(&mut back_buffer, 10, 6, back_stride, 4, PixelFormat::Bgr).unwrap();
            back.clear(0x102030);
            back.fill_rect(Rect::new(2, 1, 3, 4), 0xff0000);
            let mut front =
                Surface::new(&mut front_buffer, 14, 8, front_stride, 4, PixelFormat::Bgr).unwrap();
            front.copy_from(&back);
            assert_eq!(front.get_pixel(0, 0), Some(0x102030));
            assert_eq!(front.get_pixel(2, 1), Some(0xff0000));
            assert_eq!(front.get_pixel(4, 4), Some(0xff0000));
            assert_eq!(front.get_pixel(5, 4), Some(0x102030));
            // Columns beyond the source width and rows beyond source height
            // are left untouched.
            assert_eq!(front.get_pixel(10, 0), Some(0x5a5a5a));
            assert_eq!(front.get_pixel(0, 6), Some(0x5a5a5a));
        }
        // Source copy must not touch the front pitch padding.
        for y in 0..8 {
            assert!(front_buffer[y * front_stride + 14 * 4..(y + 1) * front_stride]
                .iter()
                .all(|byte| *byte == 0x5a));
        }
    }

    #[test]
    fn cursor_overlay_saves_restores_and_clips() {
        let (mut buffer, stride) = bgr_surface(40, 30, 8);
        {
            let mut surface =
                Surface::new(&mut buffer, 40, 30, stride, 4, PixelFormat::Bgr).unwrap();
            surface.clear(BG);
            surface.fill_rect(Rect::new(5, 5, 12, 8), 0x336699);
            let mut overlay = CursorOverlay::new();
            assert!(overlay.drawn_rect().is_none());
            assert!(!overlay.is_valid());

            // Draw over patterned background.
            overlay.draw(&mut surface, 7, 6, &ARROW_SPRITE);
            assert!(overlay.is_valid());
            assert_eq!(overlay.drawn_rect(), Some(Rect::new(7, 6, 12, 19)));
            assert_eq!(surface.get_pixel(7, 6), Some(CURSOR_OUTLINE));
            assert_eq!(surface.get_pixel(8, 7), Some(CURSOR_OUTLINE));
            assert_eq!(surface.get_pixel(8, 8), Some(CURSOR_FILL));
            assert_eq!(surface.get_pixel(9, 8), Some(CURSOR_OUTLINE));
            assert_eq!(ARROW_SPRITE.pixels.len(), 12 * 19);

            // Move: old pixels must be restored exactly, new position drawn.
            overlay.draw(&mut surface, 20, 3, &ARROW_SPRITE);
            assert_eq!(surface.get_pixel(7, 6), Some(0x336699));
            assert_eq!(surface.get_pixel(8, 8), Some(0x336699));
            assert_eq!(surface.get_pixel(9, 8), Some(0x336699));
            assert_eq!(surface.get_pixel(20, 3), Some(CURSOR_OUTLINE));
            assert_eq!(surface.get_pixel(21, 5), Some(CURSOR_FILL));
            assert_eq!(surface.get_pixel(22, 5), Some(CURSOR_OUTLINE));

            // Restore puts back the original background.
            overlay.restore(&mut surface);
            assert!(!overlay.is_valid());
            assert!(overlay.drawn_rect().is_none());
            assert_eq!(surface.get_pixel(20, 3), Some(BG));
            assert_eq!(surface.get_pixel(21, 5), Some(BG));
            assert_eq!(surface.get_pixel(22, 5), Some(BG));
            // Restoring twice is harmless.
            overlay.restore(&mut surface);

            // Clipped at the screen edge: only the clipped part is saved.
            overlay.draw(&mut surface, 36, 25, &ARROW_SPRITE);
            let clipped = overlay.drawn_rect().unwrap();
            assert_eq!(clipped, Rect::new(36, 25, 4, 5));
            assert_eq!(surface.get_pixel(36, 25), Some(CURSOR_OUTLINE));
            overlay.restore(&mut surface);
            assert_eq!(surface.get_pixel(36, 25), Some(BG));

            // Forget drops the saved state without writing.
            overlay.draw(&mut surface, 1, 1, &ARROW_SPRITE);
            overlay.forget();
            assert!(!overlay.is_valid());
            assert_eq!(surface.get_pixel(1, 1), Some(CURSOR_OUTLINE));
            // Completely off-screen draw does nothing.
            overlay.draw(&mut surface, 100, 100, &ARROW_SPRITE);
            assert!(!overlay.is_valid());
            assert!(overlay.drawn_rect().is_none());
        }
        for y in 0..30 {
            assert!(buffer[y * stride + 40 * 4..(y + 1) * stride]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn rect_math_is_safe() {
        let rect = Rect::new(10, 20, 30, 40);
        assert_eq!(rect.right(), 40);
        assert_eq!(rect.bottom(), 60);
        assert!(!rect.is_empty());
        assert!(rect.contains(10, 20));
        assert!(rect.contains(39, 59));
        assert!(!rect.contains(40, 20));
        assert!(!rect.contains(10, 60));
        assert!(!rect.contains(9, 20));

        let empty = Rect::new(0, 0, 0, 10);
        assert!(empty.is_empty());
        assert!(!empty.contains(0, 0));

        let inset = rect.inset(5);
        assert_eq!(inset, Rect::new(15, 25, 20, 30));
        assert!(rect.inset(50).is_empty());

        let overlap = rect.intersect(Rect::new(35, 50, 20, 20));
        assert_eq!(overlap, Rect::new(35, 50, 5, 10));
        assert!(rect.intersect(Rect::new(100, 100, 5, 5)).is_empty());

        // Huge coordinates must not overflow.
        let huge = Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        let _ = huge.right();
        let _ = huge.bottom();
        let _ = huge.inset(i32::MAX);
        let _ = huge.intersect(rect);
    }
}
