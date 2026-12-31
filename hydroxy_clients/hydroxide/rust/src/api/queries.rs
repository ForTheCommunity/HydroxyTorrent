use base64::Engine;
use hydroxy_config::HydroxyConfig;
use hydroxy_engine::remote::api::read_log_tail;
use hydroxy_storage_io::android_saf;

use crate::{
    api::types::{
        FrbPeerStats, FrbStorageTarget, FrbSystemStats, FrbTorrentDetail, FrbTorrentFileItem,
        FrbTorrentItem, FrbTrackerStats,
    },
    runtime::get_engine_state,
};

pub fn list_torrents() -> Vec<FrbTorrentItem> {
    let Some(state) = get_engine_state() else {
        return Vec::new();
    };

    state
        .stats
        .snapshot_all()
        .into_iter()
        .map(|snap| {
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

            FrbTorrentItem {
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
                super_seeding: snap.super_seeding,
                max_download_speed_kbps: snap.max_download_speed_kbps,
                max_upload_speed_kbps: snap.max_upload_speed_kbps,
                max_peers: snap.max_peers,
            }
        })
        .collect()
}

pub fn get_storages_list() -> Vec<FrbStorageTarget> {
    let Some(state) = get_engine_state() else {
        return Vec::new();
    };

    let Ok(config) = HydroxyConfig::init() else {
        return Vec::new();
    };

    let active_snapshots = state.stats.snapshot_all();
    let stats_rt = &state.runtime;

    stats_rt.block_on(async {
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
                    if !cat.is_empty() && !categories.contains(&cat.to_string()) {
                        categories.push(cat.to_string());
                    }
                }
            }

            categories.sort();
            categories.dedup();

            result.push(FrbStorageTarget {
                name: storage.name.clone(),
                watch_directory: storage.watch_directory.clone(),
                download_directory: storage.download_directory.clone(),
                temp_directory: storage.temp_directory.clone(),
                categories,
            });
        }
        result
    })
}

pub fn get_torrent_details(info_hash: String) -> Option<FrbTorrentDetail> {
    let state = get_engine_state()?;
    let snap = state.stats.snapshot_torrent(&info_hash)?;

    let peer_list = state
        .stats
        .snapshot_peers(&info_hash)
        .into_iter()
        .map(|p| FrbPeerStats {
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

    let trackers = state
        .stats
        .snapshot_trackers(&info_hash)
        .into_iter()
        .map(|t| FrbTrackerStats {
            tier: t.tier,
            url: t.url,
            status: t.status,
            peers: t.peers,
            interval: t.interval,
            next_announce: t.next_announce,
        })
        .collect();

    let files = state
        .stats
        .snapshot_files(&info_hash)
        .into_iter()
        .map(|f| FrbTorrentFileItem {
            id: f.id,
            name: f.name,
            path: f.path,
            size: f.size,
            progress: f.progress,
            priority: f.priority,
        })
        .collect();

    let bitfield = state.stats.snapshot_bitfield(&info_hash);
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

    Some(FrbTorrentDetail {
        info_hash: snap.info_hash,
        name: snap.name,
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
        super_seeding: snap.super_seeding,
        max_download_speed_kbps: snap.max_download_speed_kbps,
        max_upload_speed_kbps: snap.max_upload_speed_kbps,
        max_peers: snap.max_peers,
        pieces,
        peer_list,
        trackers,
        files,
    })
}

pub fn get_system_stats_snapshot() -> FrbSystemStats {
    let mut total_bytes = 0u64;
    let mut available_bytes = 0u64;
    let mut process_rss_bytes = 0u64;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    if let Some(val_str) = rest.trim().split_whitespace().next()
                        && let Ok(kb) = val_str.parse::<u64>()
                    {
                        total_bytes = kb * 1024;
                    }
                } else if let Some(rest) = line.strip_prefix("MemAvailable:")
                    && let Some(val_str) = rest.trim().split_whitespace().next()
                    && let Ok(kb) = val_str.parse::<u64>()
                {
                    available_bytes = kb * 1024;
                }
            }
        }

        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(val_str) = rest.trim().split_whitespace().next()
                        && let Ok(kb) = val_str.parse::<u64>()
                    {
                        process_rss_bytes = kb * 1024;
                    }
                    break;
                }
            }
        }
    }

    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let (dht_enabled, dht_port, dht_nodes, dht_good_nodes) = get_engine_state()
        .map(|s| s.stats.snapshot_dht())
        .unwrap_or((false, 0, 0, 0));

    FrbSystemStats {
        system_total_bytes: total_bytes,
        system_used_bytes: used_bytes,
        process_rss_bytes,
        dht_enabled,
        dht_port,
        dht_nodes,
        dht_good_nodes,
    }
}

pub fn get_major_logs() -> String {
    let Some(state) = get_engine_state() else {
        return "Engine is not running.".to_string();
    };
    let Ok(log_path) = HydroxyConfig::log_file_path() else {
        return "Unable to resolve log file path.".to_string();
    };

    if android_saf::is_saf_path_ref(&log_path) {
        let p = log_path.to_string_lossy().to_string();
        if !android_saf::saf_exists(&p) {
            return "No logs recorded yet.".to_string();
        }
        return match android_saf::saf_read_to_string(&p) {
            Ok(content) => {
                let lines: Vec<&str> = content.lines().collect();
                let start = lines.len().saturating_sub(500);
                lines[start..].join("\n")
            }
            Err(e) => format!("Error reading log file: {e}"),
        };
    }

    if !log_path.exists() {
        return "No logs recorded yet.".to_string();
    }

    state.runtime.block_on(async {
        read_log_tail(&log_path, 128 * 1024, 500)
            .await
            .unwrap_or_else(|e| format!("Error reading log file: {e}"))
    })
}

pub fn poll_minor_logs(sub_id: String) -> Vec<String> {
    hydroxy_engine::log_broadcast::poll_minor_logs(&sub_id)
}

pub fn unsubscribe_minor_logs(sub_id: String) {
    hydroxy_engine::log_broadcast::unsubscribe_minor_logs(&sub_id);
}
