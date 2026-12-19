# Milestone 11 - Eleventh Light: networking stack with privacy defaults

Aegis 0.11 adds a small network stack that is **off after every boot** and
sends nothing until the person turns it on and runs a command. The NIC is the
Intel e1000 (82540EM) that QEMU offers. Everything is static and explicit: no
DHCP, no automatic DNS, no background traffic, no telemetry, no packet logging.

## What changed

### e1000 driver (`kernel/src/e1000.rs`)

- Finds PCI vendor `0x8086`, device `0x100E` through the milestone 5 PCI layer
  (`pci_scan.rs`). Enables bus mastering, memory space and (if needed) I/O space.
- Uses BAR0 as a memory BAR (MMIO, mapped write-through and uncached through the
  new `vmm::map_mmio_region` helper) and falls back to BAR1 indirect I/O
  (`IOADDR`/`IODATA`) when BAR0 is an I/O BAR. QEMU uses the MMIO path.
- Static, aligned legacy TX (8 descriptors) and RX (16 descriptors) rings with
  static 2 KiB buffers. DMA addresses come from `vmm::virt_to_phys`.
- Polling only: all device interrupts are masked (`IMC = 0xFFFFFFFF`); the shell
  idle loop and command wait loops call `netstack::poll_once()`.
- Resets the device, reads the hardware MAC and replaces it with a **fresh
  random locally administered unicast MAC at every boot** (from `rng.rs`,
  RDRAND-seeded with the documented timing-jitter fallback). The NIC filters
  for that MAC plus broadcast.
- `link_up()` reads `STATUS.LU`. If no 8086:100E function exists, boot still
  works, the `net` driver status is `not present`, and `net` says no network
  device was found.
- `init()` never transmits. `net on` also sends no packet by itself.

### Pure packet library (`kernel/src/net.rs`, host-tested)

- RFC 1071 checksums (IPv4 header, ICMP, UDP and TCP pseudo-header).
- Ethernet II build/parse, ARP request/reply build/parse, fixed 8-entry ARP
  cache with 300 s (30,000 tick) expiry and oldest-entry eviction.
- IPv4 build/parse (20-byte header, checksum check, rejects fragments and bad
  lengths), ICMP echo request/reply build/parse (including an echo-reply helper
  to answer incoming pings), UDP build/parse with pseudo-header checksum.
- DNS query build (A record, recursive desired) and response parse (skips
  questions and CNAME records, handles compression pointers, returns the first
  A record). Clear error values for wrong ID, not a response, RCODE, truncated
  replies and "no A record".
- TCP header build/parse with pseudo-header checksum and a client state machine
  (`SynSent`, `Established`, `Closed`, `Reset`). It handles the three-way
  handshake, in-order data, overlapping retransmissions (new tail only),
  duplicate and out-of-order segments (ignored), payload with FIN, FIN
  sequence consumption and RST. It has no window scaling, no out-of-order
  reassembly, no congestion control and no retransmission timer; the kernel
  retries the SYN up to 3 times and relies on the local link.
- Host tests cover all of the above with a fake TCP peer, including damaged
  packets, checksum failures, DNS name validation, compression pointers and
  cache expiry.

### Kernel stack and policy (`kernel/src/netstack.rs`)

- Defaults after every boot: networking **off**, IP `10.0.2.15/24`, gateway
  `10.0.2.2`, DNS `10.0.2.3` port 53 (the QEMU user-net values). The stack does
  nothing until `net on`.
- `net on` checks for the NIC, enables the stack, clears pending state and
  drains stale RX frames. It transmits nothing.
- `net off` disables the stack, clears the ARP cache, pending requests and any
  TCP state, and drains the RX ring. It transmits nothing. Any further
  `ping`, `dns`, `udp` or `http` is refused with
  `<cmd>: networking is off; run 'net on' first` until `net on` again.
- `net`/`net status` prints device, PCI location and BAR type, MAC, IP/prefix,
  gateway, DNS, link state, and counters for frames sent, frames received and
  frames dropped.
- `net config <ip> <prefix> <gateway> <dns>` sets static values. The DNS value
  may be `ip` (port 53) or `ip:port`; the optional port exists so the offline
  test can point at a host-side responder without binding privileged port 53.
  It clears the ARP cache and pending requests, sends nothing, and does not
  require networking to be off.
