// BEP 0017: HTTP Seeding (Hoffman-style)

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};

use hydroxy_state::TorrentState;
use hydroxy_storage_io::{file_region::FileRegion, piece_io::PieceIO};
use hydroxy_utils::torrent_info::OtherInfos;
use tokio::sync::{Mutex, RwLock, Semaphore, broadcast};
use tracing::{debug, info, warn};
use url::Url;

use crate::{
    errors::EngineError,
    limitations::BandwidthLimits,
    piece_allocator::PieceAllocator,
    piece_assembler::PieceAssembler,
    stats::{stats::PeerConnectionState, stats_registry::StatsRegistry},
    web_seed::shared_webseed_client,
};

const HEADER_TIMEOUT: Duration = Duration::from_secs(15);
const CHUNK_READ_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_CONSECUTIVE_ERRORS: u32 = 5;
const MAX_CORRUPT_PIECES: u32 = 2;
const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
const MIN_RETRY_AFTER_SECS: u64 = 5;
const MAX_RETRY_AFTER_SECS: u64 = 300;

/// Extracts , normalizes & deduplicates HTTP/S BEP-0017 'httpseeds' URLs...
pub fn extract_hoffman_http_seeds(raw_urls: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in raw_urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(parsed) = Url::parse(trimmed) {
            let scheme = parsed.scheme();
            if (scheme == "http" || scheme == "https") && parsed.host_str().is_some() {
                if seen.insert(trimmed.to_string()) {
                    out.push(trimmed.to_string());
                }
            }
        }
    }
    out
}

/// Builds a BEP 0017 Hoffman-style piece request URL:
/// `<base_url>?info_hash=<percent-encoded-20B>&piece=<piece_index>[&ranges=s1-e1,s2-e2]`
///
/// Preserves existing query parameters on `base_url` (joining with `&` if `?` is already present).
pub fn build_hoffman_piece_url(
    base_url: &str,
    info_hash: &[u8; 20],
    piece_index: u32,
    ranges: Option<&[(u64, u64)]>,
) -> Result<String, EngineError> {
    let parsed = url::Url::parse(base_url).map_err(|e| {
        EngineError::Error(format!(
            "Invalid BEP 0017 HTTP seed URL '{}': {}",
            base_url, e
        ))
    })?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(EngineError::Error(format!(
            "Unsupported BEP 0017 HTTP seed scheme '{}'",
            scheme
        )));
    }

    // Strip any fragment before appending query parameters
    let base_no_frag = base_url.split('#').next().unwrap_or(base_url);
    let sep = if base_no_frag.contains('?') {
        if base_no_frag.ends_with('?') || base_no_frag.ends_with('&') {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };

    let encoded_ih = urlencoding::encode_binary(info_hash);
    let mut out = format!(
        "{}{}info_hash={}&piece={}",
        base_no_frag, sep, encoded_ih, piece_index
    );

    if let Some(rs) = ranges {
        if !rs.is_empty() {
            out.push_str("&ranges=");
            for (i, (start, end)) in rs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&format!("{}-{}", start, end));
            }
        }
    }

    Ok(out)
}

/// Parses the BEP 0017 `503 Service Temporarily Unavailable` retry interval.
///
/// Per BEP 0017, the HTTP seed responds with a plain ASCII integer in the body
/// indicating the minimum number of seconds to wait before retrying. Falls back
/// to the `Retry-After` HTTP header and then to `DEFAULT_RETRY_AFTER_SECS`.
pub fn parse_bep17_retry_delay(retry_after_header: Option<&str>, body: &[u8]) -> Duration {
    let body_secs = std::str::from_utf8(body)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());

    let header_secs = retry_after_header.and_then(|s| s.trim().parse::<u64>().ok());

    let secs = body_secs
        .or(header_secs)
        .unwrap_or(DEFAULT_RETRY_AFTER_SECS)
        .clamp(MIN_RETRY_AFTER_SECS, MAX_RETRY_AFTER_SECS);
    Duration::from_secs(secs)
}

struct HttpSeedCleanupGuard {
    stats_registry: Arc<StatsRegistry>,
    info_hash_sha1: String,
    peer_ip: IpAddr,
    peer_port: u16,
}

