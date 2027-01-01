use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    net::UdpSocket,
    sync::{Mutex, RwLock, mpsc, oneshot},
};
use tracing::{debug, info, trace, warn};

use crate::{
    dht_store::{
        ERROR_INVALID_SIGNATURE, ERROR_VALUE_TOO_BIG, ITEM_EXPIRY, ItemStorage,
        MAX_DHT_STORE_VALUE_SIZE, MutableItem, StoredItem, immutable_target, mutable_target,
        verify_mutable_signature,
    },
    errors::DHTError,
    id::{
        NodeId, NodeInfo, compare_distance, generate_bep42_node_id, generate_random_id,
        is_bep42_exempt_ip, is_valid_bep42_node_id,
    },
    krpc::{KRPCMessage, QueryPayload, ResponsePayload, WantFlags},
    routing::RoutingTable,
    storage::PeerStorage,
    token::TokenManager,
};
use hydroxy_bencode::{decode::BencodedValue, encode::encode};

pub const DEFAULT_BOOTSTRAP_ROUTERS: &[&str] = &[
    // Router 1 => maintained by BitTorrent, Inc.
    "router.bittorrent.com:6881",
    // Router 2 => maintained by BitTorrent, Inc.
    "router.utorrent.com:6881",
    // Router 3 => maintained by libtorrent project (Arvid Norberg)
    "dht.libtorrent.org:25401",
    // Router 4 => maintained by Transmission Project
    "dht.transmissionbt.com:6881",
    // Router 5 => maintained by BitComet Project
    "router.bitcomet.com:6881",
    // Router 6 => maintained by Vuze Project
    "dht.aelitis.com:6881",
];

const DEFAULT_QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_LOOKUPS: usize = 4;
const LOOKUP_ALPHA: usize = 3;

#[derive(Debug, Clone)]
pub struct DHTConfig {
    pub bind_addr: SocketAddrV4,
    pub bind_addr_v6: Option<SocketAddrV6>,
    pub enable_ipv6: bool,
    /// BEP 0043: Advertise `"ro": 1` on outgoing queries so remote nodes do not
    /// add this node to their routing tables (defaults to `true` on mobile platforms).
    pub read_only: bool,
    /// BEP 0042: Enforce CRC32C IP-bound DHT Node ID verification for public peers
    /// and regenerate local Node ID once our external IP is confirmed.
    pub enforce_bep42: bool,
    pub local_id: Option<NodeId>,
    pub bootstrap_routers: Vec<String>,
    pub query_timeout: Duration,
}

impl Default for DHTConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
            bind_addr_v6: None,
            enable_ipv6: true,
            read_only: cfg!(any(target_os = "android", target_os = "ios")),
            enforce_bep42: true,
            local_id: None,
            bootstrap_routers: DEFAULT_BOOTSTRAP_ROUTERS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            query_timeout: DEFAULT_QUERY_TIMEOUT,
        }
    }
}

pub struct DHTNode {
    inner: Arc<DHTInner>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    recv_handles: Vec<tokio::task::JoinHandle<()>>,
}

pub struct DHTInner {
    local_id: std::sync::RwLock<NodeId>,
    socket_v4: Option<Arc<UdpSocket>>,
    socket_v6: Option<Arc<UdpSocket>>,
    v6_is_dual_stack: bool,
    routing_table_v4: RwLock<RoutingTable>,
    routing_table_v6: RwLock<RoutingTable>,
    token_manager: RwLock<TokenManager>,
    peer_storage: RwLock<PeerStorage>,
    item_storage: RwLock<ItemStorage>,
    pending_queries: Mutex<HashMap<Vec<u8>, (oneshot::Sender<KRPCMessage>, Instant)>>,
    external_ip_votes: Mutex<HashMap<IpAddr, usize>>,
    tx_counter: AtomicU32,
    config: DHTConfig,
}

#[derive(Clone)]
pub struct DHTHandle {
    inner: Arc<DHTInner>,
}

/// BEP 0051: Parsed result of a `sample_infohashes` RPC query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleInfoHashesResult {
    pub responder_id: NodeId,
    pub interval: u64,
    pub total_stored: u64,
    pub samples: Vec<NodeId>,
    pub nodes: Vec<NodeInfo>,
    pub nodes6: Vec<NodeInfo>,
}

