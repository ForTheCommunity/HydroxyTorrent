//! BEP 0009: Extension for Peers to Send Metadata Files (`ut_metadata`)
//!
//! Implements both sides of BEP 0009 over BEP 0010 Extension Protocol:
//! 1. **Serving metadata** (`data` / `reject` responses to incoming `request` messages) for all
//!    public torrents (`!is_private`) in `PeerWorker`.
//! 2. **Fetching metadata** in 16 KiB (`16_384`-byte) pieces from peers discovered via DHT,
//!    Trackers (`tr=`), Local Peer Discovery, PEX (`ut_pex`), and `x.pe=` hints, verifying the
//!    assembled `info` dictionary against the expected 20-byte SHA-1 `info_hash`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use hydroxy_bencode::{
    b_dict::BDict,
    decode::{BencodedValue, decode, decode_with_remainder},
    encode::encode,
};
use hydroxy_dht::DHTHandle;
use hydroxy_peer_wire_proto::{
    errors::PeerWireProtocolError, handshake::Handshake, message::PeerMessage,
};
use hydroxy_tracker::Peer;
use hydroxy_utils::parse_peer_id;
use sha1::{Digest, Sha1};
use tokio::{
    net::{TcpStream, tcp::OwnedReadHalf},
    sync::{Mutex, Notify, mpsc},
};
use tracing::{debug, warn};

use crate::{
    errors::EngineError,
    pex::{self, UT_METADATA_EXT_ID, UT_METADATA_NAME},
    stats::{stats::PeerConnectionState, stats_registry::StatsRegistry},
};

/// Standard BEP 0009 metadata block size: 16 KiB (`16_384` bytes).
pub const METADATA_PIECE_SIZE: usize = 16 * 1024;

/// Hard upper bound on accepted `metadata_size` (16 MiB) to prevent memory exhaustion DoS.
pub const MAX_METADATA_SIZE: usize = 16 * 1024 * 1024;

/// Maximum distinct `metadata_size` candidates tracked concurrently (anti-poisoning cap).
const MAX_CANDIDATE_SIZES: usize = 4;

/// Timeout before an in-flight metadata piece can be re-requested from another peer.
const METADATA_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

/// Maximum pipelined metadata piece requests per peer connection.
const MAX_METADATA_PIPELINE: usize = 8;

/// Maximum `ut_metadata` requests served to a single peer connection (anti-flood protection).
pub const MAX_SERVED_METADATA_REQUESTS_MULTIPLIER: usize = 4;

/// BEP 0009 `msg_type` values.
pub const MSG_TYPE_REQUEST: i64 = 0;
pub const MSG_TYPE_DATA: i64 = 1;
pub const MSG_TYPE_REJECT: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UtMetadataMessage {
    Request {
        piece: u32,
    },
    Data {
        piece: u32,
        total_size: usize,
        data: Vec<u8>,
    },
    Reject {
        piece: u32,
    },
}

/// Parses remote peer's `m.ut_metadata` extended ID and top-level `metadata_size`
/// from a BEP 0010 Extended Handshake payload.
pub fn parse_remote_ut_metadata(payload: &[u8]) -> (Option<u8>, Option<usize>) {
    let Ok(BencodedValue::Dictionary(dict)) = decode(payload) else {
        return (None, None);
    };
    let bdict = BDict::new(&dict);

    let ext_id = bdict
        .get_dict(b"m")
        .and_then(|m| m.get_int(UT_METADATA_NAME))
        .filter(|&id| id > 0 && id <= 255)
        .map(|id| id as u8);

    let meta_size = bdict
        .get_int(b"metadata_size")
        .filter(|&sz| sz > 0 && (sz as usize) <= MAX_METADATA_SIZE)
        .map(|sz| sz as usize);

    (ext_id, meta_size)
}

/// Encodes a BEP 0009 `request` payload: `d8:msg_typei0e5:piecei<piece>ee`.
pub fn encode_metadata_request(piece: u32) -> Vec<u8> {
    let mut dict = BTreeMap::new();
    dict.insert(
        b"msg_type".to_vec(),
        BencodedValue::Integer(MSG_TYPE_REQUEST),
    );
    dict.insert(b"piece".to_vec(), BencodedValue::Integer(piece as i64));
    encode(&BencodedValue::Dictionary(dict))
}