impl Drop for HttpSeedCleanupGuard {
    fn drop(&mut self) {
        self.stats_registry
            .peer_disconnected(&self.info_hash_sha1, self.peer_ip, self.peer_port);
    }
}

pub struct HoffmanSeedWorker {
    pub seed_index: usize,
    pub base_url: String,
    pub info_hash: [u8; 20],
    pub total_pieces: usize,
    pub piece_length: u32,
    pub total_torrent_size: u64,
    pub piece_hashes: Arc<Vec<u8>>,
    pub piece_allocator: Arc<Mutex<PieceAllocator>>,
    pub file_map: Arc<RwLock<Vec<FileRegion>>>,
    pub parts_file: Option<Arc<hydroxy_storage_io::parts_file::PartsFile>>,
    pub torrent_state: Arc<Mutex<TorrentState>>,
    pub stats_registry: Arc<StatsRegistry>,
    pub have_tx: broadcast::Sender<u32>,
    pub concurrency_sem: Arc<Semaphore>,
    pub download_limiter: BandwidthLimits,
    /// Optional override for `503` retry delay clamping (used by tests to avoid multi-second sleeps).
    pub min_retry_override: Option<Duration>,
}

enum HoffmanFetchOutcome {
    Data(Vec<u8>),
    RetryAfter(Duration),
    TransientError(String),
    FatalError(String),
}