impl DHTNode {
    pub async fn start(config: DHTConfig) -> Result<(Self, DHTHandle), DHTError> {
        let local_id = config.local_id.unwrap_or_else(generate_random_id);

        let mut socket_v4: Option<Arc<UdpSocket>> = None;
        let mut socket_v6: Option<Arc<UdpSocket>> = None;
        let mut v6_is_dual_stack = false;

        if config.enable_ipv6 {
            if let Some(explicit_v6) = config.bind_addr_v6 {
                let s6 = UdpSocket::bind(explicit_v6).await?;
                socket_v6 = Some(Arc::new(s6));
                if !config.bind_addr.ip().is_unspecified() || config.bind_addr.port() != 0 {
                    if let Ok(s4) = UdpSocket::bind(config.bind_addr).await {
                        socket_v4 = Some(Arc::new(s4));
                    }
                }
            } else if config.bind_addr.ip().is_unspecified() {
                // Wildcard dual-stack bind (works on IPv4-only, Dual-Stack, and IPv6-only hosts)
                let target_v6 =
                    SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, config.bind_addr.port(), 0, 0);
                match UdpSocket::bind(target_v6).await {
                    Ok(s6) => {
                        let bound_port = s6.local_addr()?.port();
                        socket_v6 = Some(Arc::new(s6));
                        let target_v4 = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, bound_port);
                        match UdpSocket::bind(target_v4).await {
                            Ok(s4) => {
                                socket_v4 = Some(Arc::new(s4));
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                                // Linux `IPV6_V6ONLY = 0`: `[::]:port` is already dual-stack
                                v6_is_dual_stack = true;
                            }
                            Err(_) => {
                                // Pure IPv6-only system where IPv4 is unavailable
                            }
                        }
                    }
                    Err(_) => {
                        // IPv6 disabled in kernel: fall back to IPv4 socket
                        let s4 = UdpSocket::bind(config.bind_addr).await?;
                        socket_v4 = Some(Arc::new(s4));
                    }
                }
            } else {
                // Explicit non-wildcard IPv4 bind (e.g., `127.0.0.1:0` in local tests)
                let s4 = UdpSocket::bind(config.bind_addr).await?;
                socket_v4 = Some(Arc::new(s4));
            }
        } else {
            let s4 = UdpSocket::bind(config.bind_addr).await?;
            socket_v4 = Some(Arc::new(s4));
        }

        if socket_v4.is_none() && socket_v6.is_none() {
            return Err(DHTError::Io(std::io::Error::new(
                std::io::ErrorKind::AddrNotAvailable,
                "Failed to bind any UDP socket for DHT",
            )));
        }

        let inner = Arc::new(DHTInner {
            local_id: std::sync::RwLock::new(local_id),
            socket_v4: socket_v4.clone(),
            socket_v6: socket_v6.clone(),
            v6_is_dual_stack,
            routing_table_v4: RwLock::new(RoutingTable::new(local_id)),
            routing_table_v6: RwLock::new(RoutingTable::new(local_id)),
            token_manager: RwLock::new(TokenManager::new()),
            peer_storage: RwLock::new(PeerStorage::new()),
            item_storage: RwLock::new(ItemStorage::new()),
            pending_queries: Mutex::new(HashMap::new()),
            external_ip_votes: Mutex::new(HashMap::new()),
            tx_counter: AtomicU32::new(1),
            config: config.clone(),
        });

        if let Ok(local_addr) = inner.primary_local_addr() {
            info!(
                "DHT node started on {} (dual_stack_v6={}) with node ID: {:02x?}",
                local_addr,
                socket_v6.is_some(),
                &local_id[..4]
            );
        }

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let mut recv_handles = Vec::new();

        if let Some(s4) = socket_v4 {
            let recv_inner = Arc::clone(&inner);
            recv_handles.push(tokio::spawn(async move {
                Self::receive_loop(recv_inner, s4).await;
            }));
        }
        if let Some(s6) = socket_v6 {
            let recv_inner = Arc::clone(&inner);
            recv_handles.push(tokio::spawn(async move {
                Self::receive_loop(recv_inner, s6).await;
            }));
        }

        let maint_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            Self::maintenance_loop(maint_inner, shutdown_rx).await;
        });

        let handle = DHTHandle {
            inner: Arc::clone(&inner),
        };

        // Trigger initial bootstrap in the background
        let boot_handle = handle.clone();
        tokio::spawn(async move {
            boot_handle.bootstrap().await;
        });

        Ok((
            DHTNode {
                inner,
                shutdown_tx: Some(shutdown_tx),
                recv_handles,
            },
            handle,
        ))
    }

    pub fn handle(&self) -> DHTHandle {
        DHTHandle {
            inner: Arc::clone(&self.inner),
        }
    }

    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        for handle in self.recv_handles.drain(..) {
            handle.abort();
        }
    }

    async fn receive_loop(inner: Arc<DHTInner>, sock: Arc<UdpSocket>) {
        let mut buf = [0u8; 4096];

        loop {
            let (len, raw_src) = match sock.recv_from(&mut buf).await {
                Ok(res) => res,
                Err(e) => {
                    trace!("DHT socket recv error: {}", e);
                    break;
                }
            };

            let src_addr = match raw_src {
                SocketAddr::V4(v4) => SocketAddr::V4(v4),
                SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
                    Some(mapped_v4) => SocketAddr::V4(SocketAddrV4::new(mapped_v4, v6.port())),
                    None => SocketAddr::V6(v6),
                },
            };

            let msg = match KRPCMessage::from_bytes(&buf[..len]) {
                Ok(m) => m,
                Err(e) => {
                    trace!("Failed to parse KRPC message from {}: {}", src_addr, e);
                    continue;
                }
            };

            match msg {
                KRPCMessage::Query {
                    transaction_id,
                    query,
                    read_only,
                } => {
                    let inner_clone = Arc::clone(&inner);
                    tokio::spawn(async move {
                        inner_clone
                            .handle_query(transaction_id, query, read_only, src_addr)
                            .await;
                    });
                }
                KRPCMessage::Response {
                    ref transaction_id, ..
                }
                | KRPCMessage::Error {
                    ref transaction_id, ..
                } => {
                    let mut pending = inner.pending_queries.lock().await;
                    if let Some((tx, _)) = pending.remove(transaction_id) {
                        let _ = tx.send(msg);
                    }
                }
            }
        }
    }

    async fn maintenance_loop(inner: Arc<DHTInner>, mut shutdown_rx: oneshot::Receiver<()>) {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await; // skip immediate tick at t=0s since start() spawns initial bootstrap

        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    info!("DHT node received shutdown signal");
                    break;
                }
                _ = interval.tick() => {
                    // Prune timed-out pending queries
                    {
                        let mut pending = inner.pending_queries.lock().await;
                        let now = Instant::now();
                        pending.retain(|_, (_, created)| now.duration_since(*created) < inner.config.query_timeout);
                    }

                    // Rotate token secret if needed
                    {
                        let mut tokens = inner.token_manager.write().await;
                        tokens.maybe_rotate();
                    }

                    // Prune expired peers & BEP 0044 stored items
                    {
                        let mut storage = inner.peer_storage.write().await;
                        storage.prune_expired(Duration::from_secs(30 * 60));
                    }
                    {
                        let mut items = inner.item_storage.write().await;
                        items.prune_expired(ITEM_EXPIRY);
                    }

                    // Refresh stale buckets in both IPv4 and IPv6 routing tables
                    let stale_v4 = inner.routing_table_v4.read().await.stale_buckets(Duration::from_secs(15 * 60));
                    for target in stale_v4 {
                        let h = DHTHandle { inner: Arc::clone(&inner) };
                        tokio::spawn(async move {
                            let _ = h.find_closest_nodes_for_family(target, false).await;
                        });
                    }

                    let stale_v6 = inner.routing_table_v6.read().await.stale_buckets(Duration::from_secs(15 * 60));
                    for target in stale_v6 {
                        let h = DHTHandle { inner: Arc::clone(&inner) };
                        tokio::spawn(async move {
                            let _ = h.find_closest_nodes_for_family(target, true).await;
                        });
                    }

                    // Re-bootstrap if combined good node count is low
                    let good_count = inner.routing_table_v4.read().await.good_nodes()
                        + inner.routing_table_v6.read().await.good_nodes();

                    if good_count < 8 {
                        let h = DHTHandle { inner: Arc::clone(&inner) };
                        tokio::spawn(async move {
                            h.bootstrap().await;
                        });
                    }
                }
            }
        }
    }
}

impl DHTHandle {
    pub fn local_id(&self) -> NodeId {
        self.inner.current_local_id()
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.primary_local_addr()
    }

    /// Returns total and good node counts combined across IPv4 and IPv6 Kademlia routing tables.
    pub async fn routing_table_size(&self) -> (usize, usize) {
        let (t4, g4) = {
            let rt4 = self.inner.routing_table_v4.read().await;
            (rt4.total_nodes(), rt4.good_nodes())
        };
        let (t6, g6) = {
            let rt6 = self.inner.routing_table_v6.read().await;
            (rt6.total_nodes(), rt6.good_nodes())
        };
        (t4 + t6, g4 + g6)
    }

    /// Perform a ping query to a target IPv4 or IPv6 DHT node.
    pub async fn ping(&self, target: SocketAddr) -> Result<NodeId, DHTError> {
        let query = QueryPayload::Ping {
            id: self.inner.current_local_id(),
        };
        let resp = self.send_query(target, query).await?;
        match resp {
            ResponsePayload::Ping { id } | ResponsePayload::AnnouncePeer { id } => Ok(id),
            _ => Err(DHTError::Protocol("Unexpected response to ping".into())),
        }
    }

    /// Perform a `find_node` query to a target node requesting the specified address families (`want`).
    pub async fn find_node_ext(
        &self,
        target_addr: SocketAddr,
        target_id: NodeId,
        want: WantFlags,
    ) -> Result<(Vec<NodeInfo>, Vec<NodeInfo>), DHTError> {
        let query = QueryPayload::FindNode {
            id: self.inner.current_local_id(),
            target: target_id,
            want,
        };
        let resp = self.send_query(target_addr, query).await?;
        match resp {
            ResponsePayload::FindNode { nodes, nodes6, .. } => Ok((nodes, nodes6)),
            _ => Err(DHTError::Protocol(
                "Unexpected response to find_node".into(),
            )),
        }
    }

