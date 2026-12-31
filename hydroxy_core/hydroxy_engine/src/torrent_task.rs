use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use hydroxy_dht::DHTHandle;
use hydroxy_state::TorrentState;
use hydroxy_storage_io::{
    android_saf, file_region::FileRegion, parts_file::PartsFile, piece_io::PieceIO,
};

use hydroxy_tracker::{Peer, Tracker, TrackerEvents};
use hydroxy_utils::{
    get_peer_id,
    torrent_info::{OtherInfos, TorrentInfo},
};
use tokio::sync::{Mutex, RwLock, Semaphore, broadcast, mpsc};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::{
    control::{TorrentCommand, TorrentControlRegistry},
    errors::EngineError,
    http_seed::{HoffmanSeedWorker, extract_hoffman_http_seeds},
    limitations::{BandwidthLimits, EngineLimits, TorrentLimits},
    lpd::LPDHandle,
    peer_listener::{InboundConnection, InboundTorrentRegistry},
    peer_worker::{PeerState, PeerWorker},
    piece_allocator::PieceAllocator,
    piece_assembler::PieceAssembler,
    queue::DownloadQueueManager,
    stats::{
        stats::{TorrentFileStats, TrackerStats},
        stats_registry::StatsRegistry,
    },
    super_seeding::SuperSeeder,
    web_seed::{
        MAX_CONCURRENT_WEBSEEDS_PER_TORRENT, WebSeedLayout, WebSeedWorker, extract_http_webseeds,
    },
};

const MAX_PEER_POOL_SIZE: usize = 500;
const MAX_FAILED_PEERS_CACHE: usize = 1000;
const FAILED_PEER_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(180);
const MAX_CONCURRENT_TRACKER_ANNOUNCES_PER_TORRENT: usize = 8;

#[derive(PartialEq, Eq)]
enum SpawnPeerOutcome {
    Spawned,
    AlreadyConnected,
    AtCapacity,
    Banned,
}

async fn persist_magnet_stub(path: &std::path::Path, content: String) {
    if android_saf::is_saf_path_ref(path) {
        let path_str = path.to_string_lossy().to_string();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = android_saf::saf_write_bytes(&path_str, content.as_bytes());
        })
        .await;
    } else {
        let _ = tokio::fs::write(path, content).await;
    }
}

pub struct TorrentTask {
    pub storage: String,
    pub final_dir: String,
    pub temp_dir: Option<String>,
    pub info_hash: [u8; 20],
    pub category: String,
    pub stats_registry: Arc<StatsRegistry>,
    pub control_registry: Arc<TorrentControlRegistry>,
    pub listen_port: u16,
    pub inbound_registry: Arc<InboundTorrentRegistry>,
    pub queue_manager: Arc<DownloadQueueManager>,
    pub limits: Arc<EngineLimits>,
    pub dht_handle: Option<DHTHandle>,
    pub lpd_handle: Option<LPDHandle>,
}

