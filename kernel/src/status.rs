//! Pure privacy/status dashboard facts and text formatting.
//!
//! Everything here works on plain values so it can be host-tested. The kernel
//! collects the live values and the GUI and `status` command share this format.
//! No telemetry is collected and nothing here writes to disk.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Encryption state of the data disk vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultState {
    NoDisk,
    NotEncrypted,
    EncryptedLocked,
    EncryptedUnlocked,
}

impl VaultState {
    pub fn label(self) -> &'static str {
        match self {
            VaultState::NoDisk => "no data disk",
            VaultState::NotEncrypted => "not encrypted (next sync encrypts)",
            VaultState::EncryptedLocked => "encrypted (locked)",
            VaultState::EncryptedUnlocked => "encrypted (unlocked)",
        }
    }

    pub fn is_encrypted(self) -> bool {
        matches!(
            self,
            VaultState::EncryptedLocked | VaultState::EncryptedUnlocked
        )
    }
}

/// Result of a manual save/sync action (GUI button or shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Saved {
        disk_bytes: u64,
        sectors: u64,
        encrypted: bool,
    },
    RefusedAdmin,
    RefusedPassphrase(&'static str),
    Failed(String),
    BlockedUnsavedEdits,
}

impl SyncOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, SyncOutcome::Saved { .. })
    }

    /// One-line message shown to the user. Never claims success unless the
    /// disk write returned Ok.
    pub fn message(&self) -> String {
        match self {
            SyncOutcome::Saved {
                disk_bytes,
                sectors,
                encrypted,
            } => format!(
                "Synced filesystem to data disk: {} bytes written ({} sectors){}",
                disk_bytes,
                sectors,
                if *encrypted { ", encrypted format v2" } else { "" }
            ),
            SyncOutcome::RefusedAdmin => {
                String::from("sync: Permission denied (admin only)")
            }
            SyncOutcome::RefusedPassphrase(reason) => {
                format!("sync: {}. Data disk not written.", reason)
            }
            SyncOutcome::Failed(error) => format!("sync: {}. Data disk not written.", error),
            SyncOutcome::BlockedUnsavedEdits => String::from(
                "sync: Edit has unsaved changes. Save or discard them before syncing.",
            ),
        }
    }
}

/// Pure helper for deciding if a sync may proceed.
pub fn check_sync_admin(is_admin: bool) -> Result<(), SyncOutcome> {
    if is_admin {
        Ok(())
    } else {
        Err(SyncOutcome::RefusedAdmin)
    }
}

/// Pure helper that refuses sync while the editor has unsaved edits.
pub fn check_unsaved_edits(has_unsaved: bool) -> Result<(), SyncOutcome> {
    if has_unsaved {
        Err(SyncOutcome::BlockedUnsavedEdits)
    } else {
        Ok(())
    }
}

/// Top-bar network badge label.
pub fn network_badge(enabled: bool) -> &'static str {
    if enabled {
        "NET ON"
    } else {
        "NET OFF"
    }
}

/// All facts shown in the Status/Privacy window and by `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusFacts {
    pub user: String,
    pub admin: bool,
    pub net_enabled: bool,
    pub net_present: bool,
    pub ip: String,
    pub prefix: u8,
    pub gateway: String,
    pub dns: String,
    pub disk_used: u64,
    pub disk_total: u64,
    pub fs_bytes: u64,
    pub fs_nodes: usize,
    pub fs_max_nodes: usize,
    pub vault: VaultState,
    pub ram_total: u64,
    pub ram_used: u64,
    pub uptime_secs: u64,
    pub programs: usize,
    pub last_sync: Option<String>,
}

/// Formats a byte count as "N bytes" (small) or "N.N MiB" when large enough.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        let whole = bytes / (1024 * 1024);
        let tenth = (bytes % (1024 * 1024)) / (1024 * 1024 / 10);
        format!("{}.{} MiB", whole, tenth)
    } else if bytes >= 1024 {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{} bytes", bytes)
    }
}

fn format_uptime(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    format!("{:02}:{:02}:{:02}", hours, minutes, secs)
}

impl StatusFacts {
    /// Network state line: off, or on with IP, gateway and DNS.
    pub fn network_line(&self) -> String {
        if !self.net_enabled {
            return String::from("Network: off (NET OFF)");
        }
        if !self.net_present {
            return String::from("Network: on (no device)");
        }
        format!(
            "Network: on (NET ON) IP {}/{} gateway {} DNS {}",
            self.ip, self.prefix, self.gateway, self.dns
        )
    }

