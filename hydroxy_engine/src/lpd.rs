// BEP-0014: Local Service Discovery (LSD) / Local Peer Discovery (LPD)

// Discovers BitTorrent peers on the local LAN over dual-stack UDP multicast:
// - IPv4 multicast group: `239.192.152.143:6771`
// - IPv6 multicast group: `[ff15::efc0:988f]:6771`

// Enforces BEP 0027 private-torrent isolation (only explicitly registered public swarms
// are announced or matched), filters multicast loopback via opaque `cookie` headers,
// batches multi-torrent periodic announces within 1400-byte UDP datagrams, and rate-limits
// per-swarm announces.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    hash::{BuildHasher, Hasher, RandomState},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::{
    net::UdpSocket,
    sync::{Mutex, Notify, mpsc},
};
use tracing::{debug, info, warn};

use hydroxy_tracker::Peer;

use crate::stats::stats_registry::StatsRegistry;

/// Standard BEP-0014 UDP multicast port.
pub const LPD_PORT: u16 = 6771;

/// Standard BEP 0014 IPv4 org-local multicast group (`239.192.152.143:6771`).
pub const LPD_MULTICAST_V4: SocketAddrV4 =
    SocketAddrV4::new(Ipv4Addr::new(239, 192, 152, 143), LPD_PORT);

/// Standard BEP 0014 IPv6 site-local multicast group (`[ff15::efc0:988f]:6771`).
pub const LPD_MULTICAST_V6: SocketAddrV6 = SocketAddrV6::new(
    Ipv6Addr::new(0xff15, 0, 0, 0, 0, 0, 0xefc0, 0x988f),
    LPD_PORT,
    0,
    0,
);

/// Standard BEP 0014 periodic announce interval (5 minutes).
pub const LPD_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(300);

/// Maximum UDP payload size per BEP 0014 to avoid IP/UDP fragmentation.
pub const MAX_LPD_PACKET_BYTES: usize = 1400;

/// Minimum cooldown between immediate announces for the same info_hash.
const MIN_TORRENT_ANNOUNCE_GAP: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct LPDConfig {
    /// Local TCP port where `PeerListener` accepts incomming BitTorrent connections.
    pub peer_listen_port: u16,
    /// UDP port bound for receiving LPD multicast traffic (`6771` in production).
    pub lpd_bind_port: u16,
    pub enable_ipv4: bool,
    pub enable_ipv6: bool,
    pub multicast_v4: SocketAddrV4,
    pub multicast_v6: SocketAddrV6,
    pub announce_interval: Duration,
}

