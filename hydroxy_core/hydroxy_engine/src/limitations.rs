use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use hydroxy_config::Limitations;
use tokio::sync::Mutex;

/// Minimum burst size in bytes so standard 16 KiB BitTorrent blocks never deadlock
/// even when configured with a very low rate limit (e.g., 1 KB/s).
const MIN_BURST_BYTES: f64 = 64.0 * 1024.0;

struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

/// Async token-bucket bandwidth rate limiter supporting live rate updates.
/// A rate of `0` means unlimited and takes a completely lock-free fast path.
/// Designed to be reused for both engine-wide limits and future per-torrent limits.
pub struct TokenBucketLimiter {
    rate_bytes_per_sec: AtomicU64,
    state: Mutex<BucketState>,
}

impl TokenBucketLimiter {
    pub fn new_kbps(kbps: u64) -> Self {
        let rate_bps = kbps.saturating_mul(1024);
        let initial_burst = if rate_bps == 0 {
            0.0
        } else {
            (rate_bps as f64).max(MIN_BURST_BYTES)
        };
        Self {
            rate_bytes_per_sec: AtomicU64::new(rate_bps),
            state: Mutex::new(BucketState {
                tokens: initial_burst,
                last_refill: Instant::now(),
            }),
        }
    }

    pub fn set_rate_kbps(&self, kbps: u64) {
        self.rate_bytes_per_sec
            .store(kbps.saturating_mul(1024), Ordering::Relaxed);
    }

    pub fn rate_bytes_per_sec(&self) -> u64 {
        self.rate_bytes_per_sec.load(Ordering::Relaxed)
    }

    /// Consumes `bytes` from the token bucket, sleeping asynchronously if needed
    /// to respect the configured throughput limit.
    pub async fn acquire(&self, bytes: u64) {
        let rate = self.rate_bytes_per_sec.load(Ordering::Relaxed);
        if rate == 0 || bytes == 0 {
            return;
        }

        let sleep_dur = {
            let mut st = self.state.lock().await;
            let now = Instant::now();
            let elapsed = now.duration_since(st.last_refill).as_secs_f64();
            st.last_refill = now;

            let rate_f = rate as f64;
            let burst = rate_f.max(MIN_BURST_BYTES);
            st.tokens = (st.tokens + elapsed * rate_f).min(burst);
            st.tokens -= bytes as f64;

            if st.tokens < 0.0 {
                let wait_secs = (-st.tokens) / rate_f;
                Some(Duration::from_secs_f64(wait_secs.min(10.0)))
            } else {
                None
            }
        };

        if let Some(dur) = sleep_dur {
            tokio::time::sleep(dur).await;
        }
    }
}

/// Composable bandwidth limiter combining an engine-wide global limiter with an
/// optional per-torrent limiter (per-torrent speed limits stored in `.hot_state`).
#[derive(Clone)]
pub struct BandwidthLimits {
    pub global: Arc<TokenBucketLimiter>,
    pub per_torrent: Option<Arc<TokenBucketLimiter>>,
}

impl BandwidthLimits {
    pub fn global_only(global: Arc<TokenBucketLimiter>) -> Self {
        Self {
            global,
            per_torrent: None,
        }
    }

    pub fn unlimited() -> Self {
        Self {
            global: Arc::new(TokenBucketLimiter::new_kbps(0)),
            per_torrent: None,
        }
    }

    pub async fn acquire(&self, bytes: u64) {
        if let Some(ref pt) = self.per_torrent {
            pt.acquire(bytes).await;
        }
        self.global.acquire(bytes).await;
    }
}

/// RAII permit representing one active peer connection against `max_total_peers`.
/// Automatically decrements the global counter when the owning `PeerWorker` exits or is aborted.
pub struct PeerConnectionPermit {
    limiter: Arc<PeerConnectionLimiter>,
}

impl Drop for PeerConnectionPermit {
    fn drop(&mut self) {
        self.limiter
            .active_total_peers
            .fetch_sub(1, Ordering::AcqRel);
    }
}

/// Engine-wide peer connection limiter enforcing `max_total_peers` and providing
/// the default `max_peers_per_torrent` (both `0` = unlimited).
pub struct PeerConnectionLimiter {
    max_total_peers: AtomicUsize,
    max_peers_per_torrent: AtomicUsize,
    active_total_peers: AtomicUsize,
}