impl HoffmanSeedWorker {
    pub async fn start(self) {
        if self.total_pieces == 0 || self.total_torrent_size == 0 {
            return;
        }
        if self.piece_allocator.lock().await.all_complete() {
            return;
        }

        let parsed = match url::Url::parse(&self.base_url) {
            Ok(u) => u,
            Err(e) => {
                warn!("Invalid BEP 0017 HTTP seed URL '{}': {}", self.base_url, e);
                return;
            }
        };
        let host = match parsed.host_str() {
            Some(h) => h.trim_matches(|c| c == '[' || c == ']').to_string(),
            None => return,
        };
        let default_port = if parsed.scheme() == "https" { 443 } else { 80 };
        let raw_port = parsed.port().unwrap_or(default_port);

        let resolved_ip = hydroxy_tracker::resolve_host_ports(&host, raw_port)
            .await
            .ok()
            .and_then(|v| v.first().map(|sa| sa.ip()))
            .unwrap_or_else(|| {
                IpAddr::V4(Ipv4Addr::new(0, 0, 1, ((self.seed_index % 250) + 1) as u8))
            });
        // Offset display port distinctly from BEP 0019 WebSeeds sharing the same host
        let display_port = raw_port.wrapping_add(1000u16.wrapping_add(self.seed_index as u16));
        let client_label = format!("HTTPSeed ({})", host);
        let info_hash_sha1 = OtherInfos::to_sha1(&self.info_hash);

        self.stats_registry.webseed_connected(
            &info_hash_sha1,
            resolved_ip,
            display_port,
            client_label,
        );
        let _cleanup_guard = HttpSeedCleanupGuard {
            stats_registry: Arc::clone(&self.stats_registry),
            info_hash_sha1: info_hash_sha1.clone(),
            peer_ip: resolved_ip,
            peer_port: display_port,
        };

        let full_bitfield = PieceAllocator::build_full_bitfield(self.total_pieces);
        let mut excluded_pieces: HashSet<usize> = HashSet::new();
        let mut consecutive_errors: u32 = 0;
        let mut corrupt_pieces: u32 = 0;

        info!(
            "BEP 0017 HTTPSeed worker started: '{}' for torrent {}",
            self.base_url, info_hash_sha1
        );

        loop {
            let permit = match self.concurrency_sem.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => break,
            };

            let piece_idx_opt = {
                let mut alloc = self.piece_allocator.lock().await;
                if alloc.all_complete() {
                    debug!(
                        "All pieces complete — stopping BEP 0017 HTTPSeed worker '{}'",
                        self.base_url
                    );
                    break;
                }
                alloc.allocate_piece_excluding(
                    &full_bitfield,
                    &resolved_ip,
                    self.total_pieces,
                    &excluded_pieces,
                )
            };

            let piece_idx = match piece_idx_opt {
                Some(idx) => idx,
                None => {
                    drop(permit);
                    if self.piece_allocator.lock().await.all_complete() {
                        break;
                    }
                    self.stats_registry.update_peer_state(
                        &info_hash_sha1,
                        resolved_ip,
                        display_port,
                        PeerConnectionState::Connected,
                    );
                    excluded_pieces.clear();
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
            };

            let expected_len = PieceAssembler::actual_piece_length(
                piece_idx as u32,
                self.total_pieces as u32,
                self.piece_length,
                self.total_torrent_size,
            ) as usize;

            let req_url = match build_hoffman_piece_url(
                &self.base_url,
                &self.info_hash,
                piece_idx as u32,
                None,
            ) {
                Ok(u) => u,
                Err(e) => {
                    self.piece_allocator.lock().await.release_piece(piece_idx);
                    warn!(
                        "BEP 0017 HTTPSeed '{}' URL error on piece {}: {} — retiring",
                        self.base_url, piece_idx, e
                    );
                    break;
                }
            };

            let outcome = self
                .fetch_piece(
                    &req_url,
                    expected_len,
                    &info_hash_sha1,
                    resolved_ip,
                    display_port,
                )
                .await;

            drop(permit);

            let piece_buf = match outcome {
                HoffmanFetchOutcome::Data(data) => data,
                HoffmanFetchOutcome::RetryAfter(wait) => {
                    self.piece_allocator.lock().await.release_piece(piece_idx);
                    consecutive_errors += 1;
                    self.stats_registry.update_peer_state(
                        &info_hash_sha1,
                        resolved_ip,
                        display_port,
                        PeerConnectionState::Choked,
                    );
                    let actual_wait = self.min_retry_override.unwrap_or(wait);
                    warn!(
                        "BEP 0017 HTTPSeed '{}' busy (503/429) on piece {} — backing off for {:?}",
                        self.base_url, piece_idx, actual_wait
                    );
                    if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                        warn!(
                            "BEP 0017 HTTPSeed '{}' exceeded max retries — retiring",
                            self.base_url
                        );
                        break;
                    }
                    tokio::time::sleep(actual_wait).await;
                    continue;
                }
                HoffmanFetchOutcome::TransientError(msg) => {
                    self.piece_allocator.lock().await.release_piece(piece_idx);
                    consecutive_errors += 1;
                    let backoff = self.min_retry_override.unwrap_or_else(|| {
                        Duration::from_secs((2u64 << consecutive_errors.min(4)).min(30))
                    });
                    warn!(
                        "BEP 0017 HTTPSeed '{}' transient error on piece {} ({}/{}) [{:?} backoff]: {}",
                        self.base_url,
                        piece_idx,
                        consecutive_errors,
                        MAX_CONSECUTIVE_ERRORS,
                        backoff,
                        msg
                    );
                    if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                        break;
                    }
                    tokio::time::sleep(backoff).await;
                    continue;
                }
                HoffmanFetchOutcome::FatalError(msg) => {
                    self.piece_allocator.lock().await.release_piece(piece_idx);
                    warn!("BEP 0017 HTTPSeed '{}' retired: {}", self.base_url, msg);
                    break;
                }
            };

            // SHA-1 verify piece on blocking pool
            let hash_start = piece_idx * 20;
            if hash_start + 20 > self.piece_hashes.len() {
                self.piece_allocator.lock().await.release_piece(piece_idx);
                break;
            }
            let mut expected_hash = [0u8; 20];
            expected_hash.copy_from_slice(&self.piece_hashes[hash_start..hash_start + 20]);

            let verify_res = tokio::task::spawn_blocking(move || {
                let valid = PieceAssembler::verify_piece(&piece_buf, &expected_hash);
                (valid, piece_buf)
            })
            .await;

            let (is_valid, verified_buf) = match verify_res {
                Ok(pair) => pair,
                Err(e) => {
                    self.piece_allocator.lock().await.release_piece(piece_idx);
                    warn!("BEP 0017 HTTPSeed SHA-1 join error: {}", e);
                    break;
                }
            };