impl Default for LPDConfig {
    fn default() -> Self {
        Self {
            peer_listen_port: 9999,
            lpd_bind_port: LPD_PORT,
            enable_ipv4: true,
            enable_ipv6: true,
            multicast_v4: LPD_MULTICAST_V4,
            multicast_v6: LPD_MULTICAST_V6,
            announce_interval: LPD_ANNOUNCE_INTERVAL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BTSearchAnnounce {
    pub port: u16,
    pub info_hashes: Vec<[u8; 20]>,
    pub cookie: Option<String>,
}

fn hex_encode(bytes: &[u8; 20]) -> String {
    let mut result = String::with_capacity(40);
    for &b in bytes {
        let _ = write!(&mut result, "{:02x}", b);
    }
    result
}

fn hex_decode(hex: &str) -> Option<[u8; 20]> {
    if hex.len() != 40 || !hex.is_ascii() {
        return None;
    }
    let mut result = [0u8; 20];
    for (i, chunk) in hex.as_bytes().chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        result[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(result)
}

fn generate_session_cookie() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);

    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );

    hasher.write_u32(std::process::id());
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("hydroxy-{:016x}", hasher.finish())
}

/// Encodes one or more BEP 0014 `BT-SEARCH * HTTP/1.1` UDP datagrams, splitting across
/// multiple packets whenever needed so no datagram exceeds `MAX_LPD_PACKET_BYTES` (1400 bytes).
pub fn build_bt_search_packets(
    host_header: &str,
    peer_port: u16,
    cookie: &str,
    info_hashes: &[[u8; 20]],
) -> Vec<Vec<u8>> {
    if info_hashes.is_empty() || peer_port == 0 {
        return Vec::new();
    }

    let prefix = format!(
        "BT-SEARCH * HTTP/1.1\r\nHost: {}\r\nPort: {}\r\n",
        host_header, peer_port
    );

    let suffix = format!("cookie: {}\r\n\r\n\r\n", cookie);
    let overhead = prefix.len() + suffix.len();

    let mut packets = Vec::new();
    let mut current = String::with_capacity(512);
    current.push_str(&prefix);
    let mut count_in_current = 0usize;

    for ih in info_hashes {
        let line = format!("Infohash: {}\r\n", hex_encode(ih));
        if count_in_current > 0 && current.len() + line.len() + suffix.len() > MAX_LPD_PACKET_BYTES
        {
            current.push_str(&suffix);
            packets.push(current.into_bytes());
            current = String::with_capacity(512);
            current.push_str(&prefix);
            count_in_current = 0;
        }
        // Guard against oversized custom cookie/host headers
        if overhead + line.len() <= MAX_LPD_PACKET_BYTES {
            current.push_str(&line);
            count_in_current += 1;
        }
    }

    if count_in_current > 0 {
        current.push_str(&suffix);
        packets.push(current.into_bytes());
    }

    packets
}

/// Parses an incoming BEP 0014 `BT-SEARCH` UDP datagram, supporting single and multiple
/// `Infohash:` headers as well as case-insensitive header names.
pub fn parse_bt_search_packet(buf: &[u8]) -> Option<BTSearchAnnounce> {
    let text = std::str::from_utf8(buf).ok()?;
    let mut lines = text.lines();
    let first_line = lines.next()?.trim();

    let upper_first = first_line.to_ascii_uppercase();
    if !upper_first.starts_with("BT-SEARCH * HTTP/") {
        return None;
    }

    let mut port: Option<u16> = None;
    let mut cookie: Option<String> = None;
    let mut info_hashes: Vec<[u8; 20]> = Vec::new();

    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() {
            break;
        }
        let (k, v) = match line.split_once(':') {
            Some(pair) => (pair.0.trim(), pair.1.trim()),
            None => continue,
        };

        if k.eq_ignore_ascii_case("port") {
            if let Ok(parsed_port) = v.parse::<u16>() {
                if parsed_port > 0 {
                    port = Some(parsed_port);
                }
            }
        } else if k.eq_ignore_ascii_case("infohash") {
            if let Some(ih) = hex_decode(v) {
                if !info_hashes.contains(&ih) {
                    info_hashes.push(ih);
                }
            }
        } else if k.eq_ignore_ascii_case("cookie") {
            if !v.is_empty() {
                cookie = Some(v.to_string());
            }
        }
    }

    let port = port?;
    if info_hashes.is_empty() {
        return None;
    }

    Some(BTSearchAnnounce {
        port,
        info_hashes,
        cookie,
    })
}

