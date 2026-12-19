//! PS/2 keyboard decoder for scancode set 1 (the set used by QEMU and PCs in
//! legacy mode). It turns make/release scancodes into shell input bytes.

pub const KEY_BACKSPACE: u8 = 0x08;
pub const KEY_ESCAPE: u8 = 0x1b;
pub const KEY_ENTER: u8 = b'\n';
/// Extended (E0-prefixed) navigation keys. The shell ignores these bytes.
pub const KEY_UP: u8 = 0x90;
pub const KEY_DOWN: u8 = 0x91;
pub const KEY_LEFT: u8 = 0x92;
pub const KEY_RIGHT: u8 = 0x93;
pub const KEY_PAGEUP: u8 = 0x94;
pub const KEY_PAGEDOWN: u8 = 0x95;
/// Home, End, Delete, Tab and the Ctrl shortcuts used by the editor app.
pub const KEY_HOME: u8 = 0x96;
pub const KEY_END: u8 = 0x97;
pub const KEY_DELETE: u8 = 0x98;
pub const KEY_TAB: u8 = 0x99;
pub const KEY_CTRL_S: u8 = 0x9a;
pub const KEY_CTRL_Z: u8 = 0x9b;
/// Ctrl+C: interrupts the foreground user program (SIGINT).
pub const KEY_CTRL_C: u8 = 0x9c;
/// Editor shortcuts: Find, Go to line, Save As, and Select all.
pub const KEY_CTRL_F: u8 = 0x9d;
pub const KEY_CTRL_G: u8 = 0x9e;
pub const KEY_CTRL_SHIFT_S: u8 = 0x9f;
pub const KEY_CTRL_A: u8 = 0xa0;

const SHIFT_LEFT: u8 = 0x2a;
const CTRL_LEFT: u8 = 0x1d;
const SHIFT_RIGHT: u8 = 0x36;
const CAPS_LOCK: u8 = 0x3a;
const EXTENDED_PREFIX: u8 = 0xe0;

