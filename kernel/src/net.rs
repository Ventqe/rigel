//! Pure network packet helpers shared by the kernel stack and host tests.
//!
//! Everything here is deterministic and does no I/O: checksums, header build
//! and parse for Ethernet, ARP, IPv4, ICMP echo, UDP, DNS and TCP, the ARP
//! cache, DNS message encode/decode and the TCP client state machine. The
//! kernel's `netstack.rs` adds the e1000 driver, policy and shell commands.

use alloc::format;
use alloc::string::String;

pub type Ipv4 = [u8; 4];
pub type Mac = [u8; 6];

pub const BROADCAST_MAC: Mac = [0xff; 6];
pub const ZERO_MAC: Mac = [0; 6];

// ---------------------------------------------------------------------------
// Address text helpers
// ---------------------------------------------------------------------------

/// Parses a dotted-quad IPv4 address. Rejects empty parts, signs and values
/// above 255. Leading zeros are accepted as decimal digits.
pub fn parse_ipv4(text: &str) -> Option<Ipv4> {
    let mut parts = text.split('.');
    let mut out = [0u8; 4];
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 {
            return None;
        }
        let mut value: u16 = 0;
        for byte in part.bytes() {
            if !byte.is_ascii_digit() {
                return None;
            }
            value = value * 10 + (byte - b'0') as u16;
        }
        if value > 255 {
            return None;
        }
        *slot = value as u8;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// Formats an IPv4 address as `a.b.c.d`.
pub fn format_ipv4(ip: Ipv4) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// Formats a MAC address as `aa:bb:cc:dd:ee:ff`.
pub fn format_mac(mac: Mac) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

/// Parses `aa:bb:cc:dd:ee:ff`.
pub fn parse_mac(text: &str) -> Option<Mac> {
    let mut out = [0u8; 6];
    let mut parts = text.split(':');
    for slot in &mut out {
        let part = parts.next()?;
        if part.len() != 2 {
            return None;
        }
        let mut value: u8 = 0;
        for byte in part.bytes() {
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return None,
            };
            value = value * 16 + digit;
        }
        *slot = value;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Checksums (RFC 1071)
// ---------------------------------------------------------------------------

fn add_words(mut sum: u32, data: &[u8]) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum += ((chunk[0] as u32) << 8) | chunk[1] as u32;
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += (last as u32) << 8;
    }
    sum
}

fn fold(mut sum: u32) -> u16 {
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

/// Internet checksum: one's complement of the one's complement sum of 16-bit
/// big-endian words, with a zero pad byte for odd lengths. The checksum field
/// must be zero when building; a header with a correct checksum returns 0.
pub fn checksum16(data: &[u8]) -> u16 {
    !fold(add_words(0, data))
}

fn pseudo_checksum(src: Ipv4, dst: Ipv4, protocol: u8, payload: &[u8]) -> u16 {
    let mut sum = add_words(0, &src);
    sum = add_words(sum, &dst);
    sum += protocol as u32;
    sum += payload.len() as u32;
    sum = add_words(sum, payload);
    !fold(sum)
}

// ---------------------------------------------------------------------------
// Ethernet
// ---------------------------------------------------------------------------

pub const ETH_HEADER_LEN: usize = 14;
pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EthernetFrame<'a> {
    pub dst: Mac,
    pub src: Mac,
    pub ethertype: u16,
    pub payload: &'a [u8],
}

/// Writes an Ethernet II header and payload. Does not pad short frames; the
/// e1000 driver pads to 60 bytes on transmit. Returns the bytes written.
pub fn build_ethernet(
    dst: Mac,
    src: Mac,
    ethertype: u16,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = ETH_HEADER_LEN.checked_add(payload.len())?;
    if out.len() < total {
        return None;
    }
    out[0..6].copy_from_slice(&dst);
    out[6..12].copy_from_slice(&src);
    out[12..14].copy_from_slice(&ethertype.to_be_bytes());
    out[14..total].copy_from_slice(payload);
    Some(total)
}

/// Parses an Ethernet II frame. Trailing padding below the payload is left in
/// `payload`; upper layers use their own length fields.
pub fn parse_ethernet(frame: &[u8]) -> Option<EthernetFrame<'_>> {
    if frame.len() < ETH_HEADER_LEN {
        return None;
    }
    let mut dst = [0u8; 6];
    let mut src = [0u8; 6];
    dst.copy_from_slice(&frame[0..6]);
    src.copy_from_slice(&frame[6..12]);
    let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
    Some(EthernetFrame {
        dst,
        src,
        ethertype,
        payload: &frame[ETH_HEADER_LEN..],
    })
}

// ---------------------------------------------------------------------------
// ARP
// ---------------------------------------------------------------------------

pub const ARP_LEN: usize = 28;
pub const ARP_REQUEST: u16 = 1;
pub const ARP_REPLY: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArpPacket {
    pub opcode: u16,
    pub sender_mac: Mac,
    pub sender_ip: Ipv4,
    pub target_mac: Mac,
    pub target_ip: Ipv4,
}

/// Builds an Ethernet/IPv4 ARP packet (28 bytes).
pub fn build_arp(
    opcode: u16,
    sender_mac: Mac,
    sender_ip: Ipv4,
    target_mac: Mac,
    target_ip: Ipv4,
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < ARP_LEN {
        return None;
    }
    out[0..2].copy_from_slice(&1u16.to_be_bytes()); // hardware type Ethernet
    out[2..4].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes()); // protocol IPv4
    out[4] = 6; // hardware address length
    out[5] = 4; // protocol address length
    out[6..8].copy_from_slice(&opcode.to_be_bytes());
    out[8..14].copy_from_slice(&sender_mac);
    out[14..18].copy_from_slice(&sender_ip);
    out[18..24].copy_from_slice(&target_mac);
    out[24..28].copy_from_slice(&target_ip);
    Some(ARP_LEN)
}

/// Parses an ARP payload for Ethernet/IPv4.
pub fn parse_arp(payload: &[u8]) -> Option<ArpPacket> {
    if payload.len() < ARP_LEN {
        return None;
    }
    if u16::from_be_bytes([payload[0], payload[1]]) != 1
        || u16::from_be_bytes([payload[2], payload[3]]) != ETHERTYPE_IPV4
        || payload[4] != 6
        || payload[5] != 4
    {
        return None;
    }
    let opcode = u16::from_be_bytes([payload[6], payload[7]]);
    if opcode != ARP_REQUEST && opcode != ARP_REPLY {
        return None;
    }
    let mut sender_mac = [0u8; 6];
    let mut target_mac = [0u8; 6];
    sender_mac.copy_from_slice(&payload[8..14]);
    target_mac.copy_from_slice(&payload[18..24]);
    Some(ArpPacket {
        opcode,
        sender_mac,
        sender_ip: [payload[14], payload[15], payload[16], payload[17]],
        target_mac,
        target_ip: [payload[24], payload[25], payload[26], payload[27]],
    })
}

pub const ARP_CACHE_SIZE: usize = 8;
/// ARP entries are valid for 300 seconds at the 100 Hz PIT tick rate.
pub const ARP_TTL_TICKS: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ArpEntry {
    ip: Ipv4,
    mac: Mac,
    updated: u64,
    used: bool,
}

impl ArpEntry {
    const fn empty() -> Self {
        Self {
            ip: [0; 4],
            mac: [0; 6],
            updated: 0,
            used: false,
        }
    }
}