    /// Perform a `find_node` query returning all discovered nodes matching the target's family or requested `want`.
    pub async fn find_node(
        &self,
        target_addr: SocketAddr,
        target_id: NodeId,
    ) -> Result<Vec<NodeInfo>, DHTError> {
        let want = self.inner.default_want_flags();
        let (mut n4, mut n6) = self.find_node_ext(target_addr, target_id, want).await?;
        n4.append(&mut n6);
        Ok(n4)
    }

    /// Send a low-level KRPC query to a node (IPv4 or IPv6) and await its response.
    async fn send_query(
        &self,
        target: SocketAddr,
        query: QueryPayload,
    ) -> Result<ResponsePayload, DHTError> {
        let tx_id = self.inner.next_transaction_id();
        let (rx_tx, rx) = oneshot::channel();

        {
            let mut pending = self.inner.pending_queries.lock().await;
            pending.insert(tx_id.clone(), (rx_tx, Instant::now()));
        }

        let msg = KRPCMessage::Query {
            transaction_id: tx_id.clone(),
            query,
            read_only: self.inner.config.read_only,
        };
        let bytes = msg.to_bytes();

        if let Err(e) = self.inner.send_packet(&bytes, target).await {
            let mut pending = self.inner.pending_queries.lock().await;
            pending.remove(&tx_id);
            return Err(DHTError::Io(e));
        }

        let res = tokio::time::timeout(self.inner.config.query_timeout, rx).await;

        match res {
            Ok(Ok(KRPCMessage::Response {
                response,
                requester_ip,
                ..
            })) => {
                if let Some(reported) = requester_ip {
                    self.inner.observe_external_ip(reported.ip()).await;
                }
                let node_id = match &response {
                    ResponsePayload::Ping { id } => *id,
                    ResponsePayload::FindNode { id, .. } => *id,
                    ResponsePayload::GetPeers { id, .. } => *id,
                    ResponsePayload::AnnouncePeer { id } => *id,
                    ResponsePayload::SampleInfoHashes { id, .. } => *id,
                    ResponsePayload::GetItem { id, .. } => *id,
                };
                self.inner.record_node_success(&node_id, target).await;
                Ok(response)
            }
            Ok(Ok(KRPCMessage::Error { code, message, .. })) => {
                self.inner.record_node_failure(&target).await;
                Err(DHTError::KrpcError { code, message })
            }
            Ok(Err(_)) => {
                self.inner.record_node_failure(&target).await;
                Err(DHTError::ChannelClosed)
            }
            Err(_) => {
                let mut pending = self.inner.pending_queries.lock().await;
                pending.remove(&tx_id);
                self.inner.record_node_failure(&target).await;
                Err(DHTError::Timeout(tx_id))
            }
            _ => Err(DHTError::Protocol("Invalid response message type".into())),
        }
    }

    /// Bootstrap the DHT (both IPv4 and IPv6 tables when available) using BEP 0005 + BEP 0032 `want`.
    pub async fn bootstrap(&self) {
        info!("Starting DHT bootstrap...");
        let mut router_addrs = Vec::new();

        for router in &self.inner.config.bootstrap_routers {
            match tokio::net::lookup_host(router).await {
                Ok(addrs) => {
                    for addr in addrs {
                        if (addr.is_ipv4() && self.inner.can_send_v4())
                            || (addr.is_ipv6() && self.inner.can_send_v6())
                        {
                            router_addrs.push(addr);
                        }
                    }
                }
                Err(e) => {
                    trace!("Failed to resolve DHT bootstrap router {}: {}", router, e);
                }
            }
        }

        if router_addrs.is_empty() {
            warn!("DHT bootstrap: no router addresses could be resolved");
            return;
        }

        info!(
            "Resolved {} DHT bootstrap router endpoints",
            router_addrs.len()
        );

        let my_id = self.inner.current_local_id();
        let want = self.inner.default_want_flags();
        let mut boot_tasks = Vec::with_capacity(router_addrs.len());
        for addr in router_addrs {
            let h = self.clone();
            boot_tasks.push(async move { h.find_node_ext(addr, my_id, want).await });
        }

        let results = futures_util_join_all(boot_tasks).await;
        for res in results {
            if let Ok((nodes4, nodes6)) = res {
                for node in nodes4.into_iter().chain(nodes6.into_iter()) {
                    self.inner.inject_discovered_node(node).await;
                }
            }
        }

        // Expand neighbor buckets in both IPv4 and IPv6 routing tables concurrently
        tokio::join!(
            self.find_closest_nodes_for_family(my_id, false),
            self.find_closest_nodes_for_family(my_id, true),
        );

        let (total, good) = self.routing_table_size().await;
        info!(
            "DHT bootstrap completed: {} nodes discovered ({} good)",
            total, good
        );
    }

    /// Iterative Kademlia lookup across both IPv4 and IPv6 routing tables.
    pub async fn find_closest_nodes(&self, target_id: NodeId) -> Vec<NodeInfo> {
        let (mut v4, mut v6) = tokio::join!(
            self.find_closest_nodes_for_family(target_id, false),
            self.find_closest_nodes_for_family(target_id, true),
        );
        v4.append(&mut v6);
        v4
    }

    async fn find_closest_nodes_for_family(
        &self,
        target_id: NodeId,
        ipv6_family: bool,
    ) -> Vec<NodeInfo> {
        if ipv6_family && !self.inner.can_send_v6() {
            return Vec::new();
        }
        if !ipv6_family && !self.inner.can_send_v4() {
            return Vec::new();
        }

        let initial_nodes = if ipv6_family {
            self.inner
                .routing_table_v6
                .read()
                .await
                .closest_nodes(&target_id, 8)
        } else {
            self.inner
                .routing_table_v4
                .read()
                .await
                .closest_nodes(&target_id, 8)
        };

        if initial_nodes.is_empty() {
            return Vec::new();
        }

        let want = self.inner.default_want_flags();
        let mut queried: HashSet<SocketAddr> = HashSet::new();
        let mut candidates = initial_nodes;

        for _ in 0..8 {
            candidates.sort_by(|a, b| compare_distance(&target_id, &a.id, &b.id));

            let to_query: Vec<NodeInfo> = candidates
                .iter()
                .filter(|n| !queried.contains(&n.addr))
                .take(LOOKUP_ALPHA)
                .copied()
                .collect();

            if to_query.is_empty() {
                break;
            }

            let mut tasks = Vec::new();
            for node in to_query {
                queried.insert(node.addr);
                let h = self.clone();
                tasks.push(async move { h.find_node_ext(node.addr, target_id, want).await });
            }

            let results = futures_util_join_all(tasks).await;
            let mut added_any = false;

            for res in results {
                if let Ok((nodes4, nodes6)) = res {
                    for node in nodes4.into_iter().chain(nodes6.into_iter()) {
                        if node.id == self.inner.current_local_id() {
                            continue;
                        }
                        self.inner.inject_discovered_node(node).await;
                        if node.addr.is_ipv6() == ipv6_family
                            && !queried.contains(&node.addr)
                            && !candidates.iter().any(|c| c.addr == node.addr)
                        {
                            candidates.push(node);
                            added_any = true;
                        }
                    }
                }
            }

            if !added_any {
                break;
            }
        }

        candidates.sort_by(|a, b| compare_distance(&target_id, &a.id, &b.id));
        candidates.truncate(8);
        candidates
    }

