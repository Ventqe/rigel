//! PS/2 mouse packet decoding and a small event ring buffer.
//!
//! The 8042 controller and IRQ12 driver live in the kernel binary
//! (`kernel/src/mouse_driver.rs`). This library file is pure and host-testable.

/// Mouse button state from the first packet byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseButtons {
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

impl MouseButtons {
    pub const fn none() -> Self {
        Self {
            left: false,
            right: false,
            middle: false,
        }
    }

    pub const fn from_flags(flags: u8) -> Self {
        Self {
            left: flags & 0x01 != 0,
            right: flags & 0x02 != 0,
            middle: flags & 0x04 != 0,
        }
    }

    pub const fn any(self) -> bool {
        self.left || self.right || self.middle
    }
}

impl Default for MouseButtons {
    fn default() -> Self {
        Self::none()
    }
}

/// One decoded standard 3-byte PS/2 mouse packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MousePacket {
    pub buttons: MouseButtons,
    /// Signed X movement. Positive means right.
    pub dx: i16,
    /// Signed Y movement as reported by PS/2. Positive means up.
    pub dy: i16,
    pub overflow_x: bool,
    pub overflow_y: bool,
}

impl MousePacket {
    pub const fn empty() -> Self {
        Self {
            buttons: MouseButtons::none(),
            dx: 0,
            dy: 0,
            overflow_x: false,
            overflow_y: false,
        }
    }
}

/// Decodes the standard 3-byte PS/2 mouse packet stream.
pub struct MouseDecoder {
    bytes: [u8; 3],
    len: usize,
    packets: u64,
    dropped: u64,
}

impl MouseDecoder {
    pub const fn new() -> Self {
        Self {
            bytes: [0; 3],
            len: 0,
            packets: 0,
            dropped: 0,
        }
    }

    /// Feeds one byte from the mouse. Returns a packet on every third valid byte.
    pub fn feed(&mut self, byte: u8) -> Option<MousePacket> {
        if self.len == 0 {
            // Bit 3 is always 1 in the first byte of a standard packet.
            if byte & 0x08 == 0 {
                self.dropped += 1;
                return None;
            }
            self.bytes[0] = byte;
            self.len = 1;
            return None;
        }
        if self.len == 1 {
            self.bytes[1] = byte;
            self.len = 2;
            return None;
        }
        self.bytes[2] = byte;
        self.len = 0;

        let flags = self.bytes[0];
        let packet = MousePacket {
            buttons: MouseButtons::from_flags(flags),
            dx: sign_extend(self.bytes[1], flags & 0x10 != 0),
            dy: sign_extend(self.bytes[2], flags & 0x20 != 0),
            overflow_x: flags & 0x40 != 0,
            overflow_y: flags & 0x80 != 0,
        };
        self.packets += 1;
        Some(packet)
    }