/// Small fixed-size ARP cache with tick-based expiry.
#[derive(Debug, Clone, Copy)]
pub struct ArpCache {
    entries: [ArpEntry; ARP_CACHE_SIZE],
    len: usize,
}

impl ArpCache {
    pub const fn new() -> Self {
        Self {
            entries: [ArpEntry::empty(); ARP_CACHE_SIZE],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.entries = [ArpEntry::empty(); ARP_CACHE_SIZE];
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the entry at `index` in slot order (used by `arp`).
    pub fn entry(&self, index: usize) -> Option<(Ipv4, Mac, u64)> {
        if index >= ARP_CACHE_SIZE {
            return None;
        }
        let entry = self.entries[index];
        if entry.used {
            Some((entry.ip, entry.mac, entry.updated))
        } else {
            None
        }
    }

    /// Inserts or refreshes an entry. When full, the oldest entry is replaced.
    pub fn insert(&mut self, ip: Ipv4, mac: Mac, now: u64) {
        // Refresh an existing address.
        for index in 0..ARP_CACHE_SIZE {
            if self.entries[index].used && self.entries[index].ip == ip {
                self.entries[index].mac = mac;
                self.entries[index].updated = now;
                return;
            }
        }
        // Use a free slot.
        for index in 0..ARP_CACHE_SIZE {
            if !self.entries[index].used {
                self.entries[index] = ArpEntry {
                    ip,
                    mac,
                    updated: now,
                    used: true,
                };
                self.len += 1;
                return;
            }
        }
        // Replace the oldest entry.
        let mut oldest = 0usize;
        for index in 1..ARP_CACHE_SIZE {
            if self.entries[index].updated < self.entries[oldest].updated {
                oldest = index;
            }
        }
        self.entries[oldest] = ArpEntry {
            ip,
            mac,
            updated: now,
            used: true,
        };
    }

    /// Looks up an address. Expired entries are treated as missing.
    pub fn lookup(&self, ip: Ipv4, now: u64, ttl: u64) -> Option<Mac> {
        for entry in &self.entries {
            if entry.used && entry.ip == ip {
                if now.wrapping_sub(entry.updated) <= ttl {
                    return Some(entry.mac);
                }
                return None;
            }
        }
        None
    }

    /// Removes expired entries and returns how many were removed.
    pub fn expire(&mut self, now: u64, ttl: u64) -> usize {
        let mut removed = 0usize;
        for entry in &mut self.entries {
            if entry.used && now.wrapping_sub(entry.updated) > ttl {
                *entry = ArpEntry::empty();
                removed += 1;
            }
        }
        self.len -= removed;
        removed
    }

    /// Removes one address. Returns true if it was present.
    pub fn remove(&mut self, ip: Ipv4) -> bool {
        for entry in &mut self.entries {
            if entry.used && entry.ip == ip {
                *entry = ArpEntry::empty();
                self.len -= 1;
                return true;
            }
        }
        false
    }
}

impl Default for ArpCache {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// IPv4
// ---------------------------------------------------------------------------

pub const IPV4_HEADER_LEN: usize = 20;
pub const IPV4_MIN_MTU: usize = 68;
pub const IPPROTO_ICMP: u8 = 1;
pub const IPPROTO_TCP: u8 = 6;
pub const IPPROTO_UDP: u8 = 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Packet<'a> {
    pub src: Ipv4,
    pub dst: Ipv4,
    pub protocol: u8,
    pub ttl: u8,
    pub identification: u16,
    pub header_len: usize,
    pub total_len: usize,
    pub payload: &'a [u8],
}

/// Builds a 20-byte IPv4 header plus payload. Fragments are not used; the
/// don't-fragment flag is set. Returns the total packet length.
pub fn build_ipv4(
    src: Ipv4,
    dst: Ipv4,
    protocol: u8,
    identification: u16,
    ttl: u8,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = IPV4_HEADER_LEN.checked_add(payload.len())?;
    if total > 65535 || out.len() < total {
        return None;
    }
    out[0] = 0x45; // version 4, IHL 5
    out[1] = 0;
    out[2..4].copy_from_slice(&(total as u16).to_be_bytes());
    out[4..6].copy_from_slice(&identification.to_be_bytes());
    out[6..8].copy_from_slice(&0x4000u16.to_be_bytes()); // don't fragment
    out[8] = ttl;
    out[9] = protocol;
    out[10] = 0;
    out[11] = 0;
    out[12..16].copy_from_slice(&src);
    out[16..20].copy_from_slice(&dst);
    let checksum = checksum16(&out[..IPV4_HEADER_LEN]);
    out[10..12].copy_from_slice(&checksum.to_be_bytes());
    out[IPV4_HEADER_LEN..total].copy_from_slice(payload);
    Some(total)
}

/// Parses and validates an IPv4 packet. Rejects bad versions, bad lengths,
/// fragments and checksum errors.
pub fn parse_ipv4_packet(packet: &[u8]) -> Option<Ipv4Packet<'_>> {
    if packet.len() < IPV4_HEADER_LEN {
        return None;
    }
    let version = packet[0] >> 4;
    let ihl = (packet[0] & 0x0f) as usize;
    if version != 4 || ihl < 5 {
        return None;
    }
    let header_len = ihl * 4;
    if header_len > packet.len() {
        return None;
    }
    let total_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    if total_len < header_len || total_len > packet.len() {
        return None;
    }
    let frag = u16::from_be_bytes([packet[6], packet[7]]);
    if frag & 0x3fff != 0 {
        // More-fragments or a non-zero fragment offset: not supported.
        return None;
    }
    if checksum16(&packet[..header_len]) != 0 {
        return None;
    }
    Some(Ipv4Packet {
        src: [packet[12], packet[13], packet[14], packet[15]],
        dst: [packet[16], packet[17], packet[18], packet[19]],
        protocol: packet[9],
        ttl: packet[8],
        identification: u16::from_be_bytes([packet[4], packet[5]]),
        header_len,
        total_len,
        payload: &packet[header_len..total_len],
    })
}

// ---------------------------------------------------------------------------
// ICMP echo
// ---------------------------------------------------------------------------

pub const ICMP_ECHO_REPLY: u8 = 0;
pub const ICMP_ECHO_REQUEST: u8 = 8;
pub const ICMP_ECHO_HEADER_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcmpEcho<'a> {
    pub kind: u8,
    pub code: u8,
    pub identifier: u16,
    pub sequence: u16,
    pub data: &'a [u8],
}

/// Builds an ICMP echo request or reply message.
pub fn build_icmp_echo(
    kind: u8,
    identifier: u16,
    sequence: u16,
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = ICMP_ECHO_HEADER_LEN.checked_add(data.len())?;
    if out.len() < total {
        return None;
    }
    out[0] = kind;
    out[1] = 0;
    out[2] = 0;
    out[3] = 0;
    out[4..6].copy_from_slice(&identifier.to_be_bytes());
    out[6..8].copy_from_slice(&sequence.to_be_bytes());
    out[ICMP_ECHO_HEADER_LEN..total].copy_from_slice(data);
    let checksum = checksum16(&out[..total]);
    out[2..4].copy_from_slice(&checksum.to_be_bytes());
    Some(total)
}