    /// Stream IPv4 (`6-byte`) and IPv6 (`18-byte`) peers discovered via DHT for `info_hash` (BEP 0005 + BEP 0032).
    pub async fn get_peers(
        &self,
        info_hash: NodeId,
        peer_tx: mpsc::Sender<SocketAddr>,
    ) -> Vec<(NodeInfo, Vec<u8>)> {
        let shared_known = Arc::new(Mutex::new(HashSet::<SocketAddr>::new()));
        let (mut tokens4, mut tokens6) = tokio::join!(
            self.get_peers_for_family(info_hash, false, peer_tx.clone(), Arc::clone(&shared_known)),
            self.get_peers_for_family(info_hash, true, peer_tx, shared_known),
        );
        tokens4.append(&mut tokens6);
        tokens4
    }

    async fn get_peers_for_family(
        &self,
        info_hash: NodeId,
        ipv6_family: bool,
        peer_tx: mpsc::Sender<SocketAddr>,
        known_peers: Arc<Mutex<HashSet<SocketAddr>>>,
    ) -> Vec<(NodeInfo, Vec<u8>)> {
        if ipv6_family && !self.inner.can_send_v6() {
            return Vec::new();
        }
        if !ipv6_family && !self.inner.can_send_v4() {
            return Vec::new();
        }

        let initial_nodes = if ipv6_family {
            self.inner
                .routing_table_v6
                .read()
                .await
                .closest_nodes(&info_hash, 8)
        } else {
            self.inner
                .routing_table_v4
                .read()
                .await
                .closest_nodes(&info_hash, 8)
        };

        if initial_nodes.is_empty() {
            return Vec::new();
        }

        let want = self.inner.default_want_flags();
        let mut queried: HashSet<SocketAddr> = HashSet::new();
        let mut candidates = initial_nodes;
        let mut token_map: HashMap<SocketAddr, (NodeInfo, Vec<u8>)> = HashMap::new();

        for _ in 0..10 {
            candidates.sort_by(|a, b| compare_distance(&info_hash, &a.id, &b.id));

            let to_query: Vec<NodeInfo> = candidates
                .iter()
                .filter(|n| !queried.contains(&n.addr))
                .take(MAX_CONCURRENT_LOOKUPS)
                .copied()
                .collect();

            if to_query.is_empty() {
                break;
            }

            let mut tasks = Vec::new();
            for node in to_query {
                queried.insert(node.addr);
                let h = self.clone();
                let my_id = self.inner.current_local_id();
                tasks.push(async move {
                    let q = QueryPayload::GetPeers {
                        id: my_id,
                        info_hash,
                        want,
                    };
                    let resp = h.send_query(node.addr, q).await;
                    (node, resp)
                });
            }

            let results = futures_util_join_all(tasks).await;

            for (node, res) in results {
                if let Ok(ResponsePayload::GetPeers {
                    id: resp_id,
                    token,
                    peers,
                    nodes,
                    nodes6,
                }) = res
                {
                    token_map.insert(node.addr, (NodeInfo::new(resp_id, node.addr), token));

                    for peer in peers {
                        let is_new = known_peers.lock().await.insert(peer);
                        if is_new {
                            let _ = peer_tx.send(peer).await;
                        }
                    }

                    for closer_node in nodes.into_iter().chain(nodes6.into_iter()) {
                        if closer_node.id == self.inner.current_local_id() {
                            continue;
                        }
                        self.inner.inject_discovered_node(closer_node).await;
                        if closer_node.addr.is_ipv6() == ipv6_family
                            && !queried.contains(&closer_node.addr)
                            && !candidates.iter().any(|c| c.addr == closer_node.addr)
                        {
                            candidates.push(closer_node);
                        }
                    }
                }
            }
        }

        token_map.into_values().collect()
    }

    /// Announce peer presence for `info_hash` to the closest DHT nodes (IPv4 and/or IPv6) while streaming discovered peers.
    pub async fn announce_peer_streaming(
        &self,
        info_hash: NodeId,
        port: u16,
        implied_port: bool,
        peer_tx: mpsc::Sender<SocketAddr>,
    ) -> usize {
        let nodes_with_tokens = self.get_peers(info_hash, peer_tx).await;

        let mut successful = 0;
        let mut tasks = Vec::new();

        for (node, token) in nodes_with_tokens {
            let h = self.clone();
            let my_id = self.inner.current_local_id();
            tasks.push(async move {
                let query = QueryPayload::AnnouncePeer {
                    id: my_id,
                    info_hash,
                    port,
                    token,
                    implied_port,
                };
                h.send_query(node.addr, query).await
            });
        }

        let results = futures_util_join_all(tasks).await;
        for res in results {
            if let Ok(ResponsePayload::AnnouncePeer { .. } | ResponsePayload::Ping { .. }) = res {
                successful += 1;
            }
        }

        info!(
            "Announced to {} DHT nodes for {:02x?}",
            successful,
            &info_hash[..4]
        );
        successful
    }

    /// Announce peer presence for `info_hash` to the closest DHT nodes.
    pub async fn announce_peer(&self, info_hash: NodeId, port: u16, implied_port: bool) -> usize {
        let (dummy_tx, _) = mpsc::channel(1);
        self.announce_peer_streaming(info_hash, port, implied_port, dummy_tx)
            .await
    }

    /// BEP 0051: Send a `sample_infohashes` query with explicit `want` flags.
    pub async fn sample_infohashes_ext(
        &self,
        target_addr: SocketAddr,
        target_id: NodeId,
        want: WantFlags,
    ) -> Result<SampleInfoHashesResult, DHTError> {
        let query = QueryPayload::SampleInfoHashes {
            id: self.inner.current_local_id(),
            target: target_id,
            want,
        };
        let resp = self.send_query(target_addr, query).await?;
        match resp {
            ResponsePayload::SampleInfoHashes {
                id,
                interval,
                nodes,
                nodes6,
                num,
                samples,
            } => Ok(SampleInfoHashesResult {
                responder_id: id,
                interval,
                total_stored: num,
                samples,
                nodes,
                nodes6,
            }),
            _ => Err(DHTError::Protocol(
                "Unexpected response to sample_infohashes".into(),
            )),
        }
    }

    /// BEP 0051: Send a `sample_infohashes` query using our default dual-stack `want` flags.
    pub async fn sample_infohashes(
        &self,
        target_addr: SocketAddr,
        target_id: NodeId,
    ) -> Result<SampleInfoHashesResult, DHTError> {
        let want = self.inner.default_want_flags();
        self.sample_infohashes_ext(target_addr, target_id, want)
            .await
    }

