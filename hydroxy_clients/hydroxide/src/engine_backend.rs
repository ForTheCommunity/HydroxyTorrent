use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use hydroxy_config::HydroxyConfig;
use hydroxy_engine::{
    HydroxyEngine,
    control::{TorrentCommand, TorrentControlRegistry},
    remote::api::{
        read_log_tail, remove_dottorrent_from_dir, remove_downloaded_content, remove_state_file,
    },
    stats::stats_registry::StatsRegistry,
};
use hydroxy_storage_io::android_saf;
use hydroxy_ui_core::{
    BackendCapabilities, BackendConnectionState, BackendMeta, BoxFuture, HydroxyBackend, PeerStats,
    StorageTarget, SystemStats, TorrentDetail, TorrentFileItem, TorrentItem, TorrentLimits,
    TrackerStats,
};
use tracing::{info, warn};

use crate::logging::{RotatingLogWriter, SplitLogMakeWriter};

/// Direct embedded BitTorrent engine backend for `hydroxide`.
/// Calls `hydroxy_engine`, `hydroxy_state`, `hydroxy_config`, and `hydroxy_storage_io`
/// directly in Rust with zero FFI / flutter_rust_bridge overhead.
pub struct DirectEngineBackend {
    stats: Arc<StatsRegistry>,
    controls: Arc<TorrentControlRegistry>,
    runtime: Arc<tokio::runtime::Runtime>,
    running: AtomicBool,
}

impl DirectEngineBackend {
    pub fn start(
        fallback_root_dir: Option<PathBuf>,
        default_download_dir: Option<PathBuf>,
        external_root_dir: Option<PathBuf>,
    ) -> Result<Arc<Self>, String> {
        let mut config = HydroxyConfig::init_standalone(
            fallback_root_dir.clone(),
            default_download_dir,
        )
        .map_err(|e| e.to_string())?;

        if cfg!(target_os = "android")
            && let Some(ref internal_root) = fallback_root_dir
        {
            config
                .sync_android_storage_targets(internal_root, external_root_dir.as_deref())
                .map_err(|e| e.to_string())?;
        }

        let major_file = HydroxyConfig::log_file_path()
            .ok()
            .and_then(|p| RotatingLogWriter::open(&p).ok());
        let split_writer = SplitLogMakeWriter { major_file };
        let _ = tracing_subscriber::fmt()
            .with_writer(split_writer)
            .with_target(false)
            .with_ansi(false)
            .try_init();

        info!(target: "major", "Hydroxide (Rune UI) Standalone Client Initialized...");
        if let Ok(cfg_path) = HydroxyConfig::config_file_path() {
            info!(target: "major", "Config File: {}", cfg_path.display());
        }
        info!(
            target: "major",
            "Peer Listen Port: {}",
            config.network_config.listen_port
        );

        for storage in &config.storage_config {
            ensure_dir_any(&storage.watch_directory);
            ensure_dir_any(&storage.download_directory);
            if let Some(ref temp_dir) = storage.temp_directory
                && !temp_dir.trim().is_empty()
            {
                ensure_dir_any(temp_dir);
            }
        }

        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .max_blocking_threads(24)
                .thread_keep_alive(Duration::from_secs(10))
                .enable_all()
                .build()
                .map_err(|e| format!("Failed to initialize Tokio runtime: {e}"))?,
        );

        let stats = Arc::new(StatsRegistry::new());
        let controls = Arc::new(TorrentControlRegistry::new());

        let engine_stats = Arc::clone(&stats);
        let engine_controls = Arc::clone(&controls);
        runtime.spawn(async move {
            if let Err(e) = HydroxyEngine::start(engine_stats, engine_controls).await {
                warn!(target: "major", "Engine error -> {}", e);
            }
        });

        Ok(Arc::new(Self {
            stats,
            controls,
            runtime,
            running: AtomicBool::new(true),
        }))
    }

    pub fn shutdown_sync(&self) -> bool {
        if !self.running.swap(false, Ordering::AcqRel) {
            return true;
        }
        let controls = Arc::clone(&self.controls);
        self.runtime.block_on(async move {
            let pending = controls.shutdown_and_wait(Duration::from_secs(10)).await;
            if pending == 0 {
                info!(target: "major", "All torrent tasks safely saved and closed.");
            } else {
                warn!(
                    target: "major",
                    "Shutdown timed out with {} torrent tasks still pending.",
                    pending
                );
            }
            true
        })
    }
}