/// Parses and validates an ICMP echo message.
pub fn parse_icmp_echo(payload: &[u8]) -> Option<IcmpEcho<'_>> {
    if payload.len() < ICMP_ECHO_HEADER_LEN {
        return None;
    }
    let kind = payload[0];
    if kind != ICMP_ECHO_REQUEST && kind != ICMP_ECHO_REPLY {
        return None;
    }
    if payload[1] != 0 || checksum16(payload) != 0 {
        return None;
    }
    Some(IcmpEcho {
        kind,
        code: payload[1],
        identifier: u16::from_be_bytes([payload[4], payload[5]]),
        sequence: u16::from_be_bytes([payload[6], payload[7]]),
        data: &payload[ICMP_ECHO_HEADER_LEN..],
    })
}

/// Builds the ICMP echo reply for an echo request. Returns `None` for anything
/// that is not a valid echo request.
pub fn icmp_echo_reply(request_payload: &[u8], out: &mut [u8]) -> Option<usize> {
    let request = parse_icmp_echo(request_payload)?;
    if request.kind != ICMP_ECHO_REQUEST || request.code != 0 {
        return None;
    }
    build_icmp_echo(
        ICMP_ECHO_REPLY,
        request.identifier,
        request.sequence,
        request.data,
        out,
    )
}

// ---------------------------------------------------------------------------
// UDP
// ---------------------------------------------------------------------------

pub const UDP_HEADER_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpDatagram<'a> {
    pub src_ip: Ipv4,
    pub dst_ip: Ipv4,
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: &'a [u8],
}

/// Builds a UDP datagram with a checksum over the IPv4 pseudo header.
pub fn build_udp(
    src_ip: Ipv4,
    dst_ip: Ipv4,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = UDP_HEADER_LEN.checked_add(payload.len())?;
    if total > 65535 || out.len() < total {
        return None;
    }
    out[0..2].copy_from_slice(&src_port.to_be_bytes());
    out[2..4].copy_from_slice(&dst_port.to_be_bytes());
    out[4..6].copy_from_slice(&(total as u16).to_be_bytes());
    out[6..8].copy_from_slice(&0u16.to_be_bytes());
    out[UDP_HEADER_LEN..total].copy_from_slice(payload);
    let mut checksum = pseudo_checksum(src_ip, dst_ip, IPPROTO_UDP, &out[..total]);
    if checksum == 0 {
        checksum = 0xffff;
    }
    out[6..8].copy_from_slice(&checksum.to_be_bytes());
    Some(total)
}

/// Parses and validates a UDP datagram.
pub fn parse_udp(src_ip: Ipv4, dst_ip: Ipv4, data: &[u8]) -> Option<UdpDatagram<'_>> {
    if data.len() < UDP_HEADER_LEN {
        return None;
    }
    let length = u16::from_be_bytes([data[4], data[5]]) as usize;
    if length < UDP_HEADER_LEN || length > data.len() {
        return None;
    }
    let checksum = u16::from_be_bytes([data[6], data[7]]);
    if checksum != 0 && pseudo_checksum(src_ip, dst_ip, IPPROTO_UDP, &data[..length]) != 0 {
        return None;
    }
    Some(UdpDatagram {
        src_ip,
        dst_ip,
        src_port: u16::from_be_bytes([data[0], data[1]]),
        dst_port: u16::from_be_bytes([data[2], data[3]]),
        payload: &data[UDP_HEADER_LEN..length],
    })
}

// ---------------------------------------------------------------------------
// DNS
// ---------------------------------------------------------------------------

pub const DNS_PORT: u16 = 53;
pub const DNS_HEADER_LEN: usize = 12;
pub const DNS_MAX_NAME_LEN: usize = 253;

/// True when `name` is a valid dotted DNS name: 1 to 253 bytes, labels of 1 to
/// 63 ASCII letters, digits or hyphens, separated by dots. A trailing dot is
/// not accepted.
pub fn valid_dns_name(name: &str) -> bool {
    if name.is_empty() || name.len() > DNS_MAX_NAME_LEN {
        return false;
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return false;
        }
    }
    true
}

/// Builds a recursive DNS query for an A record (QTYPE 1, QCLASS 1).
pub fn build_dns_query(transaction_id: u16, name: &str, out: &mut [u8]) -> Option<usize> {
    if !valid_dns_name(name) || out.len() < DNS_HEADER_LEN {
        return None;
    }
    let mut offset = DNS_HEADER_LEN;
    // Header: id, flags RD=1, QDCOUNT=1.
    out[0..2].copy_from_slice(&transaction_id.to_be_bytes());
    out[2..4].copy_from_slice(&0x0100u16.to_be_bytes());
    out[4..6].copy_from_slice(&1u16.to_be_bytes());
    out[6..12].fill(0);
    for label in name.split('.') {
        let bytes = label.as_bytes();
        if offset + 1 + bytes.len() + 5 > out.len() {
            return None;
        }
        out[offset] = bytes.len() as u8;
        out[offset + 1..offset + 1 + bytes.len()].copy_from_slice(bytes);
        offset += 1 + bytes.len();
    }
    out[offset] = 0;
    offset += 1;
    out[offset..offset + 2].copy_from_slice(&1u16.to_be_bytes()); // QTYPE A
    out[offset + 2..offset + 4].copy_from_slice(&1u16.to_be_bytes()); // QCLASS IN
    Some(offset + 4)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsError {
    TooShort,
    WrongId,
    NotAResponse,
    Rcode(u8),
    Truncated,
    NoAnswer,
}

impl DnsError {
    pub fn as_str(self) -> &'static str {
        match self {
            DnsError::TooShort => "DNS reply is too short",
            DnsError::WrongId => "DNS reply has a different transaction id",
            DnsError::NotAResponse => "DNS packet is not a response",
            DnsError::Rcode(1) => "DNS server reported a format error",
            DnsError::Rcode(2) => "DNS server reported a server failure",
            DnsError::Rcode(3) => "DNS name does not exist",
            DnsError::Rcode(4) => "DNS server does not support the query",
            DnsError::Rcode(5) => "DNS server refused the query",
            DnsError::Rcode(_) => "DNS server returned an error",
            DnsError::Truncated => "DNS reply is malformed",
            DnsError::NoAnswer => "no A record in the DNS reply",
        }
    }
}

fn skip_dns_name(data: &[u8], offset: &mut usize) -> bool {
    let mut position = *offset;
    loop {
        if position >= data.len() {
            return false;
        }
        let byte = data[position];
        if byte == 0 {
            *offset = position + 1;
            return true;
        }
        if byte & 0xc0 == 0xc0 {
            if position + 2 > data.len() {
                return false;
            }
            *offset = position + 2;
            return true;
        }
        if byte & 0xc0 != 0 {
            return false;
        }
        position += 1 + byte as usize;
        if position > data.len() {
            return false;
        }
    }
}