    pub fn packets(&self) -> u64 {
        self.packets
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl Default for MouseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

fn sign_extend(value: u8, negative: bool) -> i16 {
    if negative {
        (value as i16) | !0xFF
    } else {
        value as i16
    }
}

/// Number of mouse events kept by [`MouseRing`].
pub const MOUSE_RING_CAPACITY: usize = 16;

/// A small fixed-size FIFO of mouse events. When full, it drops the oldest event.
pub struct MouseRing {
    events: [MousePacket; MOUSE_RING_CAPACITY],
    head: usize,
    len: usize,
}

impl MouseRing {
    pub const fn new() -> Self {
        Self {
            events: [MousePacket::empty(); MOUSE_RING_CAPACITY],
            head: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, packet: MousePacket) {
        if self.len == MOUSE_RING_CAPACITY {
            self.head = (self.head + 1) % MOUSE_RING_CAPACITY;
            self.len -= 1;
        }
        let index = (self.head + self.len) % MOUSE_RING_CAPACITY;
        self.events[index] = packet;
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<MousePacket> {
        if self.len == 0 {
            return None;
        }
        let packet = self.events[self.head];
        self.head = (self.head + 1) % MOUSE_RING_CAPACITY;
        self.len -= 1;
        Some(packet)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for MouseRing {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(decoder: &mut MouseDecoder, bytes: &[u8]) -> Option<MousePacket> {
        let mut result = None;
        for byte in bytes {
            if let Some(packet) = decoder.feed(*byte) {
                result = Some(packet);
            }
        }
        result
    }

    #[test]
    fn decodes_buttons_and_positive_movement() {
        let mut decoder = MouseDecoder::new();
        assert_eq!(decoder.feed(0x08 | 0x01), None);
        assert_eq!(decoder.feed(10), None);
        let packet = decoder.feed(20).unwrap();
        assert_eq!(
            packet.buttons,
            MouseButtons {
                left: true,
                right: false,
                middle: false
            }
        );
        assert_eq!(packet.dx, 10);
        assert_eq!(packet.dy, 20);
        assert!(!packet.overflow_x);
        assert!(!packet.overflow_y);
        assert_eq!(decoder.packets(), 1);
    }

    #[test]
    fn decodes_all_buttons() {
        let mut decoder = MouseDecoder::new();
        let packet = feed_all(&mut decoder, &[0x08 | 0x02 | 0x04, 0, 0]).unwrap();
        assert!(packet.buttons.right);
        assert!(packet.buttons.middle);
        assert!(!packet.buttons.left);
        assert!(packet.buttons.any());

        let packet = feed_all(&mut decoder, &[0x08, 0, 0]).unwrap();
        assert_eq!(packet.buttons, MouseButtons::none());
        assert!(!packet.buttons.any());
    }

    #[test]
    fn decodes_negative_movement_signs() {
        let mut decoder = MouseDecoder::new();
        let packet = feed_all(&mut decoder, &[0x08 | 0x10 | 0x20, 0xff, 0x80]).unwrap();
        assert_eq!(packet.dx, -1);
        assert_eq!(packet.dy, -128);

        let packet = feed_all(&mut decoder, &[0x08 | 0x10, 0x80, 0x7f]).unwrap();
        assert_eq!(packet.dx, -128);
        assert_eq!(packet.dy, 127);

        let packet = feed_all(&mut decoder, &[0x08 | 0x20, 0x7f, 0x01]).unwrap();
        assert_eq!(packet.dx, 127);
        assert_eq!(packet.dy, -255);
    }

    #[test]
    fn decodes_overflow_flags_without_losing_buttons() {
        let mut decoder = MouseDecoder::new();
        let packet = feed_all(&mut decoder, &[0x08 | 0x40 | 0x80 | 0x01, 0, 0]).unwrap();
        assert!(packet.buttons.left);
        assert!(packet.overflow_x);
        assert!(packet.overflow_y);
        assert_eq!(packet.dx, 0);
        assert_eq!(packet.dy, 0);

        let packet = feed_all(&mut decoder, &[0x08 | 0x40, 0x10, 0x20]).unwrap();
        assert!(packet.overflow_x);
        assert!(!packet.overflow_y);
        assert_eq!(packet.dx, 16);
        assert_eq!(packet.dy, 32);
    }

    #[test]
    fn resynchronises_when_first_byte_lacks_sync_bit() {
        let mut decoder = MouseDecoder::new();
        assert_eq!(decoder.feed(0x01), None);
        assert_eq!(decoder.feed(0x02), None);
        assert_eq!(decoder.feed(0x03), None);
        assert_eq!(decoder.dropped(), 3);
        assert_eq!(decoder.packets(), 0);

        let packet = feed_all(&mut decoder, &[0x08, 5, 6]).unwrap();
        assert_eq!(packet.dx, 5);
        assert_eq!(packet.dy, 6);
        assert_eq!(decoder.packets(), 1);
    }

    #[test]
    fn ring_buffer_is_fifo_and_drops_oldest_when_full() {
        let mut ring = MouseRing::new();
        assert!(ring.is_empty());
        assert_eq!(ring.pop(), None);

        for value in 0..MOUSE_RING_CAPACITY {
            ring.push(MousePacket {
                dx: value as i16,
                ..MousePacket::empty()
            });
        }
        assert_eq!(ring.len(), MOUSE_RING_CAPACITY);

        let extra = MousePacket {
            dx: 99,
            ..MousePacket::empty()
        };
        ring.push(extra);
        assert_eq!(ring.len(), MOUSE_RING_CAPACITY);
        assert_eq!(ring.pop().unwrap().dx, 1);

        let mut last = None;
        while let Some(packet) = ring.pop() {
            last = Some(packet);
        }
        assert_eq!(last.unwrap().dx, 99);
        assert!(ring.is_empty());
    }
}