impl PeerConnectionLimiter {
    pub fn new(max_peers_per_torrent: usize, max_total_peers: usize) -> Self {
        Self {
            max_total_peers: AtomicUsize::new(max_total_peers),
            max_peers_per_torrent: AtomicUsize::new(max_peers_per_torrent),
            active_total_peers: AtomicUsize::new(0),
        }
    }

    pub fn update(&self, max_peers_per_torrent: usize, max_total_peers: usize) {
        self.max_peers_per_torrent
            .store(max_peers_per_torrent, Ordering::Relaxed);
        self.max_total_peers
            .store(max_total_peers, Ordering::Relaxed);
    }

    pub fn max_peers_per_torrent(&self) -> usize {
        self.max_peers_per_torrent.load(Ordering::Relaxed)
    }

    pub fn max_total_peers(&self) -> usize {
        self.max_total_peers.load(Ordering::Relaxed)
    }

    pub fn active_total_peers(&self) -> usize {
        self.active_total_peers.load(Ordering::Acquire)
    }

    /// Returns whether a torrent with `current_torrent_peers` is below both its
    /// per-torrent limit (respecting an optional per-torrent override) and the
    /// global `max_total_peers` cap.
    pub fn has_capacity(
        &self,
        current_torrent_peers: usize,
        torrent_limit_override: Option<usize>,
    ) -> bool {
        let per_torrent_limit = torrent_limit_override.unwrap_or_else(|| self.max_peers_per_torrent());
        if per_torrent_limit > 0 && current_torrent_peers >= per_torrent_limit {
            return false;
        }
        let global_limit = self.max_total_peers();
        if global_limit > 0 && self.active_total_peers() >= global_limit {
            return false;
        }
        true
    }

    /// Atomically reserves a global peer connection permit if both the per-torrent
    /// limit (`torrent_limit_override` or global default) and `max_total_peers` allow it.
    pub fn try_acquire(
        self: &Arc<Self>,
        current_torrent_peers: usize,
        torrent_limit_override: Option<usize>,
    ) -> Option<PeerConnectionPermit> {
        let per_torrent_limit =
            torrent_limit_override.unwrap_or_else(|| self.max_peers_per_torrent());
        if per_torrent_limit > 0 && current_torrent_peers >= per_torrent_limit {
            return None;
        }

        let global_limit = self.max_total_peers();
        loop {
            let current = self.active_total_peers.load(Ordering::Acquire);
            if global_limit > 0 && current >= global_limit {
                return None;
            }
            if self
                .active_total_peers
                .compare_exchange_weak(
                    current,
                    current + 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Some(PeerConnectionPermit {
                    limiter: Arc::clone(self),
                });
            }
        }
    }
}

/// Shared engine-wide resource limiters derived from `[limitations]` in `HydroxyConfig`.
pub struct EngineLimits {
    pub download_limiter: Arc<TokenBucketLimiter>,
    pub upload_limiter: Arc<TokenBucketLimiter>,
    pub peer_limiter: Arc<PeerConnectionLimiter>,
}

impl EngineLimits {
    pub fn from_limitations(limitations: &Limitations) -> Self {
        Self {
            download_limiter: Arc::new(TokenBucketLimiter::new_kbps(
                limitations.max_download_speed_kbps,
            )),
            upload_limiter: Arc::new(TokenBucketLimiter::new_kbps(
                limitations.max_upload_speed_kbps,
            )),
            peer_limiter: Arc::new(PeerConnectionLimiter::new(
                limitations.max_peers_per_torrent,
                limitations.max_total_peers,
            )),
        }
    }

    pub fn update_from_limitations(&self, limitations: &Limitations) {
        self.download_limiter
            .set_rate_kbps(limitations.max_download_speed_kbps);
        self.upload_limiter
            .set_rate_kbps(limitations.max_upload_speed_kbps);
        self.peer_limiter.update(
            limitations.max_peers_per_torrent,
            limitations.max_total_peers,
        );
    }

    pub fn unlimited() -> Self {
        Self {
            download_limiter: Arc::new(TokenBucketLimiter::new_kbps(0)),
            upload_limiter: Arc::new(TokenBucketLimiter::new_kbps(0)),
            peer_limiter: Arc::new(PeerConnectionLimiter::new(0, 0)),
        }
    }
}

/// Per-torrent bandwidth and peer limit overrides composed with engine-wide `EngineLimits`.
/// Persisted in `.hot_state` and updated live on `TorrentCommand::SetLimits`.
#[derive(Clone)]
pub struct TorrentLimits {
    pub engine: Arc<EngineLimits>,
    pub download_limiter: Arc<TokenBucketLimiter>,
    pub upload_limiter: Arc<TokenBucketLimiter>,
    pub max_peers: Arc<AtomicUsize>,
}

