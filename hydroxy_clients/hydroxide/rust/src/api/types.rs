// FFI Data Transfer Structs exposed to Flutter via flutter_rust_bridge.

#[derive(Debug, Clone)]
pub struct FrbTorrentItem {
    pub info_hash: String,
    pub name: String,
    pub storage: String,
    pub category: String,
    pub size: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    pub progress: f64,
    pub status: String,
    pub download_speed: f64,
    pub upload_speed: f64,
    pub peers: usize,
    pub total_pieces: usize,
    pub completed_pieces: usize,
    pub sequential: bool,
    pub super_seeding: bool,
    pub max_download_speed_kbps: u64,
    pub max_upload_speed_kbps: u64,
    pub max_peers: usize,
}

#[derive(Debug, Clone)]
pub struct FrbStorageTarget {
    pub name: String,
    pub watch_directory: String,
    pub download_directory: String,
    pub temp_directory: Option<String>,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FrbPeerStats {
    pub ip_addr: String,
    pub port: u16,
    pub client_id: String,
    pub country_code: Option<String>,
    pub state: String,
    pub progress: f64,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub download_speed: f64,
    pub upload_speed: f64,
    pub pieces_received: u64,
    pub connected_duration_secs: u64,
}

#[derive(Debug, Clone)]
pub struct FrbTrackerStats {
    pub tier: usize,
    pub url: String,
    pub status: String,
    pub peers: usize,
    pub interval: u64,
    pub next_announce: u64,
}

#[derive(Debug, Clone)]
pub struct FrbTorrentFileItem {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub progress: f64,
    pub priority: String,
}

#[derive(Debug, Clone)]
pub struct FrbTorrentDetail {
    pub info_hash: String,
    pub name: String,
    pub category: String,
    pub size: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    pub progress: f64,
    pub status: String,
    pub download_speed: f64,
    pub upload_speed: f64,
    pub peers: usize,
    pub total_pieces: usize,
    pub completed_pieces: usize,
    pub sequential: bool,
    pub super_seeding: bool,
    pub max_download_speed_kbps: u64,
    pub max_upload_speed_kbps: u64,
    pub max_peers: usize,
    pub pieces: String,
    pub peer_list: Vec<FrbPeerStats>,
    pub trackers: Vec<FrbTrackerStats>,
    pub files: Vec<FrbTorrentFileItem>,
}

#[derive(Debug, Clone)]
pub struct FrbSystemStats {
    pub system_total_bytes: u64,
    pub system_used_bytes: u64,
    pub process_rss_bytes: u64,
    pub dht_enabled: bool,
    pub dht_port: u16,
    pub dht_nodes: usize,
    pub dht_good_nodes: usize,
}

#[derive(Debug, Clone)]
pub struct FrbSafDirEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct FrbSafRequest {
    pub request_id: u64,
    /// One of: "open", "exists", "mkdirs", "list_dir", "delete"
    pub op: String,
    pub relative_path: String,
    pub write: bool,
    pub create: bool,
    pub truncate: bool,
}