/// Validates whether a UDP source IP is usable for LAN peer connection (rejecting unspecified,
/// broadcast, multicast, and scope-dependent IPv6 link-local `fe80::/10`).
/// Note: Loopback IS permitted once `cookie` self-filtering passes so two different BitTorrent
/// clients running on the same host (on different TCP ports) can discover each other via LPD.
fn is_valid_lpd_source_ip(ip: IpAddr) -> bool {
    match Peer::normalize_ip(ip) {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_broadcast() && !v4.is_multicast(),
        IpAddr::V6(v6) => {
            !v6.is_unspecified() && !v6.is_multicast() && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

/// Discovers active multicast-capable non-loopback network interface indices on Linux
/// via `/sys/class/net` so IPv6 multicast group joins succeed across all LAN interfaces.
fn discover_multicast_ifindices() -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut indices = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
            for entry in entries.flatten() {
                let path = entry.path();
                let flags = std::fs::read_to_string(path.join("flags"))
                    .ok()
                    .and_then(|s| {
                        let clean = s.trim().trim_start_matches("0x");
                        u32::from_str_radix(clean, 16).ok()
                    })
                    .unwrap_or(0);
                // IFF_UP = 0x1, IFF_LOOPBACK = 0x8, IFF_MULTICAST = 0x1000
                let is_up = (flags & 0x1) != 0;
                let is_loopback = (flags & 0x8) != 0;
                let is_multicast = (flags & 0x1000) != 0;
                if is_up && !is_loopback && is_multicast {
                    if let Some(idx) = std::fs::read_to_string(path.join("ifindex"))
                        .ok()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                        .filter(|&i| i > 0)
                    {
                        indices.push(idx);
                    }
                }
            }
        }
        indices
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

fn bind_lpd_socket_v4(bind_port: u16, multicast_group: &Ipv4Addr) -> std::io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = sock.set_reuse_address(true);
    #[cfg(all(
        unix,
        not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
    ))]
    let _ = sock.set_reuse_port(true);

    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, bind_port);
    sock.bind(&SocketAddr::V4(bind_addr).into())?;

    if multicast_group.is_multicast() {
        let _ = sock.join_multicast_v4(multicast_group, &Ipv4Addr::UNSPECIFIED);
        let _ = sock.set_multicast_ttl_v4(4);
        let _ = sock.set_multicast_loop_v4(true);
    }

    sock.set_nonblocking(true)?;
    let std_sock: std::net::UdpSocket = sock.into();
    UdpSocket::from_std(std_sock)
}

fn bind_lpd_socket_v6(
    bind_port: u16,
    multicast_group: &Ipv6Addr,
) -> std::io::Result<(UdpSocket, Vec<u32>)> {
    let sock = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = sock.set_only_v6(true);
    let _ = sock.set_reuse_address(true);
    #[cfg(all(
        unix,
        not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
    ))]
    let _ = sock.set_reuse_port(true);

    let bind_addr = SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, bind_port, 0, 0);
    sock.bind(&SocketAddr::V6(bind_addr).into())?;

    let ifindices = discover_multicast_ifindices();
    if multicast_group.is_multicast() {
        let mut joined_any = false;
        for &ifindex in &ifindices {
            if sock.join_multicast_v6(multicast_group, ifindex).is_ok() {
                joined_any = true;
            }
        }
        if !joined_any {
            let _ = sock.join_multicast_v6(multicast_group, 0);
        }
        if let Some(&primary_if) = ifindices.first() {
            let _ = sock.set_multicast_if_v6(primary_if);
        }
        let _ = sock.set_multicast_hops_v6(4);
        let _ = sock.set_multicast_loop_v6(true);
    }

    sock.set_nonblocking(true)?;
    let std_sock: std::net::UdpSocket = sock.into();
    Ok((UdpSocket::from_std(std_sock)?, ifindices))
}

struct RegisteredSwarm {
    info_hash_sha1: String,
    peer_tx: mpsc::Sender<Vec<Peer>>,
    stats_registry: Arc<StatsRegistry>,
    discovered_peers: HashSet<(IpAddr, u16)>,
    last_announced: Option<Instant>,
}

struct LPDInner {
    config: LPDConfig,
    cookie: String,
    socket_v4: Option<UdpSocket>,
    socket_v6: Option<UdpSocket>,
    v6_ifindices: Vec<u32>,
    swarms: Mutex<HashMap<[u8; 20], RegisteredSwarm>>,
    shutdown: Notify,
}