- `ping <ip>`: resolves the next hop with ARP, then sends 4 ICMP echo requests
  with 32 data bytes and prints each reply with `time=... ms` and `TTL=...`,
  or a timeout line, then `Ping statistics: 4 sent, X received, Y% loss`.
  Incoming ICMP echo requests addressed to our IP are answered while networking
  is on (the reply path is covered by a host unit test; see unverified below).
- `arp` prints the ARP cache (expired entries are removed first).
- `dns <name>`: validates the name, resolves the configured DNS server's MAC
  with ARP, sends one UDP query with a random transaction ID from the boot RNG,
  waits up to 1.5 s while polling, and prints `DNS <name> -> <ip>` or a clear
  error (`dns: no A record for <name>`, `dns: query timed out`,
  `dns: name does not exist`, `dns: server returned an error`,
  `dns: invalid name`, ...).
- `udp <ip> <port> <text>`: sends one UDP datagram (up to 512 bytes) from an
  ephemeral port and prints `UDP reply from <ip>:<port>: <text>` or
  `udp: no reply (timed out)`.
- `http <host|ip> <port> <path> [save <file>]`: resolves a host name with DNS
  if it is not an IPv4 literal, resolves the next hop with ARP, performs a TCP
  handshake, sends
  `GET <path> HTTP/1.0` with `Host`, `User-Agent: aegis/0.11` and
  `Connection: close`, receives until the server's FIN (or reset/timeout), and
  keeps at most **4096 bytes**. Without `save`, it prints the response text
  (CR removed, non-printable bytes shown as `.`) with a header line
  `HTTP response from <host>:<port> (<N> bytes):`. With `save <file>`, it
  writes the received text to the in-memory AegisFS at `<file>` and prints
  `HTTP response from ... saved to <file> (in memory until sync).` If the
  response exceeds the cap, it prints
  `HTTP response truncated at 4096 bytes (size cap).`. Errors include
  `http: connection refused`, `http: connection timed out`,
  `http: connection reset`, `http: response timed out`,
  `http: could not resolve <host> (...)` and `http: could not save <file>`.
  Nothing is written to the persistent data disk until the person runs `sync`.

### Shell and boot

- New commands: `net`, `net status`, `net on`, `net off`, `net config ...`,
  `ping`, `dns`, `arp`, `udp`, `http`. Help, about, version, welcome and
  `privacy` text are updated. Shell parsing for the new commands has host tests.
- Boot prints one new line, for example
  `[ OK ] Network: Intel e1000 (82540EM) at PCI 00:03.0, MMIO, MAC aa:bb:..., networking off`
  or `[ OK ] Network: no network device found; networking stays off`.
  The driver registry gains a `net` entry.
- The host runner (`run.sh`, `make run`, `./run.sh uefi`) now attaches
  `-nic user,model=e1000` so the NIC is available. Aegis still boots with
  networking off and sends nothing until `net on`. The headless test keeps
  `-nic none` for the earlier sessions (so the no-NIC boot path is tested) and
  uses `-nic user,model=e1000` only for the network session.
- Version 0.11.0, banner `Aegis 0.11 - Eleventh Light`, desktop marker
  `Desktop mode: Aegis 0.11 - Eleventh Light (Esc returns to shell)`.

## Privacy behaviour

- Networking is OFF after every boot, including when a NIC is present. The
  driver is initialized (rings, random MAC, link) but does not transmit.
- No telemetry, accounts, update checks, background traffic, automatic DHCP or
  automatic DNS. ARP and DNS queries are sent only inside an explicit `ping`,
  `dns`, `udp` or `http` command after `net on`.
- No packet payloads, DNS queries, URLs or browsing history are written to the
  data disk or to a log file. The serial log mirrors the console, so it shows
  the command output that the person asked for (including the HTTP response
  text printed by `http`); the kernel keeps no packet log.
- Network data never touches the persistent disk unless the person runs
  `http ... save <file>` (which writes an in-memory file) and then `sync`.
- The MAC address is random and locally administered on every boot, not derived
  from hardware identifiers.
- `net off` stops all traffic and clears the ARP cache and pending state.
- `privacy` in the shell lists these rules.

## Tests

- Host unit tests in `kernel/src/net.rs` (13 tests): checksums against known
  values, Ethernet/ARP/IPv4/ICMP/UDP/DNS/TCP build and parse, corruption and
  checksum rejection, ARP cache insert/refresh/expiry/eviction, DNS query bytes,
  DNS response parsing with compression pointers and CNAME+A, DNS errors, and
  the TCP state machine against a fake peer (handshake, send, data, duplicate,
  out-of-order, overlap, FIN, payload+FIN, RST, wrong tuple). Shell parser tests
  cover the new commands.
