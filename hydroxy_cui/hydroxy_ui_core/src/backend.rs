use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use crate::models::{
    BackendConnectionState, StorageTarget, SystemStats, TorrentDetail, TorrentItem, TorrentLimits,
};

#[cfg(not(target_arch = "wasm32"))]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[cfg(target_arch = "wasm32")]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

#[derive(Debug, Clone)]
pub struct BackendMeta {
    pub app_title: String,
    pub app_subtitle: String,
    pub app_version: String,
    pub process_memory_label: String,
    pub shutdown_label: String,
    pub shutdown_dialog_title: String,
    pub shutdown_dialog_message: String,
    pub use_remote_logo: bool,
    pub flatpak_id: Option<String>,
}

impl Default for BackendMeta {
    fn default() -> Self {
        Self {
            app_title: "HydroxyTorrent".to_string(),
            app_subtitle: "BitTorrent Client".to_string(),
            app_version: crate::updates::current_app_version().to_string(),
            process_memory_label: "App".to_string(),
            shutdown_label: "Shutdown".to_string(),
            shutdown_dialog_title: "Shutdown Daemon".to_string(),
            shutdown_dialog_message: "Are you sure you want to shut down the HydroxyTorrent daemon?\n\nAll active torrent downloads, seeding, and connections will be terminated.".to_string(),
            use_remote_logo: false,
            flatpak_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BackendCapabilities {
    pub supports_logout: bool,
    pub supports_switch_account: bool,
    pub supports_add_torrent: bool,
    pub supports_magnet: bool,
    pub supports_category_management: bool,
}

/// Abstract backend interface decoupling Hydroxy UI screens and components from
/// the underlying transport (direct embedded Rust engine for `hydroxide_rune`,
/// HTTP REST for `hydroxy_rc_rune` native & WebAssembly).
pub trait HydroxyBackend: Send + Sync {
    fn meta(&self) -> BackendMeta;
    fn capabilities(&self) -> BackendCapabilities;
    fn is_ready(&self) -> bool;
    fn connection_state(&self) -> BackendConnectionState;

    // Queries
    fn get_torrents(&self) -> BoxFuture<'_, Result<Vec<TorrentItem>, String>>;
    fn get_storages(&self) -> BoxFuture<'_, Result<Vec<StorageTarget>, String>>;
    fn get_torrent_detail(&self, info_hash: String)
    -> BoxFuture<'_, Result<TorrentDetail, String>>;
    fn get_system_stats(&self) -> BoxFuture<'_, Result<SystemStats, String>>;
    fn get_major_logs(&self) -> BoxFuture<'_, Result<String, String>>;
    fn get_minor_logs(&self, sub_id: String) -> BoxFuture<'_, Result<Vec<String>, String>>;
    fn unsubscribe_minor_logs(&self, sub_id: String) -> BoxFuture<'_, ()>;

    // Torrent Actions
    fn pause_torrent(&self, info_hash: String) -> BoxFuture<'_, bool>;
    fn resume_torrent(&self, info_hash: String) -> BoxFuture<'_, bool>;
    fn recheck_torrent(&self, info_hash: String) -> BoxFuture<'_, bool>;
    fn reannounce_torrent(&self, info_hash: String) -> BoxFuture<'_, bool>;
    fn set_sequential(&self, info_hash: String, sequential: bool) -> BoxFuture<'_, bool>;
    fn set_torrent_limits(&self, info_hash: String, limits: TorrentLimits) -> BoxFuture<'_, bool>;
    fn set_file_priorities(
        &self,
        info_hash: String,
        priorities: HashMap<usize, u8>,
    ) -> BoxFuture<'_, bool>;
    fn remove_torrent(&self, info_hash: String, delete_files: bool) -> BoxFuture<'_, bool>;

    fn add_torrent_bytes(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        storage: String,
        category: String,
        sequential: bool,
        file_priorities: Option<Vec<u8>>,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn fetch_magnet_metadata(
        &self,
        magnet_uri: String,
        timeout_secs: u32,
    ) -> BoxFuture<'_, Result<Vec<u8>, String>>;

    fn add_magnet(
        &self,
        magnet_uri: String,
        storage: String,
        category: String,
        sequential: bool,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn create_category(
        &self,
        storage: String,
        category: String,
    ) -> BoxFuture<'_, Result<(), String>>;

    fn delete_category(
        &self,
        storage: String,
        category: String,
        remove_torrents: bool,
        delete_files: bool,
    ) -> BoxFuture<'_, Result<(), String>>;

    // Lifecycle / Session Actions
    fn switch_account(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn logout(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn shutdown(&self) -> BoxFuture<'_, bool>;
}