impl TorrentLimits {
    pub fn new(
        engine: Arc<EngineLimits>,
        max_download_speed_kbps: u64,
        max_upload_speed_kbps: u64,
        max_peers: usize,
    ) -> Self {
        Self {
            engine,
            download_limiter: Arc::new(TokenBucketLimiter::new_kbps(max_download_speed_kbps)),
            upload_limiter: Arc::new(TokenBucketLimiter::new_kbps(max_upload_speed_kbps)),
            max_peers: Arc::new(AtomicUsize::new(max_peers)),
        }
    }

    pub fn update(
        &self,
        max_download_speed_kbps: u64,
        max_upload_speed_kbps: u64,
        max_peers: usize,
    ) {
        self.download_limiter
            .set_rate_kbps(max_download_speed_kbps);
        self.upload_limiter.set_rate_kbps(max_upload_speed_kbps);
        self.max_peers.store(max_peers, Ordering::Relaxed);
    }

    pub fn download_bandwidth(&self) -> BandwidthLimits {
        BandwidthLimits {
            global: Arc::clone(&self.engine.download_limiter),
            per_torrent: Some(Arc::clone(&self.download_limiter)),
        }
    }

    pub fn upload_bandwidth(&self) -> BandwidthLimits {
        BandwidthLimits {
            global: Arc::clone(&self.engine.upload_limiter),
            per_torrent: Some(Arc::clone(&self.upload_limiter)),
        }
    }

    pub fn effective_max_peers(&self) -> usize {
        let ov = self.max_peers.load(Ordering::Relaxed);
        if ov > 0 {
            ov
        } else {
            self.engine.peer_limiter.max_peers_per_torrent()
        }
    }

    pub fn try_acquire_peer(&self, current_torrent_peers: usize) -> Option<PeerConnectionPermit> {
        let ov = self.max_peers.load(Ordering::Relaxed);
        let override_opt = if ov > 0 { Some(ov) } else { None };
        self.engine
            .peer_limiter
            .try_acquire(current_torrent_peers, override_opt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_peer_limiter_enforces_per_torrent_and_global_caps() {
        let limiter = Arc::new(PeerConnectionLimiter::new(2, 3));

        let p1 = limiter.try_acquire(0, None).expect("slot 1");
        let p2 = limiter.try_acquire(1, None).expect("slot 2");
        assert_eq!(limiter.active_total_peers(), 2);

        // Per-torrent cap of 2 blocks a 3rd peer on the same torrent
        assert!(limiter.try_acquire(2, None).is_none());

        // Another torrent can still take the 3rd global slot
        let p3 = limiter.try_acquire(0, None).expect("slot 3");
        assert_eq!(limiter.active_total_peers(), 3);

        // Global cap of 3 blocks any further connections
        assert!(limiter.try_acquire(0, None).is_none());

        // Dropping a permit releases the global slot immediately
        drop(p2);
        assert_eq!(limiter.active_total_peers(), 2);
        let p4 = limiter.try_acquire(1, None).expect("slot 4 after drop");
        assert_eq!(limiter.active_total_peers(), 3);

        drop(p1);
        drop(p3);
        drop(p4);
        assert_eq!(limiter.active_total_peers(), 0);
    }

    #[test]
    fn test_peer_limiter_respects_per_torrent_override() {
        let limiter = Arc::new(PeerConnectionLimiter::new(50, 300));
        assert!(limiter.try_acquire(2, Some(2)).is_none());
        let p = limiter.try_acquire(1, Some(2));
        assert!(p.is_some());
    }

    #[tokio::test]
    async fn test_token_bucket_unlimited_is_immediate() {
        let limiter = TokenBucketLimiter::new_kbps(0);
        let start = Instant::now();
        limiter.acquire(10 * 1024 * 1024).await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test]
    async fn test_token_bucket_throttles_when_over_burst() {
        // 100 KB/s => 102,400 B/s, burst = 102,400 B.
        // Consuming 102,400 B drains burst, next 25,600 B should wait ~250ms.
        let limiter = TokenBucketLimiter::new_kbps(100);
        limiter.acquire(102_400).await;
        let start = Instant::now();
        limiter.acquire(25_600).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(180),
            "Expected >=180ms throttle, got {:?}",
            elapsed
        );
    }
}