/// Parses a DNS response for `transaction_id` and returns the first A record.
pub fn parse_dns_response(
    packet: &[u8],
    transaction_id: u16,
    _name: &str,
) -> Result<Ipv4, DnsError> {
    if packet.len() < DNS_HEADER_LEN {
        return Err(DnsError::TooShort);
    }
    if u16::from_be_bytes([packet[0], packet[1]]) != transaction_id {
        return Err(DnsError::WrongId);
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    if flags & 0x8000 == 0 {
        return Err(DnsError::NotAResponse);
    }
    let rcode = (flags & 0x000f) as u8;
    if rcode != 0 {
        return Err(DnsError::Rcode(rcode));
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let ancount = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let mut offset = DNS_HEADER_LEN;
    for _ in 0..qdcount {
        if !skip_dns_name(packet, &mut offset) || offset + 4 > packet.len() {
            return Err(DnsError::Truncated);
        }
        offset += 4;
    }
    for _ in 0..ancount {
        if !skip_dns_name(packet, &mut offset) || offset + 10 > packet.len() {
            return Err(DnsError::Truncated);
        }
        let rtype = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        let rclass = u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]);
        let rdlength = u16::from_be_bytes([packet[offset + 8], packet[offset + 9]]) as usize;
        offset += 10;
        if offset + rdlength > packet.len() {
            return Err(DnsError::Truncated);
        }
        if rtype == 1 && rclass == 1 && rdlength == 4 {
            return Ok([
                packet[offset],
                packet[offset + 1],
                packet[offset + 2],
                packet[offset + 3],
            ]);
        }
        offset += rdlength;
    }
    Err(DnsError::NoAnswer)
}

// ---------------------------------------------------------------------------
// TCP
// ---------------------------------------------------------------------------

pub const TCP_FIN: u8 = 0x01;
pub const TCP_SYN: u8 = 0x02;
pub const TCP_RST: u8 = 0x04;
pub const TCP_PSH: u8 = 0x08;
pub const TCP_ACK: u8 = 0x10;
pub const TCP_HEADER_LEN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpSegment<'a> {
    pub src_ip: Ipv4,
    pub dst_ip: Ipv4,
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub payload: &'a [u8],
}

/// Builds a TCP segment (header with no options plus payload). The checksum
/// covers the IPv4 pseudo header.
#[allow(clippy::too_many_arguments)]
pub fn build_tcp(
    src_ip: Ipv4,
    dst_ip: Ipv4,
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = TCP_HEADER_LEN.checked_add(payload.len())?;
    if total > 65535 || out.len() < total {
        return None;
    }
    out[0..2].copy_from_slice(&src_port.to_be_bytes());
    out[2..4].copy_from_slice(&dst_port.to_be_bytes());
    out[4..8].copy_from_slice(&seq.to_be_bytes());
    out[8..12].copy_from_slice(&ack.to_be_bytes());
    out[12] = 5 << 4; // data offset 5 words
    out[13] = flags;
    out[14..16].copy_from_slice(&window.to_be_bytes());
    out[16..18].copy_from_slice(&0u16.to_be_bytes());
    out[18..20].copy_from_slice(&0u16.to_be_bytes());
    out[TCP_HEADER_LEN..total].copy_from_slice(payload);
    let checksum = pseudo_checksum(src_ip, dst_ip, IPPROTO_TCP, &out[..total]);
    out[16..18].copy_from_slice(&checksum.to_be_bytes());
    Some(total)
}

