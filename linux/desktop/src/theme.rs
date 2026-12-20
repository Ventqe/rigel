//! Rigel Mono theme: the single source for palette, type scale and spacing.
//!
//! This file is shared by the desktop (`linux/desktop`) and Rigel Browser
//! (`browser`, included by path). To carry the theme to another branch, copy
//! this one file and keep the calls to these names in the UI code.
//!
//! Direction: black and white minimalist, like a well-made terminal tool or a
//! Swiss manual. Strictly monochrome: every palette value has R = G = B.
//! Square corners, flat surfaces, 1 px hairlines, white fill + black text for
//! active/selected/focused controls, white outline for focus elsewhere.

pub type Rgb = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

// ---------------------------------------------------------------------------
// Palette (strictly neutral greys; R = G = B)
// ---------------------------------------------------------------------------

/// Deepest black: terminal and editor fields, logo keyhole.
pub const BLACK: Rgb = rgb(5, 5, 5);
/// Desktop panels, top bar and quiet page backdrop.
pub const DESKTOP: Rgb = rgb(10, 10, 10);
/// Window and dialog surfaces.
pub const SURFACE: Rgb = rgb(15, 15, 15);
/// Title bars and quiet secondary slabs.
pub const TITLE_BAR: Rgb = rgb(19, 19, 19);
/// Cards, tiles, inactive buttons, secondary panels.
pub const PANEL: Rgb = rgb(21, 21, 21);
/// Input, terminal, editor and list wells.
pub const FIELD: Rgb = rgb(7, 7, 7);
/// 1 px dividers, card borders and quiet outlines.
pub const HAIRLINE: Rgb = rgb(43, 43, 43);
/// Stronger grey outline for resize hints and inactive controls.
pub const HAIRLINE_STRONG: Rgb = rgb(74, 74, 74);
/// Pure white: active fills, focus outlines, logo, primary text emphasis.
pub const WHITE: Rgb = rgb(255, 255, 255);
/// Primary text on black and grey surfaces.
pub const TEXT: Rgb = rgb(242, 242, 242);
/// Secondary text, labels, hints that still need to be read.
pub const MUTED: Rgb = rgb(163, 163, 163);
/// Tertiary text and meta labels.
pub const FAINT: Rgb = rgb(107, 107, 107);
/// Disabled text and disabled outlines. Grey, never randomly dimmed.
pub const DISABLED: Rgb = rgb(85, 85, 85);
/// Text and marks drawn on a white fill.
pub const INK: Rgb = rgb(10, 10, 10);
/// Quiet selected-row fill when a full white inversion would be too loud.
pub const ROW_SELECTED: Rgb = rgb(36, 36, 36);
/// Hover surface (used by the browser's GTK CSS).
pub const HOVER: Rgb = rgb(30, 30, 30);
/// Modal backdrop (solid, opaque black; no translucency or blur).
pub const BACKDROP: Rgb = rgb(0, 0, 0);

// Short role-compatible names used by older UI code. New code should use the
// role names above; these stay in this file so there is still one palette.
pub const BG: Rgb = DESKTOP;
pub const BG_DARK: Rgb = BLACK;
pub const TOP: Rgb = DESKTOP;
pub const TOP_LINE: Rgb = HAIRLINE;
pub const WINDOW: Rgb = SURFACE;
pub const EDITOR_BG: Rgb = FIELD;
pub const TITLE_BG: Rgb = TITLE_BAR;
pub const BORDER: Rgb = HAIRLINE;
pub const ACCENT: Rgb = WHITE;
pub const ACCENT_DIM: Rgb = HAIRLINE_STRONG;
pub const DIM: Rgb = MUTED;
pub const GOLD: Rgb = TEXT;
pub const GOLD_BG: Rgb = PANEL;
pub const CLOSE: Rgb = TITLE_BAR;
pub const SELECT: Rgb = ROW_SELECTED;
pub const ERROR: Rgb = TEXT;
pub const SHADOW: Rgb = BLACK;

// ---------------------------------------------------------------------------
// Type scale (Noto Sans Mono Bitmap, one typeface everywhere)
// ---------------------------------------------------------------------------

/// Body text: 16 px bitmap, regular, 10x18 px cell.
pub const TYPE_BODY: u32 = 16;
/// Section and window titles: 20 px bitmap, bold, 12x24 px cell.
pub const TYPE_TITLE: u32 = 20;
/// Page and wizard titles: 24 px bitmap, bold, 14x28 px cell.
pub const TYPE_HEADING: u32 = 24;
/// Brand and welcome display: 32 px bitmap, bold, 19x38 px cell.
pub const TYPE_DISPLAY: u32 = 32;

pub const LINE_BODY: i32 = 18;
pub const LINE_TITLE: i32 = 24;
pub const LINE_HEADING: i32 = 28;
pub const LINE_DISPLAY: i32 = 38;

pub const TYPE_SCALE: [u32; 4] = [TYPE_BODY, TYPE_TITLE, TYPE_HEADING, TYPE_DISPLAY];

// ---------------------------------------------------------------------------
// Grid and spacing
// ---------------------------------------------------------------------------

pub const SPACE_1: i32 = 4;
pub const SPACE_2: i32 = 8;
pub const SPACE_3: i32 = 12;
pub const SPACE_4: i32 = 16;
pub const SPACE_5: i32 = 20;
pub const SPACE_6: i32 = 24;
pub const SPACE_8: i32 = 32;
pub const SPACE_10: i32 = 40;

/// Outer margin for windows, dialogs and page content on a 1280 px screen.
pub const MARGIN: i32 = 32;
/// All corners are square.
pub const RADIUS: i32 = 0;
/// All borders and rules are one pixel.
pub const HAIRLINE_W: i32 = 1;

pub const TOP_BAR_H: i32 = 48;
pub const BOTTOM_BAR_H: i32 = 28;
pub const WINDOW_TITLE_H: i32 = 34;
pub const BUTTON_H: i32 = 32;
pub const ROW_H: i32 = 28;
pub const LIST_ROW_H: i32 = 44;
pub const FIELD_H: i32 = 34;