/// Encodes a BEP 0009 `reject` payload: `d8:msg_typei2e5:piecei<piece>ee`.
pub fn encode_metadata_reject(piece: u32) -> Vec<u8> {
    let mut dict = BTreeMap::new();
    dict.insert(
        b"msg_type".to_vec(),
        BencodedValue::Integer(MSG_TYPE_REJECT),
    );
    dict.insert(b"piece".to_vec(), BencodedValue::Integer(piece as i64));
    encode(&BencodedValue::Dictionary(dict))
}

/// Encodes a BEP 0009 `data` payload:
/// `d8:msg_typei1e5:piecei<piece>e10:total_sizei<total_size>ee` + `<raw_slice>`.
pub fn encode_metadata_data(piece: u32, total_size: usize, raw_slice: &[u8]) -> Vec<u8> {
    let mut dict = BTreeMap::new();
    dict.insert(b"msg_type".to_vec(), BencodedValue::Integer(MSG_TYPE_DATA));
    dict.insert(b"piece".to_vec(), BencodedValue::Integer(piece as i64));
    dict.insert(
        b"total_size".to_vec(),
        BencodedValue::Integer(total_size as i64),
    );

    let mut out = encode(&BencodedValue::Dictionary(dict));
    out.extend_from_slice(raw_slice);
    out
}

/// Decodes an incoming BEP 0009 `ut_metadata` extended message payload.
pub fn decode_ut_metadata_message(payload: &[u8]) -> Option<UtMetadataMessage> {
    let (header_val, remainder) = decode_with_remainder(payload).ok()?;
    let BencodedValue::Dictionary(dict) = header_val else {
        return None;
    };
    let bdict = BDict::new(&dict);
    let msg_type = bdict.get_int(b"msg_type")?;
    let piece_i64 = bdict.get_int(b"piece")?;
    if piece_i64 < 0 || piece_i64 > (u32::MAX as i64) {
        return None;
    }
    let piece = piece_i64 as u32;

    match msg_type {
        MSG_TYPE_REQUEST => Some(UtMetadataMessage::Request { piece }),
        MSG_TYPE_REJECT => Some(UtMetadataMessage::Reject { piece }),
        MSG_TYPE_DATA => {
            let total_i64 = bdict.get_int(b"total_size")?;
            if total_i64 <= 0 || (total_i64 as usize) > MAX_METADATA_SIZE {
                return None;
            }
            let total_size = total_i64 as usize;
            if remainder.is_empty() || remainder.len() > METADATA_PIECE_SIZE {
                return None;
            }
            Some(UtMetadataMessage::Data {
                piece,
                total_size,
                data: remainder.to_vec(),
            })
        }
        _ => None,
    }
}

/// Slices a requested 16 KiB metadata piece from our verified `raw_info_bytes`.
pub fn slice_metadata_piece(raw_info_bytes: &[u8], piece: u32) -> Option<&[u8]> {
    if raw_info_bytes.is_empty() {
        return None;
    }
    let start = (piece as usize).checked_mul(METADATA_PIECE_SIZE)?;
    if start >= raw_info_bytes.len() {
        return None;
    }
    let end = (start + METADATA_PIECE_SIZE).min(raw_info_bytes.len());
    Some(&raw_info_bytes[start..end])
}

#[derive(Clone, Copy)]
enum MetaChunkState {
    Missing,
    InFlight(Instant),
    Received,
}

struct MetadataCandidate {
    total_size: usize,
    num_pieces: usize,
    chunks: Vec<MetaChunkState>,
    buffer: Vec<u8>,
}

impl MetadataCandidate {
    fn new(total_size: usize) -> Self {
        let num_pieces = (total_size + METADATA_PIECE_SIZE - 1) / METADATA_PIECE_SIZE;
        Self {
            total_size,
            num_pieces,
            chunks: vec![MetaChunkState::Missing; num_pieces],
            buffer: vec![0u8; total_size],
        }
    }

    fn expected_piece_len(&self, piece: usize) -> Option<usize> {
        if piece >= self.num_pieces {
            return None;
        }
        let start = piece * METADATA_PIECE_SIZE;
        Some((self.total_size - start).min(METADATA_PIECE_SIZE))
    }

    fn received_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| matches!(c, MetaChunkState::Received))
            .count()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MetadataDataOutcome {
    Accepted { progress_pct: u8 },
    Verified(Vec<u8>),
    Ignored,
    HashMismatch,
}

struct CollectorState {
    candidates: HashMap<usize, MetadataCandidate>,
    verified_bytes: Option<Vec<u8>>,
}

/// Thread-safe coordinator that assembles 16 KiB BEP 0009 metadata pieces across concurrent peers
/// and verifies the SHA-1 `info_hash` upon completion.
pub struct MetadataCollector {
    info_hash: [u8; 20],
    inner: Mutex<CollectorState>,
    completed_notify: Notify,
}

