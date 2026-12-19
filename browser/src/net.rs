//! Network state for Rigel Browser.
//!
//! Rigel keeps networking OFF after boot. The browser asks `rigel-net status`
//! (the same helper that drives the desktop NET OFF / NET ON badge) and never
//! makes a network request while the network is off. When `rigel-net` is not
//! available (for example on a normal Arch desktop), it falls back to reading
//! /sys/class/net and /proc/net/route.

use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetState {
    /// An interface is up with an IPv4 address.
    On,
    /// An interface is up but has no IPv4 address yet.
    Idle,
    /// No non-loopback interface is up.
    Off,
}

impl NetState {
    pub fn label(self) -> &'static str {
        match self {
            NetState::On => "NET ON",
            NetState::Idle => "NET IDLE",
            NetState::Off => "NET OFF",
        }
    }
}

/// Parse the output of `rigel-net status`.
pub fn parse_status(output: &str) -> NetState {
    for line in output.lines() {
        let line = line.trim();
        if line.starts_with("NET ON") {
            return NetState::On;
        }
        if line.starts_with("NET IDLE") {
            return NetState::Idle;
        }
        if line.starts_with("NET OFF") {
            return NetState::Off;
        }
    }
    NetState::Off
}

/// Read the current network state. Never changes anything.
pub fn network_state() -> NetState {
    if let Ok(output) = Command::new("rigel-net").arg("status").output() {
        let text = String::from_utf8_lossy(&output.stdout);
        if !text.trim().is_empty() {
            return parse_status(&text);
        }
    }
    sysfs_state(Path::new("/sys/class/net"), Path::new("/proc/net/route"))
}

fn sysfs_state(sys_net: &Path, route_table: &Path) -> NetState {
    let routes = fs::read_to_string(route_table).unwrap_or_default();
    let mut any_up = false;
    let Ok(entries) = fs::read_dir(sys_net) else {
        return NetState::Off;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "lo" {
            continue;
        }
        let operstate = fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
        if operstate.trim() != "up" {
            continue;
        }
        any_up = true;
        let has_default_route = routes.lines().skip(1).any(|line| {
            let mut fields = line.split_whitespace();
            let iface = fields.next().unwrap_or("");
            let destination = fields.next().unwrap_or("");
            iface == name && destination == "00000000"
        });
        if has_default_route {
            return NetState::On;
        }
    }
    if any_up {
        NetState::Idle
    } else {
        NetState::Off
    }
}

pub fn network_is_off() -> bool {
    network_state() == NetState::Off
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rigel_net_status_lines() {
        assert_eq!(
            parse_status("NET ON: eth0 is up, IPv4 10.0.2.15 (DHCP via dhcpcd)\n"),
            NetState::On
        );
        assert_eq!(
            parse_status("NET IDLE: eth0 is up, no IPv4 address\n"),
            NetState::Idle
        );
        assert_eq!(
            parse_status("NET OFF: eth0 is down (no DHCP client, no traffic)\n"),
            NetState::Off
        );
        assert_eq!(parse_status("NET OFF: no network interface found\n"), NetState::Off);
        assert_eq!(parse_status(""), NetState::Off);
        assert_eq!(parse_status("something unexpected"), NetState::Off);
        assert_eq!(NetState::On.label(), "NET ON");
        assert_eq!(NetState::Off.label(), "NET OFF");
    }

    #[test]
    fn sysfs_fallback_reads_operstate_and_default_route() {
        let base = std::env::temp_dir().join(format!("rigel-browser-net-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let sys_net = base.join("net");
        fs::create_dir_all(sys_net.join("lo")).unwrap();
        fs::create_dir_all(sys_net.join("eth0")).unwrap();
        fs::write(sys_net.join("lo/operstate"), "unknown\n").unwrap();
        fs::write(sys_net.join("eth0/operstate"), "down\n").unwrap();
        let routes = base.join("route");
        fs::write(&routes, "Iface\tDestination\tGateway\n").unwrap();
        assert_eq!(sysfs_state(&sys_net, &routes), NetState::Off);

        fs::write(sys_net.join("eth0/operstate"), "up\n").unwrap();
        assert_eq!(sysfs_state(&sys_net, &routes), NetState::Idle);

        fs::write(
            &routes,
            "Iface\tDestination\tGateway\neth0\t00000000\t010011AC\t0\t0\t0\t00000000\t0\t0\t0\n",
        )
        .unwrap();
        assert_eq!(sysfs_state(&sys_net, &routes), NetState::On);

        let _ = fs::remove_dir_all(&base);
    }
}