impl TorrentTask {
    /// Runs the BEP 0009 (`ut_metadata`) discovery & metadata download phase for a Magnet URI,
    /// supporting live Pause/Resume/Reannounce/Sequential/Remove commands, then synthesizes a
    /// verified `.torrent` file into `watch_category_dir`, removes `magnet_stub_path`, and
    /// transitions seamlessly into `self.start(torrent_info)`.
    pub async fn start_magnet(
        self,
        mut spec: hydroxy_utils::magnet::MagnetFileSpec,
        watch_category_dir: std::path::PathBuf,
        magnet_stub_path: std::path::PathBuf,
    ) -> Result<(), EngineError> {
        let info_hash = spec.magnet.info_hash;
        let info_hash_sha1 = OtherInfos::to_sha1(&info_hash);
        let display_title = spec.magnet.fallback_title();

        info!(
            target: "major",
            "Magnet metadata task started: '{}' ({}) [storage: '{}', category: '{}']",
            display_title,
            info_hash_sha1,
            self.storage,
            self.category
        );

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<TorrentCommand>(32);
        self.control_registry.register(&info_hash_sha1, cmd_tx);

        let trackers = spec.magnet.trackers.clone();
        let mut tracker_stats: Vec<TrackerStats> = Vec::new();
        if self.dht_handle.is_some() {
            tracker_stats.push(TrackerStats {
                tier: 0,
                url: "[DHT]".to_string(),
                status: "Updating...".to_string(),
                peers: 0,
                interval: 120,
                next_announce: 0,
            });
        }
        if self.lpd_handle.is_some() {
            tracker_stats.push(TrackerStats {
                tier: 0,
                url: "[LPD]".to_string(),
                status: "Updating...".to_string(),
                peers: 0,
                interval: 300,
                next_announce: 0,
            });
        }
        for (i, url) in trackers.iter().enumerate() {
            tracker_stats.push(TrackerStats {
                tier: i + 1,
                url: url.clone(),
                status: "Not contacted yet".to_string(),
                peers: 0,
                interval: 0,
                next_announce: 0,
            });
        }

        self.stats_registry.register_torrent(
            &info_hash_sha1,
            &display_title,
            &self.storage,
            &self.category,
            0,
            0,
            0,
            tracker_stats,
            Vec::new(),
        );
        self.stats_registry
            .set_sequential(&info_hash_sha1, spec.sequential);

        let mut is_paused = spec.paused;
        if is_paused {
            self.stats_registry
                .set_status(&info_hash_sha1, Some("paused".to_string()));
        } else {
            self.stats_registry
                .set_status(&info_hash_sha1, Some("fetching_metadata".to_string()));
        }

        let session_peer_id = get_peer_id();
        let (inbound_tx, mut inbound_rx) = mpsc::channel::<InboundConnection>(32);
        self.inbound_registry
            .register(info_hash, session_peer_id, inbound_tx)
            .await;

        let collector = Arc::new(crate::ut_metadata::MetadataCollector::new(info_hash));
        let mut connected_peers: HashSet<(IpAddr, u16)> = HashSet::new();
        let connected_peer_ids: Arc<Mutex<HashSet<[u8; 20]>>> =
            Arc::new(Mutex::new(HashSet::new()));
        let mut self_endpoints: HashSet<(IpAddr, u16)> = HashSet::new();
        let mut failed_peers: HashMap<(IpAddr, u16), std::time::Instant> = HashMap::new();
        let mut peer_pool: VecDeque<Peer> = VecDeque::new();
        let mut worker_set: JoinSet<(IpAddr, u16, Result<(), EngineError>)> = JoinSet::new();
        let (new_peer_tx, mut new_peer_rx) = mpsc::channel::<Vec<Peer>>(64);

        for hint in &spec.magnet.peer_addrs {
            let ip = Peer::normalize_ip(hint.ip());
            if !(ip.is_loopback() && hint.port() == self.listen_port) {
                peer_pool.push_back(Peer {
                    ip_addr: ip,
                    port: hint.port(),
                });
            }
        }

        let spawn_meta_outbound =
            |worker_set: &mut JoinSet<(IpAddr, u16, Result<(), EngineError>)>,
             connected_peers: &mut HashSet<(IpAddr, u16)>,
             peer: Peer,
             collector: &Arc<crate::ut_metadata::MetadataCollector>,
             stats_registry: &Arc<StatsRegistry>,
             connected_peer_ids: &Arc<Mutex<HashSet<[u8; 20]>>>,
             peer_tx: &mpsc::Sender<Vec<Peer>>,
             dht_handle: &Option<DHTHandle>,
             info_hash_sha1: &str|
             -> bool {
                let key = (peer.ip_addr, peer.port);
                if connected_peers.contains(&key) {
                    return true;
                }
                let Some(peer_permit) = self
                    .limits
                    .peer_limiter
                    .try_acquire(connected_peers.len(), None)
                else {
                    return false;
                };
                connected_peers.insert(key);
                let session = crate::ut_metadata::MetadataPeerSession {
                    ip_addr: peer.ip_addr,
                    port: peer.port,
                    info_hash,
                    info_hash_sha1: info_hash_sha1.to_string(),
                    session_peer_id,
                    collector: Arc::clone(collector),
                    stats_registry: Arc::clone(stats_registry),
                    connected_peer_ids: Arc::clone(connected_peer_ids),
                    peer_tx: peer_tx.clone(),
                    dht_handle: dht_handle.clone(),
                };
                worker_set.spawn(async move {
                    let _peer_permit = peer_permit;
                    let res = session.start_outbound().await;
                    (peer.ip_addr, peer.port, res)
                });
                true
            };

        if !is_paused {
            while let Some(p) = peer_pool.pop_front() {
                if !spawn_meta_outbound(
                    &mut worker_set,
                    &mut connected_peers,
                    p.clone(),
                    &collector,
                    &self.stats_registry,
                    &connected_peer_ids,
                    &new_peer_tx,
                    &self.dht_handle,
                    &info_hash_sha1,
                ) {
                    peer_pool.push_front(p);
                    break;
                }
            }

            if let Some(ref lpd) = self.lpd_handle {
                lpd.register_swarm(
                    info_hash,
                    info_hash_sha1.clone(),
                    new_peer_tx.clone(),
                    Arc::clone(&self.stats_registry),
                )
                .await;
                lpd.announce_swarm(info_hash).await;
            }

            if !trackers.is_empty() {
                let tr_list = trackers.clone();
                let tr_stats = Arc::clone(&self.stats_registry);
                let tr_sha1 = info_hash_sha1.clone();
                let tr_tx = new_peer_tx.clone();
                let port = self.listen_port;
                tokio::spawn(async move {
                    Self::announce_to_trackers_stream(
                        &tr_list,
                        &info_hash,
                        session_peer_id,
                        port,
                        0,
                        0,
                        16_384,
                        Some(TrackerEvents::Started),
                        Some((&tr_stats, &tr_sha1)),
                        &tr_tx,
                    )
                    .await;
                });
            }

            if let Some(dht) = self.dht_handle.clone() {
                let dht_tx = new_peer_tx.clone();
                let dht_stats = Arc::clone(&self.stats_registry);
                let dht_sha1 = info_hash_sha1.clone();
                let port = self.listen_port;
                tokio::spawn(async move {
                    Self::announce_dht(dht, info_hash, port, dht_tx, dht_stats, dht_sha1).await;
                });
            }
        }

        let mut reannounce_tick = tokio::time::interval(std::time::Duration::from_secs(60));
        reannounce_tick.tick().await;

        let verified_info_bytes = loop {
            if let Some(bytes) = collector.take_verified().await {
                break Some(bytes);
            }

            tokio::select! {
                _ = collector.completed_notify().notified() => {
                    if let Some(bytes) = collector.take_verified().await {
                        break Some(bytes);
                    }
                }
                _ = reannounce_tick.tick(), if !is_paused => {
                    if let Some(ref lpd) = self.lpd_handle {
                        lpd.announce_swarm(info_hash).await;
                    }
                    if let Some(dht) = self.dht_handle.clone() {
                        let dht_tx = new_peer_tx.clone();
                        let dht_stats = Arc::clone(&self.stats_registry);
                        let dht_sha1 = info_hash_sha1.clone();
                        let port = self.listen_port;
                        tokio::spawn(async move {
                            Self::announce_dht(dht, info_hash, port, dht_tx, dht_stats, dht_sha1).await;
                        });
                    }
                    if !trackers.is_empty() {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        let snaps = self.stats_registry.snapshot_trackers(&info_hash_sha1);
                        let due: Vec<String> = trackers
                            .iter()
                            .filter(|u| {
                                snaps
                                    .iter()
                                    .find(|t| &t.url == *u)
                                    .map(|t| t.next_announce <= now)
                                    .unwrap_or(true)
                            })
                            .cloned()
                            .collect();
                        if !due.is_empty() {
                            let tr_stats = Arc::clone(&self.stats_registry);
                            let tr_sha1 = info_hash_sha1.clone();
                            let tr_tx = new_peer_tx.clone();
                            let port = self.listen_port;
                            tokio::spawn(async move {
                                Self::announce_to_trackers_stream(
                                    &due,
                                    &info_hash,
                                    session_peer_id,
                                    port,
                                    0,
                                    0,
                                    16_384,
                                    None,
                                    Some((&tr_stats, &tr_sha1)),
                                    &tr_tx,
                                )
                                .await;
                            });
                        }
                    }
                }
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        break None;
                    };
                    match cmd {
                        TorrentCommand::Remove | TorrentCommand::Shutdown => {
                            worker_set.shutdown().await;
                            if let Some(ref lpd) = self.lpd_handle {
                                lpd.unregister_swarm(&info_hash).await;
                            }
                            self.inbound_registry.unregister(&info_hash).await;
                            self.stats_registry.clear_peers(&info_hash_sha1);
                            self.control_registry.unregister(&info_hash_sha1);
                            return Ok(());
                        }
                        TorrentCommand::Pause => {
                            is_paused = true;
                            spec.paused = true;
                            persist_magnet_stub(&magnet_stub_path, spec.to_file_content()).await;
                            worker_set.shutdown().await;
                            if let Some(ref lpd) = self.lpd_handle {
                                lpd.unregister_swarm(&info_hash).await;
                            }
                            connected_peers.clear();
                            connected_peer_ids.lock().await.clear();
                            self.stats_registry.clear_peers(&info_hash_sha1);
                            self.stats_registry
                                .set_status(&info_hash_sha1, Some("paused".to_string()));
                        }
                        TorrentCommand::Resume => {
                            is_paused = false;
                            spec.paused = false;
                            persist_magnet_stub(&magnet_stub_path, spec.to_file_content()).await;
                            self.stats_registry
                                .set_status(&info_hash_sha1, Some("fetching_metadata".to_string()));
                            if let Some(ref lpd) = self.lpd_handle {
                                lpd.register_swarm(
                                    info_hash,
                                    info_hash_sha1.clone(),
                                    new_peer_tx.clone(),
                                    Arc::clone(&self.stats_registry),
                                )
                                .await;
                                lpd.announce_swarm(info_hash).await;
                            }
                            while let Some(p) = peer_pool.pop_front() {
                                if !spawn_meta_outbound(
                                    &mut worker_set,
                                    &mut connected_peers,
                                    p.clone(),
                                    &collector,
                                    &self.stats_registry,
                                    &connected_peer_ids,
                                    &new_peer_tx,
                                    &self.dht_handle,
                                    &info_hash_sha1,
                                ) {
                                    peer_pool.push_front(p);
                                    break;
                                }
                            }
                            if let Some(dht) = self.dht_handle.clone() {
                                let dht_tx = new_peer_tx.clone();
                                let dht_stats = Arc::clone(&self.stats_registry);
                                let dht_sha1 = info_hash_sha1.clone();
                                let port = self.listen_port;
                                tokio::spawn(async move {
                                    Self::announce_dht(dht, info_hash, port, dht_tx, dht_stats, dht_sha1).await;
                                });
                            }
                            if !trackers.is_empty() {
                                let tr_list = trackers.clone();
                                let tr_stats = Arc::clone(&self.stats_registry);
                                let tr_sha1 = info_hash_sha1.clone();
                                let tr_tx = new_peer_tx.clone();
                                let port = self.listen_port;
                                tokio::spawn(async move {
                                    Self::announce_to_trackers_stream(
                                        &tr_list,
                                        &info_hash,
                                        session_peer_id,
                                        port,
                                        0,
                                        0,
                                        16_384,
                                        None,
                                        Some((&tr_stats, &tr_sha1)),
                                        &tr_tx,
                                    )
                                    .await;
                                });
                            }
                        }
                        TorrentCommand::SetSequential(val) => {
                            spec.sequential = val;
                            self.stats_registry.set_sequential(&info_hash_sha1, val);
                            persist_magnet_stub(&magnet_stub_path, spec.to_file_content()).await;
                        }
                        TorrentCommand::SetSuperSeeding(_) => {}
                        TorrentCommand::SetFilePriorities(_) => {}
                        TorrentCommand::SetLimits { .. } => {}
                        TorrentCommand::Reannounce => {
                            if !is_paused {
                                if let Some(ref lpd) = self.lpd_handle {
                                    lpd.announce_swarm(info_hash).await;
                                }
                                if let Some(dht) = self.dht_handle.clone() {
                                    let dht_tx = new_peer_tx.clone();
                                    let dht_stats = Arc::clone(&self.stats_registry);
                                    let dht_sha1 = info_hash_sha1.clone();
                                    let port = self.listen_port;
                                    tokio::spawn(async move {
                                        Self::announce_dht(dht, info_hash, port, dht_tx, dht_stats, dht_sha1).await;
                                    });
                                }
                                if !trackers.is_empty() {
                                    let tr_list = trackers.clone();
                                    let tr_stats = Arc::clone(&self.stats_registry);
                                    let tr_sha1 = info_hash_sha1.clone();
                                    let tr_tx = new_peer_tx.clone();
                                    let port = self.listen_port;
                                    tokio::spawn(async move {
                                        Self::announce_to_trackers_stream(
                                            &tr_list,
                                            &info_hash,
                                            session_peer_id,
                                            port,
                                            0,
                                            0,
                                            16_384,
                                            None,
                                            Some((&tr_stats, &tr_sha1)),
                                            &tr_tx,
                                        )
                                        .await;
                                    });
                                }
                            }
                        }
                        TorrentCommand::Recheck => {}
                    }
                }
                Some(inbound) = inbound_rx.recv() => {
                    if !is_paused {
                        let ip = Peer::normalize_ip(inbound.peer_ip);
                        let key = (ip, inbound.peer_port);
                        if !connected_peers.contains(&key) {
                            if let Some(peer_permit) = self
                                .limits
                                .peer_limiter
                                .try_acquire(connected_peers.len(), None)
                            {
                                connected_peers.insert(key);
                                let session = crate::ut_metadata::MetadataPeerSession {
                                    ip_addr: ip,
                                    port: inbound.peer_port,
                                    info_hash,
                                    info_hash_sha1: info_hash_sha1.clone(),
                                    session_peer_id,
                                    collector: Arc::clone(&collector),
                                    stats_registry: Arc::clone(&self.stats_registry),
                                    connected_peer_ids: Arc::clone(&connected_peer_ids),
                                    peer_tx: new_peer_tx.clone(),
                                    dht_handle: self.dht_handle.clone(),
                                };
                                let port = inbound.peer_port;
                                let stream = inbound.stream;
                                let remote_id = inbound.remote_peer_id;
                                let ext = inbound.supports_extensions;
                                let dht = inbound.supports_dht;
                                let fast = inbound.supports_fast;
                                worker_set.spawn(async move {
                                    let _peer_permit = peer_permit;
                                    let res = session.start_inbound(stream, remote_id, ext, dht, fast).await;
                                    (ip, port, res)
                                });
                            }
                        }
                    }
                }
                Some(new_peers) = new_peer_rx.recv() => {
                    let now = std::time::Instant::now();
                    failed_peers.retain(|_, ts| now.duration_since(*ts) < FAILED_PEER_COOLDOWN);
                    let mut added_any = false;
                    for peer in new_peers {
                        if peer_pool.len() >= MAX_PEER_POOL_SIZE {
                            break;
                        }
                        let addr = Peer::normalize_ip(peer.ip_addr);
                        if addr.is_loopback() && peer.port == self.listen_port {
                            continue;
                        }
                        let key = (addr, peer.port);
                        if !connected_peers.contains(&key)
                            && !self_endpoints.contains(&key)
                            && !failed_peers.contains_key(&key)
                            && !peer_pool.iter().any(|p| p.ip_addr == addr && p.port == peer.port)
                        {
                            peer_pool.push_back(Peer {
                                ip_addr: addr,
                                port: peer.port,
                            });
                            added_any = true;
                        }
                    }
                    if added_any {
                        crate::peer_priority::sort_peer_pool(
                            &mut peer_pool,
                            self.stats_registry.external_ip_v4(),
                            self.stats_registry.external_ip_v6(),
                            self.listen_port,
                        );
                    }
                    if !is_paused {
                        while let Some(p) = peer_pool.pop_front() {
                            if !spawn_meta_outbound(
                                &mut worker_set,
                                &mut connected_peers,
                                p.clone(),
                                &collector,
                                &self.stats_registry,
                                &connected_peer_ids,
                                &new_peer_tx,
                                &self.dht_handle,
                                &info_hash_sha1,
                            ) {
                                peer_pool.push_front(p);
                                break;
                            }
                        }
                    }
                }
                Some(joined) = worker_set.join_next(), if !worker_set.is_empty() => {
                    if let Ok((ip, port, res)) = joined {
                        connected_peers.remove(&(ip, port));
                        if let Err(e) = res {
                            if matches!(
                                e,
                                EngineError::PWPError(
                                    hydroxy_peer_wire_proto::errors::PeerWireProtocolError::SelfConnection
                                )
                            ) {
                                self_endpoints.insert((ip, port));
                                peer_pool.retain(|p| !(p.ip_addr == ip && p.port == port));
                            } else if failed_peers.len() < MAX_FAILED_PEERS_CACHE {
                                failed_peers.insert((ip, port), std::time::Instant::now());
                            }
                        }
                        if !is_paused {
                            while let Some(p) = peer_pool.pop_front() {
                                if !spawn_meta_outbound(
                                    &mut worker_set,
                                    &mut connected_peers,
                                    p.clone(),
                                    &collector,
                                    &self.stats_registry,
                                    &connected_peer_ids,
                                    &new_peer_tx,
                                    &self.dht_handle,
                                    &info_hash_sha1,
                                ) {
                                    peer_pool.push_front(p);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        };

        worker_set.shutdown().await;
        if let Some(ref lpd) = self.lpd_handle {
            lpd.unregister_swarm(&info_hash).await;
        }
        self.inbound_registry.unregister(&info_hash).await;
        self.stats_registry.clear_peers(&info_hash_sha1);

        let Some(raw_info) = verified_info_bytes else {
            self.control_registry.unregister(&info_hash_sha1);
            return Ok(());
        };

        let (torrent_bytes, torrent_info) = match TorrentInfo::synthesize_torrent_bytes(
            &raw_info,
            &spec.magnet.trackers,
            &spec.magnet.webseeds,
        ) {
            Ok(pair) => pair,
            Err(e) => {
                warn!(
                    target: "major",
                    "BEP 0009 metadata synthesized invalid torrent for {}: {}",
                    info_hash_sha1, e
                );
                self.stats_registry
                    .set_status(&info_hash_sha1, Some("error".to_string()));
                self.control_registry.unregister(&info_hash_sha1);
                return Err(EngineError::Error(e.to_string()));
            }
        };

        // Persist synthesized `.torrent` into `<watch_directory>/<category>/<name>.torrent`
        let stem =
            hydroxy_utils::magnet::sanitize_filename_stem(&torrent_info.info.name, &info_hash_sha1);
        let torrent_path = watch_category_dir.join(format!("{}.torrent", stem));

        if android_saf::is_saf_path_ref(&watch_category_dir) {
            let dir_str = watch_category_dir.to_string_lossy().to_string();
            let torrent_path_str = torrent_path.to_string_lossy().to_string();
            let stub_str = magnet_stub_path.to_string_lossy().to_string();
            let is_stub_saf = android_saf::is_saf_path_ref(&magnet_stub_path);
            let bytes = torrent_bytes;
            let info_hash_log = info_hash_sha1.clone();

            let persist_res = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                android_saf::saf_mkdirs(&dir_str)?;
                android_saf::saf_write_bytes(&torrent_path_str, &bytes)?;
                if is_stub_saf {
                    if let Err(e) = android_saf::saf_delete(&stub_str) {
                        warn!(
                            target: "major",
                            "Failed to delete SAF .magnet stub '{}' after metadata fetch ({}): {}",
                            stub_str, info_hash_log, e
                        );
                    }
                }
                Ok(())
            })
            .await;

            match persist_res {
                Ok(Ok(())) => {
                    if !android_saf::is_saf_path_ref(&magnet_stub_path) && magnet_stub_path.exists()
                    {
                        let _ = tokio::fs::remove_file(&magnet_stub_path).await;
                    }
                }
                Ok(Err(e)) => {
                    warn!(
                        target: "major",
                        "Failed to persist synthesized SAF .torrent {:?} for {}: {}",
                        torrent_path, info_hash_sha1, e
                    );
                }
                Err(e) => {
                    warn!(
                        target: "major",
                        "SAF .torrent persistence task failed for {}: {}",
                        info_hash_sha1, e
                    );
                }
            }
        } else {
            let _ = tokio::fs::create_dir_all(&watch_category_dir).await;
            let tmp_torrent_path =
                watch_category_dir.join(format!(".{}.torrent.tmp", info_hash_sha1));
            if tokio::fs::write(&tmp_torrent_path, &torrent_bytes)
                .await
                .is_ok()
            {
                let _ = tokio::fs::rename(&tmp_torrent_path, &torrent_path).await;
            }
            if magnet_stub_path.exists() {
                let _ = tokio::fs::remove_file(&magnet_stub_path).await;
            }
        }

        // Pre-seed `.hot_state` if user set sequential/paused or magnet has BEP 0053 `so=` selection
        let file_count = if torrent_info.info.files.is_empty() {
            1
        } else {
            torrent_info.info.files.len()
        };
        let bep53_priorities = spec.magnet.to_file_priorities(file_count);
        if spec.sequential || is_paused || bep53_priorities.is_some() {
            let total_pieces = torrent_info.info.pieces.len() / 20;
            let bitfield_len = (total_pieces + 7) / 8;
            let mut state = TorrentState::load_state(&info_hash_sha1, &torrent_info)
                .await
                .unwrap_or(TorrentState {
                    info_hash_v1: info_hash_sha1.clone(),
                    version: hydroxy_state::CURRENT_STATE_VERSION,
                    added_time: 0,
                    total_downloaded: 0,
                    total_uploaded: 0,
                    paused: 0,
                    sequential: 0,
                    super_seeding: 0,
                    max_download_speed_kbps: 0,
                    max_upload_speed_kbps: 0,
                    max_peers: 0,
                    pieces: vec![0; bitfield_len],
                    file_priority: Vec::new(),
                    trackers: torrent_info.announce_list.clone(),
                });
            state.sequential = if spec.sequential { 1 } else { 0 };
            state.paused = if is_paused { 1 } else { 0 };
            if let Some(prios) = bep53_priorities {
                state.file_priority = prios;
            }
            let _ = TorrentState::save_state(state).await;
        }

        info!(
            target: "major",
            "BEP 0009 metadata complete for '{}' ({}) — saved {:?} and starting piece download",
            torrent_info.info.name,
            info_hash_sha1,
            torrent_path
        );

        self.start(torrent_info).await
    }

    pub async fn start(self, torrent_info: TorrentInfo) -> Result<(), EngineError> {
        let info_hash = self.info_hash;
        let info_hash_sha1 = OtherInfos::to_sha1(&info_hash);
        info!(
            target: "major",
            "Torrent task started: '{}' ({})",
            torrent_info.info.name,
            info_hash_sha1
        );

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<TorrentCommand>(32);
        self.control_registry.register(&info_hash_sha1, cmd_tx);

        let mut hot_state = TorrentState::load_state(&info_hash_sha1, &torrent_info).await?;

        // Determine active directory and if incomplete files reside in temp_dir
        let (active_root_dir, mut is_in_temp) = match &self.temp_dir {
            Some(temp) if !temp.trim().is_empty() => {
                let temp_path = std::path::Path::new(temp).join(&torrent_info.info.name);
                let temp_part_path = std::path::Path::new(temp).join(format!(
                    "{}{}",
                    torrent_info.info.name,
                    hydroxy_storage_io::file_region::INCOMPLETE_FILE_SUFFIX
                ));
                let final_path =
                    std::path::Path::new(&self.final_dir).join(&torrent_info.info.name);
                let final_part_path = std::path::Path::new(&self.final_dir).join(format!(
                    "{}{}",
                    torrent_info.info.name,
                    hydroxy_storage_io::file_region::INCOMPLETE_FILE_SUFFIX
                ));

                if temp_path.exists() || temp_part_path.exists() {
                    (temp.clone(), true)
                } else if final_path.exists() || final_part_path.exists() {
                    (self.final_dir.clone(), false)
                } else {
                    (temp.clone(), true)
                }
            }
            _ => (self.final_dir.clone(), false),
        };

        // filemap
        let piece_length = torrent_info.info.piece_length as u32;
        let mut initial_file_map = FileRegion::build_file_map(&torrent_info, &active_root_dir);
        let file_spans: Vec<(u64, u64)> = initial_file_map
            .iter()
            .map(|r| (r.offset_in_torrent, r.length))
            .collect();
        let total_torrent_size: u64 = initial_file_map.iter().map(|r| r.length).sum();
        if hot_state.file_priority.len() != initial_file_map.len() {
            hot_state
                .file_priority
                .resize(initial_file_map.len(), hydroxy_state::FILE_PRIORITY_NORMAL);
        }
        for (i, region) in initial_file_map.iter_mut().enumerate() {
            if region.is_padding {
                hot_state.file_priority[i] = hydroxy_state::FILE_PRIORITY_SKIP;
                region.skipped = true;
            } else {
                region.skipped = hot_state
                    .file_priority
                    .get(i)
                    .copied()
                    .unwrap_or(hydroxy_state::FILE_PRIORITY_NORMAL)
                    == hydroxy_state::FILE_PRIORITY_SKIP;
            }
        }
        FileRegion::sync_incomplete_paths(
            &mut initial_file_map,
            &hot_state.pieces,
            piece_length as u64,
        );
        let file_map = Arc::new(RwLock::new(initial_file_map));
        let parts_file: Option<Arc<PartsFile>> = if !torrent_info.info.files.is_empty() {
            let parts_path = std::path::PathBuf::from(format!(
                "{}/{}/.{}.parts",
                active_root_dir.trim_end_matches('/'),
                torrent_info.info.name,
                info_hash_sha1
            ));
            Some(Arc::new(PartsFile::load(parts_path).await))
        } else {
            None
        };
        let total_pieces = torrent_info.info.pieces.len() / 20;
        let torrent_name = torrent_info.info.name.clone();
        let torrent_announce = torrent_info.announce.clone();
        let piece_hashes = Arc::new(torrent_info.info.pieces.clone());
        let raw_info_bytes = Arc::new(torrent_info.other_infos.raw_info_bytes.clone());
        let webseed_layout = Arc::new(WebSeedLayout::from_torrent_info(&torrent_info));
        let webseed_urls = extract_http_webseeds(&torrent_info.url_list);
        let http_seed_urls = extract_hoffman_http_seeds(&torrent_info.http_seeds);

        let mut trackers = Vec::new();
        let mut seen_trackers = HashSet::new();
        for url in hot_state.trackers.iter() {
            let trimmed = url.trim();
            if !trimmed.is_empty() && seen_trackers.insert(trimmed.to_string()) {
                trackers.push(trimmed.to_string());
            }
        }
        if trackers.is_empty() && !torrent_announce.trim().is_empty() {
            trackers.push(torrent_announce.trim().to_string());
        }

        let is_private = torrent_info.is_private();

        let mut tracker_stats: Vec<TrackerStats> = Vec::new();

        if !is_private && self.dht_handle.is_some() {
            tracker_stats.push(TrackerStats {
                tier: 0,
                url: "[DHT]".to_string(),
                status: "Updating...".to_string(),
                peers: 0,
                interval: 120,
                next_announce: 0,
            });
        }

        if !is_private && self.lpd_handle.is_some() {
            tracker_stats.push(TrackerStats {
                tier: 0,
                url: "[LPD]".to_string(),
                status: "Updating...".to_string(),
                peers: 0,
                interval: 300,
                next_announce: 0,
            });
        }

        for (i, url) in trackers.iter().enumerate() {
            tracker_stats.push(TrackerStats {
                tier: i + 1,
                url: url.clone(),
                status: "Not contacted yet".to_string(),
                peers: 0,
                interval: 0,
                next_announce: 0,
            });
        }

        let file_stats: Vec<TorrentFileStats> = {
            let map = file_map.read().await;
            let root_dir_prefix = format!("{}/", active_root_dir.trim_end_matches('/'));
            map.iter()
                .enumerate()
                .filter(|(_, region)| !region.is_padding)
                .map(|(i, region)| {
                    let clean_path = region.final_path();
                    let name = std::path::Path::new(clean_path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| format!("file_{}", i));
                    let rel_path = clean_path
                        .strip_prefix(&root_dir_prefix)
                        .or_else(|| clean_path.strip_prefix(&active_root_dir))
                        .unwrap_or(clean_path)
                        .trim_start_matches('/')
                        .to_string();
                    let f_p = hot_state
                        .file_priority
                        .get(i)
                        .copied()
                        .unwrap_or(hydroxy_state::FILE_PRIORITY_NORMAL);
                    TorrentFileStats {
                        id: i,
                        name,
                        path: rel_path,
                        size: region.length,
                        offset: region.offset_in_torrent,
                        progress: 0.0,
                        priority: hydroxy_state::file_priority_label(f_p).to_string(),
                    }
                })
                .collect()
        };

        self.stats_registry.register_torrent(
            &info_hash_sha1,
            &torrent_name,
            &self.storage,
            &self.category,
            total_pieces,
            piece_length,
            total_torrent_size,
            tracker_stats,
            file_stats,
        );

        let any_file_exists = {
            let paths: Vec<String> = {
                let map = file_map.read().await;
                map.iter().map(|r| r.path.clone()).collect()
            };
            let mut found = false;
            for p in paths {
                let exists = if android_saf::is_saf_path(&p) {
                    let sp = p.clone();
                    tokio::task::spawn_blocking(move || android_saf::saf_exists(&sp))
                        .await
                        .unwrap_or(false)
                } else {
                    std::path::Path::new(&p).exists()
                };
                if exists {
                    found = true;
                    break;
                }
            }
            found
        };
        let has_saved_pieces = hot_state.pieces.iter().any(|&b| b != 0);

        // When a new torrent is added (or state had no verified pieces) and files exist on disk, recheck them
        if any_file_exists && !has_saved_pieces {
            self.stats_registry
                .set_status(&info_hash_sha1, Some("checking".to_string()));
            let map_guard = file_map.read().await;
            let recheck = crate::piece_verifier::verify_torrent_data_on_disk(
                &*map_guard,
                &piece_hashes,
                piece_length,
                total_torrent_size,
                total_pieces,
                parts_file.as_deref(),
                Some((&self.stats_registry, &info_hash_sha1)),
            )
            .await;
            drop(map_guard);

            hot_state.pieces = recheck.bitfield;
            hot_state.total_downloaded = recheck.completed_bytes;
            let _ = TorrentState::save_state(hot_state.clone()).await;
            {
                let mut map_guard = file_map.write().await;
                FileRegion::sync_incomplete_paths(
                    &mut *map_guard,
                    &hot_state.pieces,
                    piece_length as u64,
                );
            }
            self.stats_registry.set_initial_bitfield(
                &info_hash_sha1,
                &hot_state.pieces,
                recheck.completed_pieces,
                recheck.completed_bytes,
            );
            self.stats_registry.set_status(&info_hash_sha1, None);
        }

        // Piece Allocator
        let piece_allocator = Arc::new(Mutex::new(PieceAllocator::from_hotstate_bitfield(
            &hot_state.pieces,
            total_pieces,
        )));

        let (completed_pieces, completed_bytes) = {
            let alloc = piece_allocator.lock().await;
            (
                alloc.completed_pieces_count(),
                alloc.downloaded_bytes(piece_length, total_torrent_size),
            )
        };

        let initial_downloaded_bytes = hot_state
            .total_downloaded
            .max(completed_bytes)
            .min(total_torrent_size);
        let initial_uploaded_bytes = hot_state.total_uploaded;

        if hot_state.total_downloaded != initial_downloaded_bytes {
            hot_state.total_downloaded = initial_downloaded_bytes;
            let _ = TorrentState::save_state(hot_state.clone()).await;
        }

        self.stats_registry.set_initial_bitfield(
            &info_hash_sha1,
            &hot_state.pieces,
            completed_pieces,
            initial_downloaded_bytes,
        );
        self.stats_registry
            .set_uploaded_bytes(&info_hash_sha1, initial_uploaded_bytes);

        let mut is_paused = hot_state.paused == 1;
        let is_sequential = hot_state.sequential == 1;
        let is_super_seeding = hot_state.super_seeding == 1;
        let super_seeder = Arc::new(Mutex::new(SuperSeeder::new(
            total_pieces,
            is_super_seeding,
        )));
        {
            let mut alloc = piece_allocator.lock().await;
            alloc.sequential = is_sequential;
            let piece_prios = PieceAllocator::compute_piece_priorities(
                &file_spans,
                &hot_state.file_priority,
                piece_length as u64,
                total_pieces,
            );
            alloc.set_piece_priorities(piece_prios);
        }

        self.stats_registry
            .set_sequential(&info_hash_sha1, is_sequential);
        self.stats_registry
            .set_super_seeding(&info_hash_sha1, is_super_seeding);
        self.stats_registry.set_limits(
            &info_hash_sha1,
            hot_state.max_download_speed_kbps,
            hot_state.max_upload_speed_kbps,
            hot_state.max_peers,
        );
        let torrent_limits = TorrentLimits::new(
            Arc::clone(&self.limits),
            hot_state.max_download_speed_kbps,
            hot_state.max_upload_speed_kbps,
            hot_state.max_peers,
        );

        let all_done = piece_allocator.lock().await.all_complete();
        if all_done && is_in_temp {
            if let Some(ref temp) = self.temp_dir {
                let src = std::path::Path::new(temp).join(&torrent_info.info.name);
                let dst = std::path::Path::new(&self.final_dir).join(&torrent_info.info.name);
                info!(
                    target: "major",
                    "Completed torrent detected in temp directory. Moving '{}' to '{}'...",
                    src.display(),
                    dst.display()
                );
                let mut map_guard = file_map.write().await;
                if let Err(e) = hydroxy_storage_io::move_file_or_dir(&src, &dst).await {
                    warn!("Failed to move completed torrent to final directory: {}", e);
                } else {
                    let new_map = Self::rebuild_file_map_preserving_state(
                        &*map_guard,
                        &torrent_info,
                        &self.final_dir,
                    );
                    *map_guard = new_map;
                    if let Some(ref pf) = parts_file {
                        pf.set_path(std::path::PathBuf::from(format!(
                            "{}/{}/.{}.parts",
                            self.final_dir.trim_end_matches('/'),
                            torrent_info.info.name,
                            info_hash_sha1
                        )))
                        .await;
                    }
                    is_in_temp = false;
                    info!(
                        target: "major",
                        "Successfully moved completed torrent '{}' to final directory '{}'",
                        torrent_info.info.name,
                        self.final_dir
                    );
                }
            }
        }
        let mut has_download_slot = false;
        let mut has_upload_slot = false;
        let is_active_for_announce = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (_, mut upload_slot_rx) = mpsc::channel::<()>(1);

        let (mut slot_rx, is_active_now) = if all_done && !is_paused {
            let (active, rx) = self.queue_manager.acquire_upload_slot(info_hash).await;
            upload_slot_rx = rx;
            if active {
                has_upload_slot = true;
                info!(
                    target: "major",
                    "Torrent complete and seeding: ({})",
                    info_hash_sha1
                );
                self.stats_registry
                    .set_status(&info_hash_sha1, Some("seeding".to_string()));
                is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
            } else {
                has_upload_slot = false;
                self.stats_registry
                    .set_status(&info_hash_sha1, Some("completed".to_string()));
            }
            let (_, dl_rx) = mpsc::channel(1);
            (dl_rx, active)
        } else if is_paused {
            self.stats_registry
                .set_status(&info_hash_sha1, Some("paused".to_string()));
            let (_, rx) = mpsc::channel(1);
            (rx, false)
        } else {
            let (active, rx) = self.queue_manager.acquire_download_slot(info_hash).await;
            if active {
                has_download_slot = true;
                is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                self.stats_registry.set_status(&info_hash_sha1, None); // "downloading"
            } else {
                has_download_slot = false;
                self.stats_registry
                    .set_status(&info_hash_sha1, Some("queued".to_string()));
            }
            (rx, active)
        };

        // shared torrent state
        let torrent_state = Arc::new(Mutex::new(hot_state));

        // Generate one consistent peer_id for this entire torrent session
        let session_peer_id = get_peer_id();

        // Register with engine-wide inbound listener registry so incoming peers can connect
        let (inbound_tx, mut inbound_rx) = mpsc::channel::<InboundConnection>(32);
        self.inbound_registry
            .register(info_hash, session_peer_id, inbound_tx)
            .await;

        // Track connected peers to avoid spawning duplicate workers (both IPv4 and IPv6)
        let connected_peers: Arc<Mutex<HashSet<(IpAddr, u16)>>> =
            Arc::new(Mutex::new(HashSet::new()));
        let connected_peer_ids: Arc<Mutex<HashSet<[u8; 20]>>> =
            Arc::new(Mutex::new(HashSet::new()));
        let mut self_endpoints: HashSet<(IpAddr, u16)> = HashSet::new();
        let banned_peers: Arc<Mutex<HashSet<IpAddr>>> = Arc::new(Mutex::new(HashSet::new()));
        let peer_failed_pieces: Arc<Mutex<HashMap<IpAddr, usize>>> =
            Arc::new(Mutex::new(HashMap::new()));

        // Broadcast channel for notifying peer workers when pieces complete
        let (have_tx, _) = broadcast::channel::<u32>(128);

        // Worker supervision via JoinSet
        let mut worker_set: JoinSet<(IpAddr, u16, Result<(), EngineError>)> = JoinSet::new();
        let mut worker_handles: HashMap<(IpAddr, u16), tokio::task::AbortHandle> = HashMap::new();
        let mut webseed_set: JoinSet<()> = JoinSet::new();

        // Queue of discovered peers waiting for an open connection slot
        let mut peer_pool: VecDeque<Peer> = VecDeque::new();
        // Cooldown map for unreachable/failed peers so PEX does not endlessly re-dial dead IPs
        let mut failed_peers: HashMap<(IpAddr, u16), std::time::Instant> = HashMap::new();

        // Channel for announce tasks to stream newly discovered peers directly to the main loop
        let (new_peer_tx, mut new_peer_rx) = mpsc::channel::<Vec<Peer>>(64);

        let (initial_downloaded, initial_remaining) = {
            let alloc = piece_allocator.lock().await;
            (
                alloc.downloaded_bytes(piece_length, total_torrent_size),
                alloc.remaining_bytes(piece_length, total_torrent_size),
            )
        };

        // Start BEP 0019 (url-list) & BEP 0017 (httpseeds) HTTP seed workers if present and torrent needs pieces
        if !is_paused
            && !all_done
            && is_active_now
            && (!webseed_urls.is_empty() || !http_seed_urls.is_empty())
        {
            Self::spawn_webseed_workers(
                &mut webseed_set,
                &webseed_urls,
                &http_seed_urls,
                &webseed_layout,
                info_hash,
                total_pieces,
                piece_length,
                total_torrent_size,
                &piece_hashes,
                &piece_allocator,
                &file_map,
                &parts_file,
                &torrent_state,
                &self.stats_registry,
                have_tx.clone(),
                torrent_limits.download_bandwidth(),
            );
        }

        // Announce to all trackers concurrently in parallel, streaming peers as each tracker responds
        if !is_paused && is_active_now && !trackers.is_empty() {
            let init_trackers = trackers.clone();
            let init_stats = Arc::clone(&self.stats_registry);
            let init_hash_sha1 = info_hash_sha1.clone();
            let init_peer_tx = new_peer_tx.clone();
            let port = self.listen_port;
            let initial_event = if all_done && completed_pieces < total_pieces {
                Some(TrackerEvents::Paused)
            } else {
                Some(TrackerEvents::Started)
            };
            tokio::spawn(async move {
                Self::announce_to_trackers_stream(
                    &init_trackers,
                    &info_hash,
                    session_peer_id,
                    port,
                    initial_downloaded,
                    initial_uploaded_bytes,
                    initial_remaining,
                    initial_event,
                    Some((&init_stats, &init_hash_sha1)),
                    &init_peer_tx,
                )
                .await;
            });
        }

        // Announce to DHT and Local Peer Discovery if enabled and not private
        if !is_paused && (all_done || is_active_now) && !is_private {
            if let Some(ref lpd) = self.lpd_handle {
                lpd.register_swarm(
                    info_hash,
                    info_hash_sha1.clone(),
                    new_peer_tx.clone(),
                    Arc::clone(&self.stats_registry),
                )
                .await;
                lpd.announce_swarm(info_hash).await;
            }
            if let Some(dht) = self.dht_handle.clone() {
                let dht_hash = info_hash;
                let dht_port = self.listen_port;
                let dht_peer_tx = new_peer_tx.clone();
                let dht_stats = Arc::clone(&self.stats_registry);
                let dht_hash_sha1 = info_hash_sha1.clone();
                tokio::spawn(async move {
                    Self::announce_dht(
                        dht,
                        dht_hash,
                        dht_port,
                        dht_peer_tx,
                        dht_stats,
                        dht_hash_sha1,
                    )
                    .await;
                });
            }
        }

        // Spawn periodic re-announce background task
        let re_announce_trackers = trackers.clone();
        let re_announce_info_hash = info_hash;
        let re_announce_info_hash_sha1 = info_hash_sha1.clone();
        let re_announce_stats = Arc::clone(&self.stats_registry);
        let re_announce_allocator = Arc::clone(&piece_allocator);
        let re_announce_peer_tx = new_peer_tx.clone();
        let re_announce_port = self.listen_port;
        let initially_complete = all_done;
        let re_announce_active = Arc::clone(&is_active_for_announce);
        let re_announce_dht = if !is_private {
            self.dht_handle.clone()
        } else {
            None
        };

        let re_announce_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(120));
            interval.tick().await; // skip the first immediate tick

            let mut completed_sent = initially_complete;

            loop {
                interval.tick().await;

                if !re_announce_active.load(std::sync::atomic::Ordering::Relaxed) {
                    continue; // Skip announcing while queued or paused
                }

                let (is_complete, downloaded, remaining) = {
                    let alloc = re_announce_allocator.lock().await;
                    (
                        alloc.all_complete(),
                        alloc.downloaded_bytes(piece_length, total_torrent_size),
                        alloc.remaining_bytes(piece_length, total_torrent_size),
                    )
                };

                let uploaded = re_announce_stats
                    .snapshot_torrent(&re_announce_info_hash_sha1)
                    .map(|s| s.uploaded_bytes)
                    .unwrap_or(0);

                let event = if is_complete && !completed_sent {
                    completed_sent = true;
                    info!("All pieces complete — sending completed announce to trackers");
                    Some(TrackerEvents::Completed)
                } else {
                    None
                };

                let due_trackers: Vec<String> = if event.is_some() {
                    re_announce_trackers.clone()
                } else {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let tracker_snaps =
                        re_announce_stats.snapshot_trackers(&re_announce_info_hash_sha1);
                    re_announce_trackers
                        .iter()
                        .filter(|url| {
                            tracker_snaps
                                .iter()
                                .find(|t| &t.url == *url)
                                .map(|t| t.next_announce <= now)
                                .unwrap_or(true)
                        })
                        .cloned()
                        .collect()
                };

                if !due_trackers.is_empty() {
                    info!(
                        "Re-announcing to {}/{} due trackers (seeding={}) for fresh peers...",
                        due_trackers.len(),
                        re_announce_trackers.len(),
                        is_complete
                    );
                    Self::announce_to_trackers_stream(
                        &due_trackers,
                        &re_announce_info_hash,
                        session_peer_id,
                        re_announce_port,
                        downloaded,
                        uploaded,
                        remaining,
                        event,
                        Some((&re_announce_stats, &re_announce_info_hash_sha1)),
                        &re_announce_peer_tx,
                    )
                    .await;
                }

                if let Some(ref dht) = re_announce_dht {
                    let dht_clone = dht.clone();
                    let dht_hash = re_announce_info_hash;
                    let dht_port = re_announce_port;
                    let dht_peer_tx = re_announce_peer_tx.clone();
                    let dht_stats = Arc::clone(&re_announce_stats);
                    let dht_hash_sha1 = re_announce_info_hash_sha1.clone();
                    tokio::spawn(async move {
                        Self::announce_dht(
                            dht_clone,
                            dht_hash,
                            dht_port,
                            dht_peer_tx,
                            dht_stats,
                            dht_hash_sha1,
                        )
                        .await;
                    });
                }
            }
        });

