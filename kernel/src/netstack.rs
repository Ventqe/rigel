//! Kernel network stack with privacy defaults.
//!
//! Networking is OFF after every boot. The NIC is initialized at boot (link,
//! rings, random MAC) but nothing is transmitted until `net on` and then only
//! when the person runs a network command. There are no timers, no automatic
//! DHCP/DNS/ARP, no telemetry and no packet or payload logging to disk or the
//! serial log. The shell command handlers print results; nothing here writes
//! to the persistent disk except an explicit `http ... save <file>` call,
//! which writes an in-memory file that is only stored on disk by `sync`.
//!
//! All traffic uses static configuration (defaults are the QEMU user-net
//! values) and polling through the e1000 driver.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use kernel::net::{
    self, ArpCache, Ipv4, Mac, TcpConn, TcpEvent, ARP_CACHE_SIZE, ARP_REPLY, ARP_REQUEST,
    ARP_TTL_TICKS, BROADCAST_MAC, DnsError, ETHERTYPE_ARP, ETHERTYPE_IPV4, ICMP_ECHO_REPLY,
    ICMP_ECHO_REQUEST, IPPROTO_ICMP, IPPROTO_TCP, IPPROTO_UDP, TCP_ACK, TCP_PSH, TCP_SYN, ZERO_MAC,
};

use crate::e1000;
use crate::interrupts;
use crate::kfs;
use crate::rng;
use crate::sync::SpinLock;

/// Maximum HTTP response body kept in memory for `http` (bytes).
pub const HTTP_CAP: usize = 4096;
/// Maximum UDP test payload (bytes).
const UDP_MAX_TEXT: usize = 512;
const MSS: usize = 1400;
const ARP_TIMEOUT_TICKS: u64 = 150;
const DNS_TIMEOUT_TICKS: u64 = 150;
const UDP_TIMEOUT_TICKS: u64 = 150;
const TCP_CONNECT_TICKS: u64 = 300;
const TCP_RESPONSE_TICKS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastResolve {
    InvalidName,
    NoAnswer,
    NotFound,
    ServerError,
    InvalidReply,
    Timeout,
    ArpTimeout,
}

impl LastResolve {
    fn as_str(self) -> &'static str {
        match self {
            LastResolve::InvalidName => "invalid name",
            LastResolve::NoAnswer => "no A record",
            LastResolve::NotFound => "name does not exist",
            LastResolve::ServerError => "server returned an error",
            LastResolve::InvalidReply => "invalid reply",
            LastResolve::Timeout => "query timed out",
            LastResolve::ArpTimeout => "ARP request for DNS server timed out",
        }
    }
}

struct Pending {
    icmp_waiting: bool,
    icmp_ident: u16,
    icmp_seq: u16,
    icmp_reply: bool,
    icmp_started: u64,
    icmp_rtt: u64,
    icmp_ttl: u8,
    udp_waiting: bool,
    udp_local_port: u16,
    udp_remote_ip: Ipv4,
    udp_remote_port: u16,
    udp_reply: Vec<u8>,
    udp_got: bool,
    tcp_conn: Option<TcpConn>,
    tcp_established: bool,
    tcp_fin: bool,
    tcp_reset: bool,
    tcp_rx: Vec<u8>,
    tcp_truncated: bool,
}

impl Pending {
    const fn new() -> Self {
        Self {
            icmp_waiting: false,
            icmp_ident: 0,
            icmp_seq: 0,
            icmp_reply: false,
            icmp_started: 0,
            icmp_rtt: 0,
            icmp_ttl: 0,
            udp_waiting: false,
            udp_local_port: 0,
            udp_remote_ip: [0; 4],
            udp_remote_port: 0,
            udp_reply: Vec::new(),
            udp_got: false,
            tcp_conn: None,
            tcp_established: false,
            tcp_fin: false,
            tcp_reset: false,
            tcp_rx: Vec::new(),
            tcp_truncated: false,
        }
    }
}

struct Stack {
    present: bool,
    enabled: bool,
    ip: Ipv4,
    prefix: u8,
    gateway: Ipv4,
    dns: Ipv4,
    dns_port: u16,
    mac: Mac,
    tx_packets: u64,
    rx_packets: u64,
    dropped: u64,
    arp: ArpCache,
    ip_id: u16,
    next_port: u16,
    pending: Pending,
}

impl Stack {
    const fn new() -> Self {
        Self {
            present: false,
            enabled: false,
            ip: [10, 0, 2, 15],
            prefix: 24,
            gateway: [10, 0, 2, 2],
            dns: [10, 0, 2, 3],
            dns_port: 53,
            mac: [0; 6],
            tx_packets: 0,
            rx_packets: 0,
            dropped: 0,
            arp: ArpCache::new(),
            ip_id: 0,
            next_port: 49152,
            pending: Pending::new(),
        }
    }

    fn clear_pending(&mut self) {
        self.pending = Pending::new();
    }