pub struct LPDNode {
    inner: Arc<LPDInner>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl LPDNode {
    pub fn shutdown(self) {
        self.inner.shutdown.notify_waiters();
        for t in self.tasks {
            t.abort();
        }
    }
}

#[derive(Clone)]
pub struct LPDHandle {
    inner: Arc<LPDInner>,
}

impl LPDService {
    pub async fn start(config: LPDConfig) -> std::io::Result<(LPDNode, LPDHandle)> {
        let socket_v4 = if config.enable_ipv4 {
            match bind_lpd_socket_v4(config.lpd_bind_port, config.multicast_v4.ip()) {
                Ok(s) => Some(s),
                Err(e) => {
                    warn!(
                        "Failed to bind IPv4 LPD socket on port {}: {}",
                        config.lpd_bind_port, e
                    );
                    None
                }
            }
        } else {
            None
        };

        let (socket_v6, v6_ifindices) = if config.enable_ipv6 {
            match bind_lpd_socket_v6(config.lpd_bind_port, config.multicast_v6.ip()) {
                Ok((s, ifs)) => (Some(s), ifs),
                Err(e) => {
                    debug!(
                        "IPv6 LPD multicast socket unavailable on port {}: {}",
                        config.lpd_bind_port, e
                    );
                    (None, Vec::new())
                }
            }
        } else {
            (None, Vec::new())
        };

        if socket_v4.is_none() && socket_v6.is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrNotAvailable,
                format!(
                    "Failed to bind either IPv4 or IPv6 LPD socket on UDP port {}",
                    config.lpd_bind_port
                ),
            ));
        }

        let inner = Arc::new(LPDInner {
            config,
            cookie: generate_session_cookie(),
            socket_v4,
            socket_v6,
            v6_ifindices,
            swarms: Mutex::new(HashMap::new()),
            shutdown: Notify::new(),
        });

        let mut tasks = Vec::new();

        // IPv4 multicast receive loop
        if inner.socket_v4.is_some() {
            let rx_inner = Arc::clone(&inner);
            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                let sock = rx_inner.socket_v4.as_ref().unwrap();
                loop {
                    tokio::select! {
                        _ = rx_inner.shutdown.notified() => break,
                        res = sock.recv_from(&mut buf) => {
                            if let Ok((len, from)) = res {
                                rx_inner.handle_incoming_datagram(&buf[..len], from).await;
                            }
                        }
                    }
                }
            }));
        }

        // IPv6 multicast receive loop
        if inner.socket_v6.is_some() {
            let rx_inner = Arc::clone(&inner);
            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                let sock = rx_inner.socket_v6.as_ref().unwrap();
                loop {
                    tokio::select! {
                        _ = rx_inner.shutdown.notified() => break,
                        res = sock.recv_from(&mut buf) => {
                            if let Ok((len, from)) = res {
                                rx_inner.handle_incoming_datagram(&buf[..len], from).await;
                            }
                        }
                    }
                }
            }));
        }

        // Periodic 5-minute batched multicast sweep across all active public torrents
        let sweep_inner = Arc::clone(&inner);
        tasks.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval(sweep_inner.config.announce_interval);
            interval.tick().await; // skip immediate tick (individual torrents announce on register)
            loop {
                tokio::select! {
                    _ = sweep_inner.shutdown.notified() => break,
                    _ = interval.tick() => {
                        sweep_inner.broadcast_all_swarms().await;
                    }
                }
            }
        }));

        let handle = LPDHandle {
            inner: Arc::clone(&inner),
        };
        let node = LPDNode { inner, tasks };
        Ok((node, handle))
    }
}

pub struct LPDService;

impl LPDHandle {
    /// Returns the local UDP port bound by the primary LPD socket (useful for tests using port `0`).
    pub fn local_port(&self) -> Option<u16> {
        self.inner
            .socket_v4
            .as_ref()
            .and_then(|s| s.local_addr().ok())
            .or_else(|| {
                self.inner
                    .socket_v6
                    .as_ref()
                    .and_then(|s| s.local_addr().ok())
            })
            .map(|a| a.port())
    }

    pub fn cookie(&self) -> &str {
        &self.inner.cookie
    }

