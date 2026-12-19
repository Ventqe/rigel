//! COM1 serial output for host-side debugging.
//!
//! Normal writes take the serial lock. The `raw_*` functions bypass the lock
//! and are only for panic and CPU exception handlers, where taking a lock
//! could deadlock.

use core::fmt::{self, Write};

use crate::sync::SpinLock;

const COM1: u16 = 0x3f8;

struct SerialPort;

static SERIAL: SpinLock<SerialPort> = SpinLock::new(SerialPort);

/// Sets up COM1 at 115200 baud, 8 data bits, no parity, 1 stop bit.
pub fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // no UART interrupts
        outb(COM1 + 3, 0x80); // enable DLAB
        outb(COM1 + 0, 0x01); // divisor 1 -> 115200 baud
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8N1, DLAB off
        outb(COM1 + 2, 0xc7); // enable and clear FIFOs
        outb(COM1 + 4, 0x0b); // RTS/DSR, OUT2
    }
}

/// Writes one byte, waiting until the transmit holding register is empty.
fn raw_byte(byte: u8) {
    unsafe {
        for _ in 0..100_000 {
            if inb(COM1 + 5) & 0x20 != 0 {
                break;
            }
        }
        outb(COM1, byte);
    }
}

fn raw_bytes(bytes: &[u8]) {
    for byte in bytes {
        raw_byte(*byte);
    }
}

/// Locked write of one byte. Used by the console to mirror every character.
pub fn write_byte(byte: u8) {
    let _guard = SERIAL.lock();
    raw_byte(byte);
}

/// Locked write of a string, for boot diagnostics.
pub fn write_str(text: &str) {
    let _guard = SERIAL.lock();
    raw_bytes(text.as_bytes());
}

struct RawWriter;

impl Write for RawWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        raw_bytes(s.as_bytes());
        Ok(())
    }
}

/// Lock-free string write for panic and exception paths.
pub fn raw_str(text: &str) {
    raw_bytes(text.as_bytes());
}

/// Lock-free formatted write for panic and exception paths.
pub fn raw_fmt(args: fmt::Arguments<'_>) {
    let _ = RawWriter.write_fmt(args);
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            out("al") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}