impl MetadataCollector {
    pub fn new(info_hash: [u8; 20]) -> Self {
        Self {
            info_hash,
            inner: Mutex::new(CollectorState {
                candidates: HashMap::new(),
                verified_bytes: None,
            }),
            completed_notify: Notify::new(),
        }
    }

    pub fn completed_notify(&self) -> &Notify {
        &self.completed_notify
    }

    pub async fn take_verified(&self) -> Option<Vec<u8>> {
        self.inner.lock().await.verified_bytes.clone()
    }

    pub async fn is_complete(&self) -> bool {
        self.inner.lock().await.verified_bytes.is_some()
    }

    /// Registers a peer's advertised `metadata_size` and allocates up to `max_pieces` missing
    /// (or timed-out) piece indices to request next.
    pub async fn allocate_requests(&self, total_size: usize, max_pieces: usize) -> Vec<u32> {
        if total_size == 0 || total_size > MAX_METADATA_SIZE || max_pieces == 0 {
            return Vec::new();
        }

        let mut guard = self.inner.lock().await;
        if guard.verified_bytes.is_some() {
            return Vec::new();
        }

        if !guard.candidates.contains_key(&total_size) {
            if guard.candidates.len() >= MAX_CANDIDATE_SIZES {
                return Vec::new();
            }
            guard
                .candidates
                .insert(total_size, MetadataCandidate::new(total_size));
        }

        let cand = guard.candidates.get_mut(&total_size).unwrap();
        let now = Instant::now();
        let mut out = Vec::with_capacity(max_pieces);

        // Pass 1: strictly unrequested pieces
        for (idx, state) in cand.chunks.iter_mut().enumerate() {
            if out.len() >= max_pieces {
                break;
            }
            if matches!(state, MetaChunkState::Missing) {
                *state = MetaChunkState::InFlight(now);
                out.push(idx as u32);
            }
        }

        // Pass 2: stalled in-flight pieces (timed out) or endgame duplicate fetch when few left
        if out.is_empty() {
            for (idx, state) in cand.chunks.iter_mut().enumerate() {
                if out.len() >= max_pieces {
                    break;
                }
                if let MetaChunkState::InFlight(ts) = state {
                    if now.saturating_duration_since(*ts) >= METADATA_REQUEST_TIMEOUT {
                        *state = MetaChunkState::InFlight(now);
                        out.push(idx as u32);
                    }
                }
            }
        }

        out
    }

    pub async fn on_reject(&self, total_size: Option<usize>, piece: u32) {
        let mut guard = self.inner.lock().await;
        if let Some(sz) = total_size {
            if let Some(cand) = guard.candidates.get_mut(&sz) {
                let idx = piece as usize;
                if idx < cand.chunks.len()
                    && matches!(cand.chunks[idx], MetaChunkState::InFlight(_))
                {
                    cand.chunks[idx] = MetaChunkState::Missing;
                }
            }
        } else {
            for cand in guard.candidates.values_mut() {
                let idx = piece as usize;
                if idx < cand.chunks.len()
                    && matches!(cand.chunks[idx], MetaChunkState::InFlight(_))
                {
                    cand.chunks[idx] = MetaChunkState::Missing;
                }
            }
        }
    }

    pub async fn on_data(&self, piece: u32, total_size: usize, data: &[u8]) -> MetadataDataOutcome {
        if total_size == 0 || total_size > MAX_METADATA_SIZE {
            return MetadataDataOutcome::Ignored;
        }

        let mut guard = self.inner.lock().await;
        if let Some(ref verified) = guard.verified_bytes {
            return MetadataDataOutcome::Verified(verified.clone());
        }

        if !guard.candidates.contains_key(&total_size) {
            if guard.candidates.len() >= MAX_CANDIDATE_SIZES {
                return MetadataDataOutcome::Ignored;
            }
            guard
                .candidates
                .insert(total_size, MetadataCandidate::new(total_size));
        }

        let cand = guard.candidates.get_mut(&total_size).unwrap();
        let idx = piece as usize;
        let Some(expected_len) = cand.expected_piece_len(idx) else {
            return MetadataDataOutcome::Ignored;
        };
        if data.len() != expected_len {
            return MetadataDataOutcome::Ignored;
        }

        if !matches!(cand.chunks[idx], MetaChunkState::Received) {
            let start = idx * METADATA_PIECE_SIZE;
            cand.buffer[start..start + expected_len].copy_from_slice(data);
            cand.chunks[idx] = MetaChunkState::Received;
        }

        let received = cand.received_count();
        let num_pieces = cand.num_pieces;

        if received < num_pieces {
            let pct = ((received * 100) / num_pieces.max(1)).min(99) as u8;
            return MetadataDataOutcome::Accepted { progress_pct: pct };
        }

        // All pieces received for this candidate — verify SHA-1 against expected info_hash!
        let digest: [u8; 20] = Sha1::digest(&cand.buffer).into();
        if digest == self.info_hash {
            let full = cand.buffer.clone();
            guard.verified_bytes = Some(full.clone());
            guard.candidates.clear();
            drop(guard);
            self.completed_notify.notify_waiters();
            MetadataDataOutcome::Verified(full)
        } else {
            warn!(
                "BEP 0009 metadata SHA-1 mismatch for candidate total_size={} — discarding poisoned buffer",
                total_size
            );
            guard.candidates.remove(&total_size);
            MetadataDataOutcome::HashMismatch
        }
    }
}