    /// Registers a public torrent swarm for incoming and outgoing BEP 0014 LPD discovery.
    pub async fn register_swarm(
        &self,
        info_hash: [u8; 20],
        info_hash_sha1: String,
        peer_tx: mpsc::Sender<Vec<Peer>>,
        stats_registry: Arc<StatsRegistry>,
    ) {
        let mut swarms = self.inner.swarms.lock().await;
        match swarms.get_mut(&info_hash) {
            Some(existing) => {
                existing.peer_tx = peer_tx;
                existing.stats_registry = stats_registry;
            }
            None => {
                swarms.insert(
                    info_hash,
                    RegisteredSwarm {
                        info_hash_sha1,
                        peer_tx,
                        stats_registry,
                        discovered_peers: HashSet::new(),
                        last_announced: None,
                    },
                );
            }
        }
    }

    /// Unregisters a torrent swarm (on pause, removal, queue yield, or shutdown).
    pub async fn unregister_swarm(&self, info_hash: &[u8; 20]) {
        self.inner.swarms.lock().await.remove(info_hash);
    }

    /// Sends an immediate (rate-limited) dual-stack `BT-SEARCH` multicast announce for `info_hash`.
    pub async fn announce_swarm(&self, info_hash: [u8; 20]) {
        let interval_secs = self.inner.config.announce_interval.as_secs();
        let next_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + interval_secs;

        let should_send = {
            let mut swarms = self.inner.swarms.lock().await;
            let swarm = match swarms.get_mut(&info_hash) {
                Some(s) => s,
                None => return,
            };

            let recently_sent = swarm
                .last_announced
                .map(|t| t.elapsed() < MIN_TORRENT_ANNOUNCE_GAP)
                .unwrap_or(false);

            let peer_count = swarm.discovered_peers.len();
            swarm.stats_registry.update_tracker(
                &swarm.info_hash_sha1,
                "[LPD]",
                "Working",
                Some(peer_count),
                Some(interval_secs),
                Some(next_ts),
            );

            if recently_sent {
                false
            } else {
                swarm.last_announced = Some(Instant::now());
                true
            }
        };

        if should_send {
            self.inner.send_multicast_announces(&[info_hash]).await;
        }
    }
}

impl LPDInner {
    async fn broadcast_all_swarms(&self) {
        let interval_secs = self.config.announce_interval.as_secs();
        let next_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + interval_secs;

        let hashes: Vec<[u8; 20]> = {
            let mut swarms = self.swarms.lock().await;
            if swarms.is_empty() {
                return;
            }
            let now = Instant::now();
            for swarm in swarms.values_mut() {
                swarm.last_announced = Some(now);
                swarm.stats_registry.update_tracker(
                    &swarm.info_hash_sha1,
                    "[LPD]",
                    "Working",
                    Some(swarm.discovered_peers.len()),
                    Some(interval_secs),
                    Some(next_ts),
                );
            }
            swarms.keys().copied().collect()
        };

        self.send_multicast_announces(&hashes).await;
    }

    async fn send_multicast_announces(&self, info_hashes: &[[u8; 20]]) {
        if info_hashes.is_empty() || self.config.peer_listen_port == 0 {
            return;
        }

        if let Some(ref s4) = self.socket_v4 {
            let target = SocketAddr::V4(self.config.multicast_v4);
            let host_hdr = target.to_string();
            let packets = build_bt_search_packets(
                &host_hdr,
                self.config.peer_listen_port,
                &self.cookie,
                info_hashes,
            );
            for pkt in &packets {
                let _ = s4.send_to(pkt, target).await;
            }
        }

        if let Some(ref s6) = self.socket_v6 {
            let base_v6 = self.config.multicast_v6;
            let host_hdr = format!("[{}]:{}", base_v6.ip(), base_v6.port());
            let packets = build_bt_search_packets(
                &host_hdr,
                self.config.peer_listen_port,
                &self.cookie,
                info_hashes,
            );
            if self.v6_ifindices.is_empty() || !base_v6.ip().is_multicast() {
                let target = SocketAddr::V6(base_v6);
                for pkt in &packets {
                    let _ = s6.send_to(pkt, target).await;
                }
            } else {
                // Transmit over each active multicast interface scope so multi-homed hosts reach all LANs
                for &ifindex in &self.v6_ifindices {
                    let scoped = SocketAddr::V6(SocketAddrV6::new(
                        *base_v6.ip(),
                        base_v6.port(),
                        0,
                        ifindex,
                    ));
                    for pkt in &packets {
                        let _ = s6.send_to(pkt, scoped).await;
                    }
                }
            }
        }
    }