    /// BEP 0051: Performs a bounded infohash-indexing crawl across known routing-table nodes,
    /// querying each unique node at most once and returning deduplicated discovered infohashes.
    pub async fn discover_infohashes(
        &self,
        seed_target: NodeId,
        max_queries: usize,
    ) -> Vec<NodeId> {
        if max_queries == 0 {
            return Vec::new();
        }
        let mut candidates = self
            .inner
            .routing_table_v4
            .read()
            .await
            .closest_nodes(&seed_target, 16);
        candidates.extend(
            self.inner
                .routing_table_v6
                .read()
                .await
                .closest_nodes(&seed_target, 16),
        );

        let mut queried: HashSet<SocketAddr> = HashSet::new();
        let mut discovered: HashSet<NodeId> = HashSet::new();
        let mut queries_sent = 0usize;

        while queries_sent < max_queries {
            let next_batch: Vec<NodeInfo> = candidates
                .iter()
                .filter(|n| !queried.contains(&n.addr))
                .take(LOOKUP_ALPHA.min(max_queries - queries_sent))
                .copied()
                .collect();
            if next_batch.is_empty() {
                break;
            }

            let mut tasks = Vec::with_capacity(next_batch.len());
            for node in next_batch {
                queried.insert(node.addr);
                queries_sent += 1;
                let h = self.clone();
                tasks.push(async move { h.sample_infohashes(node.addr, seed_target).await });
            }

            let results = futures_util_join_all(tasks).await;
            for res in results {
                if let Ok(sample_res) = res {
                    for ih in sample_res.samples {
                        discovered.insert(ih);
                    }
                    for n in sample_res
                        .nodes
                        .into_iter()
                        .chain(sample_res.nodes6.into_iter())
                    {
                        if n.id == self.inner.current_local_id() {
                            continue;
                        }
                        self.inner.inject_discovered_node(n).await;
                        if !queried.contains(&n.addr)
                            && !candidates.iter().any(|c| c.addr == n.addr)
                        {
                            candidates.push(n);
                        }
                    }
                }
            }
        }

        discovered.into_iter().collect()
    }