    /// Same facts as the Status window, as plain text for the `status` command.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(String::from("Aegis status (local only, no telemetry)"));
        lines.push(format!(
            "User: {}{}",
            self.user,
            if self.admin { " (admin)" } else { "" }
        ));
        lines.push(self.network_line());
        lines.push(format!(
            "Disk: {} used of {}, {} free",
            format_bytes(self.disk_used.max(self.fs_bytes)),
            format_bytes(self.disk_total),
            format_bytes(self.disk_total.saturating_sub(self.disk_used.max(self.fs_bytes)))
        ));
        lines.push(format!(
            "Filesystem: {} in files, {}/{} nodes",
            format_bytes(self.fs_bytes),
            self.fs_nodes,
            self.fs_max_nodes
        ));
        lines.push(format!("Vault: {}", self.vault.label()));
        lines.push(format!(
            "RAM: {} used of {} ({} free)",
            format_bytes(self.ram_used),
            format_bytes(self.ram_total),
            format_bytes(self.ram_total.saturating_sub(self.ram_used))
        ));
        lines.push(format!("Uptime: {}", format_uptime(self.uptime_secs)));
        lines.push(format!("Running programs: {}", self.programs));
        match &self.last_sync {
            Some(note) => lines.push(format!("Last sync: {}", note)),
            None => lines.push(String::from("Last sync: not this session")),
        }
        lines
    }

    /// Compact lines for the Status window (shorter than `lines`, all facts).
    pub fn window_lines(&self) -> Vec<String> {
        vec![
            format!(
                "User: {}{}",
                self.user,
                if self.admin { " (admin)" } else { "" }
            ),
            if self.net_enabled && self.net_present {
                format!("Network: ON  {}", network_badge(true))
            } else {
                format!(
                    "Network: {}  {}",
                    if self.net_enabled { "on" } else { "off" },
                    network_badge(self.net_enabled)
                )
            },
            if self.net_enabled && self.net_present {
                format!(
                    "IP {}/{}  GW {}  DNS {}",
                    self.ip, self.prefix, self.gateway, self.dns
                )
            } else {
                String::from("Networking is off; no traffic is sent.")
            },
            format!(
                "Disk: {} used / {} total ({} free)",
                format_bytes(self.disk_used.max(self.fs_bytes)),
                format_bytes(self.disk_total),
                format_bytes(self.disk_total.saturating_sub(self.disk_used.max(self.fs_bytes)))
            ),
            format!("Vault: {}", self.vault.label()),
            format!(
                "RAM: {} / {} used",
                format_bytes(self.ram_used),
                format_bytes(self.ram_total)
            ),
            format!("Uptime: {}", format_uptime(self.uptime_secs)),
            format!("Programs: {} running", self.programs),
            match &self.last_sync {
                Some(note) => format!("Sync: {}", note),
                None => String::from("Sync: not synced this session"),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> StatusFacts {
        StatusFacts {
            user: String::from("owner"),
            admin: true,
            net_enabled: false,
            net_present: true,
            ip: String::from("10.0.2.15"),
            prefix: 24,
            gateway: String::from("10.0.2.2"),
            dns: String::from("10.0.2.3"),
            disk_used: 4096,
            disk_total: 2 * 1024 * 1024,
            fs_bytes: 1024,
            fs_nodes: 5,
            fs_max_nodes: 256,
            vault: VaultState::EncryptedUnlocked,
            ram_total: 8 * 1024 * 1024,
            ram_used: 1024 * 1024,
            uptime_secs: 65,
            programs: 1,
            last_sync: None,
        }
    }

    #[test]
    fn badge_reflects_network_state() {
        assert_eq!(network_badge(false), "NET OFF");
        assert_eq!(network_badge(true), "NET ON");
    }

    #[test]
    fn default_status_shows_offline_and_user() {
        let facts = sample();
        let lines = facts.lines();
        let joined = lines.join("\n");
        assert!(joined.contains("User: owner (admin)"));
        assert!(joined.contains("Network: off (NET OFF)"));
        assert!(!joined.contains("10.0.2.15"));
        assert!(joined.contains("Vault: encrypted (unlocked)"));
        assert!(joined.contains("Uptime: 00:01:05"));
        assert!(joined.contains("Running programs: 1"));
        assert!(joined.contains("Last sync: not this session"));
        let window = facts.window_lines().join("\n");
        assert!(window.contains("NET OFF"));
        assert!(window.contains("Sync: not synced this session"));
    }

    #[test]
    fn online_status_lists_network_details() {
        let mut facts = sample();
        facts.net_enabled = true;
        let lines = facts.lines().join("\n");
        assert!(lines.contains("Network: on (NET ON) IP 10.0.2.15/24 gateway 10.0.2.2 DNS 10.0.2.3"));
        assert!(lines.contains("NET ON"));
        let window = facts.window_lines().join("\n");
        assert!(window.contains("Network: ON  NET ON"));
        assert!(window.contains("IP 10.0.2.15/24  GW 10.0.2.2  DNS 10.0.2.3"));
    }

    #[test]
    fn byte_formatting_is_readable() {
        assert_eq!(format_bytes(512), "512 bytes");
        assert_eq!(format_bytes(2048), "2 KiB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MiB");
        assert_eq!(format_bytes(1536 * 1024), "1.5 MiB");
    }

    #[test]
    fn sync_messages_are_honest() {
        let ok = SyncOutcome::Saved {
            disk_bytes: 2 * 1024 * 1024,
            sectors: 4096,
            encrypted: true,
        };
        assert!(ok.is_ok());
        assert!(ok.message().contains("Synced filesystem"));
        assert!(ok.message().contains("encrypted format v2"));
        assert!(!SyncOutcome::RefusedAdmin.is_ok());
        assert!(SyncOutcome::RefusedAdmin
            .message()
            .contains("Permission denied (admin only)"));
        assert!(SyncOutcome::Failed(String::from("disk error"))
            .message()
            .contains("not written"));
        assert!(SyncOutcome::BlockedUnsavedEdits
            .message()
            .contains("unsaved changes"));
        assert!(check_sync_admin(false).is_err());
        assert!(check_sync_admin(true).is_ok());
        assert!(check_unsaved_edits(true).is_err());
        assert!(check_unsaved_edits(false).is_ok());
    }

    #[test]
    fn vault_labels_are_clear() {
        assert!(!VaultState::NotEncrypted.is_encrypted());
        assert!(VaultState::EncryptedUnlocked.is_encrypted());
        assert!(VaultState::EncryptedLocked.is_encrypted());
        assert!(VaultState::NotEncrypted.label().contains("not encrypted"));
    }
}