struct MetadataPeerGuards {
    stats_registry: Arc<StatsRegistry>,
    info_hash_sha1: String,
    ip_addr: IpAddr,
    port: u16,
    connected_peer_ids: Arc<Mutex<HashSet<[u8; 20]>>>,
    remote_peer_id: [u8; 20],
    registered_stats: bool,
}

impl Drop for MetadataPeerGuards {
    fn drop(&mut self) {
        if self.registered_stats {
            self.stats_registry
                .peer_disconnected(&self.info_hash_sha1, self.ip_addr, self.port);
        }
        let remote_id = self.remote_peer_id;
        if let Ok(mut ids) = self.connected_peer_ids.try_lock() {
            ids.remove(&remote_id);
        } else {
            let ids_clone = Arc::clone(&self.connected_peer_ids);
            tokio::spawn(async move {
                ids_clone.lock().await.remove(&remote_id);
            });
        }
    }
}

pub struct MetadataPeerSession {
    pub ip_addr: IpAddr,
    pub port: u16,
    pub info_hash: [u8; 20],
    pub info_hash_sha1: String,
    pub session_peer_id: [u8; 20],
    pub collector: Arc<MetadataCollector>,
    pub stats_registry: Arc<StatsRegistry>,
    pub connected_peer_ids: Arc<Mutex<HashSet<[u8; 20]>>>,
    pub peer_tx: mpsc::Sender<Vec<Peer>>,
    pub dht_handle: Option<DHTHandle>,
}

