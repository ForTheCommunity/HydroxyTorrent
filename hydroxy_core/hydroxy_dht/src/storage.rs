use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

use rand::seq::SliceRandom;

use crate::id::NodeId;

const DEFAULT_PEER_EXPIRY: Duration = Duration::from_mins(30);

/// BEP 0051: Maximum number of infohash samples returned per `sample_infohashes` response.
pub const MAX_BEP51_SAMPLES: usize = 20;

/// BEP 0051: Default minimum refresh / re-query interval (6 hours = 21600s, spec upper bound).
pub const DEFAULT_BEP51_SAMPLE_INTERVAL: Duration = Duration::from_secs(21_600);

pub struct PeerStorage {
    peers: HashMap<NodeId, HashMap<SocketAddr, Instant>>,
    /// BEP 0051: Cached sample subset kept stable across queries within `sample_interval`.
    cached_samples: Vec<NodeId>,
    cached_samples_at: Option<Instant>,
    sample_interval: Duration,
}

impl PeerStorage {
    pub fn new() -> Self {
        Self {
            peers: HashMap::new(),
            cached_samples: Vec::new(),
            cached_samples_at: None,
            sample_interval: DEFAULT_BEP51_SAMPLE_INTERVAL,
        }
    }

    /// Configures the BEP 0051 sample refresh interval (clamped to `0..=21600` seconds).
    pub fn set_sample_interval(&mut self, interval: Duration) {
        self.sample_interval = interval.min(DEFAULT_BEP51_SAMPLE_INTERVAL);
    }

    /// Store an announced IPv4 or IPv6 peer for `info_hash`.
    pub fn store_peer(&mut self, info_hash: NodeId, peer: SocketAddr) {
        self.peers
            .entry(info_hash)
            .or_default()
            .insert(peer, Instant::now());
    }

    /// Retrieve up to `limit` active peers matching the requested address families (`want_v4` / `want_v6`).
    pub fn get_peers(
        &self,
        info_hash: &NodeId,
        want_v4: bool,
        want_v6: bool,
        limit: usize,
    ) -> Vec<SocketAddr> {
        let entry = match self.peers.get(info_hash) {
            Some(e) => e,
            None => return Vec::new(),
        };

        let now = Instant::now();
        entry
            .iter()
            .filter(|&(addr, &inserted)| {
                now.duration_since(inserted) <= DEFAULT_PEER_EXPIRY
                    && ((want_v4 && addr.is_ipv4()) || (want_v6 && addr.is_ipv6()))
            })
            .take(limit)
            .map(|(&addr, _)| addr)
            .collect()
    }

    /// BEP 0051: Returns `(samples, total_stored_hashes, interval_secs)` while caching the
    /// returned subset for `sample_interval` so repeat queries cannot dump the full table.
    pub fn sample_info_hashes(&mut self) -> (Vec<NodeId>, u64, u64) {
        let now = Instant::now();
        let active_hashes: Vec<NodeId> = self
            .peers
            .iter()
            .filter(|(_, map)| {
                map.values()
                    .any(|&ts| now.duration_since(ts) <= DEFAULT_PEER_EXPIRY)
            })
            .map(|(&ih, _)| ih)
            .collect();

        let total_num = active_hashes.len() as u64;
        let interval_secs = self.sample_interval.as_secs().min(21_600);

        if active_hashes.is_empty() {
            self.cached_samples.clear();
            self.cached_samples_at = Some(now);
            return (Vec::new(), 0, interval_secs);
        }

        let cache_stale = match self.cached_samples_at {
            None => true,
            Some(ts) => {
                now.duration_since(ts) >= self.sample_interval || self.cached_samples.is_empty()
            }
        };

        if cache_stale {
            let mut pool = active_hashes;
            pool.shuffle(&mut rand::rng());
            pool.truncate(MAX_BEP51_SAMPLES);
            self.cached_samples = pool;
            self.cached_samples_at = Some(now);
        } else {
            // Keep only samples that are still active in storage
            self.cached_samples.retain(|ih| self.peers.contains_key(ih));
        }

        (self.cached_samples.clone(), total_num, interval_secs)
    }

    /// Clean up peers older than `max_age`.
    pub fn prune_expired(&mut self, max_age: Duration) {
        let now = Instant::now();
        self.peers.retain(|_, map| {
            map.retain(|_, inserted| now.duration_since(*inserted) <= max_age);
            !map.is_empty()
        });
        self.cached_samples.retain(|ih| self.peers.contains_key(ih));
    }

    /// Total number of tracked info_hashes.
    pub fn tracked_hashes_count(&self) -> usize {
        self.peers.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};

    #[test]
    fn test_peer_storage_dual_stack_and_pruning() {
        let mut storage = PeerStorage::new();
        let hash = [5u8; 20];
        let peer4 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 1), 6881));
        let peer6 = SocketAddr::V6(SocketAddrV6::new(
            "2406:9cc0:200:1521::1".parse::<Ipv6Addr>().unwrap(),
            6882,
            0,
            0,
        ));

        storage.store_peer(hash, peer4);
        storage.store_peer(hash, peer6);

        assert_eq!(storage.get_peers(&hash, true, false, 10), vec![peer4]);
        assert_eq!(storage.get_peers(&hash, false, true, 10), vec![peer6]);
        assert_eq!(storage.get_peers(&hash, true, true, 10).len(), 2);

        storage.prune_expired(Duration::from_millis(0));
        assert_eq!(storage.get_peers(&hash, true, true, 10).len(), 0);
    }

    #[test]
    fn test_bep0051_sample_info_hashes_cap_and_stability() {
        let mut storage = PeerStorage::new();
        let peer = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 1), 6881));
        for i in 0u8..35 {
            let mut ih = [0u8; 20];
            ih[0] = i;
            storage.store_peer(ih, peer);
        }

        let (s1, num1, interval1) = storage.sample_info_hashes();
        assert_eq!(num1, 35);
        assert_eq!(s1.len(), MAX_BEP51_SAMPLES);
        assert_eq!(interval1, 21_600);

        // Repeated calls within `sample_interval` MUST return the same stable sample subset
        let (s2, num2, _) = storage.sample_info_hashes();
        assert_eq!(num2, 35);
        assert_eq!(s1, s2);
    }
}
