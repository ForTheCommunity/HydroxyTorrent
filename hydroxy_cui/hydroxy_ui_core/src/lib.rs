pub mod backend;
pub mod countries;
pub mod filter;
pub mod format;
pub mod http_client;
pub mod logs;
pub mod models;
pub mod theme;
pub mod torrent_parser;
pub mod updates;

pub use backend::{BackendCapabilities, BackendMeta, BoxFuture, HydroxyBackend};
pub use filter::{
    CategoryNode, ColumnKey, SortState, StatusCounts, TorrentFilter, build_category_tree,
    count_statuses, filter_torrents, sort_torrents, validate_search_regex,
};
pub use format::{
    format_bytes, format_duration, format_peer_limit, format_speed, format_speed_limit,
};
pub use http_client::{HttpDaemonBackend, HttpDaemonClient, SessionStorage};
pub use logs::{LogCategory, LogLevel, LogLine};
pub use models::{
    BackendConnectionState, IncomingTorrentLink, PeerStats, PickedTorrentFile, SavedAccount,
    SavedAccountsStore, ServerPingResult, ServerPingStatus, StorageTarget, SystemStats,
    TorrentDetail, TorrentFileItem, TorrentItem, TorrentLimits, TrackerStats,
};
pub use theme::{HydroxyTheme, Rgba, ThemeId};
pub use torrent_parser::{
    FileTreeNode, ParsedTorrentFileEntry, ParsedTorrentPreview, SelectionState,
    build_file_tree_from_items, build_file_tree_from_preview, parse_torrent_preview,
};
pub use updates::{UpdateCheckResult, UpdateSource, check_for_updates, current_app_version};

/// Returns the current UNIX timestamp in seconds (works on both native and wasm32).
pub fn now_unix_secs() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Date::now() / 1000.0) as u64
    }
}
