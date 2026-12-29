use serde::{Deserialize, Serialize};

use crate::countries::country_name_for_code;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendConnectionState {
    #[default]
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedTorrentFile {
    pub file_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingTorrentLink {
    Magnet(String),
    File(PickedTorrentFile),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TorrentLimits {
    pub max_download_speed_kbps: u64,
    pub max_upload_speed_kbps: u64,
    pub max_peers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TorrentItem {
    #[serde(default)]
    pub info_hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_storage_name")]
    pub storage: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub uploaded: u64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub download_speed: f64,
    #[serde(default)]
    pub upload_speed: f64,
    #[serde(default)]
    pub peers: usize,
    #[serde(default)]
    pub total_pieces: usize,
    #[serde(default)]
    pub completed_pieces: usize,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub max_download_speed_kbps: u64,
    #[serde(default)]
    pub max_upload_speed_kbps: u64,
    #[serde(default)]
    pub max_peers: usize,
}

fn default_storage_name() -> String {
    "default".to_string()
}

fn default_status() -> String {
    "Unknown".to_string()
}

impl TorrentItem {
    pub fn progress_clamped(&self) -> f64 {
        self.progress.clamp(0.0, 1.0)
    }

    pub fn progress_percentage(&self) -> String {
        format!("{:.1}%", self.progress_clamped() * 100.0)
    }

    pub fn effective_downloaded(&self) -> u64 {
        if self.size > 0 && (self.downloaded > self.size || self.progress_clamped() >= 1.0) {
            self.size
        } else {
            self.downloaded
        }
    }

    pub fn remaining_bytes(&self) -> u64 {
        self.size.saturating_sub(self.effective_downloaded())
    }

    pub fn ratio(&self) -> f64 {
        let down = self.effective_downloaded();
        if down > 0 {
            self.uploaded as f64 / down as f64
        } else if self.uploaded > 0 {
            999.0
        } else {
            0.0
        }
    }

    pub fn ratio_string(&self) -> String {
        let r = self.ratio();
        if r >= 999.0 {
            "∞".to_string()
        } else {
            format!("{r:.2}")
        }
    }

    pub fn eta_seconds(&self) -> u64 {
        let speed = self.download_speed.round() as u64;
        if speed == 0 {
            return 999_999_999;
        }
        let rem = self.remaining_bytes();
        if rem == 0 { 0 } else { rem.div_ceil(speed) }
    }

    pub fn eta_string(&self) -> String {
        if self.progress_clamped() >= 1.0
            || (self.size > 0 && self.effective_downloaded() >= self.size)
        {
            return "Done".to_string();
        }
        if self.download_speed.round() as u64 == 0 {
            return "∞".to_string();
        }
        let secs = self.eta_seconds();
        if secs > 86_400 {
            let days = secs / 86_400;
            let hours = (secs % 86_400) / 3_600;
            format!("{days}d {hours}h")
        } else if secs > 3_600 {
            let hours = secs / 3_600;
            let mins = (secs % 3_600) / 60;
            format!("{hours}h {mins}m")
        } else if secs > 60 {
            let mins = secs / 60;
            let rem = secs % 60;
            format!("{mins}m {rem}s")
        } else {
            format!("{secs}s")
        }
    }

    pub fn is_paused(&self) -> bool {
        let s = self.status.to_ascii_lowercase();
        s == "paused" || s == "stopped"
    }

    pub fn storage_key(&self) -> &str {
        if self.storage.trim().is_empty() {
            "default"
        } else {
            self.storage.as_str()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageTarget {
    #[serde(default = "default_storage_name")]
    pub name: String,
    #[serde(default)]
    pub watch_directory: String,
    #[serde(default)]
    pub download_directory: String,
    #[serde(default)]
    pub temp_directory: Option<String>,
    #[serde(default = "default_max_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub categories: Vec<String>,
}

fn default_max_depth() -> usize {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeerStats {
    #[serde(default)]
    pub ip_addr: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub downloaded_bytes: u64,
    #[serde(default)]
    pub uploaded_bytes: u64,
    #[serde(default)]
    pub download_speed: f64,
    #[serde(default)]
    pub upload_speed: f64,
    #[serde(default)]
    pub pieces_received: u64,
    #[serde(default)]
    pub connected_duration_secs: u64,
}

impl PeerStats {
    pub fn endpoint(&self) -> String {
        if self.ip_addr.contains(':') {
            format!("[{}]:{}", self.ip_addr, self.port)
        } else {
            format!("{}:{}", self.ip_addr, self.port)
        }
    }

    pub fn country_flag(&self) -> Option<String> {
        let code = self.country_code.as_deref()?.trim();
        if code.len() != 2 {
            return None;
        }
        let bytes = code.as_bytes();
        let a = bytes[0].to_ascii_uppercase();
        let b = bytes[1].to_ascii_uppercase();
        if !a.is_ascii_uppercase() || !b.is_ascii_uppercase() {
            return None;
        }
        let c1 = char::from_u32(0x1F1E6 + (a - b'A') as u32)?;
        let c2 = char::from_u32(0x1F1E6 + (b - b'A') as u32)?;
        Some(format!("{c1}{c2}"))
    }

    pub fn country_name(&self) -> Option<&'static str> {
        country_name_for_code(self.country_code.as_deref())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackerStats {
    #[serde(default = "default_tier")]
    pub tier: usize,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub peers: usize,
    #[serde(default)]
    pub interval: u64,
    #[serde(default)]
    pub next_announce: u64,
}

fn default_tier() -> usize {
    1
}

impl TrackerStats {
    pub fn is_discovery(&self) -> bool {
        self.url == "[DHT]" || self.url == "[LSD]" || self.url == "[LPD]"
    }

    pub fn reannounce_in_string(&self, now_unix_secs: u64) -> String {
        if self.next_announce == 0 {
            return "—".to_string();
        }
        if self.next_announce <= now_unix_secs {
            return "Now".to_string();
        }
        let diff = self.next_announce - now_unix_secs;
        if diff < 60 {
            format!("{diff}s")
        } else if diff < 3_600 {
            format!("{}m {}s", diff / 60, diff % 60)
        } else {
            format!("{}h {}m", diff / 3_600, (diff % 3_600) / 60)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TorrentFileItem {
    #[serde(default)]
    pub id: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default = "default_priority")]
    pub priority: String,
}

fn default_priority() -> String {
    "Normal".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TorrentDetail {
    #[serde(default)]
    pub info_hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_storage_name")]
    pub storage: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub uploaded: u64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub download_speed: f64,
    #[serde(default)]
    pub upload_speed: f64,
    #[serde(default)]
    pub peers: usize,
    #[serde(default)]
    pub total_pieces: usize,
    #[serde(default)]
    pub completed_pieces: usize,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub max_download_speed_kbps: u64,
    #[serde(default)]
    pub max_upload_speed_kbps: u64,
    #[serde(default)]
    pub max_peers: usize,
    #[serde(default)]
    pub pieces: String,
    #[serde(default)]
    pub peer_list: Vec<PeerStats>,
    #[serde(default)]
    pub trackers: Vec<TrackerStats>,
    #[serde(default)]
    pub files: Vec<TorrentFileItem>,
}

impl TorrentDetail {
    pub fn decoded_bitfield(&self) -> Option<Vec<u8>> {
        if self.pieces.trim().is_empty() {
            return None;
        }
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(self.pieces.trim())
            .ok()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SystemStats {
    #[serde(default)]
    pub system_total_bytes: u64,
    #[serde(default)]
    pub system_used_bytes: u64,
    #[serde(default)]
    pub process_rss_bytes: u64,
    #[serde(default)]
    pub dht_enabled: bool,
    #[serde(default)]
    pub dht_port: u16,
    #[serde(default)]
    pub dht_nodes: usize,
    #[serde(default)]
    pub dht_good_nodes: usize,
}

impl SystemStats {
    pub fn system_memory_usage_percent(&self) -> f64 {
        if self.system_total_bytes == 0 {
            0.0
        } else {
            (self.system_used_bytes as f64 / self.system_total_bytes as f64).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerPingStatus {
    Authenticated,
    Unauthenticated,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerPingResult {
    pub status: ServerPingStatus,
    pub username: Option<String>,
    pub error: Option<String>,
}

impl ServerPingResult {
    pub fn is_online(&self) -> bool {
        self.status != ServerPingStatus::Unreachable
    }

    pub fn is_authenticated(&self) -> bool {
        self.status == ServerPingStatus::Authenticated
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedAccount {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub server_host_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_token: String,
}

impl SavedAccount {
    pub fn has_token(&self) -> bool {
        !self.auth_token.is_empty()
    }

    pub fn normalize_host(raw: &str) -> String {
        let mut s = raw.trim().to_string();
        if !s.starts_with("http://") && !s.starts_with("https://") {
            s = format!("http://{s}");
        }
        while s.ends_with('/') {
            s.pop();
        }
        s
    }

    pub fn build_id(server_host_url: &str, username: &str) -> String {
        format!(
            "{}|{}",
            Self::normalize_host(server_host_url).to_ascii_lowercase(),
            username.trim().to_ascii_lowercase()
        )
    }

    pub fn display_label(&self) -> String {
        let trimmed = self.label.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        self.server_host_url
            .strip_prefix("http://")
            .or_else(|| self.server_host_url.strip_prefix("https://"))
            .unwrap_or(&self.server_host_url)
            .to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SavedAccountsStore {
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<SavedAccount>,
}

impl SavedAccountsStore {
    pub fn active_account(&self) -> Option<&SavedAccount> {
        let id = self.active_account_id.as_deref()?;
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn upsert(&mut self, account: SavedAccount, make_active: bool) {
        let id = account.id.clone();
        if let Some(existing) = self.accounts.iter_mut().find(|a| a.id == id) {
            *existing = account;
        } else {
            self.accounts.push(account);
        }
        if make_active {
            self.active_account_id = Some(id);
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.accounts.retain(|a| a.id != id);
        if self.active_account_id.as_deref() == Some(id) {
            self.active_account_id = None;
        }
    }

    pub fn clear_token(&mut self, id: &str, clear_active: bool) {
        if let Some(acc) = self.accounts.iter_mut().find(|a| a.id == id) {
            acc.auth_token.clear();
        }
        if clear_active && self.active_account_id.as_deref() == Some(id) {
            self.active_account_id = None;
        }
    }
}