            if !is_valid {
                self.piece_allocator.lock().await.release_piece(piece_idx);
                corrupt_pieces += 1;
                excluded_pieces.insert(piece_idx);
                warn!(
                    "BEP 0017 HTTPSeed '{}' returned corrupt data failing SHA-1 on piece {} ({}/{})",
                    self.base_url, piece_idx, corrupt_pieces, MAX_CORRUPT_PIECES
                );
                if corrupt_pieces >= MAX_CORRUPT_PIECES {
                    warn!(
                        "BEP 0017 HTTPSeed '{}' sent {} corrupt pieces — permanently retiring for session",
                        self.base_url, corrupt_pieces
                    );
                    break;
                }
                let wait = self
                    .min_retry_override
                    .unwrap_or_else(|| Duration::from_secs(5));
                tokio::time::sleep(wait).await;
                continue;
            }

            // Write verified piece to disk
            let write_res = {
                let map = self.file_map.read().await;
                PieceIO::write_piece_to_disk_with_parts(
                    &*map,
                    piece_idx as u32,
                    self.piece_length,
                    &verified_buf,
                    self.parts_file.as_deref(),
                )
                .await
            };
            if let Err(e) = write_res {
                self.piece_allocator.lock().await.release_piece(piece_idx);
                warn!(
                    "BEP 0017 HTTPSeed disk write error on piece {} for {}: {}",
                    piece_idx, info_hash_sha1, e
                );
                break;
            }

            consecutive_errors = 0;
            excluded_pieces.remove(&piece_idx);

            self.stats_registry.piece_completed(
                &info_hash_sha1,
                resolved_ip,
                display_port,
                piece_idx,
            );

            {
                let snap = self.stats_registry.snapshot_torrent(&info_hash_sha1);
                let mut state = self.torrent_state.lock().await;
                state.mark_completed_piece(piece_idx);
                if let Some(s) = snap {
                    state.total_downloaded = state.total_downloaded.max(s.downloaded_bytes);
                    state.total_uploaded = state.total_uploaded.max(s.uploaded_bytes);
                }
                let snapshot = state.clone();
                if let Err(e) = TorrentState::save_state(snapshot).await {
                    warn!(
                        "State save failed after BEP 0017 HTTPSeed piece {}: {}",
                        piece_idx, e
                    );
                }
            }