/// Unshifted US-layout bytes, indexed by scancode 0..=57.
const NORMAL: [u8; 58] = [
    0,
    KEY_ESCAPE, // Esc
    b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=',
    KEY_BACKSPACE, KEY_TAB,
    b'q', b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']',
    KEY_ENTER,
    0, // Left Ctrl (tracked separately)
    b'a', b's', b'd', b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`',
    0, // Left Shift (handled separately)
    b'\\',
    b'z', b'x', b'c', b'v', b'b', b'n', b'm', b',', b'.', b'/',
    0, // Right Shift (handled separately)
    b'*',
    0, // Left Alt (ignored)
    b' ',
];

/// Shifted US-layout bytes, indexed by scancode 0..=57.
const SHIFTED: [u8; 58] = [
    0,
    KEY_ESCAPE,
    b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+',
    KEY_BACKSPACE, KEY_TAB,
    b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}',
    KEY_ENTER,
    0,
    b'A', b'S', b'D', b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~',
    0,
    b'|',
    b'Z', b'X', b'C', b'V', b'B', b'N', b'M', b'<', b'>', b'?',
    0,
    b'*',
    0,
    b' ',
];

/// Stateful decoder. Feed it every byte read from port 0x60.
pub struct KeyboardDecoder {
    shift_left: bool,
    shift_right: bool,
    ctrl_left: bool,
    caps_lock: bool,
    extended: bool,
}

impl KeyboardDecoder {
    pub const fn new() -> Self {
        Self {
            shift_left: false,
            shift_right: false,
            ctrl_left: false,
            caps_lock: false,
            extended: false,
        }
    }

    /// Consumes one scancode and returns a shell byte if the key produces one.
    ///
    /// Enter becomes `\n`, Backspace becomes `0x08`, and printable keys become
    /// their ASCII byte. Releases, modifiers and unsupported keys return `None`.
    pub fn feed(&mut self, scancode: u8) -> Option<u8> {
        if scancode == EXTENDED_PREFIX {
            self.extended = true;
            return None;
        }
        let released = scancode & 0x80 != 0;
        let code = scancode & 0x7f;
        if self.extended {
            // Arrow and page keys become navigation bytes for the desktop
            // apps. Other extended keys (right Ctrl, keypad and so on) are
            // ignored.
            self.extended = false;
            if released {
                return None;
            }
            return match code {
                0x48 => Some(KEY_UP),
                0x50 => Some(KEY_DOWN),
                0x4b => Some(KEY_LEFT),
                0x4d => Some(KEY_RIGHT),
                0x49 => Some(KEY_PAGEUP),
                0x51 => Some(KEY_PAGEDOWN),
                0x47 => Some(KEY_HOME),
                0x4f => Some(KEY_END),
                0x53 => Some(KEY_DELETE),
                _ => None,
            };
        }
        match code {
            SHIFT_LEFT => {
                self.shift_left = !released;
                return None;
            }
            CTRL_LEFT => {
                self.ctrl_left = !released;
                return None;
            }
            SHIFT_RIGHT => {
                self.shift_right = !released;
                return None;
            }
            CAPS_LOCK => {
                if !released {
                    self.caps_lock = !self.caps_lock;
                }
                return None;
            }
            _ => {}
        }

        if released {
            return None;
        }
        // While Ctrl is held only the editor shortcuts are reported; other
        // Ctrl+key combinations do not type a plain character.
        if self.ctrl_left {
            let shift = self.shift_left || self.shift_right;
            return match code {
                0x1f => Some(if shift { KEY_CTRL_SHIFT_S } else { KEY_CTRL_S }),
                0x2c => Some(KEY_CTRL_Z),
                0x2e => Some(KEY_CTRL_C),
                0x21 => Some(KEY_CTRL_F),
                0x22 => Some(KEY_CTRL_G),
                0x1e => Some(KEY_CTRL_A),
                _ => None,
            };
        }
        let index = usize::from(code);
        if index >= NORMAL.len() {
            return None;
        }
        let shift = self.shift_left || self.shift_right;
        let mut byte = if shift {
            SHIFTED[index]
        } else {
            NORMAL[index]
        };
        if self.caps_lock && byte.is_ascii_alphabetic() {
            byte = if shift {
                byte.to_ascii_lowercase()
            } else {
                byte.to_ascii_uppercase()
            };
        }
        if byte == 0 { None } else { Some(byte) }
    }
}

impl Default for KeyboardDecoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_lowercase_letters() {
        let mut keyboard = KeyboardDecoder::new();
        let input = [0x23, 0x12, 0x26, 0x26, 0x18, 0x39]; // h e l l o spc
        let output: [u8; 6] = [b'h', b'e', b'l', b'l', b'o', b' '];
        for (code, expected) in input.into_iter().zip(output) {
            assert_eq!(keyboard.feed(code), Some(expected));
            assert_eq!(keyboard.feed(code | 0x80), None);
        }
    }

    #[test]
    fn shift_produces_uppercase_and_symbols() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(SHIFT_LEFT), None);
        assert_eq!(keyboard.feed(0x23), Some(b'H'));
        assert_eq!(keyboard.feed(0x02), Some(b'!'));
        assert_eq!(keyboard.feed(0x13), Some(b'R'));
        assert_eq!(keyboard.feed(SHIFT_LEFT | 0x80), None);
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
        assert_eq!(keyboard.feed(SHIFT_RIGHT), None);
        assert_eq!(keyboard.feed(0x17), Some(b'I'));
        assert_eq!(keyboard.feed(SHIFT_RIGHT | 0x80), None);
        assert_eq!(keyboard.feed(0x17), Some(b'i'));
    }

    #[test]
    fn caps_lock_toggles_and_shift_reverses_it() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(CAPS_LOCK), None);
        assert_eq!(keyboard.feed(0x23), Some(b'H'));
        assert_eq!(keyboard.feed(0x12), Some(b'E'));
        assert_eq!(keyboard.feed(SHIFT_LEFT), None);
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
        assert_eq!(keyboard.feed(SHIFT_LEFT | 0x80), None);
        assert_eq!(keyboard.feed(0x23), Some(b'H'));
        assert_eq!(keyboard.feed(CAPS_LOCK | 0x80), None); // releasing Caps Lock does nothing
        assert_eq!(keyboard.feed(0x23), Some(b'H'));
        assert_eq!(keyboard.feed(CAPS_LOCK), None); // press again: off
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
    }

    #[test]
    fn escape_is_reported_on_press_only() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(0x01), Some(KEY_ESCAPE));
        assert_eq!(keyboard.feed(0x01 | 0x80), None);
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
    }

    #[test]
    fn backspace_and_enter_are_reported() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(0x0e), Some(KEY_BACKSPACE));
        assert_eq!(keyboard.feed(0x1c), Some(KEY_ENTER));
        assert_eq!(keyboard.feed(0x1c | 0x80), None);
    }

    #[test]
    fn extended_keys_and_unknown_codes_are_ignored() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
        assert_eq!(keyboard.feed(0x48), Some(KEY_UP));
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
        assert_eq!(keyboard.feed(0x5b), None); // unknown high scancode
        assert_eq!(keyboard.feed(0x1d), None); // Left Ctrl
        assert_eq!(keyboard.feed(0x38), None); // Left Alt
    }

    #[test]
    fn extended_arrow_and_page_keys_are_decoded() {
        let mut keyboard = KeyboardDecoder::new();
        let cases = [
            (0x48, KEY_UP),
            (0x50, KEY_DOWN),
            (0x4b, KEY_LEFT),
            (0x4d, KEY_RIGHT),
            (0x49, KEY_PAGEUP),
            (0x51, KEY_PAGEDOWN),
        ];
        for (code, expected) in cases {
            assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
            assert_eq!(keyboard.feed(code), Some(expected));
            // Releases of extended keys produce nothing.
            assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
            assert_eq!(keyboard.feed(code | 0x80), None);
        }
        // Unknown extended keys still produce nothing.
        assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
        assert_eq!(keyboard.feed(0x1d), None); // right Ctrl
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
    }

    #[test]
    fn home_end_delete_and_tab_are_decoded() {
        let mut keyboard = KeyboardDecoder::new();
        let cases = [(0x47, KEY_HOME), (0x4f, KEY_END), (0x53, KEY_DELETE)];
        for (code, expected) in cases {
            assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
            assert_eq!(keyboard.feed(code), Some(expected));
            assert_eq!(keyboard.feed(EXTENDED_PREFIX), None);
            assert_eq!(keyboard.feed(code | 0x80), None);
        }
        assert_eq!(keyboard.feed(0x0f), Some(KEY_TAB));
        assert_eq!(keyboard.feed(0x0f | 0x80), None);
    }

    #[test]
    fn ctrl_s_and_ctrl_z_are_shortcuts_and_other_ctrl_keys_are_ignored() {
        let mut keyboard = KeyboardDecoder::new();
        assert_eq!(keyboard.feed(CTRL_LEFT), None);
        assert_eq!(keyboard.feed(0x1f), Some(KEY_CTRL_S)); // Ctrl+S
        assert_eq!(keyboard.feed(0x1f | 0x80), None);
        assert_eq!(keyboard.feed(0x2c), Some(KEY_CTRL_Z)); // Ctrl+Z
        assert_eq!(keyboard.feed(0x2c | 0x80), None);
        assert_eq!(keyboard.feed(0x1e), Some(KEY_CTRL_A)); // Ctrl+A
        assert_eq!(keyboard.feed(0x21), Some(KEY_CTRL_F)); // Ctrl+F
        assert_eq!(keyboard.feed(0x22), Some(KEY_CTRL_G)); // Ctrl+G
        assert_eq!(keyboard.feed(SHIFT_LEFT), None);
        assert_eq!(keyboard.feed(0x1f), Some(KEY_CTRL_SHIFT_S)); // Ctrl+Shift+S
        assert_eq!(keyboard.feed(SHIFT_LEFT | 0x80), None);
        assert_eq!(keyboard.feed(0x2d), None); // Ctrl+X types nothing
        assert_eq!(keyboard.feed(CTRL_LEFT | 0x80), None);
        // Without Ctrl, S and Z are ordinary letters again.
        assert_eq!(keyboard.feed(0x1f), Some(b's'));
        assert_eq!(keyboard.feed(0x2c), Some(b'z'));
        // Ctrl+Shift+S is Save As; other Ctrl combinations type nothing.
        assert_eq!(keyboard.feed(SHIFT_LEFT), None);
        assert_eq!(keyboard.feed(CTRL_LEFT), None);
        assert_eq!(keyboard.feed(0x1f), Some(KEY_CTRL_SHIFT_S));
        assert_eq!(keyboard.feed(CTRL_LEFT | 0x80), None);
        assert_eq!(keyboard.feed(SHIFT_LEFT | 0x80), None);
        assert_eq!(keyboard.feed(0x23), Some(b'h'));
    }
}