    /// Internal BEP 0044 iterative `get` lookup returning collected `(node, token)` pairs
    /// and all raw `GetItem` responses carrying data.
    async fn lookup_item_raw(
        &self,
        target: NodeId,
        seq_filter: Option<i64>,
    ) -> (
        Vec<(NodeInfo, Vec<u8>)>,
        Vec<(
            Option<BencodedValue>,
            Option<[u8; 32]>,
            Option<[u8; 64]>,
            Option<i64>,
        )>,
    ) {
        let mut candidates = self
            .inner
            .routing_table_v4
            .read()
            .await
            .closest_nodes(&target, 8);
        candidates.extend(
            self.inner
                .routing_table_v6
                .read()
                .await
                .closest_nodes(&target, 8),
        );
        if candidates.is_empty() {
            return (Vec::new(), Vec::new());
        }

        let want = self.inner.default_want_flags();
        let mut queried: HashSet<SocketAddr> = HashSet::new();
        let mut token_map: HashMap<SocketAddr, (NodeInfo, Vec<u8>)> = HashMap::new();
        let mut found_items = Vec::new();

        for _ in 0..8 {
            candidates.sort_by(|a, b| compare_distance(&target, &a.id, &b.id));
            let to_query: Vec<NodeInfo> = candidates
                .iter()
                .filter(|n| !queried.contains(&n.addr))
                .take(MAX_CONCURRENT_LOOKUPS)
                .copied()
                .collect();
            if to_query.is_empty() {
                break;
            }

            let mut tasks = Vec::with_capacity(to_query.len());
            for node in to_query {
                queried.insert(node.addr);
                let h = self.clone();
                let my_id = self.inner.current_local_id();
                tasks.push(async move {
                    let q = QueryPayload::GetItem {
                        id: my_id,
                        target,
                        seq: seq_filter,
                        want,
                    };
                    let resp = h.send_query(node.addr, q).await;
                    (node, resp)
                });
            }

            let results = futures_util_join_all(tasks).await;
            for (node, res) in results {
                match res {
                    Ok(ResponsePayload::GetItem {
                        id: resp_id,
                        token,
                        nodes,
                        nodes6,
                        value,
                        public_key,
                        signature,
                        seq,
                    }) => {
                        if !token.is_empty() {
                            token_map.insert(node.addr, (NodeInfo::new(resp_id, node.addr), token));
                        }
                        found_items.push((value, public_key, signature, seq));
                        for closer in nodes.into_iter().chain(nodes6.into_iter()) {
                            if closer.id == self.inner.current_local_id() {
                                continue;
                            }
                            self.inner.inject_discovered_node(closer).await;
                            if !queried.contains(&closer.addr)
                                && !candidates.iter().any(|c| c.addr == closer.addr)
                            {
                                candidates.push(closer);
                            }
                        }
                    }
                    // Per BEP 0044, a `get` response without an item has `{id, token, nodes}` —
                    // wire-identical to an empty-peers `GetPeers` response.
                    Ok(ResponsePayload::GetPeers {
                        id: resp_id,
                        token,
                        nodes,
                        nodes6,
                        ..
                    }) => {
                        if !token.is_empty() {
                            token_map.insert(node.addr, (NodeInfo::new(resp_id, node.addr), token));
                        }
                        for closer in nodes.into_iter().chain(nodes6.into_iter()) {
                            if closer.id == self.inner.current_local_id() {
                                continue;
                            }
                            self.inner.inject_discovered_node(closer).await;
                            if !queried.contains(&closer.addr)
                                && !candidates.iter().any(|c| c.addr == closer.addr)
                            {
                                candidates.push(closer);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut tokens: Vec<(NodeInfo, Vec<u8>)> = token_map.into_values().collect();
        tokens.sort_by(|a, b| compare_distance(&target, &a.0.id, &b.0.id));
        tokens.truncate(8);
        (tokens, found_items)
    }

    /// BEP 0044: Fetches and verifies an immutable item (`SHA-1(bencode(v)) == target`).
    pub async fn get_immutable(&self, target: NodeId) -> Option<BencodedValue> {
        let (_, items) = self.lookup_item_raw(target, None).await;
        for (val_opt, _, _, _) in items {
            if let Some(val) = val_opt {
                if immutable_target(&val) == target {
                    return Some(val);
                }
            }
        }
        None
    }

    /// BEP 0044: Stores an immutable item on the closest DHT nodes, returning `(target, stored_count)`.
    pub async fn put_immutable(&self, value: BencodedValue) -> Result<(NodeId, usize), DHTError> {
        if encode(&value).len() > MAX_DHT_STORE_VALUE_SIZE {
            return Err(DHTError::KrpcError {
                code: ERROR_VALUE_TOO_BIG,
                message: "message (v field) too big".to_string(),
            });
        }
        let target = immutable_target(&value);
        let (nodes_with_tokens, _) = self.lookup_item_raw(target, None).await;

        let mut tasks = Vec::with_capacity(nodes_with_tokens.len());
        for (node, token) in nodes_with_tokens {
            let h = self.clone();
            let my_id = self.inner.current_local_id();
            let val_clone = value.clone();
            tasks.push(async move {
                let q = QueryPayload::PutItem {
                    id: my_id,
                    token,
                    value: val_clone,
                    public_key: None,
                    signature: None,
                    seq: None,
                    salt: None,
                    cas: None,
                };
                h.send_query(node.addr, q).await
            });
        }

        let results = futures_util_join_all(tasks).await;
        let stored = results.into_iter().filter(|r| r.is_ok()).count();
        Ok((target, stored))
    }

    /// BEP 0044: Fetches and verifies the highest-sequence mutable item for `(public_key, salt)`.
    pub async fn get_mutable(
        &self,
        public_key: [u8; 32],
        salt: &[u8],
        min_seq: Option<i64>,
    ) -> Option<MutableItem> {
        let target = mutable_target(&public_key, salt);
        let (_, items) = self.lookup_item_raw(target, min_seq).await;

        let mut best: Option<MutableItem> = None;
        for (val_opt, k_opt, sig_opt, seq_opt) in items {
            let (Some(val), Some(k), Some(sig), Some(seq)) = (val_opt, k_opt, sig_opt, seq_opt)
            else {
                continue;
            };
            if k != public_key {
                continue;
            }
            if !verify_mutable_signature(&k, &sig, salt, seq, &val) {
                continue;
            }
            let is_newer = best.as_ref().map(|b| seq > b.seq).unwrap_or(true);
            if is_newer {
                best = Some(MutableItem {
                    public_key: k,
                    signature: sig,
                    seq,
                    salt: salt.to_vec(),
                    value: val,
                });
            }
        }
        best
    }

    /// BEP 0044: Stores a signed mutable item on the closest DHT nodes with optional `cas`,
    /// returning `(target, stored_count)`.
    pub async fn put_mutable(
        &self,
        item: MutableItem,
        cas: Option<i64>,
    ) -> Result<(NodeId, usize), DHTError> {
        if !item.verify() {
            return Err(DHTError::KrpcError {
                code: ERROR_INVALID_SIGNATURE,
                message: "invalid signature".to_string(),
            });
        }
        let target = item.target();
        let (nodes_with_tokens, _) = self.lookup_item_raw(target, None).await;

        let mut tasks = Vec::with_capacity(nodes_with_tokens.len());
        for (node, token) in nodes_with_tokens {
            let h = self.clone();
            let my_id = self.inner.current_local_id();
            let it = item.clone();
            tasks.push(async move {
                let q = QueryPayload::PutItem {
                    id: my_id,
                    token,
                    value: it.value,
                    public_key: Some(it.public_key),
                    signature: Some(it.signature),
                    seq: Some(it.seq),
                    salt: if it.salt.is_empty() {
                        None
                    } else {
                        Some(it.salt)
                    },
                    cas,
                };
                h.send_query(node.addr, q).await
            });
        }

        let results = futures_util_join_all(tasks).await;
        let stored = results.into_iter().filter(|r| r.is_ok()).count();
        Ok((target, stored))
    }
}

impl DHTInner {
    fn can_send_v4(&self) -> bool {
        self.socket_v4.is_some() || (self.v6_is_dual_stack && self.socket_v6.is_some())
    }

    fn can_send_v6(&self) -> bool {
        self.socket_v6.is_some()
    }

    fn default_want_flags(&self) -> WantFlags {
        WantFlags {
            n4: self.can_send_v4(),
            n6: self.can_send_v6(),
        }
    }

    fn primary_local_addr(&self) -> std::io::Result<SocketAddr> {
        if let Some(ref s4) = self.socket_v4 {
            return s4.local_addr();
        }
        if let Some(ref s6) = self.socket_v6 {
            return s6.local_addr();
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "No DHT UDP socket bound",
        ))
    }

    async fn send_packet(&self, bytes: &[u8], target: SocketAddr) -> std::io::Result<usize> {
        match target {
            SocketAddr::V4(v4) => {
                if let Some(ref s4) = self.socket_v4 {
                    s4.send_to(bytes, SocketAddr::V4(v4)).await
                } else if self.v6_is_dual_stack {
                    if let Some(ref s6) = self.socket_v6 {
                        let mapped = SocketAddr::V6(SocketAddrV6::new(
                            v4.ip().to_ipv6_mapped(),
                            v4.port(),
                            0,
                            0,
                        ));
                        s6.send_to(bytes, mapped).await
                    } else {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::AddrNotAvailable,
                            "No IPv4 DHT socket",
                        ))
                    }
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::AddrNotAvailable,
                        "No IPv4 DHT socket",
                    ))
                }
            }
            SocketAddr::V6(v6) => {
                if let Some(ref s6) = self.socket_v6 {
                    s6.send_to(bytes, SocketAddr::V6(v6)).await
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::AddrNotAvailable,
                        "No IPv6 DHT socket",
                    ))
                }
            }
        }
    }

    fn current_local_id(&self) -> NodeId {
        *self.local_id.read().unwrap()
    }

    /// BEP 0042: Tallies external IP votes from KRPC `"ip"` responses; once 3 votes
    /// agree on a public IP and our current Node ID does not match it, regenerates
    /// our Node ID to be BEP 0042 compliant for that IP.
    async fn observe_external_ip(&self, ip: IpAddr) {
        if !self.config.enforce_bep42 || self.config.local_id.is_some() || is_bep42_exempt_ip(ip) {
            return;
        }
        let votes = {
            let mut map = self.external_ip_votes.lock().await;
            if map.len() > 64 {
                map.clear();
            }
            let entry = map.entry(ip).or_insert(0);
            *entry = entry.saturating_add(1);
            *entry
        };
        if votes >= 3 {
            let current = self.current_local_id();
            if !is_valid_bep42_node_id(&current, ip) {
                let new_id = generate_bep42_node_id(ip);
                *self.local_id.write().unwrap() = new_id;
                info!(
                    "BEP 0042: Updated DHT Node ID to {:02x?}... for external IP {}",
                    &new_id[..4],
                    ip
                );
            }
        }
    }

    async fn inject_discovered_node(&self, node: NodeInfo) {
        if node.id == self.current_local_id() {
            return;
        }
        if self.config.enforce_bep42 && !is_valid_bep42_node_id(&node.id, node.addr.ip()) {
            trace!(
                "BEP 0042: Rejected non-compliant DHT node {:02x?}... from {}",
                &node.id[..4],
                node.addr
            );
            return;
        }
        if node.addr.is_ipv6() {
            if self.can_send_v6() {
                self.routing_table_v6.write().await.inject_node(node);
            }
        } else if self.can_send_v4() {
            self.routing_table_v4.write().await.inject_node(node);
        }
    }

    async fn record_node_success(&self, id: &NodeId, addr: SocketAddr) {
        if self.config.enforce_bep42 && !is_valid_bep42_node_id(id, addr.ip()) {
            return;
        }
        if addr.is_ipv6() {
            self.routing_table_v6.write().await.record_success(id, addr);
        } else {
            self.routing_table_v4.write().await.record_success(id, addr);
        }
    }

    async fn record_node_failure(&self, addr: &SocketAddr) {
        if addr.is_ipv6() {
            self.routing_table_v6.write().await.record_failure(addr);
        } else {
            self.routing_table_v4.write().await.record_failure(addr);
        }
    }

    async fn handle_query(
        &self,
        tx_id: Vec<u8>,
        query: QueryPayload,
        read_only: bool,
        from: SocketAddr,
    ) {
        let sender_id = match &query {
            QueryPayload::Ping { id } => *id,
            QueryPayload::FindNode { id, .. } => *id,
            QueryPayload::GetPeers { id, .. } => *id,
            QueryPayload::AnnouncePeer { id, .. } => *id,
            QueryPayload::SampleInfoHashes { id, .. } => *id,
            QueryPayload::GetItem { id, .. } => *id,
            QueryPayload::PutItem { id, .. } => *id,
        };

        // BEP 0043: Never insert read-only (`ro: 1`) peers into our routing table.
        if !read_only {
            self.inject_discovered_node(NodeInfo::new(sender_id, from))
                .await;
        }

        let local_id = self.current_local_id();
        let res_msg = match query {
            QueryPayload::Ping { .. } => KRPCMessage::Response {
                transaction_id: tx_id,
                response: ResponsePayload::Ping { id: local_id },
                requester_ip: Some(from),
            },

            QueryPayload::FindNode { target, want, .. } => {
                let (want_n4, want_n6) = want.effective_for_source(&from);
                let nodes = if want_n4 {
                    self.routing_table_v4.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };
                let nodes6 = if want_n6 {
                    self.routing_table_v6.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };

                KRPCMessage::Response {
                    transaction_id: tx_id,
                    response: ResponsePayload::FindNode {
                        id: local_id,
                        nodes,
                        nodes6,
                    },
                    requester_ip: Some(from),
                }
            }
            QueryPayload::GetPeers {
                info_hash, want, ..
            } => {
                let (want_n4, want_n6) = want.effective_for_source(&from);
                let token = {
                    let tm = self.token_manager.read().await;
                    tm.generate_token(&from.ip())
                };

                let peers = {
                    let storage = self.peer_storage.read().await;
                    storage.get_peers(&info_hash, want_n4, want_n6, 50)
                };

                // Per BEP 0032: include closest routing nodes when `want` flags are requested or no peers stored
                let include_nodes = peers.is_empty() || want.n4 || want.n6;
                let nodes = if include_nodes && want_n4 {
                    self.routing_table_v4
                        .read()
                        .await
                        .closest_nodes(&info_hash, 8)
                } else {
                    Vec::new()
                };
                let nodes6 = if include_nodes && want_n6 {
                    self.routing_table_v6
                        .read()
                        .await
                        .closest_nodes(&info_hash, 8)
                } else {
                    Vec::new()
                };

                KRPCMessage::Response {
                    transaction_id: tx_id,
                    response: ResponsePayload::GetPeers {
                        id: local_id,
                        token,
                        peers,
                        nodes,
                        nodes6,
                    },
                    requester_ip: Some(from),
                }
            }
            QueryPayload::AnnouncePeer {
                info_hash,
                port,
                token,
                implied_port,
                ..
            } => {
                let token_valid = {
                    let tm = self.token_manager.read().await;
                    tm.validate_token(&from.ip(), &token)
                };

                if !token_valid {
                    KRPCMessage::Error {
                        transaction_id: tx_id,
                        code: 203,
                        message: "Invalid token".to_string(),
                    }
                } else {
                    let peer_port = if implied_port { from.port() } else { port };
                    let peer_addr = SocketAddr::new(from.ip(), peer_port);

                    {
                        let mut storage = self.peer_storage.write().await;
                        storage.store_peer(info_hash, peer_addr);
                    }

                    debug!(
                        "DHT stored announced peer {} for {:02x?}",
                        peer_addr,
                        &info_hash[..4]
                    );

                    KRPCMessage::Response {
                        transaction_id: tx_id,
                        response: ResponsePayload::AnnouncePeer { id: local_id },
                        requester_ip: Some(from),
                    }
                }
            }

            QueryPayload::SampleInfoHashes { target, want, .. } => {
                let (want_n4, want_n6) = want.effective_for_source(&from);
                let nodes = if want_n4 {
                    self.routing_table_v4.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };
                let nodes6 = if want_n6 {
                    self.routing_table_v6.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };
                let (samples, num, interval) = {
                    let mut storage = self.peer_storage.write().await;
                    storage.sample_info_hashes()
                };

                KRPCMessage::Response {
                    transaction_id: tx_id,
                    response: ResponsePayload::SampleInfoHashes {
                        id: local_id,
                        interval,
                        nodes,
                        nodes6,
                        num,
                        samples,
                    },
                    requester_ip: Some(from),
                }
            }

            QueryPayload::GetItem {
                target, seq, want, ..
            } => {
                let (want_n4, want_n6) = want.effective_for_source(&from);
                let token = {
                    let tm = self.token_manager.read().await;
                    tm.generate_token(&from.ip())
                };
                let nodes = if want_n4 {
                    self.routing_table_v4.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };
                let nodes6 = if want_n6 {
                    self.routing_table_v6.read().await.closest_nodes(&target, 8)
                } else {
                    Vec::new()
                };

                let stored_opt = {
                    let items = self.item_storage.read().await;
                    items.get(&target).cloned()
                };

                let (value, public_key, signature, resp_seq) = match stored_opt {
                    Some(StoredItem::Immutable { value, .. }) => (Some(value), None, None, None),
                    Some(StoredItem::Mutable { item, .. }) => {
                        // BEP 0044: If querier's `seq` is >= stored `seq`, omit `v`/`k`/`sig`
                        if let Some(q_seq) = seq {
                            if item.seq <= q_seq {
                                (None, None, None, Some(item.seq))
                            } else {
                                (
                                    Some(item.value),
                                    Some(item.public_key),
                                    Some(item.signature),
                                    Some(item.seq),
                                )
                            }
                        } else {
                            (
                                Some(item.value),
                                Some(item.public_key),
                                Some(item.signature),
                                Some(item.seq),
                            )
                        }
                    }
                    None => (None, None, None, None),
                };

                KRPCMessage::Response {
                    transaction_id: tx_id,
                    response: ResponsePayload::GetItem {
                        id: local_id,
                        token,
                        nodes,
                        nodes6,
                        value,
                        public_key,
                        signature,
                        seq: resp_seq,
                    },
                    requester_ip: Some(from),
                }
            }
            QueryPayload::PutItem {
                token,
                value,
                public_key,
                signature,
                seq,
                salt,
                cas,
                ..
            } => {
                let token_valid = {
                    let tm = self.token_manager.read().await;
                    tm.validate_token(&from.ip(), &token)
                };
                if !token_valid {
                    KRPCMessage::Error {
                        transaction_id: tx_id,
                        code: 203,
                        message: "Invalid token".to_string(),
                    }
                } else if public_key.is_some() || signature.is_some() || seq.is_some() {
                    match (public_key, signature, seq) {
                        (Some(k), Some(sig), Some(s)) => {
                            let item = MutableItem {
                                public_key: k,
                                signature: sig,
                                seq: s,
                                salt: salt.unwrap_or_default(),
                                value,
                            };
                            let put_res = self.item_storage.write().await.put_mutable(item, cas);
                            match put_res {
                                Ok(_) => KRPCMessage::Response {
                                    transaction_id: tx_id,
                                    response: ResponsePayload::Ping { id: local_id },
                                    requester_ip: Some(from),
                                },
                                Err(e) => KRPCMessage::Error {
                                    transaction_id: tx_id,
                                    code: e.code,
                                    message: e.message.to_string(),
                                },
                            }
                        }
                        _ => KRPCMessage::Error {
                            transaction_id: tx_id,
                            code: 203,
                            message: "Incomplete mutable put arguments".to_string(),
                        },
                    }
                } else {
                    let put_res = self.item_storage.write().await.put_immutable(value);
                    match put_res {
                        Ok(_) => KRPCMessage::Response {
                            transaction_id: tx_id,
                            response: ResponsePayload::Ping { id: local_id },
                            requester_ip: Some(from),
                        },
                        Err(e) => KRPCMessage::Error {
                            transaction_id: tx_id,
                            code: e.code,
                            message: e.message.to_string(),
                        },
                    }
                }
            }
        };

        let bytes = res_msg.to_bytes();
        let _ = self.send_packet(&bytes, from).await;
    }

    fn next_transaction_id(&self) -> Vec<u8> {
        let val = self.tx_counter.fetch_add(1, Ordering::Relaxed);
        val.to_be_bytes()[2..].to_vec() // 2-byte Transaction ID.
    }
}