/// Parses and validates a TCP segment (data offset 5 or more, checksum valid).
pub fn parse_tcp(src_ip: Ipv4, dst_ip: Ipv4, data: &[u8]) -> Option<TcpSegment<'_>> {
    if data.len() < TCP_HEADER_LEN {
        return None;
    }
    let data_offset_words = (data[12] >> 4) as usize;
    if data_offset_words < 5 {
        return None;
    }
    let header_len = data_offset_words * 4;
    if header_len > data.len() {
        return None;
    }
    if pseudo_checksum(src_ip, dst_ip, IPPROTO_TCP, data) != 0 {
        return None;
    }
    Some(TcpSegment {
        src_ip,
        dst_ip,
        src_port: u16::from_be_bytes([data[0], data[1]]),
        dst_port: u16::from_be_bytes([data[2], data[3]]),
        seq: u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
        ack: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
        flags: data[13],
        window: u16::from_be_bytes([data[14], data[15]]),
        payload: &data[header_len..],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpState {
    SynSent,
    Established,
    Closed,
    Reset,
}

impl TcpState {
    pub fn as_str(self) -> &'static str {
        match self {
            TcpState::SynSent => "syn-sent",
            TcpState::Established => "established",
            TcpState::Closed => "closed",
            TcpState::Reset => "reset",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpEvent {
    /// Segment was not for this connection, was out of order or a duplicate.
    Ignore,
    /// SYN-ACK accepted; the connection is established and needs an ACK.
    Established,
    /// New payload bytes were accepted; `offset..offset+len` of the segment
    /// payload are new in-order data. The caller should send an ACK.
    Data { offset: usize, len: usize },
    /// New payload bytes and/or a FIN were accepted; the connection is closed
    /// for reading. The caller should send an ACK.
    Fin { offset: usize, len: usize },
    /// Peer sent RST; the connection is aborted and nothing should be sent.
    Reset,
}

/// Minimal TCP client state machine for one connection (no window scaling,
/// no out-of-order reassembly, no retransmission; the caller resends SYN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpConn {
    pub state: TcpState,
    pub local_ip: Ipv4,
    pub local_port: u16,
    pub remote_ip: Ipv4,
    pub remote_port: u16,
    /// Oldest unacknowledged sequence number (the SYN's sequence number in
    /// `SynSent`).
    pub snd_una: u32,
    /// Next sequence number this side will send.
    pub snd_nxt: u32,
    /// Next sequence number expected from the peer.
    pub rcv_nxt: u32,
}

impl TcpConn {
    pub fn new_client(
        local_ip: Ipv4,
        local_port: u16,
        remote_ip: Ipv4,
        remote_port: u16,
        initial_seq: u32,
    ) -> Self {
        Self {
            state: TcpState::SynSent,
            local_ip,
            local_port,
            remote_ip,
            remote_port,
            snd_una: initial_seq,
            snd_nxt: initial_seq.wrapping_add(1),
            rcv_nxt: 0,
        }
    }

    /// Sequence number of the initial SYN.
    pub fn syn_seq(&self) -> u32 {
        self.snd_una
    }

    /// Advances the send sequence number after queueing payload bytes.
    pub fn on_sent_data(&mut self, len: usize) {
        self.snd_nxt = self.snd_nxt.wrapping_add(len as u32);
    }

    /// Feeds one parsed TCP segment from the peer into the state machine.
    pub fn on_segment(&mut self, seg: &TcpSegment<'_>) -> TcpEvent {
        if seg.src_ip != self.remote_ip
            || seg.dst_ip != self.local_ip
            || seg.src_port != self.remote_port
            || seg.dst_port != self.local_port
        {
            return TcpEvent::Ignore;
        }
        match self.state {
            TcpState::SynSent => {
                if seg.flags & TCP_RST != 0 {
                    if seg.flags & TCP_ACK != 0 && seg.ack == self.snd_nxt {
                        self.state = TcpState::Reset;
                        return TcpEvent::Reset;
                    }
                    return TcpEvent::Ignore;
                }
                if seg.flags & TCP_SYN != 0 && seg.flags & TCP_ACK != 0 && seg.ack == self.snd_nxt {
                    self.rcv_nxt = seg.seq.wrapping_add(1);
                    self.snd_una = seg.ack;
                    self.state = TcpState::Established;
                    return TcpEvent::Established;
                }
                TcpEvent::Ignore
            }
            TcpState::Established => {
                if seg.flags & TCP_RST != 0 {
                    self.state = TcpState::Reset;
                    return TcpEvent::Reset;
                }
                let plen = seg.payload.len() as u32;
                let mut accepted_off = 0usize;
                let mut accepted_len = 0usize;
                let mut ordered = true;
                if plen > 0 {
                    let diff = self.rcv_nxt.wrapping_sub(seg.seq);
                    if diff == 0 {
                        accepted_off = 0;
                        accepted_len = plen as usize;
                        self.rcv_nxt = self.rcv_nxt.wrapping_add(plen);
                    } else if diff < 0x8000_0000 && diff < plen {
                        // Overlapping retransmission: accept only the new tail.
                        accepted_off = diff as usize;
                        accepted_len = (plen - diff) as usize;
                        self.rcv_nxt = seg.seq.wrapping_add(plen);
                    } else if diff >= 0x8000_0000 {
                        // Segment starts after rcv_nxt: out of order, drop it.
                        ordered = false;
                    }
                    // Otherwise the whole segment is a duplicate; ignore it.
                }
                let mut fin_accepted = false;
                if seg.flags & TCP_FIN != 0 && ordered {
                    let fin_seq = seg.seq.wrapping_add(plen);
                    if self.rcv_nxt == fin_seq {
                        self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
                        fin_accepted = true;
                    }
                }
                if fin_accepted {
                    self.state = TcpState::Closed;
                    return TcpEvent::Fin {
                        offset: accepted_off,
                        len: accepted_len,
                    };
                }
                if accepted_len > 0 {
                    return TcpEvent::Data {
                        offset: accepted_off,
                        len: accepted_len,
                    };
                }
                TcpEvent::Ignore
            }
            TcpState::Closed | TcpState::Reset => TcpEvent::Ignore,
        }
    }
}

// ---------------------------------------------------------------------------
// Host tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_addresses() {
        assert_eq!(parse_ipv4("10.0.2.15"), Some([10, 0, 2, 15]));
        assert_eq!(parse_ipv4("0.0.0.0"), Some([0, 0, 0, 0]));
        assert_eq!(parse_ipv4("255.255.255.255"), Some([255, 255, 255, 255]));
        assert_eq!(parse_ipv4("10.0.2"), None);
        assert_eq!(parse_ipv4("10.0.2.256"), None);
        assert_eq!(parse_ipv4("10.0.2.1.5"), None);
        assert_eq!(parse_ipv4("10.0.2.-1"), None);
        assert_eq!(parse_ipv4(" 10.0.2.1"), None);
        assert_eq!(format_ipv4([10, 0, 2, 15]), "10.0.2.15");
        assert_eq!(format_mac([0x52, 0x54, 0, 0x12, 0x34, 0x56]), "52:54:00:12:34:56");
        assert_eq!(parse_mac("52:54:00:12:34:56"), Some([0x52, 0x54, 0, 0x12, 0x34, 0x56]));
        assert_eq!(parse_mac("52:54:00:12:34"), None);
        assert_eq!(parse_mac("zz:54:00:12:34:56"), None);
    }

    #[test]
    fn checksum_matches_known_values() {
        // RFC 1071 example octets.
        assert_eq!(checksum16(&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]), 0x220d);
        // Hand-checked IPv4 header example (checksum field zeroed) -> 0xcdea.
        let mut header = [
            0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00, 0xac, 0x10,
            0x0a, 0x63, 0xac, 0x10, 0x0a, 0x0c,
        ];
        let sum = checksum16(&header);
        assert_eq!(sum, 0xcdea);
        header[10..12].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(checksum16(&header), 0);
        // A single changed bit is detected.
        header[8] ^= 1;
        assert_ne!(checksum16(&header), 0);
    }

    #[test]
    fn ethernet_builds_and_parses() {
        let mut frame = [0u8; 64];
        let payload = [1u8, 2, 3, 4, 5];
        let len = build_ethernet(BROADCAST_MAC, [2, 0, 0, 0, 0, 1], ETHERTYPE_ARP, &payload, &mut frame)
            .unwrap();
        assert_eq!(len, ETH_HEADER_LEN + payload.len());
        let parsed = parse_ethernet(&frame[..len]).unwrap();
        assert_eq!(parsed.dst, BROADCAST_MAC);
        assert_eq!(parsed.src, [2, 0, 0, 0, 0, 1]);
        assert_eq!(parsed.ethertype, ETHERTYPE_ARP);
        assert_eq!(parsed.payload, &payload);
        assert!(parse_ethernet(&frame[..13]).is_none());
        assert!(build_ethernet(BROADCAST_MAC, ZERO_MAC, ETHERTYPE_IPV4, &[0; 6], &mut [0u8; 16]).is_none());
    }

    #[test]
    fn arp_builds_parses_and_checks_lengths() {
        let mut bytes = [0u8; 28];
        let len = build_arp(
            ARP_REQUEST,
            [2, 0, 0, 0, 0, 1],
            [10, 0, 2, 15],
            ZERO_MAC,
            [10, 0, 2, 2],
            &mut bytes,
        )
        .unwrap();
        assert_eq!(len, ARP_LEN);
        let packet = parse_arp(&bytes).unwrap();
        assert_eq!(packet.opcode, ARP_REQUEST);
        assert_eq!(packet.sender_mac, [2, 0, 0, 0, 0, 1]);
        assert_eq!(packet.sender_ip, [10, 0, 2, 15]);
        assert_eq!(packet.target_mac, ZERO_MAC);
        assert_eq!(packet.target_ip, [10, 0, 2, 2]);
        let mut reply = [0u8; 28];
        build_arp(
            ARP_REPLY,
            [0x52, 0x55, 0x0a, 0, 2, 2],
            [10, 0, 2, 2],
            [2, 0, 0, 0, 0, 1],
            [10, 0, 2, 15],
            &mut reply,
        )
        .unwrap();
        let packet = parse_arp(&reply).unwrap();
        assert_eq!(packet.opcode, ARP_REPLY);
        assert_eq!(packet.sender_ip, [10, 0, 2, 2]);
        // Wrong hardware/protocol type, short buffer and unknown opcode.
        let mut bad = reply;
        bad[1] = 0;
        assert!(parse_arp(&bad).is_none());
        assert!(parse_arp(&reply[..27]).is_none());
        bad = reply;
        bad[7] = 9;
        assert!(parse_arp(&bad).is_none());
        assert!(build_arp(ARP_REQUEST, ZERO_MAC, [0; 4], ZERO_MAC, [0; 4], &mut [0u8; 20]).is_none());
    }

    #[test]
    fn arp_cache_inserts_refreshes_expires_and_evicts() {
        let mut cache = ArpCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.lookup([10, 0, 2, 2], 100, ARP_TTL_TICKS), None);
        let mac_a = [0x52, 0x55, 0x0a, 0, 2, 2];
        let mac_b = [0x52, 0x55, 0x0a, 0, 2, 3];
        cache.insert([10, 0, 2, 2], mac_a, 100);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.lookup([10, 0, 2, 2], 200, ARP_TTL_TICKS), Some(mac_a));
        assert_eq!(cache.lookup([10, 0, 2, 2], 100 + ARP_TTL_TICKS + 1, ARP_TTL_TICKS), None);
        // Refresh updates the MAC and timestamp.
        cache.insert([10, 0, 2, 2], mac_b, 400);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.lookup([10, 0, 2, 2], 500, ARP_TTL_TICKS), Some(mac_b));
        // Fill and then evict the oldest entry.
        for index in 0..ARP_CACHE_SIZE as u8 {
            cache.insert([10, 0, 3, index], [0x52, 0x55, 0x0a, 0, 3, index], 1000 + index as u64);
        }
        assert_eq!(cache.len(), ARP_CACHE_SIZE);
        cache.insert([10, 0, 4, 1], [0x52, 0x55, 0x0a, 0, 4, 1], 5000);
        assert_eq!(cache.len(), ARP_CACHE_SIZE);
        assert_eq!(cache.lookup([10, 0, 2, 2], 5000, ARP_TTL_TICKS), None);
        assert_eq!(cache.lookup([10, 0, 4, 1], 5000, ARP_TTL_TICKS), Some([0x52, 0x55, 0x0a, 0, 4, 1]));
        assert_eq!(cache.entry(0).map(|(ip, _, _)| ip), Some([10, 0, 3, 7]));
        assert_eq!(cache.entry(ARP_CACHE_SIZE), None);
        // Expire removes stale entries; remove removes one address.
        let removed = cache.expire(5000 + ARP_TTL_TICKS, ARP_TTL_TICKS);
        assert_eq!(removed, ARP_CACHE_SIZE - 1);
        assert_eq!(cache.len(), 1);
        assert!(cache.remove([10, 0, 4, 1]));
        assert!(!cache.remove([10, 0, 4, 1]));
        assert!(cache.is_empty());
        cache.insert([10, 0, 2, 2], mac_a, 9000);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn ipv4_builds_parses_and_rejects_damage() {
        let payload = [0xde, 0xad, 0xbe, 0xef, 0x01];
        let mut packet = [0u8; 64];
        let len = build_ipv4(
            [10, 0, 2, 15],
            [10, 0, 2, 2],
            IPPROTO_UDP,
            0x1234,
            64,
            &payload,
            &mut packet,
        )
        .unwrap();
        assert_eq!(len, IPV4_HEADER_LEN + payload.len());
        assert_eq!(packet[0], 0x45);
        assert_eq!(u16::from_be_bytes([packet[2], packet[3]]) as usize, len);
        assert_eq!(checksum16(&packet[..IPV4_HEADER_LEN]), 0);
        let parsed = parse_ipv4_packet(&packet[..len]).unwrap();
        assert_eq!(parsed.src, [10, 0, 2, 15]);
        assert_eq!(parsed.dst, [10, 0, 2, 2]);
        assert_eq!(parsed.protocol, IPPROTO_UDP);
        assert_eq!(parsed.ttl, 64);
        assert_eq!(parsed.identification, 0x1234);
        assert_eq!(parsed.header_len, 20);
        assert_eq!(parsed.payload, &payload);
        // Bad checksum, truncated, wrong version, fragment.
        let mut bad = packet;
        bad[15] ^= 0x01;
        assert!(parse_ipv4_packet(&bad[..len]).is_none());
        assert!(parse_ipv4_packet(&packet[..len - 1]).is_none());
        let mut bad = packet;
        bad[0] = 0x65;
        assert!(parse_ipv4_packet(&bad[..len]).is_none());
        let mut bad = packet;
        bad[6] = 0x20; // more fragments
        bad[10] = 0;
        bad[11] = 0;
        let sum = checksum16(&bad[..20]);
        bad[10..12].copy_from_slice(&sum.to_be_bytes());
        assert!(parse_ipv4_packet(&bad[..len]).is_none());
        assert!(build_ipv4([0; 4], [0; 4], IPPROTO_ICMP, 1, 64, &[0; 10], &mut [0u8; 20]).is_none());
    }

    #[test]
    fn icmp_echo_builds_replies_and_checks_checksum() {
        let data = *b"aegis-icmp-data";
        let mut request = [0u8; 64];
        let len = build_icmp_echo(ICMP_ECHO_REQUEST, 0x1111, 7, &data, &mut request).unwrap();
        assert_eq!(len, 8 + data.len());
        assert_eq!(checksum16(&request[..len]), 0);
        let parsed = parse_icmp_echo(&request[..len]).unwrap();
        assert_eq!(parsed.kind, ICMP_ECHO_REQUEST);
        assert_eq!(parsed.identifier, 0x1111);
        assert_eq!(parsed.sequence, 7);
        assert_eq!(parsed.data, &data);
        let mut reply = [0u8; 64];
        let rlen = icmp_echo_reply(&request[..len], &mut reply).unwrap();
        assert_eq!(rlen, len);
        let parsed = parse_icmp_echo(&reply[..rlen]).unwrap();
        assert_eq!(parsed.kind, ICMP_ECHO_REPLY);
        assert_eq!(parsed.identifier, 0x1111);
        assert_eq!(parsed.sequence, 7);
        assert_eq!(parsed.data, &data);
        assert_eq!(checksum16(&reply[..rlen]), 0);
        assert_eq!(parse_icmp_echo(&reply[..rlen]).unwrap().kind, ICMP_ECHO_REPLY);
        // Replies are not answered again.
        let mut again = [0u8; 64];
        assert!(icmp_echo_reply(&reply[..rlen], &mut again).is_none());
        // Corruption is rejected.
        let mut bad = request;
        bad[9] ^= 0x55;
        assert!(parse_icmp_echo(&bad[..len]).is_none());
    }

    #[test]
    fn udp_builds_parses_and_verifies_pseudo_header_checksum() {
        let payload = b"hello udp";
        let mut datagram = [0u8; 64];
        let len = build_udp(
            [10, 0, 2, 15],
            [10, 0, 2, 2],
            40000,
            7777,
            payload,
            &mut datagram,
        )
        .unwrap();
        assert_eq!(len, 8 + payload.len());
        assert_eq!(u16::from_be_bytes([datagram[4], datagram[5]]) as usize, len);
        let parsed = parse_udp([10, 0, 2, 15], [10, 0, 2, 2], &datagram[..len]).unwrap();
        assert_eq!(parsed.src_port, 40000);
        assert_eq!(parsed.dst_port, 7777);
        assert_eq!(parsed.payload, payload);
        // Wrong IP addresses break the pseudo-header checksum.
        assert!(parse_udp([10, 0, 2, 16], [10, 0, 2, 2], &datagram[..len]).is_none());
        // Damaged payload, bad length and short buffer.
        let mut bad = datagram;
        bad[10] ^= 1;
        assert!(parse_udp([10, 0, 2, 15], [10, 0, 2, 2], &bad[..len]).is_none());
        let mut bad = datagram;
        bad[5] = 40;
        assert!(parse_udp([10, 0, 2, 15], [10, 0, 2, 2], &bad[..len]).is_none());
        assert!(parse_udp([10, 0, 2, 15], [10, 0, 2, 2], &datagram[..7]).is_none());
        assert!(build_udp([0; 4], [0; 4], 1, 2, &[1, 2, 3], &mut [0u8; 10]).is_none());
        // An all-zero payload with a checksum that computes to zero is sent as 0xffff.
        let mut zero = [0u8; 16];
        let len = build_udp([1, 1, 1, 1], [2, 2, 2, 2], 1, 2, &[], &mut zero).unwrap();
        assert_eq!(len, 8);
        assert_ne!(u16::from_be_bytes([zero[6], zero[7]]), 0);
    }

    #[test]
    fn dns_query_encodes_and_response_decodes_a_record() {
        let mut query = [0u8; 128];
        let len = build_dns_query(0x1234, "aegis.test", &mut query).unwrap();
        let expected_qname = [
            0x05, b'a', b'e', b'g', b'i', b's', 0x04, b't', b'e', b's', b't', 0x00, 0x00, 0x01,
            0x00, 0x01,
        ];
        assert_eq!(&query[..2], &[0x12, 0x34]);
        assert_eq!(&query[2..4], &[0x01, 0x00]);
        assert_eq!(&query[4..6], &[0x00, 0x01]);
        assert_eq!(&query[6..12], &[0, 0, 0, 0, 0, 0]);
        assert_eq!(&query[12..len], &expected_qname);

        // Build a response that echoes the question and adds an A answer using
        // a compression pointer to the question name at offset 12.
        let mut response = [0u8; 128];
        response[..len].copy_from_slice(&query[..len]);
        response[2] = 0x81;
        response[3] = 0x80;
        response[6] = 0x00;
        response[7] = 0x01;
        let mut offset = len;
        response[offset..offset + 2].copy_from_slice(&[0xc0, 0x0c]);
        response[offset + 2..offset + 4].copy_from_slice(&[0x00, 0x01]);
        response[offset + 4..offset + 6].copy_from_slice(&[0x00, 0x01]);
        response[offset + 6..offset + 10].copy_from_slice(&[0, 0, 0, 60]);
        response[offset + 10..offset + 12].copy_from_slice(&[0x00, 0x04]);
        response[offset + 12..offset + 16].copy_from_slice(&[10, 0, 2, 2]);
        offset += 16;
        let ip = parse_dns_response(&response[..offset], 0x1234, "aegis.test").unwrap();
        assert_eq!(ip, [10, 0, 2, 2]);

        // A CNAME answer followed by an A answer is found: rebuild with the
        // CNAME first.
        let question_len = len;
        let mut rebuilt = [0u8; 160];
        rebuilt[..question_len].copy_from_slice(&response[..question_len]);
        rebuilt[7] = 2;
        let mut o = question_len;
        // CNAME answer: name pointer, type 5, class 1, ttl, rdlen 6, rdata.
        rebuilt[o..o + 2].copy_from_slice(&[0xc0, 0x0c]);
        o += 2;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x05]);
        o += 2;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x01]);
        o += 2;
        rebuilt[o..o + 4].copy_from_slice(&[0, 0, 0, 60]);
        o += 4;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x06]);
        o += 2;
        rebuilt[o..o + 6].copy_from_slice(&[0x03, b'a', b'b', b'c', 0x00, 0x00]);
        o += 6;
        // A answer.
        rebuilt[o..o + 2].copy_from_slice(&[0xc0, 0x0c]);
        o += 2;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x01]);
        o += 2;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x01]);
        o += 2;
        rebuilt[o..o + 4].copy_from_slice(&[0, 0, 0, 60]);
        o += 4;
        rebuilt[o..o + 2].copy_from_slice(&[0x00, 0x04]);
        o += 2;
        rebuilt[o..o + 4].copy_from_slice(&[10, 0, 2, 2]);
        o += 4;
        assert_eq!(parse_dns_response(&rebuilt[..o], 0x1234, "aegis.test").unwrap(), [10, 0, 2, 2]);
    }

    #[test]
    fn dns_errors_and_name_validation() {
        assert!(valid_dns_name("aegis.test"));
        assert!(valid_dns_name("a-b.c1"));
        assert!(!valid_dns_name(""));
        assert!(!valid_dns_name("aegis..test"));
        assert!(!valid_dns_name(".aegis.test"));
        assert!(!valid_dns_name("aegis.test."));
        assert!(!valid_dns_name("-a.test"));
        assert!(!valid_dns_name("a-.test"));
        assert!(!valid_dns_name("a b.test"));
        assert!(!valid_dns_name(&"a".repeat(64)));
        assert!(valid_dns_name(&"a".repeat(63)));
        let mut out = [0u8; 128];
        assert!(build_dns_query(1, "bad name", &mut out).is_none());
        assert!(build_dns_query(1, "aegis.test", &mut [0u8; 16]).is_none());
        let mut query = [0u8; 64];
        let len = build_dns_query(0x2222, "aegis.test", &mut query).unwrap();
        assert_eq!(parse_dns_response(&query[..len], 0x2222, "aegis.test"), Err(DnsError::NotAResponse));
        assert_eq!(parse_dns_response(&query[..len], 0x3333, "aegis.test"), Err(DnsError::WrongId));
        assert_eq!(parse_dns_response(&query[..5], 0x2222, "aegis.test"), Err(DnsError::TooShort));
        let mut response = query;
        response[2] = 0x81;
        response[3] = 0x83; // NXDOMAIN
        response[7] = 0;
        assert_eq!(parse_dns_response(&response[..len], 0x2222, "aegis.test"), Err(DnsError::Rcode(3)));
        response[3] = 0x80;
        assert_eq!(parse_dns_response(&response[..len], 0x2222, "aegis.test"), Err(DnsError::NoAnswer));
        // Truncated answer section.
        response[7] = 1;
        assert_eq!(parse_dns_response(&response[..len], 0x2222, "aegis.test"), Err(DnsError::Truncated));
        // Compression pointer that points past the end is rejected.
        let mut bad = response;
        bad[7] = 1;
        let mut b = len;
        bad[b..b + 2].copy_from_slice(&[0xc0, 0x0c]);
        b += 2;
        bad[b..b + 2].copy_from_slice(&[0x00, 0x01]);
        b += 2;
        bad[b..b + 2].copy_from_slice(&[0x00, 0x01]);
        b += 2;
        bad[b..b + 4].copy_from_slice(&[0, 0, 0, 60]);
        b += 4;
        bad[b..b + 2].copy_from_slice(&[0x00, 0x10]);
        b += 2;
        assert_eq!(parse_dns_response(&bad[..b], 0x2222, "aegis.test"), Err(DnsError::Truncated));
    }

    fn client() -> TcpConn {
        TcpConn::new_client([10, 0, 2, 15], 40000, [10, 0, 2, 2], 8080, 1000)
    }

    fn peer_segment(
        conn: &TcpConn,
        seq: u32,
        ack: u32,
        flags: u8,
        payload: &[u8],
    ) -> [u8; 128] {
        let mut bytes = [0u8; 128];
        build_tcp(
            conn.remote_ip,
            conn.local_ip,
            conn.remote_port,
            conn.local_port,
            seq,
            ack,
            flags,
            8192,
            payload,
            &mut bytes,
        )
        .unwrap();
        bytes
    }

    #[test]
    fn tcp_handshake_send_receive_and_close_with_fake_peer() {
        let mut conn = client();
        assert_eq!(conn.state, TcpState::SynSent);
        assert_eq!(conn.syn_seq(), 1000);
        assert_eq!(conn.snd_nxt, 1001);

        // The peer's SYN-ACK must acknowledge our SYN sequence + 1.
        let peer_bytes = peer_segment(&conn, 5000, 1000, TCP_SYN | TCP_ACK, &[]);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Ignore); // wrong ACK
        assert_eq!(conn.state, TcpState::SynSent);

        let peer_bytes = peer_segment(&conn, 5000, 1001, TCP_SYN | TCP_ACK, &[]);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Established);
        assert_eq!(conn.state, TcpState::Established);
        assert_eq!(conn.rcv_nxt, 5001);
        assert_eq!(conn.snd_una, 1001);
        assert_eq!(conn.snd_nxt, 1001);

        // Send an HTTP request (as the kernel would) and advance the sequence.
        let request = b"GET /hello HTTP/1.0\r\n\r\n";
        let mut out = [0u8; 128];
        let olen = build_tcp(
            conn.local_ip,
            conn.remote_ip,
            conn.local_port,
            conn.remote_port,
            conn.snd_nxt,
            conn.rcv_nxt,
            TCP_ACK | TCP_PSH,
            4096,
            request,
            &mut out,
        )
        .unwrap();
        let out_seg = parse_tcp(conn.local_ip, conn.remote_ip, &out[..olen]).unwrap();
        assert_eq!(out_seg.seq, 1001);
        assert_eq!(out_seg.ack, 5001);
        assert_eq!(out_seg.payload, request);
        conn.on_sent_data(request.len());
        assert_eq!(conn.snd_nxt, 1001 + request.len() as u32);

        // Peer sends two data segments; the second acknowledges our request.
        let first = b"HTTP/1.0 200 OK\r\n";
        let second = b"hello";
        let peer_bytes = peer_segment(&conn, 5001, conn.snd_nxt, TCP_ACK | TCP_PSH, first);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20 + first.len()]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Data { offset: 0, len: first.len() });
        assert_eq!(conn.rcv_nxt, 5001 + first.len() as u32);
        let peer_bytes = peer_segment(&conn, conn.rcv_nxt, conn.snd_nxt, TCP_ACK | TCP_PSH, second);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20 + second.len()]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Data { offset: 0, len: second.len() });
        let after_data = conn.rcv_nxt;

        // Duplicate segment is ignored.
        let peer_bytes = peer_segment(&conn, after_data - second.len() as u32, conn.snd_nxt, TCP_ACK, second);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20 + second.len()]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Ignore);
        assert_eq!(conn.rcv_nxt, after_data);

        // Out-of-order segment is ignored.
        let peer_bytes = peer_segment(&conn, after_data + 10, conn.snd_nxt, TCP_ACK, b"late");
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..24]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Ignore);
        assert_eq!(conn.rcv_nxt, after_data);

        // Partially overlapping segment accepts only the new tail.
        let peer_bytes = peer_segment(&conn, after_data - 2, conn.snd_nxt, TCP_ACK, b"XYZ123");
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..26]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Data { offset: 2, len: 4 });
        assert_eq!(conn.rcv_nxt, after_data + 4);

        // FIN closes the read side after all data.
        let fin_seq = conn.rcv_nxt;
        let peer_bytes = peer_segment(&conn, fin_seq, conn.snd_nxt, TCP_FIN | TCP_ACK, &[]);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..20]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Fin { offset: 0, len: 0 });
        assert_eq!(conn.state, TcpState::Closed);
        assert_eq!(conn.rcv_nxt, fin_seq + 1);
        // Further segments are ignored after close.
        let peer_bytes = peer_segment(&conn, fin_seq + 1, conn.snd_nxt, TCP_ACK, b"x");
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &peer_bytes[..21]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Ignore);
    }

    #[test]
    fn tcp_data_with_fin_and_reset_handling() {
        let mut conn = client();
        let synack = peer_segment(&conn, 7000, 1001, TCP_SYN | TCP_ACK, &[]);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &synack[..20]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Established);

        // Segment with payload and FIN together.
        let body = b"bye";
        let with_fin = peer_segment(&conn, 7001, conn.snd_nxt, TCP_ACK | TCP_FIN, body);
        let seg = parse_tcp(conn.remote_ip, conn.local_ip, &with_fin[..20 + body.len()]).unwrap();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Fin { offset: 0, len: 3 });
        assert_eq!(conn.state, TcpState::Closed);
        assert_eq!(conn.rcv_nxt, 7005);

        // RST aborts an established connection.
        let mut other = client();
        let synack = peer_segment(&other, 9000, 1001, TCP_SYN | TCP_ACK, &[]);
        let seg = parse_tcp(other.remote_ip, other.local_ip, &synack[..20]).unwrap();
        other.on_segment(&seg);
        let rst = peer_segment(&other, 9001, other.snd_nxt, TCP_RST | TCP_ACK, &[]);
        let seg = parse_tcp(other.remote_ip, other.local_ip, &rst[..20]).unwrap();
        assert_eq!(other.on_segment(&seg), TcpEvent::Reset);
        assert_eq!(other.state, TcpState::Reset);

        // RST on SYN-ACK with the right ACK refuses the connection.
        let mut refused = client();
        let rst = peer_segment(&refused, 0, 1001, TCP_RST | TCP_ACK, &[]);
        let seg = parse_tcp(refused.remote_ip, refused.local_ip, &rst[..20]).unwrap();
        assert_eq!(refused.on_segment(&seg), TcpEvent::Reset);
        assert_eq!(refused.state, TcpState::Reset);

        // Segments for another port or address are ignored.
        let mut wrong = [0u8; 64];
        let len = build_tcp(
            [10, 0, 2, 20],
            [10, 0, 2, 15],
            8080,
            40000,
            1,
            1,
            TCP_SYN | TCP_ACK,
            4096,
            &[],
            &mut wrong,
        )
        .unwrap();
        let seg = parse_tcp([10, 0, 2, 20], [10, 0, 2, 15], &wrong[..len]).unwrap();
        let mut conn = client();
        assert_eq!(conn.on_segment(&seg), TcpEvent::Ignore);
        assert_eq!(conn.state, TcpState::SynSent);
    }

    #[test]
    fn tcp_builds_parses_and_rejects_damage() {
        let payload = b"GET / HTTP/1.0\r\n\r\n";
        let mut bytes = [0u8; 128];
        let len = build_tcp(
            [10, 0, 2, 15],
            [10, 0, 2, 2],
            40000,
            80,
            1234,
            5678,
            TCP_ACK | TCP_PSH,
            4096,
            payload,
            &mut bytes,
        )
        .unwrap();
        assert_eq!(len, 20 + payload.len());
        let seg = parse_tcp([10, 0, 2, 15], [10, 0, 2, 2], &bytes[..len]).unwrap();
        assert_eq!(seg.src_port, 40000);
        assert_eq!(seg.dst_port, 80);
        assert_eq!(seg.seq, 1234);
        assert_eq!(seg.ack, 5678);
        assert_eq!(seg.flags, TCP_ACK | TCP_PSH);
        assert_eq!(seg.window, 4096);
        assert_eq!(seg.payload, payload);
        let mut bad = bytes;
        bad[25] ^= 0x01;
        assert!(parse_tcp([10, 0, 2, 15], [10, 0, 2, 2], &bad[..len]).is_none());
        assert!(parse_tcp([10, 0, 2, 15], [10, 0, 2, 2], &bytes[..19]).is_none());
        let mut bad = bytes;
        bad[12] = 4 << 4; // data offset 4 is invalid
        assert!(parse_tcp([10, 0, 2, 15], [10, 0, 2, 2], &bad[..len]).is_none());
        assert!(build_tcp([0; 4], [0; 4], 1, 2, 0, 0, 0, 0, &[0; 4], &mut [0u8; 10]).is_none());
    }
}