    async fn handle_incoming_datagram(&self, buf: &[u8], from: SocketAddr) {
        let announce = match parse_bt_search_packet(buf) {
            Some(a) => a,
            None => return,
        };

        // Filter out our own multicast loopback via BEP 0014 session cookie
        if announce.cookie.as_deref() == Some(self.cookie.as_str()) {
            return;
        }

        let peer_ip = Peer::normalize_ip(from.ip());
        if !is_valid_lpd_source_ip(peer_ip) {
            return;
        }
        if peer_ip.is_loopback() && announce.port == self.config.peer_listen_port {
            return;
        }

        let mut swarms = self.swarms.lock().await;
        for ih in announce.info_hashes {
            if let Some(swarm) = swarms.get_mut(&ih) {
                let is_new = swarm.discovered_peers.insert((peer_ip, announce.port));
                let total_discovered = swarm.discovered_peers.len();

                swarm.stats_registry.update_tracker(
                    &swarm.info_hash_sha1,
                    "[LPD]",
                    "Working",
                    Some(total_discovered),
                    None,
                    None,
                );

                if is_new {
                    info!(
                        "LPD discovered LAN peer {}:{} for swarm {}",
                        peer_ip, announce.port, swarm.info_hash_sha1
                    );
                }
                let _ = swarm.peer_tx.try_send(vec![Peer {
                    ip_addr: peer_ip,
                    port: announce.port,
                }]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{net::IpAddr, sync::Arc};

    use hydroxy_tracker::Peer;
    use tokio::net::UdpSocket;

    use crate::stats::stats_registry::StatsRegistry;

    use super::*;

    #[test]
    fn test_bep0014_bt_search_encode_and_parse_single_and_batched() {
        let ih1 = [0x12u8; 20];
        let ih2 = [0xABu8; 20];

        let packets = build_bt_search_packets(
            "239.192.152.143:6771",
            9999,
            "hydroxy-testcookie",
            &[ih1, ih2],
        );
        assert_eq!(packets.len(), 1);
        assert!(packets[0].len() <= MAX_LPD_PACKET_BYTES);

        let text = std::str::from_utf8(&packets[0]).unwrap();
        assert!(text.starts_with("BT-SEARCH * HTTP/1.1\r\n"));
        assert!(text.ends_with("\r\n\r\n"));

        let parsed = parse_bt_search_packet(&packets[0]).expect("valid BT-SEARCH packet");
        assert_eq!(parsed.port, 9999);
        assert_eq!(parsed.cookie.as_deref(), Some("hydroxy-testcookie"));
        assert_eq!(parsed.info_hashes, vec![ih1, ih2]);

        // Verify uppercase hex & case-insensitive headers from other clients (e.g. libtorrent/Transmission)
        let foreign = b"BT-SEARCH * HTTP/1.1\r\nHOST: [ff15::efc0:988f]:6771\r\nPORT: 51413\r\nINFOHASH: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\r\n\r\n";
        let parsed_foreign = parse_bt_search_packet(foreign).unwrap();
        assert_eq!(parsed_foreign.port, 51413);
        assert_eq!(parsed_foreign.cookie, None);
        assert_eq!(parsed_foreign.info_hashes, vec![[0xAAu8; 20]]);
    }

    #[test]
    fn test_bep0014_fragmentation_cap_1400_bytes() {
        // 40 distinct info_hashes -> must split into multiple <= 1400-byte UDP packets
        let hashes: Vec<[u8; 20]> = (0..40u8).map(|i| [i; 20]).collect();
        let packets = build_bt_search_packets("239.192.152.143:6771", 6881, "cookie123", &hashes);
        assert!(packets.len() >= 2);

        let mut roundtripped = Vec::new();
        for pkt in &packets {
            assert!(pkt.len() <= MAX_LPD_PACKET_BYTES);
            let parsed = parse_bt_search_packet(pkt).unwrap();
            roundtripped.extend(parsed.info_hashes);
        }
        assert_eq!(roundtripped, hashes);
    }

    #[tokio::test]
    async fn test_bep0014_end_to_end_peer_discovery_and_cookie_self_filter() {
        // Probe an available ephemeral port on 127.0.0.1 that both LPD instances can share via SO_REUSEPORT,
        // or direct-target node1's bound port so test works deterministically in any container/OS.
        let cfg1 = LPDConfig {
            peer_listen_port: 50001,
            lpd_bind_port: 0,
            enable_ipv4: true,
            enable_ipv6: false,
            multicast_v4: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            ..Default::default()
        };
        let (node1, handle1) = LPDService::start(cfg1).await.unwrap();
        let port1 = handle1.local_port().unwrap();

        let cfg2 = LPDConfig {
            peer_listen_port: 50002,
            lpd_bind_port: 0,
            enable_ipv4: true,
            enable_ipv6: false,
            // Point node2's announce target at node1's bound UDP socket
            multicast_v4: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port1),
            ..Default::default()
        };
        let (node2, handle2) = LPDService::start(cfg2).await.unwrap();

        let public_ih = [0x33u8; 20];
        let private_ih = [0x99u8; 20]; // Unregistered (e.g. BEP 0027 private torrent)
        let ih_sha1 = hex_encode(&public_ih);

        let stats1 = Arc::new(StatsRegistry::new());
        stats1.register_torrent(
            &ih_sha1,
            "ubuntu",
            "default",
            "",
            1,
            16384,
            16384,
            vec![],
            vec![],
        );

        let (peer_tx1, mut peer_rx1) = mpsc::channel(8);
        handle1
            .register_swarm(public_ih, ih_sha1.clone(), peer_tx1, Arc::clone(&stats1))
            .await;

        // 1. Self-cookie packet sent to node1 MUST be ignored
        let self_pkt = build_bt_search_packets(
            "239.192.152.143:6771",
            59999,
            handle1.cookie(),
            &[public_ih],
        );
        let raw_sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        raw_sender
            .send_to(&self_pkt[0], SocketAddrV4::new(Ipv4Addr::LOCALHOST, port1))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(peer_rx1.try_recv().is_err());

        // 2. Unregistered / private torrent info_hash from node2 MUST be ignored
        let stats2 = Arc::new(StatsRegistry::new());
        let (peer_tx2, _) = mpsc::channel(8);
        handle2
            .register_swarm(
                private_ih,
                hex_encode(&private_ih),
                peer_tx2.clone(),
                Arc::clone(&stats2),
            )
            .await;
        handle2.announce_swarm(private_ih).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(peer_rx1.try_recv().is_err());

        // 3. Matching public swarm announced by node2 -> node1 discovers 127.0.0.1:50002 & updates [LPD] stats!
        handle2
            .register_swarm(public_ih, ih_sha1.clone(), peer_tx2, stats2)
            .await;
        handle2.announce_swarm(public_ih).await;

        let discovered = tokio::time::timeout(Duration::from_millis(500), peer_rx1.recv())
            .await
            .expect("node1 should receive LPD peer")
            .expect("channel open");
        assert_eq!(
            discovered,
            vec![Peer {
                ip_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 50002,
            }]
        );

        let trackers = stats1.snapshot_trackers(&ih_sha1);
        let lpd_tr = trackers.iter().find(|t| t.url == "[LPD]").unwrap();
        assert_eq!(lpd_tr.status, "Working");
        assert_eq!(lpd_tr.peers, 1);

        node1.shutdown();
        node2.shutdown();
    }
}
