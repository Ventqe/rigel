//! File permission bits, mode parsing/formatting, umask and access checks.
//! Pure and host-testable.

use alloc::format;
use alloc::string::String;

/// Built-in owner/admin account id.
pub const OWNER_UID: u32 = 0;
/// Built-in owner group id.
pub const OWNERS_GID: u32 = 0;
/// Shared group id for normal user accounts.
pub const USERS_GID: u32 = 100;

/// Default process umask: new files and folders are owner-only.
pub const UMASK: u16 = 0o077;

/// Permission bit: read.
pub const READ: u16 = 4;
/// Permission bit: write.
pub const WRITE: u16 = 2;
/// Permission bit: execute / folder traverse.
pub const EXECUTE: u16 = 1;

/// Default mode for a newly created file under [`UMASK`] (0o600).
pub fn default_file_mode() -> u16 {
    apply_umask(0o666)
}

/// Default mode for a newly created folder under [`UMASK`] (0o700).
pub fn default_dir_mode() -> u16 {
    apply_umask(0o777)
}

/// Removes the umask bits from a requested permission mode.
pub fn apply_umask(requested: u16) -> u16 {
    requested & 0o777 & !UMASK
}

/// Who is asking for access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub uid: u32,
    pub gid: u32,
    pub is_admin: bool,
}

impl Actor {
    /// The built-in owner/admin actor.
    pub const fn owner() -> Self {
        Self {
            uid: OWNER_UID,
            gid: OWNERS_GID,
            is_admin: true,
        }
    }

    /// A normal user actor.
    pub const fn user(uid: u32) -> Self {
        Self {
            uid,
            gid: USERS_GID,
            is_admin: false,
        }
    }
}

/// Parses an octal mode with 3 or 4 digits (for example `755` or `0640`).
pub fn parse_mode(text: &str) -> Result<u16, &'static str> {
    let bytes = text.as_bytes();
    if bytes.len() != 3 && bytes.len() != 4 {
        return Err("mode must be 3 or 4 octal digits");
    }
    let mut value: u16 = 0;
    for &byte in bytes {
        if !(b'0'..=b'7').contains(&byte) {
            return Err("mode must be 3 or 4 octal digits");
        }
        value = (value << 3) | (byte - b'0') as u16;
    }
    Ok(value & 0o7777)
}

/// Formats the nine rwx permission characters, for example `rwxr-x---`.
pub fn format_mode(mode: u16) -> String {
    let mut text = String::with_capacity(9);
    let bits = [
        (mode >> 6) & 7,
        (mode >> 3) & 7,
        mode & 7,
    ];
    for group in bits {
        text.push(if group & 4 != 0 { 'r' } else { '-' });
        text.push(if group & 2 != 0 { 'w' } else { '-' });
        text.push(if group & 1 != 0 { 'x' } else { '-' });
    }
    text
}

/// Formats a mode as 4 octal digits, for example `0640`.
pub fn format_octal(mode: u16) -> String {
    format!("{:04o}", mode & 0o7777)
}

/// True when `actor` may use `need` (a combination of READ, WRITE, EXECUTE)
/// on a node with `mode`, `file_uid` and `file_gid`. Admins bypass checks.
pub fn allowed(mode: u16, file_uid: u32, file_gid: u32, actor: Actor, need: u16) -> bool {
    if actor.is_admin {
        return true;
    }
    let class = if actor.uid == file_uid {
        (mode >> 6) & 7
    } else if actor.gid == file_gid {
        (mode >> 3) & 7
    } else {
        mode & 7
    };
    (class & need) == need
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_modes() {
        assert_eq!(parse_mode("755"), Ok(0o755));
        assert_eq!(parse_mode("0640"), Ok(0o640));
        assert_eq!(parse_mode("000"), Ok(0));
        assert_eq!(parse_mode("1777"), Ok(0o1777));
        assert_eq!(parse_mode(""), Err("mode must be 3 or 4 octal digits"));
        assert_eq!(parse_mode("75"), Err("mode must be 3 or 4 octal digits"));
        assert_eq!(parse_mode("07555"), Err("mode must be 3 or 4 octal digits"));
        assert_eq!(parse_mode("789"), Err("mode must be 3 or 4 octal digits"));
        assert_eq!(parse_mode("rwx"), Err("mode must be 3 or 4 octal digits"));

        assert_eq!(format_mode(0o755), "rwxr-xr-x");
        assert_eq!(format_mode(0o640), "rw-r-----");
        assert_eq!(format_mode(0o700), "rwx------");
        assert_eq!(format_mode(0o044), "---r--r--");
        assert_eq!(format_mode(0), "---------");
        assert_eq!(format_octal(0o640), "0640");
    }

    #[test]
    fn owner_group_other_and_admin_checks() {
        let uid = 1000;
        let owner = Actor::user(uid);
        let other = Actor::user(1001);
        let admin = Actor::owner();
        // Owner rwx, group r-x, other ---.
        let mode = 0o750;

        assert!(allowed(mode, uid, USERS_GID, owner, READ | WRITE | EXECUTE));
        assert!(allowed(mode, uid, USERS_GID, other, READ | EXECUTE));
        assert!(!allowed(mode, uid, USERS_GID, other, WRITE));
        assert!(allowed(mode, uid, 99, owner, READ));
        // Different uid and different gid: other class, no access.
        assert!(!allowed(mode, uid, 99, other, READ));
        assert!(allowed(mode, uid, 99, admin, READ | WRITE | EXECUTE));
        // Group class used when uid differs but gid matches.
        assert!(allowed(0o740, uid, USERS_GID, other, READ));
        assert!(!allowed(0o040, uid, 99, other, READ));
    }

    #[test]
    fn umask_defaults_are_owner_only() {
        assert_eq!(UMASK, 0o077);
        assert_eq!(default_file_mode(), 0o600);
        assert_eq!(default_dir_mode(), 0o700);
        assert_eq!(apply_umask(0o666), 0o600);
        assert_eq!(apply_umask(0o777), 0o700);
        assert_eq!(apply_umask(0o755), 0o700);
    }
}
