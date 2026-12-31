use std::{
    net::IpAddr,
    sync::{
        RwLock,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
    },
};

use dashmap::DashMap;
use tokio::time::Instant;

use crate::stats::stats::{
    PeerConnectionState, PeerStats, PeerStatsSnapshot, StorageTargetSnapshot, TorrentFileStats,
    TorrentStats, TorrentStatsSnapshot, TrackerStats,
};

// Global Thread Safe Registry
#[derive(Default)]
pub struct StatsRegistry {
    torrents: DashMap<String, TorrentStats>,
    storages: RwLock<Option<Vec<StorageTargetSnapshot>>>,
    dht_enabled: AtomicBool,
    dht_port: AtomicU16,
    dht_nodes: AtomicUsize,
    dht_good_nodes: AtomicUsize,
    external_ip_v4: RwLock<Option<std::net::Ipv4Addr>>,
    external_ip_v6: RwLock<Option<std::net::Ipv6Addr>>,
}

impl StatsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_dht_stats(&self, enabled: bool, port: u16, total_nodes: usize, good_nodes: usize) {
        self.dht_enabled.store(enabled, Ordering::Relaxed);
        self.dht_port.store(port, Ordering::Relaxed);
        self.dht_nodes.store(total_nodes, Ordering::Relaxed);
        self.dht_good_nodes.store(good_nodes, Ordering::Relaxed);
    }

    pub fn snapshot_dht(&self) -> (bool, u16, usize, usize) {
        (
            self.dht_enabled.load(Ordering::Relaxed),
            self.dht_port.load(Ordering::Relaxed),
            self.dht_nodes.load(Ordering::Relaxed),
            self.dht_good_nodes.load(Ordering::Relaxed),
        )
    }

    /// Records the latest BEP 0024 external IPv4/IPv6 address reported by a tracker.
    pub fn set_external_ip(&self, ip: IpAddr) {
        match ip {
            IpAddr::V4(v4) => {
                if let Ok(mut guard) = self.external_ip_v4.write() {
                    *guard = Some(v4);
                }
            }
            IpAddr::V6(v6) => {
                if let Ok(mut guard) = self.external_ip_v6.write() {
                    *guard = Some(v6);
                }
            }
        }
    }

    pub fn external_ip_v4(&self) -> Option<std::net::Ipv4Addr> {
        self.external_ip_v4.read().ok().and_then(|g| *g)
    }

    pub fn external_ip_v6(&self) -> Option<std::net::Ipv6Addr> {
        self.external_ip_v6.read().ok().and_then(|g| *g)
    }

    // called by a Torrent Task when it starts...
    pub fn register_torrent(
        &self,
        info_hash: &str,
        name: &str,
        storage: &str,
        category: &str,
        total_pieces: usize,
        piece_length: u32,
        total_bytes: u64,
        trackers: Vec<TrackerStats>,
        files: Vec<TorrentFileStats>,
    ) {
        match self.torrents.entry(info_hash.to_string()) {
            dashmap::mapref::entry::Entry::Occupied(mut occupied) => {
                // Upgrade in-place (e.g. when a BEP 0009 Magnet finishes fetching metadata)
                let existing = occupied.get_mut();
                existing.name = name.to_string();
                existing.storage = storage.to_string();
                existing.category = category.to_string();
                existing.total_pieces = total_pieces;
                existing.piece_length = piece_length;
                existing.total_bytes = total_bytes;
                existing.files = files;
                existing.trackers = trackers;
                existing.peers_stats.clear();
                existing.custom_status = None;
            }
            dashmap::mapref::entry::Entry::Vacant(vacant) => {
                vacant.insert(TorrentStats::new(
                    info_hash.to_string(),
                    name.to_string(),
                    storage.to_string(),
                    category.to_string(),
                    total_pieces,
                    piece_length,
                    total_bytes,
                    trackers,
                    files,
                ));
            }
        }
    }

    /// Unregister / remove torrent from the registry.
    pub fn unregister_torrent(&self, info_hash: &str) {
        self.torrents.remove(info_hash);
    }

    // called by peerworker when handshake completes.
    pub fn peer_connected(
        &self,
        info_hash: &str,
        ip_addr: IpAddr,
        port: u16,
        client_id: String,
        initial_state: PeerConnectionState,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent
                .peers_stats
                .entry((ip_addr, port))
                .or_insert_with(|| {
                    PeerStats::new_with_initial_state(ip_addr, port, client_id, initial_state)
                });
        }
    }

    /// Registers an active BEP 0019 HTTP/HTTPS WebSeed endpoint in peer stats (`100%` progress, excluded from PEX).
    pub fn webseed_connected(
        &self,
        info_hash: &str,
        ip_addr: IpAddr,
        port: u16,
        client_id: String,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent
                .peers_stats
                .entry((ip_addr, port))
                .or_insert_with(|| PeerStats::new_webseed(ip_addr, port, client_id));
        }
    }

    /// Called when BEP 10 extended handshake advertises explicit client name/version ("v" key).
    pub fn update_peer_client(&self, info_hash: &str, ip: IpAddr, port: u16, client_id: String) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            if let Some(peer) = torrent.peers_stats.get_mut(&(ip, port)) {
                peer.client_id = client_id;
            }
        }
    }

    // called by PeerWorker on every received block.
    pub fn record_download(&self, info_hash: &str, ip_addr: IpAddr, port: u16, bytes: u64) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.downloaded_bytes = (torrent.downloaded_bytes + bytes).min(torrent.total_bytes);
            torrent.download_speed.record(bytes);

            if let Some(peer) = torrent.peers_stats.get_mut(&(ip_addr, port)) {
                peer.downloaded_bytes += bytes;
                peer.download_speed.record(bytes);
                peer.last_active = Instant::now();
                peer.state = PeerConnectionState::Downloading
            }
        }
    }

    // Called by PeerWorker whenever a block is uploaded to a peer.
    pub fn record_upload(&self, info_hash: &str, ip_addr: IpAddr, port: u16, bytes: u64) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.uploaded_bytes += bytes;
            torrent.upload_speed.record(bytes);

            if let Some(peer) = torrent.peers_stats.get_mut(&(ip_addr, port)) {
                peer.uploaded_bytes += bytes;
                peer.upload_speed.record(bytes);
                peer.last_active = Instant::now();
            }
        }
    }

    /// Called by `PeerWorker` after SHA1 piece verification succeeds.
    pub fn piece_completed(&self, info_hash: &str, ip: IpAddr, port: u16, piece_index: usize) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            let byte_idx = piece_index / 8;
            let bit_idx = 7 - (piece_index % 8);
            let is_new_piece = if byte_idx < torrent.bitfield.len() {
                let was_set = (torrent.bitfield[byte_idx] & (1 << bit_idx)) != 0;
                torrent.bitfield[byte_idx] |= 1 << bit_idx;
                !was_set
            } else {
                false
            };

            if is_new_piece {
                torrent.completed_pieces += 1;
                if torrent.total_pieces > 0 && torrent.completed_pieces >= torrent.total_pieces {
                    torrent.downloaded_bytes = torrent.total_bytes;
                }
            }

            if let Some(peer) = torrent.peers_stats.get_mut(&(ip, port)) {
                peer.pieces_received += 1;
            }
        }
    }

    /// Called by `PeerWorker` when connection state transitions (e.g. Choke/Unchoke).
    pub fn update_peer_state(
        &self,
        info_hash: &str,
        ip: IpAddr,
        port: u16,
        state: PeerConnectionState,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            if let Some(peer) = torrent.peers_stats.get_mut(&(ip, port)) {
                peer.state = state;
            }
        }
    }

    /// Transitions any `Choked` P2P peers to `Connected` once the torrent reaches 100% seeding
    /// (since we no longer request pieces from them and keep connections open for uploading).
    pub fn promote_choked_peers_for_seeding(&self, info_hash: &str) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            for peer in torrent.peers_stats.values_mut() {
                if !peer.is_webseed && peer.state == PeerConnectionState::Choked {
                    peer.state = PeerConnectionState::Connected;
                }
            }
        }
    }

    /// Called by `PeerWorker` when peer advertises available pieces.
    pub fn update_peer_progress(&self, info_hash: &str, ip: IpAddr, port: u16, progress: f64) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            if let Some(peer) = torrent.peers_stats.get_mut(&(ip, port)) {
                peer.progress = progress;
            }
        }
    }

    /// Called by `PeerWorker` on worker exit.
    pub fn peer_disconnected(&self, info_hash: &str, ip: IpAddr, port: u16) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.peers_stats.remove(&(ip, port));
        }
    }

    /// Clear all peer stats for a torrent (e.g. when pausing, rechecking, or stopping all workers).
    pub fn clear_peers(&self, info_hash: &str) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.peers_stats.clear();
        }
    }

    /// Called by HTTP API to fetch all active torrent metrics.
    pub fn snapshot_all(&self) -> Vec<TorrentStatsSnapshot> {
        self.torrents
            .iter()
            .map(|entry| entry.value().to_snapshot())
            .collect()
    }

    /// Returns (IpAddr, port) pairs of P2P peers that have completed a handshake for dual-stack PEX advertisement.
    /// Excludes BEP 0019 HTTP WebSeed endpoints so web servers are never advertised over `ut_pex`.
    pub fn active_peer_endpoints(&self, info_hash: &str) -> Vec<(IpAddr, u16)> {
        self.torrents
            .get(info_hash)
            .map(|torrent| {
                torrent
                    .peers_stats
                    .iter()
                    .filter(|(_, p)| !p.is_webseed)
                    .map(|(&k, _)| k)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Called by HTTP API to fetch detailed peer stats for a given torrent.
    pub fn snapshot_peers(&self, info_hash: &str) -> Vec<PeerStatsSnapshot> {
        self.torrents
            .get(info_hash)
            .map(|torrent| {
                torrent
                    .peers_stats
                    .values()
                    .map(|peer| peer.to_snapshot())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Called by HTTP API to fetch snapshot for a single torrent.
    pub fn snapshot_torrent(&self, info_hash: &str) -> Option<TorrentStatsSnapshot> {
        self.torrents
            .get(info_hash)
            .map(|torrent| torrent.to_snapshot())
    }

    /// Set initial bitfield and progress from saved state.
    pub fn set_initial_bitfield(
        &self,
        info_hash: &str,
        bitfield: &[u8],
        completed_pieces: usize,
        downloaded_bytes: u64,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.bitfield = bitfield.to_vec();
            torrent.completed_pieces = completed_pieces;
            torrent.downloaded_bytes =
                if torrent.total_pieces > 0 && completed_pieces >= torrent.total_pieces {
                    torrent.total_bytes
                } else {
                    downloaded_bytes.min(torrent.total_bytes)
                };
        }
    }

    /// Set initial progress from saved state.
    pub fn set_initial_progress(
        &self,
        info_hash: &str,
        completed_pieces: usize,
        downloaded_bytes: u64,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.completed_pieces = completed_pieces;
            torrent.downloaded_bytes =
                if torrent.total_pieces > 0 && completed_pieces >= torrent.total_pieces {
                    torrent.total_bytes
                } else {
                    downloaded_bytes.min(torrent.total_bytes)
                };
        }
    }

    /// Set initial uploaded bytes from saved state.
    pub fn set_uploaded_bytes(&self, info_hash: &str, uploaded_bytes: u64) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.uploaded_bytes = uploaded_bytes;
        }
    }

    /// Update status, peer count, interval, and next announce time for a tracker URL.
    pub fn update_tracker(
        &self,
        info_hash: &str,
        url: &str,
        status: &str,
        peers: Option<usize>,
        interval: Option<u64>,
        next_announce: Option<u64>,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            if let Some(tracker) = torrent.trackers.iter_mut().find(|t| t.url == url) {
                tracker.status = status.to_string();
                if let Some(p) = peers {
                    tracker.peers = p;
                }
                if let Some(i) = interval {
                    tracker.interval = i;
                }
                if let Some(na) = next_announce {
                    tracker.next_announce = na;
                }
            } else {
                let tier = torrent.trackers.len() + 1;
                torrent.trackers.push(TrackerStats {
                    tier,
                    url: url.to_string(),
                    status: status.to_string(),
                    peers: peers.unwrap_or(0),
                    interval: interval.unwrap_or(0),
                    next_announce: next_announce.unwrap_or(0),
                });
            }
        }
    }

    /// Called by HTTP API to fetch tracker list for a given torrent.
    pub fn snapshot_trackers(&self, info_hash: &str) -> Vec<TrackerStats> {
        self.torrents
            .get(info_hash)
            .map(|torrent| torrent.trackers.clone())
            .unwrap_or_default()
    }

    /// Updates per-file priority labels (`Skip`, `Normal`, `High`, `Maximum`) in the stats snapshot.
    pub fn set_file_priorities(&self, info_hash: &str, file_priorities: &[u8]) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            for file in torrent.files.iter_mut() {
                if let Some(&prio) = file_priorities.get(file.id) {
                    file.priority = hydroxy_state::file_priority_label(prio).to_string();
                }
            }
        }
    }

    /// Called by HTTP API to fetch file list with calculated download progress for a given torrent.
    pub fn snapshot_files(&self, info_hash: &str) -> Vec<TorrentFileStats> {
        if let Some(torrent) = self.torrents.get(info_hash) {
            let piece_len = torrent.piece_length as u64;
            let has_skipped = torrent
                .files
                .iter()
                .any(|f| f.priority.eq_ignore_ascii_case("skip"));
            let is_all_complete = !has_skipped
                && torrent.total_pieces > 0
                && torrent.completed_pieces >= torrent.total_pieces;
            torrent
                .files
                .iter()
                .map(|f| {
                    let mut file = f.clone();
                    let is_skipped = file.priority.eq_ignore_ascii_case("skip");
                    if !is_skipped && (is_all_complete || f.size == 0) {
                        file.progress = 1.0;
                    } else if f.size == 0 {
                        file.progress = 0.0;
                    } else if piece_len > 0 {
                        let first_piece = (f.offset / piece_len) as usize;
                        let last_piece = ((f.offset + f.size - 1) / piece_len) as usize;
                        let file_end = f.offset + f.size;
                        let mut completed_bytes = 0u64;
                        let mut has_completed_interior = false;
                        for p in first_piece..=last_piece {
                            let byte_idx = p / 8;
                            let bit_idx = 7 - (p % 8);
                            let is_piece_done = if byte_idx < torrent.bitfield.len() {
                                (torrent.bitfield[byte_idx] & (1 << bit_idx)) != 0
                            } else {
                                false
                            };
                            if is_piece_done {
                                let p_start = p as u64 * piece_len;
                                let p_end = (p_start + piece_len).min(torrent.total_bytes);
                                if p_start >= f.offset && p_end <= file_end {
                                    has_completed_interior = true;
                                }
                                let overlap_start = f.offset.max(p_start);
                                let overlap_end = file_end.min(p_end);
                                if overlap_end > overlap_start {
                                    completed_bytes += overlap_end - overlap_start;
                                }
                            }
                        }
                        if is_skipped && !has_completed_interior {
                            // Untouched skipped file (only boundary overlap in `.parts`)
                            file.progress = 0.0;
                        } else {
                            file.progress =
                                (completed_bytes as f64 / f.size as f64).clamp(0.0, 1.0);
                        }
                    }
                    file
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Called by HTTP API to fetch bitfield snapshot for a given torrent.
    pub fn snapshot_bitfield(&self, info_hash: &str) -> Vec<u8> {
        if let Some(torrent) = self.torrents.get(info_hash) {
            let has_skipped = torrent
                .files
                .iter()
                .any(|f| f.priority.eq_ignore_ascii_case("skip"));
            if !has_skipped
                && torrent.total_pieces > 0
                && torrent.completed_pieces >= torrent.total_pieces
            {
                let num_bytes = (torrent.total_pieces + 7) / 8;
                let mut full = vec![0xFF; num_bytes];
                let rem = torrent.total_pieces % 8;
                if rem > 0 {
                    full[num_bytes - 1] = !((1u8 << (8 - rem)) - 1);
                }
                return full;
            }
            torrent.bitfield.clone()
        } else {
            Vec::new()
        }
    }

    /// Set custom status string for torrent (e.g. "paused", "checking").
    pub fn set_status(&self, info_hash: &str, status: Option<String>) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            if status.as_deref() == Some("checking") {
                torrent.checking_progress = Some(0.0);
            } else {
                torrent.checking_progress = None;
            }
            torrent.custom_status = status;
        }
    }

    /// Updates live recheck scan progress (0.0..=1.0) and incremental verified bitfield
    /// so both overall torrent checking % and per-file % update in real time.
    pub fn update_recheck_progress(
        &self,
        info_hash: &str,
        checked_pieces: usize,
        total_pieces: usize,
        bitfield: &[u8],
        completed_pieces: usize,
        completed_bytes: u64,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            let pct = if total_pieces > 0 {
                (checked_pieces as f64 / total_pieces as f64).clamp(0.0, 1.0)
            } else {
                1.0
            };
            torrent.checking_progress = Some(pct);
            torrent.bitfield = bitfield.to_vec();
            torrent.completed_pieces = completed_pieces;
            torrent.downloaded_bytes = completed_bytes.min(torrent.total_bytes);
        }
    }

    /// Set sequential download flag for torrent.
    pub fn set_sequential(&self, info_hash: &str, sequential: bool) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.sequential = sequential;
        }
    }

    /// Set BEP 0016 superseeding flag for torrent.
    pub fn set_super_seeding(&self, info_hash: &str, super_seeding: bool) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.super_seeding = super_seeding;
        }
    }

    /// Set per-torrent bandwidth and peer connection limits.
    pub fn set_limits(
        &self,
        info_hash: &str,
        max_download_speed_kbps: u64,
        max_upload_speed_kbps: u64,
        max_peers: usize,
    ) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.max_download_speed_kbps = max_download_speed_kbps;
            torrent.max_upload_speed_kbps = max_upload_speed_kbps;
            torrent.max_peers = max_peers;
        }
    }

    /// Set category for torrent.
    pub fn set_category(&self, info_hash: &str, category: &str) {
        if let Some(mut torrent) = self.torrents.get_mut(info_hash) {
            torrent.category = category.to_string();
        }
    }

    /// Replaces the in-memory storage targets & categories snapshot (populated by Manager's 60s filesystem scan).
    pub fn set_storages(&self, storages: Vec<StorageTargetSnapshot>) {
        if let Ok(mut guard) = self.storages.write() {
            *guard = Some(storages);
        }
    }

    /// Reads the cached storage targets & categories snapshot from memory without touching disk.
    pub fn snapshot_storages(&self) -> Option<Vec<StorageTargetSnapshot>> {
        self.storages.read().ok().and_then(|g| g.clone())
    }

    /// Inserts a category (and any parent path prefixes) into the cached storage entry in memory.
    pub fn upsert_storage_category(&self, storage_name: &str, category: &str) {
        let trimmed = category.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.storages.write() {
            if let Some(ref mut list) = *guard {
                if let Some(target) = list.iter_mut().find(|s| s.name == storage_name) {
                    let mut prefix = String::new();
                    for seg in trimmed
                        .split('/')
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    {
                        if !prefix.is_empty() {
                            prefix.push('/');
                        }
                        prefix.push_str(seg);
                        if !target.categories.contains(&prefix) {
                            target.categories.push(prefix.clone());
                        }
                    }
                    target.categories.sort();
                    target.categories.dedup();
                }
            }
        }
    }

    /// Removes a category (and any nested child categories) from the cached storage entry in memory.
    pub fn remove_storage_category(&self, storage_name: &str, category: &str) {
        let trimmed = category.trim();
        if trimmed.is_empty() {
            return;
        }
        let child_prefix = format!("{}/", trimmed);
        if let Ok(mut guard) = self.storages.write() {
            if let Some(ref mut list) = *guard {
                if let Some(target) = list.iter_mut().find(|s| s.name == storage_name) {
                    target
                        .categories
                        .retain(|c| c != trimmed && !c.starts_with(&child_prefix));
                }
            }
        }
    }
}
