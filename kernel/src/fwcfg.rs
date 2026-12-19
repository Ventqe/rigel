//! Read-only QEMU fw_cfg reader used only by the headless test passphrase hook.
//!
//! The headless QEMU test can pass `-fw_cfg name=opt/aegis/passphrase,string=...`.
//! When that item is present, passphrase prompts use its value instead of
//! waiting for keyboard input. Real machines and normal `run.sh` launches do
//! not add the item, so the hook is inactive and prompts work as usual. The
//! value is never written to any log.

use alloc::string::String;
use alloc::vec::Vec;

const FW_CFG_FILE_DIR: u16 = 0x0019;
const SELECTOR_PORT: u16 = 0x510;
const DATA_PORT: u16 = 0x511;
const HOOK_NAME: &[u8] = b"opt/aegis/passphrase";
const MAX_ENTRIES: u32 = 512;
const MAX_VALUE_LEN: usize = 256;

fn select_key(key: u16) {
    // SAFETY: port I/O to the QEMU fw_cfg selector register.
    unsafe {
        core::arch::asm!(
            "out dx, ax",
            in("dx") SELECTOR_PORT,
            in("ax") key,
            options(nomem, nostack, preserves_flags)
        );
    }
}

fn read_byte() -> u8 {
    let value: u8;
    // SAFETY: port I/O from the QEMU fw_cfg data register.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") DATA_PORT,
            out("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

fn read_be_u32() -> u32 {
    let mut bytes = [0u8; 4];
    for byte in &mut bytes {
        *byte = read_byte();
    }
    u32::from_be_bytes(bytes)
}

/// Reads a QEMU fw_cfg file item `opt/aegis/prog/<name>` and returns its bytes.
/// Used only by the shell `put <path>` command to upload a built user program
/// into the in-memory filesystem. Nothing is started automatically. Returns
/// `None` on real hardware, when the item is missing, or when it is too large.
pub fn program_hook(name: &str) -> Option<Vec<u8>> {
    if name.is_empty() || name.len() > 32 {
        return None;
    }
    let mut target = Vec::with_capacity(18 + name.len());
    target.extend_from_slice(b"opt/aegis/prog/");
    target.extend_from_slice(name.as_bytes());
    read_file_item(&target, MAX_PROGRAM_LEN)
}

const MAX_PROGRAM_LEN: usize = 65_536;

/// Walks the fw_cfg file directory and returns the bytes of `target` when its
/// size is between 1 and `max_len` bytes.
fn read_file_item(target: &[u8], max_len: usize) -> Option<Vec<u8>> {
    select_key(FW_CFG_FILE_DIR);
    let count = read_be_u32();
    if count == 0 || count > MAX_ENTRIES {
        return None;
    }
    for _ in 0..count {
        let mut entry = [0u8; 64];
        for byte in &mut entry {
            *byte = read_byte();
        }
        let size = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
        let selector = u16::from_be_bytes([entry[4], entry[5]]);
        let name_end = entry[8..]
            .iter()
            .position(|&byte| byte == 0)
            .map(|index| 8 + index)
            .unwrap_or(entry.len());
        if &entry[8..name_end] != target {
            continue;
        }
        if size == 0 || size > max_len {
            return None;
        }
        select_key(selector);
        let mut value = Vec::with_capacity(size);
        for _ in 0..size {
            value.push(read_byte());
        }
        return Some(value);
    }
    None
}

/// Reads a NUL-terminated QEMU fw_cfg string item with the exact name `target`.
fn read_string_item(target: &[u8]) -> Option<String> {
    select_key(FW_CFG_FILE_DIR);
    let count = read_be_u32();
    if count == 0 || count > MAX_ENTRIES {
        return None;
    }
    for _ in 0..count {
        let mut entry = [0u8; 64];
        for byte in &mut entry {
            *byte = read_byte();
        }
        let size = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
        let selector = u16::from_be_bytes([entry[4], entry[5]]);
        let name_end = entry[8..]
            .iter()
            .position(|&byte| byte == 0)
            .map(|index| 8 + index)
            .unwrap_or(entry.len());
        if &entry[8..name_end] != target {
            continue;
        }
        if size == 0 || size > MAX_VALUE_LEN {
            return None;
        }
        select_key(selector);
        let mut value = Vec::with_capacity(size);
        for _ in 0..size {
            value.push(read_byte());
        }
        // QEMU string items are NUL-terminated.
        if value.last() == Some(&0) {
            value.pop();
        }
        return String::from_utf8(value).ok();
    }
    None
}

/// Returns the value of the `opt/aegis/passphrase` fw_cfg item, if QEMU
/// provided one. On real hardware or without the QEMU option this is `None`.
pub fn passphrase_hook() -> Option<String> {
    read_string_item(HOOK_NAME)
}

/// Optional headless-test login user name (`opt/aegis/user`). No item is
/// attached by `./run.sh`, so manual runs always prompt.
pub fn user_hook() -> Option<String> {
    read_string_item(b"opt/aegis/user")
}

/// Optional headless-test login password (`opt/aegis/password`). The value is
/// only used for the login prompt and is never logged.
pub fn password_hook() -> Option<String> {
    read_string_item(b"opt/aegis/password")
}