        // Inactivity / stall tracking for queue quota management
        let mut zero_speed_since: Option<std::time::Instant> = None;
        let mut low_speed_since: Option<std::time::Instant> = None;
        let mut is_stalled = false;
        let mut stall_check_interval = tokio::time::interval(std::time::Duration::from_secs(5));
        stall_check_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut task_have_rx = have_tx.subscribe();

        // Main supervision loop: watch for commands, finished workers & new peers
        loop {
            tokio::select! {
                have_res = task_have_rx.recv() => {
                    match have_res {
                        Ok(piece_idx) => {
                            Self::finalize_completed_files_for_piece(
                                &file_map,
                                &piece_allocator,
                                piece_idx,
                                piece_length as u64,
                                total_torrent_size,
                            )
                            .await;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            Self::finalize_all_completed_files(
                                &file_map,
                                &piece_allocator,
                                piece_length as u64,
                            )
                            .await;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                    }
                    if piece_allocator.lock().await.all_complete() {
                        Self::finalize_all_completed_files(
                            &file_map,
                            &piece_allocator,
                            piece_length as u64,
                        )
                        .await;
                        webseed_set.shutdown().await;
                        if is_in_temp {
                            if let Some(ref temp) = self.temp_dir {
                                let src = std::path::Path::new(temp).join(&torrent_info.info.name);
                                let dst = std::path::Path::new(&self.final_dir).join(&torrent_info.info.name);
                                info!(
                                    target: "major",
                                    "Download complete! Moving '{}' from '{}' to '{}'...",
                                    torrent_info.info.name,
                                    src.display(),
                                    dst.display()
                                );
                                let mut map_guard = file_map.write().await;
                                if let Err(e) = hydroxy_storage_io::move_file_or_dir(&src, &dst).await {
                                    warn!("Failed to move completed torrent to final directory: {}", e);
                                } else {
                                    let new_map = Self::rebuild_file_map_preserving_state(
                                        &*map_guard,
                                        &torrent_info,
                                        &self.final_dir,
                                    );
                                    *map_guard = new_map;
                                    if let Some(ref pf) = parts_file {
                                        pf.set_path(std::path::PathBuf::from(format!(
                                            "{}/{}/.{}.parts",
                                            self.final_dir.trim_end_matches('/'),
                                            torrent_info.info.name,
                                            info_hash_sha1
                                        )))
                                        .await;
                                    }
                                    is_in_temp = false;
                                    info!(
                                        target: "major",
                                        "Successfully moved completed torrent '{}' to final directory '{}'",
                                        torrent_info.info.name,
                                        self.final_dir
                                    );
                                }
                            }
                        }
                        if has_download_slot {
                            has_download_slot = false;
                            is_stalled = false;
                            zero_speed_since = None;
                            low_speed_since = None;
                            self.queue_manager.release_download_slot(&info_hash).await;
                        }
                        let (actual_completed, actual_bytes) = {
                            let alloc = piece_allocator.lock().await;
                            (
                                alloc.completed_pieces_count(),
                                alloc.downloaded_bytes(piece_length, total_torrent_size),
                            )
                        };
                        self.stats_registry.set_initial_progress(
                            &info_hash_sha1,
                            actual_completed,
                            actual_bytes,
                        );
                        self.stats_registry.promote_choked_peers_for_seeding(&info_hash_sha1);
                        if !has_upload_slot {
                            let (active, rx) = self.queue_manager.acquire_upload_slot(info_hash).await;
                            upload_slot_rx = rx;
                            if active {
                                has_upload_slot = true;
                                is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                                info!(
                                    target: "major",
                                    "Torrent download complete — now seeding ({})",
                                    info_hash_sha1
                                );
                                self.stats_registry.set_status(&info_hash_sha1, Some("seeding".to_string()));
                            } else {
                                has_upload_slot = false;
                                is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                worker_set.shutdown().await;
                                worker_handles.clear();
                            connected_peers.lock().await.clear();
                                connected_peer_ids.lock().await.clear();
                                self.stats_registry.clear_peers(&info_hash_sha1);
                                info!(
                                    target: "major",
                                    "Torrent download complete — queued for seeding ({})",
                                    info_hash_sha1
                                );
                                self.stats_registry.set_status(&info_hash_sha1, Some("completed".to_string()));
                            }
                        }
                    }
                }
                _ = stall_check_interval.tick() => {
                    // Enforce updated peer cap (e.g., if global max_peers_per_torrent was lowered)
                    Self::trim_excess_peers(
                        &mut worker_handles,
                        &connected_peers,
                        &mut peer_pool,
                        &self.stats_registry,
                        &info_hash_sha1,
                        torrent_limits.effective_max_peers(),
                    )
                    .await;

                    // When downloading at peer capacity with untried candidates in `peer_pool`,
                    // rotate out long-choked / 0 B/s peers so small `max_peers` limits (e.g. 1..5)
                    // don't get stuck holding unproductive connections forever.
                    if !is_paused && has_download_slot && !peer_pool.is_empty() {
                        let is_done = piece_allocator.lock().await.all_complete();
                        let cap = torrent_limits.effective_max_peers();
                        if !is_done && cap > 0 && worker_handles.len() >= cap {
                            let rotated = Self::rotate_unproductive_peers(
                                &mut worker_handles,
                                &connected_peers,
                                &mut peer_pool,
                                &self.stats_registry,
                                &info_hash_sha1,
                                cap,
                            )
                            .await;
                            if rotated > 0 {
                                while let Some(peer) = peer_pool.pop_front() {
                                    match Self::spawn_worker_if_new(
                                        &mut worker_set,
                                        &mut worker_handles,
                                        &connected_peers,
                                        &connected_peer_ids,
                                        &banned_peers,
                                        &peer_failed_pieces,
                                        peer.clone(),
                                        info_hash,
                                        session_peer_id,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &raw_info_bytes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        new_peer_tx.clone(),
                                        self.dht_handle.clone(),
                                        is_private,
                                        &torrent_limits,
                                        &super_seeder,
                                    )
                                    .await
                                    {
                                        SpawnPeerOutcome::Spawned
                                        | SpawnPeerOutcome::AlreadyConnected
                                        | SpawnPeerOutcome::Banned => {}
                                        SpawnPeerOutcome::AtCapacity => {
                                            peer_pool.push_front(peer);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Periodically persist updated uploaded/downloaded byte totals to .hot_state (especially while seeding)
                    if let Some(snap) = self.stats_registry.snapshot_torrent(&info_hash_sha1) {
                        let mut state = torrent_state.lock().await;
                        let new_dl = state.total_downloaded.max(snap.downloaded_bytes).min(total_torrent_size);
                        let new_ul = state.total_uploaded.max(snap.uploaded_bytes);
                        if new_dl != state.total_downloaded || new_ul != state.total_uploaded {
                            state.total_downloaded = new_dl;
                            state.total_uploaded = new_ul;
                            let snapshot = state.clone();
                            drop(state);
                            let _ = TorrentState::save_state(snapshot).await;
                        }
                    }

                    // Only evaluate stall for actively downloading torrents that have not completed
                    if has_download_slot && !is_paused {
                        let is_done = piece_allocator.lock().await.all_complete();
                        if !is_done {
                            let speed = self.stats_registry
                                .snapshot_torrent(&info_hash_sha1)
                                .map(|s| s.download_speed)
                                .unwrap_or(0.0);

                            let slow_threshold = self.queue_manager.slow_dl_threshold().await;
                            let slow_inactive = self.queue_manager.slow_inactive_duration().await;

                            // 1. Slow-speed tracking for qBittorrent queue management:
                            // If speed < slow_threshold for >= slow_inactive, mark as slow so waiting torrents can race
                            if speed < slow_threshold {
                                match low_speed_since {
                                    None => {
                                        low_speed_since = Some(std::time::Instant::now());
                                    }
                                    Some(since) => {
                                        if since.elapsed() >= slow_inactive {
                                            self.queue_manager.report_speed(&info_hash, speed, true).await;
                                        }
                                    }
                                }
                            } else {
                                low_speed_since = None;
                                self.queue_manager.report_speed(&info_hash, speed, false).await;
                                if is_stalled {
                                    is_stalled = false;
                                    self.stats_registry.set_status(&info_hash_sha1, None);
                                    info!(
                                        "Torrent {} resumed active downloading ({:.1} B/s)",
                                        info_hash_sha1, speed
                                    );
                                }
                            }

                            // 2. Completely stalled tracking (speed <= 10.0 B/s for 60s):
                            // If completely dead with no speed and other torrents are waiting in queue, yield slot to rotate
                            if speed <= 10.0 {
                                match zero_speed_since {
                                    None => {
                                        zero_speed_since = Some(std::time::Instant::now());
                                    }
                                    Some(since) => {
                                        // After 60 seconds of 0 B/s, mark status as stalled in registry
                                        if since.elapsed() >= std::time::Duration::from_secs(60) {
                                            if !is_stalled {
                                                is_stalled = true;
                                                self.stats_registry.set_status(&info_hash_sha1, Some("stalled".to_string()));
                                                info!(
                                                    "Torrent {} is stalled (0 B/s for >60s)",
                                                    info_hash_sha1
                                                );
                                            }

                                            // If other torrents are waiting in queue, yield active slot to rotate and fill download quota
                                            if self.queue_manager.has_waiting().await {
                                                info!(
                                                    "Torrent {} yielding active slot to waiting queue for rotation",
                                                    info_hash_sha1
                                                );
                                                has_download_slot = false;
                                                zero_speed_since = None;
                                                low_speed_since = None;
                                                is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                                worker_set.shutdown().await;
                                                webseed_set.shutdown().await;
                                                if let Some(ref lpd) = self.lpd_handle {
                                                    lpd.unregister_swarm(&info_hash).await;
                                                }
                                                piece_allocator.lock().await.reset_in_progress();
                                                worker_handles.clear();
                            connected_peers.lock().await.clear();
                                                connected_peer_ids.lock().await.clear();
                                                self.stats_registry.clear_peers(&info_hash_sha1);

                                                slot_rx = self.queue_manager.yield_stalled_slot(info_hash).await;
                                            }
                                        }
                                    }
                                }
                            } else {
                                zero_speed_since = None;
                            }
                        }
                    }
                }
                cmd_opt = cmd_rx.recv() => {
                    let cmd = match cmd_opt {
                        Some(c) => c,
                        None => {
                            info!("Command channel closed for torrent {}", info_hash_sha1);
                            break;
                        }
                    };
                    match cmd {
                        TorrentCommand::Remove | TorrentCommand::Shutdown => {
                            info!(target: "major", "Stopping torrent task ({:?}): {}", cmd, info_hash_sha1);
                            is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                            re_announce_handle.abort();
                            worker_set.shutdown().await;
                            webseed_set.shutdown().await;
                            if let Some(ref lpd) = self.lpd_handle {
                                lpd.unregister_swarm(&info_hash).await;
                            }
                            // Preserve known-good active peers at the front of `peer_pool` before
                            // clearing connections so Resume reconnects to fast peers first.
                            {
                                let mut active_snaps = self.stats_registry.snapshot_peers(&info_hash_sha1);
                                active_snaps.sort_by(|a, b| {
                                    (a.download_speed + a.upload_speed)
                                        .total_cmp(&(b.download_speed + b.upload_speed))
                                });
                                for p in active_snaps {
                                    if p.download_speed > 0.0 || p.upload_speed > 0.0 {
                                        peer_pool.retain(|x| !(x.ip_addr == p.ip_addr && x.port == p.port));
                                        peer_pool.push_front(Peer {
                                            ip_addr: p.ip_addr,
                                            port: p.port,
                                        });
                                    }
                                }
                            }
                            piece_allocator.lock().await.reset_in_progress();
                            worker_handles.clear();
                            connected_peers.lock().await.clear();
                            connected_peer_ids.lock().await.clear();
                            self.stats_registry.clear_peers(&info_hash_sha1);
                            peer_pool.clear();
                            peer_pool.shrink_to_fit();
                            self.inbound_registry.unregister(&info_hash).await;
                            self.queue_manager.release_download_slot(&info_hash).await;
                            self.queue_manager.release_upload_slot(&info_hash).await;
                            if cmd == TorrentCommand::Shutdown {
                                if let Some(snap) = self.stats_registry.snapshot_torrent(&info_hash_sha1) {
                                    let mut state = torrent_state.lock().await;
                                    state.total_downloaded = state.total_downloaded.max(snap.downloaded_bytes).min(total_torrent_size);
                                    state.total_uploaded = state.total_uploaded.max(snap.uploaded_bytes);
                                    let _ = TorrentState::save_state(state.clone()).await;
                                }
                            }
                            break;
                        }
                        TorrentCommand::Pause => {
                            info!(target: "major", "Torrent paused: {}", info_hash_sha1);
                            is_paused = true;
                            has_download_slot = false;
                            has_upload_slot = false;
                            is_stalled = false;
                            zero_speed_since = None;
                            low_speed_since = None;
                            is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                            self.queue_manager.release_download_slot(&info_hash).await;
                            self.queue_manager.release_upload_slot(&info_hash).await;
                            worker_set.shutdown().await;
                            webseed_set.shutdown().await;
                            if let Some(ref lpd) = self.lpd_handle {
                                lpd.unregister_swarm(&info_hash).await;
                            }
                            // Preserve known-good active peers at the front of `peer_pool` before
                            // clearing connections so Resume reconnects to fast peers first.
                            {
                                let mut active_snaps = self.stats_registry.snapshot_peers(&info_hash_sha1);
                                active_snaps.sort_by(|a, b| {
                                    (a.download_speed + a.upload_speed)
                                        .total_cmp(&(b.download_speed + b.upload_speed))
                                });
                                for p in active_snaps {
                                    if p.download_speed > 0.0 || p.upload_speed > 0.0 {
                                        peer_pool.retain(|x| !(x.ip_addr == p.ip_addr && x.port == p.port));
                                        peer_pool.push_front(Peer {
                                            ip_addr: p.ip_addr,
                                            port: p.port,
                                        });
                                    }
                                }
                            }
                            piece_allocator.lock().await.reset_in_progress();
                            worker_handles.clear();
                            connected_peers.lock().await.clear();
                            connected_peer_ids.lock().await.clear();
                            self.stats_registry.clear_peers(&info_hash_sha1);
                            self.stats_registry.set_status(&info_hash_sha1, Some("paused".to_string()));
                            let snap = self.stats_registry.snapshot_torrent(&info_hash_sha1);
                            let mut state = torrent_state.lock().await;
                            state.paused = 1;
                            if let Some(ref s) = snap {
                                state.total_downloaded = state.total_downloaded.max(s.downloaded_bytes).min(total_torrent_size);
                                state.total_uploaded = state.total_uploaded.max(s.uploaded_bytes);
                            }
                            let ul = state.total_uploaded;
                            let _ = TorrentState::save_state(state.clone()).await;

                            if !trackers.is_empty() {
                                let (dl, rem) = {
                                    let alloc = piece_allocator.lock().await;
                                    (
                                        alloc.downloaded_bytes(piece_length, total_torrent_size),
                                        alloc.remaining_bytes(piece_length, total_torrent_size),
                                    )
                                };
                                let pause_trackers = trackers.clone();
                                let pause_port = self.listen_port;
                                tokio::spawn(async move {
                                    let _ = Self::announce_to_trackers(
                                        &pause_trackers,
                                        &info_hash,
                                        session_peer_id,
                                        pause_port,
                                        dl,
                                        ul,
                                        rem,
                                        Some(TrackerEvents::Stopped),
                                        None,
                                    )
                                    .await;
                                });
                            }
                        }
                        TorrentCommand::SetSequential(val) => {
                            info!("Setting sequential download = {} for torrent {}", val, info_hash_sha1);
                            piece_allocator.lock().await.sequential = val;
                            self.stats_registry.set_sequential(&info_hash_sha1, val);
                            let mut state = torrent_state.lock().await;
                            state.sequential = if val { 1 } else { 0 };
                            let _ = TorrentState::save_state(state.clone()).await;
                        }

                        TorrentCommand::SetSuperSeeding(val) => {
                            info!(
                                "BEP 0016: Setting super_seeding = {} for torrent {}",
                                val, info_hash_sha1
                            );
                            super_seeder.lock().await.set_enabled(val);
                            self.stats_registry.set_super_seeding(&info_hash_sha1, val);
                            let mut state = torrent_state.lock().await;
                            state.super_seeding = if val { 1 } else { 0 };
                            let _ = TorrentState::save_state(state.clone()).await;
                        }

                        TorrentCommand::SetLimits {
                            max_download_speed_kbps,
                            max_upload_speed_kbps,
                            max_peers,
                        } => {
                            info!(
                                "Setting per-torrent limits for {}: dl={} KB/s, ul={} KB/s, max_peers={}",
                                info_hash_sha1,
                                max_download_speed_kbps,
                                max_upload_speed_kbps,
                                max_peers
                            );
                            torrent_limits.update(
                                max_download_speed_kbps,
                                max_upload_speed_kbps,
                                max_peers,
                            );
                            self.stats_registry.set_limits(
                                &info_hash_sha1,
                                max_download_speed_kbps,
                                max_upload_speed_kbps,
                                max_peers,
                            );
                            let mut state = torrent_state.lock().await;
                            state.max_download_speed_kbps = max_download_speed_kbps;
                            state.max_upload_speed_kbps = max_upload_speed_kbps;
                            state.max_peers = max_peers;
                            let _ = TorrentState::save_state(state.clone()).await;
                            drop(state);

                            Self::trim_excess_peers(
                                &mut worker_handles,
                                &connected_peers,
                                &mut peer_pool,
                                &self.stats_registry,
                                &info_hash_sha1,
                                torrent_limits.effective_max_peers(),
                            )
                            .await;

                            let can_connect = has_download_slot || has_upload_slot;
                            if !is_paused && can_connect {
                                while let Some(peer) = peer_pool.pop_front() {
                                    match Self::spawn_worker_if_new(
                                        &mut worker_set,
                                        &mut worker_handles,
                                        &connected_peers,
                                        &connected_peer_ids,
                                        &banned_peers,
                                        &peer_failed_pieces,
                                        peer.clone(),
                                        info_hash,
                                        session_peer_id,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &raw_info_bytes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        new_peer_tx.clone(),
                                        self.dht_handle.clone(),
                                        is_private,
                                        &torrent_limits,
                                        &super_seeder,
                                    )
                                    .await
                                    {
                                        SpawnPeerOutcome::Spawned
                                        | SpawnPeerOutcome::AlreadyConnected
                                        | SpawnPeerOutcome::Banned => {}
                                        SpawnPeerOutcome::AtCapacity => {
                                            peer_pool.push_front(peer);
                                            break;
                                        }
                                    }
                                }
                            }
                        }


                        TorrentCommand::SetFilePriorities(updates) => {
                            let updated_file_priorities = {
                                let mut state = torrent_state.lock().await;
                                if state.file_priority.len() != file_spans.len() {
                                    state.file_priority.resize(
                                        file_spans.len(),
                                        hydroxy_state::FILE_PRIORITY_NORMAL,
                                    );
                                }
                                let padding_flags: Vec<bool> = {
                                    let map = file_map.read().await;
                                    map.iter().map(|r| r.is_padding).collect()
                                };
                                for (file_idx, raw_prio) in updates {
                                    if file_idx < state.file_priority.len()
                                        && !padding_flags.get(file_idx).copied().unwrap_or(false)
                                    {
                                        state.file_priority[file_idx] =
                                            hydroxy_state::limit_file_priority(raw_prio);
                                    }
                                }
                                let snapshot = state.file_priority.clone();
                                let _ = TorrentState::save_state(state.clone()).await;
                                snapshot
                            };

                            // Keep `file_map[i].skipped` and `.hot_part` suffixes in sync,
                            // then flush any `.parts` boundary pieces into newly un-skipped files.
                            {
                                let bitfield = piece_allocator.lock().await.to_bitfield(total_pieces);
                                let mut map = file_map.write().await;
                                for (i, region) in map.iter_mut().enumerate() {
                                    if region.is_padding {
                                        region.skipped = true;
                                    } else {
                                        region.skipped = updated_file_priorities
                                            .get(i)
                                            .copied()
                                            .unwrap_or(hydroxy_state::FILE_PRIORITY_NORMAL)
                                            == hydroxy_state::FILE_PRIORITY_SKIP;
                                    }
                                }
                                FileRegion::sync_incomplete_paths(
                                    &mut *map,
                                    &bitfield,
                                    piece_length as u64,
                                );
                            }
                            if let Some(ref pf) = parts_file {
                                let cached = pf.all_pieces().await;
                                if !cached.is_empty() {
                                    let map = file_map.read().await;
                                    let mut to_prune = Vec::new();
                                    for (p_idx, p_data) in cached {
                                        let _ = PieceIO::write_piece_to_disk_with_parts(
                                            &*map,
                                            p_idx,
                                            piece_length,
                                            &p_data,
                                            None,
                                        )
                                        .await;
                                        let p_start = p_idx as u64 * piece_length as u64;
                                        let p_end = p_start + p_data.len() as u64;
                                        let still_overlaps_skipped = map.iter().any(|r| {
                                            r.skipped
                                                && p_start < (r.offset_in_torrent + r.length)
                                                && p_end > r.offset_in_torrent
                                        });
                                        if !still_overlaps_skipped {
                                            to_prune.push(p_idx);
                                        }
                                    }
                                    drop(map);
                                    let _ = pf.remove_pieces(&to_prune).await;
                                }
                            }

                            let piece_prios = PieceAllocator::compute_piece_priorities(
                                &file_spans,
                                &updated_file_priorities,
                                piece_length as u64,
                                total_pieces,
                            );
                            let all_done = {
                                let mut alloc = piece_allocator.lock().await;
                                alloc.set_piece_priorities(piece_prios);
                                alloc.all_complete()
                            };

                            self.stats_registry
                                .set_file_priorities(&info_hash_sha1, &updated_file_priorities);

                            if !is_paused {
                                if all_done {
                                    if has_download_slot {
                                        self.queue_manager.release_download_slot(&info_hash).await;
                                        has_download_slot = false;
                                    }
                                    if !has_upload_slot {
                                        let (active, rx) =
                                            self.queue_manager.acquire_upload_slot(info_hash).await;
                                        upload_slot_rx = rx;
                                        has_upload_slot = active;
                                    }
                                    if has_upload_slot {
                                        is_active_for_announce
                                            .store(true, std::sync::atomic::Ordering::Relaxed);
                                        self.stats_registry
                                            .set_status(&info_hash_sha1, Some("seeding".to_string()));
                                    } else {
                                        is_active_for_announce
                                            .store(false, std::sync::atomic::Ordering::Relaxed);
                                        worker_set.shutdown().await;
                                        worker_handles.clear();
                            connected_peers.lock().await.clear();
                                        connected_peer_ids.lock().await.clear();
                                        self.stats_registry.clear_peers(&info_hash_sha1);
                                        self.stats_registry.set_status(
                                            &info_hash_sha1,
                                            Some("completed".to_string()),
                                        );
                                    }
                                } else if !has_download_slot {
                                    if has_upload_slot {
                                        self.queue_manager.release_upload_slot(&info_hash).await;
                                        has_upload_slot = false;
                                    }
                                    let (active, rx) =
                                        self.queue_manager.acquire_download_slot(info_hash).await;
                                    slot_rx = rx;
                                    if active {
                                        has_download_slot = true;
                                        is_stalled = false;
                                        zero_speed_since = None;
                                        low_speed_since = None;
                                        is_active_for_announce
                                            .store(true, std::sync::atomic::Ordering::Relaxed);
                                        self.stats_registry.set_status(&info_hash_sha1, None);
                                    } else {
                                        is_active_for_announce
                                            .store(false, std::sync::atomic::Ordering::Relaxed);
                                        self.stats_registry.set_status(
                                            &info_hash_sha1,
                                            Some("queued".to_string()),
                                        );
                                    }
                                } else {
                                    is_stalled = false;
                                    zero_speed_since = None;
                                    low_speed_since = None;
                                    self.stats_registry.set_status(&info_hash_sha1, None);
                                }
                            }
                            info!(
                                "Updated file priorities for torrent {} (all_done={})",
                                info_hash_sha1, all_done
                            );
                        }

                        TorrentCommand::Resume => {
                            info!(target: "major", "Torrent resumed: {}", info_hash_sha1);
                            is_paused = false;
                            is_stalled = false;
                            zero_speed_since = None;
                            low_speed_since = None;
                            let mut state = torrent_state.lock().await;
                            state.paused = 0;
                            let _ = TorrentState::save_state(state.clone()).await;
                            drop(state);

                            // Ensure any stale Downloading piece states are reset to Missing on resume
                            piece_allocator.lock().await.reset_in_progress();

                            let all_done = piece_allocator.lock().await.all_complete();
                            if all_done {
                                let (active, rx) = self.queue_manager.acquire_upload_slot(info_hash).await;
                                upload_slot_rx = rx;
                                if active {
                                    has_upload_slot = true;
                                    is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                                    self.stats_registry.set_status(&info_hash_sha1, Some("seeding".to_string()));
                                } else {
                                    has_upload_slot = false;
                                    is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                    self.stats_registry.set_status(&info_hash_sha1, Some("completed".to_string()));
                                }
                            } else {
                                let (active, rx) = self.queue_manager.acquire_download_slot(info_hash).await;
                                slot_rx = rx;
                                if active {
                                    has_download_slot = true;
                                    is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                                    self.stats_registry.set_status(&info_hash_sha1, None);
                                } else {
                                    has_download_slot = false;
                                    is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                    self.stats_registry.set_status(&info_hash_sha1, Some("queued".to_string()));
                                }
                            }

                            let can_run = has_download_slot || has_upload_slot;
                            if can_run {
                                if !is_private {
                                    if let Some(ref lpd) = self.lpd_handle {
                                        lpd.register_swarm(
                                            info_hash,
                                            info_hash_sha1.clone(),
                                            new_peer_tx.clone(),
                                            Arc::clone(&self.stats_registry),
                                        )
                                        .await;
                                        lpd.announce_swarm(info_hash).await;
                                    }
                                }
                            if has_download_slot && !all_done && (!webseed_urls.is_empty() || !http_seed_urls.is_empty()) {
                                    Self::spawn_webseed_workers(
                                        &mut webseed_set,
                                        &webseed_urls,
                                        &http_seed_urls,
                                        &webseed_layout,
                                        info_hash,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        torrent_limits.download_bandwidth(),
                                    );
                                }
                                while let Some(peer) = peer_pool.pop_front() {
                                    match Self::spawn_worker_if_new(
                                        &mut worker_set,
                                        &mut worker_handles,
                                        &connected_peers,
                                        &connected_peer_ids,
                                        &banned_peers,
                                        &peer_failed_pieces,
                                        peer.clone(),
                                        info_hash,
                                        session_peer_id,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &raw_info_bytes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        new_peer_tx.clone(),
                                        self.dht_handle.clone(),
                                        is_private,
                                        &torrent_limits,
                                        &super_seeder,
                                    )
                                    .await
                                    {
                                        SpawnPeerOutcome::Spawned
                                        | SpawnPeerOutcome::AlreadyConnected
                                        | SpawnPeerOutcome::Banned => {}
                                        SpawnPeerOutcome::AtCapacity => {
                                            peer_pool.push_front(peer);
                                            break;
                                        }
                                    }
                                }

                                let half_peer_cap = {
                                    let cap = torrent_limits.effective_max_peers();
                                    if cap == 0 { 25 } else { (cap / 2).max(1) }
                                };
                                if worker_set.len() < half_peer_cap {
                                    if !trackers.is_empty() {
                                        let (dl, rem) = {
                                            let alloc = piece_allocator.lock().await;
                                            (
                                                alloc.downloaded_bytes(piece_length, total_torrent_size),
                                                alloc.remaining_bytes(piece_length, total_torrent_size),
                                            )
                                        };
                                        let resume_trackers = trackers.clone();
                                        let resume_stats = Arc::clone(&self.stats_registry);
                                        let resume_hash_sha1 = info_hash_sha1.clone();
                                        let resume_peer_tx = new_peer_tx.clone();
                                        let resume_port = self.listen_port;
                                        tokio::spawn(async move {
                                            Self::announce_to_trackers_stream(
                                                &resume_trackers,
                                                &info_hash,
                                                session_peer_id,
                                                resume_port,
                                                dl,
                                                0,
                                                rem,
                                                None,
                                                Some((&resume_stats, &resume_hash_sha1)),
                                                &resume_peer_tx,
                                            )
                                            .await;
                                        });
                                    }

                                    if !is_private {
                                        if let Some(dht) = self.dht_handle.clone() {
                                            let dht_hash = info_hash;
                                            let dht_port = self.listen_port;
                                            let dht_peer_tx = new_peer_tx.clone();
                                            let dht_stats = Arc::clone(&self.stats_registry);
                                            let dht_hash_sha1 = info_hash_sha1.clone();
                                            tokio::spawn(async move {
                                                Self::announce_dht(
                                                    dht,
                                                    dht_hash,
                                                    dht_port,
                                                    dht_peer_tx,
                                                    dht_stats,
                                                    dht_hash_sha1,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                }
                            }
                        }

                        TorrentCommand::Recheck => {
                            info!(target: "major", "Force recheck initiated for: {}", info_hash_sha1);
                            worker_set.shutdown().await;
                            webseed_set.shutdown().await;
                            // Preserve known-good active peers at the front of `peer_pool` before
                            // clearing connections so Resume reconnects to fast peers first.
                            {
                                let mut active_snaps = self.stats_registry.snapshot_peers(&info_hash_sha1);
                                active_snaps.sort_by(|a, b| {
                                    (a.download_speed + a.upload_speed)
                                        .total_cmp(&(b.download_speed + b.upload_speed))
                                });
                                for p in active_snaps {
                                    if p.download_speed > 0.0 || p.upload_speed > 0.0 {
                                        peer_pool.retain(|x| !(x.ip_addr == p.ip_addr && x.port == p.port));
                                        peer_pool.push_front(Peer {
                                            ip_addr: p.ip_addr,
                                            port: p.port,
                                        });
                                    }
                                }
                            }
                            piece_allocator.lock().await.reset_in_progress();
                            worker_handles.clear();
                            connected_peers.lock().await.clear();
                            connected_peer_ids.lock().await.clear();
                            self.stats_registry.clear_peers(&info_hash_sha1);
                            self.stats_registry.set_status(&info_hash_sha1, Some("checking".to_string()));

                            // Before recheck, if a user placed a non-suffixed file on disk
                            // where we expected `.hot_part`, switch to that file so it verifies.
                            {
                                let mut map = file_map.write().await;
                                for region in map.iter_mut() {
                                    if !android_saf::is_saf_path(&region.path)
                                        && region.is_incomplete_path()
                                        && !std::path::Path::new(&region.path).exists()
                                        && std::path::Path::new(region.final_path()).exists()
                                    {
                                        region.path = region.final_path().to_string();
                                    }
                                }
                            }

                            let recheck = {
                                let map = file_map.read().await;
                                crate::piece_verifier::verify_torrent_data_on_disk(
                                    &*map,
                                    &piece_hashes,
                                    piece_length,
                                    total_torrent_size,
                                    total_pieces,
                                    parts_file.as_deref(),
                                    Some((&self.stats_registry, &info_hash_sha1)),
                                ).await
                            };

                            {
                                let mut map = file_map.write().await;
                                FileRegion::sync_incomplete_paths(
                                    &mut *map,
                                    &recheck.bitfield,
                                    piece_length as u64,
                                );
                            }

                            let file_priorities = {
                                let mut state = torrent_state.lock().await;
                                state.pieces = recheck.bitfield.clone();
                                state.total_downloaded = recheck.completed_bytes;
                                let _ = TorrentState::save_state(state.clone()).await;
                                state.file_priority.clone()
                            };
                            let all_done = {
                                let mut alloc = piece_allocator.lock().await;
                                let seq = alloc.sequential;
                                *alloc = PieceAllocator::from_hotstate_bitfield(&recheck.bitfield, total_pieces);
                                alloc.sequential = seq;
                                let piece_prios = PieceAllocator::compute_piece_priorities(
                                    &file_spans,
                                    &file_priorities,
                                    piece_length as u64,
                                    total_pieces,
                                );
                                alloc.set_piece_priorities(piece_prios);
                                alloc.all_complete()
                            };
                            self.stats_registry.set_initial_bitfield(
                                &info_hash_sha1,
                                &recheck.bitfield,
                                recheck.completed_pieces,
                                recheck.completed_bytes,
                            );

                            if all_done {
                                if is_in_temp {
                                    if let Some(ref temp) = self.temp_dir {
                                        let src = std::path::Path::new(temp).join(&torrent_info.info.name);
                                        let dst = std::path::Path::new(&self.final_dir).join(&torrent_info.info.name);
                                        info!(
                                            target: "major",
                                            "Recheck completed 100%. Moving '{}' from '{}' to '{}'...",
                                            torrent_info.info.name,
                                            src.display(),
                                            dst.display()
                                        );
                                        let mut map_guard = file_map.write().await;
                                        if let Err(e) = hydroxy_storage_io::move_file_or_dir(&src, &dst).await {
                                            warn!("Failed to move completed torrent to final directory: {}", e);
                                        } else {
                                            let new_map = Self::rebuild_file_map_preserving_state(
                                                &*map_guard,
                                                &torrent_info,
                                                &self.final_dir,
                                            );
                                            *map_guard = new_map;
                                            if let Some(ref pf) = parts_file {
                                                pf.set_path(std::path::PathBuf::from(format!(
                                                    "{}/{}/.{}.parts",
                                                    self.final_dir.trim_end_matches('/'),
                                                    torrent_info.info.name,
                                                    info_hash_sha1
                                                )))
                                                .await;
                                            }
                                            is_in_temp = false;
                                            info!(
                                                target: "major",
                                                "Successfully moved completed torrent '{}' to final directory '{}'",
                                                torrent_info.info.name,
                                                self.final_dir
                                            );
                                        }
                                    }
                                }
                                if has_download_slot {
                                    has_download_slot = false;
                                    self.queue_manager.release_download_slot(&info_hash).await;
                                }
                                if !is_paused {
                                    let (active, rx) = self.queue_manager.acquire_upload_slot(info_hash).await;
                                    upload_slot_rx = rx;
                                    if active {
                                        has_upload_slot = true;
                                        is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                                        self.stats_registry.set_status(&info_hash_sha1, Some("seeding".to_string()));
                                    } else {
                                        has_upload_slot = false;
                                        is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                        self.stats_registry.set_status(&info_hash_sha1, Some("completed".to_string()));
                                    }
                                } else {
                                    self.stats_registry.set_status(&info_hash_sha1, Some("paused".to_string()));
                                }
                            } else if is_paused {
                                if has_upload_slot {
                                    has_upload_slot = false;
                                    self.queue_manager.release_upload_slot(&info_hash).await;
                                }
                                self.stats_registry.set_status(&info_hash_sha1, Some("paused".to_string()));
                            } else if has_download_slot {
                                self.stats_registry.set_status(&info_hash_sha1, None);
                            } else {
                                if has_upload_slot {
                                    has_upload_slot = false;
                                    self.queue_manager.release_upload_slot(&info_hash).await;
                                }
                                self.stats_registry.set_status(&info_hash_sha1, Some("queued".to_string()));
                            }

                            let can_run = has_download_slot || has_upload_slot;
                            if !is_paused && can_run {
                                if !is_private {
                                    if let Some(ref lpd) = self.lpd_handle {
                                        lpd.register_swarm(
                                            info_hash,
                                            info_hash_sha1.clone(),
                                            new_peer_tx.clone(),
                                            Arc::clone(&self.stats_registry),
                                        )
                                        .await;
                                        lpd.announce_swarm(info_hash).await;
                                    }
                                }
                                if has_download_slot
                                    && !all_done
                                    && (!webseed_urls.is_empty() || !http_seed_urls.is_empty())
                                {
                                    Self::spawn_webseed_workers(
                                        &mut webseed_set,
                                        &webseed_urls,
                                        &http_seed_urls,
                                        &webseed_layout,
                                        info_hash,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        torrent_limits.download_bandwidth(),
                                    );
                                }
                                while let Some(peer) = peer_pool.pop_front() {
                                    match Self::spawn_worker_if_new(
                                        &mut worker_set,
                                        &mut worker_handles,
                                        &connected_peers,
                                        &connected_peer_ids,
                                        &banned_peers,
                                        &peer_failed_pieces,
                                        peer.clone(),
                                        info_hash,
                                        session_peer_id,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &raw_info_bytes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        new_peer_tx.clone(),
                                        self.dht_handle.clone(),
                                        is_private,
                                        &torrent_limits,
                                        &super_seeder,
                                    )
                                    .await
                                    {
                                        SpawnPeerOutcome::Spawned
                                        | SpawnPeerOutcome::AlreadyConnected
                                        | SpawnPeerOutcome::Banned => {}
                                        SpawnPeerOutcome::AtCapacity => {
                                            peer_pool.push_front(peer);
                                            break;
                                        }
                                    }
                                }

                                if peer_pool.is_empty() && worker_set.is_empty() {
                                    if !trackers.is_empty() {
                                        let (dl, rem) = {
                                            let alloc = piece_allocator.lock().await;
                                            (
                                                alloc.downloaded_bytes(piece_length, total_torrent_size),
                                                alloc.remaining_bytes(piece_length, total_torrent_size),
                                            )
                                        };
                                        let resume_trackers = trackers.clone();
                                        let resume_stats = Arc::clone(&self.stats_registry);
                                        let resume_hash_sha1 = info_hash_sha1.clone();
                                        let resume_peer_tx = new_peer_tx.clone();
                                        let resume_port = self.listen_port;
                                        tokio::spawn(async move {
                                            Self::announce_to_trackers_stream(
                                                &resume_trackers,
                                                &info_hash,
                                                session_peer_id,
                                                resume_port,
                                                dl,
                                                0,
                                                rem,
                                                None,
                                                Some((&resume_stats, &resume_hash_sha1)),
                                                &resume_peer_tx,
                                            )
                                            .await;
                                        });
                                    }

                                    if !is_private {
                                        if let Some(dht) = self.dht_handle.clone() {
                                            let dht_hash = info_hash;
                                            let dht_port = self.listen_port;
                                            let dht_peer_tx = new_peer_tx.clone();
                                            let dht_stats = Arc::clone(&self.stats_registry);
                                            let dht_hash_sha1 = info_hash_sha1.clone();
                                            tokio::spawn(async move {
                                                Self::announce_dht(
                                                    dht,
                                                    dht_hash,
                                                    dht_port,
                                                    dht_peer_tx,
                                                    dht_stats,
                                                    dht_hash_sha1,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                }
                            }
                        }

                        TorrentCommand::Reannounce => {
                            info!("Manual reannounce initiated for: {}", info_hash_sha1);
                            let (downloaded, remaining) = {
                                let alloc = piece_allocator.lock().await;
                                (
                                    alloc.downloaded_bytes(piece_length, total_torrent_size),
                                    alloc.remaining_bytes(piece_length, total_torrent_size),
                                )
                            };
                            let uploaded = self.stats_registry
                                .snapshot_torrent(&info_hash_sha1)
                                .map(|s| s.uploaded_bytes)
                                .unwrap_or(0);

                            let can_announce = has_download_slot || piece_allocator.lock().await.all_complete();

                            if !trackers.is_empty() && can_announce {
                                let re_trackers = trackers.clone();
                                let re_stats = Arc::clone(&self.stats_registry);
                                let re_hash_sha1 = info_hash_sha1.clone();
                                let re_peer_tx = new_peer_tx.clone();
                                let re_port = self.listen_port;
                                tokio::spawn(async move {
                                    Self::announce_to_trackers_stream(
                                        &re_trackers,
                                        &info_hash,
                                        session_peer_id,
                                        re_port,
                                        downloaded,
                                        uploaded,
                                        remaining,
                                        None,
                                        Some((&re_stats, &re_hash_sha1)),
                                        &re_peer_tx,
                                    )
                                    .await;
                                });
                            }

                            if !is_private && can_announce {
                                if let Some(ref lpd) = self.lpd_handle {
                                    lpd.register_swarm(
                                        info_hash,
                                        info_hash_sha1.clone(),
                                        new_peer_tx.clone(),
                                        Arc::clone(&self.stats_registry),
                                    )
                                    .await;
                                    lpd.announce_swarm(info_hash).await;
                                }
                                if let Some(dht) = self.dht_handle.clone() {
                                    let dht_hash = info_hash;
                                    let dht_port = self.listen_port;
                                    let dht_peer_tx = new_peer_tx.clone();
                                    let dht_stats = Arc::clone(&self.stats_registry);
                                    let dht_hash_sha1 = info_hash_sha1.clone();
                                    tokio::spawn(async move {
                                        Self::announce_dht(
                                            dht,
                                            dht_hash,
                                            dht_port,
                                            dht_peer_tx,
                                            dht_stats,
                                            dht_hash_sha1,
                                        )
                                        .await;
                                    });
                                }
                            }
                        }
                    }
                }
                // Handle queue promotion to active downloading
                Some(()) = slot_rx.recv(), if !has_download_slot && !is_paused => {
                    info!("Torrent {} promoted from queue to active downloading", info_hash_sha1);
                    has_download_slot = true;
                    is_stalled = false;
                    zero_speed_since = None;
                    low_speed_since = None;
                    is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.stats_registry.set_status(&info_hash_sha1, None);

                    let (dl, rem) = {
                        let alloc = piece_allocator.lock().await;
                        (
                            alloc.downloaded_bytes(piece_length, total_torrent_size),
                            alloc.remaining_bytes(piece_length, total_torrent_size),
                        )
                    };

                    if !webseed_urls.is_empty() || !http_seed_urls.is_empty() {
                        Self::spawn_webseed_workers(
                            &mut webseed_set,
                            &webseed_urls,
                            &http_seed_urls,
                            &webseed_layout,
                            info_hash,
                            total_pieces,
                            piece_length,
                            total_torrent_size,
                            &piece_hashes,
                            &piece_allocator,
                            &file_map,
                            &parts_file,
                            &torrent_state,
                            &self.stats_registry,
                            have_tx.clone(),
                            torrent_limits.download_bandwidth(),
                        );
                    }

                    while let Some(peer) = peer_pool.pop_front() {
                        match Self::spawn_worker_if_new(
                            &mut worker_set,
                            &mut worker_handles,
                            &connected_peers,
                            &connected_peer_ids,
                            &banned_peers,
                            &peer_failed_pieces,
                            peer.clone(),
                            info_hash,
                            session_peer_id,
                            total_pieces,
                            piece_length,
                            total_torrent_size,
                            &piece_hashes,
                            &raw_info_bytes,
                            &piece_allocator,
                            &file_map,
                            &parts_file,
                            &torrent_state,
                            &self.stats_registry,
                            have_tx.clone(),
                            new_peer_tx.clone(),
                            self.dht_handle.clone(),
                            is_private,
                            &torrent_limits,
                            &super_seeder,
                        )
                        .await
                        {
                            SpawnPeerOutcome::Spawned
                            | SpawnPeerOutcome::AlreadyConnected
                            | SpawnPeerOutcome::Banned => {}
                            SpawnPeerOutcome::AtCapacity => {
                                peer_pool.push_front(peer);
                                break;
                            }
                        }
                    }

                    if !trackers.is_empty() {
                        let resume_trackers = trackers.clone();
                        let resume_stats = Arc::clone(&self.stats_registry);
                        let resume_hash_sha1 = info_hash_sha1.clone();
                        let resume_peer_tx = new_peer_tx.clone();
                        let resume_port = self.listen_port;
                        tokio::spawn(async move {
                            Self::announce_to_trackers_stream(
                                &resume_trackers,
                                &info_hash,
                                session_peer_id,
                                resume_port,
                                dl,
                                0,
                                rem,
                                Some(TrackerEvents::Started),
                                Some((&resume_stats, &resume_hash_sha1)),
                                &resume_peer_tx,
                            )
                            .await;
                        });
                    }

                    if !is_private {
                        if let Some(ref lpd) = self.lpd_handle {
                            lpd.register_swarm(
                                info_hash,
                                info_hash_sha1.clone(),
                                new_peer_tx.clone(),
                                Arc::clone(&self.stats_registry),
                            )
                            .await;
                            lpd.announce_swarm(info_hash).await;
                        }
                        if let Some(dht) = self.dht_handle.clone() {
                            let dht_hash = info_hash;
                            let dht_port = self.listen_port;
                            let dht_peer_tx = new_peer_tx.clone();
                            let dht_stats = Arc::clone(&self.stats_registry);
                            let dht_hash_sha1 = info_hash_sha1.clone();
                            tokio::spawn(async move {
                                Self::announce_dht(
                                    dht,
                                    dht_hash,
                                    dht_port,
                                    dht_peer_tx,
                                    dht_stats,
                                    dht_hash_sha1,
                                )
                                .await;
                            });
                        }
                    }
                }
                Some(()) = upload_slot_rx.recv(), if !has_upload_slot && !is_paused => {
                    info!("Torrent {} promoted from completed queue to active seeding", info_hash_sha1);
                    has_upload_slot = true;
                    is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.stats_registry.set_status(&info_hash_sha1, Some("seeding".to_string()));

                    while let Some(peer) = peer_pool.pop_front() {
                        match Self::spawn_worker_if_new(
                            &mut worker_set,
                            &mut worker_handles,
                            &connected_peers,
                            &connected_peer_ids,
                            &banned_peers,
                            &peer_failed_pieces,
                            peer.clone(),
                            info_hash,
                            session_peer_id,
                            total_pieces,
                            piece_length,
                            total_torrent_size,
                            &piece_hashes,
                            &raw_info_bytes,
                            &piece_allocator,
                            &file_map,
                            &parts_file,
                            &torrent_state,
                            &self.stats_registry,
                            have_tx.clone(),
                            new_peer_tx.clone(),
                            self.dht_handle.clone(),
                            is_private,
                            &torrent_limits,
                            &super_seeder,
                        )
                        .await
                        {
                            SpawnPeerOutcome::Spawned
                            | SpawnPeerOutcome::AlreadyConnected
                            | SpawnPeerOutcome::Banned => {}
                            SpawnPeerOutcome::AtCapacity => {
                                peer_pool.push_front(peer);
                                break;
                            }
                        }
                    }

                    if !trackers.is_empty() {
                        let seed_trackers = trackers.clone();
                        let seed_stats = Arc::clone(&self.stats_registry);
                        let seed_hash_sha1 = info_hash_sha1.clone();
                        let seed_peer_tx = new_peer_tx.clone();
                        let seed_port = self.listen_port;
                        tokio::spawn(async move {
                            Self::announce_to_trackers_stream(
                                &seed_trackers,
                                &info_hash,
                                session_peer_id,
                                seed_port,
                                total_torrent_size,
                                0,
                                0,
                                Some(TrackerEvents::Started),
                                Some((&seed_stats, &seed_hash_sha1)),
                                &seed_peer_tx,
                            )
                            .await;
                        });
                    }
                }
                // Handle inbound connections from listening port
                Some(inbound) = inbound_rx.recv() => {
                    let can_connect = has_download_slot || has_upload_slot;
                    if !is_paused && can_connect {
                        Self::spawn_inbound_worker(
                            &mut worker_set,
                            &mut worker_handles,
                            &connected_peers,
                            &connected_peer_ids,
                            &banned_peers,
                            &peer_failed_pieces,
                            inbound,
                            info_hash,
                            session_peer_id,
                            total_pieces,
                            piece_length,
                            total_torrent_size,
                            &piece_hashes,
                            &raw_info_bytes,
                            &piece_allocator,
                            &file_map,
                            &parts_file,
                            &torrent_state,
                            &self.stats_registry,
                            have_tx.clone(),
                            new_peer_tx.clone(),
                            self.dht_handle.clone(),
                            is_private,
                            &torrent_limits,
                            &super_seeder,
                        )
                        .await;
                    }
                }
                // Handle newly discovered peers from re-announce
                Some(new_peers) = new_peer_rx.recv() => {
                    {
                        let now = std::time::Instant::now();
                        failed_peers.retain(|_, ts| now.duration_since(*ts) < FAILED_PEER_COOLDOWN);
                        let connected = connected_peers.lock().await;
                        let mut added_any = false;
                        for peer in new_peers {
                            if peer_pool.len() >= MAX_PEER_POOL_SIZE {
                                break;
                            }
                            let peer_addr = Peer::normalize_ip(peer.ip_addr);
                            if peer_addr.is_loopback() && peer.port == self.listen_port {
                                continue;
                            }
                            let key = (peer_addr, peer.port);
                            if !connected.contains(&key)
                                && !self_endpoints.contains(&key)
                                && !failed_peers.contains_key(&key)
                                && !banned_peers.lock().await.contains(&peer_addr)
                                && !peer_pool.iter().any(|p| p.ip_addr == peer_addr && p.port == peer.port)
                            {
                                peer_pool.push_back(Peer {
                                    ip_addr: peer_addr,
                                    port: peer.port,
                                });
                                added_any = true;
                            }
                        }
                        if added_any {
                            crate::peer_priority::sort_peer_pool(
                                &mut peer_pool,
                                self.stats_registry.external_ip_v4(),
                                self.stats_registry.external_ip_v6(),
                                self.listen_port,
                            );
                        }
                    }

                    let can_connect = has_download_slot || has_upload_slot;
                    if !is_paused && can_connect {
                        while let Some(peer) = peer_pool.pop_front() {
                            match Self::spawn_worker_if_new(
                                &mut worker_set,
                                &mut worker_handles,
                                &connected_peers,
                                &connected_peer_ids,
                                &banned_peers,
                                &peer_failed_pieces,
                                peer.clone(),
                                info_hash,
                                session_peer_id,
                                total_pieces,
                                piece_length,
                                total_torrent_size,
                                &piece_hashes,
                                &raw_info_bytes,
                                &piece_allocator,
                                &file_map,
                                &parts_file,
                                &torrent_state,
                                &self.stats_registry,
                                have_tx.clone(),
                                new_peer_tx.clone(),
                                self.dht_handle.clone(),
                                is_private,
                                &torrent_limits,
                                &super_seeder,
                            )
                            .await
                            {
                                SpawnPeerOutcome::Spawned
                                | SpawnPeerOutcome::AlreadyConnected
                                | SpawnPeerOutcome::Banned => {}
                                SpawnPeerOutcome::AtCapacity => {
                                    peer_pool.push_front(peer);
                                    break;
                                }
                            }
                        }
                    }
                }
                // Handle completed/failed workers
                Some(result) = worker_set.join_next(), if !worker_set.is_empty() => {
                    match result {
                        Ok((ip, port, worker_result)) => {
                            // Remove from connected set so re-announce can
                            // reconnect to this peer later if needed
                            worker_handles.remove(&(ip, port));
                            connected_peers.lock().await.remove(&(ip, port));

                            if let Err(e) = worker_result {
                                if matches!(
                                    e,
                                    EngineError::PWPError(
                                        hydroxy_peer_wire_proto::errors::PeerWireProtocolError::SelfConnection
                                    )
                                ) {
                                    info!(
                                        "Ignoring self-connection endpoint {}:{} (matching session peer_id)",
                                        ip, port
                                    );
                                    self_endpoints.insert((ip, port));
                                    peer_pool.retain(|p| !(p.ip_addr == ip && p.port == port));
                                } else {
                                    warn!("Worker {}:{} finished with error: {}", ip, port, e);
                                    if failed_peers.len() >= MAX_FAILED_PEERS_CACHE {
                                        let now = std::time::Instant::now();
                                        failed_peers.retain(|_, ts| now.duration_since(*ts) < FAILED_PEER_COOLDOWN);
                                    }
                                    if failed_peers.len() < MAX_FAILED_PEERS_CACHE {
                                        failed_peers.insert((ip, port), std::time::Instant::now());
                                    }
                                }
                            }

                            let can_connect = has_download_slot || has_upload_slot;
                            if !is_paused && can_connect {
                                while let Some(next_peer) = peer_pool.pop_front() {
                                    match Self::spawn_worker_if_new(
                                        &mut worker_set,
                                        &mut worker_handles,
                                        &connected_peers,
                                        &connected_peer_ids,
                                        &banned_peers,
                                        &peer_failed_pieces,
                                        next_peer.clone(),
                                        info_hash,
                                        session_peer_id,
                                        total_pieces,
                                        piece_length,
                                        total_torrent_size,
                                        &piece_hashes,
                                        &raw_info_bytes,
                                        &piece_allocator,
                                        &file_map,
                                        &parts_file,
                                        &torrent_state,
                                        &self.stats_registry,
                                        have_tx.clone(),
                                        new_peer_tx.clone(),
                                        self.dht_handle.clone(),
                                        is_private,
                                        &torrent_limits,
                                        &super_seeder,
                                    )
                                    .await
                                    {
                                        SpawnPeerOutcome::Spawned
                                        | SpawnPeerOutcome::AlreadyConnected
                                        | SpawnPeerOutcome::Banned => {}
                                        SpawnPeerOutcome::AtCapacity => {
                                            peer_pool.push_front(next_peer);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if !e.is_cancelled() {
                                warn!("Worker task panicked: {}", e);
                            }
                        }
                    }

                    // Check if all pieces are complete
                    if piece_allocator.lock().await.all_complete() {
                        Self::finalize_all_completed_files(
                            &file_map,
                            &piece_allocator,
                            piece_length as u64,
                        )
                        .await;
                        if is_in_temp {
                            if let Some(ref temp) = self.temp_dir {
                                let src = std::path::Path::new(temp).join(&torrent_info.info.name);
                                let dst = std::path::Path::new(&self.final_dir).join(&torrent_info.info.name);
                                info!(
                                    target: "major",
                                    "Download complete! Moving '{}' from '{}' to '{}'...",
                                    torrent_info.info.name,
                                    src.display(),
                                    dst.display()
                                );
                                let mut map_guard = file_map.write().await;
                                if let Err(e) = hydroxy_storage_io::move_file_or_dir(&src, &dst).await {
                                    warn!("Failed to move completed torrent to final directory: {}", e);
                                } else {
                                    let new_map = Self::rebuild_file_map_preserving_state(
                                        &*map_guard,
                                        &torrent_info,
                                        &self.final_dir,
                                    );
                                    *map_guard = new_map;
                                    if let Some(ref pf) = parts_file {
                                        pf.set_path(std::path::PathBuf::from(format!(
                                            "{}/{}/.{}.parts",
                                            self.final_dir.trim_end_matches('/'),
                                            torrent_info.info.name,
                                            info_hash_sha1
                                        )))
                                        .await;
                                    }
                                    is_in_temp = false;
                                    info!(
                                        target: "major",
                                        "Successfully moved completed torrent '{}' to final directory '{}'",
                                        torrent_info.info.name,
                                        self.final_dir
                                    );
                                }
                            }
                        }
                        if has_download_slot {
                            has_download_slot = false;
                            is_stalled = false;
                            zero_speed_since = None;
                            low_speed_since = None;
                            self.queue_manager.release_download_slot(&info_hash).await;
                        }
                        let (actual_completed, actual_bytes) = {
                            let alloc = piece_allocator.lock().await;
                            (
                                alloc.completed_pieces_count(),
                                alloc.downloaded_bytes(piece_length, total_torrent_size),
                            )
                        };
                        self.stats_registry.set_initial_progress(
                            &info_hash_sha1,
                            actual_completed,
                            actual_bytes,
                        );
                        self.stats_registry.promote_choked_peers_for_seeding(&info_hash_sha1);
                        if !has_upload_slot {
                            let (active, rx) = self.queue_manager.acquire_upload_slot(info_hash).await;
                            upload_slot_rx = rx;
                            if active {
                                has_upload_slot = true;
                                is_active_for_announce.store(true, std::sync::atomic::Ordering::Relaxed);
                                info!(
                                    target: "major",
                                    "Torrent download complete — now seeding ({})",
                                    info_hash_sha1
                                );
                                self.stats_registry.set_status(&info_hash_sha1, Some("seeding".to_string()));
                            } else {
                                has_upload_slot = false;
                                is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
                                worker_set.shutdown().await;
                                worker_handles.clear();
                            connected_peers.lock().await.clear();
                                connected_peer_ids.lock().await.clear();
                                self.stats_registry.clear_peers(&info_hash_sha1);
                                info!(
                                    target: "major",
                                    "Torrent download complete — queued for seeding ({})",
                                    info_hash_sha1
                                );
                                self.stats_registry.set_status(&info_hash_sha1, Some("completed".to_string()));
                            }
                        }
                    }
                }
                // Reap completed/retired BEP 0019 WebSeed workers
                Some(_) = webseed_set.join_next(), if !webseed_set.is_empty() => {}
            }
        }

        is_active_for_announce.store(false, std::sync::atomic::Ordering::Relaxed);
        re_announce_handle.abort();
        webseed_set.shutdown().await;
        if let Some(ref lpd) = self.lpd_handle {
            lpd.unregister_swarm(&info_hash).await;
        }
        self.inbound_registry.unregister(&info_hash).await;
        self.queue_manager.release_download_slot(&info_hash).await;
        self.queue_manager.release_upload_slot(&info_hash).await;

        let (final_downloaded, final_remaining, is_complete) = {
            let alloc = piece_allocator.lock().await;
            (
                alloc.downloaded_bytes(piece_length, total_torrent_size),
                alloc.remaining_bytes(piece_length, total_torrent_size),
                alloc.all_complete(),
            )
        };
        let final_event = if is_complete {
            Some(TrackerEvents::Completed)
        } else {
            Some(TrackerEvents::Stopped)
        };
        // Cap final tracker announce at 2 seconds so unresponsive trackers never block shutdown
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            Self::announce_to_trackers(
                &trackers,
                &info_hash,
                session_peer_id,
                self.listen_port,
                final_downloaded,
                0,
                final_remaining,
                final_event,
                Some((&self.stats_registry, &info_hash_sha1)),
            ),
        )
        .await;

        self.control_registry.unregister(&info_hash_sha1);

        Ok(())
    }

    // Contact all trackers concurrently and collect peers.
    async fn announce_to_trackers(
        trackers: &[String],
        info_hash: &[u8; 20],
        peer_id: [u8; 20],
        port: u16,
        downloaded: u64,
        uploaded: u64,
        remaining_size: u64,
        event: Option<TrackerEvents>,
        stats: Option<(&Arc<StatsRegistry>, &str)>,
    ) -> Vec<Peer> {
        let (peers_tx, mut peers_rx) = mpsc::channel::<Vec<Peer>>(trackers.len().max(1));

        Self::announce_to_trackers_stream(
            trackers,
            info_hash,
            peer_id,
            port,
            downloaded,
            uploaded,
            remaining_size,
            event,
            stats,
            &peers_tx,
        )
        .await;

        drop(peers_tx);

        let mut all_peers = Vec::new();
        while let Some(peers) = peers_rx.recv().await {
            all_peers.extend(peers);
        }

        all_peers
    }

    // Announce to all trackers concurrently in parallel, streaming discovered peers as each responds.
    async fn announce_to_trackers_stream(
        trackers: &[String],
        info_hash: &[u8; 20],
        peer_id: [u8; 20],
        port: u16,
        downloaded: u64,
        uploaded: u64,
        remaining_size: u64,
        event: Option<TrackerEvents>,
        stats: Option<(&Arc<StatsRegistry>, &str)>,
        peer_tx: &mpsc::Sender<Vec<Peer>>,
    ) {
        if trackers.is_empty() {
            return;
        }

        // 1. Immediately mark ALL trackers as "Updating..." in stats registry.
        // This ensures the Web-UI shows all trackers updating in parallel rather than inactive.
        if let Some((reg, hash)) = stats {
            for announce_url in trackers {
                reg.update_tracker(hash, announce_url, "Updating...", None, None, None);
            }
        }

        // 2. Launch concurrent announce tasks for all trackers with per-torrent bounded concurrency
        // so one torrent's long tracker list never blocks other torrents from announcing immediately.
        let mut join_set = JoinSet::new();
        let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_TRACKER_ANNOUNCES_PER_TORRENT));

        for announce_url in trackers {
            let announce_url = announce_url.clone();
            let info_hash = *info_hash;
            let stats_opt = stats.map(|(reg, hash)| (Arc::clone(reg), hash.to_string()));
            let peer_tx = peer_tx.clone();
            let sem = Arc::clone(&sem);

            join_set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let tracker = Tracker {
                    announce_url: announce_url.clone(),
                    downloaded: downloaded as i64,
                    uploaded: uploaded as i64,
                    remaining_size: remaining_size as i64,
                    info_hash,
                    peer_id,
                    port: port.to_string(),
                    event,
                };

                match tracker.announce().await {
                    Ok(tracker_response) => {
                        if let (Some(ext_ip), Some((registry, _))) =
                            (tracker_response.external_ip, stats_opt.as_ref())
                        {
                            registry.set_external_ip(ext_ip);
                        }
                        let raw_interval = tracker_response.interval;
                        let all_peers = tracker_response.all_peers();
                        let peer_count = all_peers.len();
                        let interval = if raw_interval > 0 {
                            raw_interval as u64
                        } else {
                            120
                        };
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        let next_announce = now + interval;

                        if let Some((reg, hash)) = stats_opt.as_ref() {
                            reg.update_tracker(
                                hash,
                                &announce_url,
                                "Working",
                                Some(peer_count),
                                Some(interval),
                                Some(next_announce),
                            );
                        }
                        info!(
                            "found : {peer_count} peers from tracker -> {} (next announce in {}s)",
                            announce_url, interval
                        );
                        if !all_peers.is_empty() {
                            let _ = peer_tx.send(all_peers).await;
                        }
                    }
                    Err(e) => {
                        let err_msg = format!("Error: {}", e);
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        if let Some((reg, hash)) = stats_opt.as_ref() {
                            reg.update_tracker(
                                hash,
                                &announce_url,
                                &err_msg,
                                Some(0),
                                None,
                                Some(now + 300),
                            );
                        }
                        warn!("ERROR -> {} on tracker: {}", e, announce_url);
                    }
                }
            });
        }

        while join_set.join_next().await.is_some() {}
    }

    /// Disconnects the slowest/idle excess peer workers when the effective per-torrent
    /// `max_peers` cap is lowered below the currently connected count.
    async fn trim_excess_peers(
        worker_handles: &mut HashMap<(IpAddr, u16), tokio::task::AbortHandle>,
        connected_peers: &Arc<Mutex<HashSet<(IpAddr, u16)>>>,
        peer_pool: &mut VecDeque<Peer>,
        stats_registry: &Arc<StatsRegistry>,
        info_hash_sha1: &str,
        max_peers: usize,
    ) {
        if max_peers == 0 || worker_handles.len() <= max_peers {
            return;
        }

        let excess = worker_handles.len() - max_peers;
        let speed_by_endpoint: HashMap<(IpAddr, u16), f64> = stats_registry
            .snapshot_peers(info_hash_sha1)
            .into_iter()
            .map(|p| ((p.ip_addr, p.port), p.download_speed + p.upload_speed))
            .collect();

        let mut candidates: Vec<((IpAddr, u16), f64)> = worker_handles
            .keys()
            .map(|&ep| (ep, speed_by_endpoint.get(&ep).copied().unwrap_or(0.0)))
            .collect();
        // Sort ascending by speed so the slowest/idle peers are dropped first
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));

        let mut connected = connected_peers.lock().await;
        for (ep, _) in candidates.into_iter().take(excess) {
            if let Some(handle) = worker_handles.remove(&ep) {
                handle.abort();
            }
            connected.remove(&ep);
            if peer_pool.len() < MAX_PEER_POOL_SIZE
                && !peer_pool
                    .iter()
                    .any(|p| p.ip_addr == ep.0 && p.port == ep.1)
            {
                peer_pool.push_back(Peer {
                    ip_addr: ep.0,
                    port: ep.1,
                });
            }
        }
        info!(
            "Trimmed {} excess peer(s) for {} to enforce max_peers={} (remaining: {})",
            excess,
            info_hash_sha1,
            max_peers,
            worker_handles.len()
        );
    }

    /// Rotates out connected peers that have been connected for >= 15s with 0 B/s download
    /// speed while `peer_pool` has waiting candidates, returning how many were rotated.
    async fn rotate_unproductive_peers(
        worker_handles: &mut HashMap<(IpAddr, u16), tokio::task::AbortHandle>,
        connected_peers: &Arc<Mutex<HashSet<(IpAddr, u16)>>>,
        peer_pool: &mut VecDeque<Peer>,
        stats_registry: &Arc<StatsRegistry>,
        info_hash_sha1: &str,
        max_peers: usize,
    ) -> usize {
        if peer_pool.is_empty() || worker_handles.is_empty() {
            return 0;
        }

        let max_rotate = (max_peers / 3).clamp(1, 3).min(peer_pool.len());
        let mut stale: Vec<((IpAddr, u16), u64)> = stats_registry
            .snapshot_peers(info_hash_sha1)
            .into_iter()
            .filter(|p| {
                p.download_speed <= 0.0
                    && p.connected_duration_secs >= 15
                    && worker_handles.contains_key(&(p.ip_addr, p.port))
            })
            .map(|p| ((p.ip_addr, p.port), p.connected_duration_secs))
            .collect();

        if stale.is_empty() {
            return 0;
        }

        // Longest-idle unproductive peers first
        stale.sort_by(|a, b| b.1.cmp(&a.1));

        let mut rotated = 0usize;
        let mut connected = connected_peers.lock().await;
        for (ep, _) in stale.into_iter().take(max_rotate) {
            if let Some(handle) = worker_handles.remove(&ep) {
                handle.abort();
                connected.remove(&ep);
                if peer_pool.len() < MAX_PEER_POOL_SIZE
                    && !peer_pool
                        .iter()
                        .any(|p| p.ip_addr == ep.0 && p.port == ep.1)
                {
                    peer_pool.push_back(Peer {
                        ip_addr: ep.0,
                        port: ep.1,
                    });
                }
                rotated += 1;
            }
        }

        if rotated > 0 {
            info!(
                "Rotated {} idle/choked peer(s) for {} to try fresh candidates (max_peers={})",
                rotated, info_hash_sha1, max_peers
            );
        }
        rotated
    }

    // Spawn a worker for an inbound connection accepted on our peer listening port.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_inbound_worker(
        worker_set: &mut JoinSet<(IpAddr, u16, Result<(), EngineError>)>,
        worker_handles: &mut HashMap<(IpAddr, u16), tokio::task::AbortHandle>,
        connected_peers: &Arc<Mutex<HashSet<(IpAddr, u16)>>>,
        connected_peer_ids: &Arc<Mutex<HashSet<[u8; 20]>>>,
        banned_peers: &Arc<Mutex<HashSet<IpAddr>>>,
        peer_failed_pieces: &Arc<Mutex<HashMap<IpAddr, usize>>>,
        inbound: InboundConnection,
        info_hash: [u8; 20],
        session_peer_id: [u8; 20],
        total_pieces: usize,
        piece_length: u32,
        total_torrent_size: u64,
        piece_hashes: &Arc<Vec<u8>>,
        raw_info_bytes: &Arc<Vec<u8>>,
        piece_allocator: &Arc<Mutex<PieceAllocator>>,
        file_map: &Arc<RwLock<Vec<FileRegion>>>,
        parts_file: &Option<Arc<PartsFile>>,
        torrent_state: &Arc<Mutex<TorrentState>>,
        stats_registry: &Arc<StatsRegistry>,
        have_tx: broadcast::Sender<u32>,
        peer_tx: mpsc::Sender<Vec<Peer>>,
        dht_handle: Option<DHTHandle>,
        is_private: bool,
        limits: &TorrentLimits,
        super_seeder: &Arc<Mutex<SuperSeeder>>,
    ) -> bool {
        let peer_addr = Peer::normalize_ip(inbound.peer_ip);
        let key = (peer_addr, inbound.peer_port);
        if banned_peers.lock().await.contains(&peer_addr) {
            warn!(
                "Rejecting inbound connection from banned peer: {}",
                peer_addr
            );
            return false;
        }
        let peer_permit = {
            let mut connected = connected_peers.lock().await;
            if connected.contains(&key) {
                return false;
            }
            let Some(permit) = limits.try_acquire_peer(connected.len()) else {
                return false;
            };
            connected.insert(key);
            permit
        };

        let piece_allocator = Arc::clone(piece_allocator);
        let torrent_state = Arc::clone(torrent_state);
        let file_map = Arc::clone(file_map);
        let parts_file = parts_file.clone();
        let stats_registry = Arc::clone(stats_registry);
        let piece_hashes = Arc::clone(piece_hashes);
        let raw_info_bytes = Arc::clone(raw_info_bytes);
        let peer_ip = peer_addr;
        let peer_port = inbound.peer_port;
        let have_rx = have_tx.subscribe();
        let stream = inbound.stream;
        let remote_peer_id = inbound.remote_peer_id;
        let supports_extensions = inbound.supports_extensions;
        let supports_dht = inbound.supports_dht;
        let supports_fast = inbound.supports_fast;
        let connected_peers_clone = Arc::clone(connected_peers);
        let connected_peer_ids_clone = Arc::clone(connected_peer_ids);
        let banned_peers_clone = Arc::clone(banned_peers);
        let peer_failed_pieces_clone = Arc::clone(peer_failed_pieces);
        let download_limiter = limits.download_bandwidth();
        let upload_limiter = limits.upload_bandwidth();
        let super_seeder_clone = Arc::clone(super_seeder);

        let abort_handle = worker_set.spawn(async move {
            let _peer_permit = peer_permit;
            let worker = PeerWorker {
                ip_addr: peer_ip,
                port: peer_port,
                info_hash,
                peer_id: session_peer_id,
                peer_state: PeerState {
                    am_choking: false,
                    am_interested: false,
                    peer_choking: true,
                    peer_interested: false,
                    bitfield: vec![0u8; (total_pieces + 7) / 8],
                    received_bitfield_state: false,
                    peer_has_all: false,
                },
                total_pieces,
                piece_allocator,
                piece_assembler: PieceAssembler::new(),
                total_torrent_size,
                piece_length,
                piece_hashes,
                raw_info_bytes,
                file_map,
                parts_file,
                torrent_state,
                pending_requests: 0,
                current_piece: None,
                requested_offset: 0,
                stats_registry,
                have_tx,
                have_rx,
                supports_extensions,
                supports_dht,
                supports_fast,
                dht_handle,
                is_private,
                remote_ut_pex_id: None,
                remote_ut_metadata_id: None,
                remote_upload_only_id: None,
                peer_upload_only: false,
                sent_upload_only: false,
                served_metadata_requests: 0,
                connected_peers: connected_peers_clone,
                connected_peer_ids: connected_peer_ids_clone,
                peer_tx,
                last_sent_pex_peers: HashSet::new(),
                active_piece_guard: Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
                last_block_time: None,
                failed_pieces: HashMap::new(),
                banned_peers: banned_peers_clone,
                peer_failed_pieces: peer_failed_pieces_clone,
                am_allowed_fast: HashSet::new(),
                peer_allowed_fast: HashSet::new(),
                peer_suggested: std::collections::VecDeque::new(),
                sent_requests: HashMap::new(),
                rejected_pieces: HashMap::new(),
                choked_rejected_count: 0,
                download_limiter,
                upload_limiter,
                super_seeder: Some(super_seeder_clone),
                super_seeding_active: false,
            };

            let result = worker.start_inbound(stream, remote_peer_id).await;
            if let Err(ref e) = result {
                warn!(
                    "Inbound peer: {}:{}, error: {}",
                    peer_ip,
                    peer_port,
                    e.to_string()
                );
            }

            (peer_ip, peer_port, result)
        });
        worker_handles.insert(key, abort_handle);

        true
    }

    // Spawn a worker for a peer only if we don't already have an active
    // connection to that peer (deduplicated by ip:port) and within connection cap.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_worker_if_new(
        worker_set: &mut JoinSet<(IpAddr, u16, Result<(), EngineError>)>,
        worker_handles: &mut HashMap<(IpAddr, u16), tokio::task::AbortHandle>,
        connected_peers: &Arc<Mutex<HashSet<(IpAddr, u16)>>>,
        connected_peer_ids: &Arc<Mutex<HashSet<[u8; 20]>>>,
        banned_peers: &Arc<Mutex<HashSet<IpAddr>>>,
        peer_failed_pieces: &Arc<Mutex<HashMap<IpAddr, usize>>>,
        peer: Peer,
        info_hash: [u8; 20],
        session_peer_id: [u8; 20],
        total_pieces: usize,
        piece_length: u32,
        total_torrent_size: u64,
        piece_hashes: &Arc<Vec<u8>>,
        raw_info_bytes: &Arc<Vec<u8>>,
        piece_allocator: &Arc<Mutex<PieceAllocator>>,
        file_map: &Arc<RwLock<Vec<FileRegion>>>,
        parts_file: &Option<Arc<PartsFile>>,
        torrent_state: &Arc<Mutex<TorrentState>>,
        stats_registry: &Arc<StatsRegistry>,
        have_tx: broadcast::Sender<u32>,
        peer_tx: mpsc::Sender<Vec<Peer>>,
        dht_handle: Option<DHTHandle>,
        is_private: bool,
        limits: &TorrentLimits,
        super_seeder: &Arc<Mutex<SuperSeeder>>,
    ) -> SpawnPeerOutcome {
        let peer_addr = Peer::normalize_ip(peer.ip_addr);
        let key = (peer_addr, peer.port);
        if banned_peers.lock().await.contains(&peer_addr) {
            return SpawnPeerOutcome::Banned;
        }
        let peer_permit = {
            let mut connected = connected_peers.lock().await;
            if connected.contains(&key) {
                return SpawnPeerOutcome::AlreadyConnected;
            }
            let Some(permit) = limits.try_acquire_peer(connected.len()) else {
                return SpawnPeerOutcome::AtCapacity;
            };
            connected.insert(key);
            permit
        };

        let piece_allocator = Arc::clone(piece_allocator);
        let torrent_state = Arc::clone(torrent_state);
        let file_map = Arc::clone(file_map);
        let parts_file = parts_file.clone();
        let stats_registry = Arc::clone(stats_registry);
        let piece_hashes = Arc::clone(piece_hashes);
        let raw_info_bytes = Arc::clone(raw_info_bytes);
        let peer_ip = peer_addr;
        let peer_port = peer.port;
        let have_rx = have_tx.subscribe();
        let connected_peers_clone = Arc::clone(connected_peers);
        let connected_peer_ids_clone = Arc::clone(connected_peer_ids);
        let banned_peers_clone = Arc::clone(banned_peers);
        let peer_failed_pieces_clone = Arc::clone(peer_failed_pieces);
        let download_limiter = limits.download_bandwidth();
        let upload_limiter = limits.upload_bandwidth();
        let super_seeder_clone = Arc::clone(super_seeder);

        let abort_handle = worker_set.spawn(async move {
            let _peer_permit = peer_permit;
            let worker = PeerWorker {
                ip_addr: peer_ip,
                port: peer.port,
                info_hash,
                peer_id: session_peer_id,
                peer_state: PeerState {
                    am_choking: false,
                    am_interested: false,
                    peer_choking: true,
                    peer_interested: false,
                    bitfield: vec![0u8; (total_pieces + 7) / 8],
                    received_bitfield_state: false,
                    peer_has_all: false,
                },
                total_pieces,
                piece_allocator,
                piece_assembler: PieceAssembler::new(),
                total_torrent_size,
                piece_length,
                piece_hashes,
                raw_info_bytes,
                file_map,
                parts_file,
                torrent_state,
                pending_requests: 0,
                current_piece: None,
                requested_offset: 0,
                stats_registry,
                have_tx,
                have_rx,
                supports_extensions: false, // will be discovered in handshake
                supports_dht: false,        // will be discovered in handshake
                supports_fast: false,       // will be discovered in handshake
                dht_handle,
                is_private,
                remote_ut_pex_id: None,
                remote_ut_metadata_id: None,
                remote_upload_only_id: None,
                peer_upload_only: false,
                sent_upload_only: false,
                served_metadata_requests: 0,
                connected_peers: connected_peers_clone,
                connected_peer_ids: connected_peer_ids_clone,
                peer_tx,
                last_sent_pex_peers: HashSet::new(),
                active_piece_guard: Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
                last_block_time: None,
                failed_pieces: HashMap::new(),
                banned_peers: banned_peers_clone,
                peer_failed_pieces: peer_failed_pieces_clone,
                am_allowed_fast: HashSet::new(),
                peer_allowed_fast: HashSet::new(),
                peer_suggested: std::collections::VecDeque::new(),
                sent_requests: HashMap::new(),
                rejected_pieces: HashMap::new(),
                choked_rejected_count: 0,
                download_limiter,
                upload_limiter,
                super_seeder: Some(super_seeder_clone),
                super_seeding_active: false,
            };

            let result = worker.start().await;
            if let Err(ref e) = result {
                warn!(
                    "Peer: {}, error: {}",
                    std::net::SocketAddr::new(peer_ip, peer_port),
                    e.to_string()
                );
            }

            (peer_ip, peer_port, result)
        });
        worker_handles.insert(key, abort_handle);

        SpawnPeerOutcome::Spawned
    }

    // Query DHT for peers and announce local presence.
    async fn announce_dht(
        dht: DHTHandle,
        info_hash: [u8; 20],
        listen_port: u16,
        peer_tx: mpsc::Sender<Vec<Peer>>,
        stats_registry: Arc<StatsRegistry>,
        info_hash_sha1: String,
    ) {
        stats_registry.update_tracker(&info_hash_sha1, "[DHT]", "Searching...", None, None, None);

        // If DHT is still completing its initial bootstrap on cold start, wait up to 10s for initial nodes
        for _ in 0..20 {
            if dht.routing_table_size().await.0 > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }

        let (raw_peer_tx, mut raw_peer_rx) = mpsc::channel::<SocketAddr>(128);
        let batch_peer_tx = peer_tx.clone();

        let bridge_handle = tokio::spawn(async move {
            let mut discovered = 0usize;
            let mut batch = Vec::new();
            while let Some(addr) = raw_peer_rx.recv().await {
                let ip = Peer::normalize_ip(addr.ip());
                let port = addr.port();
                if port == 0 || !Peer::is_valid_peer_ip(ip) {
                    continue;
                }
                discovered += 1;
                batch.push(Peer { ip_addr: ip, port });
                if batch.len() >= 8 {
                    let _ = batch_peer_tx.send(std::mem::take(&mut batch)).await;
                }
            }
            if !batch.is_empty() {
                let _ = batch_peer_tx.send(batch).await;
            }
            discovered
        });

        let announced_nodes = dht
            .announce_peer_streaming(info_hash, listen_port, false, raw_peer_tx)
            .await;
        let peer_count = bridge_handle.await.unwrap_or(0);
        let (rt_nodes, _) = dht.routing_table_size().await;

        let next_announce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + 120;

        let status_msg = if announced_nodes > 0 || peer_count > 0 || rt_nodes > 0 {
            "Working".to_string()
        } else {
            "Working (0 nodes yet)".to_string()
        };

        stats_registry.update_tracker(
            &info_hash_sha1,
            "[DHT]",
            &status_msg,
            Some(peer_count),
            Some(120),
            Some(next_announce),
        );
        info!(
            "DHT: Announced to {} nodes, discovered {} peers for {}",
            announced_nodes, peer_count, info_hash_sha1
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_webseed_workers(
        webseed_set: &mut JoinSet<()>,
        webseed_urls: &[String],
        http_seed_urls: &[String],
        webseed_layout: &Arc<WebSeedLayout>,
        info_hash: [u8; 20],
        total_pieces: usize,
        piece_length: u32,
        total_torrent_size: u64,
        piece_hashes: &Arc<Vec<u8>>,
        piece_allocator: &Arc<Mutex<PieceAllocator>>,
        file_map: &Arc<RwLock<Vec<FileRegion>>>,
        parts_file: &Option<Arc<PartsFile>>,
        torrent_state: &Arc<Mutex<TorrentState>>,
        stats_registry: &Arc<StatsRegistry>,
        have_tx: broadcast::Sender<u32>,
        download_limiter: BandwidthLimits,
    ) {
        if !webseed_set.is_empty()
            || (webseed_urls.is_empty() && http_seed_urls.is_empty())
            || total_pieces == 0
        {
            return;
        }

        let concurrency_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_WEBSEEDS_PER_TORRENT));
        for (seed_index, base_url) in webseed_urls.iter().enumerate() {
            let worker = WebSeedWorker {
                seed_index,
                base_url: base_url.clone(),
                info_hash,
                layout: Arc::clone(webseed_layout),
                total_pieces,
                piece_length,
                total_torrent_size,
                piece_hashes: Arc::clone(piece_hashes),
                piece_allocator: Arc::clone(piece_allocator),
                file_map: Arc::clone(file_map),
                parts_file: parts_file.clone(),
                torrent_state: Arc::clone(torrent_state),
                stats_registry: Arc::clone(stats_registry),
                have_tx: have_tx.clone(),
                concurrency_sem: Arc::clone(&concurrency_sem),
                download_limiter: download_limiter.clone(),
            };
            webseed_set.spawn(async move {
                worker.start().await;
            });
        }

        for (seed_index, base_url) in http_seed_urls.iter().enumerate() {
            let worker = HoffmanSeedWorker {
                seed_index,
                base_url: base_url.clone(),
                info_hash,
                total_pieces,
                piece_length,
                total_torrent_size,
                piece_hashes: Arc::clone(piece_hashes),
                piece_allocator: Arc::clone(piece_allocator),
                file_map: Arc::clone(file_map),
                parts_file: parts_file.clone(),
                torrent_state: Arc::clone(torrent_state),
                stats_registry: Arc::clone(stats_registry),
                have_tx: have_tx.clone(),
                concurrency_sem: Arc::clone(&concurrency_sem),
                download_limiter: download_limiter.clone(),
                min_retry_override: None,
            };
            webseed_set.spawn(async move {
                worker.start().await;
            });
        }
    }

    /// Rebuilds `file_map` under `final_dir` while preserving each file's `skipped`
    /// flag and `.hot_part` incomplete suffix.
    fn rebuild_file_map_preserving_state(
        prev: &[FileRegion],
        torrent_info: &TorrentInfo,
        final_dir: &str,
    ) -> Vec<FileRegion> {
        let mut new_map = FileRegion::build_file_map(torrent_info, final_dir);
        for (region, old) in new_map.iter_mut().zip(prev.iter()) {
            region.skipped = old.skipped;
            if old.is_incomplete_path()
                && !android_saf::is_saf_path(&region.path)
                && region.length > 0
            {
                region.path = region.incomplete_path();
            }
        }
        new_map
    }

    /// Checks only files overlapping `piece_index` and atomically renames any newly
    /// completed `.hot_part` file to its final filename.
    async fn finalize_completed_files_for_piece(
        file_map: &Arc<RwLock<Vec<FileRegion>>>,
        piece_allocator: &Arc<Mutex<PieceAllocator>>,
        piece_index: u32,
        piece_length: u64,
        total_torrent_size: u64,
    ) {
        if piece_length == 0 {
            return;
        }
        let p_start = piece_index as u64 * piece_length;
        let p_end = (p_start + piece_length).min(total_torrent_size);

        let candidates: Vec<(usize, usize, usize)> = {
            let map = file_map.read().await;
            map.iter()
                .enumerate()
                .filter_map(|(idx, r)| {
                    if r.skipped
                        || !r.is_incomplete_path()
                        || p_start >= r.offset_in_torrent + r.length
                        || p_end <= r.offset_in_torrent
                    {
                        return None;
                    }
                    let (first, last) = r.piece_range(piece_length)?;
                    Some((idx, first, last))
                })
                .collect()
        };

        if candidates.is_empty() {
            return;
        }

        let completed_indices: Vec<usize> = {
            let alloc = piece_allocator.lock().await;
            candidates
                .into_iter()
                .filter_map(|(idx, first, last)| {
                    alloc.is_piece_range_complete(first, last).then_some(idx)
                })
                .collect()
        };

        if completed_indices.is_empty() {
            return;
        }

        let mut map = file_map.write().await;
        for idx in completed_indices {
            if let Some(region) = map.get_mut(idx) {
                if !region.is_incomplete_path() {
                    continue;
                }
                let old_path = region.path.clone();
                let final_path = region.final_path().to_string();
                if std::path::Path::new(&old_path).exists() {
                    match tokio::fs::rename(&old_path, &final_path).await {
                        Ok(()) => {
                            region.path = final_path;
                            info!(target: "minor", "Finalized completed file: {}", region.path);
                        }
                        Err(e) => {
                            warn!(
                                "Failed to finalize '{}' -> '{}': {}",
                                old_path, final_path, e
                            );
                        }
                    }
                } else {
                    region.path = final_path;
                }
            }
        }
    }

    /// Scans all incomplete `.hot_part` files in `file_map` and renames any that
    /// now have 100% of their pieces verified in `piece_allocator`.
    async fn finalize_all_completed_files(
        file_map: &Arc<RwLock<Vec<FileRegion>>>,
        piece_allocator: &Arc<Mutex<PieceAllocator>>,
        piece_length: u64,
    ) {
        if piece_length == 0 {
            return;
        }
        let candidates: Vec<(usize, usize, usize)> = {
            let map = file_map.read().await;
            map.iter()
                .enumerate()
                .filter_map(|(idx, r)| {
                    if r.skipped || !r.is_incomplete_path() {
                        return None;
                    }
                    let (first, last) = r.piece_range(piece_length)?;
                    Some((idx, first, last))
                })
                .collect()
        };

        if candidates.is_empty() {
            return;
        }

        let completed_indices: Vec<usize> = {
            let alloc = piece_allocator.lock().await;
            candidates
                .into_iter()
                .filter_map(|(idx, first, last)| {
                    alloc.is_piece_range_complete(first, last).then_some(idx)
                })
                .collect()
        };

        if completed_indices.is_empty() {
            return;
        }

        let mut map = file_map.write().await;
        for idx in completed_indices {
            if let Some(region) = map.get_mut(idx) {
                if !region.is_incomplete_path() {
                    continue;
                }
                let old_path = region.path.clone();
                let final_path = region.final_path().to_string();
                if std::path::Path::new(&old_path).exists() {
                    match tokio::fs::rename(&old_path, &final_path).await {
                        Ok(()) => {
                            region.path = final_path;
                            info!(target: "minor", "Finalized completed file: {}", region.path);
                        }
                        Err(e) => {
                            warn!(
                                "Failed to finalize '{}' -> '{}': {}",
                                old_path, final_path, e
                            );
                        }
                    }
                } else {
                    region.path = final_path;
                }
            }
        }
    }
}