impl MetadataPeerSession {
    pub async fn start_outbound(self) -> Result<(), EngineError> {
        let addr = std::net::SocketAddr::new(self.ip_addr, self.port);
        let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr))
            .await
            .map_err(|_| EngineError::Timeout)??;
        let _ = stream.set_nodelay(true);

        let hs = tokio::time::timeout(
            Duration::from_secs(5),
            Handshake::new(self.info_hash, self.session_peer_id).do_handshake(&mut stream),
        )
        .await
        .map_err(|_| EngineError::Timeout)??;

        self.run_stream(
            stream,
            hs.peer_id,
            hs.supports_extensions(),
            hs.supports_dht(),
            hs.supports_fast(),
        )
        .await
    }

    pub async fn start_inbound(
        self,
        stream: TcpStream,
        remote_peer_id: [u8; 20],
        supports_extensions: bool,
        supports_dht: bool,
        supports_fast: bool,
    ) -> Result<(), EngineError> {
        let _ = stream.set_nodelay(true);
        self.run_stream(
            stream,
            remote_peer_id,
            supports_extensions,
            supports_dht,
            supports_fast,
        )
        .await
    }

    async fn run_stream(
        self,
        mut stream: TcpStream,
        remote_peer_id: [u8; 20],
        supports_extensions: bool,
        supports_dht: bool,
        supports_fast: bool,
    ) -> Result<(), EngineError> {
        if remote_peer_id == self.session_peer_id {
            return Err(EngineError::PWPError(PeerWireProtocolError::SelfConnection));
        }

        if !supports_extensions {
            debug!(
                "Metadata peer {}:{} does not support BEP 0010 extensions — closing",
                self.ip_addr, self.port
            );
            return Ok(());
        }

        {
            let mut ids = self.connected_peer_ids.lock().await;
            if !ids.insert(remote_peer_id) {
                return Ok(());
            }
        }

        let mut guard = MetadataPeerGuards {
            stats_registry: Arc::clone(&self.stats_registry),
            info_hash_sha1: self.info_hash_sha1.clone(),
            ip_addr: self.ip_addr,
            port: self.port,
            connected_peer_ids: Arc::clone(&self.connected_peer_ids),
            remote_peer_id,
            registered_stats: false,
        };

        // Send BEP 0010 Extended Handshake (advertising ut_metadata & ut_pex), HaveNone (if Fast), and DHT Port
        tokio::time::timeout(Duration::from_secs(10), async {
            let ext_hs = pex::build_extended_handshake_with_metadata(None);
            PeerMessage::Extended {
                id: pex::EXTENSION_HANDSHAKE_ID,
                payload: ext_hs,
            }
            .write(&mut stream)
            .await?;

            if supports_fast {
                PeerMessage::HaveNone.write(&mut stream).await?;
            }

            if supports_dht {
                if let Some(ref dht) = self.dht_handle {
                    if let Ok(addr) = dht.local_addr() {
                        PeerMessage::Port(addr.port()).write(&mut stream).await?;
                    }
                }
            }

            Ok::<(), EngineError>(())
        })
        .await
        .map_err(|_| EngineError::Timeout)??;

        let client_name = parse_peer_id(&remote_peer_id);
        self.stats_registry.peer_connected(
            &self.info_hash_sha1,
            self.ip_addr,
            self.port,
            client_name,
            PeerConnectionState::Connected,
        );
        guard.registered_stats = true;

        let (mut read_half, mut write_half) = stream.into_split();
        let (out_tx, mut out_rx) = mpsc::channel::<PeerMessage>(64);

        let writer = tokio::spawn(async move {
            let mut keepalive = tokio::time::interval(Duration::from_secs(45));
            keepalive.tick().await;
            loop {
                tokio::select! {
                    _ = keepalive.tick() => {
                        if tokio::time::timeout(
                            Duration::from_secs(10),
                            PeerMessage::KeepAlive.write(&mut write_half),
                        ).await.map_or(true, |r| r.is_err()) {
                            break;
                        }
                    }
                    msg_opt = out_rx.recv() => {
                        match msg_opt {
                            Some(msg) => {
                                if tokio::time::timeout(
                                    Duration::from_secs(10),
                                    msg.write(&mut write_half),
                                ).await.map_or(true, |r| r.is_err()) {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                }
            }
        });

        let res = self.read_loop(&mut read_half, &out_tx).await;
        writer.abort();
        res
    }

    async fn send_more_requests(
        &self,
        out_tx: &mpsc::Sender<PeerMessage>,
        remote_meta_id: u8,
        remote_meta_size: usize,
        in_flight: &mut HashSet<u32>,
    ) {
        let needed = MAX_METADATA_PIPELINE.saturating_sub(in_flight.len());
        if needed == 0 {
            return;
        }
        let next_pieces = self
            .collector
            .allocate_requests(remote_meta_size, needed)
            .await;
        for p in next_pieces {
            in_flight.insert(p);
            let _ = out_tx
                .send(PeerMessage::Extended {
                    id: remote_meta_id,
                    payload: encode_metadata_request(p),
                })
                .await;
        }
    }

    async fn read_loop(
        &self,
        read_half: &mut OwnedReadHalf,
        out_tx: &mpsc::Sender<PeerMessage>,
    ) -> Result<(), EngineError> {
        let mut remote_meta_id: Option<u8> = None;
        let mut remote_meta_size: Option<usize> = None;
        let mut remote_pex_id: Option<u8> = None;
        let mut in_flight: HashSet<u32> = HashSet::new();

        loop {
            if self.collector.is_complete().await {
                return Ok(());
            }

            let mut peek_buf = [0u8; 1];
            tokio::select! {
                _ = self.collector.completed_notify().notified() => {
                    return Ok(());
                }
                peek_res = tokio::time::timeout(Duration::from_secs(10), read_half.peek(&mut peek_buf)) => {
                    match peek_res {
                        Ok(Ok(_)) => {
                            let msg = tokio::time::timeout(
                                Duration::from_secs(20),
                                PeerMessage::read(read_half),
                            )
                            .await
                            .map_err(|_| EngineError::Timeout)??;

                            match msg {
                                PeerMessage::Port(port) if port != 0 => {
                                    if let Some(ref dht) = self.dht_handle {
                                        let target = std::net::SocketAddr::new(self.ip_addr, port);
                                        let dht_clone = dht.clone();
                                        tokio::spawn(async move {
                                            let _ = dht_clone.ping(target).await;
                                        });
                                    }
                                }
                                PeerMessage::Extended { id, payload } => {
                                    if id == pex::EXTENSION_HANDSHAKE_ID {
                                        if let Some(ver) = pex::parse_remote_client_version(&payload) {
                                            self.stats_registry.update_peer_client(
                                                &self.info_hash_sha1,
                                                self.ip_addr,
                                                self.port,
                                                ver,
                                            );
                                        }
                                        if let Some(pex_id) = pex::parse_remote_ut_pex_id(&payload) {
                                            remote_pex_id = Some(pex_id);
                                        }
                                        let (meta_id, meta_sz) = parse_remote_ut_metadata(&payload);
                                        if let Some(mid) = meta_id {
                                            remote_meta_id = Some(mid);
                                        }
                                        if let Some(msz) = meta_sz {
                                            remote_meta_size = Some(msz);
                                        }
                                        if let (Some(mid), Some(msz)) = (remote_meta_id, remote_meta_size) {
                                            self.send_more_requests(out_tx, mid, msz, &mut in_flight).await;
                                        }
                                    } else if Some(id) == remote_pex_id || id == pex::UT_PEX_EXT_ID {
                                        let discovered = pex::parse_pex_added_peers(&payload);
                                        if !discovered.is_empty() {
                                            let _ = self.peer_tx.send(discovered).await;
                                        }
                                    } else if id == UT_METADATA_EXT_ID || Some(id) == remote_meta_id {
                                        if let Some(meta_msg) = decode_ut_metadata_message(&payload) {
                                            match meta_msg {
                                                UtMetadataMessage::Request { piece } => {
                                                    // We do not have complete metadata yet -> reply with reject per BEP 0009
                                                    if let Some(mid) = remote_meta_id {
                                                        let _ = out_tx.send(PeerMessage::Extended {
                                                            id: mid,
                                                            payload: encode_metadata_reject(piece),
                                                        }).await;
                                                    }
                                                }
                                                UtMetadataMessage::Reject { piece } => {
                                                    in_flight.remove(&piece);
                                                    self.collector.on_reject(remote_meta_size, piece).await;
                                                }
                                                UtMetadataMessage::Data { piece, total_size, data } => {
                                                    in_flight.remove(&piece);
                                                    remote_meta_size = Some(total_size);
                                                    self.stats_registry.update_peer_state(
                                                        &self.info_hash_sha1,
                                                        self.ip_addr,
                                                        self.port,
                                                        PeerConnectionState::Downloading,
                                                    );
                                                    match self.collector.on_data(piece, total_size, &data).await {
                                                        MetadataDataOutcome::Verified(_) => {
                                                            return Ok(());
                                                        }
                                                        MetadataDataOutcome::HashMismatch => {
                                                            return Err(EngineError::CorruptData(
                                                                "BEP 0009 metadata SHA-1 verification failed".into(),
                                                            ));
                                                        }
                                                        MetadataDataOutcome::Accepted { progress_pct } => {
                                                            self.stats_registry.update_peer_progress(
                                                                &self.info_hash_sha1,
                                                                self.ip_addr,
                                                                self.port,
                                                                progress_pct as f64,
                                                            );
                                                            if let Some(mid) = remote_meta_id {
                                                                self.send_more_requests(
                                                                    out_tx,
                                                                    mid,
                                                                    total_size,
                                                                    &mut in_flight,
                                                                )
                                                                .await;
                                                            }
                                                        }
                                                        MetadataDataOutcome::Ignored => {}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        Ok(Err(e)) => return Err(EngineError::TcpError(e)),
                        Err(_) => {
                            // 10s read idle tick: retry timed-out metadata pieces if peer advertised metadata_size
                            if let (Some(mid), Some(msz)) = (remote_meta_id, remote_meta_size) {
                                in_flight.clear();
                                self.send_more_requests(out_tx, mid, msz, &mut in_flight).await;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Fetches BEP 0009 (`ut_metadata`) for a Magnet URI without starting piece downloads,
/// returning `(torrent_name, synthesized_torrent_bytes)` so the UI can display a
/// qBittorrent-style file selection tree before adding the torrent.
pub async fn fetch_magnet_metadata_bytes(
    magnet_uri: &str,
    dht_handle: Option<DHTHandle>,
    timeout_secs: u64,
) -> Result<(String, Vec<u8>), String> {
    let magnet = hydroxy_utils::magnet::MagnetUri::parse(magnet_uri.trim())
        .map_err(|e| format!("Invalid magnet URI: {e}"))?;

    let info_hash = magnet.info_hash;
    let info_hash_sha1 = hydroxy_utils::torrent_info::OtherInfos::to_sha1(&info_hash);
    let session_peer_id = hydroxy_utils::get_peer_id();
    let collector = Arc::new(MetadataCollector::new(info_hash));
    let temp_stats = Arc::new(StatsRegistry::new());
    let connected_peer_ids = Arc::new(Mutex::new(HashSet::<[u8; 20]>::new()));

    let (peer_tx, mut peer_rx) = mpsc::channel::<Vec<Peer>>(256);
    let mut bg_tasks: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    let mut worker_set: tokio::task::JoinSet<(IpAddr, u16)> = tokio::task::JoinSet::new();
    let mut connected_peers: HashSet<(IpAddr, u16)> = HashSet::new();
    let mut seen_peers: HashSet<(IpAddr, u16)> = HashSet::new();
    let mut peer_pool: std::collections::VecDeque<Peer> = std::collections::VecDeque::new();

    for hint in &magnet.peer_addrs {
        let ip = Peer::normalize_ip(hint.ip());
        let port = hint.port();
        if port != 0 && Peer::is_valid_peer_ip(ip) && seen_peers.insert((ip, port)) {
            peer_pool.push_back(Peer { ip_addr: ip, port });
        }
    }

    // 1. Query DHT for peers
    if let Some(dht) = dht_handle.clone() {
        let dht_peer_tx = peer_tx.clone();
        bg_tasks.spawn(async move {
            for _ in 0..10 {
                if dht.routing_table_size().await.0 > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let (raw_tx, mut raw_rx) = mpsc::channel::<std::net::SocketAddr>(128);
            let bridge = tokio::spawn(async move {
                let mut batch = Vec::new();
                while let Some(addr) = raw_rx.recv().await {
                    let ip = Peer::normalize_ip(addr.ip());
                    let port = addr.port();
                    if port == 0 || !Peer::is_valid_peer_ip(ip) {
                        continue;
                    }
                    batch.push(Peer { ip_addr: ip, port });
                    if batch.len() >= 8 {
                        let _ = dht_peer_tx.send(std::mem::take(&mut batch)).await;
                    }
                }
                if !batch.is_empty() {
                    let _ = dht_peer_tx.send(batch).await;
                }
            });
            let _ = dht
                .announce_peer_streaming(info_hash, 0, false, raw_tx)
                .await;
            let _ = bridge.await;
        });
    }

    // 2. Query embedded magnet trackers in parallel
    for url in magnet.trackers.iter().take(12) {
        let tracker_url = url.clone();
        let tr_peer_tx = peer_tx.clone();
        bg_tasks.spawn(async move {
            let tracker = hydroxy_tracker::Tracker {
                announce_url: tracker_url,
                downloaded: 0,
                uploaded: 0,
                remaining_size: 16_384,
                info_hash,
                peer_id: session_peer_id,
                port: "6881".to_string(),
                event: Some(hydroxy_tracker::TrackerEvents::Started),
            };
            if let Ok(Ok(resp)) =
                tokio::time::timeout(Duration::from_secs(12), tracker.announce()).await
            {
                let valid: Vec<Peer> = resp
                    .all_peers()
                    .into_iter()
                    .filter(|p| {
                        p.port != 0 && Peer::is_valid_peer_ip(Peer::normalize_ip(p.ip_addr))
                    })
                    .collect();
                if !valid.is_empty() {
                    let _ = tr_peer_tx.send(valid).await;
                }
            }
        });
    }

    const MAX_PREVIEW_PEERS: usize = 32;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.clamp(5, 60));

    let verified_info: Option<Vec<u8>> = loop {
        if let Some(raw) = collector.take_verified().await {
            break Some(raw);
        }

        while connected_peers.len() < MAX_PREVIEW_PEERS {
            let Some(peer) = peer_pool.pop_front() else {
                break;
            };
            let ip = Peer::normalize_ip(peer.ip_addr);
            let port = peer.port;
            if !connected_peers.insert((ip, port)) {
                continue;
            }
            let worker = MetadataPeerSession {
                ip_addr: ip,
                port,
                info_hash,
                info_hash_sha1: info_hash_sha1.clone(),
                session_peer_id,
                collector: Arc::clone(&collector),
                stats_registry: Arc::clone(&temp_stats),
                connected_peer_ids: Arc::clone(&connected_peer_ids),
                peer_tx: peer_tx.clone(),
                dht_handle: dht_handle.clone(),
            };
            worker_set.spawn(async move {
                let _ = worker.start_outbound().await;
                (ip, port)
            });
        }

        tokio::select! {
            _ = collector.completed_notify().notified() => {
                break collector.take_verified().await;
            }
            _ = tokio::time::sleep_until(deadline) => {
                break collector.take_verified().await;
            }
            Some(batch) = peer_rx.recv() => {
                for p in batch {
                    let ip = Peer::normalize_ip(p.ip_addr);
                    if p.port != 0 && Peer::is_valid_peer_ip(ip) && seen_peers.insert((ip, p.port)) {
                        peer_pool.push_back(Peer { ip_addr: ip, port: p.port });
                    }
                }
            }
            Some(joined) = worker_set.join_next(), if !worker_set.is_empty() => {
                if let Ok((ip, port)) = joined {
                    connected_peers.remove(&(ip, port));
                }
                if let Some(raw) = collector.take_verified().await {
                    break Some(raw);
                }
            }
        }
    };

    worker_set.abort_all();
    bg_tasks.abort_all();

    let raw_info = verified_info.ok_or_else(|| {
        "Timed out fetching metadata from peers. You can still click 'Add Magnet' to add it and let it fetch in the background.".to_string()
    })?;

    let (torrent_bytes, torrent_info) =
        hydroxy_utils::torrent_info::TorrentInfo::synthesize_torrent_bytes(
            &raw_info,
            &magnet.trackers,
            &magnet.webseeds,
        )
        .map_err(|e| format!("Failed to synthesize torrent metadata: {e}"))?;

    Ok((torrent_info.info.name, torrent_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bep0009_wire_codec_request_data_reject_and_handshake() {
        let hs = pex::build_extended_handshake_with_metadata(Some(42_500));
        let (ext_id, meta_size) = parse_remote_ut_metadata(&hs);
        assert_eq!(ext_id, Some(UT_METADATA_EXT_ID));
        assert_eq!(meta_size, Some(42_500));

        let req = encode_metadata_request(3);
        assert_eq!(
            decode_ut_metadata_message(&req),
            Some(UtMetadataMessage::Request { piece: 3 })
        );

        let rej = encode_metadata_reject(7);
        assert_eq!(
            decode_ut_metadata_message(&rej),
            Some(UtMetadataMessage::Reject { piece: 7 })
        );

        let raw_chunk = b"d4:name10:ubuntu.iso12:piece lengthi16384ee";
        let data_pkt = encode_metadata_data(0, raw_chunk.len(), raw_chunk);
        assert_eq!(
            decode_ut_metadata_message(&data_pkt),
            Some(UtMetadataMessage::Data {
                piece: 0,
                total_size: raw_chunk.len(),
                data: raw_chunk.to_vec(),
            })
        );
    }

    #[tokio::test]
    async fn test_bep0009_collector_multi_piece_sha1_verification_and_poison_resistance() {
        // Build a synthetic >16 KiB info dictionary spanning 3 metadata pieces (~35 KB)
        let mut fake_info = vec![b'x'; METADATA_PIECE_SIZE * 2 + 2048];
        fake_info[0] = b'd';
        *fake_info.last_mut().unwrap() = b'e';
        let expected_hash: [u8; 20] = Sha1::digest(&fake_info).into();

        let collector = MetadataCollector::new(expected_hash);

        // Rogue peer sends poisoned 1-piece candidate of wrong size -> HashMismatch, does NOT block real size
        let bad_res = collector.on_data(0, 100, &[0xFF; 100]).await;
        assert_eq!(bad_res, MetadataDataOutcome::HashMismatch);

        // Honest peers allocate 3 pieces for real size
        let reqs = collector.allocate_requests(fake_info.len(), 8).await;
        assert_eq!(reqs, vec![0, 1, 2]);

        let s0 = slice_metadata_piece(&fake_info, 0).unwrap();
        let s1 = slice_metadata_piece(&fake_info, 1).unwrap();
        let s2 = slice_metadata_piece(&fake_info, 2).unwrap();

        assert!(matches!(
            collector.on_data(0, fake_info.len(), s0).await,
            MetadataDataOutcome::Accepted { .. }
        ));
        assert!(matches!(
            collector.on_data(2, fake_info.len(), s2).await,
            MetadataDataOutcome::Accepted { .. }
        ));
        assert_eq!(
            collector.on_data(1, fake_info.len(), s1).await,
            MetadataDataOutcome::Verified(fake_info.clone())
        );
        assert_eq!(collector.take_verified().await, Some(fake_info));
    }
}