            self.piece_allocator.lock().await.mark_complete(piece_idx);
            let _ = self.have_tx.send(piece_idx as u32);
            debug!(
                "BEP 0017 HTTPSeed '{}' completed & verified piece {}",
                self.base_url, piece_idx
            );
        }
    }

    async fn fetch_piece(
        &self,
        req_url: &str,
        expected_len: usize,
        info_hash_sha1: &str,
        peer_ip: IpAddr,
        peer_port: u16,
    ) -> HoffmanFetchOutcome {
        let send_fut = shared_webseed_client().get(req_url).send();
        let mut response = match tokio::time::timeout(HEADER_TIMEOUT, send_fut).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => return HoffmanFetchOutcome::TransientError(e.to_string()),
            Err(_) => {
                return HoffmanFetchOutcome::TransientError(format!(
                    "HTTP header timeout requesting {}",
                    req_url
                ));
            }
        };

        let status = response.status();
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            let retry_header = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            // Read small body (up to 64 bytes) to parse BEP 0017 ASCII retry-seconds integer
            let mut body = Vec::new();
            while body.len() < 64 {
                match tokio::time::timeout(Duration::from_secs(3), response.chunk()).await {
                    Ok(Ok(Some(chunk))) => {
                        let remaining = 64 - body.len();
                        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                    }
                    _ => break,
                }
            }
            let wait = parse_bep17_retry_delay(retry_header.as_deref(), &body);
            return HoffmanFetchOutcome::RetryAfter(wait);
        }

        if status != reqwest::StatusCode::OK {
            if status.is_server_error() {
                return HoffmanFetchOutcome::TransientError(format!("HTTP {}", status));
            }
            return HoffmanFetchOutcome::FatalError(format!("HTTP {} for {}", status, req_url));
        }

        if let Some(cl) = response.content_length() {
            if cl != expected_len as u64 {
                return HoffmanFetchOutcome::TransientError(format!(
                    "BEP 0017 Content-Length mismatch: got {}, expected {}",
                    cl, expected_len
                ));
            }
        }

        let mut buf = Vec::with_capacity(expected_len);
        loop {
            match tokio::time::timeout(CHUNK_READ_TIMEOUT, response.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    if buf.len() + chunk.len() > expected_len {
                        return HoffmanFetchOutcome::FatalError(format!(
                            "BEP 0017 response exceeded expected piece length ({} > {})",
                            buf.len() + chunk.len(),
                            expected_len
                        ));
                    }
                    let chunk_len = chunk.len() as u64;
                    buf.extend_from_slice(&chunk);
                    self.download_limiter.acquire(chunk_len).await;
                    self.stats_registry.record_download(
                        info_hash_sha1,
                        peer_ip,
                        peer_port,
                        chunk_len,
                    );
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => return HoffmanFetchOutcome::TransientError(e.to_string()),
                Err(_) => {
                    return HoffmanFetchOutcome::TransientError(
                        "HTTP body stream read timed out".to_string(),
                    );
                }
            }
        }

        if buf.len() != expected_len {
            return HoffmanFetchOutcome::TransientError(format!(
                "Truncated BEP 0017 piece body: got {} bytes, expected {}",
                buf.len(),
                expected_len
            ));
        }

        HoffmanFetchOutcome::Data(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::{Digest, Sha1};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_bep0017_url_building_and_retry_delay_parsing() {
        let mut ih = [0u8; 20];
        ih[0] = 0x12;
        ih[1] = 0x34;
        ih[2] = b'A';
        ih[3] = 0xFF;

        let u1 = build_hoffman_piece_url("http://seed.example.com/seed.php", &ih, 7, None).unwrap();
        assert!(u1.starts_with("http://seed.example.com/seed.php?info_hash=%124A%FF"));
        assert!(u1.ends_with("&piece=7"));

        // Preserves existing query parameter and encodes optional ranges
        let u2 = build_hoffman_piece_url(
            "https://seed.example.com/bep17?auth=tok#ignored",
            &ih,
            3,
            Some(&[(0, 16383), (32768, 49151)]),
        )
        .unwrap();
        assert!(u2.starts_with("https://seed.example.com/bep17?auth=tok&info_hash="));
        assert!(u2.ends_with("&piece=3&ranges=0-16383,32768-49151"));

        // Retry delay: BEP 0017 ASCII integer body takes precedence over header
        assert_eq!(
            parse_bep17_retry_delay(Some("120"), b"45\n"),
            Duration::from_secs(45)
        );
        // Header fallback when body is non-numeric
        assert_eq!(
            parse_bep17_retry_delay(Some("90"), b"Service Busy"),
            Duration::from_secs(90)
        );
        // Clamping lower & upper bounds
        assert_eq!(
            parse_bep17_retry_delay(None, b"1"),
            Duration::from_secs(MIN_RETRY_AFTER_SECS)
        );
        assert_eq!(
            parse_bep17_retry_delay(None, b"9999"),
            Duration::from_secs(MAX_RETRY_AFTER_SECS)
        );
        // Default when neither present
        assert_eq!(
            parse_bep17_retry_delay(None, b""),
            Duration::from_secs(DEFAULT_RETRY_AFTER_SECS)
        );
    }

    #[tokio::test]
    async fn test_bep0017_end_to_end_hoffman_seed_with_503_retry_and_verification() {
        let data = b"0123456789ABCDEFhello-bep17".to_vec(); // 27 bytes -> piece 0 = 16B, piece 1 = 11B
        let piece0_hash: [u8; 20] = Sha1::digest(&data[0..16]).into();
        let piece1_hash: [u8; 20] = Sha1::digest(&data[16..27]).into();
        let mut piece_hashes = Vec::with_capacity(40);
        piece_hashes.extend_from_slice(&piece0_hash);
        piece_hashes.extend_from_slice(&piece1_hash);

        let info_hash = [0x12u8; 20];
        let expected_encoded_ih = urlencoding::encode_binary(&info_hash).into_owned();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_data = data.clone();
        let srv_expected_ih = expected_encoded_ih.clone();
        let req_count = Arc::new(AtomicUsize::new(0));
        let srv_req_count = Arc::clone(&req_count);

        let srv_handle = tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let d = srv_data.clone();
                let exp_ih = srv_expected_ih.clone();
                let counter = Arc::clone(&srv_req_count);
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let n = match stream.read(&mut req_buf).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    let req_str = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req_str.lines().next().unwrap_or("");
                    let target = first_line.split_whitespace().nth(1).unwrap_or("");

                    // First request returns BEP 0017 `503` with ASCII integer body `"10"`
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n10";
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }

                    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
                    let mut got_ih = None;
                    let mut got_piece = None;
                    for pair in query.split('&') {
                        if let Some((k, v)) = pair.split_once('=') {
                            if k == "info_hash" {
                                got_ih = Some(v);
                            } else if k == "piece" {
                                got_piece = v.parse::<usize>().ok();
                            }
                        }
                    }

                    if got_ih != Some(exp_ih.as_str()) {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }

                    let slice = match got_piece {
                        Some(0) => &d[0..16],
                        Some(1) => &d[16..27],
                        _ => {
                            let _ = stream
                                .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                            return;
                        }
                    };

                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(slice).await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_bep17_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let out_file = temp_dir.join("payload.bin");

        let file_map = Arc::new(RwLock::new(vec![FileRegion {
            path: out_file.to_string_lossy().to_string(),
            offset_in_torrent: 0,
            length: data.len() as u64,
            skipped: false,
            is_padding: false,
        }]));

        let info_hash_sha1 = OtherInfos::to_sha1(&info_hash);
        let stats_registry = Arc::new(StatsRegistry::new());
        stats_registry.register_torrent(
            &info_hash_sha1,
            "bep17-test",
            "default",
            "",
            2,
            16,
            data.len() as u64,
            vec![],
            vec![],
        );
        stats_registry.set_initial_bitfield(&info_hash_sha1, &[0u8], 0, 0);

        let piece_allocator = Arc::new(Mutex::new(PieceAllocator::new(2)));
        piece_allocator.lock().await.sequential = true;

        let torrent_state = Arc::new(Mutex::new(TorrentState {
            info_hash_v1: info_hash_sha1.clone(),
            version: 1,
            added_time: 0,
            total_downloaded: 0,
            total_uploaded: 0,
            paused: 0,
            sequential: 1,
            super_seeding: 0,
            max_download_speed_kbps: 0,
            max_upload_speed_kbps: 0,
            max_peers: 0,
            pieces: vec![0u8],
            file_priority: Vec::new(),
            trackers: vec![],
        }));
        let (have_tx, mut have_rx) = broadcast::channel(8);

        let worker = HoffmanSeedWorker {
            seed_index: 0,
            base_url: format!("http://{}/seed.php", addr),
            info_hash,
            total_pieces: 2,
            piece_length: 16,
            total_torrent_size: data.len() as u64,
            piece_hashes: Arc::new(piece_hashes),
            piece_allocator: Arc::clone(&piece_allocator),
            file_map: Arc::clone(&file_map),
            parts_file: None,
            torrent_state,
            stats_registry: Arc::clone(&stats_registry),
            have_tx,
            concurrency_sem: Arc::new(Semaphore::new(2)),
            download_limiter: BandwidthLimits::unlimited(),
            min_retry_override: Some(Duration::from_millis(10)),
        };

        worker.start().await;
        srv_handle.abort();

        // 1 initial 503 + 2 successful piece fetches = 3 requests
        assert_eq!(req_count.load(Ordering::SeqCst), 3);
        assert!(piece_allocator.lock().await.all_complete());
        assert_eq!(have_rx.try_recv().unwrap(), 0);
        assert_eq!(have_rx.try_recv().unwrap(), 1);
        assert_eq!(tokio::fs::read(&out_file).await.unwrap(), data);

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }
}