    fn next_local_port(&mut self) -> u16 {
        let port = self.next_port;
        self.next_port = if self.next_port >= 65000 {
            49152
        } else {
            self.next_port + 1
        };
        port
    }
}

static NET: SpinLock<Stack> = SpinLock::new(Stack::new());

fn random_u16() -> u16 {
    let bytes = rng::random_bytes::<2>();
    u16::from_le_bytes(bytes)
}

fn random_u32() -> u32 {
    let bytes = rng::random_bytes::<4>();
    u32::from_le_bytes(bytes)
}

// ---------------------------------------------------------------------------
// Initialization and status
// ---------------------------------------------------------------------------

/// Initializes the e1000 NIC if present. Never transmits. Returns true when a
/// network device was found. Networking stays off.
pub fn init() -> bool {
    match e1000::init() {
        Ok(()) => {
            let mut stack = NET.lock();
            stack.present = true;
            stack.enabled = false;
            stack.mac = e1000::mac();
            true
        }
        Err(_) => {
            let mut stack = NET.lock();
            stack.present = false;
            stack.enabled = false;
            false
        }
    }
}

/// Boot status line for the network device.
pub fn boot_line() -> String {
    let stack = NET.lock();
    if !stack.present {
        return String::from("Network: no network device found; networking stays off");
    }
    let (bus, slot, function) = e1000::pci_location();
    format!(
        "Network: Intel e1000 (82540EM) at PCI {:02x}:{:02x}.{}, {}, MAC {}, networking off",
        bus,
        slot,
        function,
        if e1000::using_mmio() { "MMIO" } else { "I/O" },
        net::format_mac(stack.mac)
    )
}

fn dns_text(stack: &Stack) -> String {
    if stack.dns_port == net::DNS_PORT {
        net::format_ipv4(stack.dns)
    } else {
        format!("{}:{}", net::format_ipv4(stack.dns), stack.dns_port)
    }
}

/// Compact network facts for the Status window and `status` command.
pub fn info() -> (bool, bool, String, u8, String, String) {
    let stack = NET.lock();
    (
        stack.enabled,
        stack.present,
        net::format_ipv4(stack.ip),
        stack.prefix,
        net::format_ipv4(stack.gateway),
        dns_text(&stack),
    )
}

/// Full `net` / `net status` report.
pub fn status_text() -> String {
    let stack = NET.lock();
    let mut lines = Vec::new();
    lines.push(format!(
        "Network: {}",
        if stack.enabled { "on" } else { "off" }
    ));
    if stack.present {
        let (bus, slot, function) = e1000::pci_location();
        lines.push(format!(
            "Device: Intel e1000 (82540EM), PCI {:02x}:{:02x}.{}, {}",
            bus,
            slot,
            function,
            if e1000::using_mmio() { "MMIO" } else { "I/O" }
        ));
        lines.push(format!(
            "MAC: {} (random, locally administered)",
            net::format_mac(stack.mac)
        ));
    } else {
        lines.push(String::from("Device: no network device was found"));
        lines.push(String::from("MAC: none"));
    }
    lines.push(format!(
        "IP: {}/{}",
        net::format_ipv4(stack.ip),
        stack.prefix
    ));
    lines.push(format!("Gateway: {}", net::format_ipv4(stack.gateway)));
    lines.push(format!("DNS: {}", dns_text(&stack)));
    lines.push(format!(
        "Link: {}",
        if stack.present && e1000::link_up() {
            "up"
        } else {
            "down"
        }
    ));
    lines.push(format!(
        "Packets: sent {}, received {}, dropped {}",
        stack.tx_packets, stack.rx_packets, stack.dropped
    ));
    lines.join("\n")
}

/// Turns networking on. Sends no packet. Returns the reply line.
pub fn enable() -> Result<String, &'static str> {
    let mut stack = NET.lock();
    if !stack.present {
        return Err("no network device was found");
    }
    if stack.enabled {
        return Ok(String::from("Networking is already on."));
    }
    stack.enabled = true;
    stack.clear_pending();
    // Discard any stale frames that arrived while networking was off.
    e1000::drain_rx();
    Ok(String::from("Networking on."))
}

/// Turns networking off, stops all traffic and clears pending state. Sends
/// nothing.
pub fn disable() -> String {
    let mut stack = NET.lock();
    stack.enabled = false;
    stack.clear_pending();
    stack.arp.clear();
    e1000::drain_rx();
    String::from("Networking off. Pending state cleared.")
}

fn format_dns_config(ip: Ipv4, port: u16) -> String {
    if port == net::DNS_PORT {
        net::format_ipv4(ip)
    } else {
        format!("{}:{}", net::format_ipv4(ip), port)
    }
}