- Headless QEMU tests: the earlier sessions keep `-nic none`; session 1 also
  checks `net` reports no network device and `net on` fails cleanly without a
  NIC. The new network session uses `-nic user,model=e1000` and local Python
  servers on the host loopback (reached by the guest as `10.0.2.2`):
  a UDP echo server, a UDP DNS responder (port chosen at run time and given to
  the guest with `net config ... 10.0.2.2:<port>`) and a TCP HTTP server. It
  checks: networking off at boot with link up, random MAC and zero packets and
  no host traffic before `net on`; network commands refused while off; `net on`
  sends nothing; `ping 10.0.2.2` gets 4 replies with round trip time; `arp`
  shows the gateway MAC; `net config`; `dns aegis.test` (A record) and
  `dns missing.test` (clear error); UDP echo; HTTP GET shown in the output; HTTP
  by host name with DNS and `save /net/hello.txt` then `cat`; the 4096-byte cap;
  `net status` while on saved as `build/net11.png`; `net off` stops traffic,
  empties the ARP cache and leaves the packet counters unchanged; and the raw
  data disk is unchanged because no `sync` was run.
- Results are listed in the README milestone 11 verification section.

## Security notes and limits (not verified or not provided)

- **No external audit.** The e1000 driver, stack and protocol code are Aegis's
  own implementation and have not been audited or reviewed by a network
  security expert. The pure packet library is host-tested against fixed cases
  only; there is no fuzzing, formal proof or interoperability test suite.
- **Polling and single connection.** The driver polls instead of using
  interrupts. There is one synchronous command at a time, one TCP connection
  with no out-of-order reassembly, no retransmission after the handshake, no
  congestion control and no window management beyond a fixed 8192-byte window.
  A busy or slow server can therefore time out.
- **No TLS or HTTPS.** `http` sends plain HTTP only. Anything on the network
  path can read or change it. There is no certificate store.
- **No DHCP, IPv6, routing beyond the default gateway, fragment reassembly,
  ICMP errors, UDP reply routing beyond one pending request, or packet filter
  rules/allow lists.** The planned M7/M10 packet filter and desktop network
  indicator/dashboard are not implemented; there is no visible indicator in
  the desktop. The shell `net` command is the indicator.
- **Host cannot ping the guest through QEMU user networking.** QEMU user-mode
  networking does not deliver host-initiated ICMP echo requests to the guest,
  so the QEMU test covers guest-to-gateway ping. The driver/stack does answer
  incoming echo requests addressed to the guest's IP, but that path is only
  covered by a host unit test of the reply builder, not by a live QEMU packet.
- **Randomness.** The random MAC, IP IDs, DNS transaction IDs, ports and TCP
  initial sequence numbers come from the boot-seeded ChaCha20 generator in
  `rng.rs` (RDRAND when available, timing-jitter fallback). That generator is
  not statistically tested or audited; the MAC is not an anonymity guarantee
  and the stack is not hardened against fingerprinting.
- **No stealth or anonymity.** QEMU user networking forwards traffic to the
  host; the host, the VM monitor and the network path can observe traffic.
  There is no proxy, Tor or VPN support. Destination addresses, sizes and
  timing are visible on the network.
- **Topology assumptions.** The stack assumes a single Ethernet segment with a
  gateway and DNS server reachable by ARP. ARP spoofing, rogue DHCP/Router
  Advertisement, malicious replies and malformed-packet attacks were not
  tested in QEMU beyond the unit-test parsing checks; bounded waits prevent
  most hangs but a malicious peer could still stall a command until its
  timeout.
- **Non-standard DNS test port.** `net config` accepts `ip:port` for DNS so
  the test can use an unprivileged host-side responder. Real DNS uses port 53.
  The default DNS is `10.0.2.3` port 53.
- **Holding memory.** Received data, TCP state and HTTP responses live in
  kernel memory (heap `Vec`s) and are not zeroised after use. HTTP responses
  are capped at 4096 bytes; TCP payloads beyond that are acknowledged but
  dropped.
- **Test coverage limits.** Only QEMU TCG was tested, with QEMU's e1000 and
  user-mode networking, on one host architecture. Real hardware NICs, other
  e1000 variants, link down/up changes, packet loss, large files, slow servers
  and concurrency were not tested. The I/O BAR fallback path is implemented
  but not exercised by QEMU (QEMU uses MMIO).