async fn futures_util_join_all<F, T>(futures: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T>,
{
    let mut results = Vec::with_capacity(futures.len());
    for f in futures {
        results.push(f.await);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_two_dht_nodes_ping_and_find_node_v4() {
        let config1 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node1, handle1) = DHTNode::start(config1).await.unwrap();

        let config2 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node2, handle2) = DHTNode::start(config2).await.unwrap();

        let addr1 = handle1.local_addr().unwrap();

        let pong_id = handle2.ping(addr1).await.expect("ping should succeed");
        assert_eq!(pong_id, handle1.local_id());

        let (total, _) = handle2.routing_table_size().await;
        assert_eq!(total, 1);

        let nodes = handle2
            .find_node(addr1, [99u8; 20])
            .await
            .expect("find_node should succeed");
        assert!(nodes.len() <= 8);

        node1.shutdown();
        node2.shutdown();
    }

    #[tokio::test]
    async fn test_get_peers_and_announce_peer_flow_v4() {
        let config1 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node1, handle1) = DHTNode::start(config1).await.unwrap();

        let config2 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node2, handle2) = DHTNode::start(config2).await.unwrap();

        let addr1 = handle1.local_addr().unwrap();
        let info_hash = [42u8; 20];

        handle2.ping(addr1).await.unwrap();

        let announced = handle2.announce_peer(info_hash, 6881, false).await;
        assert!(announced >= 1);

        let (peer_tx, mut peer_rx) = mpsc::channel(10);
        let _ = handle2.get_peers(info_hash, peer_tx).await;

        let peer = tokio::time::timeout(Duration::from_millis(500), peer_rx.recv())
            .await
            .expect("should receive peer")
            .expect("peer channel open");

        assert_eq!(peer.port(), 6881);
        node1.shutdown();
        node2.shutdown();
    }

    #[tokio::test]
    async fn test_bep0032_ipv6_only_dht_nodes_announce_and_get_peers() {
        let config1 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
            bind_addr_v6: Some(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0)),
            enable_ipv6: true,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node1, handle1) = DHTNode::start(config1).await.unwrap();

        let config2 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
            bind_addr_v6: Some(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0)),
            enable_ipv6: true,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node2, handle2) = DHTNode::start(config2).await.unwrap();

        let addr1 = handle1.local_addr().unwrap();
        assert!(addr1.is_ipv6());

        // IPv6 Ping -> populates IPv6 routing table (`nodes6`)
        let pong_id = handle2.ping(addr1).await.expect("IPv6 ping should succeed");
        assert_eq!(pong_id, handle1.local_id());
        assert_eq!(handle2.routing_table_size().await.0, 1);

        // IPv6 AnnouncePeer + GetPeers -> returns 18-byte `[::1]:51413` peer in `values`
        let info_hash = [0x77u8; 20];
        let announced = handle2.announce_peer(info_hash, 51413, false).await;
        assert_eq!(announced, 1);

        let (peer_tx, mut peer_rx) = mpsc::channel(10);
        let _ = handle2.get_peers(info_hash, peer_tx).await;

        let peer = tokio::time::timeout(Duration::from_millis(500), peer_rx.recv())
            .await
            .expect("should receive IPv6 peer")
            .expect("peer channel open");

        assert_eq!(
            peer,
            SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 51413, 0, 0))
        );

        node1.shutdown();
        node2.shutdown();
    }

    #[tokio::test]
    async fn test_bep0051_sample_infohashes_and_discover_over_udp() {
        let config1 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node1, handle1) = DHTNode::start(config1).await.unwrap();

        let config2 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node2, handle2) = DHTNode::start(config2).await.unwrap();

        let addr1 = handle1.local_addr().unwrap();
        handle2.ping(addr1).await.unwrap();

        let ih1 = [0x11u8; 20];
        let ih2 = [0x22u8; 20];
        let ih3 = [0x33u8; 20];
        assert!(handle2.announce_peer(ih1, 6881, false).await >= 1);
        assert!(handle2.announce_peer(ih2, 6882, false).await >= 1);
        assert!(handle2.announce_peer(ih3, 6883, false).await >= 1);

        let res = handle2
            .sample_infohashes(addr1, [0x55u8; 20])
            .await
            .expect("sample_infohashes RPC should succeed");
        assert_eq!(res.responder_id, handle1.local_id());
        assert_eq!(res.total_stored, 3);
        assert_eq!(res.interval, 21_600);
        assert_eq!(res.samples.len(), 3);
        assert!(res.samples.contains(&ih1));
        assert!(res.samples.contains(&ih2));
        assert!(res.samples.contains(&ih3));

        let crawled = handle2.discover_infohashes([0x55u8; 20], 4).await;
        assert_eq!(crawled.len(), 3);

        node1.shutdown();
        node2.shutdown();
    }

    #[tokio::test]
    async fn test_bep0044_immutable_and_mutable_put_get_over_udp() {
        let config1 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node1, handle1) = DHTNode::start(config1).await.unwrap();

        let config2 = DHTConfig {
            bind_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            enable_ipv6: false,
            bootstrap_routers: vec![],
            ..Default::default()
        };
        let (node2, handle2) = DHTNode::start(config2).await.unwrap();

        let addr1 = handle1.local_addr().unwrap();
        handle2.ping(addr1).await.unwrap();

        // 1. Immutable put + get
        let imm_val = BencodedValue::String(b"Hello BEP 0044 Immutable!".to_vec());
        let (imm_target, stored_imm) = handle2.put_immutable(imm_val.clone()).await.unwrap();
        assert_eq!(stored_imm, 1);
        let fetched_imm = handle2.get_immutable(imm_target).await.unwrap();
        assert_eq!(fetched_imm, imm_val);

        // 2. Mutable put + get + CAS update + stale seq filter
        let seed = [0x77u8; 32];
        let salt = b"my-salt".to_vec();
        let mut_v1 = MutableItem::sign(
            &seed,
            BencodedValue::String(b"version-1".to_vec()),
            1,
            salt.clone(),
        )
        .unwrap();
        let pk = mut_v1.public_key;

        let (_, stored_v1) = handle2.put_mutable(mut_v1.clone(), None).await.unwrap();
        assert_eq!(stored_v1, 1);

        let fetched_v1 = handle2.get_mutable(pk, &salt, None).await.unwrap();
        assert_eq!(fetched_v1.seq, 1);
        assert_eq!(
            fetched_v1.value,
            BencodedValue::String(b"version-1".to_vec())
        );

        // CAS mismatch fails (stored=0)
        let mut_v2 = MutableItem::sign(
            &seed,
            BencodedValue::String(b"version-2".to_vec()),
            2,
            salt.clone(),
        )
        .unwrap();
        let (_, stored_bad_cas) = handle2.put_mutable(mut_v2.clone(), Some(99)).await.unwrap();
        assert_eq!(stored_bad_cas, 0);

        // Matching CAS succeeds (stored=1)
        let (_, stored_ok_cas) = handle2.put_mutable(mut_v2.clone(), Some(1)).await.unwrap();
        assert_eq!(stored_ok_cas, 1);

        let fetched_v2 = handle2.get_mutable(pk, &salt, None).await.unwrap();
        assert_eq!(fetched_v2.seq, 2);
        assert_eq!(
            fetched_v2.value,
            BencodedValue::String(b"version-2".to_vec())
        );

        // Querying with `min_seq = Some(2)` omits value since cached version is already up-to-date
        assert!(handle2.get_mutable(pk, &salt, Some(2)).await.is_none());

        node1.shutdown();
        node2.shutdown();
    }
}