/// Applies static network configuration. Sends no packet.
pub fn configure(
    ip_text: &str,
    prefix_text: &str,
    gateway_text: &str,
    dns_text: &str,
) -> Result<String, &'static str> {
    if ip_text.is_empty() || prefix_text.is_empty() || gateway_text.is_empty() || dns_text.is_empty()
    {
        return Err("usage: net config <ip> <prefix> <gateway> <dns>");
    }
    let ip = net::parse_ipv4(ip_text).ok_or("invalid IPv4 address")?;
    if ip == [0; 4] || ip == [255; 4] {
        return Err("invalid IPv4 address");
    }
    if prefix_text.is_empty() || prefix_text.len() > 2 || !prefix_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid prefix (0-32)");
    }
    let prefix: u8 = prefix_text.parse().map_err(|_| "invalid prefix (0-32)")?;
    if prefix > 32 {
        return Err("invalid prefix (0-32)");
    }
    let gateway = net::parse_ipv4(gateway_text).ok_or("invalid gateway")?;
    if gateway == [0; 4] || gateway == [255; 4] {
        return Err("invalid gateway");
    }
    let (dns_ip_text, dns_port) = match dns_text.split_once(':') {
        Some((address, port_text)) => {
            let port: u16 = port_text.parse().map_err(|_| "invalid DNS server")?;
            if port == 0 || port_text.is_empty() || !port_text.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid DNS server");
            }
            (address, port)
        }
        None => (dns_text, net::DNS_PORT),
    };
    let dns = net::parse_ipv4(dns_ip_text).ok_or("invalid DNS server")?;
    if dns == [0; 4] || dns == [255; 4] {
        return Err("invalid DNS server");
    }
    let mut stack = NET.lock();
    stack.ip = ip;
    stack.prefix = prefix;
    stack.gateway = gateway;
    stack.dns = dns;
    stack.dns_port = dns_port;
    stack.arp.clear();
    stack.clear_pending();
    Ok(format!(
        "Network config set: IP {}/{}, gateway {}, DNS {}",
        net::format_ipv4(ip),
        prefix,
        net::format_ipv4(gateway),
        format_dns_config(dns, dns_port)
    ))
}

// ---------------------------------------------------------------------------
// Low-level transmit helpers (caller holds the NET lock or is single-threaded)
// ---------------------------------------------------------------------------

fn send_ethernet_locked(stack: &mut Stack, dst: Mac, ethertype: u16, payload: &[u8]) -> bool {
    if !stack.present || !stack.enabled {
        return false;
    }
    let mut frame = [0u8; 1518];
    let Some(len) = net::build_ethernet(dst, stack.mac, ethertype, payload, &mut frame) else {
        stack.dropped += 1;
        return false;
    };
    match e1000::send(&frame[..len]) {
        Ok(()) => {
            stack.tx_packets += 1;
            true
        }
        Err(_) => {
            stack.dropped += 1;
            false
        }
    }
}

fn send_ipv4_locked(
    stack: &mut Stack,
    dst_mac: Mac,
    dst_ip: Ipv4,
    protocol: u8,
    payload: &[u8],
) -> bool {
    if payload.len() > MSS {
        return false;
    }
    stack.ip_id = stack.ip_id.wrapping_add(1);
    let mut packet = [0u8; MSS + 20];
    let Some(len) = net::build_ipv4(
        stack.ip,
        dst_ip,
        protocol,
        stack.ip_id,
        64,
        payload,
        &mut packet,
    ) else {
        stack.dropped += 1;
        return false;
    };
    send_ethernet_locked(stack, dst_mac, ETHERTYPE_IPV4, &packet[..len])
}

fn next_hop(stack: &Stack, dst: Ipv4) -> Ipv4 {
    let mask: u32 = if stack.prefix == 0 {
        0
    } else {
        !0u32 << (32 - stack.prefix)
    };
    let dst = u32::from_be_bytes(dst);
    let own = u32::from_be_bytes(stack.ip);
    if dst & mask == own & mask {
        dst_to_ipv4(dst)
    } else {
        stack.gateway
    }
}

fn dst_to_ipv4(value: u32) -> Ipv4 {
    value.to_be_bytes()
}

fn send_arp_request_locked(stack: &mut Stack, target_ip: Ipv4) {
    let mut arp = [0u8; 28];
    let Some(len) = net::build_arp(
        ARP_REQUEST,
        stack.mac,
        stack.ip,
        ZERO_MAC,
        target_ip,
        &mut arp,
    ) else {
        return;
    };
    send_ethernet_locked(stack, BROADCAST_MAC, ETHERTYPE_ARP, &arp[..len]);
}

/// Sends the first ARP request for `ip` and waits up to `timeout_ticks` for a
/// reply. Polls the NIC and answers other incoming frames while waiting.
fn resolve(ip: Ipv4, timeout_ticks: u64) -> Option<Mac> {
    {
        let mut stack = NET.lock();
        if !stack.present || !stack.enabled {
            return None;
        }
        let now = interrupts::ticks();
        if let Some(mac) = stack.arp.lookup(ip, now, ARP_TTL_TICKS) {
            return Some(mac);
        }
        send_arp_request_locked(&mut stack, ip);
    }
    let start = interrupts::ticks();
    while interrupts::ticks().wrapping_sub(start) < timeout_ticks {
        poll_once();
        {
            let stack = NET.lock();
            if let Some(mac) = stack.arp.lookup(ip, interrupts::ticks(), ARP_TTL_TICKS) {
                return Some(mac);
            }
        }
        interrupts::wait_ticks(1);
    }
    None
}