fn ensure_dir_any(path: &str) {
    if android_saf::is_saf_path(path) {
        let _ = android_saf::saf_mkdirs(path);
    } else {
        let _ = std::fs::create_dir_all(path);
    }
}

impl HydroxyBackend for DirectEngineBackend {
    fn meta(&self) -> BackendMeta {
        BackendMeta {
            app_title: "Hydroxide".to_string(),
            app_subtitle: "Standalone Client".to_string(),
            app_version: hydroxy_ui_core::current_app_version().to_string(),
            process_memory_label: "App".to_string(),
            shutdown_label: "Quit".to_string(),
            shutdown_dialog_title: "Quit Hydroxide".to_string(),
            shutdown_dialog_message: "Are you sure you want to quit Hydroxide?\n\nAll active torrent transfers will save their progress and close cleanly.".to_string(),
            use_remote_logo: false,
            flatpak_id: Some("io.gitlab.ForTheCommunity.hydroxy_torrent".to_string()),
        }
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            supports_logout: false,
            supports_switch_account: false,
            supports_add_torrent: true,
            supports_magnet: true,
            supports_category_management: true,
        }
    }

    fn is_ready(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn connection_state(&self) -> BackendConnectionState {
        if self.is_ready() {
            BackendConnectionState::Connected
        } else {
            BackendConnectionState::Disconnected
        }
    }

    fn get_torrents(&self) -> BoxFuture<'_, Result<Vec<TorrentItem>, String>> {
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            let items = stats
                .snapshot_all()
                .into_iter()
                .map(|snap| {
                    let is_complete =
                        snap.total_pieces > 0 && snap.completed_pieces >= snap.total_pieces;
                    let progress = if snap.custom_status.as_deref() == Some("checking") {
                        snap.checking_progress.unwrap_or(0.0).clamp(0.0, 1.0)
                    } else if snap.total_pieces > 0 {
                        (snap.completed_pieces as f64 / snap.total_pieces as f64).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let status = if let Some(ref s) = snap.custom_status {
                        s.clone()
                    } else if is_complete {
                        "seeding".to_string()
                    } else {
                        "downloading".to_string()
                    };
                    let downloaded = if is_complete {
                        snap.total_bytes
                    } else {
                        snap.downloaded_bytes.min(snap.total_bytes)
                    };

                    TorrentItem {
                        info_hash: snap.info_hash,
                        name: snap.name,
                        storage: snap.storage,
                        category: snap.category,
                        size: snap.total_bytes,
                        downloaded,
                        uploaded: snap.uploaded_bytes,
                        progress,
                        status,
                        download_speed: snap.download_speed,
                        upload_speed: snap.upload_speed,
                        peers: snap.active_peers,
                        total_pieces: snap.total_pieces,
                        completed_pieces: snap.completed_pieces,
                        sequential: snap.sequential,
                        max_download_speed_kbps: snap.max_download_speed_kbps,
                        max_upload_speed_kbps: snap.max_upload_speed_kbps,
                        max_peers: snap.max_peers,
                    }
                })
                .collect();
            Ok(items)
        })
    }

    fn get_storages(&self) -> BoxFuture<'_, Result<Vec<StorageTarget>, String>> {
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            let Ok(config) = HydroxyConfig::init() else {
                return Ok(Vec::new());
            };
            let active_snapshots = stats.snapshot_all();
            let mut result = Vec::new();
            for storage in &config.storage_config {
                let mut categories = hydroxy_storage_io::TorrentDirData::scan_categories(
                    &storage.watch_directory,
                    storage.watch_directory_max_depth.max(1),
                )
                .await
                .unwrap_or_default();

                for snap in &active_snapshots {
                    if snap.storage == storage.name {
                        let cat = snap.category.trim();
                        if !cat.is_empty() && !categories.iter().any(|c| c == cat) {
                            categories.push(cat.to_string());
                        }
                    }
                }
                categories.sort();
                categories.dedup();
                result.push(StorageTarget {
                    name: storage.name.clone(),
                    watch_directory: storage.watch_directory.clone(),
                    download_directory: storage.download_directory.clone(),
                    temp_directory: storage.temp_directory.clone(),
                    max_depth: storage.watch_directory_max_depth.max(1),
                    categories,
                });
            }
            Ok(result)
        })
    }

    fn get_torrent_detail(&self, info_hash: String) -> BoxFuture<'_, Result<TorrentDetail, String>> {
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            let snap = stats
                .snapshot_torrent(&info_hash)
                .ok_or_else(|| "Torrent not found".to_string())?;

            let peer_list = stats
                .snapshot_peers(&info_hash)
                .into_iter()
                .map(|p| PeerStats {
                    ip_addr: p.ip_addr.to_string(),
                    port: p.port,
                    client_id: p.client_id,
                    country_code: p.country_code,
                    state: format!("{:?}", p.state),
                    progress: p.progress,
                    downloaded_bytes: p.downloaded_bytes,
                    uploaded_bytes: p.uploaded_bytes,
                    download_speed: p.download_speed,
                    upload_speed: p.upload_speed,
                    pieces_received: p.pieces_received as u64,
                    connected_duration_secs: p.connected_duration_secs,
                })
                .collect();

            let trackers = stats
                .snapshot_trackers(&info_hash)
                .into_iter()
                .map(|t| TrackerStats {
                    tier: t.tier,
                    url: t.url,
                    status: t.status,
                    peers: t.peers,
                    interval: t.interval,
                    next_announce: t.next_announce,
                })
                .collect();

            let files = stats
                .snapshot_files(&info_hash)
                .into_iter()
                .map(|f| TorrentFileItem {
                    id: f.id,
                    name: f.name,
                    path: f.path,
                    size: f.size,
                    progress: f.progress,
                    priority: f.priority,
                })
                .collect();

            let bitfield = stats.snapshot_bitfield(&info_hash);
            let pieces = base64::engine::general_purpose::STANDARD.encode(&bitfield);
            let is_complete = snap.total_pieces > 0 && snap.completed_pieces >= snap.total_pieces;
            let progress = if snap.custom_status.as_deref() == Some("checking") {
                snap.checking_progress.unwrap_or(0.0).clamp(0.0, 1.0)
            } else if snap.total_pieces > 0 {
                (snap.completed_pieces as f64 / snap.total_pieces as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let status = if let Some(ref s) = snap.custom_status {
                s.clone()
            } else if is_complete {
                "seeding".to_string()
            } else {
                "downloading".to_string()
            };
            let downloaded = if is_complete {
                snap.total_bytes
            } else {
                snap.downloaded_bytes.min(snap.total_bytes)
            };

            Ok(TorrentDetail {
                info_hash: snap.info_hash,
                name: snap.name,
                storage: snap.storage,
                category: snap.category,
                size: snap.total_bytes,
                downloaded,
                uploaded: snap.uploaded_bytes,
                progress,
                status,
                download_speed: snap.download_speed,
                upload_speed: snap.upload_speed,
                peers: snap.active_peers,
                total_pieces: snap.total_pieces,
                completed_pieces: snap.completed_pieces,
                sequential: snap.sequential,
                max_download_speed_kbps: snap.max_download_speed_kbps,
                max_upload_speed_kbps: snap.max_upload_speed_kbps,
                max_peers: snap.max_peers,
                pieces,
                peer_list,
                trackers,
                files,
            })
        })
    }

    fn get_system_stats(&self) -> BoxFuture<'_, Result<SystemStats, String>> {
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            let mut total_bytes = 0u64;
            let mut available_bytes = 0u64;
            let mut process_rss_bytes = 0u64;

            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
                    for line in meminfo.lines() {
                        if let Some(rest) = line.strip_prefix("MemTotal:") {
                            if let Some(v) = rest.trim().split_whitespace().next()
                                && let Ok(kb) = v.parse::<u64>()
                            {
                                total_bytes = kb * 1024;
                            }
                        } else if let Some(rest) = line.strip_prefix("MemAvailable:")
                            && let Some(v) = rest.trim().split_whitespace().next()
                            && let Ok(kb) = v.parse::<u64>()
                        {
                            available_bytes = kb * 1024;
                        }
                    }
                }
                if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
                    for line in status.lines() {
                        if let Some(rest) = line.strip_prefix("VmRSS:") {
                            if let Some(v) = rest.trim().split_whitespace().next()
                                && let Ok(kb) = v.parse::<u64>()
                            {
                                process_rss_bytes = kb * 1024;
                            }
                            break;
                        }
                    }
                }
            }

            let used_bytes = total_bytes.saturating_sub(available_bytes);
            let (dht_enabled, dht_port, dht_nodes, dht_good_nodes) = stats.snapshot_dht();
            Ok(SystemStats {
                system_total_bytes: total_bytes,
                system_used_bytes: used_bytes,
                process_rss_bytes,
                dht_enabled,
                dht_port,
                dht_nodes,
                dht_good_nodes,
            })
        })
    }

    fn get_major_logs(&self) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let Ok(log_path) = HydroxyConfig::log_file_path() else {
                return Ok("Unable to resolve log file path.".to_string());
            };
            if android_saf::is_saf_path_ref(&log_path) {
                let p = log_path.to_string_lossy().to_string();
                if !android_saf::saf_exists(&p) {
                    return Ok("No logs recorded yet.".to_string());
                }
                return match android_saf::saf_read_to_string(&p) {
                    Ok(content) => {
                        let lines: Vec<&str> = content.lines().collect();
                        let start = lines.len().saturating_sub(500);
                        Ok(lines[start..].join("\n"))
                    }
                    Err(e) => Ok(format!("Error reading log file: {e}")),
                };
            }
            if !log_path.exists() {
                return Ok("No logs recorded yet.".to_string());
            }
            Ok(read_log_tail(&log_path, 128 * 1024, 500)
                .await
                .unwrap_or_else(|e| format!("Error reading log file: {e}")))
        })
    }

    fn get_minor_logs(&self, sub_id: String) -> BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(async move { Ok(hydroxy_engine::log_broadcast::poll_minor_logs(&sub_id)) })
    }

    fn unsubscribe_minor_logs(&self, sub_id: String) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            hydroxy_engine::log_broadcast::unsubscribe_minor_logs(&sub_id);
        })
    }

    fn pause_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            if controls.send_command(&info_hash, TorrentCommand::Pause).await {
                stats.set_status(&info_hash, Some("paused".to_string()));
                true
            } else {
                false
            }
        })
    }

    fn resume_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            if controls.send_command(&info_hash, TorrentCommand::Resume).await {
                stats.set_status(&info_hash, None);
                true
            } else {
                false
            }
        })
    }

    fn recheck_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        Box::pin(async move { controls.send_command(&info_hash, TorrentCommand::Recheck).await })
    }

    fn reannounce_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        Box::pin(async move {
            controls
                .send_command(&info_hash, TorrentCommand::Reannounce)
                .await
        })
    }

    fn set_sequential(&self, info_hash: String, sequential: bool) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            if controls
                .send_command(&info_hash, TorrentCommand::SetSequential(sequential))
                .await
            {
                stats.set_sequential(&info_hash, sequential);
                true
            } else {
                false
            }
        })
    }

    fn set_torrent_limits(&self, info_hash: String, limits: TorrentLimits) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            if controls
                .send_command(
                    &info_hash,
                    TorrentCommand::SetLimits {
                        max_download_speed_kbps: limits.max_download_speed_kbps,
                        max_upload_speed_kbps: limits.max_upload_speed_kbps,
                        max_peers: limits.max_peers,
                    },
                )
                .await
            {
                stats.set_limits(
                    &info_hash,
                    limits.max_download_speed_kbps,
                    limits.max_upload_speed_kbps,
                    limits.max_peers,
                );
                true
            } else {
                false
            }
        })
    }

    fn set_file_priorities(
        &self,
        info_hash: String,
        priorities: HashMap<usize, u8>,
    ) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let updates: Vec<(usize, u8)> = priorities
            .into_iter()
            .map(|(id, p)| (id, p.min(3)))
            .collect();
        Box::pin(async move {
            if updates.is_empty() {
                return false;
            }
            controls
                .send_command(&info_hash, TorrentCommand::SetFilePriorities(updates))
                .await
        })
    }

    fn remove_torrent(&self, info_hash: String, delete_files: bool) -> BoxFuture<'_, bool> {
        let controls = Arc::clone(&self.controls);
        let stats = Arc::clone(&self.stats);
        Box::pin(async move {
            let torrent_snap = stats.snapshot_torrent(&info_hash);
            let file_paths: Vec<String> = stats
                .snapshot_files(&info_hash)
                .into_iter()
                .map(|f| f.path)
                .collect();

            if controls.send_command(&info_hash, TorrentCommand::Remove).await {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if let Ok(state_dir) = HydroxyConfig::state_dir() {
                remove_state_file(&state_dir, &info_hash).await;
            }
            if let Ok(config) = HydroxyConfig::init() {
                let storage_name = torrent_snap
                    .as_ref()
                    .map(|s| s.storage.as_str())
                    .unwrap_or("");
                let category = torrent_snap
                    .as_ref()
                    .map(|s| s.category.as_str())
                    .unwrap_or("");
                let name = torrent_snap.as_ref().map(|s| s.name.as_str()).unwrap_or("");
                let storages: Vec<&hydroxy_config::StorageConfig> =
                    if let Some(st) = config.get_storage(storage_name) {
                        vec![st]
                    } else {
                        config.storage_config.iter().collect()
                    };
                for st in storages {
                    let watch_dir = PathBuf::from(&st.watch_directory);
                    remove_dottorrent_from_dir(&watch_dir, &info_hash).await;
                    if delete_files {
                        let dl_dir = PathBuf::from(&st.download_directory);
                        remove_downloaded_content(&dl_dir, category, name, &file_paths).await;
                        if let Some(ref tmp) = st.temp_directory
                            && !tmp.trim().is_empty()
                        {
                            let tmp_dir = PathBuf::from(tmp);
                            remove_downloaded_content(&tmp_dir, category, name, &file_paths).await;
                        }
                    }
                }
            }
            stats.unregister_torrent(&info_hash);
            controls.unregister(&info_hash);
            true
        })
    }

    fn add_torrent_bytes(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        storage: String,
        category: String,
        sequential: bool,
        file_priorities: Option<Vec<u8>>,
    ) -> BoxFuture<'_, Result<String, String>> {
        let controls = Arc::clone(&self.controls);
        Box::pin(async move {
            let parsed = hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(bytes.clone())
                .map_err(|e| format!("Invalid .torrent file: {e}"))?;
            let info_hash =
                hydroxy_utils::torrent_info::OtherInfos::to_sha1(&parsed.other_infos.info_hash);

            if (sequential || file_priorities.is_some())
                && let Ok(mut hot) =
                    hydroxy_state::TorrentState::load_state(&info_hash, &parsed).await
            {
                if sequential {
                    hot.sequential = 1;
                }
                if let Some(ref prios) = file_priorities {
                    let file_count = parsed.info.files.len().max(1);
                    hot.file_priority = (0..file_count)
                        .map(|i| {
                            prios
                                .get(i)
                                .copied()
                                .map(hydroxy_state::limit_file_priority)
                                .unwrap_or(hydroxy_state::FILE_PRIORITY_NORMAL)
                        })
                        .collect();
                }
                let _ = hydroxy_state::TorrentState::save_state(hot).await;
            }

            let config = HydroxyConfig::init().map_err(|e| e.to_string())?;
            let target_storage = config
                .get_storage(&storage)
                .or_else(|| config.default_storage())
                .ok_or_else(|| "No storage target configured.".to_string())?;
            let sanitized_cat = category.trim().trim_matches('/').replace("..", "");
            let final_cat = if sanitized_cat.is_empty() {
                "Uncategorized"
            } else {
                sanitized_cat.as_str()
            };

            let dest_dir = PathBuf::from(&target_storage.watch_directory).join(final_cat);
            let clean_name = Path::new(&file_name)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("added.torrent");
            let final_name = if clean_name.to_ascii_lowercase().ends_with(".torrent") {
                clean_name.to_string()
            } else {
                format!("{clean_name}.torrent")
            };
            let dest_file = dest_dir.join(final_name);

            if android_saf::is_saf_path(&target_storage.watch_directory) {
                android_saf::saf_mkdirs(&dest_dir.to_string_lossy())
                    .map_err(|e| format!("Failed to create SAF watch dir: {e}"))?;
                android_saf::saf_write_bytes(&dest_file.to_string_lossy(), &bytes)
                    .map_err(|e| format!("Failed to save .torrent into SAF dir: {e}"))?;
            } else {
                std::fs::create_dir_all(&dest_dir)
                    .map_err(|e| format!("Failed to create watch dir: {e}"))?;
                std::fs::write(&dest_file, &bytes)
                    .map_err(|e| format!("Failed to save .torrent: {e}"))?;
            }
            controls.trigger_rescan();
            Ok(info_hash)
        })
    }

    fn fetch_magnet_metadata(
        &self,
        magnet_uri: String,
        timeout_secs: u32,
    ) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        let dht_handle = self.controls.dht_handle();
        Box::pin(async move {
            let (_name, bytes) = hydroxy_engine::ut_metadata::fetch_magnet_metadata_bytes(
                &magnet_uri,
                dht_handle,
                timeout_secs as u64,
            )
            .await?;
            Ok(bytes)
        })
    }

    fn add_magnet(
        &self,
        magnet_uri: String,
        storage: String,
        category: String,
        sequential: bool,
    ) -> BoxFuture<'_, Result<String, String>> {
        let controls = Arc::clone(&self.controls);
        Box::pin(async move {
            let lines: Vec<&str> = magnet_uri
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            if lines.is_empty() {
                return Err("Magnet URI is required.".to_string());
            }
            let mut parsed = Vec::with_capacity(lines.len());
            for line in lines {
                let m = hydroxy_utils::magnet::MagnetUri::parse(line)
                    .map_err(|e| format!("Invalid magnet URI: {e}"))?;
                if !parsed
                    .iter()
                    .any(|x: &hydroxy_utils::magnet::MagnetUri| x.info_hash == m.info_hash)
                {
                    parsed.push(m);
                }
            }

            let config = HydroxyConfig::init().map_err(|e| e.to_string())?;
            let target_storage = config
                .get_storage(&storage)
                .or_else(|| config.default_storage())
                .ok_or_else(|| "No storage target configured.".to_string())?;
            let sanitized_cat = category.trim().trim_matches('/').replace("..", "");
            let final_cat = if sanitized_cat.is_empty() {
                "Uncategorized"
            } else {
                sanitized_cat.as_str()
            };
            let dest_dir = PathBuf::from(&target_storage.watch_directory).join(final_cat);
            let is_saf = android_saf::is_saf_path(&target_storage.watch_directory);
            if is_saf {
                android_saf::saf_mkdirs(&dest_dir.to_string_lossy())
                    .map_err(|e| format!("Failed to create SAF watch dir: {e}"))?;
            } else {
                std::fs::create_dir_all(&dest_dir)
                    .map_err(|e| format!("Failed to create watch dir: {e}"))?;
            }

            let mut first = String::new();
            for magnet in parsed {
                let ih = magnet.info_hash_hex();
                if first.is_empty() {
                    first = ih.clone();
                }
                let spec = hydroxy_utils::magnet::MagnetFileSpec {
                    magnet,
                    sequential,
                    paused: false,
                };
                let content = spec.to_file_content();
                let dest_file = dest_dir.join(format!("{ih}.magnet"));
                if is_saf {
                    android_saf::saf_write_bytes(&dest_file.to_string_lossy(), content.as_bytes())
                        .map_err(|e| format!("Failed to write .magnet into SAF dir: {e}"))?;
                } else {
                    std::fs::write(&dest_file, content.as_bytes())
                        .map_err(|e| format!("Failed to write .magnet: {e}"))?;
                }
            }
            controls.trigger_rescan();
            Ok(first)
        })
    }

    fn create_category(
        &self,
        storage: String,
        category: String,
    ) -> BoxFuture<'_, Result<(), String>> {
        let stats = Arc::clone(&self.stats);
        let controls = Arc::clone(&self.controls);
        Box::pin(async move {
            let config = HydroxyConfig::init().map_err(|e| e.to_string())?;
            let target = config
                .get_storage(&storage)
                .or_else(|| config.default_storage())
                .ok_or_else(|| format!("Storage '{storage}' not found"))?;
            let max_depth = target.watch_directory_max_depth.max(1);
            let clean = hydroxy_storage_io::sanitize_category_path(&category, max_depth)?;
            let watch = PathBuf::from(&target.watch_directory).join(&clean);
            let dl = PathBuf::from(&target.download_directory).join(&clean);
            ensure_dir_any(&watch.to_string_lossy());
            ensure_dir_any(&dl.to_string_lossy());
            if let Some(ref tmp) = target.temp_directory
                && !tmp.trim().is_empty()
            {
                let tmp_cat = PathBuf::from(tmp).join(&clean);
                ensure_dir_any(&tmp_cat.to_string_lossy());
            }
            stats.upsert_storage_category(&target.name, &clean);
            controls.trigger_rescan();
            Ok(())
        })
    }

    fn delete_category(
        &self,
        storage: String,
        category: String,
        remove_torrents: bool,
        delete_files: bool,
    ) -> BoxFuture<'_, Result<(), String>> {
        let stats = Arc::clone(&self.stats);
        let controls = Arc::clone(&self.controls);
        Box::pin(async move {
            let config = HydroxyConfig::init().map_err(|e| e.to_string())?;
            let target = config
                .get_storage(&storage)
                .or_else(|| config.default_storage())
                .ok_or_else(|| format!("Storage '{storage}' not found"))?;
            let clean = hydroxy_storage_io::sanitize_category_path(&category, usize::MAX)?;
            let prefix = format!("{clean}/");
            let matching: Vec<_> = stats
                .snapshot_all()
                .into_iter()
                .filter(|s| {
                    let st = if s.storage.is_empty() {
                        "default"
                    } else {
                        s.storage.as_str()
                    };
                    st == target.name && (s.category == clean || s.category.starts_with(&prefix))
                })
                .collect();

            if !matching.is_empty() && !remove_torrents {
                return Err(format!(
                    "Category '{clean}' contains {} active torrent(s).",
                    matching.len()
                ));
            }
            let state_dir = HydroxyConfig::state_dir().ok();
            for snap in &matching {
                let ih = &snap.info_hash;
                let file_paths: Vec<String> = stats
                    .snapshot_files(ih)
                    .into_iter()
                    .map(|f| f.path)
                    .collect();
                if controls.send_command(ih, TorrentCommand::Remove).await {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                if let Some(ref sd) = state_dir {
                    remove_state_file(sd, ih).await;
                }
                if delete_files {
                    let dl_dir = PathBuf::from(&target.download_directory);
                    remove_downloaded_content(&dl_dir, &snap.category, &snap.name, &file_paths)
                        .await;
                }
                stats.unregister_torrent(ih);
                controls.unregister(ih);
            }

            let watch_cat = Path::new(&target.watch_directory).join(&clean);
            if android_saf::is_saf_path(&target.watch_directory) {
                let _ = android_saf::saf_delete(&watch_cat.to_string_lossy());
            } else if watch_cat.exists() {
                let _ = tokio::fs::remove_dir_all(&watch_cat).await;
            }

            let dl_cat = Path::new(&target.download_directory).join(&clean);
            if android_saf::is_saf_path(&target.download_directory) {
                if delete_files {
                    let _ = android_saf::saf_delete(&dl_cat.to_string_lossy());
                }
            } else if dl_cat.exists() {
                if delete_files {
                    let _ = tokio::fs::remove_dir_all(&dl_cat).await;
                } else {
                    let _ = tokio::fs::remove_dir(&dl_cat).await;
                }
            }
            stats.remove_storage_category(&target.name, &clean);
            controls.trigger_rescan();
            Ok(())
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, bool> {
        let ok = self.shutdown_sync();
        Box::pin(async move { ok })
    }
}