// ---------------------------------------------------------------------------
// Receive path
// ---------------------------------------------------------------------------

fn append_tcp_data(stack: &mut Stack, payload: &[u8], offset: usize, len: usize) {
    let Some(bytes) = payload.get(offset..offset.saturating_add(len)) else {
        return;
    };
    let room = HTTP_CAP.saturating_sub(stack.pending.tcp_rx.len());
    let take = bytes.len().min(room);
    if take > 0 {
        stack.pending.tcp_rx.extend_from_slice(&bytes[..take]);
    }
    if take < bytes.len() {
        stack.pending.tcp_truncated = true;
    }
}

/// Processes one Ethernet frame. Returns true if it was accepted/handled.
fn process_frame_locked(stack: &mut Stack, frame: &[u8]) -> bool {
    let Some(eth) = net::parse_ethernet(frame) else {
        return false;
    };
    if eth.dst != stack.mac && eth.dst != BROADCAST_MAC {
        return false;
    }
    let now = interrupts::ticks();
    match eth.ethertype {
        ETHERTYPE_ARP => {
            let Some(arp) = net::parse_arp(eth.payload) else {
                return false;
            };
            if arp.sender_ip != [0; 4] && arp.sender_mac != ZERO_MAC {
                stack.arp.insert(arp.sender_ip, arp.sender_mac, now);
            }
            if arp.opcode == ARP_REQUEST && arp.target_ip == stack.ip {
                let mut reply = [0u8; 28];
                let Some(len) = net::build_arp(
                    ARP_REPLY,
                    stack.mac,
                    stack.ip,
                    arp.sender_mac,
                    arp.sender_ip,
                    &mut reply,
                ) else {
                    return true;
                };
                send_ethernet_locked(stack, arp.sender_mac, ETHERTYPE_ARP, &reply[..len]);
            }
            true
        }
        ETHERTYPE_IPV4 => {
            let Some(ip) = net::parse_ipv4_packet(eth.payload) else {
                return false;
            };
            if ip.dst != stack.ip {
                return false;
            }
            if ip.src != [0; 4] && eth.src != ZERO_MAC {
                stack.arp.insert(ip.src, eth.src, now);
            }
            match ip.protocol {
                IPPROTO_ICMP => {
                    let Some(echo) = net::parse_icmp_echo(ip.payload) else {
                        return false;
                    };
                    if echo.kind == ICMP_ECHO_REQUEST {
                        let mut reply = [0u8; MSS];
                        if let Some(len) = net::icmp_echo_reply(ip.payload, &mut reply) {
                            send_ipv4_locked(stack, eth.src, ip.src, IPPROTO_ICMP, &reply[..len]);
                        }
                        return true;
                    }
                    if echo.kind == ICMP_ECHO_REPLY
                        && stack.pending.icmp_waiting
                        && !stack.pending.icmp_reply
                        && echo.identifier == stack.pending.icmp_ident
                        && echo.sequence == stack.pending.icmp_seq
                    {
                        stack.pending.icmp_reply = true;
                        stack.pending.icmp_rtt = now.wrapping_sub(stack.pending.icmp_started);
                        stack.pending.icmp_ttl = ip.ttl;
                    }
                    true
                }
                IPPROTO_UDP => {
                    let Some(udp) = net::parse_udp(ip.src, ip.dst, ip.payload) else {
                        return false;
                    };
                    if stack.pending.udp_waiting
                        && udp.dst_port == stack.pending.udp_local_port
                        && udp.src_ip == stack.pending.udp_remote_ip
                        && udp.src_port == stack.pending.udp_remote_port
                    {
                        stack.pending.udp_reply.clear();
                        let take = udp.payload.len().min(1500);
                        stack.pending.udp_reply.extend_from_slice(&udp.payload[..take]);
                        stack.pending.udp_got = true;
                    }
                    true
                }
                IPPROTO_TCP => {
                    let Some(seg) = net::parse_tcp(ip.src, ip.dst, ip.payload) else {
                        return false;
                    };
                    let Some(mut conn) = stack.pending.tcp_conn else {
                        return true;
                    };
                    let event = conn.on_segment(&seg);
                    let mut send_ack = false;
                    match event {
                        TcpEvent::Established => {
                            stack.pending.tcp_established = true;
                            send_ack = true;
                        }
                        TcpEvent::Data { offset, len } => {
                            append_tcp_data(stack, seg.payload, offset, len);
                            send_ack = true;
                        }
                        TcpEvent::Fin { offset, len } => {
                            append_tcp_data(stack, seg.payload, offset, len);
                            stack.pending.tcp_fin = true;
                            send_ack = true;
                        }
                        TcpEvent::Reset => {
                            stack.pending.tcp_reset = true;
                        }
                        TcpEvent::Ignore => {}
                    }
                    stack.pending.tcp_conn = Some(conn);
                    if send_ack {
                        let mut reply = [0u8; 20];
                        if let Some(len) = net::build_tcp(
                            conn.local_ip,
                            conn.remote_ip,
                            conn.local_port,
                            conn.remote_port,
                            conn.snd_nxt,
                            conn.rcv_nxt,
                            TCP_ACK,
                            8192,
                            &[],
                            &mut reply,
                        ) {
                            let mac = stack
                                .arp
                                .lookup(conn.remote_ip, now, ARP_TTL_TICKS)
                                .unwrap_or(eth.src);
                            send_ipv4_locked(stack, mac, conn.remote_ip, IPPROTO_TCP, &reply[..len]);
                        }
                    }
                    true
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Polls the NIC and processes waiting frames. Does nothing while networking
/// is off. Returns true if at least one frame was taken from the NIC.
pub fn poll_once() -> bool {
    let mut stack = NET.lock();
    if !stack.present || !stack.enabled {
        return false;
    }
    let mut frame = [0u8; 2048];
    let mut any = false;
    for _ in 0..16 {
        let Some(len) = e1000::poll(&mut frame) else {
            break;
        };
        any = true;
        stack.rx_packets += 1;
        if !process_frame_locked(&mut stack, &frame[..len]) {
            stack.dropped += 1;
        }
    }
    any
}

// ---------------------------------------------------------------------------
// ping
// ---------------------------------------------------------------------------

/// Sends 4 ICMP echo requests and returns the formatted report.
pub fn ping(ip_text: &str) -> String {
    let Some(target) = net::parse_ipv4(ip_text) else {
        return String::from("ping: usage: ping <ip>");
    };
    {
        let stack = NET.lock();
        if !stack.present {
            return String::from("ping: no network device was found");
        }
        if !stack.enabled {
            return String::from("ping: networking is off; run 'net on' first");
        }
        if target == [0; 4] || target == [255; 4] {
            return String::from("ping: usage: ping <ip>");
        }
    }
    let hop = {
        let stack = NET.lock();
        next_hop(&stack, target)
    };
    let Some(mac) = resolve(hop, ARP_TIMEOUT_TICKS) else {
        return format!(
            "ping: ARP request for {} timed out",
            net::format_ipv4(hop)
        );
    };

    let mut ident = random_u16();
    if ident == 0 {
        ident = 1;
    }
    let payload = [0x61u8; 32];
    let mut lines: Vec<String> = Vec::new();
    let mut received = 0u32;

    for sequence in 1..=4u16 {
        let mut icmp = [0u8; 64];
        let Some(icmp_len) = net::build_icmp_echo(
            ICMP_ECHO_REQUEST,
            ident,
            sequence,
            &payload,
            &mut icmp,
        ) else {
            lines.push(format!("Request timed out (seq={}).", sequence));
            continue;
        };
        {
            let mut stack = NET.lock();
            if !stack.enabled {
                return String::from("ping: networking is off; run 'net on' first");
            }
            stack.pending.icmp_waiting = true;
            stack.pending.icmp_ident = ident;
            stack.pending.icmp_seq = sequence;
            stack.pending.icmp_reply = false;
            stack.pending.icmp_started = interrupts::ticks();
            stack.pending.icmp_rtt = 0;
            stack.pending.icmp_ttl = 0;
            send_ipv4_locked(&mut stack, mac, target, IPPROTO_ICMP, &icmp[..icmp_len]);
        }
        let start = interrupts::ticks();
        let mut answered: Option<(u64, u8)> = None;
        while interrupts::ticks().wrapping_sub(start) < 60 {
            poll_once();
            {
                let stack = NET.lock();
                if stack.pending.icmp_reply {
                    answered = Some((stack.pending.icmp_rtt, stack.pending.icmp_ttl));
                }
            }
            if answered.is_some() {
                break;
            }
            interrupts::wait_ticks(1);
        }
        {
            let mut stack = NET.lock();
            stack.pending.icmp_waiting = false;
        }
        match answered {
            Some((rtt_ticks, ttl)) => {
                received += 1;
                let millis = rtt_ticks.saturating_mul(10);
                lines.push(format!(
                    "Reply from {}: bytes=32 time={} ms TTL={} seq={}",
                    net::format_ipv4(target),
                    millis,
                    ttl,
                    sequence
                ));
            }
            None => lines.push(format!("Request timed out (seq={}).", sequence)),
        }
        interrupts::wait_ticks(5);
    }

    let loss = (4 - received) * 100 / 4;
    lines.push(format!(
        "Ping statistics: 4 sent, {} received, {}% loss",
        received, loss
    ));
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// ARP table
// ---------------------------------------------------------------------------

pub fn arp_table() -> String {
    let mut stack = NET.lock();
    let now = interrupts::ticks();
    stack.arp.expire(now, ARP_TTL_TICKS);
    if stack.arp.is_empty() {
        return String::from("ARP table is empty.");
    }
    let mut lines = Vec::new();
    lines.push(format!("ARP table ({} entries):", stack.arp.len()));
    for index in 0..ARP_CACHE_SIZE {
        if let Some((ip, mac, _)) = stack.arp.entry(index) {
            lines.push(format!(
                "  {:<16} {}",
                net::format_ipv4(ip),
                net::format_mac(mac)
            ));
        }
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// DNS client
// ---------------------------------------------------------------------------

/// Resolves `name` through the configured DNS server (A record). Uses one UDP
/// query and waits for the reply while polling the NIC.
fn resolve_name(name: &str) -> Result<Ipv4, LastResolve> {
    if !net::valid_dns_name(name) {
        return Err(LastResolve::InvalidName);
    }
    let (dns_ip, dns_port, local_port, hop) = {
        let mut stack = NET.lock();
        if !stack.present || !stack.enabled {
            return Err(LastResolve::Timeout);
        }
        let hop = next_hop(&stack, stack.dns);
        let port = stack.next_local_port();
        (stack.dns, stack.dns_port, port, hop)
    };
    let Some(mac) = resolve(hop, ARP_TIMEOUT_TICKS) else {
        return Err(LastResolve::ArpTimeout);
    };
    let transaction = random_u16();
    let mut query = [0u8; 512];
    let Some(query_len) = net::build_dns_query(transaction, name, &mut query) else {
        return Err(LastResolve::InvalidName);
    };
    {
        let mut stack = NET.lock();
        if !stack.enabled {
            return Err(LastResolve::Timeout);
        }
        let mut udp = [0u8; 600];
        let Some(udp_len) = net::build_udp(
            stack.ip,
            dns_ip,
            local_port,
            dns_port,
            &query[..query_len],
            &mut udp,
        ) else {
            return Err(LastResolve::Timeout);
        };
        stack.pending.udp_waiting = true;
        stack.pending.udp_local_port = local_port;
        stack.pending.udp_remote_ip = dns_ip;
        stack.pending.udp_remote_port = dns_port;
        stack.pending.udp_reply.clear();
        stack.pending.udp_got = false;
        send_ipv4_locked(&mut stack, mac, dns_ip, IPPROTO_UDP, &udp[..udp_len]);
    }
    let start = interrupts::ticks();
    let mut result = Err(LastResolve::Timeout);
    while interrupts::ticks().wrapping_sub(start) < DNS_TIMEOUT_TICKS {
        poll_once();
        let reply = {
            let mut stack = NET.lock();
            if stack.pending.udp_got {
                stack.pending.udp_got = false;
                let payload = stack.pending.udp_reply.clone();
                stack.pending.udp_waiting = false;
                Some(payload)
            } else {
                None
            }
        };
        if let Some(reply) = reply {
            result = match net::parse_dns_response(&reply, transaction, name) {
                Ok(ip) => Ok(ip),
                Err(DnsError::NoAnswer) => Err(LastResolve::NoAnswer),
                Err(DnsError::Rcode(3)) => Err(LastResolve::NotFound),
                Err(DnsError::Rcode(_)) => Err(LastResolve::ServerError),
                Err(_) => Err(LastResolve::InvalidReply),
            };
            break;
        }
        interrupts::wait_ticks(1);
    }
    {
        let mut stack = NET.lock();
        stack.pending.udp_waiting = false;
    }
    result
}

/// `dns <name>` command.
pub fn dns_command(name: &str) -> String {
    if name.is_empty() {
        return String::from("dns: usage: dns <name>");
    }
    {
        let stack = NET.lock();
        if !stack.present {
            return String::from("dns: no network device was found");
        }
        if !stack.enabled {
            return String::from("dns: networking is off; run 'net on' first");
        }
    }
    match resolve_name(name) {
        Ok(ip) => format!("DNS {} -> {}", name, net::format_ipv4(ip)),
        Err(LastResolve::NoAnswer) => format!("dns: no A record for {}", name),
        Err(error) => format!("dns: {}", error.as_str()),
    }
}

// ---------------------------------------------------------------------------
// UDP test command
// ---------------------------------------------------------------------------

fn printable_text(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &byte in bytes {
        match byte {
            b'\n' => out.push('\n'),
            b'\r' => {}
            0x20..=0x7e => out.push(byte as char),
            _ => out.push('.'),
        }
    }
    out
}

fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = text.parse().ok()?;
    if port == 0 {
        None
    } else {
        Some(port)
    }
}

/// `udp <ip> <port> <text>`: sends one UDP datagram and prints the reply.
pub fn udp_command(ip_text: &str, port_text: &str, text: &str) -> String {
    {
        let stack = NET.lock();
        if !stack.present {
            return String::from("udp: no network device was found");
        }
        if !stack.enabled {
            return String::from("udp: networking is off; run 'net on' first");
        }
    }
    let Some(target) = net::parse_ipv4(ip_text) else {
        return String::from("udp: usage: udp <ip> <port> <text>");
    };
    let Some(port) = parse_port(port_text) else {
        return String::from("udp: usage: udp <ip> <port> <text>");
    };
    if text.is_empty() || target == [0; 4] || target == [255; 4] {
        return String::from("udp: usage: udp <ip> <port> <text>");
    }
    let payload = &text.as_bytes()[..text.len().min(UDP_MAX_TEXT)];
    let (hop, local_port) = {
        let mut stack = NET.lock();
        let hop = next_hop(&stack, target);
        (hop, stack.next_local_port())
    };
    let Some(mac) = resolve(hop, ARP_TIMEOUT_TICKS) else {
        return format!("udp: ARP request for {} timed out", net::format_ipv4(hop));
    };
    {
        let mut stack = NET.lock();
        if !stack.enabled {
            return String::from("udp: networking is off; run 'net on' first");
        }
        let mut udp = [0u8; 8 + UDP_MAX_TEXT];
        let Some(udp_len) =
            net::build_udp(stack.ip, target, local_port, port, payload, &mut udp)
        else {
            return String::from("udp: datagram is too large");
        };
        stack.pending.udp_waiting = true;
        stack.pending.udp_local_port = local_port;
        stack.pending.udp_remote_ip = target;
        stack.pending.udp_remote_port = port;
        stack.pending.udp_reply.clear();
        stack.pending.udp_got = false;
        send_ipv4_locked(&mut stack, mac, target, IPPROTO_UDP, &udp[..udp_len]);
    }
    let start = interrupts::ticks();
    let mut reply: Option<Vec<u8>> = None;
    while interrupts::ticks().wrapping_sub(start) < UDP_TIMEOUT_TICKS {
        poll_once();
        {
            let mut stack = NET.lock();
            if stack.pending.udp_got {
                stack.pending.udp_got = false;
                stack.pending.udp_waiting = false;
                reply = Some(stack.pending.udp_reply.clone());
                break;
            }
        }
        interrupts::wait_ticks(1);
    }
    {
        let mut stack = NET.lock();
        stack.pending.udp_waiting = false;
    }
    match reply {
        Some(bytes) => format!(
            "UDP reply from {}:{}: {}",
            net::format_ipv4(target),
            port,
            printable_text(&bytes)
        ),
        None => String::from("udp: no reply (timed out)"),
    }
}

// ---------------------------------------------------------------------------
// HTTP over a minimal TCP client
// ---------------------------------------------------------------------------

fn tcp_exchange(
    host: &str,
    target_ip: Ipv4,
    port: u16,
    path: &str,
    hop_mac: Mac,
) -> Result<Vec<u8>, &'static str> {
    let (local_ip, local_port, iss) = {
        let mut stack = NET.lock();
        if !stack.enabled {
            return Err("http: networking is off; run 'net on' first");
        }
        let port_local = stack.next_local_port();
        (stack.ip, port_local, random_u32())
    };
    let mut conn = TcpConn::new_client(local_ip, local_port, target_ip, port, iss);
    {
        let mut stack = NET.lock();
        if !stack.enabled {
            return Err("http: networking is off; run 'net on' first");
        }
        stack.pending.tcp_conn = Some(conn);
        stack.pending.tcp_established = false;
        stack.pending.tcp_fin = false;
        stack.pending.tcp_reset = false;
        stack.pending.tcp_rx.clear();
        stack.pending.tcp_truncated = false;
    }
    // Send SYN, retrying every 50 ticks until established or 3 attempts.
    let syn_buf = {
        let mut bytes = [0u8; 20];
        let Some(len) = net::build_tcp(
            conn.local_ip,
            conn.remote_ip,
            conn.local_port,
            conn.remote_port,
            conn.syn_seq(),
            0,
            TCP_SYN,
            8192,
            &[],
            &mut bytes,
        ) else {
            return Err("http: could not build the connection request");
        };
        (bytes, len)
    };
    let connect_start = interrupts::ticks();
    let mut next_syn = 0u64;
    let mut attempts = 0u32;
    let established = loop {
        let elapsed = interrupts::ticks().wrapping_sub(connect_start);
        if elapsed >= TCP_CONNECT_TICKS {
            break false;
        }
        if elapsed >= next_syn && attempts < 3 {
            let mut stack = NET.lock();
            if !stack.enabled {
                return Err("http: networking is off; run 'net on' first");
            }
            send_ipv4_locked(
                &mut stack,
                hop_mac,
                target_ip,
                IPPROTO_TCP,
                &syn_buf.0[..syn_buf.1],
            );
            drop(stack);
            attempts += 1;
            next_syn = elapsed + 50;
        }
        poll_once();
        {
            let stack = NET.lock();
            if stack.pending.tcp_reset {
                break false;
            }
            if stack.pending.tcp_established {
                break true;
            }
        }
        interrupts::wait_ticks(1);
    };
    if !established {
        let reset = NET.lock().pending.tcp_reset;
        let mut stack = NET.lock();
        stack.pending.tcp_conn = None;
        drop(stack);
        return Err(if reset {
            "http: connection refused"
        } else {
            "http: connection timed out"
        });
    }
    conn = match NET.lock().pending.tcp_conn {
        Some(conn) => conn,
        None => return Err("http: connection was lost"),
    };
    // Send the HTTP GET request.
    let request = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: aegis/0.11\r\nConnection: close\r\n\r\n",
        path, host
    );
    let req_bytes = request.as_bytes();
    if req_bytes.len() > MSS {
        return Err("http: request path is too long");
    }
    let mut request_segment = [0u8; MSS + 20];
    let Some(seg_len) = net::build_tcp(
        conn.local_ip,
        conn.remote_ip,
        conn.local_port,
        conn.remote_port,
        conn.snd_nxt,
        conn.rcv_nxt,
        TCP_ACK | TCP_PSH,
        8192,
        req_bytes,
        &mut request_segment,
    ) else {
        let mut stack = NET.lock();
        stack.pending.tcp_conn = None;
        return Err("http: could not build the request");
    };
    {
        let mut stack = NET.lock();
        if !stack.enabled {
            return Err("http: networking is off; run 'net on' first");
        }
        send_ipv4_locked(
            &mut stack,
            hop_mac,
            target_ip,
            IPPROTO_TCP,
            &request_segment[..seg_len],
        );
        conn.on_sent_data(req_bytes.len());
        stack.pending.tcp_conn = Some(conn);
    }
    // Wait for the response and the server's FIN (or a reset/timeout).
    let start = interrupts::ticks();
    loop {
        poll_once();
        {
            let mut stack = NET.lock();
            if stack.pending.tcp_fin {
                let bytes = core::mem::take(&mut stack.pending.tcp_rx);
                stack.pending.tcp_conn = None;
                return Ok(bytes);
            }
            if stack.pending.tcp_reset {
                let bytes = core::mem::take(&mut stack.pending.tcp_rx);
                stack.pending.tcp_conn = None;
                if bytes.is_empty() {
                    return Err("http: connection reset");
                }
                return Ok(bytes);
            }
            if !stack.enabled {
                stack.pending.tcp_conn = None;
                return Err("http: networking is off; run 'net on' first");
            }
            if interrupts::ticks().wrapping_sub(start) >= TCP_RESPONSE_TICKS {
                let bytes = core::mem::take(&mut stack.pending.tcp_rx);
                stack.pending.tcp_conn = None;
                if bytes.is_empty() {
                    return Err("http: response timed out");
                }
                return Ok(bytes);
            }
        }
        interrupts::wait_ticks(1);
    }
}

fn sanitize_http(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &byte in bytes {
        match byte {
            b'\r' => {}
            b'\n' => out.push('\n'),
            b'\t' => out.push(' '),
            0x20..=0x7e => out.push(byte as char),
            _ => out.push('.'),
        }
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

/// `http <host|ip> <port> <path> [save <file>]`.
pub fn http_command(host: &str, port_text: &str, path: &str, save: Option<&str>) -> String {
    {
        let stack = NET.lock();
        if !stack.present {
            return String::from("http: no network device was found");
        }
        if !stack.enabled {
            return String::from("http: networking is off; run 'net on' first");
        }
    }
    if host.is_empty() || path.is_empty() || !path.starts_with('/') {
        return String::from("http: usage: http <host|ip> <port> <path> [save <file>]");
    }
    let Some(port) = parse_port(port_text) else {
        return String::from("http: invalid port");
    };
    let target_ip = match net::parse_ipv4(host) {
        Some(ip) => ip,
        None => match resolve_name(host) {
            Ok(ip) => ip,
            Err(error) => {
                return format!("http: could not resolve {} ({})", host, error.as_str());
            }
        },
    };
    if target_ip == [0; 4] || target_ip == [255; 4] {
        return String::from("http: invalid address");
    }
    let hop = {
        let stack = NET.lock();
        next_hop(&stack, target_ip)
    };
    let Some(hop_mac) = resolve(hop, ARP_TIMEOUT_TICKS) else {
        return format!("http: ARP request for {} timed out", net::format_ipv4(hop));
    };
    let bytes = match tcp_exchange(host, target_ip, port, path, hop_mac) {
        Ok(bytes) => bytes,
        Err(error) => return String::from(error),
    };
    let truncated = {
        let mut stack = NET.lock();
        let flag = stack.pending.tcp_truncated;
        stack.pending.tcp_truncated = false;
        flag
    };
    let mut lines = Vec::new();
    if let Some(file) = save {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match kfs::write(file, &text) {
            Ok(()) => lines.push(format!(
                "HTTP response from {}:{} ({} bytes) saved to {} (in memory until sync).",
                host,
                port,
                bytes.len(),
                file
            )),
            Err(_) => {
                return format!("http: could not save {}", file);
            }
        }
    } else {
        lines.push(format!(
            "HTTP response from {}:{} ({} bytes):",
            host,
            port,
            bytes.len()
        ));
        lines.push(sanitize_http(&bytes));
    }
    if truncated {
        lines.push(format!(
            "HTTP response truncated at {} bytes (size cap).",
            HTTP_CAP
        ));
    }
    lines.join("\n")
}
